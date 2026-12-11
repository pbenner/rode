//! Shared panel widgets with provider-scoped identities and responsive layout.
use super::*;

pub(super) fn render_chart(
    ui: &mut egui::Ui,
    panel_id: &str,
    chart_views: &mut BTreeMap<String, chart::View>,
    plot: &protocol::Chart,
    palette: theme::Palette,
    available_height: f32,
) {
    // The entire chart, including its toolbar, keeps its identity when moved
    // between sections. Provider identity isolates equal chart keys in panels.
    ui.scope_builder(
        egui::UiBuilder::new().id(("extension-chart-root", panel_id, &plot.key)),
        |ui| {
            ui.add_space(12.);
            ui.strong(&plot.title);
            ui.horizontal_wrapped(|ui| {
                ui.weak(&plot.subtitle);
                if let Some(last) = plot.series.bars.last() {
                    ui.weak(format!("· Last bar: {} UTC", chart::date(last.at, true)));
                }
            });
            let view = chart_views.entry(plot.key.clone()).or_default();
            ui.horizontal_wrapped(|ui| {
                for (name, label) in [
                    ("out", "−"),
                    ("in", "+"),
                    ("left", "←"),
                    ("right", "→"),
                    ("reset", "Reset view"),
                ] {
                    let button = keyboard::button(ui, label);
                    ui_probe::button(ui, &format!("extension-chart:{}:{name}", plot.key), &button);
                    if button.clicked() {
                        match name {
                            "out" => view.zoom(1.4, 0.5, plot.series.bars.len()),
                            "in" => view.zoom(1. / 1.4, 0.5, plot.series.bars.len()),
                            "left" => view.pan(-0.2),
                            "right" => view.pan(0.2),
                            _ => *view = Default::default(),
                        }
                    }
                }
                ui.weak("Wheel: zoom · Drag: pan · Focus chart: + / −, ← / →, Home");
            });
            let height = available_height.clamp(180., 520.);
            chart::show(ui, plot, view, palette, height);
        },
    );
}

/// Preferences are upper bounds; narrow panels always wrap without overflow.
fn metric_columns(width: f32, count: usize, preferred: Option<u8>) -> usize {
    ((width / 260.).floor() as usize)
        .max(1)
        .min(usize::from(preferred.unwrap_or(4).clamp(1, 4)))
        .min(count.max(1))
}

pub(super) fn render_metrics(
    ui: &mut egui::Ui,
    id: &str,
    view: &View,
    palette: theme::Palette,
) -> Vec<egui::Rect> {
    let layout = view.layout.unwrap_or_default();
    let compact = layout.metric_density == protocol::MetricDensity::Compact
        || (layout.metric_density == protocol::MetricDensity::Auto && !view.charts.is_empty());
    let has_progress = view.metrics.iter().any(|metric| metric.progress.is_some());
    let columns = metric_columns(
        ui.available_width(),
        view.metrics.len(),
        layout.metric_columns,
    );
    let width = ((ui.available_width() - ui.spacing().item_spacing.x * (columns - 1) as f32)
        / columns as f32)
        .clamp(
            1.,
            if layout.metric_columns.is_some() {
                f32::INFINITY
            } else {
                360.
            },
        );
    let text_width = (width - layout::card_frame(palette).total_margin().sum().x).max(1.);
    let value_font = egui::FontId::proportional(if compact { 20. } else { 24. });
    let label_height = view
        .metrics
        .iter()
        .map(|m| {
            egui::WidgetText::from(RichText::new(&m.label).color(palette.muted))
                .into_galley(
                    ui,
                    Some(egui::TextWrapMode::Wrap),
                    text_width,
                    egui::TextStyle::Body,
                )
                .size()
                .y
        })
        .fold(0_f32, f32::max);
    // RichText::strong selects a potentially different font; measure that galley too.
    let value_height = view
        .metrics
        .iter()
        .map(|m| {
            egui::WidgetText::from(RichText::new(&m.value).font(value_font.clone()).strong())
                .into_galley(
                    ui,
                    Some(egui::TextWrapMode::Wrap),
                    text_width,
                    egui::TextStyle::Body,
                )
                .size()
                .y
        })
        .fold(0_f32, f32::max);
    let mut cards = vec![];
    for row in view.metrics.chunks(columns) {
        ui.horizontal_top(|ui| {
            for metric in row {
                ui.allocate_ui_with_layout(
                    egui::vec2(width, 0.),
                    Layout::top_down(Align::Min),
                    |ui| {
                        let frame = layout::card_frame(palette).show(ui, |ui| {
                            ui.set_width(text_width);
                            if compact {
                                ui.spacing_mut().item_spacing.y =
                                    ui.spacing().item_spacing.y.min(4.);
                            }

                            ui.set_min_height(if compact { 48. } else { 72. });
                            ui.allocate_ui_with_layout(
                                egui::vec2(text_width, label_height),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_min_height(label_height);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&metric.label).color(palette.muted),
                                        )
                                        .wrap(),
                                    );
                                },
                            );
                            ui.allocate_ui_with_layout(
                                egui::vec2(text_width, value_height),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_min_height(value_height);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&metric.value)
                                                .font(value_font.clone())
                                                .strong(),
                                        )
                                        .wrap(),
                                    );
                                },
                            );
                            let progress_height = if compact {
                                (ui.spacing().interact_size.y * 0.6).max(16.)
                            } else {
                                ui.spacing().interact_size.y
                            };
                            if let Some(progress) = metric.progress {
                                ui.add(
                                    egui::ProgressBar::new(progress)
                                        .desired_height(progress_height)
                                        .show_percentage(),
                                );
                            } else if has_progress {
                                ui.allocate_space(egui::vec2(0., progress_height));
                            }
                        });
                        ui_probe::button(
                            ui,
                            &format!(
                                "extension-metric:{id}:{}",
                                if metric.key.is_empty() {
                                    cards.len().to_string()
                                } else {
                                    metric.key.clone()
                                }
                            ),
                            &frame.response,
                        );
                        cards.push(frame.response.rect);
                    },
                );
            }
        });
    }
    cards
}

