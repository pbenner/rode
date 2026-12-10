//! Responsive kernel configuration. Execution setup precedes lifetime/output
//! options, with stable label/value columns and bounded selectors for long paths.
use super::*;
use crate::notebook::MemoryBudget;

#[derive(Clone)]
struct BudgetDraft {
    text: String,
    error: Option<String>,
    applied: MemoryBudget,
}

/// Measure columns once per frame, outside Grid's retained cell widths. Narrow
/// panes stack labels while preserving widget IDs and the same action handlers.
struct Fields {
    stacked: bool,
    label_width: f32,
    width: f32,
    selector: f32,
}
impl Fields {
    fn new(ui: &egui::Ui) -> Self {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let color = ui.visuals().text_color();
        let label_width = ui.fonts_mut(|fonts| {
            ["Python environment", "Output RAM budget"]
                .into_iter()
                .map(|label| {
                    fonts
                        .layout_no_wrap(label.into(), font.clone(), color)
                        .size()
                        .x
                })
                .fold(0., f32::max)
                .ceil()
                + 2.
        });
        let stacked = ui.available_width() < (label_width + 360.).max(560.);
        let width = (ui.available_width() - if stacked { 0. } else { label_width + 12. }).max(1.);
        Self {
            stacked,
            label_width,
            width,
            selector: width.min(260.),
        }
    }
    fn grid(&self, ui: &mut egui::Ui, id: impl std::hash::Hash, add: impl FnOnce(&mut egui::Ui)) {
        egui::Grid::new(id)
            .num_columns(if self.stacked { 1 } else { 2 })
            .max_col_width(self.width)
            .spacing([12., 6.])
            .show(ui, add);
    }
    fn row(&self, ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
        if self.stacked {
            ui.label(label);
            ui.end_row();
        } else {
            ui.allocate_ui_with_layout(
                egui::vec2(self.label_width, layout::control_height(ui)),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_width(self.label_width);
                    ui.label(label);
                },
            );
        }
        ui.horizontal_wrapped(|ui| {
            ui.set_width(self.width);
            add(ui);
        });
        ui.end_row();
    }
    fn value<R>(&self, ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui, f32) -> R) -> R {
        let width = self.selector.min(ui.available_width()).max(1.);
        ui.allocate_ui_with_layout(
            egui::vec2(width, layout::control_height(ui)),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_width(width);
                add(ui, width)
            },
        )
        .inner
    }
}

