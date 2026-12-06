//! Compact file panes. Shared directory rows retain keyboard navigation; secondary
//! actions live in one menu and the primary copy action stays in a fixed footer.
use super::*;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Rename,
    Delete,
    Copy,
    Cut,
    Paste,
}

/// Native backends translate clipboard shortcuts into events without a Key.
/// Only call while this file list owns focus, leaving text fields untouched.
fn clipboard_action(input: &mut egui::InputState) -> Option<Action> {
    if let Some(index) = input.events.iter().position(|event| {
        matches!(
            event,
            egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_)
        )
    }) {
        return Some(match input.events.remove(index) {
            egui::Event::Copy => Action::Copy,
            egui::Event::Cut => Action::Cut,
            egui::Event::Paste(_) => Action::Paste,
            _ => unreachable!(),
        });
    }
    for (key, action) in [
        (Key::C, Action::Copy),
        (Key::X, Action::Cut),
        (Key::V, Action::Paste),
    ] {
        if input.consume_key(egui::Modifiers::COMMAND, key) {
            return Some(action);
        }
    }
    None
}

impl EditorApp {
    pub(super) fn transfer_pane_ui(&mut self, ui: &mut egui::Ui, side: Side, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        let generation = self.transfers.generation;
        let host_ready = self.transfer_host_endpoint().is_some();
        let project_ready = self.transfer_project_folder().is_some();
        let mut project = false;
        let can_transfer = self.transfer_endpoint(side).is_some()
            && self.transfer_endpoint(side.other()).is_some()
            && self.transfers.file_operation.is_none()
            && self.transfers.panes.iter().all(Pane::ready);
        let writable = self.dialog == Dialog::None && self.transfer_files_writable(side);
        let mut operation = None;
        let paste = self.transfers.clipboard.is_some() && writable;
        let local = self.transfers.panes[side].location == Location::Local;
        let mut location = None;
        let host = self.transfer_host_label();
        let mut browse = None;
        let mut create = None;
        let mut transfer = None;
        let mut folder_target = None;
        let mut list_rect = egui::Rect::NOTHING;
        ui.push_id(side.index(), |ui| {
            let pane = &mut self.transfers.panes[side];
            let selected = format!("{} selected", pane.selected.len());
            let height = layout::control_height(ui);
            let spacing = ui.spacing().item_spacing;
            let copy_width = text_button_width(ui, "Copy") + 16. + ui.spacing().icon_spacing;
            let move_width = text_button_width(ui, "Move");
            let selection_width = text_width(ui, &selected, egui::TextStyle::Body);
            let inline =
                copy_width + move_width + selection_width + 2. * spacing.x <= ui.available_width();
            let stacked = copy_width + move_width + spacing.x > ui.available_width();
            let footer_height = if inline {
                height
            } else {
                ui.text_style_height(&egui::TextStyle::Body).ceil()
                    + spacing.y
                    + height * if stacked { 2. } else { 1. }
                    + if stacked { spacing.y } else { 0. }
            } + 10.;
            egui::TopBottomPanel::bottom(ui.id().with("copy-actions"))
                .frame(egui::Frame::new())
                .exact_height(footer_height)
                .show_inside(ui, |ui| {
                    ui.add_space(5.);
                    let count = |ui: &mut egui::Ui| {
                        let response = ui
                            .add(
                                egui::Label::new(RichText::new(&selected).color(palette.muted))
                                    .truncate(),
                            )
                            .on_hover_text(&selected);
                        ui_probe::button(ui, &format!("transfer-selection:{side}"), &response);
                    };
                    let mut button = |ui: &mut egui::Ui, width, copying| {
                        let enabled = !pane.selected.is_empty()
                            && can_transfer
                            && (copying
                                || (writable
                                    && selected_entries(pane).len() == pane.selected.len()));
                        let response = ui
                            .add_enabled_ui(enabled, |ui| {
                                if copying {
                                    ui.add_sized(
                                        [width, height],
                                        IconButton::new(
                                            if side == Side::Left {
                                                Icon::ChevronRight
                                            } else {
                                                Icon::ChevronLeft
                                            },
                                            "Copy",
                                        )
                                        .truncate(),
                                    )
                                } else {
                                    ui.add_sized(
                                        [width, height],
                                        crate::keyboard::Button::new("Move").truncate(),
                                    )
                                }
                            })
                            .inner;
                        let name = match (copying, side) {
                            (true, Side::Left) => "transfer-upload",
                            (true, Side::Right) => "transfer-download",
                            (false, Side::Left) => "transfer-move:0",
                            (false, Side::Right) => "transfer-move:1",
                        };
                        ui_probe::button(ui, name, &response);
                        if response.clicked() {
                            transfer = Some(if copying {
                                copy::Mode::Copy
                            } else {
                                copy::Mode::Move
                            });
                        }
                    };
                    if inline {
                        ui.horizontal(|ui| {
                            button(ui, copy_width, true);
                            button(ui, move_width, false);
                            count(ui);
                        });
                    } else {
                        count(ui);
                        if stacked {
                            button(ui, ui.available_width(), true);
                            button(ui, ui.available_width(), false);
                        } else {
                            ui.horizontal(|ui| {
                                let spare =
                                    (ui.available_width() - copy_width - move_width - spacing.x)
                                        .max(0.)
                                        * 0.5;
                                button(ui, copy_width + spare, true);
                                button(ui, move_width + spare, false);
                            });
                        }
                    }
                });
            // All three rows share one field column and one action column.
            // Measure once, so theme metrics and narrow panes cannot stagger
            // the location, path and filter edges independently.
            let control = egui::vec2(height.max(24.), height);
            let actions_width = 2. * control.x + spacing.x;
            let field_width = (ui.available_width() - actions_width - spacing.x).max(1.);
            ui.horizontal(|ui| {
                // ComboBox::width is a minimum. Its containing UI must also
                // constrain long host labels to the shared field column.
                ui.allocate_ui_with_layout(
                    egui::vec2(field_width, height),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().interact_size.y = height;
                        let label = if local {
                            "This computer".to_owned()
                        } else {
                            format!("SSH · {host}")
                        };
                        let selector = crate::keyboard::ComboBox::new(
                            ("transfer-location", side.index()),
                            "Pane location",
                        )
                        .selected_text(&label)
                        .width(field_width)
                        .truncate()
                        .show_ui(ui, |ui| {
                            for (value, label, name, enabled) in [
                                (Location::Local, "This computer", "local", true),
                                (Location::Ssh, host.as_str(), "ssh", host_ready),
                            ] {
                                let button =
                                    ui.add_enabled(enabled, crate::keyboard::Button::new(label));
                                ui_probe::button(
                                    ui,
                                    &format!("transfer-location-{name}:{side}"),
                                    &button,
                                );
                                if button.clicked() {
                                    location = Some(value);
                                    ui.close();
                                }
                            }
                        });
                        ui_probe::button(
                            ui,
                            &format!("transfer-location:{side}"),
                            &selector.response.on_hover_text(label),
                        );
                    },
                );
                let button = ui.add_enabled(
                    project_ready,
                    IconButton::toolbar(Icon::Workspace, "Current project folder")
                        .min_size(control),
                );
                ui_probe::button(ui, &format!("transfer-project:{side}"), &button);
                project = button.clicked();
                let icon_id = ui.next_auto_id().with("folder-actions-icon");
                let button = egui::Button::new(egui::Atom::custom(icon_id, egui::Vec2::splat(16.)))
                    .min_size(control);
                let (response, _) =
                    crate::keyboard::MenuButton::from_button(button, "Folder actions")
                        .frame(false)
                        .ui(ui, |ui| {
                            if crate::keyboard::button(ui, "Home").clicked() {
                                browse = Some("~".into());
                                ui.close();
                            }
                            if crate::keyboard::button(ui, "Refresh").clicked() {
                                browse = Some(pane.browser.directory.clone());
                                ui.close();
                            }
                            if let Some(action) = pane_actions(ui, pane, side, writable, paste) {
                                operation = Some((action, selected_entries(pane)));
                            }
                        });
                ui_probe::button(ui, &format!("transfer-actions:{side}"), &response);
                Icon::More.paint(
                    ui.painter(),
                    egui::Rect::from_center_size(response.rect.center(), egui::Vec2::splat(16.)),
                    palette.muted,
                );
            });
            ui.add_space(3.);
            ui.horizontal(|ui| {
                let path = ui.add_sized(
                    [field_width, height],
                    crate::keyboard::named(
                        "Folder path",
                        crate::text_edit::TextEdit::singleline(&mut pane.browser.location)
                            .desired_width(f32::INFINITY),
                    ),
                );
                ui_probe::button(ui, &format!("transfer-path:{side}"), &path);
                ui_probe::value(
                    ui,
                    &format!("transfer-path:{side}-value"),
                    &path,
                    &pane.browser.location,
                );
                let up = ui.add_enabled(
                    !pane.browser.loading,
                    IconButton::toolbar(Icon::ChevronUp, "Parent folder").min_size(control),
                );
                ui_probe::button(ui, &format!("transfer-Up:{side}"), &up);
                if up.clicked() {
                    browse = Some(file_browser::parent(&pane.browser.directory));
                }
                let go = ui.add_enabled(
                    !pane.browser.loading,
                    IconButton::toolbar(Icon::ChevronRight, "Go to folder").min_size(control),
                );
                ui_probe::button(ui, &format!("transfer-Go:{side}"), &go);
                if go.clicked() || path.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    browse = Some(pane.browser.location.clone());
                }
            });
            let query = ui
                .horizontal(|ui| {
                    let query = ui.add_sized(
                        [field_width, height],
                        crate::keyboard::named(
                            "Filter files",
                            crate::text_edit::TextEdit::singleline(&mut pane.query)
                                .hint_text("Filter files…")
                                .desired_width(f32::INFINITY),
                        ),
                    );
                    for (view, icon, label, name) in [
                        (file_browser::View::List, Icon::List, "List view", "list"),
                        (file_browser::View::Icons, Icon::Grid, "Icon view", "icons"),
                    ] {
                        let button = ui.add(
                            IconButton::toolbar(icon, label)
                                .min_size(control)
                                .selected(pane.view == view),
                        );
                        ui_probe::button(ui, &format!("transfer-view-{name}:{side}"), &button);
                        if button.clicked() {
                            pane.view = view;
                        }
                    }
                    query
                })
                .inner;
            ui_probe::button(ui, &format!("transfer-filter:{side}"), &query);
            ui_probe::button(
                ui,
                &format!("transfer-view:{side}:{}", pane.view.id()),
                &query,
            );
            ui_probe::value(
                ui,
                &format!("transfer-filter:{side}-value"),
                &query,
                &pane.query,
            );
            if pane.creating {
                ui.horizontal_wrapped(|ui| {
                    let name = ui.add_sized(
                        [
                            (ui.available_width()
                                - text_button_width(ui, "Create")
                                - ui.spacing().item_spacing.x)
                                .max(20.),
                            layout::control_height(ui),
                        ],
                        crate::keyboard::named(
                            "New folder name",
                            crate::text_edit::TextEdit::singleline(&mut pane.new_folder)
                                .hint_text("Folder name"),
                        ),
                    );
                    ui_probe::button(ui, &format!("transfer-folder-name:{side}"), &name);
                    let create_button = ui.add_enabled(
                        explorer::valid_name(&pane.new_folder) && writable,
                        crate::keyboard::Button::new("Create"),
                    );
                    ui_probe::button(
                        ui,
                        &format!("transfer-folder-create:{side}"),
                        &create_button,
                    );
                    if create_button.clicked() {
                        create = Some(
                            std::path::Path::new(&pane.browser.directory)
                                .join(&pane.new_folder)
                                .to_string_lossy()
                                .into(),
                        );
                        pane.creating = false;
                        pane.new_folder.clear();
                    }
                });
            }
            if pane.browser.loading {
                ui.spinner();
            } else if pane.ready() {
                ui_probe::button(ui, &format!("transfer-ready:{side}"), &ui.response());
                ui_probe::button(
                    ui,
                    &format!("transfer-listing:{side}:{}", pane.browser.token),
                    &ui.response(),
                );
                ui_probe::value(
                    ui,
                    &format!("transfer-directory:{side}"),
                    &ui.response(),
                    &pane.browser.directory,
                );
            }
            if let Some(error) = &pane.browser.error {
                ui.colored_label(palette.error, error);
            }
            ui.add_space(3.);
            list_rect = ui.available_rect_before_wrap();
            let query = pane.query.to_lowercase();
            let entries: Vec<_> = pane
                .browser
                .entries
                .iter()
                .filter(|entry| entry.name.to_lowercase().contains(&query))
                .cloned()
                .collect();
            let ready = pane.ready();
            let selected = &pane.selected;
            let pane_entries = &pane.browser.entries;
            let mut context_selection = None;
            let token = pane.browser.token;
            let directory = &pane.browser.directory;
            let mut on_row = |ui: &mut egui::Ui, entry: &Entry, response: &egui::Response| {
                if response.secondary_clicked() && !selected.contains(&entry.path) {
                    context_selection = Some(entry.path.clone());
                }
                response.context_menu(|ui| {
                    let entries = if selected.contains(&entry.path) {
                        pane_entries
                            .iter()
                            .filter(|entry| selected.contains(&entry.path))
                            .cloned()
                            .collect()
                    } else {
                        vec![entry.clone()]
                    };
                    if let Some(action) = file_actions(ui, side, &entries, writable, paste) {
                        operation = Some((action, entries));
                    }
                    ui.separator();
                    if crate::keyboard::button(ui, "Copy path").clicked() {
                        ctx.copy_text(entry.path.clone());
                        ui.close();
                    }
                });
                if ready && response.drag_started() {
                    let mut paths = if selected.contains(&entry.path) {
                        selected.iter().cloned().collect::<Vec<_>>()
                    } else {
                        vec![entry.path.clone()]
                    };
                    paths.sort();
                    response.dnd_set_drag_payload(drag::Files {
                        side,
                        generation,
                        token,
                        directory: directory.clone(),
                        paths,
                    });
                }
                if entry.dir && response.contains_pointer() {
                    folder_target = Some(entry.path.clone());
                    if egui::DragAndDrop::has_payload_of_type::<drag::Files>(ctx)
                        || ui.input(|i| !i.raw.hovered_files.is_empty())
                    {
                        ui.painter().rect_stroke(
                            response.rect.shrink(1.),
                            5,
                            Stroke::new(1.5_f32, palette.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
            };
            let background =
                ui.interact(list_rect, ui.id().with("folder-background"), Sense::click());
            let choice = file_browser::rows_with_options(
                ui,
                &format!("transfer-rows:{side}"),
                &entries,
                pane.hidden,
                &mut pane.list,
                &pane.query,
                (0, false),
                None,
                ready,
                file_browser::RowOptions {
                    height: Some(list_rect.height().max(1.)),
                    checked: Some(&pane.selected),
                    icons: true,
                    view: pane.view,
                    on_row: Some(&mut on_row),
                },
            );
            background.context_menu(|ui| {
                if let Some(action) =
                    file_actions(ui, side, &selected_entries(pane), writable, paste)
                {
                    operation = Some((action, selected_entries(pane)));
                }
            });
            if let Some(path) = context_selection {
                pane.selected = HashSet::from([path]);
            }
            let host = ui.make_persistent_id((format!("transfer-rows:{side}"), "focus"));
            if ready && !egui::Popup::is_any_open(ctx) && ctx.memory(|m| m.has_focus(host)) {
                let action = if let Some(action) = ui.input_mut(clipboard_action) {
                    Some(action)
                } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Delete)) {
                    Some(Action::Delete)
                } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::F2)) {
                    Some(Action::Rename)
                } else {
                    None
                };
                if let Some(action) = action {
                    let mut entries = selected_entries(pane);
                    if entries.is_empty() && pane.selected.is_empty() && pane.list.navigated {
                        entries.extend(
                            pane.browser
                                .entries
                                .iter()
                                .filter(|entry| {
                                    (pane.hidden || !entry.name.starts_with('.'))
                                        && entry.name.to_lowercase().contains(&query)
                                })
                                .nth(pane.list.index)
                                .cloned(),
                        );
                    }
                    operation = Some((action, entries));
                }
            }
            match choice {
                Some(file_browser::Choice::Select(entry)) => {
                    if !pane.selected.insert(entry.path.clone()) {
                        pane.selected.remove(&entry.path);
                    }
                }
                Some(file_browser::Choice::Open(entry)) if entry.dir => browse = Some(entry.path),
                Some(file_browser::Choice::Open(entry)) => {
                    pane.selected.insert(entry.path);
                }
                Some(file_browser::Choice::Parent) => {
                    browse = Some(file_browser::parent(&pane.browser.directory))
                }
                None => {}
            }
            if entries
                .iter()
                .all(|entry| !pane.hidden && entry.name.starts_with('.'))
                && ready
            {
                ui.painter().with_clip_rect(list_rect).text(
                    list_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    if pane.query.is_empty() {
                        "Drop files here"
                    } else {
                        "No matching files"
                    },
                    FontId::proportional(13.),
                    palette.muted,
                );
            }
        });
        self.transfer_drop_ui(ui, side, list_rect, folder_target, ctx);
        if project {
            self.transfer_to_project(side);
            return;
        }
        if let Some(location) = location {
            self.transfer_location(side, location);
            return;
        }
        if let Some((action, entries)) = operation {
            match action {
                Action::Rename => {
                    self.transfer_file_form(side, operations::Action::Rename, entries)
                }
                Action::Delete => {
                    self.transfer_file_form(side, operations::Action::Delete, entries)
                }
                Action::Copy => self.transfer_copy(side, entries, copy::Mode::Copy, ctx),
                Action::Cut => self.transfer_copy(side, entries, copy::Mode::Move, ctx),
                Action::Paste => self.transfer_paste(side, ctx),
            }
        }
        if let Some(mode) = transfer {
            let paths = self.transfers.panes[side]
                .selected
                .iter()
                .cloned()
                .collect();
            let directory = self.transfers.panes[side.other()].browser.directory.clone();
            if let Some(from) = self.transfer_endpoint(side) {
                self.queue_files(
                    Intent {
                        from,
                        target: side.other(),
                        paths,
                        directory,
                        mode,
                    },
                    ctx,
                );
            }
        }
        if let Some(path) = create {
            self.transfer_list(
                side,
                self.transfers.panes[side].browser.directory.clone(),
                Some(path),
                ctx,
            );
        }
        if let Some(path) = browse {
            self.transfer_list(side, path, None, ctx);
        }
    }
}

