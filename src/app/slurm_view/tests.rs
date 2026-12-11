//! Allocation ownership remains independent of project views and shell metadata.
use super::*;

fn info(id: &str, root: &str) -> rode_session::Info {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": "Resources", "root": root, "policy": "policy", "mode": "NORMAL MODE",
        "alive": true, "clients": 1, "created": 0, "exit_code": null, "persistent": false,
        "allocation": format!("rode-allocation-{id}")
    }))
    .unwrap()
}

fn queue_job(name: &str, state: &str) -> slurm::Snapshot {
    slurm::Snapshot {
        jobs: vec![slurm::Job {
            id: "4242".into(),
            name: name.into(),
            state: state.into(),
            nodes: "gpu-test".into(),
            elapsed: "0:00".into(),
            remaining: "1:00:00".into(),
            tres: "cpu=1,gres/gpu=1".into(),
            gpus: (state != "PENDING").then_some(1),
            requested_gpus: Some(1),
        }],
        warning: String::new(),
    }
}

#[test]
fn resource_labels_distinguish_queued_requests_and_missing_allocation_counts() {
    for (state, allocated, label) in [
        ("PENDING", None, "1 GPU requested"),
        ("RUNNING", None, "1 GPU requested"),
        ("RUNNING", Some(3), "3 GPUs allocated"),
    ] {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        let mut snapshot = queue_job("training", state);
        snapshot.jobs[0].gpus = allocated;
        snapshot.jobs[0].nodes.clear();
        snapshot.jobs[0].tres = "cpu=1,mem=80G,node=1,billing=1".into();
        app.slurm.snapshot = Some(snapshot);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1380., 900.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.slurm_allocations_ui(ui, ctx));
            },
        );
        let labels = output
            .shapes
            .iter()
            .filter_map(|shape| {
                if let egui::Shape::Text(text) = &shape.shape {
                    Some(text.galley.text())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert!(labels.contains(&label), "{state}/{allocated:?}: {labels:?}");
        assert!(labels.contains(&if state == "PENDING" {
            "1 CPU requested"
        } else {
            "1 CPU allocated"
        }));
        assert!(labels.iter().any(|label| label.contains("80G memory")));
        assert!(
            !labels
                .iter()
                .any(|label| label.contains("billing=1") || label.contains(" ·  · "))
        );
        if state == "RUNNING" && allocated.is_none() {
            assert!(labels.contains(&"Allocated GPU counts unavailable"));
            assert!(!labels.iter().any(|label| label.starts_with("0 GPUs")));
        }
    }
}

#[test]
fn allocation_cards_fit_long_names_fonts_and_detached_widths() {
    for width in [320., 640., 1280.] {
        for size in [12., 16., 22.] {
            for scale in [1., 1.5] {
                for (state, cancel) in [
                    ("PENDING", "Cancel queued allocation"),
                    ("RUNNING", "Cancel allocation"),
                ] {
                    for name in [
                        "Slurm allocation 2",
                        "Model training on the research cluster with a longer allocation name",
                    ] {
                        let ctx = egui::Context::default();
                        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
                        let mut app = EditorApp::new(&cc, Startup::default());
                        let mut owner = info("s-owner", "/project");
                        owner.name = name.into();
                        app.slurm.snapshot =
                            Some(queue_job(owner.allocation.as_ref().unwrap(), state));
                        app.sessions.available.push(owner);
                        ctx.set_pixels_per_point(scale);
                        ctx.style_mut(|style| {
                            for kind in [egui::TextStyle::Body, egui::TextStyle::Button] {
                                style
                                    .text_styles
                                    .insert(kind, egui::FontId::proportional(size));
                            }
                            style.text_styles.insert(
                                egui::TextStyle::Small,
                                egui::FontId::proportional(size - 2.),
                            );
                        });
                        let input = egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 1800.),
                            )),
                            ..Default::default()
                        };
                        let _ = ctx.run(input.clone(), |_| {});
                        let render = |app: &mut EditorApp| {
                            ctx.run(input.clone(), |ctx| {
                                egui::CentralPanel::default()
                                    .show(ctx, |ui| app.slurm_allocations_ui(ui, ctx));
                            })
                        };
                        render(&mut app);
                        let output = render(&mut app);
                        let labels: Vec<_> = output
                            .shapes
                            .iter()
                            .filter_map(|shape| match &shape.shape {
                                egui::Shape::Text(text) => {
                                    Some((text.galley.text(), text.visual_bounding_rect()))
                                }
                                _ => None,
                            })
                            .collect();
                        // Wrapped text can share its last line with a badge.
                        // Check painted rows rather than the enclosing multi-line box.
                        let rows: Vec<_> = output
                            .shapes
                            .iter()
                            .flat_map(|shape| match &shape.shape {
                                egui::Shape::Text(text) => text
                                    .galley
                                    .rows
                                    .iter()
                                    .map(|row| {
                                        (
                                            text.galley.text(),
                                            row.visuals
                                                .mesh_bounds
                                                .translate(text.pos.to_vec2() + row.pos.to_vec2()),
                                        )
                                    })
                                    .collect::<Vec<_>>(),
                                _ => vec![],
                            })
                            .filter(|(_, rect)| rect.is_positive())
                            .collect();
                        for (i, (text, rect)) in rows.iter().enumerate() {
                            assert!(
                                rect.left() >= 0. && rect.right() <= width + 0.5,
                                "{width}px, font {size}, scale {scale}, {state}: {text:?} escapes the panel: {rect:?}"
                            );
                            for (other, bounds) in &rows[i + 1..] {
                                let overlap = rect.intersect(*bounds);
                                assert!(
                                    overlap.width() < 0.5 || overlap.height() < 0.5,
                                    "{width}px, font {size}, scale {scale}, {state}: {text:?} ({rect:?}) overlaps {other:?} ({bounds:?})"
                                );
                            }
                        }
                        let title = labels.iter().find(|(text, _)| *text == name).unwrap().1;
                        let cpu = labels
                            .iter()
                            .rfind(|(text, _)| {
                                text.ends_with("CPU requested") || text.ends_with("CPU allocated")
                            })
                            .unwrap()
                            .1;
                        assert!(
                            title.bottom() <= cpu.top(),
                            "Allocation name must precede its resources"
                        );
                        assert!(labels.iter().any(|(text, _)| *text == cancel));
                        if width == 1280. && name == "Slurm allocation 2" {
                            let cancel = labels.iter().find(|(text, _)| *text == cancel).unwrap().1;
                            assert!(
                                (cancel.center().y - title.center().y).abs() < size * 0.5,
                                "Wide cards must keep actions alongside the name"
                            );
                            assert!(cancel.left() > title.right());
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn ready_notifications_use_the_first_wait_and_fire_once_only_after_ten_seconds() {
    for seconds in [1, 10, 11, 3600] {
        let now = Instant::now();
        let mut readiness = readiness::Readiness::default();
        readiness.watch("reservation".into(), now);
        readiness.observe(&slurm::Snapshot::default(), now);
        readiness.observe(&queue_job("another-job", "RUNNING"), now);
        assert!(readiness.waiting());
        for state in ["PENDING", "CONFIGURING"] {
            readiness.observe(&queue_job("reservation", state), now);
            assert!(readiness.take_ready().is_empty());
        }
        let granted = now + Duration::from_secs(seconds);
        readiness.watch("reservation".into(), granted);
        readiness.observe(&queue_job("reservation", "RUNNING"), granted);
        assert!(!readiness.waiting());
        assert_eq!(
            readiness.take_ready(),
            if seconds > 10 {
                vec!["Slurm allocation 4242 is ready on gpu-test."]
            } else {
                vec![]
            }
        );
        readiness.observe(&queue_job("reservation", "RUNNING"), granted);
        assert!(readiness.take_ready().is_empty());
    }
}

#[test]
fn cancelled_failed_and_unwatched_allocations_do_not_notify() {
    let now = Instant::now();
    let later = now + Duration::from_secs(30);
    for state in ["CANCELLED", "FAILED", "TIMEOUT", "COMPLETING"] {
        let mut readiness = readiness::Readiness::default();
        readiness.watch("reservation".into(), now);
        readiness.observe(&queue_job("reservation", state), later);
        assert!(!readiness.waiting());
        readiness.observe(&queue_job("reservation", "RUNNING"), later);
        assert!(readiness.take_ready().is_empty());
    }
    let mut readiness = readiness::Readiness::default();
    readiness.observe(&queue_job("reservation", "RUNNING"), later);
    assert!(readiness.take_ready().is_empty());
    readiness.watch("reservation".into(), now);
    readiness.observe(&queue_job("reservation", "RUNNING"), later);
    readiness.forget("reservation");
    assert!(readiness.take_ready().is_empty());
}

#[test]
fn ready_notifications_preserve_errors_and_project_changes_but_never_cross_hosts() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    let mut workspace = crate::app::tests::remote_workspace();
    workspace.remote = None;
    app.workspace.set_fixture(Some(workspace));
    app.slurm.select_host("LOCAL".into());
    let now = Instant::now();
    app.slurm.readiness.watch("reservation".into(), now);
    app.reset_project_services();
    assert!(app.slurm.waiting_for_allocations());
    app.slurm.readiness.observe(
        &queue_job("reservation", "RUNNING"),
        now + Duration::from_secs(11),
    );
    app.notify("An existing error", true);
    app.slurm_tick(&ctx);
    assert_eq!(app.notice.as_ref().unwrap().0, "An existing error");
    app.notice = None;
    app.slurm_tick(&ctx);
    let notice = app.notice.clone().unwrap();
    assert_eq!(notice.0, "Slurm allocation 4242 is ready on gpu-test.");
    assert!(!notice.1);
    app.slurm_tick(&ctx);
    assert_eq!(app.notice, Some(notice));
    app.slurm.readiness.watch("other-reservation".into(), now);
    app.slurm.select_host("SSH host".into());
    assert!(!app.slurm.waiting_for_allocations());
    assert!(app.slurm.readiness.take_ready().is_empty());
}

#[test]
fn running_allocations_have_themed_status_and_card_emphasis() {
    for theme in crate::theme::Theme::builtins() {
        for (state, label) in [("PENDING", "Queued"), ("RUNNING", "✓ Running")] {
            let ctx = egui::Context::default();
            let cc = eframe::CreationContext::_new_kittest(ctx.clone());
            let mut app = EditorApp::new(&cc, Startup::default());
            app.themes.select(&theme.id, &ctx).unwrap();
            app.slurm.snapshot = Some(queue_job("reservation", state));
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(850., 560.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.slurm_allocations_ui(ui, ctx));
                },
            );
            assert!(output.shapes.iter().any(|shape| matches!(
                &shape.shape,
                egui::Shape::Text(text) if text.galley.text() == label
                    && (state != "RUNNING" || text.galley.job.sections[0].format.color == theme.palette.success)
            )), "Missing themed status for {}: {state}", theme.id);
            assert_eq!(output.shapes.iter().any(|shape| matches!(
                &shape.shape,
                egui::Shape::Rect(rect) if rect.stroke.width == 1.5 && rect.stroke.color == theme.palette.success
            )), state == "RUNNING", "Missing card emphasis for {}: {state}", theme.id);
        }
    }
}

#[test]
fn unmatched_owners_distinguish_initial_loading_failed_queries_and_absent_jobs() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.sessions.available.push(info("s-owner", "/project"));
    for (snapshot, error, busy, expected) in [
        (None, "", false, "Waiting for scheduler status…"),
        (
            None,
            "Cannot query scheduler",
            false,
            "Scheduler status unavailable. See the error above.",
        ),
        (
            Some(slurm::Snapshot::default()),
            "",
            false,
            "Not present in the latest scheduler query.",
        ),
        (
            Some(slurm::Snapshot::default()),
            "",
            true,
            "Waiting for scheduler status…",
        ),
    ] {
        app.slurm.snapshot = snapshot;
        app.slurm.error = error.into();
        app.slurm.busy = busy;
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.slurm_allocations_ui(ui, ctx));
        });
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&expected), "Missing {expected}: {labels:?}");
        if expected != "Waiting for scheduler status…" {
            assert!(!labels.contains(&"Waiting for scheduler status…"));
        }
    }
}

