//! Native math widgets for CommonMark's dollar-delimited math events.
//! Both preview surfaces use the shared asynchronous, bounded chat renderer.
use crate::{
    app::{math, ui_probe},
    theme,
};
use eframe::egui::{self, Align, RichText};

/// Inline ink may extend beyond the prose line box. Reserve breathing room
/// between rows, without moving the prose baseline according to each formula.
#[derive(Default)]
pub(super) struct Spacing {
    pub above: f32,
    pub below: f32,
}

pub(super) fn spacing(ui: &egui::Ui, source: &str, font_size: f32) -> Spacing {
    let metrics = math::TextMetrics::new(ui.ctx(), egui::FontId::proportional(font_size));
    let mut extra = Spacing::default();
    for event in pulldown_cmark::Parser::new_ext(source, super::options()) {
        if let pulldown_cmark::Event::InlineMath(source) = event
            && let Some(formula) = math::cached(ui.ctx(), &source, false, font_size)
        {
            extra.above = extra.above.max(formula.baseline - metrics.baseline);
            extra.below = extra
                .below
                .max(formula.size.y - formula.baseline - metrics.descent());
        }
    }
    extra
}

#[cfg(test)]
mod tests;

/// Keep inline equations in the surrounding paragraph and center display math
/// on its own row. Wide equations fit the available line without changing aspect.
pub(super) fn ui(
    ui: &mut egui::Ui,
    source: &str,
    inline: bool,
    font_size: f32,
    palette: theme::Palette,
) {
    let width = ui.max_rect().width().min(ui.clip_rect().width()).max(1.);
    let draw = |ui: &mut egui::Ui| {
        let delimiter = if inline { "$" } else { "$$" };
        let literal = format!("{delimiter}{source}{delimiter}");
        if let Some(formula) = math::texture(ui.ctx(), source, !inline, font_size) {
            let scale = (width / formula.size.x.max(1.)).min(1.);
            let size = formula.size * scale;
            let image = egui::Image::new((formula.texture.id(), size)).tint(palette.text);
            let response = if inline {
                let metrics =
                    math::TextMetrics::new(ui.ctx(), egui::FontId::proportional(font_size));
                let (id, slot) = ui.allocate_space(egui::vec2(size.x, metrics.height));
                let top = slot.bottom() - metrics.descent() - formula.baseline * scale;
                let rect = egui::Rect::from_min_size(egui::pos2(slot.left(), top), size);
                image.paint_at(ui, rect);
                ui.expand_to_include_rect(rect);
                ui.interact(rect, id, egui::Sense::click())
            } else {
                ui.add(image.sense(egui::Sense::click()))
            }
            .on_hover_text(format!("{literal}\nClick or press Enter to copy LaTeX"));
            response.widget_info(|| {
                let mut info = egui::WidgetInfo::new(egui::WidgetType::Image);
                info.label = Some(literal.clone());
                info
            });
            let label = format!(
                "Copy LaTeX: {}",
                source.chars().take(80).collect::<String>()
            );
            crate::keyboard::target(ui, &label, &response);
            theme::button_focus(ui, &response, None);
            if response.clicked() {
                ui.ctx().copy_text(literal.clone());
            }
            ui_probe::button(
                ui,
                if inline {
                    "markdown-math-inline"
                } else {
                    "markdown-math-display"
                },
                &response,
            );
            response.context_menu(|ui| {
                let copy = crate::keyboard::button(ui, "Copy LaTeX");
                ui_probe::button(ui, "markdown-math-copy", &copy);
                if copy.clicked() {
                    ui.ctx().copy_text(literal);
                    ui.close();
                }
            });
        } else {
            // Pending, unsupported and oversized expressions remain readable.
            // A completed render invalidates document scroll geometry next pass.
            let response = ui.add(
                egui::Label::new(RichText::new(literal).monospace().color(palette.text)).wrap(),
            );
            ui_probe::button(ui, "markdown-math-source", &response);
        }
    };
    if inline {
        draw(ui);
    } else {
        ui.end_row();
        ui.allocate_ui_with_layout(
            egui::vec2(width, 0.),
            egui::Layout::top_down(Align::Center),
            |ui| {
                ui.set_min_width(width);
                draw(ui);
            },
        );
        ui.end_row();
    }
}
