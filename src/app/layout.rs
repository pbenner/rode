//! Shared presentation for tool pages and dialogs.
//!
//! Keep layout separate from controllers: these helpers own only spacing, reading
//! widths and themed surfaces. Callers retain scroll IDs, state and actions, so
//! docking a page never changes its identity or starts background work.
use crate::theme::Palette;
pub(super) use crate::theme::{
    card_frame, compact_control_height, control_height, dialog_frame, text_input,
};
use eframe::egui::{self, Align, Layout, RichText};

mod credentials;
pub(super) use credentials::{CredentialInput, forget_credentials};

pub(super) mod resize;

#[cfg(test)]
pub(super) mod tests;

/// Expanded settings need a complete boundary against the surrounding tool or
/// notebook, including on translucent backgrounds. Only the inset fill fades;
/// its neutral outline stays visible independently of focus and popup opacity.
pub(super) fn settings_frame(palette: Palette) -> egui::Frame {
    let metrics = palette.ui.unwrap_or_default();
    let border = palette
        .control_border
        .unwrap_or(palette.border)
        .lerp_to_gamma(palette.text, 0.35)
        .to_opaque();
    egui::Frame::new()
        .fill(palette.inset_fill(palette.raised))
        .stroke(egui::Stroke::new(metrics.border_width.max(1.5), border))
        .corner_radius(metrics.surface_radius)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .outer_margin(egui::Margin::symmetric(0, 4))
}

/// Width of a standard text button using the active font and control padding.
/// Path rows reserve this before sizing their editor so adjacent controls cannot overlap.
pub(super) fn button_width(ui: &egui::Ui, text: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let width = ui.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(text.into(), font, ui.visuals().text_color())
            .size()
            .x
    });
    (width + 2. * ui.spacing().button_padding.x).max(ui.spacing().interact_size.x)
}

/// Shared binary-unit labels for monitoring and file-transfer progress.
pub(super) fn bytes(value: u64) -> String {
    if value >= 1024 * 1024 * 1024 {
        format!("{:.1} GiB", value as f64 / 1073741824.)
    } else if value >= 1024 * 1024 {
        format!("{:.1} MiB", value as f64 / 1048576.)
    } else {
        format!("{:.1} KiB", value as f64 / 1024.)
    }
}

/// Shared fixed document header and full-width boundary above a scrolling canvas.
/// Callers own actions and optional rows; the surface never borrows cell/page scroll state.
pub(super) fn document_toolbar<R>(
    ui: &mut egui::Ui,
    palette: Palette,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let toolbar = egui::Frame::new()
        .fill(palette.panel)
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            contents(ui)
        });
    let (_, rule) = ui.allocate_space(egui::vec2(ui.available_width(), 6.));
    ui.painter().hline(
        rule.x_range(),
        rule.center().y,
        egui::Stroke::new(1.5_f32, palette.control_border.unwrap_or(palette.border)),
    );
    toolbar
}

/// A bounded pane with a separate gutter for its keyboard-focus outline.
///
/// Own the panel's normal padding inside its boundary, even when unfocused, so
/// focusing never moves controls. The content clip excludes that padding:
/// oversized widgets and their hover paint cannot cover the outline.
pub(super) struct PaneSurface {
    pub content: egui::Ui,
    pub outer: egui::Rect,
    outline: Option<egui::Rect>,
    painter: egui::Painter,
}

impl PaneSurface {
    const STROKE_WIDTH: f32 = 1.;

