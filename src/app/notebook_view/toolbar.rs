//! Compact notebook actions with bounded, optional kernel settings.
//!
//! The toolbar owns a separate surface and bottom rule. Only the cell body
//! scrolls, so output and editor painting cannot cover the controls.
use super::*;

impl EditorApp {
    /// Lay out one compact action row, with optional settings and find rows below.
    pub(super) fn notebook_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        index: usize,
        view: &mut View,
    ) -> Option<Action> {
        let palette = self.themes.active().palette;
        let mut action = None;
        let toolbar = layout::document_toolbar(ui, palette, |ui| {
            ui.horizontal_wrapped(|ui| {
                if view.source_mode {
                    ui.label(palette.tag("JSON SOURCE"));
                    if crate::keyboard::button(ui, "Back to cells").clicked() {
                        action = Some(Action::Source);
                    }
                    return;
                }
                let kernel_change = view.kernel_change.is_some();
                let busy = kernel_change || view.kernel.as_ref().is_some_and(Kernel::busy);
                if ui
                    .add_enabled(!busy, IconButton::new(Icon::Play, "Run cell"))
                    .clicked()
                {
                    action = Some(Action::Run(false));
                }
                if ui
                    .add_enabled(!busy, crate::keyboard::Button::new("Run all"))
                    .clicked()
                {
                    action = Some(Action::Run(true));
                }
                if ui
                    .add_enabled(
                        view.kernel.is_some(),
                        crate::keyboard::Button::new("Interrupt"),
                    )
                    .clicked()
                {
                    action = Some(Action::Interrupt);
                }
                let restart = ui
                    .add_enabled(
                        view.kernel.is_some() && !view.lifetime_pending(),
                        crate::keyboard::named(
                            "Restart kernel",
                            crate::keyboard::Button::new(if ui.max_rect().width() < 500. {
                                "Restart"
                            } else {
                                "Restart kernel"
                            }),
                        ),
                    )
                    .on_hover_text("Restart kernel: stop all queued work and start fresh. Variables are lost; cell contents and outputs are kept.");
                ui_probe::button(ui, "notebook-restart", &restart);
                if let Some(kernel) = &view.kernel {
                    if let Some(id) = kernel.native_id() {
                        ui_probe::value(ui, "notebook-kernel-runtime", &restart, id);
                    }
                    if !kernel.busy() {
                        ui_probe::button(ui, "notebook-kernel-ready", &restart);
                    }
                }
                if restart.clicked() {
                    action = Some(Action::Restart);
                }
                let insert = crate::keyboard::menu_button(ui, "Insert…", |ui| {
                    let insert_at = view
                        .active_index()
                        .map_or(view.book.cells.len(), |at| at + 1);
                    let code = crate::keyboard::button(ui, "Code cell")
                        .on_hover_text("Insert a code cell below the selected cell");
                    ui_probe::button(ui, "notebook-add-code", &code);
                    if code.clicked() {
                        action = Some(Action::Add("code", insert_at));
                        ui.close();
                    }
                    let markdown = crate::keyboard::button(ui, "Markdown cell")
                        .on_hover_text("Insert a text cell below the selected cell");
                    ui_probe::button(ui, "notebook-add-markdown", &markdown);
                    if markdown.clicked() {
                        action = Some(Action::Add("markdown", insert_at));
                        ui.close();
                    }
                });
                ui_probe::button(ui, "notebook-insert", &insert.response);
                let menu = crate::keyboard::menu_button(ui, "Notebook…", |ui| {
                    if crate::keyboard::button(ui, "Clear all outputs").clicked() {
                        action = Some(Action::Clear(None));
                        ui.close();
                    }
                    let shutdown = ui
                        .add_enabled(
                            view.kernel.is_some(),
                            crate::keyboard::Button::new("Shut down kernel"),
                        );
                    ui_probe::button(ui, "notebook-shutdown", &shutdown);
                    if shutdown.clicked() {
                        action = Some(Action::Shutdown);
                        ui.close();
                    }
                    ui.separator();
                    if self.documents[index].notebook_codec().is_none()
                        && crate::keyboard::button(ui, "Edit JSON source").clicked() {
                        action = Some(Action::Source);
                        ui.close();
                    }
                });
                ui_probe::button(ui, "notebook-menu", &menu.response);
                let settings = ui.add(
                    crate::keyboard::Button::new("Kernel settings").selected(view.settings_open),
                );
                ui_probe::button(ui, "notebook-settings", &settings);
                if settings.clicked() {
                    view.settings_open = !view.settings_open;
                }
                let status = view
                    .kernel
                    .as_ref()
                    .map(|k| k.status.as_str())
                    .unwrap_or_else(|| view.kernel_change.as_ref().map_or("Not started", |change| if change.restart_python.is_some() { "Restarting kernel…" } else { "Stopping kernel…" }));
                let execution = view
                    .kernel
                    .as_ref()
                    .map(|k| k.execution.clone())
                    .unwrap_or_else(|| {
                        view.execution_target
                            .as_ref()
                            .map(|t| format!("Slurm job {}", t.id))
                            .unwrap_or_else(|| "Project host".into())
                    });
                if busy {
                    ui.spinner();
                }
                let target = view
                    .execution_target
                    .as_ref()
                    .map(|t| format!("Slurm {}", t.id))
                    .unwrap_or_else(|| "Project host".into());
                let mode = if view.execution(&self.session_plan()).sandboxed { "Sandboxed" } else { "Outside sandbox" };
                let summary = if ui.max_rect().width() < 650. {
                    format!("{status} · {target}")
                } else {
                    format!("{status} · {target} · {mode}")
                };
                let details = format!(
                    "{status}\n{} · {execution} · {mode}\n{}",
                    view.kernel_name, view.status
                );
                let running = view.kernel.as_ref().and_then(Kernel::running_uid)
                    .and_then(|uid| view.book.cells.iter().position(|cell| cell.uid == uid)
                        .map(|at| (uid, at)));
                if let Some((uid, at)) = running {
                    let label = format!("Running cell {} of {}", at + 1, view.book.cells.len());
                    let progress = ui.add(crate::keyboard::named(
                        "Show running cell",
                        crate::keyboard::Button::new(&label).selected(true).truncate(),
                    )).on_hover_text(format!("Show the running cell\n{details}"));
                    ui_probe::button(ui, "notebook-show-running-cell", &progress);
                    ui_probe::value(ui, "notebook-running-status", &progress, &label);
                    if progress.clicked() {
                        view.active = uid;
                        view.focus = Some(uid);
                        view.reveal = true;
                    }
                } else {
                    ui.add(egui::Label::new(palette.tag(summary)).truncate())
                        .on_hover_text(details);
                }
            });
            if !view.source_mode {
                if view.settings_open
                    && let Some(settings_action) =
                        self.notebook_kernel_settings(ui, ctx, index, view)
                {
                    action = Some(settings_action);
                }
                if self.editor.show_find {
                    ui.horizontal(|ui| {
                        let response = ui.add(crate::keyboard::named(
                            "Find in cell sources…",
                            crate::text_edit::TextEdit::singleline(&mut self.editor.find)
                                .hint_text("Find in cell sources…")
                                .desired_width(220.),
                        ));
                        if self.editor.find_focus {
                            response.request_focus();
                            self.editor.find_focus = false;
                        }
                        ui_probe::button(ui, "notebook-find", &response);
                        ui_probe::value(ui, "notebook-find-value", &response, &self.editor.find);
                        if (crate::keyboard::button(ui, "Next").clicked()
                            || (response.has_focus() || response.lost_focus())
                                && ui.input(|i| i.key_pressed(Key::Enter)))
                            && !self.editor.find.is_empty()
                        {
                            let start = view.active_index().unwrap_or(0);
                            if let Some((at, range)) = (0..view.book.cells.len())
                                .map(|n| (start + n + 1) % view.book.cells.len())
                                .find_map(|at| {
                                    find_matches(
                                        &view.book.cells[at].source,
                                        &self.editor.find,
                                        self.editor.case_sensitive,
                                    )
                                    .first()
                                    .copied()
                                    .map(|r| (at, r))
                                })
                            {
                                let cell = &view.book.cells[at];
                                let a = cell.source[..range.0].chars().count();
                                let b = cell.source[..range.1].chars().count();
                                view.active = cell.uid;
                                view.selection = Some((cell.uid, a, b));
                                view.focus = Some(cell.uid);
                                view.reveal = true;
                                view.cells.entry(cell.uid).or_default().previewing = false;
                            }
                        }
                        if crate::keyboard::button(ui, "Close").clicked() {
                            self.editor.show_find = false;
                        }
                    });
                }
                if !view.error.is_empty() {
                    ui.colored_label(palette.error, &view.error);
                }
            }
        });
        ui_probe::button(ui, "notebook-toolbar", &toolbar.response);
        action
    }
}
