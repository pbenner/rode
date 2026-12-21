//! Host inventory reports live work without depending on the open project,
//! retaining finished records, or taking ownership of any running process.
use super::*;

fn reply(response: rode_session::Response) -> anyhow::Result<service::Reply> {
    Ok(service::Reply {
        response,
        executable: String::new(),
        prefix: vec![],
    })
}
fn terminal(id: &str, alive: bool, owner: bool) -> rode_session::Info {
    rode_session::Info {
        id: id.into(),
        name: format!("Session {id}"),
        root: "/another/project".into(),
        policy: "original policy".into(),
        mode: "NORMAL MODE".into(),
        alive,
        clients: 0,
        created: 1,
        exit_code: None,
        persistent: true,
        allocation: owner.then(|| crate::slurm::owner_name(id)),
        execution_target: None,
    }
}
fn agent(id: &str, alive: bool, history_browser: bool) -> rode_agent_core::service::Info {
    rode_agent_core::service::Info {
        history_browser,
        id: id.into(),
        name: id.into(),
        root: "/agent/project".into(),
        policy: "agent policy".into(),
        mode: "SANDBOX".into(),
        provider: crate::agent::Provider::Codex,
        alive,
        busy: true,
        status: String::new(),
        attached: true,
        controller: None,
        persistent: crate::agent::Persistence::Auto,
        created: 2,
    }
}
fn agents() -> Operation {
    Operation::Agents {
        mise: false,
        request: Box::new(rode_session::Request::Agents),
    }
}
fn runtimes() -> Operation {
    Operation::Runtimes {
        mise: false,
        request: Box::new(rode_session::Request::Runtimes),
    }
}
fn runtime(
    id: &str,
    kind: rode_runtime_core::service::Kind,
    alive: bool,
) -> rode_runtime_core::service::Info {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": id, "kind": kind, "root": "/runtime/project", "policy": "policy",
        "mode": "NORMAL MODE", "document": "notebook.ipynb", "target": null,
        "python": "python3", "configuration": "python3", "alive": alive,
        "busy": false, "status": "Ready", "attached": false, "persistent": true, "created": 3
    }))
    .unwrap()
}

#[test]
fn inventory_includes_other_projects_and_classifies_only_live_services() {
    use rode_runtime_core::service::Kind as Runtime;
    let mut snapshot = Snapshot::default();
    snapshot.add(
        &Operation::List,
        reply(rode_session::Response::Sessions(vec![
            terminal("shell", true, false),
            terminal("allocation", true, true),
            terminal("exited", false, false),
        ])),
    );
    snapshot.add(
        &agents(),
        reply(rode_session::Response::Agents(vec![
            agent("chat", true, false),
            agent("finished", false, false),
            agent("history", true, true),
        ])),
    );
    snapshot.add(
        &runtimes(),
        reply(rode_session::Response::Runtimes(vec![
            runtime("notebook", Runtime::Notebook, true),
            runtime("debugger", Runtime::Debugger, true),
            runtime("model", Runtime::Inference, true),
            runtime("stopped", Runtime::Notebook, false),
        ])),
    );
    snapshot.sort();
    assert!(snapshot.errors.is_empty());
    assert_eq!(
        snapshot
            .entries
            .iter()
            .map(|entry| entry.kind)
            .collect::<Vec<_>>(),
        [
            Kind::Chat,
            Kind::Terminal,
            Kind::Slurm,
            Kind::Notebook,
            Kind::Debugger,
            Kind::Model,
        ]
    );
    assert_eq!(snapshot.entries[0].status, "Working");
    assert_eq!(snapshot.entries[0].views, 1);
    assert_eq!(snapshot.entries[1].root, "/another/project");
    // Queued owners are live services, not evidence that resources were granted.
    assert_eq!(snapshot.entries[2].status, "Managed allocation");
}

