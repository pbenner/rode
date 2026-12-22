//! Scheduler ownership, backoff and layout checks use explicit completions, not sleeps.
use super::*;

fn reply() -> Reply {
    Reply {
        reservations: Ok(Default::default()),
        overview: Ok(slurm::Overview {
            jobs: Some(slurm::JobCounts { running: 4, queued: 12, other: 0 }),
            capacity: Some(slurm::Capacity {
                cpus: slurm::Usage { total: 128, reserved: 80, available: 48 },
                gpus: slurm::Usage { total: 8, reserved: 3, available: 5 },
                nodes: 2, idle_nodes: 1, ..Default::default()
            }),
            ..Default::default()
        }),
        allocations: Ok(slurm::parse(concat!(
            "42|RUNNING|3:00|57:00|gpu01|cpu=8,mem=80G,gres/gpu=1|gres/gpu:1|N/A|cpu=8|N/A|1|1|*|training\n",
            "43|PENDING|0:00|1:00:00|(Resources)|cpu=4,mem=40G|gres/gpu:2|N/A|cpu=4|N/A|1|1|*|waiting\n"
        )).unwrap()),
    }
}

#[test]
fn scheduler_has_an_independent_cadence_and_keeps_partial_successes() {
    let now = Instant::now();
    let mut state = State::default();
    assert!(state.due(now) && state.begin());
    assert!(!state.begin() && !state.due(now + INTERVAL));
    state.complete(reply(), true, now);
    assert!(!state.due(now + INTERVAL - Duration::from_millis(1)));
    assert!(state.due(now + INTERVAL));
    assert!(state.begin());
    state.complete(
        Reply {
            reservations: Err("scontrol unavailable".into()),
            overview: Err("sinfo unavailable".into()),
            allocations: Ok(Default::default()),
        },
        true,
        now + INTERVAL,
    );
    assert_eq!(
        state
            .overview
            .as_ref()
            .unwrap()
            .jobs
            .as_ref()
            .unwrap()
            .queued,
        12
    );
    assert_eq!(state.overview_received, Some(now));
    assert!(!state.overview_error.is_empty());
    assert_eq!(state.reservations_error, "scontrol unavailable");
    assert!(state.reservations.is_none());
    assert!(state.allocations.as_ref().unwrap().jobs.is_empty());
    assert!(!state.due(now + INTERVAL + Duration::from_secs(1)));
    state.complete(reply(), true, now + INTERVAL * 2);
    assert!(state.reservations_error.is_empty());
}

#[test]
fn stop_restart_and_host_changes_drain_stale_scheduler_replies() {
    let mut monitor = super::super::State::default();
    monitor.set_active(true);
    assert!(monitor.scheduler.begin());
    monitor.set_active(false);
    monitor.set_active(true);
    assert!(!monitor.scheduler.begin());
    monitor.scheduler.complete(reply(), true, Instant::now());
    assert!(monitor.scheduler.overview.is_none());
    assert!(monitor.scheduler.due(Instant::now()));
    assert!(monitor.scheduler.begin());
    monitor.scheduler.reset_host();
    assert!(!monitor.scheduler.begin());
    monitor.scheduler.discard_completion();
    assert!(monitor.scheduler.begin());
    monitor.scheduler.complete(reply(), true, Instant::now());
    assert_eq!(
        monitor.scheduler.allocations.as_ref().unwrap().jobs.len(),
        2
    );
    monitor.set_active(false);
    assert!(monitor.scheduler.overview.is_some());
}

#[test]
fn scheduler_view_distinguishes_requests_and_allocations_and_fits_narrow_windows() {
    for theme in ["carbon", "studio"] {
        for width in [300., 640., 1280.] {
            for size in [12., 18.] {
                let palette = theme::Theme::builtin(theme).unwrap().palette;
                let ctx = egui::Context::default();
                theme::install(&ctx, palette);
                ctx.style_mut(|style| {
                    style
                        .text_styles
                        .insert(egui::TextStyle::Body, egui::FontId::proportional(size));
                });
                let mut state = State::default();
                let mut snapshot = reply();
                snapshot.reservations = Err("Driver query failed".into());
                state.complete(snapshot, true, Instant::now());
                let render = |state: &mut State| {
                    ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 1800.),
                            )),
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| {
                                let bounds = ui.max_rect();
                                state.show(ui, true, true, palette);
                                assert!(
                                    ui.min_rect().right() <= bounds.right() + 1.,
                                    "{theme}/{width}/{size}: {:?}",
                                    ui.min_rect()
                                );
                            });
                        },
                    )
                };
                render(&mut state);
                render(&mut state);
                let output = render(&mut state);
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) => Some(t.galley.text()),
                        _ => None,
                    })
                    .collect();
                for expected in [
                    "GPU reservation mapping unavailable. Driver query failed",
                    "4 running",
                    "12 queued",
                    "8 CPUs allocated",
                    "1 GPU allocated",
                    "4 CPUs requested",
                    "2 GPUs requested",
                    "Memory · 80G allocated",
                    "Memory · 40G requested",
                ] {
                    assert!(
                        labels.contains(&expected),
                        "{width}: Missing {expected}: {labels:?}"
                    );
                }
                // Long titles and reasons may put the next job below the scroll viewport.
                // Check their layout separately from the visible-value assertions above.
                state.allocations.as_mut().unwrap().jobs[0].name = "long-name-".repeat(16);
                state.allocations.as_mut().unwrap().jobs[0].nodes = "compute-node-".repeat(20);
                for _ in 0..3 {
                    render(&mut state);
                }
            }
        }
    }
}
