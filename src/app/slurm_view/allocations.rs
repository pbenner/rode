//! Allocation summaries and confirmed scheduler or native-owner cancellation.
use super::*;

fn cancel_label(job: &slurm::Job) -> &'static str {
    if job.state == "PENDING" {
        "Cancel queued allocation"
    } else {
        "Cancel allocation"
    }
}

fn allocation_total(ui: &mut egui::Ui, resource: &str, counts: impl Iterator<Item = Option<u64>>) {
    let (total, unknown) = counts.fold((0u64, 0usize), |(total, unknown), count| match count {
        Some(count) => (total.saturating_add(count), unknown),
        None => (total, unknown + 1),
    });
    let units = if total == 1 {
        resource.into()
    } else {
        format!("{resource}s")
    };
    ui.strong(if unknown > 0 && total == 0 {
        format!("Allocated {resource} counts unavailable")
    } else if unknown > 0 {
        format!("{total} {units} confirmed allocated · {unknown} {resource} allocation counts unavailable")
    } else {
        format!("{total} {units} allocated")
    });
}

/// Matching resource labels keep request/allocated semantics independent: a
/// cluster may report allocated CPUs while omitting its allocated GPU counters.
fn job_resources(ui: &mut egui::Ui, job: &slurm::Job) {
    let gpu_confirmed = job.allocated() && job.gpus.is_some();
    let gpu_count = if gpu_confirmed {
        job.gpus
    } else {
        job.requested_gpus
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 20.;
        for (resource, probe, count, allocated) in [
            ("CPU", "cpus", job.cpus(), job.allocated()),
            ("GPU", "gpus", gpu_count, gpu_confirmed),
        ] {
            let text = format!(
                "{} {}{} {}",
                count.map(|n| n.to_string()).unwrap_or_else(|| "?".into()),
                resource,
                if count == Some(1) { "" } else { "s" },
                if allocated { "allocated" } else { "requested" }
            );
            let label = ui.add(egui::Label::new(RichText::new(&text).strong()).extend());
            ui_probe::value(ui, &format!("slurm-job-{probe}:{}", job.id), &label, &text);
            if resource == "GPU" && job.allocated() && !gpu_confirmed {
                label.on_hover_text(
                    "Slurm's allocated GPU count is unavailable; showing its GPU request.",
                );
            }
        }
    });
}

impl EditorApp {
    /// Share the same actions between the trailing header and compact card footer.
    fn allocation_actions_ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        job: &slurm::Job,
        owner: Option<&rode_session::Info>,
    ) {
        if job.state == "RUNNING" && job.id.bytes().all(|b| b.is_ascii_digit()) {
            let button = ui.add(crate::keyboard::Button::outlined("Start model server…"));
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
        let action = cancel_label(job);
        let ready = if owner.is_some() {
            !self.session_busy()
        } else {
            !self.slurm.busy
        };
        let cancel = ui.add_enabled(ready, crate::keyboard::Button::outlined(action));
        ui_probe::button(ui, action, &cancel);
        ui_probe::button(ui, &format!("slurm-job-cancel:{}", job.id), &cancel);
        if let Some(owner) = owner {
            ui_probe::button(ui, &format!("slurm-owner-cancel:{}", owner.id), &cancel);
        }
        if cancel.clicked() {
            if let Some(owner) = owner {
                self.confirm_allocation_owner_cancel(owner, Some(job));
            } else {
                self.sessions.confirm = Some(Confirm::Release(job.clone()));
            }
        }
    }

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
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 20.;
            allocation_total(
                ui,
                "CPU",
                snapshot
                    .jobs
                    .iter()
                    .filter(|job| job.allocated())
                    .map(slurm::Job::cpus),
            );
            allocation_total(
                ui,
                "GPU",
                snapshot
                    .jobs
                    .iter()
                    .filter(|job| job.allocated())
                    .map(|job| job.gpus),
            );
        });
        ui.label(
            palette
                .tag("Scheduler allocations, not live utilization. Pending requests are separate."),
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
                let name = owner
                    .as_ref()
                    .map_or(job.name.as_str(), |info| info.name.as_str());
                let name = if name.trim().is_empty() {
                    "Allocation"
                } else {
                    name
                };
                let status = match job.state.as_str() {
                    "RUNNING" => "✓ Running",
                    "PENDING" => "Queued",
                    "CONFIGURING" => "Starting…",
                    state => state,
                };
                let title_width = egui::WidgetText::from(RichText::new(name).strong())
                    .into_galley(
                        ui,
                        Some(egui::TextWrapMode::Extend),
                        f32::INFINITY,
                        egui::TextStyle::Body,
                    )
                    .size()
                    .x;
                let spacing = ui.spacing().item_spacing.x;
                let mut actions_width = layout::button_width(ui, cancel_label(&job));
                if running && job.id.bytes().all(|b| b.is_ascii_digit()) {
                    actions_width += layout::button_width(ui, "Start model server…") + spacing;
                }
                let inline_actions = title_width
                    + layout::button_width(ui, status)
                    + actions_width
                    + 4. * spacing
                    + 16.
                    <= ui.available_width();
                ui.horizontal_wrapped(|ui| {
                    let title = ui.add(egui::Label::new(RichText::new(name).strong()).wrap());
                    ui_probe::value(ui, &format!("slurm-job-name:{}", job.id), &title, name);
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
                            ui.label(RichText::new(status).strong().color(color))
                        });
                    ui_probe::button(
                        ui,
                        &format!("slurm-job-status:{}:{}", job.id, job.state),
                        &badge.inner,
                    );
                    if inline_actions {
                        ui.add_space(
                            (ui.available_rect_before_wrap().width() - actions_width - spacing)
                                .max(0.),
                        );
                        self.allocation_actions_ui(ui, ctx, &job, owner.as_ref());
                    }
                });
                job_resources(ui, &job);
                let mut details = vec![
                    format!("Job {}", job.id),
                    format!("{} elapsed", job.elapsed),
                    format!("{} left", job.remaining),
                ];
                if let Some(memory) = job.resource("mem") {
                    details.push(format!("{memory} memory"));
                }
                if !matches!(job.nodes.trim(), "" | "N/A" | "(null)" | "None") {
                    details.push(format!("Node {}", job.nodes));
                } else if !job.allocated() {
                    details.push("Node not assigned".into());
                }
                ui.add(
                    egui::Label::new(RichText::new(details.join(" · ")).color(palette.muted))
                        .wrap(),
                )
                .on_hover_text(format!(
                    "Scheduler job: {}\nAccounting resources: {}",
                    job.name, job.tres
                ));
                if !inline_actions {
                    ui.horizontal_wrapped(|ui| {
                        self.allocation_actions_ui(ui, ctx, &job, owner.as_ref())
                    });
                }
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
