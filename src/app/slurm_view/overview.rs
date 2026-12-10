//! Disposable aggregate scheduler cache. Visibility controls reads; no allocation is attached.
use super::*;
use anyhow::Context as _;

const INTERVAL: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(in crate::app) struct State {
    snapshot: Option<slurm::Overview>,
    last: Option<Instant>,
    received: Option<Instant>,
    busy: bool,
    epoch: u64,
    error: String,
}
impl State {
    fn due(&self, now: Instant) -> bool {
        !self.busy
            && self
                .last
                .is_none_or(|last| now.saturating_duration_since(last) >= INTERVAL)
    }
    pub(in crate::app) fn reset(&mut self) {
        *self = Self {
            epoch: self.epoch.wrapping_add(1),
            ..Default::default()
        };
    }
    fn begin(&mut self, now: Instant) -> Option<u64> {
        if self.busy {
            return None;
        }
        self.busy = true;
        self.last = Some(now);
        self.epoch = self.epoch.wrapping_add(1);
        Some(self.epoch)
    }
    pub(in crate::app) fn complete(
        &mut self,
        epoch: u64,
        result: Result<project::Response, String>,
    ) {
        if epoch != self.epoch {
            return;
        }
        self.busy = false;
        match result {
            Ok(project::Response::SlurmOverview(snapshot)) => {
                self.snapshot = Some(snapshot);
                self.received = Some(Instant::now());
                self.error.clear();
            }
            Ok(_) => self.error = "Unexpected scheduler overview response".into(),
            Err(error) => self.error = error.chars().take(1024).collect(),
        }
    }
}

