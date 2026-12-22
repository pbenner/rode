//! Read-only scheduler snapshots for the explicitly selected monitor host.
//! Slow scheduler queries have their own bounded request slot and cadence.
use super::*;
use crate::app::slurm_view::{overview, resources};
use crate::slurm;

pub(in crate::app) const INTERVAL: Duration = Duration::from_secs(30);

pub(in crate::app) struct Reply {
    pub overview: Result<slurm::Overview, String>,
    pub allocations: Result<slurm::Snapshot, String>,
    pub reservations: Result<crate::gpu::Reservations, String>,
}

#[derive(Default)]
pub(in crate::app) struct State {
    overview: Option<slurm::Overview>,
    allocations: Option<slurm::Snapshot>,
    reservations: Option<crate::gpu::Reservations>,
    reservations_received: Option<Instant>,
    overview_received: Option<Instant>,
    allocations_received: Option<Instant>,
    overview_error: String,
    allocations_error: String,
    reservations_error: String,
    last: Option<Instant>,
    busy: bool,
    discard_pending: bool,
}

impl State {
    pub(super) fn gpu_jobs(&self, gpu: &project::Gpu) -> Vec<String> {
        if self
            .reservations_received
            .is_none_or(|received| received.elapsed() > INTERVAL * 2)
        {
            return vec![];
        }
        self.reservations
            .as_ref()
            .into_iter()
            .flat_map(|r| &r.jobs)
            .filter(|job| {
                let identity = if gpu.id.starts_with("GPU-")
                    && job.identities.iter().any(|id| id.starts_with("GPU-"))
                {
                    job.identities.contains(&gpu.id)
                } else {
                    job.identities.iter().any(|id| gpu.matches(id))
                };
                identity
                    || job
                        .devices
                        .iter()
                        .any(|device| gpu.devices.contains(device))
            })
            .map(|job| job.job.clone())
            .collect()
    }
    pub(in crate::app) fn due(&self, now: Instant) -> bool {
        !self.busy
            && self
                .last
                .is_none_or(|last| now.saturating_duration_since(last) >= INTERVAL)
    }

    pub(in crate::app) fn begin(&mut self) -> bool {
        if self.busy {
            return false;
        }
        self.busy = true;
        true
    }

    pub(super) fn suspend(&mut self) {
        self.discard_pending |= self.busy;
    }

    pub(super) fn refresh(&mut self) {
        self.last = None;
    }

    /// Keep ownership of any old host request until its reply is drained.
    pub(in crate::app) fn reset_host(&mut self) {
        *self = Self {
            busy: self.busy,
            discard_pending: self.busy,
            ..Default::default()
        };
    }

    pub(in crate::app) fn discard_completion(&mut self) {
        self.busy = false;
        self.discard_pending = false;
    }

