//! Per-output zoom and horizontal panning. Presentation never changes notebook
//! data or retains pixels after texture eviction; saved/copied images stay original.
use super::*;
use std::sync::Weak;
#[cfg(test)]
mod tests;

/// Decoded texture and its original dimensions, even when GPU limits reduced it.
pub(super) struct Image {
    texture: egui::TextureHandle,
    original: egui::Vec2,
    _lease: Arc<crate::images::Lease>,
    animation: Option<super::super::image_playback::Player>,
}
impl Image {
    /// Widget frame updates reuse the same texture and retain sizing independently.
    pub(super) fn replace(&mut self, decoded: crate::images::Decoded) {
        self.texture.set(
            egui::ImageData::Color(decoded.pixels),
            egui::TextureOptions::LINEAR,
        );
        self.original = egui::vec2(decoded.original[0] as f32, decoded.original[1] as f32);
        self._lease = decoded.lease;
        self.animation = decoded
            .animation
            .map(super::super::image_playback::Player::new);
    }
    pub(super) fn new(ctx: &egui::Context, name: String, decoded: crate::images::Decoded) -> Self {
        Self {
            animation: decoded
                .animation
                .map(super::super::image_playback::Player::new),
            texture: ctx.load_texture(
                name,
                egui::ImageData::Color(decoded.pixels),
                egui::TextureOptions::LINEAR,
            ),
            original: egui::vec2(decoded.original[0] as f32, decoded.original[1] as f32),
            _lease: decoded.lease,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Scale {
    #[default]
    Fit,
    Width,
    Zoom(f32),
}
impl Scale {
    fn factor(self, original: egui::Vec2, width: f32) -> f32 {
        match self {
            Self::Fit => (width / original.x).min(600. / original.y).min(1.),
            Self::Width => width / original.x,
            Self::Zoom(factor) => factor,
        }
    }
}

/// Weak MIME identity preserves zoom across scrolling/texture eviction and
/// unrelated appended outputs, while reruns and display replacements reset it.
#[derive(Clone)]
pub(super) struct Identity {
    output: Weak<Value>,
    pub generation: u64,
}
impl Identity {
    pub(super) fn new(output: &Arc<Value>, generation: u64) -> Self {
        Self {
            output: Arc::downgrade(output),
            generation,
        }
    }
    pub(super) fn matches(&self, output: &Arc<Value>) -> bool {
        self.output.ptr_eq(&Arc::downgrade(output))
    }
}

/// Sizing stays with the output independently of whether its texture is cached.
pub(super) struct Presentation {
    pub identity: Identity,
    scale: Scale,
    // Geometry belongs to the output, not its disposable decoded texture.
    original: Option<egui::Vec2>,
}
pub(super) enum Content<'a> {
    Ready(&'a mut Image),
    Pending,
    Error(&'a str),
    Deferred,
}
pub(super) enum Action {
    Save,
    Copy,
}
impl Presentation {
    pub(super) fn new(identity: Identity) -> Self {
        Self {
            identity,
            scale: Scale::default(),
            original: None,
        }
    }
    pub(super) fn matches(&self, output: &Arc<Value>) -> bool {
        self.identity.matches(output)
    }
    fn zoom(&mut self, factor: f32) {
        self.scale = Scale::Zoom(factor.clamp(0.01, 16.));
    }

    /// Keep controls above the image, wrap them in narrow cells, and let the
    /// notebook own vertical scrolling even at 100% or an explicit larger zoom.
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        content: Content<'_>,
        cell: usize,
        uid: u64,
        index: usize,
        copying: bool,
    ) -> Option<Action> {
        let (mut image, message, color) = match content {
            Content::Ready(image) => (Some(image), "", ui.visuals().weak_text_color()),
            Content::Pending => (
                None,
                "Loading image output…",
                ui.visuals().weak_text_color(),
            ),
            Content::Error(error) => (None, error, ui.visuals().error_fg_color),
            Content::Deferred => (
                None,
                "Only 16 output images are previewed at once; all data is preserved.",
                ui.visuals().weak_text_color(),
            ),
        };
        if let Some(image) = image.as_deref() {
            self.original = Some(image.original);
        }
        let Some(original) = self.original else {
            ui.colored_label(color, message);
            return None;
        };
        let width = ui.available_width().max(1.);
        let previous = self.scale;
        let mut action = None;
        let control_height = layout::compact_control_height(ui).max(
            ui.text_style_height(&ui.style().drag_value_text_style)
                .ceil(),
        );
        let compact_button = |label: &'static str| {
            crate::keyboard::Button::new(label)
                .small()
                .min_size(egui::vec2(0., control_height))
        };
        // Set compact metrics before allocating the wrapping row. The numeric
        // field and its text editor must fit the same row as the other controls.
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = control_height;
            ui.spacing_mut().button_padding.y = 0.;
            ui.horizontal_wrapped(|ui| {
                for (label, mode, hint, probe) in [
                    (
                        "Fit",
                        Scale::Fit,
                        "Fit within the cell and a compact preview height",
                        "notebook-image-fit",
                    ),
                    (
                        "Fit width",
                        Scale::Width,
                        "Fill the cell width, preserving the image's proportions",
                        "notebook-image-fit-width",
                    ),
                    (
                        "100%",
                        Scale::Zoom(1.),
                        "Show the original image dimensions; scroll horizontally for wide images",
                        "notebook-image-actual",
                    ),
                ] {
                    let button = ui
                        .add(compact_button(label).selected(self.scale == mode))
                        .on_hover_text(hint);
                    ui_probe::button(ui, probe, &button);
                    if button.clicked() {
                        self.scale = mode;
                    }
                }
                let out = ui.add(compact_button("−")).on_hover_text("Zoom out");
                ui_probe::button(ui, "notebook-image-zoom-out", &out);
                if out.clicked() {
                    self.zoom(self.scale.factor(original, width) / 1.25);
                }
                let mut percent = self.scale.factor(original, width) * 100.;
                let zoom = ui
                    .add(crate::keyboard::named(
                        "Notebook image zoom",
                        egui::DragValue::new(&mut percent)
                            .range(1.0..=1600.)
                            .clamp_existing_to_range(false)
                            .update_while_editing(false)
                            .speed(1.)
                            .suffix("%")
                            .max_decimals(0),
                    ))
                    .on_hover_text("Drag to resize, or click to enter a zoom percentage");
                ui_probe::button(ui, "notebook-image-zoom", &zoom);
                if zoom.changed() {
                    self.zoom(percent / 100.);
                }
                let zoom_in = ui.add(compact_button("+")).on_hover_text("Zoom in");
                ui_probe::button(ui, "notebook-image-zoom-in", &zoom_in);
                if zoom_in.clicked() {
                    self.zoom(self.scale.factor(original, width) * 1.25);
                }
                ui_probe::value(
                    ui,
                    "notebook-image-zoom-value",
                    &zoom,
                    &format!("{:.0}", self.scale.factor(original, width) * 100.),
                );
                let save = ui.add(compact_button("Save image as…")).on_hover_text(
                    "Save the original image on the project host, at its full resolution.",
                );
                ui_probe::button(ui, &format!("notebook-save-image:{uid}:{index}"), &save);
                if save.clicked() {
                    action = Some(Action::Save);
                }
                if let Some(image) = image.as_deref_mut()
                    && let Some(animation) = &mut image.animation
                {
                    animation.controls(ui, &format!("notebook-image-animation:{uid}:{index}"));
                }
            });
        });
        // Keep the entire wrapped toolbar clear of the plot, including the zoom
        // field's focus stroke. Image size and scroll position do not affect it.
        ui.add_space(ui.spacing().item_spacing.y.max(8.));
        let size = original * self.scale.factor(original, width);
        let mut scroll = egui::ScrollArea::horizontal()
            .id_salt("notebook-image-pan")
            .max_width(width)
            .auto_shrink([false, true]);
        if self.scale != previous {
            scroll = scroll.horizontal_scroll_offset(0.).animated(false);
        }
        ui.scope(|ui| {
            // A vertical wheel belongs to the notebook. Only horizontal (or
            // Shift-wheel) input pans a wide plot; egui otherwise redirects Y to X.
            ui.style_mut().always_scroll_the_only_direction = false;
            scroll.show(ui, |ui| {
                let response = if let Some(image) = image.as_deref_mut() {
                    // A tall visible cell can contain offscreen images. Only
                    // decode/repaint animations that intersect the notebook viewport.
                    if ui
                        .is_rect_visible(egui::Rect::from_min_size(ui.next_widget_position(), size))
                        && let Some(animation) = &mut image.animation
                        && let Some(frame) = animation.tick(ui.ctx())
                    {
                        image.texture.set(
                            egui::ImageData::Color(frame.pixels),
                            egui::TextureOptions::LINEAR,
                        );
                        image._lease = frame.lease;
                    }
                    ui.add(
                        egui::Image::new(&image.texture)
                            .fit_to_exact_size(size)
                            .maintain_aspect_ratio(false)
                            .sense(Sense::click()),
                    )
                } else {
                    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        message,
                        egui::TextStyle::Body.resolve(ui.style()),
                        color,
                    );
                    response
                };
                if response.clicked() {
                    response.request_focus();
                }
                keyboard::target(
                    ui,
                    &format!("Notebook image, cell {cell}, output {}", index + 1),
                    &response,
                );
                ui_probe::button(ui, "notebook-output-image", &response);
                ui_probe::button(
                    ui,
                    &format!("notebook-output-image:{uid}:{index}"),
                    &response,
                );
                if image.is_some() {
                    ui_probe::button(
                        ui,
                        &format!("notebook-output-image-ready:{uid}:{index}"),
                        &response,
                    );
                }
                ui_probe::value(
                    ui,
                    "notebook-image-size",
                    &response,
                    &format!("{:.0}x{:.0}", size.x, size.y),
                );
                keyboard::context_menu(&response, |ui| {
                    let save = crate::keyboard::button(ui, "Save image as…");
                    ui_probe::button(ui, "notebook-image-menu-save", &save);
                    if save.clicked() {
                        action = Some(Action::Save);
                        ui.close();
                    }
                    let copy = ui
                        .add_enabled(!copying, crate::keyboard::Button::new("Copy image"))
                        .on_hover_text(
                            "Copy the image to the desktop clipboard at its original resolution.",
                        );
                    ui_probe::button(ui, "notebook-image-menu-copy", &copy);
                    if copy.clicked() {
                        action = Some(Action::Copy);
                        ui.close();
                    }
                });
            });
        });
        if let Some(image) = image.as_deref()
            && let Some(animation) = &image.animation
            && let Some(error) = &animation.error
        {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!("Animation stopped: {error}"),
            );
        }
        action
    }
}
