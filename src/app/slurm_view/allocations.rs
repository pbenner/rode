//! Allocation resource summaries and explicit, UID-checked release actions.
use super::*;

impl EditorApp {
    pub(super) fn slurm_allocations_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        if !self.slurm.error.is_empty() {
            ui.colored_label(palette.muted, &self.slurm.error);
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
        ui.strong(format!(
            "{allocated} GPUs allocated{}",
            if unknown > 0 {
                format!(" · {unknown} allocations have unknown GPU counts")
            } else {
                String::new()
            }
        ));
        ui.label(
            palette.tag(
                "Scheduler allocations, not GPU utilization. Pending GPU requests are separate.",
            ),
        );
        if !snapshot.warning.is_empty() {
            ui.colored_label(palette.muted, snapshot.warning);
        }
        for job in snapshot.jobs {
            layout::card(ui, palette, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("Job {} · {}", job.id, job.state));
                    ui.label(format!(
                        "{} GPUs {}",
                        job.gpus
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| "?".into()),
                        if job.allocated() {
                            "allocated"
                        } else {
                            "requested"
                        }
                    ));
                    let action = if job.state == "PENDING" {
                        "Cancel queued allocation"
                    } else {
                        "Release allocation"
                    };
                    let release =
                        ui.add_enabled(!self.slurm.busy, crate::keyboard::Button::outlined(action));
                    super::ui_probe::button(ui, action, &release);
                    if release.clicked() {
                        self.sessions.confirm = Some(Confirm::Release(job.clone()));
                    }
                });
                let name = self
                    .sessions
                    .available
                    .iter()
                    .find(|info| is_owner(info) && info.allocation.as_ref() == Some(&job.name))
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
                ui.strong(&info.name);
                ui.label("Waiting for scheduler status…");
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