impl EditorApp {
    /// Keep expanded settings scrollable independently of the notebook cells.
    pub(super) fn notebook_kernel_settings(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        index: usize,
        view: &mut View,
    ) -> Option<Action> {
        let id = self.documents[index].id;
        let palette = self.themes.active().palette;
        let mut action = None;
        ui.add_space(6.);
        let frame = layout::settings_frame(palette);
        let height =
            ((ui.available_height() - 120.).clamp(1., 240.) - frame.total_margin().sum().y).max(1.);
        let settings = frame.show(ui, |ui| egui::ScrollArea::vertical()
            .id_salt(("notebook-settings", id))
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let fields = Fields::new(ui);
                let project = self.session_plan();
                let before = view.execution(&project);
                let mut selected = before.clone();
                ui.label(
                    RichText::new("Execution")
                        .small()
                        .strong()
                        .color(palette.muted),
                );
                fields.grid(
                    ui,
                    ("notebook-execution-fields", id, fields.stacked),
                    |ui| {
                        fields.row(ui, "Execution target", |ui| {
                            fields.value(ui, |ui, _| self.notebook_execution_target(ui, id, &mut selected.target, !view.lifetime_pending()));
                            let refresh = ui
                                .add_enabled(
                                    !self.slurm.busy,
                                    crate::keyboard::Button::new("Refresh"),
                                )
                                .on_hover_text("Refresh Slurm targets");
                            ui_probe::button(ui, "notebook-refresh-targets", &refresh);
                            if !self.slurm.busy && self.slurm.snapshot.is_some() {
                                ui_probe::button(ui, "notebook-targets-ready", &refresh);
                            }
                            if refresh.clicked() {
                                self.refresh_slurm(None, ctx);
                            }
                            if crate::keyboard::button(ui, "Slurm allocations…").clicked() {
                                self.reveal_panel(Panel::Slurm, ctx);
                            }
                        });
                        fields.row(ui, "Execution mode", |ui| {
                            fields.value(ui, |ui, width| {
                                let mode = ui.add_enabled_ui(!view.lifetime_pending(), |ui| {
                                    crate::keyboard::ComboBox::new(("notebook-mode", id), "Kernel execution mode")
                                        .width(width).truncate()
                                        .selected_text(if selected.sandboxed { "Sandboxed" } else { "Outside sandbox" })
                                        .show_ui(ui, |ui| {
                                            for (sandboxed, title) in [(true, "Sandboxed"), (false, "Outside sandbox")] {
                                                let choice = ui.add_enabled(
                                                    !sandboxed || project.active,
                                                    crate::keyboard::Button::selectable(selected.sandboxed == sandboxed, title),
                                                ).on_disabled_hover_text("Enable the project sandbox in Settings first.");
                                                ui_probe::button(ui, if sandboxed { "notebook-mode-sandbox" } else { "notebook-mode-outside" }, &choice);
                                                if choice.clicked() { selected.sandboxed = sandboxed; ui.close(); }
                                            }
                                        }).response
                                }).inner;
                                ui_probe::button(ui, "notebook-mode", &mode);
                                ui_probe::value(ui, "notebook-mode-value", &mode, if before.sandboxed { "sandbox" } else { "outside" });
                            });
                        });
                        fields.row(ui, "Python environment", |ui| {
                            let previous = self.terminal_python_selection();
                            let response = ui.add_enabled_ui(!view.lifetime_pending(), |ui| fields.value(ui, |ui, _| {
                                ui.push_id(("notebook-python", id), |ui| {
                                    self.python_environment_picker(ui, ctx)
                                })
                                .inner
                            })).inner;
                            ui_probe::button(ui, "notebook-python", &response);
                            if previous != self.terminal_python_selection() {
                                view.detach("Notebook environment changed");
                                view.kernel_name = "python3".into();
                                action = Some(Action::Kernel);
                            }
                        });
                        fields.row(ui, "Kernel", |ui| {
                            let previous = view.kernel_name.clone();
                            fields.value(ui, |ui, width| {
                                let title = if view.kernel_name == "python3" {
                                    "Python · selected environment".into()
                                } else {
                                    self.python_environments()
                                        .and_then(|env| {
                                            env.kernels.iter().find(|k| k.name == view.kernel_name)
                                        })
                                        .map(|k| k.display_name.clone())
                                        .unwrap_or_else(|| view.kernel_name.clone())
                                };
                                let response = ui.add_enabled_ui(!view.lifetime_pending(), |ui| crate::keyboard::ComboBox::new(
                                    ("notebook-kernel", id),
                                    "Notebook kernel",
                                )
                                .width(width)
                                .truncate()
                                .selected_text(&title)
                                .show_ui(ui, |ui| {
                                    crate::keyboard::selectable_value(
                                        ui,
                                        &mut view.kernel_name,
                                        "python3".into(),
                                        "Python · selected environment",
                                    );
                                    if let Some(env) = self.python_environments() {
                                        for kernel in &env.kernels {
                                            if kernel.name != "python3" {
                                                crate::keyboard::selectable_value(
                                                    ui,
                                                    &mut view.kernel_name,
                                                    kernel.name.clone(),
                                                    format!(
                                                        "{} ({})",
                                                        kernel.display_name, kernel.name
                                                    ),
                                                );
                                            }
                                        }
                                    }
                                })
                                .response).inner
                                .on_hover_text(title);
                                ui_probe::button(ui, "notebook-kernel", &response);
                            });
                            if previous != view.kernel_name {
                                action = Some(Action::Kernel);
                            }
                            if ui
                                .add_enabled(
                                    !self.python_environment_busy(),
                                    crate::keyboard::Button::new("Refresh kernels"),
                                )
                                .clicked()
                            {
                                self.refresh_environment(false, ctx);
                            }
                            if self.python_environment_busy() {
                                ui.spinner();
                            }
                        });
                    },
                );
                if selected != before {
                    if view.kernel.is_some() {
                        view.pending_execution = Some(selected);
                    } else {
                        view.set_execution(selected);
                    }
                }
                if let Some(choice) = view.pending_execution.clone() {
                    let destination = choice.target
                        .as_ref()
                        .map(|t| format!("Slurm {}", t.id))
                        .unwrap_or_else(|| "Project host".into());
                    ui.label(format!(
                        "Switch to {} on {destination}? This stops the kernel and clears its variables.",
                        if choice.sandboxed { "Sandboxed" } else { "Outside sandbox" }
                    ));
                    ui.horizontal_wrapped(|ui| {
                        let confirm = ui.add_enabled(
                            !view.lifetime_pending(),
                            crate::keyboard::Button::new("Stop kernel and apply"),
                        );
                        ui_probe::button(ui, "notebook-execution-confirm", &confirm);
                        if confirm.clicked() {
                            view.set_execution(choice);
                        }
                        let cancel = crate::keyboard::button(ui, "Keep current kernel");
                        ui_probe::button(ui, "notebook-execution-cancel", &cancel);
                        if cancel.clicked() {
                            view.pending_execution = None;
                        }
                    });
                }
                for (error, color) in [
                    (self.slurm.error.as_str(), palette.muted),
                    (self.python_environment_error(), palette.error),
                    (
                        self.python_environments()
                            .map_or("", |env| env.kernel_error.as_str()),
                        palette.muted,
                    ),
                ] {
                    if !error.is_empty() {
                        ui.add(egui::Label::new(RichText::new(error).color(color)).wrap());
                    }
                }
                ui.add_space(4.);
                ui.separator();
                ui.label(
                    RichText::new("Session and outputs")
                        .small()
                        .strong()
                        .color(palette.muted),
                );
                fields.grid(ui, ("notebook-session-fields", id, fields.stacked), |ui| {
                    fields.row(ui, "Persistence", |ui| {
                        fields.value(ui, |ui, _| self.notebook_persistence(ui, index, view));
                        if crate::keyboard::button(ui, "Running kernels…").clicked() {
                            self.open_sessions(ctx);
                        }
                        if view.kernel.is_none() {
                            let reattach = ui
                                .add_enabled(
                                    !view.lifetime_pending(),
                                    crate::keyboard::Button::new("Reattach kernel"),
                                )
                                .on_disabled_hover_text("Wait for the kernel's pending changes to finish.");
                            ui_probe::button(ui, "notebook-reattach", &reattach);
                            if reattach.clicked() {
                                if let Some(path) = &self.documents[index].path {
                                    match view.execution_plan(&project) {
                                        Ok(plan) => self.find_notebook_runtime(path.clone(), crate::sessions::fingerprint(&plan), ctx),
                                        Err(error) => view.error = error.to_string(),
                                    }
                                } else {
                                    view.error =
                                        "Save this notebook before reattaching a kernel".into();
                                }
                            }
                        }
                        if view.kernel.as_ref().is_some_and(Kernel::persistent) {
                            let detach = ui.add_enabled(
                                    !view.lifetime_pending(),
                                    crate::keyboard::Button::new("Detach kernel"),
                                );
                            ui_probe::button(ui, "notebook-detach", &detach);
                            if detach.clicked() {
                                view.detach("Kernel detached · Reattach from Sessions");
                            }
                        }
                    });
                    fields.row(ui, "Output RAM budget", |ui| {
                        fields.value(ui, |ui, width| self.notebook_output_memory(ui, id, width));
                    });
                });
            }));
        ui_probe::button(ui, "notebook-settings-panel", &settings.response);
        ui_probe::region(ui, "notebook-settings-content", &ui.response(), || {
            Some(settings.inner.inner_rect)
        });
        action
    }

    fn notebook_execution_target(
        &mut self,
        ui: &mut egui::Ui,
        id: u64,
        selected: &mut Option<crate::slurm::Target>,
        enabled: bool,
    ) {
        let (queue, _) = self.slurm_programs();
        let runner = self.workbench.slurm_allocation().runner.clone();
        ui.add_enabled_ui(enabled, |ui| {
            super::super::slurm_view::target_picker(
                ui,
                ("notebook-execution-target", id),
                selected,
                self.slurm.snapshot.as_ref(),
                (&queue, &runner),
                "notebook-target",
            )
        });
    }

    fn notebook_persistence(&mut self, ui: &mut egui::Ui, index: usize, view: &mut View) {
        let on = view
            .kernel
            .as_ref()
            .map_or(view.persistent, Kernel::persistent);
        let response = ui.add_enabled(!view.lifetime_pending(), crate::keyboard::Button::new(if on { "Persist kernel: on" } else { "Persist kernel: off" }).selected(on).min_size(egui::vec2(ui.available_width(), layout::control_height(ui))))
            .on_hover_text("Keep the kernel, queued cells and outputs on the project host after closing this notebook, exiting RODE or losing SSH. Reattach from Sessions with the same project and execution mode.");
        ui_probe::button(ui, "notebook-persistence", &response);
        if response.clicked() {
            if !on && self.documents[index].path.is_none() {
                view.error = "Save this notebook before enabling persistence".into();
            } else if let Some(kernel) = &mut view.kernel {
                match kernel.set_persistent(!on) {
                    Ok(()) => view.persistent = !on,
                    Err(error) => view.error = error.to_string(),
                }
            } else {
                view.persistent = !on;
            }
        }
    }

    fn notebook_output_memory(&mut self, ui: &mut egui::Ui, id: u64, width: f32) {
        let mut selected = self.workbench.notebook_output_budget();
        let previous = selected;
        let draft_id = egui::Id::new(("notebook-output-budget-draft", ui.ctx().viewport_id(), id));
        let mut draft = ui
            .data_mut(|data| data.get_temp::<BudgetDraft>(draft_id))
            .filter(|draft| draft.applied == selected)
            .unwrap_or_else(|| BudgetDraft {
                text: selected.to_string(),
                error: None,
                applied: selected,
            });
        ui.horizontal(|ui| {
            let height = layout::control_height(ui);
            let font = egui::TextStyle::Button.resolve(ui.style());
            let apply_width = ui.fonts_mut(|fonts| fonts.layout_no_wrap("Apply".into(), font, ui.visuals().text_color()).size().x)
                + 2. * ui.spacing().button_padding.x;
            let input_width = (width - height - apply_width - 2. * ui.spacing().item_spacing.x).max(1.);
            let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
            let escape = ui.input(|input| input.key_pressed(egui::Key::Escape));
            let mut input = crate::text_edit::TextEdit::singleline(&mut draft.text).id(draft_id.with("input")).hint_text("256 MiB / 4 TiB");
            if draft.error.is_some() { input = input.text_color(self.themes.active().palette.error); }
            let edit = ui.add_sized(egui::vec2(input_width, height), crate::keyboard::named("Notebook output RAM size", input));
            ui_probe::button(ui, "notebook-output-budget-custom-input", &edit);
            if edit.changed() { draft.error = None; }
            let arrow = egui::Atom::custom(ui.next_auto_id().with("memory-presets-arrow"), egui::Vec2::splat(12.));
            let menu = crate::keyboard::MenuButton::from_button(
                egui::Button::new(arrow).min_size(egui::vec2(height, height)), "Notebook output RAM presets"
            ).ui(ui, |ui| {
                let custom = crate::keyboard::button(ui, "Custom…");
                ui_probe::button(ui, "notebook-output-budget-custom", &custom);
                if custom.clicked() { edit.request_focus(); }
                ui.separator();
                for preset in MemoryBudget::presets() {
                    let choice = crate::keyboard::selectable_value(ui, &mut selected, preset, preset.to_string());
                    ui_probe::button(ui, &format!("notebook-output-budget-{}", preset.mib()), &choice);
                }
            });
            Icon::ChevronDown.paint(ui.painter(), egui::Rect::from_center_size(menu.0.rect.center(), egui::Vec2::splat(12.)), ui.style().interact(&menu.0).text_color());
            ui_probe::button(ui, "notebook-output-budget", &menu.0);
            if selected != previous {
                draft.text = selected.to_string();
                draft.error = None;
            }
            let apply = ui.add_sized(egui::vec2(apply_width, height), crate::keyboard::Button::new("Apply"));
            ui_probe::button(ui, "notebook-output-budget-apply", &apply);
            let editing = edit.has_focus() || edit.lost_focus();
            if editing && escape {
                draft.text = selected.to_string();
                draft.error = None;
                ui.ctx().request_repaint();
            } else if apply.clicked() || (editing && enter) {
                match draft.text.parse::<MemoryBudget>() {
                    Ok(value) => { selected = value; draft.text = value.to_string(); draft.error = None; }
                    Err(error) => draft.error = Some(error.into()),
                }
                ui.ctx().request_repaint();
            }
            let hint = if let Some(error) = &draft.error {
                ui_probe::button(ui, "notebook-output-budget-error", &edit);
                format!("Not applied: {error}. Current allowance: {selected}.")
            } else {
                "Shared notebook output allowance. Enter MiB, GiB or TiB, then Apply or Enter; Escape discards edits. Applied to the next Run or Run All without reserving RAM. Attached outputs also occupy desktop RAM. Output is never spooled to disk.".into()
            };
            edit.on_hover_text(hint);
            ui_probe::value(ui, "notebook-output-budget-value", &menu.0, &selected.mib().to_string());
        });
        draft.applied = selected;
        ui.data_mut(|data| data.insert_temp(draft_id, draft));
        if selected != previous {
            self.workbench.save_notebook_output_budget(selected);
            ui.ctx().request_repaint();
        }
    }
}
