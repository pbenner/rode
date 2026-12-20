//! Inline raster geometry shares the selectable text buffer with prose and math.
use super::*;
use crate::app::agents::images;

/// Copy a reference-style image without relying on definitions absent from the
/// rendered text. Angle brackets preserve spaces and parentheses in its target.
pub(super) fn reference_source(alt: &str, destination: &str, title: &str) -> String {
    let alt = alt
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]");
    let destination = destination
        .replace('\\', "\\\\")
        .replace('<', "\\<")
        .replace('>', "\\>");
    let title = if title.is_empty() {
        String::new()
    } else {
        format!(" \"{}\"", title.replace('\\', "\\\\").replace('"', "\\\""))
    };
    format!("![{alt}](<{destination}>{title})")
}

pub(super) struct Picture {
    pub character: usize,
    pub source: String,
    alt: String,
    target: Result<String, String>,
    snapshot: images::Snapshot,
}
impl Layout {
    pub(super) fn picture(
        &mut self,
        ui: &egui::Ui,
        images: &mut images::State,
        destination: &str,
        alt: String,
        source: String,
    ) {
        let target = images.target(destination);
        let mut snapshot = match &target {
            Ok(path) => images.snapshot(path),
            Err(error) => images::Snapshot {
                size: egui::vec2(320., 64.),
                texture: None,
                error: Some(error.clone()),
                pending: false,
            },
        };
        if snapshot.error.is_some() {
            snapshot.size = egui::vec2(320., 64.);
        }
        let width = ui
            .available_width()
            .min(ui.clip_rect().right() - ui.next_widget_position().x)
            .max(1.);
        let scale = (width / snapshot.size.x)
            .min(360. / snapshot.size.y)
            .min(1.);
        snapshot.size *= scale;
        let block = self.table.is_none();
        if block {
            self.separate(2);
        }
        let character = self.artwork_slot(ui, snapshot.size.x, snapshot.size.y + 8.);
        self.pictures.push(Picture {
            character,
            source,
            alt,
            target,
            snapshot,
        });
        if block {
            self.separate(2);
        }
    }
}
impl Picture {
    fn rect(&self, output: &egui::text_edit::TextEditOutput) -> egui::Rect {
        artwork_rect(output, self.character, self.snapshot.size)
    }
    pub fn paint(
        &self,
        ui: &egui::Ui,
        output: &egui::text_edit::TextEditOutput,
        palette: theme::Palette,
    ) {
        let rect = self.rect(output);
        if !ui.is_rect_visible(rect) {
            return;
        }
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        if let Some(texture) = &self.snapshot.texture {
            painter.image(
                texture.id(),
                rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                egui::Color32::WHITE,
            );
        } else {
            painter.rect(
                rect,
                4.,
                palette.inset_fill(palette.raised),
                Stroke::new(1_f32, palette.muted),
                egui::StrokeKind::Inside,
            );
            let label = if self.snapshot.error.is_some() {
                "Image unavailable"
            } else {
                "Loading image…"
            };
            let text = if self.alt.is_empty() {
                label.into()
            } else {
                format!("{label}\n{}", self.alt)
            };
            let galley = ui.fonts_mut(|fonts| {
                fonts.layout(
                    text,
                    egui::TextStyle::Body.resolve(ui.style()),
                    palette.muted,
                    (rect.width() - 16.).max(1.),
                )
            });
            painter.galley(rect.min + egui::vec2(8., 8.), galley, palette.muted);
        }
    }
    pub fn interact(
        &self,
        ui: &mut egui::Ui,
        output: &egui::text_edit::TextEditOutput,
        images: &mut images::State,
    ) {
        let rect = self.rect(output);
        if !ui.is_rect_visible(rect) {
            return;
        }
        let response = ui.interact(
            rect,
            output.response.id.with(("image", self.character)),
            egui::Sense::click(),
        );
        if let Ok(path) = &self.target {
            images.visible(path);
            crate::app::ui_probe::value(ui, "agent-image", &response, path);
            if self.snapshot.texture.is_some() {
                crate::app::ui_probe::value(ui, "agent-image-ready", &response, path);
                if response.clicked() {
                    images.open = Some(path.clone());
                }
                crate::keyboard::target(ui, "Open image", &response);
            } else if self.snapshot.error.is_some() {
                crate::app::ui_probe::value(ui, "agent-image-error", &response, path);
            }
            crate::keyboard::context_menu(&response, |ui| {
                if crate::keyboard::button(ui, "Open image").clicked() {
                    images.open = Some(path.clone());
                    ui.close();
                }
                let reload = ui.add_enabled(
                    !self.snapshot.pending,
                    crate::keyboard::Button::new("Reload image"),
                );
                crate::app::ui_probe::button(ui, "agent-image-reload", &reload);
                if reload.clicked() {
                    images.reload(path);
                    ui.close();
                }
                if crate::keyboard::button(ui, "Copy image path").clicked() {
                    ui.ctx().copy_text(path.clone());
                    ui.close();
                }
            });
        }
        response.on_hover_text(match &self.snapshot.error {
            Some(error) => error.clone(),
            None => format!(
                "{}\nClick to open the full image",
                self.target.as_ref().map(String::as_str).unwrap_or_default()
            ),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_copy_keeps_reference_targets_and_literal_math_and_ignores_fenced_examples() {
        let ctx = egui::Context::default();
        let mut images = images::State::default();
        images.begin("/project");
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for (source, expected) in [
                    (
                        "![Plot λ][plot]\n\n[plot]: <plots/result one.png> \"A plot\"",
                        "![Plot λ](<plots/result one.png> \"A plot\")",
                    ),
                    (
                        "![Cost $x$ and \\(y\\)](plot.png)",
                        "![Cost $x$ and \\(y\\)](plot.png)",
                    ),
                ] {
                    let layout = layout_with_previews(
                        ui,
                        source,
                        theme::Palette::default(),
                        Some(&mut images),
                        None,
                    );
                    assert_eq!(layout.copy(0..usize::MAX), expected);
                    assert_eq!(layout.pictures.len(), 1);
                    assert!(layout.formulas.is_empty());
                }
                let source = "```markdown\n![Example](never-read.png)\n```";
                let layout = layout_with_previews(
                    ui,
                    source,
                    theme::Palette::default(),
                    Some(&mut images),
                    None,
                );
                assert!(layout.pictures.is_empty());
                assert_eq!(layout.copy(0..usize::MAX), "![Example](never-read.png)");
            });
        });
    }

    #[test]
    fn pictures_keep_prose_math_and_code_in_one_selectable_buffer_at_every_width() {
        let ctx = egui::Context::default();
        let source = "**Before** $x$.\n\n![Plot λ](plots/result%20one.png)\n\nAfter `code`.\n\n![Blocked](https://example.com/no.png)";
        let expected = "Before $x$.\n\n![Plot λ](plots/result%20one.png)\n\nAfter code.\n\n![Blocked](https://example.com/no.png)";
        let mut images = images::State::default();
        for width in [1380., 640., 240., 120.] {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 1200.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        images.begin("/project");
                        let layout = layout_with_previews(
                            ui,
                            source,
                            theme::Palette::default(),
                            Some(&mut images),
                            None,
                        );
                        assert_eq!(layout.copy(0..usize::MAX), expected);
                        assert_eq!(layout.pictures.len(), 2);
                        let output = crate::app::agents::render_message_previews(
                            ui,
                            source,
                            theme::Palette::default(),
                            true,
                            Some(&mut images),
                            None,
                        );
                        for picture in &layout.pictures {
                            let rect = picture.rect(&output);
                            assert!(
                                rect.right() <= width,
                                "image overflow at {width}px: {rect:?}"
                            );
                            assert!(rect.height() <= 360.);
                        }
                        let requests = images.requests();
                        assert!(
                            requests
                                .iter()
                                .all(|(_, path)| path == "/project/plots/result one.png")
                        );
                    });
                },
            );
        }
    }
}