#[test]
fn failed_categories_do_not_hide_successful_discovery_or_claim_an_empty_host() {
    let mut snapshot = Snapshot::default();
    snapshot.add(
        &Operation::List,
        reply(rode_session::Response::Sessions(vec![terminal(
            "live", true, false,
        )])),
    );
    snapshot.add(&agents(), Err(anyhow::anyhow!("Connection lost")));
    snapshot.add(
        &runtimes(),
        reply(rode_session::Response::Error("Access denied".into())),
    );
    assert_eq!(snapshot.entries.len(), 1);
    assert_eq!(
        snapshot.errors,
        [
            "Chats: Connection lost",
            "Kernels, debuggers and model servers: Access denied"
        ]
    );
    snapshot.add(&Operation::List, reply(rode_session::Response::Ok));
    assert_eq!(snapshot.errors.len(), 3);
}

#[test]
fn retiring_a_host_drops_its_pending_reply_and_failed_workers_can_be_retried() {
    let now = Instant::now();
    let ctx = egui::Context::default();
    let mut app = EditorApp::new(
        &eframe::CreationContext::_new_kittest(ctx),
        Startup::default(),
    );
    let (old_tx, old_rx) = mpsc::channel();
    app.welcome_services = State {
        pending: Some(old_rx),
        ..Default::default()
    };
    assert!(!app.welcome_services.due(now));
    app.reset_project_services();
    let state = &mut app.welcome_services;
    assert!(old_tx.send((now, Snapshot::default())).is_err());
    assert!(state.due(now));
    let (tx, rx) = mpsc::channel();
    state.pending = Some(rx);
    drop(tx);
    state.poll();
    assert!(state.pending.is_none());
    assert!(!state.snapshot.as_ref().unwrap().errors.is_empty());
    assert!(
        !state.due(state.last.unwrap()),
        "Even a failed worker must leave a refresh interval before retrying"
    );
    let (tx, rx) = mpsc::channel();
    state.pending = Some(rx);
    tx.send((now, Snapshot::default())).unwrap();
    state.poll();
    assert!(state.snapshot.as_ref().unwrap().errors.is_empty());
    assert!(state.pending.is_none());
}

#[test]
fn hidden_completions_keep_their_capture_time_and_expire_without_waiting() {
    let checked_at = Instant::now();
    let (tx, rx) = mpsc::channel();
    let mut state = State {
        pending: Some(rx),
        ..Default::default()
    };
    tx.send((checked_at, Snapshot::default())).unwrap();
    state.poll();
    assert_eq!(state.last, Some(checked_at));
    assert!(!state.due(checked_at));
    assert!(!state.due(checked_at + REFRESH_INTERVAL - Duration::from_nanos(1)));
    assert!(state.due(checked_at + REFRESH_INTERVAL));
    assert!(state.due(checked_at + REFRESH_INTERVAL * 2));
}

#[test]
fn inventory_stays_bounded_and_scrolls_with_long_names_at_narrow_sizes() {
    let ctx = egui::Context::default();
    let mut app = EditorApp::new(
        &eframe::CreationContext::_new_kittest(ctx.clone()),
        Startup::default(),
    );
    let mut snapshot = Snapshot::default();
    for index in 0..30 {
        let mut info = terminal(&format!("shell-{index}"), true, false);
        info.name = "Long terminal name 🦀 ".repeat(20);
        info.root = "/a long project directory".repeat(30);
        snapshot.add(
            &Operation::List,
            reply(rode_session::Response::Sessions(vec![info])),
        );
    }
    app.welcome_services.snapshot = Some(snapshot);
    // Keep an acknowledged in-flight channel open so slow scheduling can never
    // turn this layout-only check into real host discovery.
    let (_sender, pending) = mpsc::channel();
    app.welcome_services.pending = Some(pending);
    for width in [360., 640., 1380.] {
        let mut bounds = egui::Rect::NOTHING;
        for _ in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 900.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.vertical_centered(|ui| bounds = app.welcome_services_ui(ui, 400.));
                    });
                },
            );
        }
        assert!(bounds.width() <= width - 16., "{width}: {bounds:?}");
        assert!(
            bounds.height() > 320.,
            "Leave enough room to see several services: {bounds:?}"
        );
        assert!(
            bounds.height() < 450.,
            "The service list must have its own bounded scroll area: {bounds:?}"
        );
        assert!(
            app.welcome_services.pending.is_some(),
            "Rendering should retain the existing discovery instead of starting another"
        );
    }
}