fn pane_actions(
    ui: &mut egui::Ui,
    pane: &mut Pane,
    side: Side,
    writable: bool,
    paste: bool,
) -> Option<Action> {
    crate::keyboard::checkbox(ui, &mut pane.hidden, "Show hidden files");
    ui.separator();
    for label in [
        "Select all",
        "Clear selection",
        "Select this folder",
        "New folder…",
    ] {
        let response = ui.add_enabled(
            label != "New folder…" || writable,
            crate::keyboard::Button::new(label),
        );
        if label == "New folder…" {
            ui_probe::button(ui, &format!("transfer-new-folder:{side}"), &response);
        }
        if response.clicked() {
            match label {
                "Select all" => {
                    pane.selected = pane
                        .browser
                        .entries
                        .iter()
                        .filter(|entry| {
                            (pane.hidden || !entry.name.starts_with('.'))
                                && entry
                                    .name
                                    .to_lowercase()
                                    .contains(&pane.query.to_lowercase())
                        })
                        .map(|entry| entry.path.clone())
                        .collect()
                }
                "Clear selection" => pane.selected.clear(),
                "Select this folder" if pane.ready() => {
                    pane.selected = HashSet::from([pane.browser.directory.clone()])
                }
                "New folder…" => pane.creating = !pane.creating,
                _ => {}
            }
            ui.close();
        }
    }
    ui.separator();
    file_actions(ui, side, &selected_entries(pane), writable, paste)
}