    pub fn new(ui: &mut egui::Ui, id: egui::Id) -> Self {
        // Use the remaining space, not max_rect: embedded tool windows have
        // already placed their tabs and toolbar in the same parent Ui.
        let available = ui.available_rect_before_wrap();
        let outer =
            egui::Rect::from_min_size(available.min, available.size().max(egui::Vec2::ZERO));
        let visible = clipped_rect(outer, ui.clip_rect());
        // Panels paint resize separators after their contents. Keep the entire
        // outline clear of those strokes and of fractional-DPI scissor rounding.
        let widgets = &ui.visuals().widgets;
        let separator_width = widgets
            .noninteractive
            .bg_stroke
            .width
            .max(widgets.hovered.fg_stroke.width)
            .max(widgets.active.fg_stroke.width);
        let edge_clearance = separator_width + 1. / ui.pixels_per_point();
        let outline = inset_rect(visible, egui::Vec2::splat(edge_clearance));
        // A complete rectangle needs room for both strokes and a visible
        // interior. Do not paint a degenerate line or dot in a collapsed pane.
        let minimum = 2. * Self::STROKE_WIDTH + 1. / ui.pixels_per_point();
        let outline =
            (outline.width() >= minimum && outline.height() >= minimum).then_some(outline);
        let clearance = edge_clearance + Self::STROKE_WIDTH + 2. / ui.pixels_per_point();
        let padding = crate::theme::PANEL_MARGIN;
        let inset =
            egui::vec2(padding.left as f32, padding.top as f32).max(egui::Vec2::splat(clearance));
        let inner = inset_rect(outer, inset);
        let content_clip = clipped_rect(inner, inset_rect(visible, egui::Vec2::splat(clearance)));
        let painter = ui.painter().with_clip_rect(visible);
        // Allocate the bounded surface, rather than letting child overflow
        // enlarge it and displace adjacent panes or preceding toolbar rows.
        ui.advance_cursor_after_rect(outer);
        let mut content = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(id)
                .max_rect(inner)
                .layout(Layout::top_down(Align::Min)),
        );
        content.set_clip_rect(content_clip);
        Self {
            content,
            outer,
            outline,
            painter,
        }
    }

    /// Paint inside the visible pane's reserved gutter and return the paint bounds.
    /// Collapsed or fully clipped panes have no drawable focus rectangle.
    pub fn focus_outline(&self, color: egui::Color32) -> Option<egui::Rect> {
        let outline = self.outline?;
        self.painter.rect_stroke(
            outline,
            0,
            egui::Stroke::new(Self::STROKE_WIDTH, color),
            egui::StrokeKind::Inside,
        );
        Some(outline)
    }
}

/// Normalize disjoint clips to a finite, empty rectangle instead of inverted bounds.
fn clipped_rect(rect: egui::Rect, clip: egui::Rect) -> egui::Rect {
    let intersection = rect.intersect(clip);
    if intersection.is_positive() {
        intersection
    } else {
        egui::Rect::from_min_size(rect.min, egui::Vec2::ZERO)
    }
}

/// Insets cannot invert tiny panes, including during native resize transitions.
fn inset_rect(rect: egui::Rect, inset: egui::Vec2) -> egui::Rect {
    rect.shrink2(inset.min(rect.size() / 2.))
}

/// A pane surface owns its padding. Its parent frame must leave that space to
/// the surface, so the focus outline follows the panel edge instead of forming
/// an inset box with controls crowded against its inner border.
pub(super) fn pane_frame(fill: egui::Color32) -> egui::Frame {
    crate::theme::frame(fill).inner_margin(0)
}

/// Paint a clipped label in a fixed cell. Callers attach tooltips to the returned response.
pub(super) fn bounded_label(
    ui: &mut egui::Ui,
    text: RichText,
    width: f32,
    height: f32,
) -> egui::Response {
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, height));
            ui.add(egui::Label::new(text).truncate())
        },
    )
    .inner
}

/// Maximum outer width for lists and forms, including the page's inner margin.
pub(super) const PAGE_WIDTH: f32 = 1000.;

/// Center a bounded, left-aligned page. The parent decides whether its content
/// scrolls; the available height is retained for pages with their own list scroller.
pub(super) fn page<R>(
    ui: &mut egui::Ui,
    max_width: f32,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.with_layout(Layout::top_down(Align::Center), |ui| {
        let width = ui.available_width().min(max_width).max(1.);
        ui.allocate_ui_with_layout(
            egui::vec2(width, ui.available_height()),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(width);
                egui::Frame::new()
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width().max(1.));
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                        contents(ui)
                    })
                    .inner
            },
        )
        .inner
    })
    .inner
}

