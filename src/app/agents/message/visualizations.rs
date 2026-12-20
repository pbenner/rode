//! Inline browser artwork shares the transcript's selectable buffer and geometry.
use super::*;

pub(super) struct Placed {
    pub character: usize,
    pub source: String,
    position: usize,
    target: Result<String, String>,
    size: egui::Vec2,
}

impl Layout {
    pub(super) fn visualization(
        &mut self,
        ui: &egui::Ui,
        state: &mut super::super::visualizations::State,
        reference: &content::Visualization,
    ) {
        let target = state.target(&reference.path);
        let height = match &target {
            Ok(path) => state.reserve(path, reference.position),
            Err(_) => super::super::visualizations::DEFAULT_HEIGHT,
        };
        let width = ui
            .available_width()
            .min(ui.clip_rect().right() - ui.next_widget_position().x)
            .max(1.);
        let size = egui::vec2(width, height);
        let block = self.table.is_none();
        if block {
            self.separate(2);
        }
        let character = self.artwork_slot(ui, size.x, size.y + 8.);
        self.visualizations.push(Placed {
            character,
            source: reference.source.clone(),
            position: reference.position,
            target,
            size,
        });
        if block {
            self.separate(2);
        }
    }
}

impl Placed {
    pub fn interact(
        &self,
        ui: &mut egui::Ui,
        output: &egui::text_edit::TextEditOutput,
        palette: theme::Palette,
        state: &mut super::super::visualizations::State,
    ) {
        let rect = artwork_rect(output, self.character, self.size);
        if !ui.is_rect_visible(rect) {
            return;
        }
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(rect)
                .id_salt(("visualization", self.character)),
            |ui| match &self.target {
                Ok(path) => state.show(ui, path, self.position, palette),
                Err(error) => {
                    ui.colored_label(palette.error, error);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_visualizations_keep_their_artwork_inside_one_cell() {
        let ctx = egui::Context::default();
        let marker = "\u{e200}visualize\u{e202}{\"path\":\"plot.html\"}\u{e201}";
        let source = format!("| Plot | Description |\n| --- | --- |\n| {marker} | A plot |\n");
        let mut state = crate::app::agents::visualizations::State::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let layout = layout_with_previews(
                    ui,
                    &source,
                    theme::Palette::default(),
                    None,
                    Some(&mut state),
                );
                assert_eq!(layout.visualizations.len(), 1);
                assert_eq!(layout.tables.len(), 1);
                let cell = &layout.tables[0].rows[1].cells[0];
                assert!(!layout.job.text[cell.clone()].contains('\n'));
                assert!(layout.copy(0..usize::MAX).contains(marker));
            });
        });
    }

    #[test]
    fn embedded_slots_keep_prose_math_copy_and_narrow_layout_without_reading_files() {
        let ctx = egui::Context::default();
        let marker = "\u{e200}visualize\u{e202}{\"path\":\".visualizations/springs.html\"}\u{e201}";
        let source = format!("Before $x$.\n\n{marker}\n\nAfter `code`.");
        let mut state = crate::app::agents::visualizations::State::default();
        for width in [1380., 640., 240.] {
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
                        let layout = layout_with_previews(
                            ui,
                            &source,
                            theme::Palette::default(),
                            None,
                            Some(&mut state),
                        );
                        assert_eq!(layout.visualizations.len(), 1);
                        assert!(!layout.job.text.contains("visualize"));
                        assert_eq!(
                            layout.copy(0..usize::MAX),
                            format!("Before $x$.\n\n{marker}\n\nAfter code.")
                        );
                        assert!(layout.visualizations[0].size.x <= width);
                    });
                },
            );
        }
        assert!(
            state.requests().is_empty(),
            "Layout alone must not read offscreen files"
        );
    }
}
