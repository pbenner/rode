//! Responsive kernel configuration. Execution setup precedes lifetime/output
//! options, with stable label/value columns and bounded selectors for long paths.
use super::*;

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
        let height = (ui.available_height() - 120.).clamp(1., 240.);
        let settings = egui::ScrollArea::vertical()
            .id_salt(("notebook-settings", id))
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let fields = Fields::new(ui);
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
                            fields.value(ui, |ui, _| self.notebook_execution_target(ui, id, view));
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
                        fields.row(ui, "Python environment", |ui| {
                            let previous = self.terminal_python_selection();
                            let response = fields.value(ui, |ui, _| {
                                ui.push_id(("notebook-python", id), |ui| {
                                    self.python_environment_picker(ui, ctx)
                                })
                                .inner
                            });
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
                                let response = crate::keyboard::ComboBox::new(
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
                                .response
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
                if let Some(target) = view.pending_target.clone() {
                    let destination = target
                        .as_ref()
                        .map(|t| format!("Slurm {}", t.id))
                        .unwrap_or_else(|| "Project host".into());
                    ui.label(format!(
                        "Switch to {destination}? This stops the kernel and clears its variables."
                    ));
                    ui.horizontal_wrapped(|ui| {
                        let confirm = ui.add_enabled(
                            !view.lifetime_pending(),
                            crate::keyboard::Button::new("Stop kernel and change target"),
                        );
                        ui_probe::button(ui, "notebook-target-confirm", &confirm);
                        if confirm.clicked() {
                            view.set_execution_target(target);
                            view.pending_target = None;
                        }
                        if crate::keyboard::button(ui, "Cancel target change").clicked() {
                            view.pending_target = None;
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
                            let reattach = crate::keyboard::button(ui, "Reattach kernel");
                            ui_probe::button(ui, "notebook-reattach", &reattach);
                            if reattach.clicked() {
                                if let Some(path) = &self.documents[index].path {
                                    self.find_notebook_runtime(path.clone(), ctx);
                                } else {
                                    view.error =
                                        "Save this notebook before reattaching a kernel".into();
                                }
                            }
                        }
                        if view.kernel.as_ref().is_some_and(Kernel::persistent)
                            && ui
                                .add_enabled(
                                    !view.lifetime_pending(),
                                    crate::keyboard::Button::new("Detach kernel"),
                                )
                                .clicked()
                        {
                            view.detach("Kernel detached · Reattach from Sessions");
                        }
                    });
                    fields.row(ui, "Output RAM budget", |ui| {
                        fields.value(ui, |ui, width| self.notebook_output_memory(ui, id, width));
                    });
                });
            });
        ui_probe::region(ui, "notebook-settings-content", &ui.response(), || {
            Some(settings.inner_rect)
        });
        action
    }

    fn notebook_execution_target(&mut self, ui: &mut egui::Ui, id: u64, view: &mut View) {
        let mut selected = view.execution_target.clone();
        let (queue, _) = self.slurm_programs();
        let runner = self.workbench.slurm_allocation().runner.clone();
        let changed = ui
            .add_enabled_ui(!view.lifetime_pending(), |ui| {
                super::super::slurm_view::target_picker(
                    ui,
                    ("notebook-execution-target", id),
                    &mut selected,
                    self.slurm.snapshot.as_ref(),
                    (&queue, &runner),
                    "notebook-target",
                )
            })
            .inner;
        if changed {
            if view.kernel.is_some() {
                view.pending_target = Some(selected);
            } else {
                view.set_execution_target(selected);
            }
        }
    }

    fn notebook_persistence(&mut self, ui: &mut egui::Ui, index: usize, view: &mut View) {
        let on = view
            .kernel
            .as_ref()
            .map_or(view.persistent, Kernel::persistent);
        let response = ui.add_enabled(!view.lifetime_pending(), crate::keyboard::Button::new(if on { "Persist kernel: on" } else { "Persist kernel: off" }).selected(on).min_size(egui::vec2(ui.available_width(), layout::control_height(ui))))
            .on_hover_text("Keep the kernel, queued cells and outputs on the project host after closing this notebook, exiting RODE or losing SSH. Reattach from Sessions with the same project and sandbox.");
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
        let response = crate::keyboard::ComboBox::new(("notebook-output-budget", id), "Notebook output RAM budget")
            .width(width).selected_text(format!("{} MiB", selected.mib())).show_ui(ui, |ui| {
                for preset in rode_runtime_core::notebook::outputs::MemoryBudget::PRESETS {
                    let response = crate::keyboard::selectable_value(ui, &mut selected, preset, format!("{} MiB", preset.mib()));
                    ui_probe::button(ui, &format!("notebook-output-budget-{}", preset.mib()), &response);
                }
            }).response.on_hover_text("All live outputs in this notebook share this RAM allowance. Saved for this project and applied to the next Run or Run All; existing output is kept. Output is never spooled to disk.");
        ui_probe::button(ui, "notebook-output-budget", &response);
        ui_probe::value(
            ui,
            "notebook-output-budget-value",
            &response,
            &selected.mib().to_string(),
        );
        if selected != previous {
            self.workbench.save_notebook_output_budget(selected);
        }
    }
}
