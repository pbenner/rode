//! Shared native widgets for every executable panel provider.
use super::table::render_table;
use super::*;
mod widgets;
use widgets::{action_button, render_chart, render_fields, render_metrics};
#[cfg(test)]
mod tests;
impl EditorApp {
    pub(in crate::app) fn extension_panel_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let id = self.extension_panels.selected.clone();
        self.extension_panel_ui_for(&id, ui, ctx);
    }
    pub(in crate::app) fn extension_panel_ui_for(
        &mut self,
        id: &str,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
    ) {
        let palette = self.themes.active().palette;
        let Some(state) = self.extension_panels.instances.get_mut(id) else {
            return;
        };
        let title = if state.view.title.is_empty() {
            state
                .provider
                .as_ref()
                .map(|p| p.name.as_str())
                .unwrap_or("Extension panel")
        } else {
            &state.view.title
        };
        layout::heading(ui, title, &state.view.status, palette);
        if !state.error.is_empty() {
            ui.colored_label(palette.error, &state.error);
        }
        if state.busy.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Working…");
            });
        }
        let mut chosen = None;
        if state.view.content.is_empty() {
            ui.horizontal_wrapped(|ui| {
                render_fields(ui, state, true, &mut chosen, None);
                if state.view.fields.iter().any(|f| {
                    !f.inline
                        && !state
                            .view
                            .sections
                            .iter()
                            .any(|s| s.fields.contains(&f.key))
                }) {
                    let settings = keyboard::button(ui, "Settings");
                    ui_probe::button(ui, "extension-settings", &settings);
                    if settings.clicked() {
                        state.settings_open = !state.settings_open;
                    }
                }
                for action in state.view.actions.iter().filter(|a| {
                    !state
                        .view
                        .sections
                        .iter()
                        .any(|s| s.actions.contains(&a.id))
                }) {
                    action_button(ui, action, state.ready(), palette, &mut chosen);
                }
            });
        }
        if !state.view.message.is_empty() {
            ui.add(
                egui::Label::new(
                    RichText::new(&state.view.message).color(if state.view.error {
                        palette.error
                    } else {
                        palette.muted
                    }),
                )
                .wrap(),
            );
        }
        let available_height = ui.available_height();
        egui::ScrollArea::vertical()
            .id_salt(("extension-panel", &state.id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !state.view.content.is_empty() {
                    render_content(
                        ui,
                        state,
                        &state.view.content.clone(),
                        palette,
                        &mut chosen,
                        available_height,
                    );
                    return;
                }
                let content_top = ui.cursor().top();
                let _ = render_metrics(ui, &state.id, &state.view, palette);
                if state.settings_open
                    || state.view.metrics.is_empty() && state.view.charts.is_empty()
                {
                    render_fields(ui, state, false, &mut chosen, None);
                }
                for section in state.view.sections.clone() {
                    let _ = render_section(ui, state, &section, palette, &mut chosen);
                }
                for group in &state.view.action_groups {
                    ui.add_space(6.);
                    ui.horizontal_wrapped(|ui| {
                        ui.weak(&group.title);
                        for action in &group.actions {
                            action_button(ui, action, state.ready(), palette, &mut chosen);
                        }
                    });
                }
                for (index, table) in state.view.tables.iter().enumerate() {
                    if !state
                        .view
                        .sections
                        .iter()
                        .any(|s| s.tables.contains(&index))
                    {
                        render_table(ui, (&state.id, index), table, state.ready(), &mut chosen);
                    }
                }
                for plot in &state.view.charts {
                    render_chart(
                        ui,
                        &state.id,
                        &mut state.chart_views,
                        plot,
                        palette,
                        available_height - (ui.cursor().top() - content_top),
                    );
                }
                for link in &state.view.links {
                    let _ = render_link(ui, &state.id, link);
                }
            });
        state.sync_settings(
            self.extensions
                .registry
                .preferences
                .get(&state.id)
                .map(|p| &p.settings),
        );
        if let Some(id) = chosen.take() {
            if let Err(error) = state.activate(&id) {
                state.error = error.to_string();
            }
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        let mut confirmed = false;
        let was_confirming = state.confirm.is_some();
        if let Some(action) = state.confirm.as_ref().map(|c| c.action.clone()) {
            let response = egui::Modal::new(egui::Id::new("extension-confirm")).show(ctx, |ui| {
                ui.set_max_width(480.);
                ui.heading(&action.label);
                ui.add(egui::Label::new(action.confirm.as_deref().unwrap_or_default()).wrap());
                ui.horizontal(|ui| {
                    let cancel = keyboard::button(ui, "Cancel");
                    ui_probe::button(ui, "extension-confirm-cancel", &cancel);
                    if cancel.clicked() {
                        state.confirm = None;
                    }
                    let confirm = keyboard::button(ui, "Confirm");
                    ui_probe::button(ui, "extension-confirm-submit", &confirm);
                    if confirm.clicked() {
                        keyboard::consume_activation(&confirm);
                        confirmed = true;
                    }
                });
            });
            if response.should_close() {
                state.confirm = None;
            }
        }
        if confirmed && let Err(error) = state.confirm_action() {
            state.error = error.to_string();
        }
        if confirmed || was_confirming != state.confirm.is_some() {
            // A detached Cancel/Escape must also resume root-owned scheduling.
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }
}

fn render_link(ui: &mut egui::Ui, panel_id: &str, link: &protocol::Link) -> egui::Response {
    if link.key.is_empty() {
        return ui.hyperlink_to(&link.label, &link.url);
    }
    ui.scope_builder(
        egui::UiBuilder::new().id(("extension-link", panel_id, &link.key)),
        |ui| ui.hyperlink_to(&link.label, &link.url),
    )
    .inner
}

