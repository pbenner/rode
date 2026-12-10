//! Allocation summaries and confirmed scheduler or native-owner cancellation.
use super::*;

impl EditorApp {
    /// Cancel the exact native owner even when no scheduler query is available.
    fn confirm_allocation_owner_cancel(
        &mut self,
        info: &rode_session::Info,
        job: Option<&slurm::Job>,
    ) {
        self.sessions.confirm = Some(Confirm::CancelAllocation {
            id: info.id.clone(),
            policy: info.policy.clone(),
            name: job.map_or_else(
                || info.name.clone(),
                |job| format!("{} (job {})", info.name, job.id),
            ),
        });
    }

    pub(super) fn slurm_allocations_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        if !self.slurm.error.is_empty() {
            ui.colored_label(palette.error, &self.slurm.error);
        }
        let snapshot = self.slurm.snapshot.clone().unwrap_or_default();
        let names: Vec<_> = snapshot.jobs.iter().map(|job| job.name.clone()).collect();
        let allocated = snapshot
            .jobs
            .iter()
            .filter(|job| job.allocated())
            .filter_map(|job| job.gpus)
            .fold(0u64, u64::saturating_add);
        let unknown = snapshot
            .jobs
            .iter()
            .filter(|job| job.allocated() && job.gpus.is_none())
            .count();
        ui.strong(if unknown > 0 && allocated == 0 {
            "Allocated GPU counts unavailable".into()
        } else if unknown > 0 {
            format!(
                "{allocated} GPUs confirmed allocated · {unknown} GPU allocation counts unavailable"
            )
        } else {
            format!("{allocated} GPUs allocated")
        });
        ui.label(
            palette.tag(
                "Scheduler allocations, not GPU utilization. Pending GPU requests are separate.",
            ),
        );
        if !snapshot.warning.is_empty() {
            ui.colored_label(palette.muted, snapshot.warning);
        }
        for job in snapshot.jobs {
            let running = job.state == "RUNNING";
            let owner = self
                .sessions
                .available
                .iter()
                .find(|info| is_owner(info) && info.allocation.as_ref() == Some(&job.name))
                .cloned();
            let card = layout::card(ui, palette, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("Job {}", job.id));
                    let color = if running {
                        palette.success
                    } else {
                        palette.muted
                    };
                    let badge = egui::Frame::new()
                        .stroke(Stroke::new(1.0_f32, color))
                        .corner_radius(4)
                        .inner_margin(egui::Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(match job.state.as_str() {
                                    "RUNNING" => "✓ Running",
                                    "PENDING" => "Queued",
                                    "CONFIGURING" => "Starting…",
                                    state => state,
                                })
                                .strong()
                                .color(color),
                            )
                        });
                    ui_probe::button(
                        ui,
                        &format!("slurm-job-status:{}:{}", job.id, job.state),
                        &badge.inner,
                    );
                    if running && job.id.bytes().all(|b| b.is_ascii_digit()) {
                        let button = crate::keyboard::button(ui, "Start model server…");
                        ui_probe::button(ui, &format!("model-server-for-job:{}", job.id), &button);
                        if button.clicked() {
                            self.reveal_panel(Panel::Models, ctx);
                            self.open_model_server(Some(slurm::Target {
                                id: job.id.clone(),
                                name: job.name.clone(),
                                queue: self.slurm_programs().0,
                                runner: self.workbench.slurm_allocation().runner.clone(),
                            }));
                        }
                    }
                    let confirmed = job.allocated() && job.gpus.is_some();
                    let count = if confirmed {
                        job.gpus
                    } else {
                        job.requested_gpus
                    };
                    let text = format!(
                        "{} {} {}",
                        count.map(|n| n.to_string()).unwrap_or_else(|| "?".into()),
                        if count == Some(1) { "GPU" } else { "GPUs" },
                        if confirmed { "allocated" } else { "requested" }
                    );
                    let label = ui.label(&text);
                    ui_probe::value(ui, &format!("slurm-job-gpus:{}", job.id), &label, &text);
                    if job.allocated() && !confirmed {
                        label.on_hover_text(
                            "Slurm's allocated GPU count is unavailable; showing its GPU request.",
                        );
                    }
                    let action = if job.state == "PENDING" {
                        "Cancel queued allocation"
                    } else {
                        "Cancel allocation"
                    };
                    let ready = if owner.is_some() {
                        !self.session_busy()
                    } else {
                        !self.slurm.busy
                    };
                    let cancel = ui.add_enabled(ready, crate::keyboard::Button::outlined(action));
                    super::ui_probe::button(ui, action, &cancel);
                    if let Some(owner) = &owner {
                        ui_probe::button(ui, &format!("slurm-owner-cancel:{}", owner.id), &cancel);
                    }
                    if cancel.clicked() {
                        if let Some(owner) = &owner {
                            self.confirm_allocation_owner_cancel(owner, Some(&job));
                        } else {
                            self.sessions.confirm = Some(Confirm::Release(job.clone()));
                        }
                    }
                });
                let name = owner
                    .as_ref()
                    .map_or(job.name.as_str(), |info| info.name.as_str());
                ui.label(format!(
                    "{name} · {} · {} elapsed · {} left",
                    job.nodes, job.elapsed, job.remaining
                ))
                .on_hover_text(&job.name);
                ui.add(egui::Label::new(palette.tag(&job.tres)).truncate());
                ui_probe::button(
                    ui,
                    &format!("slurm-job:{}:{}", job.id, job.state),
                    &ui.response(),
                );
                self.allocation_owner_ui(ui, ctx, &job.name);
            });
            if running {
                ui.painter().rect_stroke(
                    card.response.rect.shrink(1.),
                    layout::card_frame(palette).corner_radius,
                    Stroke::new(1.5_f32, palette.success),
                    egui::StrokeKind::Inside,
                );
            }
            ui.add_space(8.);
        }
        let pending: Vec<_> = self
            .sessions
            .available
            .iter()
            .filter(|info| is_owner(info) && !names.contains(info.allocation.as_ref().unwrap()))
            .cloned()
            .collect();
        for info in pending {
            layout::card(ui, palette, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&info.name);
                    let cancel = ui.add_enabled(
                        info.alive && !self.session_busy(),
                        crate::keyboard::Button::outlined("Cancel allocation"),
                    );
                    ui_probe::button(ui, &format!("slurm-owner-cancel:{}", info.id), &cancel);
                    if cancel.clicked() {
                        self.confirm_allocation_owner_cancel(&info, None);
                    }
                });
                ui.label(if !self.slurm.error.is_empty() {
                    "Scheduler status unavailable. See the error above."
                } else if self.slurm.busy || self.slurm.snapshot.is_none() {
                    "Waiting for scheduler status…"
                } else {
                    "Not present in the latest scheduler query."
                });
                self.allocation_owner_ui(ui, ctx, info.allocation.as_ref().unwrap());
            });
        }
        let mut dismiss = None;
        for owner in self
            .slurm
            .owners
            .iter()
            .filter(|owner| !owner.view.is_alive())
        {
            layout::card(ui, palette, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("{} · scheduler log closed", owner.info.name));
                    if ui
                        .add(crate::keyboard::Button::outlined("Dismiss log"))
                        .clicked()
                    {
                        dismiss = Some(owner.info.id.clone());
                    }
                });
                ui.monospace(owner.view.contents());
            });
        }
        if let Some(id) = dismiss {
            self.slurm.owners.retain(|owner| owner.info.id != id);
        }
    }
}