#[test]
fn owned_allocations_offer_confirmed_cancellation_while_the_queue_is_busy() {
    for reported in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("slurm-ui.json");
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.sessions.available.push(info("s-owner", "/project"));
        if reported {
            app.slurm.snapshot = Some(slurm::Snapshot {
                jobs: vec![slurm::Job {
                    id: "4242".into(),
                    state: "RUNNING".into(),
                    elapsed: "1:00".into(),
                    remaining: "1:00:00".into(),
                    nodes: "gpu-test".into(),
                    tres: "cpu=1".into(),
                    name: slurm::owner_name("s-owner"),
                    gpus: Some(0),
                    requested_gpus: Some(0),
                }],
                warning: String::new(),
            });
        }
        app.slurm.busy = true;
        app.slurm.error = "Scheduler unavailable".into();
        ui_probe::install_at(&ctx, path.clone());
        let render = |app: &mut EditorApp, events| {
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        app.session_confirmation(ui, ctx);
                        app.slurm_allocations_ui(ui, ctx);
                    });
                },
            );
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap()
        };
        render(&mut app, vec![]);
        let state = render(&mut app, vec![]);
        let cancel = state["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|button| button["name"] == "slurm-owner-cancel:s-owner")
            .unwrap();
        assert_eq!(cancel["enabled"], true);
        let r = &cancel["rect"];
        let pos = egui::pos2(
            (r[0].as_f64().unwrap() + r[2].as_f64().unwrap()) as f32 * 0.5,
            (r[1].as_f64().unwrap() + r[3].as_f64().unwrap()) as f32 * 0.5,
        );
        for pressed in [true, false] {
            render(
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(matches!(&app.sessions.confirm,
            Some(Confirm::CancelAllocation { id, policy, name })
                if id == "s-owner" && policy == "policy"
                    && name == if reported { "Resources (job 4242)" } else { "Resources" }
        ));
        assert!(
            !app.session_busy(),
            "Opening confirmation must not end the owner"
        );
        assert_eq!(app.sessions.available.len(), 1);
        let state = render(&mut app, vec![]);
        assert!(
            state["buttons"]
                .as_array()
                .unwrap()
                .iter()
                .any(|button| button["name"] == "session-confirm" && button["enabled"] == true),
            "A scheduler query must not block owner cancellation"
        );
    }
}

#[test]
fn reservation_identity_does_not_confuse_steps_or_renamed_sessions() {
    let mut owner = info("s-owner", "/project");
    assert!(is_owner(&owner));
    owner.name = "Renamed allocation".into();
    assert!(is_owner(&owner));
    owner.id = "s-shell-step".into();
    assert!(!is_owner(&owner));
    owner.allocation = Some("rode-s-shell-step".into());
    assert!(!is_owner(&owner));
    owner.id = "s-owner".into();
    owner.allocation = Some(slurm::owner_name(&owner.id));
    owner.execution_target = Some(slurm::Target {
        id: "42".into(),
        name: owner.allocation.clone().unwrap(),
        queue: "squeue".into(),
        runner: "srun".into(),
    });
    assert!(!is_owner(&owner));
    owner.allocation = None;
    assert!(!is_owner(&owner));
}

#[test]
fn project_cache_reset_retains_the_host_lease_and_host_leave_retains_cleanup() {
    let ctx = egui::Context::default();
    let (view, stream) = Terminal::fixture_native(&ctx, "Allocation".into());
    let mut state = State::default();
    state.owners.push(Owner {
        info: info("s-owner", "/project"),
        view,
    });
    state.snapshot = Some(Default::default());
    state.reset_cache();
    assert!(state.snapshot.is_none());
    assert_eq!(state.owners.len(), 1);
    assert!(!state.lifetime_pending());
    state.leave();
    assert!(state.owners.is_empty());
    assert!(state.lifetime_pending());
    stream.end();
    assert!(!state.lifetime_pending());
}

#[test]
fn locking_only_releases_this_projects_nonpersistent_owners() {
    let ctx = egui::Context::default();
    let mut state = State::default();
    let mut streams = Vec::new();
    for (id, root, persistent) in [
        ("s-vault", "/encrypted", true),
        ("s-other", "/other", false),
    ] {
        let (view, stream) =
            Terminal::fixture_native_with_persistence(&ctx, "Allocation".into(), persistent);
        streams.push(stream);
        state.owners.push(Owner {
            info: info(id, root),
            view,
        });
    }
    assert!(
        state
            .close_for_lock("/encrypted")
            .unwrap_err()
            .contains("persistent allocations")
    );
    assert_eq!(state.owners.len(), 2);
    state.close_for_lock("/other").unwrap();
    assert_eq!(state.owners.len(), 1);
    assert_eq!(state.owners[0].info.root, "/encrypted");
    assert!(state.lifetime_pending());
    streams[1].end();
    assert!(!state.lifetime_pending());
}

#[test]
fn terminal_placement_survives_missing_or_ambiguous_queue_snapshots() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    let mut shell = info("s-step", "/project");
    shell.allocation = Some("shared name".into());
    let target = slurm::Target {
        id: "42".into(),
        name: "shared name".into(),
        queue: "squeue".into(),
        runner: "srun".into(),
    };
    shell.execution_target = Some(target.clone());
    app.sessions.active = Some(sessions::Meta {
        key: shell.id.clone(),
        order: 0,
        name: shell.name.clone(),
        policy: shell.policy.clone(),
        mode: shell.mode.clone(),
        native: Some(shell),
    });
    assert_eq!(app.current_terminal_target(), Some(target.clone()));
    app.slurm.snapshot = Some(Default::default());
    assert_eq!(app.current_terminal_target(), Some(target));
}

#[test]
fn a_disconnected_progress_view_does_not_block_reattaching_a_retained_allocation() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("slurm-ui.json");
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    let info = info("s-owner", "/project");
    let name = info.allocation.clone().unwrap();
    let (view, stream) = Terminal::fixture_native(&ctx, "Old progress connection".into());
    app.sessions.available.push(info.clone());
    app.slurm.owners.push(Owner { info, view });
    stream.end();
    ui_probe::install_at(&ctx, path.clone());
    for _ in 0..2 {
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.allocation_owner_ui(ui, ctx, &name));
        });
    }
    let state: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let buttons = state["buttons"].as_array().unwrap();
    assert!(
        buttons
            .iter()
            .any(|button| button["name"] == "slurm-owner-attach:s-owner"
                && button["enabled"] == true)
    );
    assert!(
        buttons
            .iter()
            .any(|button| button["name"] == "slurm-keep:s-owner" && button["enabled"] == false)
    );
    assert_eq!(
        app.slurm.owners.len(),
        1,
        "Rendering discovery cannot attach a new lease"
    );
}