/// Page heading and supporting text. Actions move below the title on narrow
/// surfaces; action order stays identical when a panel is detached or resized.
pub(super) fn header(
    ui: &mut egui::Ui,
    title: &str,
    description: &str,
    palette: Palette,
    actions: impl FnOnce(&mut egui::Ui),
) {
    if ui.available_width() >= 500. {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(title)
                    .size(palette.ui.unwrap_or_default().heading_size - 2.)
                    .strong()
                    .color(palette.heading_color()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), actions);
        });
    } else {
        ui.label(
            RichText::new(title)
                .size(palette.ui.unwrap_or_default().heading_size - 2.)
                .strong()
                .color(palette.heading_color()),
        );
        ui.horizontal(|ui| {
            ui.with_layout(
                Layout::right_to_left(Align::Center).with_main_wrap(true),
                actions,
            );
        });
    }
    if !description.is_empty() {
        subtitle(ui, description, palette);
    }
    ui.add_space(8.);
}

/// Heading for pages without toolbar actions.
pub(super) fn heading(ui: &mut egui::Ui, title: &str, description: &str, palette: Palette) {
    ui.label(
        RichText::new(title)
            .size(palette.ui.unwrap_or_default().heading_size - 2.)
            .strong()
            .color(palette.heading_color()),
    );
    subtitle(ui, description, palette);
    ui.add_space(8.);
}

/// Muted, wrapping secondary copy shared by pages, sections and empty states.
pub(super) fn subtitle(ui: &mut egui::Ui, text: &str, palette: Palette) {
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .size(palette.ui.unwrap_or_default().body_size - 1.)
                .color(palette.muted),
        )
        .wrap(),
    );
}

/// Reserve a readable label column in a form grid. Compact forms put the field
/// on the following row, retaining the same widget IDs and editing state.
pub(super) fn field_label(ui: &mut egui::Ui, text: &str, stacked: bool) {
    if stacked {
        ui.add(egui::Label::new(text).wrap());
        ui.end_row();
    } else {
        // Measure wrapped labels before Grid positions the cell. A nested UI
        // that grows after allocation shifts its text away from the input centre.
        let text = egui::WidgetText::from(text).into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            128.,
            egui::TextStyle::Body,
        );
        let height = control_height(ui).max(text.size().y.ceil());
        ui.add_sized([128., height], egui::Label::new(text).halign(Align::Min));
    }
}

/// Fill the available column with a themed card; the caller owns inter-card spacing.
pub(super) fn card<R>(
    ui: &mut egui::Ui,
    palette: Palette,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let mut frame = card_frame(palette);
    let fill = frame.fill;
    let background = palette.chrome.is_decorated().then(|| {
        frame.fill = egui::Color32::TRANSPARENT;
        frame.stroke.color = egui::Color32::TRANSPARENT;
        ui.painter().add(egui::Shape::Noop)
    });
    let result = frame.show(ui, |ui| {
        ui.set_width(ui.available_width().max(1.));
        contents(ui)
    });
    if let Some(background) = background {
        ui.painter().set(
            background,
            egui::Shape::Vec(palette.surface_shapes(result.response.rect.shrink(1.), Some(fill))),
        );
    }
    result
}

/// Group related controls with a section title and a consistent gap afterward.
pub(super) fn section<R>(
    ui: &mut egui::Ui,
    title: &str,
    palette: Palette,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let result = card(ui, palette, |ui| {
        ui.label(
            RichText::new(title)
                .size(palette.ui.unwrap_or_default().body_size + 1.)
                .strong()
                .color(palette.heading_color()),
        );
        ui.add_space(4.);
        contents(ui)
    })
    .inner;
    ui.add_space(12.);
    result
}

/// Explain an empty list with the same inset and typography as populated cards.
pub(super) fn empty(ui: &mut egui::Ui, title: &str, description: &str, palette: Palette) {
    card(ui, palette, |ui| {
        ui.add_space(12.);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(title).strong().color(palette.heading_color()));
            subtitle(ui, description, palette);
        });
        ui.add_space(12.);
    });
}
