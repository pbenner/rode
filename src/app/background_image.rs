//! Optional desktop wallpaper behind translucent panes. One bounded worker loads
//! local or bundled raster data; generations discard obsolete results and textures share the
//! document preview budget. No project-host reads, downloads or file watchers.
use super::*;
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, io::Read, path::PathBuf, sync::mpsc};

const PATH: &str = "background_image_path";
const PRESET: &str = "background_image_preset";
const ENABLED: &str = "background_image_enabled";
const OPACITY: &str = "background_image_opacity";
const MAX_BYTES: u64 = 32 * 1024 * 1024;

mod presets;

struct Loaded {
    texture: egui::TextureHandle,
    content_uv: egui::Rect,
    _lease: Arc<crate::images::Lease>,
}

type Reply = Result<crate::images::Decoded, String>;

pub(super) struct State {
    path: String,
    preset: Option<&'static presets::Preset>,
    enabled: bool,
    opacity: f32,
    edits: BTreeMap<&'static str, String>,
    generation: Arc<std::sync::atomic::AtomicU64>,
    worker: Option<(u64, mpsc::Receiver<Reply>)>,
    needs_load: bool,
    loaded: Option<Loaded>,
    error: Option<String>,
}

impl State {
    pub fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        let get = |key| storage.and_then(|s| s.get_string(key));
        let saved_preset = get(PRESET);
        let saved_path = get(PATH);
        // Missing source keys follow the bundled default. Explicit empty keys
        // mean Remove; an enabled-only edit keeps the default picture selected
        // while allowing it to be disabled and re-enabled across restarts.
        let default_source = saved_preset.is_none() && saved_path.is_none();
        let preset_id = saved_preset.unwrap_or_else(|| {
            if default_source {
                presets::DEFAULT_ID
            } else {
                ""
            }
            .into()
        });
        // A preset and a local file are mutually exclusive. Unknown preset IDs
        // must not silently resurrect an older file selection.
        let path = if preset_id.is_empty() {
            saved_path.unwrap_or_default()
        } else {
            String::new()
        };
        let preset = presets::find(&preset_id);
        let unknown_preset = !preset_id.is_empty() && preset.is_none();
        let enabled = get(ENABLED).map_or(default_source, |value| value == "true")
            && !unknown_preset
            && (preset.is_some() || !path.is_empty());
        let opacity = get(OPACITY)
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
            .unwrap_or(1.);
        Self {
            path,
            preset,
            enabled,
            opacity,
            edits: BTreeMap::new(),
            generation: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            worker: None,
            needs_load: enabled,
            loaded: None,
            error: unknown_preset
                .then(|| "Saved background preset is unavailable. Choose another image.".into()),
        }
    }

    fn has_source(&self) -> bool {
        self.preset.is_some() || !self.path.is_empty()
    }

    fn invalidate(&mut self, ctx: &egui::Context) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.loaded = None;
        self.error = None;
        self.needs_load = self.enabled && self.has_source();
        repaint(ctx);
    }

    fn choose(&mut self, path: &str, ctx: &egui::Context) -> Result<()> {
        self.path = local_path(path)?.to_string_lossy().into_owned();
        self.preset = None;
        self.enabled = true;
        self.edits.insert(PATH, self.path.clone());
        self.edits.insert(PRESET, String::new());
        self.edits.insert(ENABLED, "true".into());
        self.invalidate(ctx);
        Ok(())
    }

    fn choose_preset(&mut self, preset: &'static presets::Preset, ctx: &egui::Context) {
        self.path.clear();
        self.preset = Some(preset);
        self.enabled = true;
        self.edits.insert(PATH, String::new());
        self.edits.insert(PRESET, preset.id.into());
        self.edits.insert(ENABLED, "true".into());
        self.invalidate(ctx);
    }

    fn enable(&mut self, enabled: bool, ctx: &egui::Context) {
        if self.enabled != enabled {
            self.enabled = enabled;
            self.edits.insert(ENABLED, enabled.to_string());
            self.invalidate(ctx);
        }
    }

    fn remove(&mut self, ctx: &egui::Context) {
        self.path.clear();
        self.preset = None;
        self.enabled = false;
        self.edits.insert(PATH, String::new());
        self.edits.insert(PRESET, String::new());
        self.edits.insert(ENABLED, "false".into());
        self.invalidate(ctx);
    }

    fn set_opacity(&mut self, opacity: f32, ctx: &egui::Context) {
        let opacity = if opacity.is_finite() {
            (opacity.clamp(0., 1.) * 100.).round() / 100.
        } else {
            1.
        };
        if opacity != self.opacity {
            self.opacity = opacity;
            self.edits.insert(OPACITY, opacity.to_string());
            repaint(ctx);
        }
    }

    /// Merge individual edits only, including on exit. Idle windows must not
    /// restore their saved path or enabled flag over another window's changes.
    pub fn store(&mut self, storage: &mut dyn eframe::Storage) {
        if !self.edits.is_empty() {
            for (key, value) in std::mem::take(&mut self.edits) {
                storage.set_string(key, value);
            }
            storage.flush();
        }
    }

    /// At most one read/decode runs at a time; rapid changes coalesce to the
    /// latest path. Disabled/replaced images cannot be resurrected by a reply.
    pub fn tick(&mut self, ctx: &egui::Context, budget: &Arc<crate::images::Budget>) {
        let reply =
            self.worker
                .as_ref()
                .and_then(|(generation, receiver)| match receiver.try_recv() {
                    Ok(result) => Some((*generation, result)),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Some((*generation, Err("Background image worker stopped".into())))
                    }
                });
        if let Some((generation, result)) = reply {
            self.worker = None;
            self.complete(generation, result, ctx);
        }
        if !self.needs_load || self.worker.is_some() {
            return;
        }
        self.needs_load = false;
        if !self.enabled || !self.has_source() {
            return;
        }
        let generation = self.generation.load(Ordering::Relaxed);
        let current = self.generation.clone();
        let path = self.path.clone();
        let preset = self.preset;
        let budget = budget.clone();
        let wake = ctx.clone();
        let limit = ctx.input(|i| i.max_texture_side);
        let (sender, receiver) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("background-image".into())
            .spawn(move || {
                let result = (|| {
                    let _serial = budget.io.lock().unwrap_or_else(|e| e.into_inner());
                    ensure!(current.load(Ordering::Relaxed) == generation, "Cancelled");
                    let decoded = if let Some(preset) = preset {
                        preset.decode(&budget, limit)?
                    } else {
                        load_image(&path, &budget, limit)?
                    };
                    ensure!(current.load(Ordering::Relaxed) == generation, "Cancelled");
                    Ok(decoded)
                })()
                .map_err(|error: anyhow::Error| format!("{error:#}"));
                let _ = sender.send(result);
                wake.request_repaint();
            });
        match worker {
            Ok(_) => self.worker = Some((generation, receiver)),
            Err(error) => self.error = Some(format!("Cannot load background image: {error}")),
        }
    }

    fn complete(&mut self, generation: u64, result: Reply, ctx: &egui::Context) {
        if !self.enabled || generation != self.generation.load(Ordering::Relaxed) {
            return;
        }
        match result {
            Ok(decoded) => {
                self.loaded = Some(Loaded {
                    content_uv: self.preset.map_or(presets::FULL_IMAGE, |p| p.content_uv),
                    texture: ctx.load_texture(
                        "Desktop background image",
                        decoded.pixels,
                        egui::TextureOptions::LINEAR,
                    ),
                    _lease: decoded.lease,
                });
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
        repaint(ctx);
    }

    /// Paint before panels on each native viewport. Centre-crop without
    /// distortion, and never allocate widgets or capture pointer/key input.
    pub fn paint(&self, ctx: &egui::Context) {
        let Some(loaded) = &self.loaded else { return };
        if !self.enabled || self.opacity <= 0. {
            return;
        }
        let rect = ctx.content_rect();
        let uv = cover_uv(loaded.texture.size_vec2(), rect.size(), loaded.content_uv);
        ctx.layer_painter(egui::LayerId::background()).image(
            loaded.texture.id(),
            rect,
            uv,
            egui::Color32::WHITE.gamma_multiply(self.opacity),
        );
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }
}

fn repaint(ctx: &egui::Context) {
    let viewports = ctx.input(|i| i.raw.viewports.keys().copied().collect::<Vec<_>>());
    for viewport in viewports {
        ctx.request_repaint_of(viewport);
    }
}

fn local_path(value: &str) -> Result<PathBuf> {
    ensure!(
        value.len() <= 4096 && !value.chars().any(char::is_control),
        "Invalid background image path"
    );
    let path = if let Some(relative) = value.strip_prefix("~/") {
        PathBuf::from(std::env::var_os("HOME").context("Cannot expand ~/ without HOME")?)
            .join(relative)
    } else {
        PathBuf::from(value)
    };
    ensure!(
        path.is_absolute(),
        "Choose a local image using an absolute path or ~/"
    );
    Ok(path)
}

fn load_image(
    value: &str,
    budget: &Arc<crate::images::Budget>,
    limit: usize,
) -> Result<crate::images::Decoded> {
    let path = local_path(value)?;
    let file = crate::persistence::open_regular(&path, false)
        .with_context(|| format!("Cannot open background image {}", path.display()))?;
    ensure!(
        file.metadata()?.len() <= MAX_BYTES,
        "Background image exceeds 32 MiB"
    );
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("Cannot read background image {}", path.display()))?;
    ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "Background image exceeds 32 MiB"
    );
    crate::images::decode_bytes(&bytes, value, budget, limit)
        .with_context(|| format!("Cannot decode background image {}", path.display()))
}

