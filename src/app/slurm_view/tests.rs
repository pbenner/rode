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
