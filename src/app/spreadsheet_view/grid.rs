//! Virtual two-dimensional grid and range-copy presentation.
use super::*;

fn contrast(a: egui::Color32, b: egui::Color32) -> f32 {
    let luminance = |color: egui::Color32| {
        let linear = egui::Rgba::from(color.to_opaque());
        0.2126 * linear.r() + 0.7152 * linear.g() + 0.0722 * linear.b()
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Retain workbook colors when readable on the resolved cell surface. Default
/// black fonts and unstyled cells follow the active theme instead of disappearing.
fn text_color(
    cell: &spreadsheet::Cell,
    background: egui::Color32,
    palette: theme::Palette,
) -> egui::Color32 {
    let preferred = cell
        .foreground
        .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b))
        .unwrap_or(palette.text);
    if contrast(preferred, background) >= 4.5 {
        return preferred;
    }
    [palette.text, egui::Color32::BLACK, egui::Color32::WHITE]
        .into_iter()
        .find(|color| contrast(*color, background) >= 4.5)
        .unwrap_or(palette.text)
}

fn paint_header(
    painter: &egui::Painter,
    rect: egui::Rect,
    label: String,
    zoom: f32,
    selected: bool,
    palette: theme::Palette,
) {
    painter.rect_filled(
        rect,
        0.,
        palette.inset_fill(if selected {
            palette.active
        } else {
            palette.raised
        }),
    );
    painter.rect_stroke(
        rect,
        0.,
        (0.5_f32, palette.border),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(12. * zoom),
        if selected {
            palette.text
        } else {
            palette.muted
        },
    );
}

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
    source: Option<&spreadsheet::delimited::Source>,
    actions: &mut super::Actions,
) {
    crate::keyboard::context_menu(response, |ui| {
        if let Some(url) = state
            .selected
            .and_then(|(_, cell)| sheet.cell(cell.0, cell.1))
            .and_then(spreadsheet::Cell::external_link)
        {
            let open = crate::keyboard::button(ui, "Open link");
            ui_probe::button(ui, "spreadsheet-open-link", &open);
            if open.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                ui.close();
            }
            let copy = crate::keyboard::button(ui, "Copy link address");
            ui_probe::button(ui, "spreadsheet-copy-link", &copy);
            if copy.clicked() {
                ui.ctx().copy_text(url.to_owned());
                ui.close();
            }
            ui.separator();
        }
        if let Some(source) = source {
            let edit = ui.add_enabled(
                state
                    .selected
                    .is_some_and(|(_, cell)| source.editable(cell.0, cell.1)),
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

pub(super) struct Grid<'a> {
    pub id: u64,
    pub zoom: f32,
    pub height: f32,
    pub jump: Option<Position>,
    pub focus: bool,
    pub palette: theme::Palette,
    pub source: Option<&'a spreadsheet::delimited::Source>,
}
pub(super) fn grid(
    ui: &mut egui::Ui,
    sheet: &Sheet,
    state: &mut SheetView,
    config: Grid<'_>,
    actions: &mut super::Actions,
) {
    let Grid {
        id,
        zoom,
        height,
        jump,
        focus,
        palette,
        source,
    } = config;
    let can_edit = |cell: Position| source.is_some_and(|source| source.editable(cell.0, cell.1));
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
        painter.rect_filled(canvas, 0., palette.inset_fill(palette.background));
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
                let background = cell
                    .and_then(|cell| cell.background)
                    .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b));
                let mut fill = background.unwrap_or(palette.background);
                let selected = state.selected.is_some_and(|(a, b)| {
                    row >= a.0.min(b.0)
                        && row <= a.0.max(b.0)
                        && col as u32 >= a.1.min(b.1)
                        && col as u32 <= a.1.max(b.1)
                });
                if selected {
                    fill = fill.lerp_to_gamma(palette.selection, 0.65);
                }
                if background.is_some() || selected {
                    painter.rect_filled(cell_rect, 0., fill);
                }
                painter.rect_stroke(
                    cell_rect,
                    0.,
                    if selected {
                        (1_f32, palette.accent)
                    } else {
                        (0.5_f32, palette.border)
                    },
                    egui::StrokeKind::Inside,
                );
                if let Some(cell) = cell {
                    let color = text_color(cell, fill, palette);
                    let mut text = RichText::new(cell.text.chars().take(4096).collect::<String>())
                        .size(ui.text_style_height(&egui::TextStyle::Body) * zoom)
                        .color(color);
                    if cell.bold {
                        text = text.strong();
                    }
                    if cell.italic {
                        text = text.italics();
                    }
                    if cell.external_link().is_some() {
                        text = text.underline();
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
                if let Some(url) = cell.and_then(spreadsheet::Cell::external_link) {
                    ui_probe::button(ui, &format!("spreadsheet-link:{address}"), &hit);
                    hit.clone()
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(if source.is_some() {
                            format!("Ctrl+click to open {url}")
                        } else {
                            url.to_owned()
                        });
                    if hit.clicked()
                        && !hit.double_clicked()
                        && ui.input(|input| {
                            !input.modifiers.shift
                                && !input.modifiers.alt
                                && (source.is_none() || input.modifiers.command)
                        })
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                }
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
                if can_edit((row, col as u32)) && hit.double_clicked() {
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
                cell_menu(&hit, sheet, state, source, actions);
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
            let selected = state
                .selected
                .is_some_and(|(a, b)| col as u32 >= a.1.min(b.1) && col as u32 <= a.1.max(b.1));
            let name = spreadsheet::address(0, col as u32)
                .trim_end_matches('1')
                .to_owned();
            paint_header(&painter, header, name, zoom, selected, palette);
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
            let selected = state
                .selected
                .is_some_and(|(a, b)| row >= a.0.min(b.0) && row <= a.0.max(b.0));
            paint_header(
                &painter,
                header,
                (row + 1).to_string(),
                zoom,
                selected,
                palette,
            );
        }
        painter.rect_filled(
            egui::Rect::from_min_size(canvas.min, egui::vec2(gutter, row_height)),
            0.,
            palette.inset_fill(palette.panel),
        );
        cell_menu(&response, sheet, state, source, actions);
        if source.is_some() && ui.is_enabled() && response.has_focus() {
            if ui.input_mut(|input| {
                input.consume_key(egui::Modifiers::NONE, Key::F2)
                    || input.consume_key(egui::Modifiers::NONE, Key::Enter)
            }) {
                actions.edit = state
                    .selected
                    .map(|(_, cell)| cell)
                    .filter(|cell| can_edit(*cell));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_changes_update_grid_surfaces_and_keep_workbook_text_readable() {
        let loaded = spreadsheet::load_csv(
            "name,value,fill,contrast\nsample,styled,automatic,low\n",
            spreadsheet::delimited::Options::default(),
            &Arc::new(crate::images::Budget::default()),
            &AtomicBool::new(false),
        )
        .unwrap();
        let mut sheet = loaded.book.sheets[0].clone();
        // A workbook's default black font must stay readable on a dark theme,
        // while deliberate red-on-white formatting keeps its original colors.
        sheet.data[1].cells[0].foreground = Some([0, 0, 0]);
        sheet.data[1].cells[1].foreground = Some([160, 0, 0]);
        sheet.data[1].cells[1].background = Some([255, 255, 255]);
        sheet.data[1].cells[2].background = Some([255, 255, 255]);
        sheet.data[1].cells[3].foreground = Some([255, 255, 255]);
        sheet.data[1].cells[3].background = Some([255, 255, 255]);
        let ctx = egui::Context::default();
        let mut state = SheetView::default();
        for theme in theme::Theme::builtins() {
            let palette = theme::Palette {
                background_opacity: 0.7,
                ..theme.palette
            };
            theme::install(&ctx, palette);
            for selected in [None, Some(((0, 0), (0, 0)))] {
                state.selected = selected;
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(640., 400.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            grid(
                                ui,
                                &sheet,
                                &mut state,
                                Grid {
                                    id: 1,
                                    zoom: 1.,
                                    height: 300.,
                                    jump: None,
                                    focus: false,
                                    palette,
                                    source: loaded.book.delimited.as_ref(),
                                },
                                &mut super::super::Actions::default(),
                            );
                        });
                    },
                );
                for fill in [
                    palette.inset_fill(palette.background),
                    palette.inset_fill(palette.raised),
                    palette.inset_fill(palette.panel),
                    egui::Color32::WHITE,
                ] {
                    assert!(
                        output.shapes.iter().any(|shape| matches!(
                            &shape.shape, egui::Shape::Rect(rect) if rect.fill == fill
                        )),
                        "{}: missing theme or workbook surface {fill:?}",
                        theme.id
                    );
                }
                for (value, background) in [
                    (
                        "name",
                        if selected.is_some() {
                            palette.background.lerp_to_gamma(palette.selection, 0.65)
                        } else {
                            palette.background
                        },
                    ),
                    ("sample", palette.background),
                    ("styled", egui::Color32::WHITE),
                    ("automatic", egui::Color32::WHITE),
                    ("low", egui::Color32::WHITE),
                ] {
                    let text = output
                        .shapes
                        .iter()
                        .find_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) if text.galley.text() == value => Some(text),
                            _ => None,
                        })
                        .unwrap();
                    let color = text
                        .override_text_color
                        .unwrap_or(text.galley.job.sections[0].format.color);
                    assert!(
                        contrast(color, background) >= 4.5,
                        "{}: unreadable {value}",
                        theme.id
                    );
                    if value == "styled" {
                        assert_eq!(color, egui::Color32::from_rgb(160, 0, 0));
                    }
                }
            }
        }
        assert_eq!(sheet.cell(1, 0).unwrap().foreground, Some([0, 0, 0]));
    }
}
