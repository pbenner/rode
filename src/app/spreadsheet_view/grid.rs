//! Virtual two-dimensional grid and range-copy presentation.
use super::*;

#[derive(Default)]
pub(super) struct SheetView {
    pub widths: Vec<f32>,
    pub selected: Option<Selection>,
    pub scroll: egui::Vec2,
    pub feedback: String,
}
pub(super) fn copy_selection(sheet: &Sheet, selected: Option<Selection>) -> anyhow::Result<String> {
    let Some((a, b)) = selected else {
        return Ok(String::new());
    };
    let cells = (u64::from(a.0.abs_diff(b.0)) + 1) * (u64::from(a.1.abs_diff(b.1)) + 1);
    anyhow::ensure!(
        cells <= 1_000_000,
        "Selection exceeds one million cells; copy a smaller range."
    );
    let mut result = String::new();
    for row in a.0.min(b.0)..=a.0.max(b.0) {
        if row != a.0.min(b.0) {
            result.push('\n');
        }
        for col in a.1.min(b.1)..=a.1.max(b.1) {
            if col != a.1.min(b.1) {
                result.push('\t');
            }
            if let Some(cell) = sheet.cell(row, col) {
                anyhow::ensure!(
                    result
                        .len()
                        .saturating_add(cell.text.len())
                        .saturating_add(cell.text.matches('"').count() + 2)
                        <= 64 * 1024 * 1024,
                    "Copied text exceeds 64 MiB; copy a smaller range."
                );
                if cell.text.contains(['\t', '\n', '\r', '"']) {
                    result.push('"');
                    result.push_str(&cell.text.replace('"', "\"\""));
                    result.push('"');
                } else {
                    result.push_str(&cell.text);
                }
            }
        }
    }
    Ok(result)
}

pub(super) fn copy_to_clipboard(ui: &egui::Ui, sheet: &Sheet, state: &mut SheetView) {
    match copy_selection(sheet, state.selected) {
        Ok(text) => {
            state.feedback.clear();
            ui.ctx().copy_text(text);
        }
        Err(error) => state.feedback = error.to_string(),
    }
}

fn cell_menu(
    response: &egui::Response,
    sheet: &Sheet,
    state: &mut SheetView,
    editable: bool,
    actions: &mut super::Actions,
) {
    crate::keyboard::context_menu(response, |ui| {
        if editable {
            let edit = ui.add_enabled(
                state.selected.is_some(),
                crate::keyboard::Button::new("Edit cell…"),
            );
            ui_probe::button(ui, "csv-edit-cell-menu", &edit);
            if edit.clicked() {
                crate::keyboard::consume_activation(&edit);
                actions.edit = state.selected.map(|(_, cell)| cell);
                ui.close();
            }
        }
        let copy = ui.add_enabled(
            state.selected.is_some(),
            crate::keyboard::Button::new("Copy selection"),
        );
        ui_probe::button(ui, "spreadsheet-copy-menu", &copy);
        if copy.clicked() {
            copy_to_clipboard(ui, sheet, state);
            ui.close();
        }
    });
}