fn selected_entries(pane: &Pane) -> Vec<Entry> {
    pane.browser
        .entries
        .iter()
        .filter(|entry| pane.selected.contains(&entry.path))
        .cloned()
        .collect()
}

/// Folder and row menus expose the same selection rules and keyboard targets.
fn file_actions(
    ui: &mut egui::Ui,
    side: Side,
    entries: &[Entry],
    writable: bool,
    paste: bool,
) -> Option<Action> {
    let mut chosen = None;
    for (action, name, label) in [
        (Action::Copy, "copy", "Copy"),
        (Action::Cut, "cut", "Cut"),
        (Action::Paste, "paste", "Paste"),
        (Action::Rename, "rename", "Rename…"),
        (Action::Delete, "delete", "Delete…"),
    ] {
        let enabled = match action {
            Action::Copy => !entries.is_empty(),
            Action::Paste => paste,
            Action::Cut | Action::Delete => writable && !entries.is_empty(),
            Action::Rename => writable && entries.len() == 1,
        };
        let response = ui.add_enabled(enabled, crate::keyboard::Button::new(label));
        ui_probe::button(ui, &format!("transfer-{name}:{side}"), &response);
        if response.clicked() {
            chosen = Some(action);
            ui.close();
        }
    }
    chosen
}

/// Intrinsic widths follow the native button's font and padding, rather than a
/// pixel breakpoint that changes meaning with themes or interface typography.
fn text_width(ui: &egui::Ui, text: &str, style: egui::TextStyle) -> f32 {
    egui::WidgetText::from(text)
        .into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, style)
        .size()
        .x
        .ceil()
}
fn text_button_width(ui: &egui::Ui, text: &str) -> f32 {
    text_width(ui, text, egui::TextStyle::Button) + 2. * ui.spacing().button_padding.x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_commands_accept_native_events_without_key_presses() {
        let ctx = egui::Context::default();
        for (event, expected) in [
            (egui::Event::Copy, Action::Copy),
            (egui::Event::Cut, Action::Cut),
            (egui::Event::Paste("paths".into()), Action::Paste),
        ] {
            let mut action = None;
            let _ = ctx.run(
                egui::RawInput {
                    events: vec![event],
                    ..Default::default()
                },
                |ctx| {
                    action = ctx.input_mut(clipboard_action);
                    assert!(ctx.input_mut(clipboard_action).is_none());
                },
            );
            assert!(action == Some(expected));
        }
    }
}
