//! HTML keeps its source buffer and undo history. Its browser is a disposable
//! adjunct whose resource reader captures the host, policy and vault lifetime.
use super::*;
use crate::html;
use serde_json::{Value, json};
use std::collections::VecDeque;
mod input;

pub(super) struct View {
    pub showing: bool,
    pub find_focus: bool,
    scripts: bool,
    network: bool,
    zoom: f32,
    query: String,
    key: Option<(u64, String)>,
    renderer: Option<html::Renderer>,
    texture: Option<(egui::TextureHandle, Arc<crate::images::Lease>)>,
    viewport: Option<(u32, u32, u32)>,
    pending: VecDeque<(String, Value)>,
    buttons: u8,
    pointer: egui::Pos2,
    input_error: Option<String>,
    focus_preview: bool,
    input_frame: Option<(egui::ViewportId, u64)>,
}
impl Default for View {
    fn default() -> Self {
        Self {
            showing: true,
            find_focus: false,
            scripts: true,
            network: false,
            zoom: 1.,
            query: String::new(),
            key: None,
            renderer: None,
            texture: None,
            viewport: None,
            pending: VecDeque::new(),
            buttons: 0,
            pointer: egui::Pos2::ZERO,
            input_error: None,
            focus_preview: false,
            input_frame: None,
        }
    }
}
impl View {
    pub(in crate::app) fn embedded(renderer: html::Renderer) -> Self {
        Self {
            renderer: Some(renderer),
            ..Default::default()
        }
    }
    pub(in crate::app) fn visible(&self, visible: bool) {
        if let Some(renderer) = &self.renderer {
            renderer.visible(visible);
            if !visible {
                renderer.hover(None);
            }
        }
    }
    pub(in crate::app) fn ready(&self) -> bool {
        self.renderer.as_ref().is_some_and(|renderer| {
            let state = renderer.state();
            state.loaded && state.error.is_none() && self.texture.is_some()
        })
    }
    fn resource_problems(&self) -> Vec<String> {
        let Some(renderer) = &self.renderer else {
            return vec![];
        };
        let state = renderer.state();
        let mut problems: Vec<_> = state.problems.iter().cloned().collect();
        if state.blocked > 0 {
            problems.insert(
                0,
                format!("{} resources blocked by preview policy", state.blocked),
            );
        }
        problems
    }
    pub(in crate::app) fn resource_problems_ui(&self, ui: &mut egui::Ui) {
        let problems = self.resource_problems();
        if !problems.is_empty() {
            ui.collapsing("Some resources could not be loaded", |ui| {
                for problem in problems {
                    ui.label(problem);
                }
            });
            ui_probe::button(ui, "html-resource-error", &ui.response());
        }
    }
    pub fn invalidate(&mut self) {
        self.renderer = None;
        self.texture = None;
        self.viewport = None;
        self.key = None;
        self.pending.clear();
        self.buttons = 0;
        self.input_error = None;
    }
    pub fn stop(&mut self) {
        self.invalidate();
        self.showing = false;
    }
    fn enqueue(&mut self, method: &str, params: Value) {
        // Coalesce only replaceable position/size observations. Preserve every
        // click, release, key and text event in order under temporary pressure.
        if let Some((last, value)) = self.pending.back_mut()
            && last == method
            && (method == "Emulation.setDeviceMetricsOverride"
                || method == "Input.dispatchMouseEvent"
                    && value["type"] == "mouseMoved"
                    && params["type"] == "mouseMoved")
        {
            *value = params;
            return;
        }
        if self.pending.len() >= 512 {
            self.input_error =
                Some("HTML input queue is full. Reload the preview to continue.".into());
            return;
        }
        self.pending.push_back((method.into(), params));
    }
    fn flush(&mut self, ctx: &egui::Context) {
        let Some(renderer) = &self.renderer else {
            return;
        };
        while let Some((method, params)) = self.pending.front() {
            if !renderer.send(method, params.clone()) {
                ctx.request_repaint_after(Duration::from_millis(16));
                break;
            }
            self.pending.pop_front();
        }
    }
    fn find(&mut self, ctx: &egui::Context, backwards: bool) {
        // The native find control owns Enter, even after it transfers focus to
        // the page. Replaying that press can submit a form or click its button.
        ctx.input_mut(|input| input.consume_key(input.modifiers, Key::Enter));
        let query = serde_json::to_string(&self.query).unwrap();
        self.enqueue("Runtime.evaluate",json!({"expression":format!("document.activeElement?.blur();window.find({query},false,{backwards},true,false,false,false)"),"returnByValue":true}));
        self.focus_preview = true;
    }
    pub(in crate::app) fn canvas(
        &mut self,
        ui: &mut egui::Ui,
        id: u64,
        focus: bool,
        capture_scroll: bool,
    ) {
        let ctx = ui.ctx().clone();
        let rect = ui.available_rect_before_wrap();
        if !rect.is_positive() {
            return;
        }
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        let find_focus = std::mem::take(&mut self.focus_preview);
        if response.clicked() || focus || find_focus {
            response.request_focus();
        }
        ui_probe::button(ui, "html-preview", &response);
        if let Some(renderer) = &self.renderer {
            let mut state = renderer.state();
            if response.hovered() && ui.is_enabled() {
                ctx.set_cursor_icon(state.cursor);
            }
            if let Some(decoded) = state.frame.take() {
                if let Some((texture, lease)) = &mut self.texture {
                    texture.set(decoded.pixels, egui::TextureOptions::LINEAR);
                    *lease = decoded.lease;
                } else {
                    self.texture = Some((
                        ctx.load_texture(
                            format!("html-{id}"),
                            decoded.pixels,
                            egui::TextureOptions::LINEAR,
                        ),
                        decoded.lease,
                    ));
                }
            }
            if let Some(text) = state.selection.take() {
                ctx.copy_text(text);
            }
            if let Some(error) = state.error.as_ref().or(self.input_error.as_ref()) {
                ui.put(
                    rect.shrink(16.),
                    egui::Label::new(egui::RichText::new(error).color(ui.visuals().error_fg_color))
                        .wrap(),
                );
                ui_probe::button(ui, "html-error", &response);
                return;
            }
            if state.loaded && self.texture.is_some() {
                ui_probe::button(ui, "html-ready", &response);
            }
        }
        if let Some((texture, _)) = &self.texture {
            ui.painter().image(
                texture.id(),
                rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                egui::Color32::WHITE,
            );
        } else {
            ui.put(rect.shrink(16.), egui::Label::new("Loading HTML preview…"));
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        let ppp = ctx.pixels_per_point();
        let width = (rect.width() / self.zoom).round().clamp(1., 16384.) as u32;
        let height = (rect.height() / self.zoom).round().clamp(1., 16384.) as u32;
        let scale = (ppp * self.zoom).min(2.);
        let viewport = (width, height, scale.to_bits());
        if self.viewport != Some(viewport) {
            self.enqueue(
                "Emulation.setDeviceMetricsOverride",
                json!({"width":width,"height":height,"deviceScaleFactor":scale,"mobile":false}),
            );
            self.viewport = Some(viewport);
        }
        if ui.is_enabled() {
            self.input(&ctx, &response, rect);
        } else {
            self.release_pointer();
            if let Some(renderer) = &self.renderer {
                renderer.hover(None);
            }
        }
        response.context_menu(|ui| {
            let copy = keyboard::button(ui, "Copy selected text");
            ui_probe::button(ui, "html-copy", &copy);
            if copy.clicked() {
                self.enqueue("rode.selection", json!({}));
                ui.close();
            }
            if keyboard::button(ui, "Reload preview").clicked() {
                self.enqueue("Page.reload", json!({"ignoreCache":true}));
                ui.close();
            }
        });
        self.flush(&ctx);
        if capture_scroll && response.hovered() {
            // The embedded browser consumed this wheel input. Leave the outer
            // transcript stationary while interacting with a plot or document.
            ctx.input_mut(|input| {
                input.smooth_scroll_delta = egui::Vec2::ZERO;
                input.raw_scroll_delta = egui::Vec2::ZERO;
            });
        }
    }
}
impl EditorApp {
    pub(super) fn toggle_html(&mut self, ctx: &egui::Context) {
        if !self.feature(crate::extensions::Feature::Html) {
            self.notify("Enable HTML previews in Extensions.", false);
            return;
        }
        let Some(doc) = self
            .documents
            .active_mut()
            .filter(|d| d.path.as_deref().is_some_and(html::is_path))
        else {
            self.notify("Open an HTML file to preview it.", false);
            return;
        };
        let Some(views) = doc.source_views_mut() else {
            return;
        };
        let showing = views.html.as_ref().is_none_or(|view| !view.showing);
        let view = views.html.get_or_insert_with(View::default);
        view.showing = showing;
        if !view.showing {
            view.invalidate();
            self.focus_editor(ctx);
        }
    }
    /// Pause hidden pages without discarding interactive state. Policy changes,
    /// disconnects and vault locking instead drop their captured reader entirely.
    pub(super) fn html_tick(&mut self) {
        if !self.feature(crate::extensions::Feature::Html) {
            self.agents.visualizations.clear();
        }
        if !self.panel_visible(Panel::Agent) {
            self.agents.visualizations.pause();
        }
        let selected = self.documents.selected_ids();
        for doc in self.documents.iter_mut() {
            let id = doc.id;
            if let Some(view) = doc.html_mut()
                && let Some(renderer) = &view.renderer
            {
                renderer.visible(view.showing && selected.contains(&id));
            }
        }
    }
    pub(super) fn html_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> bool {
        if !self.feature(crate::extensions::Feature::Html) {
            if let Some(view) = self.documents.active_mut().and_then(|d| d.html_mut()) {
                view.stop();
            }
            return false;
        }
        let Some(doc) = self.documents.active() else {
            return false;
        };
        if !doc.path.as_deref().is_some_and(html::is_path) {
            return false;
        }
        if doc.html().is_none() {
            let Some(views) = self
                .documents
                .active_mut()
                .and_then(|d| d.source_views_mut())
            else {
                return false;
            };
            views.html = Some(View {
                showing: false,
                ..Default::default()
            });
        }
        let doc = self.documents.active().unwrap();
        if doc.is_recovery() {
            return false;
        }
        let path = doc.path.clone().unwrap();
        let id = doc.id;
        let version = doc.version();
        let network_allowed = self
            .workspace
            .as_ref()
            .is_none_or(|w| !w.sandbox_options.enabled || w.sandbox_options.share_network);
        let fullscreen = self.editor.pdf_fullscreen.is_some();
        let view = self.documents.active_mut().unwrap().html_mut().unwrap();
        let mut maximize = false;
        let mut home = false;
        let mut editing = false;
        ui.horizontal_wrapped(|ui| {
            let edit = keyboard::selectable_label(ui, !view.showing, "Edit");
            ui_probe::button(ui, "html-edit", &edit);
            if edit.clicked() {
                editing = true;
                view.showing = false;
                view.invalidate();
            }
            let preview = keyboard::selectable_label(ui, view.showing, "Preview");
            ui_probe::button(ui, "html-show", &preview);
            if preview.clicked() {
                view.showing = true;
            }
            if view.showing {
                let reload = keyboard::button(ui, "Reload");
                ui_probe::button(ui, "html-reload", &reload);
                if reload.clicked() {
                    view.invalidate();
                }
                let back = keyboard::button(ui, "←").on_hover_text("Back");
                ui_probe::button(ui, "html-back", &back);
                if back.clicked() {
                    view.enqueue("rode.history", json!({"direction":-1}));
                }
                let forward = keyboard::button(ui, "→").on_hover_text("Forward");
                ui_probe::button(ui, "html-forward", &forward);
                if forward.clicked() {
                    view.enqueue("rode.history", json!({"direction":1}));
                }
                let first =
                    keyboard::button(ui, "Home").on_hover_text("Return to the open HTML document");
                ui_probe::button(ui, "html-home", &first);
                home = first.clicked();
                let zoom = ui.add(
                    egui::DragValue::new(&mut view.zoom)
                        .range(0.25..=4.)
                        .speed(0.01)
                        .custom_formatter(|n, _| format!("{:.0}%", n * 100.))
                        .custom_parser(|s| {
                            s.trim()
                                .trim_end_matches('%')
                                .trim()
                                .parse::<f64>()
                                .ok()
                                .map(|n| n / 100.)
                        }),
                );
                ui_probe::button(ui, "html-zoom", &zoom);
                if zoom.double_clicked() {
                    view.zoom = 1.;
                }
                let scripts = keyboard::checkbox(ui, &mut view.scripts, "JavaScript");
                ui_probe::button(ui, "html-scripts", &scripts);
                let external = ui
                    .add_enabled(
                        network_allowed,
                        egui::Checkbox::new(&mut view.network, "Web resources"),
                    )
                    .on_hover_text(
                        "Allow external HTTPS resources and local web services. Off by default.",
                    );
                ui_probe::button(ui, "html-network", &external);
                if scripts.changed() || external.changed() {
                    view.invalidate();
                }
                let full = keyboard::button(
                    ui,
                    if fullscreen {
                        "Exit fullscreen"
                    } else {
                        "Fullscreen"
                    },
                );
                ui_probe::button(ui, "html-fullscreen-toggle", &full);
                maximize = full.clicked();
            }
        });
        if !view.showing {
            if editing {
                self.focus_editor(ctx);
            }
            return false;
        }
        if !network_allowed {
            view.network = false;
        }
        ui.horizontal_wrapped(|ui| {
            let find = ui.add(
                crate::text_edit::TextEdit::singleline(&mut view.query)
                    .hint_text("Find in page")
                    .desired_width(160.),
            );
            ui_probe::button(ui, "html-find", &find);
            if view.find_focus {
                find.request_focus();
                view.find_focus = false;
            }
            let previous = keyboard::button(ui, "Previous");
            if previous.clicked() {
                keyboard::consume_activation(&previous);
                view.find(ctx, true);
            }
            let next = keyboard::button(ui, "Next");
            if next.clicked() || find.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                keyboard::consume_activation(&next);
                view.find(ctx, false);
            }
        });
        if view.key.as_ref() != Some(&(version, path.clone())) {
            view.invalidate();
            view.key = Some((version, path.clone()));
        }
        let start = view.renderer.is_none();
        let scripts = view.scripts;
        let network = view.network;
        if start {
            let root = self.workspace.as_ref().map(|w| w.root.clone());
            let source = self.documents.active().unwrap().text.clone();
            match self.html_renderer(source, &path, root.as_deref(), scripts, network, ctx) {
                Ok(renderer) => {
                    self.documents
                        .active_mut()
                        .unwrap()
                        .html_mut()
                        .unwrap()
                        .renderer = Some(renderer);
                }
                Err(error) => {
                    ui.colored_label(self.themes.active().palette.error, format!("{error:#}"));
                    return true;
                }
            }
        }
        let focus = self.take_editor_focus(ui, ctx).is_some();
        let view = self.documents.active_mut().unwrap().html_mut().unwrap();
        if home {
            view.enqueue("rode.home", json!({}));
        }
        if let Some(renderer) = &view.renderer {
            renderer.visible(true);
            let state = renderer.state();
            if let Ok(location) = url::Url::parse(&state.location) {
                ui_probe::value(ui, "html-location", &ui.response(), location.path());
            }
            if let Some(link) = &state.external {
                let open = keyboard::button(ui, "Open link in browser");
                ui_probe::button(ui, "html-external", &open);
                if open.clicked() {
                    ctx.open_url(egui::OpenUrl::new_tab(link));
                }
            }
        }
        view.resource_problems_ui(ui);
        view.canvas(ui, id, focus, false);
        if maximize {
            self.toggle_pdf_fullscreen_in(ctx.viewport_id(), ctx);
        }
        true
    }

    /// Share the captured host reader, asset boundary and browser policy between
    /// document tabs and conversation-owned visualizations.
    pub(super) fn html_renderer(
        &mut self,
        source: String,
        path: &str,
        root: Option<&str>,
        scripts: bool,
        network: bool,
        ctx: &egui::Context,
    ) -> anyhow::Result<html::Renderer> {
        let site = html::Site::new(source, path, root)?;
        let boundary = site.root.clone();
        let work = self.capture_work(execution::Scope::Project, ctx);
        let read: html::ReadAsset = Arc::new(move |path| {
            use anyhow::Context as _;
            use base64::Engine as _;
            // Retain the captured work owner, including its encrypted-mount lease.
            let _lifetime = &work;
            let response = work
                .target
                .request(&Request::ReadBinary { path: path.into() })?;
            html::Site::validate_asset(&boundary, std::path::Path::new(&response.path))?;
            Ok(base64::engine::general_purpose::STANDARD
                .decode(response.binary.context("HTML resource omitted its bytes")?)?)
        });
        Ok(html::Renderer::start(
            site,
            read,
            scripts,
            network,
            self.image_budget.clone(),
            ctx.clone(),
        ))
    }
}
