//! Native file dialog layout; browsing and file actions retain their existing host policies.
use super::*;

impl EditorApp {
    /// Render the shared file/folder picker and dispatch its explicit accepted path.
    pub(in crate::app) fn file_dialog(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        let top = ui.cursor().top();
        let save = is_save_dialog(&self.dialog);
        let repository = self.dialog == Dialog::GitRepository;
        if self.file_browser.needs_load {
            self.file_browser.needs_load = false;
            let directory = if repository {
                self.git_repository_start()
            } else if self.dialog == Dialog::BackgroundImage {
                self.background_image_directory()
            } else if is_save_dialog(&self.dialog) && self.dialog_input.starts_with('/') {
                parent(&self.dialog_input)
            } else {
                self.workspace
                    .as_ref()
                    .filter(|w| !desktop_dialog(&self.dialog) || w.remote.is_none())
                    .map(|w| w.root.clone())
                    .or_else(|| {
                        self.documents
                            .active()
                            .filter(|_| {
                                !desktop_dialog(&self.dialog)
                                    || self.workspace.as_ref().is_none_or(|w| w.remote.is_none())
                            })
                            .and_then(|d| d.path.as_deref())
                            .map(parent)
                    })
                    .unwrap_or_else(|| {
                        std::env::current_dir()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into()
                    })
            };
            if save && self.dialog_input.starts_with('/') {
                self.dialog_input = ssh::display_name(&self.dialog_input).into();
            }
            self.file_browser.directory = directory.clone();
            if let Some(entries) = self.explorer_state.directories.get(&directory).filter(|_| {
                self.dialog != Dialog::BackgroundImage
                    && (!desktop_dialog(&self.dialog)
                        || self.workspace.as_ref().is_none_or(|w| w.remote.is_none()))
            }) {
                self.file_browser.entries.clone_from(entries);
            }
            self.browse_files(directory, ctx);
        }
        let host = self
            .workspace
            .as_ref()
            .filter(|_| !desktop_dialog(&self.dialog))
            .and_then(|w| w.remote.as_ref())
            .map_or_else(
                || "THIS MACHINE".into(),
                |r| format!("SSH · {}", r.profile.endpoint()),
            );
        let host = if let Some(workspace) = self
            .workspace
            .as_ref()
            .filter(|_| !desktop_dialog(&self.dialog))
        {
            format!("{host} · {}", workspace.plan.label())
        } else {
            host
        };
        ui.add(egui::Label::new(palette.tag(&host)).truncate())
            .on_hover_text(host);
        if matches!(
            self.dialog,
            Dialog::AgentAttachLocal | Dialog::AgentAttachHost
        ) {
            ui.horizontal(|ui| {
                if crate::keyboard::selectable_label(
                    ui,
                    self.dialog == Dialog::AgentAttachLocal,
                    "This computer",
                )
                .clicked()
                {
                    self.set_dialog(Dialog::AgentAttachLocal);
                }
                if self.workspace.as_ref().is_some_and(|w| w.remote.is_some())
                    && crate::keyboard::selectable_label(
                        ui,
                        self.dialog == Dialog::AgentAttachHost,
                        "Project host",
                    )
                    .clicked()
                {
                    self.set_dialog(Dialog::AgentAttachHost);
                }
            });
        }
        layout::heading(
            ui,
            match self.dialog {
                Dialog::AgentAttachLocal | Dialog::AgentAttachHost => "Attach image or document",
                Dialog::Save(_) => "Save file as",
                Dialog::NotebookImage(_) => "Save image",
                Dialog::HexOpen => "Open as hex / inspect binary",
                Dialog::BackgroundImage => "Choose background image",
                Dialog::GitRepository => "Choose Git repository folder",
                _ => "Open file",
            },
            if repository {
                "Open the repository folder, then choose Use this folder. Choose the project folder or one of its subfolders."
            } else if self.dialog == Dialog::BackgroundImage {
                "Local raster image, up to 32 MiB. It stays on this computer, including during SSH work."
            } else if matches!(self.dialog, Dialog::NotebookImage(_)) {
                "Save the full-resolution original. Existing files are kept."
            } else if is_save_dialog(&self.dialog) {
                "Browse folders or enter a destination path. Select a file to reuse its name."
            } else {
                "Browse folders or enter a path. Double-click folders and files to open them."
            },
            palette,
        );
        let path_id = egui::Id::new(if repository {
            "file-dialog-location"
        } else {
            "file-dialog-path"
        });
        if self.dialog_focus || ui.memory(|memory| memory.focused().is_none()) {
            ui.memory_mut(|memory| memory.request_focus(path_id));
            self.dialog_focus = false;
        }
        let keys = if !repository && ctx.memory(|m| m.has_focus(path_id)) {
            navigation::List::keys(ctx)
        } else {
            (0, false)
        };
        if !save && !repository {
            self.file_picker_filename(ui, false);
        }
        // Reserve the filename and actions before measuring the scrolling body.
        // Large fonts, errors and long listings cannot move Save below the viewport.
        let spacing = ui.spacing().item_spacing.y;
        let footer = layout::control_height(ui)
            + 3. * spacing
            + 8.
            + if save {
                ui.text_style_height(&egui::TextStyle::Body)
                    + layout::control_height(ui)
                    + 2. * spacing
                    + 8.
            } else {
                0.
            };
        let body_height = (ctx.content_rect().height() - 64. - (ui.cursor().top() - top) - footer)
            .clamp(1., 340.);
        let mut browse = None;
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt("file-dialog-browser")
            .min_scrolled_height(body_height)
            .max_height(body_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let body_top = ui.cursor().top();
                ui.horizontal(|ui| {
                    ui.label("Folder");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let hidden = crate::keyboard::checkbox(ui, &mut self.show_hidden, "Hidden");
                        ui_probe::button(ui, "file-dialog-hidden", &hidden);
                        if hidden.changed() {
                            self.explorer_state.tree_dirty = true;
                        }
                    });
                });
                browse = self.file_picker_location(ui);
                if self.file_browser.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(palette.tag("Loading…"));
                    });
                }
                if let Some(error) = &self.file_browser.error {
                    ui.colored_label(palette.error, error);
                }
                if self.dialog == Dialog::BackgroundImage
                    || (self.dialog == Dialog::AgentAttachLocal
                        && self.workspace.as_ref().is_some_and(|w| w.remote.is_some()))
                {
                    self.file_browser.rows(&HashMap::new(), &[]);
                } else {
                    self.file_browser
                        .rows(&self.explorer_state.directories, &self.documents);
                }
                if repository {
                    self.file_browser.rows.retain(|entry| entry.dir);
                }
                let query = format!(
                    "{}:{}:{}",
                    self.file_browser.token, self.file_browser.query, self.show_hidden
                );
                let selected = self.file_browser.selected.take();
                let cached = self.file_browser.requested == self.file_browser.directory;
                let empty = self
                    .file_browser
                    .rows
                    .iter()
                    .all(|entry| !shown(entry, self.show_hidden))
                    && !self.file_browser.loading;
                let list_frame = egui::Frame::new()
                    .fill(palette.panel)
                    .stroke(Stroke::new(1_f32, palette.border))
                    .corner_radius(6)
                    .inner_margin(6);
                let hint_height = if empty {
                    ui.text_style_height(&egui::TextStyle::Small) + ui.spacing().item_spacing.y
                } else {
                    0.
                };
                let list_height = (body_height
                    - (ui.cursor().top() - body_top)
                    - list_frame.total_margin().sum().y
                    - ui.spacing().item_spacing.y
                    - hint_height)
                    .max(1.);
                let listing = list_frame.show(ui, |ui| {
                    rows_with_options(
                        ui,
                        "file-picker-rows",
                        &self.file_browser.rows,
                        self.show_hidden,
                        &mut self.navigation.list,
                        &query,
                        keys,
                        selected.as_deref(),
                        !self.file_browser.loading || cached,
                        RowOptions {
                            height: Some(list_height),
                            ..Default::default()
                        },
                    )
                });
                ui_probe::button(ui, "file-dialog-list", &listing.response);
                let action = listing.inner;
                if self.navigation.list.navigated {
                    self.file_browser.selected = self
                        .file_browser
                        .rows
                        .iter()
                        .filter(|e| shown(e, self.show_hidden))
                        .nth(self.navigation.list.index)
                        .map(|entry| entry.path.clone());
                }
                if empty {
                    ui.label(palette.tag(if self.file_browser.query.is_empty() {
                        "No visible entries in this folder."
                    } else {
                        "No matching entries. Any exact file path can be opened."
                    }));
                }
                if let Some(action) = action {
                    match action {
                        Choice::Parent => browse = Some(parent(&self.file_browser.directory)),
                        Choice::Select(entry) if entry.dir => {
                            self.file_browser.selected = Some(entry.path)
                        }
                        Choice::Open(entry) if entry.dir => browse = Some(entry.path),
                        Choice::Select(entry) | Choice::Open(entry)
                            if is_save_dialog(&self.dialog) =>
                        {
                            self.dialog_input = ssh::display_name(&entry.path).into();
                            self.file_browser.selected = Some(entry.path);
                            self.file_browser.query.clear();
                            self.file_browser.dirty = true;
                        }
                        Choice::Open(entry) => open = Some(entry.path),
                        Choice::Select(entry) => {
                            self.dialog_input = entry.path.clone();
                            self.file_browser.selected = Some(entry.path);
                            self.file_browser.query.clear();
                            self.file_browser.dirty = true;
                        }
                    }
                }
            });
        ui.add_space(8.);
        ui.separator();
        if save {
            ui.add_space(4.);
            ui.label("File name");
            self.file_picker_filename(ui, true);
        }
        ui.add_space(8.);
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), layout::control_height(ui)),
            Layout::right_to_left(Align::Center),
            |ui| {
                let label = match self.dialog {
                    Dialog::Save(_) | Dialog::NotebookImage(_) => "Save",
                    Dialog::HexOpen => "Open as hex",
                    Dialog::BackgroundImage => "Use image",
                    Dialog::AgentAttachLocal | Dialog::AgentAttachHost => "Attach",
                    Dialog::GitRepository => "Use this folder",
                    _ => "Open",
                };
                let ready = !repository
                    || (self.git_repository_ready()
                        && !self.file_browser.loading
                        && self.file_browser.error.is_none()
                        && self.file_browser.location == self.file_browser.directory
                        && self.git_repository_directory(&self.file_browser.directory));
                let submit = ui
                    .add_enabled_ui(ready, |ui| palette.primary(ui, label))
                    .inner;
                ui_probe::button(ui, "file-dialog-submit", &submit);
                if ready && repository && submit.clicked() {
                    open = Some(self.file_browser.directory.clone());
                } else if ready && (submit.clicked() || keys.1) {
                    let selected = self
                        .file_browser
                        .rows
                        .iter()
                        .filter(|e| shown(e, self.show_hidden))
                        .nth(self.navigation.list.index);
                    if self.navigation.list.navigated
                        && let Some(entry) = selected
                    {
                        if entry.dir {
                            browse = Some(entry.path.clone());
                        } else {
                            open = Some(entry.path.clone());
                        }
                    } else if !self.dialog_input.trim().is_empty() {
                        let path = self.picker_path(&self.dialog_input);
                        if self
                            .file_browser
                            .entries
                            .iter()
                            .any(|e| e.dir && e.path == path)
                            || self.dialog_input.ends_with('/')
                        {
                            browse = Some(path);
                        } else {
                            open = Some(path);
                        }
                    }
                }
                let cancel = crate::keyboard::button(ui, "Cancel");
                ui_probe::button(ui, "file-dialog-cancel", &cancel);
                if cancel.clicked() {
                    self.dialog = if self.dialog == Dialog::BackgroundImage {
                        Dialog::BackgroundSettings
                    } else {
                        Dialog::None
                    };
                }
            },
        );
        if let Some(path) = browse {
            self.picker_directory(path, ctx);
        } else if let Some(path) = open.as_ref().filter(|_| repository) {
            self.select_git_repository(path.clone(), ctx);
        } else if let Some(path) = open.filter(|_| is_file_dialog(&self.dialog)) {
            let dialog = std::mem::replace(&mut self.dialog, Dialog::None);
            match dialog {
                Dialog::Save(id) => {
                    self.save_document(id, path, true, ctx);
                    self.focus_editor(ctx);
                }
                Dialog::NotebookImage(snapshot) => {
                    self.save_notebook_image(*snapshot, path, ctx);
                    self.focus_editor(ctx);
                }
                Dialog::HexOpen => self.open_hex(path, ctx),
                Dialog::BackgroundImage => self.choose_background_image(&path, ctx),
                Dialog::AgentAttachLocal | Dialog::AgentAttachHost => {
                    self.attach_agent_file(path, dialog == Dialog::AgentAttachLocal, ctx)
                }
                _ => self.open_file(path, ctx),
            }
        }
    }

    /// Filename editing is independent from the browsed folder and never filters
    /// away its contents while a new destination is being typed.
    fn file_picker_filename(&mut self, ui: &mut egui::Ui, save: bool) {
        let response = ui.add_sized(
            [ui.available_width(), layout::control_height(ui)],
            crate::keyboard::named(
                if save { "File name" } else { "Path or command" },
                crate::text_edit::TextEdit::singleline(&mut self.dialog_input)
                    .id(egui::Id::new("file-dialog-path"))
                    .vertical_align(Align::Center)
                    .desired_width(f32::INFINITY)
                    .hint_text(if save {
                        "File name or path…"
                    } else {
                        "File name, search, or path…"
                    }),
            ),
        );
        ui_probe::button(ui, "file-dialog-path", &response);
        ui_probe::value(ui, "file-dialog-path-value", &response, &self.dialog_input);
        if response.changed() {
            if save {
                self.file_browser.query.clear();
            } else {
                self.file_browser.query.clone_from(&self.dialog_input);
            }
            self.navigation.list.navigated = false;
            self.file_browser.selected = None;
            self.file_browser.dirty = true;
        }
    }

    /// Measure action widths with the active font instead of subtracting a fixed
    /// allowance. Location and buttons share one control height and centre line.
    fn file_picker_location(&mut self, ui: &mut egui::Ui) -> Option<String> {
        let mut browse = None;
        let height = layout::control_height(ui);
        let browse_width = layout::button_width(ui, "Browse");
        ui.horizontal(|ui| {
            let up = ui.add_sized(
                [height, height],
                IconButton::icon(Icon::ChevronUp, "Parent folder").icon_size(16.),
            );
            ui_probe::button(ui, "file-dialog-up", &up);
            if up.clicked() {
                browse = Some(parent(&self.file_browser.directory));
            }
            let width = (ui.available_width() - browse_width - ui.spacing().item_spacing.x).max(1.);
            let location = ui.add_sized(
                [width, height],
                crate::keyboard::named(
                    "Folder path",
                    crate::text_edit::TextEdit::singleline(&mut self.file_browser.location)
                        .id(egui::Id::new("file-dialog-location"))
                        .vertical_align(Align::Center)
                        .desired_width(f32::INFINITY)
                        .hint_text("Folder path"),
                ),
            );
            ui_probe::button(ui, "file-dialog-location", &location);
            ui_probe::value(
                ui,
                "file-dialog-location-value",
                &location,
                &self.file_browser.location,
            );
            if !self.file_browser.loading {
                ui_probe::value(
                    ui,
                    "file-dialog-directory",
                    &location,
                    &self.file_browser.directory,
                );
            }
            if location.changed() && self.file_browser.loading {
                self.file_browser.token = self.file_browser.token.wrapping_add(1);
                self.file_browser.loading = false;
            }
            let enter = location.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let button = ui.add_sized(
                [browse_width, height],
                crate::keyboard::Button::new("Browse"),
            );
            ui_probe::button(ui, "file-dialog-browse", &button);
            if button.clicked() || enter {
                browse = Some(self.picker_path(&self.file_browser.location));
            }
        });
        browse
    }
}