fn cover_uv(image: egui::Vec2, viewport: egui::Vec2, content: egui::Rect) -> egui::Rect {
    let aspect = viewport.x.max(1.) / viewport.y.max(1.);
    let image = image * content.size();
    let image_aspect = image.x.max(1.) / image.y.max(1.);
    let size = if image_aspect > aspect {
        egui::vec2(aspect / image_aspect, 1.)
    } else {
        egui::vec2(1., image_aspect / aspect)
    };
    egui::Rect::from_center_size(content.center(), size * content.size())
}

impl EditorApp {
    pub(super) fn background_image_directory(&self) -> String {
        local_path(&self.background_image.path)
            .ok()
            .and_then(|path| path.parent().map(PathBuf::from))
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
            })
            .unwrap_or_else(|| PathBuf::from("/"))
            .to_string_lossy()
            .into_owned()
    }

    pub(super) fn background_image_dialog(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Background image");
        ui.label("Choose an included picture or an image on this computer. Lower Background opacity to reveal it behind the panes.");
        egui::ScrollArea::vertical()
            .id_salt("background-image-options")
            .max_height((ctx.content_rect().height() - 180.).max(1.))
            .auto_shrink([false, true])
            .show(ui, |ui| self.background_image_controls(ui, ctx));
        ui.separator();
        let close = crate::keyboard::button(ui, "Close");
        ui_probe::button(ui, "background-image-close", &close);
        if close.clicked() {
            self.dialog = Dialog::None;
        }
    }

    fn background_image_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label("Included backgrounds");
        let current = self.background_image.preset;
        let parent_layer = ui.layer_id();
        let menu = crate::keyboard::ComboBox::new("background-presets", "Included backgrounds")
            .selected_text(current.map_or("Choose a picture…", |preset| preset.name))
            .width(ui.available_width().min(360.))
            .truncate()
            .show_ui(ui, |ui| {
                // Keep the popup above the settings modal when it is reopened or raised.
                ui.ctx().set_sublayer(parent_layer, ui.layer_id());
                for preset in presets::ALL {
                    let selected = current.is_some_and(|p| p.id == preset.id);
                    let row = crate::keyboard::selectable_label(ui, selected, preset.name)
                        .on_hover_text(format!("Suggested for {}", preset.themes));
                    ui_probe::button(ui, &format!("background-preset:{}", preset.id), &row);
                    if row.clicked() {
                        self.background_image.choose_preset(preset, ctx);
                    }
                }
            });
        ui_probe::button(ui, "background-image-presets", &menu.response);
        if let Some(preset) = self.background_image.preset {
            ui.small(format!("Suggested for {}", preset.themes));
            ui.small(preset.credit);
            ui.horizontal_wrapped(|ui| {
                ui.hyperlink_to("Image source", preset.source);
                ui.hyperlink_to(preset.license, preset.license_url);
            });
        }
        if let Some(loaded) = &self.background_image.loaded {
            let preview = ui.add(
                egui::Image::new(egui::load::SizedTexture::new(
                    loaded.texture.id(),
                    loaded.texture.size_vec2() * loaded.content_uv.size(),
                ))
                .uv(loaded.content_uv)
                .max_size(egui::vec2(ui.available_width().min(360.), 120.)),
            );
            ui_probe::button(ui, "background-image-preview", &preview);
        }
        ui.separator();
        let mut enabled = self.background_image.enabled;
        let response = ui
            .add_enabled_ui(self.background_image.has_source(), |ui| {
                crate::keyboard::checkbox(ui, &mut enabled, "Show background image")
            })
            .inner;
        ui_probe::button(ui, "background-image-enabled", &response);
        if response.changed() {
            self.background_image.enable(enabled, ctx);
        }
        if !self.background_image.path.is_empty() {
            ui.add(egui::Label::new(&self.background_image.path).truncate())
                .on_hover_text(&self.background_image.path);
        }
        ui.horizontal_wrapped(|ui| {
            let choose = crate::keyboard::button(ui, "Choose image…");
            ui_probe::button(ui, "background-image-choose", &choose);
            if choose.clicked() {
                self.set_dialog(Dialog::BackgroundImage);
            }
            let reload = ui
                .add_enabled_ui(self.background_image.enabled, |ui| {
                    crate::keyboard::button(ui, "Reload")
                })
                .inner;
            ui_probe::button(ui, "background-image-reload", &reload);
            if reload.clicked() {
                self.background_image.invalidate(ctx);
            }
            let remove = ui
                .add_enabled_ui(self.background_image.has_source(), |ui| {
                    crate::keyboard::button(ui, "Remove")
                })
                .inner;
            ui_probe::button(ui, "background-image-remove", &remove);
            if remove.clicked() {
                self.background_image.remove(ctx);
            }
        });
        ui.separator();
        let mut image = self.background_image.opacity * 100.;
        ui.label("Image opacity");
        let slider = ui.add(crate::keyboard::named(
            "Image opacity",
            egui::Slider::new(&mut image, 0.0..=100.0)
                .step_by(1.)
                .suffix("%"),
        ));
        ui_probe::button(ui, "background-image-opacity", &slider);
        if slider.changed() {
            self.background_image.set_opacity(image / 100., ctx);
        }
        let mut background = self.themes.active().palette.background_opacity * 100.;
        ui.label("Background opacity");
        let slider = ui.add(crate::keyboard::named(
            "Background opacity",
            egui::Slider::new(&mut background, 0.0..=100.0)
                .step_by(1.)
                .suffix("%"),
        ));
        ui_probe::button(ui, "background-image-surface-opacity", &slider);
        if slider.changed() {
            self.set_background_opacity(background / 100., ctx);
        }
        ui.small("100% background opacity hides the image. Higher values keep code easier to read. Text and controls stay opaque.");
        if self.background_image.enabled
            && (self.background_image.needs_load || self.background_image.worker.is_some())
        {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Loading image…");
            });
        }
        if let Some(error) = &self.background_image.error {
            ui.colored_label(self.themes.active().palette.error, error);
        }
    }

    pub(super) fn choose_background_image(&mut self, path: &str, ctx: &egui::Context) {
        if let Err(error) = self.background_image.choose(path, ctx) {
            self.background_image.error = Some(error.to_string());
        }
        self.set_dialog(Dialog::BackgroundSettings);
    }
}

#[cfg(test)]
mod tests;