    pub(in crate::app) fn complete(&mut self, reply: Reply, active: bool, now: Instant) {
        self.busy = false;
        let discard = std::mem::take(&mut self.discard_pending);
        if !active || discard {
            return;
        }
        // Back off after failures as well as successes, independently of host telemetry.
        self.last = Some(now);
        // Reservation highlights must not survive a failed/ambiguous ownership check.
        match reply.reservations {
            Ok(snapshot) => {
                self.reservations = Some(snapshot);
                self.reservations_received = Some(now);
                self.reservations_error.clear();
            }
            Err(error) => {
                self.reservations = None;
                self.reservations_received = None;
                self.reservations_error = error.chars().take(1024).collect();
            }
        }
        match reply.overview {
            Ok(snapshot) => {
                self.overview = Some(snapshot);
                self.overview_received = Some(now);
                self.overview_error.clear();
            }
            Err(error) => self.overview_error = error.chars().take(1024).collect(),
        }
        match reply.allocations {
            Ok(snapshot) => {
                self.allocations = Some(snapshot);
                self.allocations_received = Some(now);
                self.allocations_error.clear();
            }
            Err(error) => self.allocations_error = error.chars().take(1024).collect(),
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        active: bool,
        ready: bool,
        palette: theme::Palette,
    ) {
        ui.horizontal_wrapped(|ui| {
            let refresh = ui.add_enabled(
                active && ready && !self.busy,
                crate::keyboard::Button::new("Refresh scheduler"),
            ).on_hover_text("Refresh now. Scheduler status updates automatically every 30 seconds while monitoring is running.");
            ui_probe::button(ui, "monitor-slurm-refresh", &refresh);
            if refresh.clicked() {
                self.refresh();
                ui.ctx().request_repaint();
            }
            ui.small(if active { "Refreshes every 30 seconds" } else { "Stopped · cached scheduler figures" });
        });
        if !active && self.overview.is_none() && self.allocations.is_none() {
            ui.label("Start monitoring to query this host's Slurm queue and your allocations.");
            return;
        }
        ui.add_space(8.);
        if !self.reservations_error.is_empty() && self.allocations_error.is_empty() {
            let error = ui.add(
                egui::Label::new(palette.tag(format!(
                    "GPU reservation mapping unavailable. {}",
                    self.reservations_error
                )))
                .wrap(),
            );
            ui_probe::button(ui, "monitor-gpu-reservations-error", &error);
        }
        if let Some(reservations) = &self.reservations
            && !reservations.note.is_empty()
        {
            ui.add(egui::Label::new(palette.tag(&reservations.note)).wrap());
        }
        overview::show(
            ui,
            self.overview.as_ref(),
            self.overview_received,
            self.busy,
            &self.overview_error,
            palette,
            "monitor-slurm-overview",
        );
        let card = layout::card(ui, palette, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("Your allocations");
                if let Some(received) = self.allocations_received {
                    ui.small(format!("Updated {}s ago", received.elapsed().as_secs()));
                }
            });
            if !self.allocations_error.is_empty() {
                let error = ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "{} {}",
                            if self.allocations.is_some() {
                                "Refresh failed; showing previous allocations."
                            } else {
                                "Allocations unavailable."
                            },
                            self.allocations_error,
                        ))
                        .color(palette.muted),
                    )
                    .wrap(),
                );
                ui_probe::button(ui, "monitor-slurm-allocations-error", &error);
            }
            let Some(snapshot) = &self.allocations else {
                if self.allocations_error.is_empty() {
                    ui.label("Loading your allocations…");
                }
                return;
            };
            ui.horizontal_wrapped(|ui| {
                resources::total(
                    ui,
                    "CPU",
                    snapshot
                        .jobs
                        .iter()
                        .filter(|j| j.allocated())
                        .map(slurm::Job::cpus),
                );
                resources::total(
                    ui,
                    "GPU",
                    snapshot
                        .jobs
                        .iter()
                        .filter(|j| j.allocated())
                        .map(|j| j.gpus),
                );
            });
            ui.add(egui::Label::new(palette.tag("Scheduler reservations, not live utilization. Queued requests are listed separately.")).wrap());
            if !snapshot.warning.is_empty() {
                ui.add(
                    egui::Label::new(RichText::new(&snapshot.warning).color(palette.muted)).wrap(),
                );
            }
            if snapshot.jobs.is_empty() {
                ui.label("No active or queued allocations for your account on this host.");
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt("monitor-slurm-jobs")
                .min_scrolled_height(180.)
                .max_height(380.)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for job in &snapshot.jobs {
                        ui.separator();
                        let row = ui.vertical(|ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("Job {} · {}", job.id, job.name))
                                            .strong(),
                                    )
                                    .wrap(),
                                );
                                ui.colored_label(
                                    if job.state == "RUNNING" {
                                        palette.success
                                    } else {
                                        palette.accent
                                    },
                                    &job.state,
                                );
                            });
                            resources::job(ui, job, "monitor-slurm-job");
                            if let Some(memory) = job.resource("mem") {
                                ui.label(format!(
                                    "Memory · {memory} {}",
                                    if job.allocated() {
                                        "allocated"
                                    } else {
                                        "requested"
                                    }
                                ));
                            }
                            ui.add(
                                egui::Label::new(format!(
                                    "{} · {}",
                                    if job.state == "PENDING" {
                                        "Waiting"
                                    } else {
                                        "Nodes"
                                    },
                                    job.nodes
                                ))
                                .wrap(),
                            );
                            ui.add(
                                egui::Label::new(palette.tag(format!(
                                    "{} elapsed · {} left",
                                    job.elapsed, job.remaining
                                )))
                                .wrap(),
                            );
                        });
                        ui_probe::button(
                            ui,
                            &format!("monitor-slurm-job:{}", job.id),
                            &row.response,
                        );
                    }
                });
        });
        ui_probe::button(ui, "monitor-slurm-allocations", &card.response);
    }
}

#[cfg(test)]
mod tests;
