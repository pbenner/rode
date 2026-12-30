//! Bounded GPU process polling and a read-only host process table.
use super::*;

const INTERVAL: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(in crate::app) struct State {
    snapshot: Option<crate::gpu::Activity>,
    received: Option<Instant>,
    last: Option<Instant>,
    busy: bool,
    discard: bool,
    error: String,
    only_mine: bool,
}
impl State {
    pub(super) fn wake_after(&self, now: Instant) -> Duration {
        if self.busy {
            return INTERVAL;
        }
        self.last.map_or(Duration::ZERO, |last| {
            INTERVAL.saturating_sub(now.saturating_duration_since(last))
        })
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
        self.discard |= self.busy;
    }
    pub(super) fn refresh(&mut self) {
        self.last = None;
    }
    pub(in crate::app) fn reset_host(&mut self) {
        *self = Self {
            busy: self.busy,
            discard: self.busy,
            only_mine: self.only_mine,
            ..Default::default()
        };
    }
    pub(in crate::app) fn discard_completion(&mut self) {
        self.busy = false;
        self.discard = false;
    }
    pub(in crate::app) fn complete(
        &mut self,
        result: Result<crate::gpu::Activity, String>,
        active: bool,
        now: Instant,
    ) {
        self.busy = false;
        let discard = std::mem::take(&mut self.discard);
        if !active || discard {
            return;
        }
        self.last = Some(now);
        match result {
            Ok(snapshot) => {
                self.snapshot = Some(snapshot);
                self.received = Some(now);
                self.error.clear();
            }
            Err(error) => self.error = error.chars().take(1024).collect(),
        }
    }
    pub(super) fn mine_on(&self, gpu: &project::Gpu) -> usize {
        if !self.error.is_empty() || self.received.is_none_or(|at| at.elapsed() > INTERVAL * 3) {
            return 0;
        }
        self.snapshot.as_ref().map_or(0, |snapshot| {
            snapshot
                .processes
                .iter()
                .filter(|p| p.own && gpu.matches(&p.gpu))
                .count()
        })
    }
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        sample: Option<&project::Monitor>,
        active: bool,
        palette: theme::Palette,
    ) {
        let card = layout::card(ui, palette, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("GPU processes");
                let filter =
                    crate::keyboard::checkbox(ui, &mut self.only_mine, "Only my processes");
                ui_probe::button(ui, "monitor-gpu-only-mine", &filter);
                if let Some(at) = self.received {
                    ui.small(format!(
                        "Updated {}s ago{}",
                        at.elapsed().as_secs(),
                        if active {
                            " · refreshes every 2 seconds"
                        } else {
                            " · stopped"
                        }
                    ));
                }
            });
            ui.add(egui::Label::new(palette.tag("Processes visible on this host. GPU charts show total device activity, including shared clients. Other allocation nodes are not sampled automatically.")).wrap());
            if !self.error.is_empty() {
                let label = ui.add(
                    egui::Label::new(palette.tag(format!(
                        "{} {}",
                        if self.snapshot.is_some() {
                            "Refresh failed; showing previous process data."
                        } else {
                            "GPU process data unavailable."
                        },
                        self.error
                    )))
                    .wrap(),
                );
                ui_probe::button(ui, "monitor-gpu-process-error", &label);
            }
            let Some(snapshot) = &self.snapshot else {
                if self.error.is_empty() {
                    ui.label(if active {
                        "Reading GPU processes…"
                    } else {
                        "Start monitoring to read GPU processes."
                    });
                }
                return;
            };
            if !snapshot.note.is_empty() {
                ui.add(egui::Label::new(palette.tag(&snapshot.note)).wrap());
            }
            let count = snapshot
                .processes
                .iter()
                .filter(|p| !self.only_mine || p.own)
                .count();
            let label = ui.small(format!("{count} visible processes"));
            ui_probe::value(ui, "monitor-gpu-process-count", &label, &count.to_string());
            if count == 0 {
                ui.label("No GPU processes reported for this view.");
                return;
            }
            let wide = ui.available_width() >= 720.;
            if wide {
                egui::Frame::new().inner_margin(4).show(ui, |ui| {
                    columns(
                        ui,
                        ["GPU", "PID", "Owner", "Slurm job", "GPU memory", "Process"],
                        palette.muted,
                    )
                });
            }
            egui::ScrollArea::vertical()
                .id_salt("monitor-gpu-processes")
                .min_scrolled_height(140.)
                .max_height(380.)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for p in snapshot
                        .processes
                        .iter()
                        .filter(|p| !self.only_mine || p.own)
                    {
                        let gpu = sample
                            .and_then(|sample| sample.gpus.iter().find(|gpu| gpu.matches(&p.gpu)))
                            .map_or(p.gpu.as_str(), |gpu| gpu.name.as_str());
                        let pid = p.pid.to_string();
                        let owner = p.user.as_str();
                        let job = p.job.as_deref().unwrap_or("—");
                        let memory = p
                            .memory
                            .map(layout::bytes)
                            .unwrap_or_else(|| "Unavailable".into());
                        let row = egui::Frame::new()
                            .inner_margin(4)
                            .fill(if p.own {
                                palette.accent.gamma_multiply(0.10)
                            } else {
                                egui::Color32::TRANSPARENT
                            })
                            .show(ui, |ui| {
                                if wide {
                                    columns(
                                        ui,
                                        [gpu, &pid, owner, job, &memory, &p.name],
                                        if p.own { palette.accent } else { palette.text },
                                    );
                                } else {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("{gpu} · PID {pid} · {owner}"))
                                                .color(if p.own {
                                                    palette.accent
                                                } else {
                                                    palette.text
                                                }),
                                        )
                                        .wrap(),
                                    );
                                    ui.add(
                                        egui::Label::new(format!(
                                            "{} · GPU memory {memory} · Job {job}",
                                            p.name
                                        ))
                                        .wrap(),
                                    );
                                }
                            });
                        ui_probe::button(
                            ui,
                            &format!("monitor-gpu-process:{}:{}", p.gpu, p.pid),
                            &row.response,
                        );
                        ui_probe::value(
                            ui,
                            &format!("monitor-gpu-process-owner:{}:{}", p.gpu, p.pid),
                            &row.response,
                            owner,
                        );
                    }
                });
        });
        ui_probe::button(ui, "monitor-gpu-processes", &card.response);
    }
}

fn columns(ui: &mut egui::Ui, values: [&str; 6], color: egui::Color32) {
    let gap = ui.spacing().item_spacing.x;
    let available = ui.available_width() - gap * 5.;
    let widths = [
        available * 0.22,
        available * 0.08,
        available * 0.11,
        available * 0.13,
        available * 0.16,
        available * 0.30,
    ];
    ui.horizontal_top(|ui| {
        for (text, width) in values.into_iter().zip(widths) {
            ui.allocate_ui_with_layout(
                egui::vec2(width, 20.),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(width);
                    ui.add(egui::Label::new(RichText::new(text).color(color)).truncate())
                        .on_hover_text(text);
                },
            );
        }
    });
}

#[cfg(test)]
mod tests;