fn render_content(
    ui: &mut egui::Ui,
    state: &mut Instance,
    content: &[protocol::Content],
    palette: theme::Palette,
    chosen: &mut Option<String>,
    height: f32,
) {
    use protocol::Content;
    for item in content {
        match item {
            Content::Fields { keys } => render_fields(ui, state, false, chosen, Some(keys)),
            Content::Actions { keys } => {
                ui.horizontal_wrapped(|ui| {
                    for key in keys {
                        if let Some(action) = state.view.actions.iter().find(|a| &a.id == key) {
                            ui.scope_builder(
                                egui::UiBuilder::new().id((
                                    "extension-action",
                                    &state.id,
                                    &action.id,
                                )),
                                |ui| action_button(ui, action, state.ready(), palette, chosen),
                            );
                        }
                    }
                });
            }
            Content::Metrics { keys } => {
                let view = View {
                    layout: state.view.layout,
                    metrics: keys
                        .iter()
                        .filter_map(|key| {
                            state.view.metrics.iter().find(|m| &m.key == key).cloned()
                        })
                        .collect(),
                    ..Default::default()
                };
                let _ = render_metrics(ui, &state.id, &view, palette);
            }
            Content::Table { key } => {
                if let Some((index, table)) = state
                    .view
                    .tables
                    .iter()
                    .enumerate()
                    .find(|(_, t)| &t.key == key)
                {
                    render_table(ui, (&state.id, index), table, state.ready(), chosen);
                }
            }
            Content::Chart { key } => {
                if let Some(plot) = state.view.charts.iter().find(|c| &c.key == key) {
                    render_chart(ui, &state.id, &mut state.chart_views, plot, palette, height);
                }
            }
            Content::Link { key } => {
                if let Some(link) = state.view.links.iter().find(|l| &l.key == key) {
                    let _ = render_link(ui, &state.id, link);
                }
            }
            Content::ActionGroup { key } => {
                if let Some(group) = state.view.action_groups.iter().find(|g| &g.key == key) {
                    ui.horizontal_wrapped(|ui| {
                        ui.weak(&group.title);
                        for action in &group.actions {
                            ui.scope_builder(
                                egui::UiBuilder::new().id((
                                    "extension-action",
                                    &state.id,
                                    &action.id,
                                )),
                                |ui| action_button(ui, action, state.ready(), palette, chosen),
                            );
                        }
                    });
                }
            }
            Content::Section { key } => {
                if let Some(section) = state.view.sections.iter().find(|s| &s.key == key).cloned() {
                    let _ = render_section(ui, state, &section, palette, chosen);
                }
            }
        }
    }
}

fn section_body(
    ui: &mut egui::Ui,
    state: &mut Instance,
    section: &protocol::Section,
    palette: theme::Palette,
    chosen: &mut Option<String>,
) {
    if !section.description.is_empty() {
        ui.add(egui::Label::new(RichText::new(&section.description).color(palette.muted)).wrap());
    }
    if !section.content.is_empty() {
        render_content(ui, state, &section.content, palette, chosen, 300.);
        return;
    }
    for index in &section.tables {
        render_table(
            ui,
            (&state.id, *index),
            &state.view.tables[*index],
            state.ready(),
            chosen,
        );
    }
    render_fields(ui, state, false, chosen, Some(&section.fields));
    ui.horizontal_wrapped(|ui| {
        for id in &section.actions {
            if let Some(action) = state.view.actions.iter().find(|a| &a.id == id) {
                action_button(ui, action, state.ready(), palette, chosen);
            }
        }
    });
}

fn render_section(
    ui: &mut egui::Ui,
    state: &mut Instance,
    section: &protocol::Section,
    palette: theme::Palette,
    chosen: &mut Option<String>,
) -> Option<egui::CollapsingResponse<()>> {
    if !section.key.is_empty() {
        let builder =
            egui::UiBuilder::new().id(("extension-section-root", &state.id, &section.key));
        return ui
            .scope_builder(builder, |ui| {
                render_section_inner(ui, state, section, palette, chosen)
            })
            .inner;
    }
    render_section_inner(ui, state, section, palette, chosen)
}
fn render_section_inner(
    ui: &mut egui::Ui,
    state: &mut Instance,
    section: &protocol::Section,
    palette: theme::Palette,
    chosen: &mut Option<String>,
) -> Option<egui::CollapsingResponse<()>> {
    ui.add_space(12.);
    layout::card_frame(palette)
        .show(ui, |ui| {
            ui.set_width((ui.available_width() - 1.).max(0.));
            if section.collapsible {
                let initial = state
                    .section_defaults
                    .insert(ui.make_persistent_id(("extension-section", &state.id, &section.key)))
                    .then_some(section.default_open)
                    .flatten();
                let header = keyboard::CollapsingHeader::new(
                    RichText::new(&section.title).size(18.).strong(),
                )
                .id_salt(("extension-section", &state.id, &section.key))
                .default_open(section.default_open.unwrap_or(true))
                .open(initial)
                .show_unindented(ui, |ui| section_body(ui, state, section, palette, chosen));
                ui_probe::button(
                    ui,
                    &format!("extension-section:{}", section.key),
                    &header.header_response,
                );
                Some(header)
            } else {
                ui.label(RichText::new(&section.title).size(18.).strong());
                section_body(ui, state, section, palette, chosen);
                None
            }
        })
        .inner
}
