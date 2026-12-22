use super::*;

fn sample() -> crate::gpu::Activity {
    crate::gpu::Activity {
        processes: vec![crate::gpu::Process {
            gpu: "GPU-a".into(),
            pid: 123,
            own: true,
            memory: Some(1024 * 1024),
            name: "worker".into(),
            ..Default::default()
        }],
        note: String::new(),
    }
}

#[test]
fn process_collection_is_bounded_and_stale_ownership_is_not_highlighted() {
    let mut state = State::default();
    let now = Instant::now();
    let gpu = project::Gpu {
        id: "GPU-a".into(),
        ..Default::default()
    };
    assert!(state.due(now) && state.begin());
    assert!(!state.begin() && !state.due(now + INTERVAL));
    state.suspend();
    state.refresh();
    state.complete(Ok(sample()), true, now);
    assert_eq!(state.mine_on(&gpu), 0);
    assert!(state.begin());
    state.complete(Ok(sample()), true, now);
    assert_eq!(state.mine_on(&gpu), 1);
    assert!(!state.due(now + INTERVAL - Duration::from_millis(1)));
    assert_eq!(
        state.wake_after(now + Duration::from_millis(700)),
        Duration::from_millis(1300)
    );
    assert!(state.due(now + INTERVAL));
    state.complete(Err("Driver unavailable".into()), true, now);
    assert_eq!(state.mine_on(&gpu), 0);
    assert!(state.snapshot.is_some());
    state.reset_host();
    assert!(state.snapshot.is_none());
}

#[test]
fn reservation_highlights_follow_device_files_and_fail_closed_when_mapping_is_lost() {
    let mut monitor = super::super::State::default();
    monitor.set_active(true);
    let now = Instant::now();
    let gpu = project::Gpu {
        id: "GPU-a".into(),
        devices: vec!["/dev/nvidia3".into()],
        ..Default::default()
    };
    let other = project::Gpu {
        id: "GPU-b".into(),
        devices: vec!["/dev/nvidia0".into()],
        ..Default::default()
    };
    monitor.scheduler.complete(
        super::super::scheduler::Reply {
            overview: Ok(Default::default()),
            allocations: Ok(Default::default()),
            reservations: Ok(crate::gpu::Reservations {
                jobs: vec![crate::gpu::Reservation {
                    job: "42".into(),
                    devices: vec!["/dev/nvidia3".into()],
                    identities: vec![],
                }],
                note: String::new(),
            }),
        },
        true,
        now,
    );
    assert!(monitor.gpu_badge(&gpu).contains("42"));
    assert!(monitor.gpu_badge(&other).is_empty());
    monitor.activity.complete(Ok(sample()), true, now);
    assert!(monitor.gpu_badge(&gpu).contains("1 GPU process"));
    monitor.scheduler.complete(
        super::super::scheduler::Reply {
            overview: Err("Unavailable".into()),
            allocations: Err("Unavailable".into()),
            reservations: Err("Unavailable".into()),
        },
        true,
        now,
    );
    assert!(!monitor.gpu_badge(&gpu).contains("42"));
    assert_eq!(monitor.gpu_badge(&gpu), "Your GPU processes · 1");
    monitor.activity.complete(Ok(Default::default()), true, now);
    assert!(monitor.gpu_badge(&gpu).is_empty());
}

#[test]
fn a_replaced_gpu_does_not_inherit_the_same_pci_slots_reservation() {
    let mut scheduler = super::super::scheduler::State::default();
    scheduler.complete(
        super::super::scheduler::Reply {
            overview: Ok(Default::default()),
            allocations: Ok(Default::default()),
            reservations: Ok(crate::gpu::Reservations {
                jobs: vec![crate::gpu::Reservation {
                    job: "42".into(),
                    devices: vec!["/dev/nvidia3".into()],
                    identities: vec!["GPU-a".into(), "pci:0000:03:00.0".into()],
                }],
                ..Default::default()
            }),
        },
        true,
        Instant::now(),
    );
    let mut gpu = project::Gpu {
        id: "GPU-a".into(),
        pci: "pci:0000:03:00.0".into(),
        ..Default::default()
    };
    assert_eq!(scheduler.gpu_jobs(&gpu), ["42"]);
    gpu.id = "GPU-replaced".into();
    assert!(scheduler.gpu_jobs(&gpu).is_empty());
}

#[test]
fn process_table_wraps_long_names_and_scrolls_in_narrow_panels() {
    for width in [300., 640., 1280.] {
        let ctx = egui::Context::default();
        let mut data = sample();
        data.processes[0].name = "long worker name ".repeat(10);
        data.processes[0].user = "user ".repeat(10);
        data.processes = (0..30)
            .map(|id| {
                let mut p = data.processes[0].clone();
                p.pid += id;
                p
            })
            .collect();
        let mut state = State::default();
        state.complete(Ok(data), true, Instant::now());
        for _ in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 1200.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let bounds = ui.max_rect();
                        state.show(ui, None, true, theme::Palette::default());
                        assert!(
                            ui.min_rect().right() <= bounds.right() + 1.,
                            "GPU table overflow at {width}: {:?}",
                            ui.min_rect()
                        );
                    });
                },
            );
        }
    }
}