/// Inputs and choice fields share focus registration, Enter submission and
/// value probes. They remain editable while a provider is doing I/O.
pub(super) fn render_fields(
    ui: &mut egui::Ui,
    state: &mut Instance,
    inline: bool,
    chosen: &mut Option<String>,
    section: Option<&[String]>,
) {
    let ready = state.ready() && state.confirm.is_none() && ui.is_enabled();
    let fields: Vec<_> = if let Some(keys) = section {
        keys.iter()
            .filter_map(|key| state.view.fields.iter().find(|field| &field.key == key))
            .collect()
    } else {
        state
            .view
            .fields
            .iter()
            .filter(|field| {
                field.inline == inline
                    && !state
                        .view
                        .sections
                        .iter()
                        .any(|section| section.fields.contains(&field.key))
            })
            .collect()
    };
    for field in fields {
        let builder = if state.view.content.is_empty() {
            egui::UiBuilder::new().id_salt((&state.id, &field.key))
        } else {
            egui::UiBuilder::new().id(("extension-field", &state.id, &field.key))
        };
        ui.scope_builder(builder, |ui| {
            if !inline {
                ui.label(&field.label);
            }
            let value = state
                .values
                .entry(field.key.clone())
                .or_insert_with(|| field.value.clone());
            let input_id = ui.id().with("input");
            let submit = field.submit.is_some()
                && !field.multiline
                && ready
                && ui.memory(|memory| memory.has_focus(input_id))
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Enter));
            let response = if field.choices.is_empty() {
                let input = if field.multiline {
                    crate::text_edit::TextEdit::multiline(value)
                } else {
                    crate::text_edit::TextEdit::singleline(value)
                };
                ui.add(keyboard::named(
                    &field.label,
                    input
                        .id(input_id)
                        .hint_text(&field.label)
                        .desired_width(if inline {
                            260_f32.min(ui.available_width())
                        } else {
                            f32::INFINITY
                        })
                        .char_limit(2048),
                ))
            } else {
                let selected = field
                    .choices
                    .iter()
                    .find(|c| c.value == *value)
                    .map(|c| c.label.as_str())
                    .unwrap_or(value);
                let response = egui::ComboBox::from_id_salt("choice")
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        for choice in &field.choices {
                            let response = keyboard::selectable_value(
                                ui,
                                value,
                                choice.value.clone(),
                                &choice.label,
                            );
                            ui_probe::value(
                                ui,
                                &format!("extension-choice:{}", field.key),
                                &response,
                                &choice.value,
                            );
                        }
                    })
                    .response;
                keyboard::field_target(ui, &field.label, &response);
                response
            };
            ui_probe::button(ui, &format!("extension-field:{}", field.key), &response);
            ui_probe::value(
                ui,
                &format!("extension-field:{}-value", field.key),
                &response,
                value,
            );
            if submit {
                ui.memory_mut(|m| {
                    m.move_focus(egui::FocusDirection::None);
                    m.request_focus(input_id);
                });
                *chosen = field.submit.clone();
            }
            ui.add_space(6.);
        });
    }
}
pub(super) fn action_button(
    ui: &mut egui::Ui,
    action: &Action,
    ready: bool,
    palette: theme::Palette,
    chosen: &mut Option<String>,
) {
    let mut button = keyboard::Button::new(&action.label).selected(action.selected);
    if action.primary {
        button = keyboard::Button::new(
            RichText::new(&action.label)
                .color(palette.background)
                .strong(),
        )
        .fill(palette.accent);
    }
    let response = ui.add_enabled(action.enabled && ready, button.truncate());
    ui_probe::button(ui, &format!("extension-action:{}", action.id), &response);
    if response.clicked() {
        keyboard::consume_activation(&response);
        *chosen = Some(action.id.clone());
    }
}
