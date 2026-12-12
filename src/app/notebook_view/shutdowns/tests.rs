//! Real host regressions run in child test processes to keep service environment private.
use super::super::*;
use rode_runtime_core::service::{Info, Spec, Start};
use std::{
    io::Write,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};

#[test]
fn notebook_shutdown_ownership_survives_view_replacement_and_reports_failures() {
    let helper = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("rode-sessiond");
    assert!(
        helper.is_file(),
        "Build rode-sessiond with cargo test --all-targets"
    );
    for case in [
        "reparse",
        "reparse_stopped",
        "reload_changed",
        "reload_failed",
        "close_tab",
        "shutdown_failure",
        "source_failure",
        "stop",
        "stop_failure",
        "stop_closed",
        "environment_change",
        "restart",
        "restart_failure",
        "restart_closed",
        "execution_change",
        "execution_change_failure",
        "execution_change_closed",
        "attach_outside",
        "reload_persistent",
        "reload_changed_persistent",
        "reload_foreground",
        "leave_workspace",
        "leave_disabled",
        "leave_vault",
        "close_vault",
        "close_vault_shutdown_failure",
    ] {
        let root = tempfile::tempdir().unwrap();
        let wrapper = root.path().join("helper.py");
        std::fs::write(
            &wrapper,
            include_str!("../../../../tests/fixtures/session_helper_gate.py"),
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "app::notebook_view::shutdowns::tests::notebook_shutdown_probe",
                "--ignored",
                "--nocapture",
            ])
            .env("RODE_NOTEBOOK_SHUTDOWN_CASE", case)
            .env("RODE_SESSION_DIR", root.path().join("runtime"))
            .env("RODE_SESSION_HELPER", &wrapper)
            .env("RODE_TEST_REAL_SESSION_HELPER", &helper)
            .env("RODE_TEST_HELPER_GATE", root.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{case}:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

struct Host {
    helper: String,
    directory: PathBuf,
    plan: sandbox::Plan,
    id: String,
    policy: String,
}
impl Host {
    fn rpc(&self, request: rode_session::Request) -> anyhow::Result<rode_session::Response> {
        let mut child = Command::new(&self.helper)
            .arg("request")
            .env("RODE_SESSION_DIR", &self.directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&request)?)?;
        let output = child.wait_with_output()?;
        anyhow::ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<rode_session::Response>(&output.stdout)?.checked()
    }
    fn infos(&self) -> Vec<Info> {
        let rode_session::Response::Runtimes(infos) =
            self.rpc(rode_session::Request::Runtimes).unwrap()
        else {
            panic!()
        };
        infos
    }
    fn create(&self) -> Info {
        let spec = Spec {
            id: self.id.clone(),
            name: "Shutdown regression".into(),
            sources: Default::default(),
            root: self.plan.root.clone(),
            policy: self.policy.clone(),
            mode: self.plan.label().into(),
            document: PathBuf::from(&self.plan.root)
                .join("demo.ipynb")
                .to_string_lossy()
                .into(),
            argv: vec![
                "python3".into(),
                "-u".into(),
                "-c".into(),
                include_str!("../../../../tests/fixtures/notebook_bridge.py").into(),
            ],
            prefix: vec![],
            env: std::collections::BTreeMap::from([(
                "PATH".into(),
                std::env::var("PATH").unwrap(),
            )]),
            python: "off".into(),
            python_program: false,
            persistent: true,
            target: None,
            start: Start::Notebook {
                name: "python3".into(),
            },
        };
        let rode_session::Response::Runtime(info) = self
            .rpc(rode_session::Request::CreateRuntime {
                spec: Box::new(spec),
            })
            .unwrap()
        else {
            panic!()
        };
        *info
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.rpc(rode_session::Request::EndRuntime {
            id: self.id.clone(),
            policy: self.policy.clone(),
        });
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if matches!(self.rpc(rode_session::Request::Runtimes), Ok(rode_session::Response::Runtimes(infos)) if infos.is_empty())
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.rpc(rode_session::Request::Shutdown);
    }
}

/// Click the recorded native control; no timing or theme-dependent pixel assumptions.
fn click_retry_shutdown(app: &mut EditorApp, ctx: &egui::Context, state_path: PathBuf) -> Value {
    ui_probe::install_at(ctx, state_path.clone());
    let render = |app: &mut EditorApp, events| {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., 900.),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.notebook_ui(ui, ctx));
            },
        );
    };
    render(app, vec![]);
    let state: Value = serde_json::from_slice(&std::fs::read(state_path).unwrap()).unwrap();
    let retry = state["buttons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["name"] == "notebook-retry-shutdown")
        .expect("Retry shutdown must be available in both notebook views");
    assert_eq!(retry["enabled"], true);
    let rect = retry["rect"].as_array().unwrap();
    let point = egui::pos2(
        ((rect[0].as_f64().unwrap() + rect[2].as_f64().unwrap()) / 2.) as f32,
        ((rect[1].as_f64().unwrap() + rect[3].as_f64().unwrap()) / 2.) as f32,
    );
    for pressed in [true, false] {
        render(
            app,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    state
}

/// Hold the matching helper's readiness check while a shutdown is pending.
struct BlockedHelper {
    root: PathBuf,
}
impl BlockedHelper {
    fn new(root: &std::path::Path, failure: bool) -> Self {
        if failure {
            std::fs::write(root.join("fail"), "").unwrap();
        }
        std::fs::write(root.join("hold"), "").unwrap();
        Self { root: root.into() }
    }
    fn wait(&self) {
        let until = Instant::now() + Duration::from_secs(5);
        while !self.root.join("entered").exists() {
            assert!(
                Instant::now() < until,
                "Shutdown did not reach helper readiness check"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn release(&self) {
        std::fs::write(self.root.join("release"), "").unwrap();
    }
}
impl Drop for BlockedHelper {
    fn drop(&mut self) {
        self.release();
    }
}

#[test]
#[ignore = "invoked by the isolated parent test"]
fn notebook_shutdown_probe() {
    let Ok(case) = std::env::var("RODE_NOTEBOOK_SHUTDOWN_CASE") else {
        return;
    };
    let primary = PathBuf::from(std::env::var_os("RODE_SESSION_DIR").unwrap());
    std::fs::create_dir_all(&primary).unwrap();
    std::fs::set_permissions(&primary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = tempfile::tempdir().unwrap();
    let plan = sandbox::Plan {
        root: root.path().to_string_lossy().into(),
        ..Default::default()
    };
    let host = Host {
        helper: std::env::var("RODE_TEST_REAL_SESSION_HELPER").unwrap(),
        directory: primary.clone(),
        id: rode_session::new_id().unwrap(),
        policy: crate::sessions::fingerprint(&plan),
        plan,
    };
    let info = host.create();
    let (mut app, ctx) = if case.starts_with("close_vault") {
        let (mut app, ctx) = crate::app::vaults::tests::active_reply(true, "");
        app.documents.clear();
        (app, ctx)
    } else {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        (EditorApp::new(&cc, Startup::default()), ctx)
    };
    app.new_notebook();
    let (ready, prepared) = mpsc::channel();
    let mut kernel = Kernel::attach(
        host.plan.clone(),
        None,
        info.clone(),
        Arc::new(move || {
            let _ = ready.send(());
        }),
    )
    .unwrap();
    prepared.recv_timeout(Duration::from_secs(5)).unwrap();
    if case.starts_with("restart")
        || case.starts_with("execution_change")
        || case.starts_with("stop")
        || case == "environment_change"
        || case == "attach_outside"
    {
        let until = Instant::now() + Duration::from_secs(10);
        while kernel.pending() {
            kernel.poll();
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        if case == "environment_change" {
            kernel.set_persistent(false).unwrap();
            while kernel.pending() {
                kernel.poll();
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let python = kernel.python_selection().to_owned();
        let name = kernel.name.clone();
        let persistent = kernel.persistent();
        let mut project = host.plan.clone();
        project.active = true;
        project.requested = true;
        project.prefix = vec!["/bin/false".into()];
        app.workspace.set_fixture(Some(crate::app::Workspace {
            root: host.plan.root.clone(),
            remote: None,
            connected: true,
            ready: true,
            plan: project,
            sandbox_options: Default::default(),
        }));
        let doc = &mut app.documents[0];
        let path = root
            .path()
            .join("demo.ipynb")
            .to_string_lossy()
            .into_owned();
        std::fs::write(&path, &doc.text).unwrap();
        doc.acknowledge_save(
            path,
            doc.text.clone(),
            crate::files::digest(doc.text.as_bytes()),
        );
        let environment = app.terminal_python_selection();
        let view = app.documents[0].notebook_mut().unwrap();
        view.session.set_kernel_fixture(kernel);
        view.session.sandboxed = Some(false);
        view.session.environment = environment;
        if case == "attach_outside" {
            let view = app.documents[0].notebook_mut().unwrap();
            view.detach("Test detached outside kernel");
            while host.infos().iter().any(|info| info.attached) {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
            let info = host
                .infos()
                .into_iter()
                .find(|info| info.id == host.id)
                .unwrap();
            app.attach_notebook_runtime(0, info, &ctx).unwrap();
            let view = app.documents[0].notebook().unwrap();
            assert_eq!(view.session.sandboxed, Some(false));
            assert_eq!(view.native_id(), Some(host.id.as_str()));
            return;
        }
        if case == "environment_change" {
            let info = host
                .infos()
                .into_iter()
                .find(|info| info.id == host.id)
                .unwrap();
            let error = app.attach_notebook_runtime(0, info, &ctx).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("Shut down the current nonpersistent kernel")
            );
        }
        let view = app.documents[0].notebook_mut().unwrap();
        // An attached kernel can differ from this view's initial kernel selector.
        view.session.kernel_name = "stale-view-kernel".into();
        let cell = &mut view.book.cells[0];
        cell.set_source("keep_this_source = 7".into());
        let (uid, version) = (cell.uid, cell.version);
        view.book
            .apply_output(
                uid,
                version,
                Some(json!({
                    "output_type": "stream", "name": "stdout", "text": "Keep this output\n"
                })),
                Some(7),
                true,
            )
            .unwrap();
        let source = view.book.serialize().unwrap();
        let restart = case.starts_with("restart");
        let execution_change = case.starts_with("execution_change");
        let closed = case.ends_with("closed");
        let failure = case.ends_with("failure");
        let blocked = BlockedHelper::new(primary.parent().unwrap(), failure);
        if restart {
            app.restart_notebook(&ctx);
        } else if execution_change {
            view.set_execution(Execution {
                target: None,
                sandboxed: true,
            });
        } else if case == "environment_change" {
            view.detach("Notebook environment changed");
        } else {
            view.stop("Kernel shut down · Run to restart");
        }
        blocked.wait();
        app.poll_notebooks(&ctx);
        assert!(
            app.documents[0]
                .notebook()
                .unwrap()
                .session
                .kernel()
                .is_none()
        );
        assert!(app.runtime_work_pending());
        let state_path = root.path().join("restart-layout.json");
        ui_probe::install_at(&ctx, state_path.clone());
        app.documents[0]
            .notebook_mut()
            .unwrap()
            .render
            .settings_open = true;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., 900.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.notebook_ui(ui, ctx));
            },
        );
        let state: Value = serde_json::from_slice(&std::fs::read(state_path).unwrap()).unwrap();
        for name in [
            "notebook-reattach",
            "notebook-target",
            "notebook-mode",
            "notebook-python",
            "notebook-kernel",
        ] {
            let control = state["buttons"]
                .as_array()
                .unwrap()
                .iter()
                .find(|button| button["name"] == name)
                .unwrap();
            assert_eq!(
                control["enabled"], false,
                "{name} bypassed pending shutdown"
            );
        }
        assert!(!app.submit_notebook(true, &ctx));
        let admission_error = app.documents[0].notebook().unwrap().render.error.clone();
        // A nonpersistent runtime may already have exited on detach while the
        // explicit shutdown RPC is still gated. Even captured discovery metadata
        // must not bypass the view's acknowledgement barrier.
        let error = app
            .attach_notebook_runtime(0, info.clone(), &ctx)
            .unwrap_err();
        assert!(error.to_string().contains("pending lifetime changes"));
        assert!(app.documents[0].notebook().unwrap().session.changing());
        if closed {
            app.documents.clear();
        }
        blocked.release();
        while app.notebook_shutdowns.running() {
            app.poll_notebooks(&ctx);
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        if closed {
            assert!(app.documents.is_empty());
            assert!(
                host.infos().is_empty(),
                "Closing the tab revived its kernel"
            );
        } else {
            let view = app.documents[0].notebook_mut().unwrap();
            assert_eq!(view.book.serialize().unwrap(), source);
            assert_eq!(view.session.changing(), failure);
            if failure {
                assert!(
                    view.session.kernel().is_none(),
                    "Failed shutdown started a second kernel"
                );
                assert_eq!(
                    view.render.error, admission_error,
                    "Lifecycle errors must not overwrite independent presentation errors"
                );
                assert!(
                    view.session
                        .shutdown_error()
                        .unwrap()
                        .starts_with("Kernel shutdown failed:")
                );
                assert!(
                    host.infos()
                        .iter()
                        .any(|info| info.id == host.id && info.alive)
                );
                assert!(app.notebook_shutdowns.pending() && app.notebook_shutdowns.failed());
                assert!(!app.notebook_reconnect_pending());
                assert!(
                    !app.submit_notebook(true, &ctx),
                    "Failed shutdown admitted a replacement kernel"
                );
                assert!(app.attach_notebook_runtime(0, info.clone(), &ctx).is_err());
                if case == "stop_failure" {
                    // Closing a failed view must not forget its host or let another
                    // notebook start a second kernel before cleanup succeeds.
                    app.documents.clear();
                    app.new_notebook();
                    assert!(!app.start_notebook_kernel(0, None, &ctx));
                    std::fs::remove_file(primary.parent().unwrap().join("fail")).unwrap();
                    click_retry_shutdown(&mut app, &ctx, root.path().join("retry-layout.json"));
                    assert!(
                        app.notebook_shutdowns.failed(),
                        "Retry prematurely released kernel admission"
                    );
                    while app.notebook_shutdowns.pending() {
                        app.poll_notebooks(&ctx);
                        assert!(Instant::now() < until, "Retry did not finish");
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    assert!(host.infos().is_empty());
                    assert!(
                        !app.documents[0]
                            .notebook()
                            .unwrap()
                            .session
                            .execution_blocked()
                    );
                }
            } else if restart {
                assert!(!view.session.changing());
                assert!(
                    view.session.kernel().is_some(),
                    "Acknowledged shutdown did not start a kernel"
                );
                assert_eq!(view.session.kernel().unwrap().python_selection(), python);
                assert_eq!(view.session.kernel_name, name);
                assert_eq!(view.session.effective_persistent(), persistent);
                assert_eq!(view.session.sandboxed, Some(false));
                assert!(!host.infos().iter().any(|info| info.id == host.id));
                view.stop("Restart test finished");
                while app.notebook_shutdowns.running() {
                    app.poll_notebooks(&ctx);
                    assert!(Instant::now() < until);
                    std::thread::sleep(Duration::from_millis(5));
                }
            } else {
                assert!(
                    view.session.kernel().is_none(),
                    "Changing execution settings started work automatically"
                );
                assert_eq!(view.session.sandboxed, Some(execution_change));
                assert_eq!(view.session.effective_persistent(), persistent);
                assert!(host.infos().is_empty());
            }
        }
        return;
    }
    if case.starts_with("close_vault") {
        let until = Instant::now() + Duration::from_secs(10);
        while kernel.pending() {
            kernel.poll();
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        app.documents[0]
            .notebook_mut()
            .unwrap()
            .session
            .set_kernel_fixture(kernel);
        app.documents[0].set_dirty_fixture(false);
        let failure = case.ends_with("shutdown_failure");
        let blocked = BlockedHelper::new(primary.parent().unwrap(), failure);
        app.guarded(crate::app::Action::CloseProject, &ctx);
        assert!(app.vaults.locking());
        blocked.wait();
        assert!(app.notebook_lifetime_pending());
        app.poll_vaults(&ctx);
        assert!(
            !app.vaults.lock_sent_fixture(),
            "Unmount was requested before the notebook host acknowledged shutdown"
        );
        assert!(!app.documents.is_empty());
        blocked.release();
        while app.notebook_shutdowns.running() {
            app.poll_notebooks(&ctx);
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        if failure {
            app.poll_vaults(&ctx);
            assert!(!app.vaults.locking());
            assert!(!app.vaults.lock_sent_fixture());
            assert!(app.vaults.has_active());
            assert!(!app.documents.is_empty());
            assert!(
                host.infos()
                    .iter()
                    .any(|info| info.id == host.id && info.alive)
            );
        } else {
            assert!(host.infos().is_empty());
            while app.vaults.has_active() {
                app.poll_vaults(&ctx);
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.documents.is_empty());
        }
        return;
    }
    if case.starts_with("leave_") {
        let until = Instant::now() + Duration::from_secs(10);
        while kernel.pending() {
            kernel.poll();
            assert!(Instant::now() < until, "Initial attachment did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        app.documents[0]
            .notebook_mut()
            .unwrap()
            .session
            .set_kernel_fixture(kernel);
        let reason = match case.as_str() {
            "leave_workspace" => workspace::LeaveReason::ProjectChanged,
            "leave_disabled" => workspace::LeaveReason::NotebooksDisabled,
            "leave_vault" => workspace::LeaveReason::VaultLock,
            _ => unreachable!(),
        };
        app.documents.leave_notebooks(reason);
        let stopping = reason == workspace::LeaveReason::VaultLock;
        assert_eq!(app.notebook_shutdowns.pending(), stopping);
        loop {
            app.poll_notebooks(&ctx);
            let infos = host.infos();
            if stopping {
                if !app.notebook_shutdowns.pending() {
                    assert!(
                        infos.is_empty(),
                        "Stop was acknowledged before host cleanup"
                    );
                    break;
                }
            } else if infos
                .iter()
                .any(|info| info.id == host.id && info.alive && info.persistent && !info.attached)
            {
                break;
            }
            assert!(
                Instant::now() < until,
                "Typed leave policy did not reach the host"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        return;
    }
    if matches!(
        case.as_str(),
        "reload_persistent" | "reload_foreground" | "reload_changed_persistent"
    ) {
        let until = Instant::now() + Duration::from_secs(10);
        while kernel.pending() {
            kernel.poll();
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        let persistent = case != "reload_foreground";
        if !persistent {
            kernel.set_persistent(false).unwrap();
            while kernel.pending() {
                kernel.poll();
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        app.workspace.set_fixture(Some(crate::app::Workspace {
            root: host.plan.root.clone(),
            remote: None,
            connected: true,
            ready: true,
            plan: host.plan.clone(),
            sandbox_options: Default::default(),
        }));
        let doc = &mut app.documents[0];
        let path = root
            .path()
            .join("demo.ipynb")
            .to_string_lossy()
            .into_owned();
        std::fs::write(&path, &doc.text).unwrap();
        doc.acknowledge_save(
            path,
            doc.text.clone(),
            crate::files::digest(doc.text.as_bytes()),
        );
        let version = doc.version();
        let uid = doc.notebook().unwrap().book.cells[0].uid;
        let changed = case == "reload_changed_persistent";
        if changed {
            let mut book = Notebook::parse(&doc.text).unwrap();
            book.cells[0].set_source("# changed on host".into());
            std::fs::write(doc.path.as_ref().unwrap(), book.serialize().unwrap()).unwrap();
            doc.notebook_mut().unwrap().session.kernel_name = "selected-kernel".into();
            doc.notebook_mut().unwrap().session.sandboxed = Some(false);
        }
        doc.notebook_mut()
            .unwrap()
            .session
            .set_kernel_fixture(kernel);
        app.reload_clean_documents(&ctx);
        let mut events = Vec::new();
        loop {
            let event = app.workers.receive_timeout(Duration::from_secs(5)).unwrap();
            let reloaded = matches!(
                &event,
                workers::Message::Workspace(event)
                    if matches!(event.as_ref(), WorkspaceEvent::Done { job: Job::Reload { .. }, .. })
            );
            events.push(event);
            if reloaded {
                break;
            }
        }
        for event in events {
            match event {
                workers::Message::Workspace(event) => {
                    app.workers.workspace(&ctx).send(*event).unwrap();
                }
                workers::Message::Profiles(event) => {
                    app.workers.profiles(&ctx).send(event).unwrap();
                }
                workers::Message::Expired => {}
            }
        }
        app.poll(&ctx);
        let doc = &app.documents[0];
        let view = doc.notebook().unwrap();
        if changed {
            assert_eq!(doc.version(), version + 1);
            assert_eq!(view.session.kernel_name, "selected-kernel");
            assert_eq!(view.session.sandboxed, Some(false));
            assert!(view.session.effective_persistent());
            assert!(view.session.kernel().is_none());
            assert_eq!(view.book.cells[0].source, "# changed on host");
            let until = Instant::now() + Duration::from_secs(10);
            loop {
                if host
                    .infos()
                    .iter()
                    .any(|info| info.id == host.id && info.alive && !info.attached)
                {
                    break;
                }
                assert!(
                    Instant::now() < until,
                    "Reload must detach persistent computation without ending it"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            return;
        }
        assert_eq!(view.native_id(), Some(host.id.as_str()));
        assert_eq!(view.book.cells[0].uid, uid);
        assert_eq!(doc.version(), version);
        assert_eq!(view.session.kernel().unwrap().persistent(), persistent);
        assert!(
            host.infos()
                .iter()
                .any(|info| info.id == host.id && info.attached && info.alive)
        );
        return;
    }
    app.documents[0]
        .notebook_mut()
        .unwrap()
        .session
        .set_kernel_fixture(kernel);
    let failure = matches!(
        case.as_str(),
        "shutdown_failure" | "reload_failed" | "source_failure"
    );
    let blocked = BlockedHelper::new(primary.parent().unwrap(), failure);
    if case.starts_with("reparse") || case.starts_with("reload_") {
        app.documents[0]
            .notebook_mut()
            .unwrap()
            .set_execution(Execution {
                target: Some(crate::slurm::Target {
                    id: "42".into(),
                    name: "chosen-allocation".into(),
                    queue: "squeue".into(),
                    runner: "srun".into(),
                }),
                sandboxed: false,
            });
    }
    app.toggle_notebook_source(&ctx);
    assert!(app.runtime_work_pending());
    blocked.wait();
    if case == "reparse_stopped" {
        blocked.release();
        let until = Instant::now() + Duration::from_secs(10);
        while app.notebook_shutdowns.running() {
            app.poll_notebooks(&ctx);
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.documents[0].notebook().unwrap().session.changing());
    }
    if case == "reload_failed" {
        blocked.release();
        let until = Instant::now() + Duration::from_secs(10);
        while app.notebook_shutdowns.running() {
            app.poll_notebooks(&ctx);
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.notebook_shutdowns.failed());
        assert!(
            app.documents[0]
                .notebook()
                .unwrap()
                .session
                .execution_blocked()
        );
    }
    if case == "close_tab" {
        app.perform_fixture(crate::app::Action::CloseTab(app.documents[0].id), &ctx);
        assert!(app.documents.is_empty());
    } else if case != "source_failure" {
        let doc = &mut app.documents[0];
        if case.starts_with("reload_") {
            let mut book = Notebook::parse(&doc.text).unwrap();
            book.cells[0].set_source("print('changed on host')".into());
            let text = book.serialize().unwrap();
            let response = crate::files::Response {
                path: doc
                    .path
                    .clone()
                    .unwrap_or_else(|| "/project/demo.ipynb".into()),
                revision: crate::files::digest(text.as_bytes()),
                text,
                notebook: Some(Ok(book)),
                ..Default::default()
            };
            doc.reload(response, &app.markdown_images, &app.notebook_shutdowns);
            assert_eq!(
                doc.notebook().unwrap().book.cells[0].source,
                "print('changed on host')"
            );
        } else {
            let id = doc.id;
            let (request, text) = doc.begin_notebook_parse().unwrap();
            app.notebook_parsed(id, request, Ok(Notebook::parse(&text).unwrap()), &ctx);
        }
        assert!(!app.documents[0].notebook().unwrap().source_mode());
        assert_eq!(
            app.documents[0].notebook().unwrap().session.changing(),
            case != "reparse_stopped",
            "Reparsing JSON admitted a new kernel before the old shutdown acknowledged"
        );
        if case.starts_with("reparse") || case.starts_with("reload_") {
            let view = app.documents[0].notebook().unwrap();
            assert_eq!(view.session.execution_target.as_ref().unwrap().id, "42");
            assert_eq!(view.session.sandboxed, Some(false));
            assert!(view.session.effective_persistent());
        }
        if case == "reparse_stopped" {
            assert!(!app.notebook_shutdowns.pending());
            assert!(host.infos().is_empty());
            return;
        }
    }
    assert!(
        app.runtime_work_pending(),
        "Replacing a view discarded its pending shutdown"
    );
    app.request_exit(&ctx);
    assert!(
        !app.exit.closing(),
        "Window closed before the host accepted shutdown"
    );
    assert!(
        host.infos()
            .iter()
            .any(|info| info.id == host.id && info.alive && info.persistent)
    );
    blocked.release();
    app.poll_notebooks(&ctx);
    let until = Instant::now() + Duration::from_secs(10);
    while app.notebook_shutdowns.running() {
        app.poll_notebooks(&ctx);
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    if failure {
        assert!(!app.exit.closing());
        assert!(!app.exit_pending());
        assert!(
            app.notice.as_ref().is_some_and(
                |(message, error, _)| *error && message.contains("RODE_SESSION_HELPER")
            )
        );
        assert!(
            host.infos()
                .iter()
                .any(|info| info.id == host.id && info.alive)
        );
        assert!(app.notebook_shutdowns.pending() && app.notebook_shutdowns.failed());
        std::fs::remove_file(primary.parent().unwrap().join("fail")).unwrap();
        if case == "source_failure" {
            assert!(app.documents[0].notebook().unwrap().source_mode());
            let state =
                click_retry_shutdown(&mut app, &ctx, root.path().join("source-retry-layout.json"));
            assert!(
                state["buttons"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|button| button["name"] == "notebook-shutdown-error"),
                "JSON editing hid the failed shutdown details"
            );
            assert!(
                !app.notebook_shutdowns.retryable(),
                "Clicking Retry in JSON mode did not start cleanup"
            );
            assert!(
                app.notebook_shutdowns.failed(),
                "The click acknowledged cleanup before the host"
            );
            while app.notebook_shutdowns.pending() {
                app.poll_notebooks(&ctx);
                assert!(Instant::now() < until, "JSON mode did not finish cleanup");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(host.infos().is_empty());
            assert!(app.documents[0].notebook().unwrap().source_mode());
        }
        app.request_exit(&ctx);
        app.poll_notebooks(&ctx);
        while app.notebook_shutdowns.pending() {
            app.poll_notebooks(&ctx);
            assert!(Instant::now() < until, "Quit did not retry failed cleanup");
            std::thread::sleep(Duration::from_millis(5));
        }
        app.project_services_tick(&ctx);
        assert!(app.exit.closing());
        assert!(host.infos().is_empty());
    } else {
        assert!(
            host.infos().is_empty(),
            "Shutdown was acknowledged before the runtime disappeared"
        );
        app.project_services_tick(&ctx);
        assert!(app.exit.closing());
    }
}