fn usage_labels(usage: &slurm::Usage, unknown: bool) -> (String, String) {
    if usage.total == 0 {
        return (
            "—".into(),
            if unknown {
                "Counts unavailable"
            } else {
                "None reported"
            }
            .into(),
        );
    }
    let unavailable = usage
        .total
        .saturating_sub(usage.reserved.saturating_add(usage.available));
    let mut details = format!("{} available", usage.available);
    if unavailable > 0 {
        details.push_str(&format!(" · {unavailable} unavailable"));
    }
    (
        format!("{} / {} reserved", usage.reserved, usage.total),
        details,
    )
}
fn text_width(ui: &egui::Ui, text: &str, style: egui::TextStyle) -> f32 {
    let font = style.resolve(ui.style());
    ui.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(text.into(), font, ui.visuals().text_color())
            .size()
            .x
    })
}
fn usage_width(ui: &egui::Ui, name: &str, usage: &slurm::Usage, unknown: bool) -> f32 {
    let (summary, details) = usage_labels(usage, unknown);
    (text_width(ui, name, egui::TextStyle::Body)
        + text_width(ui, &summary, egui::TextStyle::Body)
        + ui.spacing().item_spacing.x * 2.)
        .max(text_width(ui, &details, egui::TextStyle::Small))
}
fn usage(
    ui: &mut egui::Ui,
    name: &str,
    usage: &slurm::Usage,
    unknown: bool,
    palette: theme::Palette,
) {
    let (summary, details) = usage_labels(usage, unknown);
    // Keep headings and counts on the same baseline whenever they fit. In a
    // narrow detached panel, wrap the whole count instead of clipping it.
    if ui.available_width() >= usage_width(ui, name, usage, unknown) {
        ui.horizontal(|ui| {
            ui.strong(name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(&summary);
            });
        });
    } else {
        ui.strong(name);
        ui.add(egui::Label::new(&summary).wrap());
    }
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.), egui::Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 2, palette.muted.gamma_multiply(0.3));
    let mut x = rect.left();
    if usage.total > 0 {
        for (count, color) in [
            (usage.reserved, palette.accent),
            (usage.available, palette.success),
        ] {
            let right =
                (x + rect.width() * (count as f64 / usage.total as f64) as f32).min(rect.right());
            if right > x {
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(x, rect.top()),
                        egui::pos2(right, rect.bottom()),
                    ),
                    0,
                    color,
                );
            }
            x = right;
        }
        response.on_hover_text(format!("{name}: {summary}; {details}"));
    }
    ui.add(egui::Label::new(RichText::new(details).small().color(palette.muted)).wrap());
}
fn resources(ui: &mut egui::Ui, capacity: &slurm::Capacity, palette: theme::Palette) {
    let gpu_name = if capacity.unknown_gpu_nodes > 0 && capacity.gpus.total > 0 {
        "Known GPU slots"
    } else {
        "GPU slots"
    };
    let unknown = capacity.unknown_gpu_nodes > 0;
    let minimum = usage_width(ui, "CPUs", &capacity.cpus, false).max(usage_width(
        ui,
        gpu_name,
        &capacity.gpus,
        unknown,
    ));
    let spacing = ui.spacing().item_spacing.x;
    let gutter = spacing * 3.;
    // Use real font metrics and the current counts, with a clear column gutter.
    if ui.available_width() >= minimum * 2. + gutter {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = gutter;
            ui.columns(2, |cols| {
                for column in cols.iter_mut() {
                    column.spacing_mut().item_spacing.x = spacing;
                }
                usage(&mut cols[0], "CPUs", &capacity.cpus, false, palette);
                usage(&mut cols[1], gpu_name, &capacity.gpus, unknown, palette);
            });
        });
    } else {
        usage(ui, "CPUs", &capacity.cpus, false, palette);
        ui.add_space(ui.spacing().item_spacing.y);
        usage(ui, gpu_name, &capacity.gpus, unknown, palette);
    }
    let mut details = format!(
        "{} nodes · {} idle · {} unavailable",
        capacity.nodes, capacity.idle_nodes, capacity.unavailable_nodes
    );
    if unknown {
        details.push_str(&format!(
            " · GPU counts unknown on {} node{}",
            capacity.unknown_gpu_nodes,
            if capacity.unknown_gpu_nodes == 1 {
                ""
            } else {
                "s"
            }
        ));
    }
    ui.add(egui::Label::new(RichText::new(details).small().color(palette.muted)).wrap());
}
impl EditorApp {
    pub(super) fn refresh_slurm_overview(&mut self, ctx: &egui::Context) {
        let Some(epoch) = self.slurm.overview.begin(Instant::now()) else {
            return;
        };
        let request = Request::Tool {
            request: project::Request::SlurmOverview {
                root: self.session_plan().root,
                queue: self.slurm_programs().0,
                info: self.slurm_info_program(),
            },
        };
        let work = self.capture_work(execution::Scope::Host, ctx);
        std::thread::spawn(move || {
            let result = work
                .target
                .request(&request)
                .and_then(|r| r.tool.context("Missing scheduler overview response"))
                .map_err(|e| format!("{e:#}"));
            work.send(WorkspaceEvent::Session {
                job: Job::SlurmOverview(epoch),
                result,
            });
        });
    }
    pub(super) fn slurm_overview_tick(&mut self, ctx: &egui::Context) {
        if self.slurm.overview.due(Instant::now()) {
            self.refresh_slurm_overview(ctx);
        }
        ctx.request_repaint_after(Duration::from_secs(2));
    }
    pub(super) fn slurm_overview_ui(&mut self, ui: &mut egui::Ui) {
        let palette = self.themes.active().palette;
        let overview = &self.slurm.overview;
        let card = layout::card(ui, palette, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("Queue overview").on_hover_text(
                    "Jobs and capacity visible to your account. Capacity shows scheduler reservations, not live GPU utilization. Free resources alone do not predict when a request will start.",
                );
                if let Some(received) = overview.received {
                    ui.small(if overview.busy {
                        "Updating…".into()
                    } else {
                        format!("Updated {}s ago", received.elapsed().as_secs())
                    });
                }
            });
            if !overview.error.is_empty() {
                let error = ui.add(
                    egui::Label::new(
                        RichText::new(if overview.snapshot.is_some() {
                            format!(
                                "Refresh failed; showing previous figures. {}",
                                overview.error
                            )
                        } else {
                            format!("Overview unavailable. {}", overview.error)
                        })
                        .color(palette.muted),
                    )
                    .wrap(),
                );
                ui_probe::button(ui, "slurm-overview-error", &error);
            }
            let Some(snapshot) = &overview.snapshot else {
                if overview.error.is_empty() {
                    ui.label("Loading scheduler overview…");
                }
                return;
            };
            if let Some(jobs) = &snapshot.jobs {
                ui.horizontal_wrapped(|ui| {
                    for (name, value, probe) in [
                        ("running", jobs.running, "slurm-overview-running"),
                        ("queued", jobs.queued, "slurm-overview-queued"),
                        ("other active", jobs.other, "slurm-overview-other"),
                    ] {
                        if name == "other active" && value == 0 {
                            continue;
                        }
                        let label = ui.strong(format!("{value} {name}"));
                        ui_probe::value(ui, probe, &label, &value.to_string());
                    }
                });
            } else {
                ui.label("Job counts unavailable");
            }
            if let Some(capacity) = &snapshot.capacity {
                resources(ui, capacity, palette);
            } else {
                ui.label("Partition capacity unavailable");
            }
            if !snapshot.warning.is_empty() {
                let warning = ui.add(
                    egui::Label::new(RichText::new(&snapshot.warning).color(palette.muted)).wrap(),
                );
                ui_probe::button(ui, "slurm-overview-warning", &warning);
            }
            if !snapshot.partitions.is_empty() {
                let header = crate::keyboard::collapsing(
                    ui,
                    format!("Partitions ({})", snapshot.partitions.len()),
                    |ui| {
                        ui.small("Partitions can share nodes and pending jobs; their figures should not be added together.");
                        for partition in &snapshot.partitions {
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                ui.add(
                                    egui::Label::new(RichText::new(&partition.name).strong())
                                        .wrap(),
                                );
                                if let Some(jobs) = &partition.jobs {
                                    ui.label(format!(
                                        "{} running · {} queued",
                                        jobs.running, jobs.queued
                                    ));
                                }
                            });
                            if let Some(capacity) = &partition.capacity {
                                resources(ui, capacity, palette);
                            }
                        }
                    },
                );
                ui_probe::button(ui, "slurm-overview-partitions", &header.header_response);
                if header.fully_open() {
                    ui_probe::button(
                        ui,
                        "slurm-overview-partitions-open",
                        &header.header_response,
                    );
                } else if header.fully_closed() {
                    ui_probe::button(
                        ui,
                        "slurm-overview-partitions-closed",
                        &header.header_response,
                    );
                }
            }
        });
        ui_probe::button(ui, "slurm-overview", &card.response);
        ui.add_space(8.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capacity_meters_fit_and_align_across_widths_fonts_and_display_scales() {
        let palette = crate::theme::Theme::builtins()
            .into_iter()
            .find(|theme| theme.id == "carbon")
            .unwrap()
            .palette;
        let sample = slurm::Capacity {
            cpus: slurm::Usage {
                total: 128,
                reserved: 40,
                available: 72,
            },
            gpus: slurm::Usage {
                total: 8,
                reserved: 4,
                available: 1,
            },
            nodes: 3,
            idle_nodes: 1,
            unavailable_nodes: 1,
            ..Default::default()
        };
        for width in [300., 520., 1040.] {
            for size in [12., 16., 22.] {
                for scale in [0.75, 1., 2.] {
                    for kind in ["normal", "none", "unknown", "large"] {
                        let mut capacity = sample.clone();
                        match kind {
                            "none" => capacity.gpus = Default::default(),
                            "unknown" => {
                                capacity.gpus = Default::default();
                                capacity.unknown_gpu_nodes = 1;
                            }
                            "large" => {
                                capacity.cpus = slurm::Usage {
                                    total: 1_000_000_000,
                                    reserved: 123_456_789,
                                    available: 800_000_000,
                                };
                                capacity.unknown_gpu_nodes = 1;
                            }
                            _ => {}
                        }
                        let ctx = egui::Context::default();
                        crate::theme::install(&ctx, palette);
                        ctx.set_pixels_per_point(scale);
                        ctx.style_mut(|style| {
                            style
                                .text_styles
                                .insert(egui::TextStyle::Body, egui::FontId::proportional(size));
                            style.text_styles.insert(
                                egui::TextStyle::Small,
                                egui::FontId::proportional(size - 2.),
                            );
                        });
                        let input = egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 1200.),
                            )),
                            ..Default::default()
                        };
                        // Applying a zoom first rebases the previous viewport.
                        // Supply the settled geometry before inspecting paint.
                        let _ = ctx.run(input.clone(), |_| {});
                        let output = ctx.run(input, |ctx| {
                            egui::CentralPanel::default()
                                .frame(egui::Frame::NONE)
                                .show(ctx, |ui| resources(ui, &capacity, palette));
                        });
                        let labels: Vec<_> = output
                            .shapes
                            .iter()
                            .filter_map(|shape| match &shape.shape {
                                egui::Shape::Text(text) => Some((
                                    text.galley.text(),
                                    text.galley.rect.translate(text.pos.to_vec2()),
                                )),
                                _ => None,
                            })
                            .collect();
                        for (i, (text, rect)) in labels.iter().enumerate() {
                            assert!(
                                rect.left() >= -0.5 && rect.right() <= width + 0.5,
                                "{width}px, font {size}, scale {scale}, {kind}: {text:?} escapes the panel: {rect:?}"
                            );
                            for (other, bounds) in &labels[i + 1..] {
                                let overlap = rect.intersect(*bounds);
                                assert!(
                                    overlap.width() < 0.5 || overlap.height() < 0.5,
                                    "{width}px, font {size}, scale {scale}, {kind}: {text:?} overlaps {other:?}"
                                );
                            }
                        }
                        let bars: Vec<_> = output
                            .shapes
                            .iter()
                            .filter_map(|shape| match &shape.shape {
                                egui::Shape::Rect(rect)
                                    if rect.fill == palette.muted.gamma_multiply(0.3) =>
                                {
                                    Some(rect.rect)
                                }
                                _ => None,
                            })
                            .collect();
                        assert_eq!(
                            bars.len(),
                            2,
                            "Both resource rows need an aligned meter, including missing GPU data"
                        );
                        if (bars[0].top() - bars[1].top()).abs() < 0.5 {
                            let cpu = labels.iter().find(|(t, _)| *t == "CPUs").unwrap().1;
                            let gpu = labels
                                .iter()
                                .find(|(t, _)| t.ends_with("GPU slots"))
                                .unwrap()
                                .1;
                            assert!(
                                (cpu.top() - gpu.top()).abs() < 0.5,
                                "Column headings are misaligned"
                            );
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn failures_keep_previous_figures_and_reset_clears_the_host_cache() {
        let now = Instant::now();
        let mut state = State::default();
        assert!(state.due(now));
        let epoch = state.begin(now).unwrap();
        assert!(state.begin(now).is_none());
        assert!(!state.due(now + INTERVAL));
        let snapshot = slurm::Overview {
            jobs: Some(slurm::JobCounts {
                running: 4,
                queued: 12,
                other: 0,
            }),
            ..Default::default()
        };
        state.complete(
            epoch,
            Ok(project::Response::SlurmOverview(snapshot.clone())),
        );
        assert!(!state.due(now + Duration::from_secs(29)));
        assert!(state.due(now + INTERVAL));
        state.complete(epoch, Err("Scheduler unavailable".into()));
        assert_eq!(state.snapshot, Some(snapshot));
        assert_eq!(state.error, "Scheduler unavailable");
        state.reset();
        // A pending query cannot restore obsolete data after host/settings reset.
        state.complete(
            epoch,
            Ok(project::Response::SlurmOverview(Default::default())),
        );
        assert!(state.snapshot.is_none() && state.received.is_none() && state.error.is_empty());
        assert!(state.due(now));
    }
}