pub(super) struct Grid {
    pub id: u64,
    pub zoom: f32,
    pub height: f32,
    pub jump: Option<Position>,
    pub focus: bool,
    pub palette: theme::Palette,
    pub editable: bool,
}
pub(super) fn grid(
    ui: &mut egui::Ui,
    sheet: &Sheet,
    state: &mut SheetView,
    config: Grid,
    actions: &mut super::Actions,
) {
    let Grid {
        id,
        zoom,
        height,
        jump,
        focus,
        palette,
        editable,
    } = config;
    state.widths.resize(sheet.columns as usize, 140.);
    let row_height = (ui.text_style_height(&egui::TextStyle::Body) * zoom + 10.).max(22.);
    let gutter = 54.;
    let mut positions = vec![gutter];
    for width in &state.widths {
        positions.push(positions.last().unwrap() + width * zoom);
    }
    let size = egui::vec2(
        *positions.last().unwrap(),
        (sheet.rows + 1) as f32 * row_height,
    );
    let mut scroll = egui::ScrollArea::both()
        .id_salt((id, &sheet.name, "grid"))
        .max_height(height)
        .auto_shrink([false, false])
        .scroll_offset(state.scroll);
    if let Some((row, col)) = jump {
        state.scroll = egui::vec2(
            (positions[col as usize] - gutter).max(0.),
            row as f32 * row_height,
        );
        scroll = scroll.scroll_offset(state.scroll).animated(false);
    }
    let output = scroll.show_viewport(ui, |ui, viewport| {
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        ui_probe::button(ui, "spreadsheet-grid", &response);
        if focus {
            response.request_focus();
        }
        let canvas = rect.intersect(ui.clip_rect());
        let painter = ui.painter().with_clip_rect(canvas);
        painter.rect_filled(canvas, 0., egui::Color32::WHITE);
        let body =
            egui::Rect::from_min_max(canvas.min + egui::vec2(gutter, row_height), canvas.max);
        let painter = painter.with_clip_rect(body);
        let first = ((viewport.min.y / row_height).floor() as u32).saturating_sub(1);
        let last = ((viewport.max.y / row_height).ceil() as u32).min(sheet.rows);
        let first_col = positions
            .partition_point(|x| *x < viewport.min.x + gutter)
            .saturating_sub(1)
            .min(sheet.columns as usize);
        let last_col = positions
            .partition_point(|x| *x < viewport.max.x)
            .min(sheet.columns as usize);
        for row in first..last {
            for col in first_col..last_col {
                let cell_rect = egui::Rect::from_min_max(
                    rect.min + egui::vec2(positions[col], (row + 1) as f32 * row_height),
                    rect.min + egui::vec2(positions[col + 1], (row + 2) as f32 * row_height),
                );
                if !cell_rect.intersects(body) {
                    continue;
                }
                let cell = sheet.cell(row, col as u32);
                let fill = cell
                    .and_then(|cell| cell.background)
                    .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b))
                    .unwrap_or(egui::Color32::WHITE);
                painter.rect_filled(cell_rect, 0., fill);
                if state.selected.is_some_and(|(a, b)| {
                    row >= a.0.min(b.0)
                        && row <= a.0.max(b.0)
                        && col as u32 >= a.1.min(b.1)
                        && col as u32 <= a.1.max(b.1)
                }) {
                    painter.rect_filled(cell_rect, 0., palette.accent.gamma_multiply(0.18));
                    painter.rect_stroke(
                        cell_rect,
                        0.,
                        (1_f32, palette.accent),
                        egui::StrokeKind::Inside,
                    );
                }
                painter.rect_stroke(
                    cell_rect,
                    0.,
                    (0.5_f32, egui::Color32::from_gray(215)),
                    egui::StrokeKind::Inside,
                );
                if let Some(cell) = cell {
                    let color = cell
                        .foreground
                        .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b))
                        .unwrap_or(egui::Color32::BLACK);
                    let mut text = RichText::new(cell.text.chars().take(4096).collect::<String>())
                        .size(ui.text_style_height(&egui::TextStyle::Body) * zoom)
                        .color(color);
                    if cell.bold {
                        text = text.strong();
                    }
                    if cell.italic {
                        text = text.italics();
                    }
                    let galley = egui::WidgetText::from(text).into_galley(
                        ui,
                        Some(egui::TextWrapMode::Truncate),
                        (cell_rect.width() - 12.).max(1.),
                        egui::TextStyle::Body,
                    );
                    let x = if cell.numeric {
                        cell_rect.right() - 6. - galley.size().x
                    } else {
                        cell_rect.left() + 6.
                    };
                    painter.galley(
                        egui::pos2(x, cell_rect.center().y - galley.size().y / 2.),
                        galley,
                        color,
                    );
                }
                let hit = ui.interact(
                    cell_rect.intersect(body),
                    ui.id().with((row, col)),
                    Sense::click_and_drag(),
                );
                let address = spreadsheet::address(row, col as u32);
                ui_probe::button(ui, &format!("spreadsheet-cell:{address}"), &hit);
                if let Some(cell) = cell.filter(|cell| cell.text.len() < 64 * 1024) {
                    ui_probe::value(
                        ui,
                        &format!("spreadsheet-value:{address}"),
                        &hit,
                        &cell.text,
                    );
                }
                if hit.clicked() || hit.drag_started() {
                    if ui.input(|input| input.modifiers.shift)
                        && let Some((start, _)) = state.selected
                    {
                        state.selected = Some((start, (row, col as u32)));
                    } else {
                        state.selected = Some(((row, col as u32), (row, col as u32)));
                    }
                    response.request_focus();
                }
                if editable && hit.double_clicked() {
                    actions.edit = Some((row, col as u32));
                }
                if hit.hovered()
                    && ui.input(|input| input.pointer.primary_down())
                    && let Some((start, _)) = state.selected
                {
                    state.selected = Some((start, (row, col as u32)));
                }
                if hit.secondary_clicked() {
                    let cell = (row, col as u32);
                    if !state.selected.is_some_and(|(a, b)| {
                        row >= a.0.min(b.0)
                            && row <= a.0.max(b.0)
                            && cell.1 >= a.1.min(b.1)
                            && cell.1 <= a.1.max(b.1)
                    }) {
                        state.selected = Some((cell, cell));
                    }
                }
                cell_menu(&hit, sheet, state, editable, actions);
                if let Some(cell) = cell {
                    hit.on_hover_ui(|ui| {
                        ui.label(address);
                        ui.label(cell.text.chars().take(32768).collect::<String>());
                        if !cell.formula.is_empty() {
                            ui.label(format!(
                                "={}",
                                cell.formula.chars().take(8192).collect::<String>()
                            ));
                        }
                        if let Some(format) = &cell.number_format {
                            ui.label(format!(
                                "Format: {}",
                                format.chars().take(1024).collect::<String>()
                            ));
                        }
                    });
                }
            }
        }
        let painter = ui.painter().with_clip_rect(canvas);
        for col in first_col..last_col {
            let header = egui::Rect::from_min_max(
                egui::pos2(rect.left() + positions[col], canvas.top()),
                egui::pos2(rect.left() + positions[col + 1], canvas.top() + row_height),
            );
            painter.rect_filled(header, 0., egui::Color32::from_gray(240));
            let name = spreadsheet::address(0, col as u32)
                .trim_end_matches('1')
                .to_owned();
            painter.text(
                header.center(),
                egui::Align2::CENTER_CENTER,
                name,
                FontId::proportional(12. * zoom),
                egui::Color32::from_gray(70),
            );
            let resize = ui
                .interact(
                    egui::Rect::from_center_size(header.right_center(), egui::vec2(8., row_height)),
                    ui.id().with(("resize", col)),
                    Sense::drag(),
                )
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            ui_probe::button(ui, &format!("spreadsheet-resize:{col}"), &resize);
            if resize.dragged() {
                state.widths[col] = (state.widths[col]
                    + ui.input(|input| input.pointer.delta().x) / zoom)
                    .clamp(50., 800.);
            }
        }
        for row in first..last {
            let header = egui::Rect::from_min_size(
                egui::pos2(canvas.left(), rect.top() + (row + 1) as f32 * row_height),
                egui::vec2(gutter, row_height),
            );
            painter.rect_filled(header, 0., egui::Color32::from_gray(240));
            painter.text(
                header.center(),
                egui::Align2::CENTER_CENTER,
                (row + 1).to_string(),
                FontId::proportional(12. * zoom),
                egui::Color32::from_gray(70),
            );
        }
        painter.rect_filled(
            egui::Rect::from_min_size(canvas.min, egui::vec2(gutter, row_height)),
            0.,
            egui::Color32::from_gray(230),
        );
        cell_menu(&response, sheet, state, editable, actions);
        if editable && ui.is_enabled() && response.has_focus() {
            if ui.input_mut(|input| {
                input.consume_key(egui::Modifiers::NONE, Key::F2)
                    || input.consume_key(egui::Modifiers::NONE, Key::Enter)
            }) {
                actions.edit = state.selected.map(|(_, cell)| cell);
            }
            if let Some(redo) = ui.input_mut(|input| {
                if input.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::Z) {
                    Some(true)
                } else if input.consume_key(egui::Modifiers::COMMAND, Key::Z) {
                    Some(false)
                } else {
                    None
                }
            }) {
                actions.undo = Some(redo);
            }
        }
        if ui.is_enabled()
            && response.has_focus()
            && ui.input(|input| {
                input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::Copy))
            })
        {
            copy_to_clipboard(ui, sheet, state);
        }
    });
    state.scroll = output.state.offset;
}
