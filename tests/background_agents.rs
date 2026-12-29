//! Real native controllers and disposable stdio bridges. Fixtures never use a
//! real model or account, and own isolated runtime directories. Managed providers
//! use the deterministic HTTP peer under the real native model-runtime lifecycle.
#[path = "support/agent.rs"]
mod agent_peer;
#[path = "support/capabilities.rs"]
mod capabilities;
#[path = "support/process.rs"]
#[allow(dead_code)]
mod fixture_process;

use anyhow::{Context, bail, ensure};
use rode_agent_core::{
    Config, Plan, Provider,
    history::Owner,
    service::{Command as Action, Info, Persistence, Spec, State},
};
use rode_session::{Request, Response};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

#[track_caller]
fn wait(check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(12);
    while !check() {
        assert!(
            Instant::now() < deadline,
            "Timed out waiting for native agent work"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn wait_model_ready(view: &rode::process::Session) -> anyhow::Result<()> {
    use rode::process::Event;
    use rode_runtime_core::service::Update;

    let deadline = Instant::now() + Duration::from_secs(12);
    let mut last = "No model state received".to_owned();
    loop {
        ensure!(
            Instant::now() < deadline,
            "Model readiness timed out: {last}"
        );
        match view.poll() {
            Some(Event::Message(value)) => match serde_json::from_value::<Update>(value)
                .context("Decode model fixture state")?
            {
                Update::State(state) => {
                    last = format!(
                        "{}; alive={}; busy={}; error={}; logs={}",
                        state.info.status,
                        state.info.alive,
                        state.info.busy,
                        state.error,
                        state
                            .inference
                            .as_ref()
                            .map_or("", |view| view.logs.as_str()),
                    );
                    ensure!(state.error.is_empty(), "Model startup failed: {last}");
                    ensure!(state.info.alive || state.info.busy, "Model stopped: {last}");
                    if state.info.attached && !state.info.busy && state.info.status == "Ready" {
                        return Ok(());
                    }
                }
                Update::Error(error) => bail!("Model attachment failed: {error}; {last}"),
                _ => {}
            },
            Some(Event::Error(error)) => bail!("Model transport failed: {error}; {last}"),
            Some(Event::Exited(code)) => bail!("Model view exited {code:?}; {last}"),
            Some(Event::Stderr(text)) => eprintln!("Model fixture attachment: {text}"),
            Some(Event::Started) => {}
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}
struct Fixture {
    base: tempfile::TempDir,
    runtime: std::path::PathBuf,
    root: std::path::PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("project");
        fs::create_dir(&root).unwrap();
        let path = root.join("agent.py");
        fs::write(&path, include_str!("fixtures/persistent_agent.py")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        let runtime = base.path().join("runtime");
        Self {
            base,
            runtime,
            root,
        }
    }
    fn rpc(&self, request: &Request) -> anyhow::Result<Response> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rode-sessiond"))
            .arg("request")
            .env("RODE_SESSION_DIR", &self.runtime)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(request)?)?;
        let output = child.wait_with_output()?;
        anyhow::ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Response>(&output.stdout)?.checked()
    }
    fn infos(&self) -> Vec<Info> {
        let Response::Agents(infos) = self.rpc(&Request::Agents).unwrap() else {
            panic!()
        };
        infos
    }
    fn models(&self) -> Vec<rode_runtime_core::service::Info> {
        let Response::Runtimes(infos) = self.rpc(&Request::Runtimes).unwrap() else {
            panic!()
        };
        infos
    }
    fn model(&self, source: &str) -> anyhow::Result<(String, rode::process::Session)> {
        use rode_runtime_core::{inference::Profile, service};
        let directory = tempfile::Builder::new()
            .prefix("model-")
            .tempdir_in(&self.root)
            .context("Create model fixture directory")?
            .keep();
        let executable = directory.join("model-peer");
        fs::write(&executable, source)?;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
        let spec = service::Spec {
            sources: BTreeMap::new(),
            id: rode_session::new_id().unwrap(),
            name: "Agent fixture model".into(),
            root: self.root.to_string_lossy().into(),
            policy: "a".repeat(64),
            mode: "NORMAL MODE".into(),
            document: String::new(),
            argv: vec![
                env!("CARGO_BIN_EXE_rode-sessiond").into(),
                "--inference-worker".into(),
            ],
            prefix: vec![],
            env: BTreeMap::from([("PATH".into(), "/usr/bin:/bin".into())]),
            python: "off".into(),
            python_program: false,
            persistent: false,
            target: None,
            start: service::Start::Inference {
                scope: None,
                profile: Profile {
                    executable: executable.to_string_lossy().into(),
                    model: directory.to_string_lossy().into(),
                    gpu: false,
                    ..Default::default()
                },
            },
        };
        let Response::Runtime(info) = self
            .rpc(&Request::CreateRuntime {
                spec: Box::new(spec),
            })
            .context("Create native model fixture")?
        else {
            bail!("Unexpected response to CreateRuntime")
        };
        // Hold the initial view until CreateAgent acquires its own model lease.
        // Dropping it then exercises ordinary unattached-server cleanup when
        // the final agent ends, rather than a persistent fixture-only shortcut.
        let view = rode::process::Session::start(
            rode::process::Launch {
                argv: vec![
                    "env".into(),
                    format!("RODE_SESSION_DIR={}", self.runtime.display()),
                    env!("CARGO_BIN_EXE_rode-sessiond").into(),
                    "attach-runtime".into(),
                    info.id.clone(),
                    info.policy.clone(),
                ],
                plan: rode::sandbox::Plan {
                    root: self.root.to_string_lossy().into(),
                    ..Default::default()
                },
                remote: None,
                python: "off".into(),
                python_program: false,
                native_debug: false,
                line_limit: service::ATTACHMENT_LINE_LIMIT,
            },
            std::sync::Arc::new(|| {}),
        )
        .context("Attach model fixture")?;
        wait_model_ready(&view).with_context(|| format!("Model fixture {}", info.id))?;
        Ok((info.id, view))
    }
    fn create(&self, provider: Provider, persistent: impl Into<Persistence>, prompt: &str) -> Info {
        self.create_with_attachments(provider, persistent, prompt, vec![])
    }
    fn create_with_attachments(
        &self,
        provider: Provider,
        persistent: impl Into<Persistence>,
        prompt: &str,
        attachments: Vec<rode_agent_core::attachment::Attachment>,
    ) -> Info {
        self.create_agent(provider, persistent, Some(prompt), attachments)
    }
    fn create_agent(
        &self,
        provider: Provider,
        persistent: impl Into<Persistence>,
        prompt: Option<&str>,
        attachments: Vec<rode_agent_core::attachment::Attachment>,
    ) -> Info {
        let model = agent_peer::requires_managed_model(provider).then(|| {
            self.model(include_str!("fixtures/model_server.py"))
                .unwrap_or_else(|error| panic!("{provider:?} fixture: {error:#}"))
        });
        let executable = self.root.join("agent.py").to_string_lossy().into_owned();
        let config = Config {
            claude_arguments: if model.is_some() {
                vec!["--acp".into(), "--managed-model".into()]
            } else {
                vec!["--acp".into()]
            },
            acp_arguments: vec!["--acp".into()],
            local_model: "fixture-only".into(),
            model_server: model.as_ref().map(|(id, _)| id.clone()).unwrap_or_default(),
            ..agent_peer::config(provider, &self.root.join("agent.py"))
        };
        let spec = Spec {
            id: rode_session::new_id().unwrap(),
            name: "Background fixture".into(),
            policy: "a".repeat(64),
            mode: "NORMAL MODE".into(),
            config,
            plan: Plan {
                root: self.root.to_string_lossy().into(),
                ..Default::default()
            },
            executable,
            file_tool_plan: self.root.join("enable-undo").exists().then(|| {
                serde_json::to_value(rode::sandbox::Plan {
                    root: self.root.to_string_lossy().into(),
                    ..Default::default()
                })
                .unwrap()
            }),
            env: BTreeMap::from([("PATH".into(), "/usr/bin:/bin".into())]),
            python: "off".into(),
            persistent: persistent.into(),
            text: prompt.map(str::to_owned),
            attachments,
        };
        let Response::Agent(info) = self
            .rpc(&Request::CreateAgent {
                spec: Box::new(spec),
            })
            .unwrap()
        else {
            panic!()
        };
        info
    }
    fn attach(&self, info: &Info) -> View {
        self.attach_transport(info, false)
    }
    fn attach_transport(&self, info: &Info, heartbeat: bool) -> View {
        self.attach_options(info, heartbeat, None)
    }
    fn attach_options(
        &self,
        info: &Info,
        heartbeat: bool,
        attachment: Option<rode_agent_core::service::Attachment>,
    ) -> View {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rode-sessiond"));
        if heartbeat {
            command.arg("--process");
        } else {
            command.args(["attach-agent", "--heartbeat", &info.id, &info.policy]);
            if let Some(attachment) = &attachment {
                command.arg(serde_json::to_string(attachment).unwrap());
            }
        }
        let mut child = command
            .env("RODE_SESSION_DIR", &self.runtime)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        if heartbeat {
            let mut argv = vec![
                env!("CARGO_BIN_EXE_rode-sessiond").to_owned(),
                "attach-agent".into(),
                "--heartbeat".into(),
                info.id.clone(),
                info.policy.clone(),
            ];
            if let Some(attachment) = &attachment {
                argv.push(serde_json::to_string(attachment).unwrap());
            }
            writeln!(
                input,
                "{}",
                serde_json::json!({
                    "heartbeat": true,
                    "environment": {},
                    "root": self.root,
                    "prefix": [],
                    "argv": argv,
                    "python": "off",
                    "python_program": false
                })
            )
            .unwrap();
        }
        let stdout = child.stdout.take().unwrap();
        let (tx, events) = mpsc::channel();
        std::thread::spawn(move || {
            let mut previous = None;
            for line in BufReader::new(stdout).lines() {
                let state = (|| -> anyhow::Result<State> {
                    let line = line.context("Read native agent update")?;
                    serde_json::from_str::<rode_agent_core::service::Update>(&line)
                        .context("Decode native agent update")?
                        .apply(previous.as_ref())
                        .context("Apply native agent update")
                })();
                let failed = state.is_err();
                if let Ok(state) = &state {
                    previous = Some(state.clone());
                }
                if tx
                    .send(state.map_err(|error| format!("{error:#}")))
                    .is_err()
                    || failed
                {
                    break;
                }
            }
        });
        View {
            child,
            input,
            events,
            last: std::cell::RefCell::new(None),
        }
    }
}

#[test]
fn last_prompt_undo_survives_reattachment_and_refuses_later_edits_for_each_backend() {
    for provider in [
        Provider::Codex,
        Provider::Local,
        Provider::Claude,
        Provider::Acp,
    ] {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("enable-undo"), "yes").unwrap();
        fs::write(fixture.root.join("continue"), "yes").unwrap();
        fs::write(fixture.root.join("edited.txt"), "before\n").unwrap();
        let info = fixture.create(provider, Persistence::On, "undo-edit");
        let mut view = fixture.attach(&info);
        let first = view
            .until(|s| !s.chat.busy && s.chat.undo.as_ref().is_some_and(|u| !u.files.is_empty()));
        assert_eq!(
            fs::read_to_string(fixture.root.join("edited.txt")).unwrap(),
            "after 1\n"
        );
        drop(view);
        wait(|| fixture.infos().iter().all(|i| !i.attached));
        view = fixture.attach(&info);
        let restored = view.until(|s| s.chat.undo.as_ref().is_some_and(|u| !u.files.is_empty()));
        assert_eq!(restored.chat.undo.unwrap().turn, first.chat.completed);
        view.send(Action::Undo {
            turn: first.chat.completed,
        });
        view.until(|s| {
            s.chat
                .undo
                .as_ref()
                .is_some_and(|u| u.files.is_empty() && u.revision == 1)
        });
        assert_eq!(
            fs::read_to_string(fixture.root.join("edited.txt")).unwrap(),
            "before\n"
        );
        view.send(Action::Submit {
            text: "undo-edit".into(),
            attachments: vec![],
            config: Box::new(first.chat.config),
        });
        let next = view.until(|s| {
            s.chat.completed > first.chat.completed
                && s.chat.undo.as_ref().is_some_and(|u| !u.files.is_empty())
        });
        fs::write(fixture.root.join("edited.txt"), "my later changes\n").unwrap();
        view.send(Action::Undo {
            turn: first.chat.completed,
        });
        view.until(|s| !s.error.is_empty());
        assert_eq!(
            fs::read_to_string(fixture.root.join("edited.txt")).unwrap(),
            "my later changes\n"
        );
        view.send(Action::Undo {
            turn: next.chat.completed,
        });
        view.until(|s| s.error.contains("changed after this prompt"));
        assert_eq!(
            fs::read_to_string(fixture.root.join("edited.txt")).unwrap(),
            "my later changes\n"
        );
    }
}

#[test]
fn one_undo_restores_every_edit_since_the_latest_prompt_for_each_backend() {
    for provider in [
        Provider::Codex,
        Provider::Local,
        Provider::Claude,
        Provider::Acp,
    ] {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("enable-undo"), "yes").unwrap();
        fs::write(fixture.root.join("continue"), "yes").unwrap();
        for (name, text) in [
            ("edited.txt", "before\n"),
            ("second.txt", "second before\n"),
            ("unchanged.txt", "keep\n"),
        ] {
            fs::write(fixture.root.join(name), text).unwrap();
        }
        let info = fixture.create(provider, Persistence::On, "undo-multiple-edits");
        let mut view = fixture.attach(&info);
        let first = view.until(|s| !s.chat.busy && s.chat.completed > 0);
        let undo = first.chat.undo.as_ref().unwrap();
        assert_eq!(undo.files.len(), 3, "{provider:?}: {}", undo.reason);
        for (name, expected) in [
            ("edited.txt", "after 1\n"),
            ("second.txt", "second 1\n"),
            ("created.txt", "created 1\n"),
            ("unchanged.txt", "keep\n"),
        ] {
            assert_eq!(
                fs::read_to_string(fixture.root.join(name)).unwrap(),
                expected
            );
        }
        view.send(Action::Submit {
            text: "undo-multiple-edits".into(),
            attachments: vec![],
            config: Box::new(first.chat.config),
        });
        let second = view.until(|s| s.chat.completed > first.chat.completed && !s.chat.busy);
        let undo = second.chat.undo.as_ref().unwrap();
        assert_eq!(undo.files.len(), 3, "{provider:?}: {}", undo.reason);
        assert_eq!(
            fs::read_to_string(fixture.root.join("edited.txt")).unwrap(),
            "after 2\n"
        );
        view.send(Action::Undo {
            turn: second.chat.completed,
        });
        view.until(|s| {
            s.chat
                .undo
                .as_ref()
                .is_some_and(|u| u.files.is_empty() && u.revision == 1)
        });
        // Restore the state before prompt two, retaining prompt one's edits
        // and the file it created. Intermediate edits must never survive.
        for (name, expected) in [
            ("edited.txt", "after 1\n"),
            ("second.txt", "second 1\n"),
            ("created.txt", "created 1\n"),
            ("unchanged.txt", "keep\n"),
        ] {
            assert_eq!(
                fs::read_to_string(fixture.root.join(name)).unwrap(),
                expected,
                "{provider:?}: {name}"
            );
        }
        assert!(!fixture.root.join(".git").exists());
    }
}

#[test]
fn orphaned_agent_bridges_expire_without_an_outer_supervisor() {
    std::thread::scope(|scope| {
        for (persistent, busy) in [
            (Persistence::Off, true),
            (Persistence::Auto, false),
            (Persistence::Auto, true),
            (Persistence::On, false),
        ] {
            scope.spawn(move || {
                let fixture = Fixture::new();
                if !busy {
                    fs::write(fixture.root.join("continue"), "").unwrap();
                }
                let info = fixture.create(Provider::Codex, persistent, "work");
                // Deliberately keep the raw bridge's pipes open after the
                // desktop stops supplying input. No --process supervisor is
                // present to release its controlling socket on our behalf.
                let mut view = fixture.attach(&info);
                view.until(|s| s.chat.connected && s.chat.busy == busy);
                let until = Instant::now()
                    + rode_host_protocol::framing::CONNECTION_TIMEOUT
                    + Duration::from_secs(5);
                while view.child.try_wait().unwrap().is_none() {
                    assert!(
                        Instant::now() < until,
                        "Orphaned {persistent:?} bridge retained its controlling attachment"
                    );
                    std::thread::sleep(Duration::from_millis(30));
                }
                wait(|| fixture.infos().iter().all(|i| !i.attached));
                if persistent == Persistence::On || (persistent == Persistence::Auto && busy) {
                    assert!(fixture.infos().iter().any(|i| i.id == info.id && i.alive));
                }
                if persistent == Persistence::Auto && busy {
                    fs::write(fixture.root.join("continue"), "").unwrap();
                    wait(|| fixture.root.join("work-done").exists());
                }
                if persistent != Persistence::On {
                    wait(|| fixture.infos().iter().all(|i| i.id != info.id || !i.alive));
                }
            });
        }
    });
}

#[test]
fn desktop_heartbeats_keep_idle_auto_attachments_alive_without_submitting_work() {
    std::thread::scope(|scope| {
        for supervised in [false, true] {
            scope.spawn(move || {
                let fixture = Fixture::new();
                fs::write(fixture.root.join("continue"), "").unwrap();
                fs::write(fixture.root.join("record-inputs"), "").unwrap();
                let info = fixture.create(Provider::Codex, Persistence::Auto, "work");
                let mut view = fixture.attach_transport(&info, supervised);
                view.until(|s| s.chat.completed == 1 && !s.chat.busy);
                let until = Instant::now()
                    + rode_host_protocol::framing::CONNECTION_TIMEOUT
                    + Duration::from_secs(2);
                while Instant::now() < until {
                    view.send(Action::Heartbeat);
                    std::thread::sleep(
                        rode_host_protocol::framing::HEARTBEAT_INTERVAL
                            .min(until.saturating_duration_since(Instant::now())),
                    );
                }
                assert!(
                    fixture
                        .infos()
                        .iter()
                        .any(|i| { i.id == info.id && i.alive && i.attached && !i.busy })
                );
                assert_eq!(
                    fs::read_to_string(fixture.root.join("recorded-inputs.jsonl"))
                        .unwrap()
                        .lines()
                        .count(),
                    1,
                    "Heartbeats must never start additional model work"
                );
                drop(view);
                wait(|| fixture.infos().iter().all(|i| i.id != info.id || !i.alive));
            });
        }
    });
}

#[test]
fn abandoned_remote_agent_views_expire_without_ending_persistent_work() {
    std::thread::scope(|scope| {
        for persistent in [Persistence::Off, Persistence::Auto, Persistence::On] {
            scope.spawn(move || {
                let fixture = Fixture::new();
                let info = fixture.create(Provider::Codex, persistent, "work");
                let mut view = fixture.attach_transport(&info, true);
                let state = view.until(|s| s.chat.connected && s.chat.busy);
                let conversation = state.chat.conversation;
                assert!(
                    fixture
                        .infos()
                        .iter()
                        .any(|i| i.id == info.id && i.attached)
                );
                // Keep stdin and stdout open: sshd has not detected the dead
                // desktop, so neither EOF nor client-side SSH keepalives help.
                let until = Instant::now()
                    + rode_host_protocol::framing::CONNECTION_TIMEOUT
                    + Duration::from_secs(5);
                while view.child.try_wait().unwrap().is_none() {
                    assert!(
                        Instant::now() < until,
                        "Abandoned agent bridge retained its controlling lease"
                    );
                    std::thread::sleep(Duration::from_millis(30));
                }
                assert!(Instant::now() < until);
                drop(view);
                if persistent.enabled() {
                    wait(|| {
                        fixture
                            .infos()
                            .iter()
                            .any(|i| i.id == info.id && i.alive && !i.attached)
                    });
                    let view = fixture.attach(&info);
                    let state = view.until(|s| s.chat.connected && s.chat.busy);
                    assert_eq!(state.chat.conversation, conversation);
                    fs::write(fixture.root.join("continue"), "").unwrap();
                    view.until(|s| s.chat.completed == 1 && !s.chat.busy);
                } else {
                    wait(|| fixture.infos().iter().all(|i| i.id != info.id));
                    wait(|| !fixture.runtime.join("socket").exists());
                }
            });
        }
    });
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // A setup/transport assertion must not become a second panic in Drop,
        // which aborts libtest and hides the original failure. Still attempt
        // both cleanup paths when one service operation fails.
        for request in [Request::Agents, Request::Runtimes] {
            let requests: anyhow::Result<Vec<Request>> = match self.rpc(&request) {
                Ok(Response::Agents(infos)) => Ok(infos
                    .into_iter()
                    .map(|info| Request::EndAgent {
                        id: info.id,
                        policy: info.policy,
                    })
                    .collect()),
                Ok(Response::Runtimes(infos)) => Ok(infos
                    .into_iter()
                    .map(|info| Request::EndRuntime {
                        id: info.id,
                        policy: info.policy,
                    })
                    .collect()),
                Ok(_) => Err(anyhow::anyhow!("Unexpected cleanup discovery response")),
                Err(error) => Err(error),
            };
            match requests {
                Ok(requests) => {
                    for request in requests {
                        if let Err(error) = self.rpc(&request) {
                            eprintln!("Fixture cleanup {}: {error:#}", self.base.path().display());
                        }
                    }
                }
                Err(error) => {
                    eprintln!("Fixture cleanup {}: {error:#}", self.base.path().display())
                }
            }
        }
    }
}
struct View {
    child: Child,
    input: ChildStdin,
    events: mpsc::Receiver<Result<State, String>>,
    last: std::cell::RefCell<Option<State>>,
}

#[test]
fn an_idle_agent_exit_pauses_existing_and_future_queued_work() {
    use rode_agent_core::queue::Action as Queue;
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("continue"), "").unwrap();
        let info = fixture.create(provider, true, "completed work");
        let mut view = fixture.attach(&info);
        view.until(|s| s.chat.completed == 1 && !s.chat.busy);
        let pid: i32 = fs::read_to_string(fixture.root.join("agent.pid"))
            .unwrap()
            .parse()
            .unwrap();
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
        let failed = view.until(|s| s.chat.recoverable && !s.chat.stopping);
        assert_eq!(
            failed.chat.completed, 1,
            "Idle failure completes no additional turn"
        );
        assert!(failed.queue.paused);
        let held = view.queue(
            "queue-after-idle-exit",
            Queue::Push {
                id: 1,
                text: "keep this prompt".into(),
                attachments: vec![],
            },
        );
        assert!(held.queue.paused);
        assert_eq!(held.queue.items.len(), 1);
        view.queue(
            "recover-idle-exit",
            Queue::Recover {
                fresh: false,
                config: Box::new(failed.chat.config),
            },
        );
        let recovered = view.until(|s| s.chat.connected && !s.chat.busy && !s.chat.recoverable);
        assert_eq!(recovered.chat.completed, 1);
        assert!(recovered.queue.paused);
        assert_eq!(recovered.queue.items.len(), 1);
        view.send(Action::End);
        view.until(|s| !s.info.alive);
    }
}

#[test]
fn diagnostics_larger_than_one_mib_keep_the_native_agent_connected() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("continue"), "").unwrap();
        let info = fixture.create(provider, true, "long-stderr");
        let view = fixture.attach(&info);
        let state = view.until(|s| s.chat.completed == 1 && !s.chat.busy);
        assert!(state.chat.last_turn_succeeded, "{:?}", state.chat.messages);
        assert!(state.chat.connected);
        assert!(!state.chat.recoverable);
    }
}

#[test]
fn overflow_recovery_keeps_queued_attachments_and_never_repeats_the_failed_prompt() {
    use rode_agent_core::{attachment::Attachment, queue::Action as Queue};
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        for fresh in [false, true] {
            let fixture = Fixture::new();
            fs::write(fixture.root.join("record-inputs"), "").unwrap();
            let prompt = "overflow-stdout";
            let info = fixture.create(provider, true, prompt);

            let mut view = fixture.attach(&info);
            view.until(|s| s.chat.connected && s.chat.busy);
            view.queue(
                "keep-follow-up",
                Queue::Push {
                    id: 1,
                    text: "queued follow-up".into(),
                    attachments: vec![Attachment::Document {
                        name: "notes.txt".into(),
                        text: "preserved snapshot".into(),
                    }],
                },
            );
            fs::write(fixture.root.join("continue"), "").unwrap();
            let failed = view.until(|s| s.chat.recoverable && !s.chat.busy && !s.chat.stopping);
            assert!(
                failed.info.alive,
                "The recoverable controller must retain its queue"
            );
            assert!(!failed.chat.connected);
            assert!(failed.queue.paused);
            assert_eq!(failed.queue.items.len(), 1);
            let limit = rode_agent_core::OUTPUT_LINE_LIMIT;
            assert!(
                failed
                    .chat
                    .messages
                    .iter()
                    .any(|message| message.text.contains("stdout")
                        && message.text.contains(&format!("{limit} bytes"))),
                "{:?}",
                failed.chat.messages
            );
            let rejected = view.queue("cannot-resume-dead-agent", Queue::Pause { paused: false });
            assert!(rejected.error.contains("Recover"));
            assert!(rejected.queue.paused);
            view.queue(
                "recover",
                Queue::Recover {
                    fresh,
                    config: Box::new(failed.chat.config.clone()),
                },
            );
            let ready = view.until(|s| s.chat.connected && !s.chat.busy && !s.chat.recoverable);
            assert_eq!(
                ready.chat.completed, 1,
                "Recovery must not submit inference"
            );
            assert!(ready.queue.paused);
            assert!(
                !ready
                    .chat
                    .messages
                    .iter()
                    .any(|m| m.text.contains("saved replay"))
            );
            assert_eq!(ready.queue.items[0].files, vec!["notes.txt"]);
            let rpc: Vec<serde_json::Value> =
                fs::read_to_string(fixture.root.join("backend-rpc.jsonl"))
                    .unwrap()
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect();
            if !fresh {
                let method = if provider.is_acp() {
                    "session/load"
                } else {
                    "thread/resume"
                };
                let resume = rpc
                    .iter()
                    .find(|m| m["method"] == method)
                    .expect("Saved conversation was not resumed");
                if provider == Provider::Codex {
                    assert_eq!(resume["params"]["excludeTurns"], true);
                }
            }
            let inputs = fixture.root.join("recorded-inputs.jsonl");
            assert_eq!(fs::read_to_string(&inputs).unwrap().lines().count(), 1);
            view.queue("resume-kept-work", Queue::Pause { paused: false });
            let done =
                view.until(|s| s.chat.completed == 2 && !s.chat.busy && s.queue.items.is_empty());
            assert!(done.chat.last_turn_succeeded);
            let inputs = fs::read_to_string(inputs).unwrap();
            assert_eq!(inputs.lines().count(), 2);
            assert_eq!(inputs.matches(prompt).count(), 1);
            assert!(inputs.contains("preserved snapshot"));
        }
    }
}

#[test]
fn failed_saved_reconnect_can_fall_back_to_a_new_context_without_losing_work() {
    use rode_agent_core::queue::Action as Queue;
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("no-resume"), "").unwrap();
        let info = fixture.create(provider, true, "overflow-stdout");
        let mut view = fixture.attach(&info);
        let working = view.until(|s| s.chat.connected && s.chat.busy);
        view.queue(
            "keep",
            Queue::Push {
                id: 1,
                text: "kept work".into(),
                attachments: vec![],
            },
        );
        fs::write(fixture.root.join("continue"), "").unwrap();
        view.until(|s| s.chat.recoverable && !s.chat.stopping && !s.chat.busy);
        view.queue(
            "try-saved",
            Queue::Recover {
                fresh: false,
                config: Box::new(working.chat.config.clone()),
            },
        );
        let failed = view.until(|s| {
            s.chat.recoverable && !s.chat.stopping && !s.chat.busy && s.chat.completed == 2
        });
        assert!(failed.queue.paused);
        assert_eq!(failed.queue.items[0].text, "kept work");
        assert_eq!(
            failed.chat.conversation, "native-thread",
            "A mismatched reconnect must not replace the protected conversation"
        );
        view.queue(
            "fresh-fallback",
            Queue::Recover {
                fresh: true,
                config: Box::new(working.chat.config),
            },
        );
        let ready = view.until(|s| s.chat.connected && !s.chat.busy && !s.chat.recoverable);
        assert_eq!(ready.queue.items[0].text, "kept work");
        assert!(ready.queue.paused);
    }
}

#[test]
fn native_file_only_controller_edits_through_its_captured_host_policy() {
    native_tool_controller(false);
}

#[test]
fn model_only_controller_retains_offline_commands_after_reattach_and_recovery() {
    native_tool_controller(true);
}

fn native_tool_controller(model_only: bool) {
    let fixture = Fixture::new();
    fs::write(
        fixture.root.join("agent.py"),
        include_str!("fixtures/file_only_agent.py"),
    )
    .unwrap();
    fs::write(fixture.root.join("file-tool-steps.json"), serde_json::json!([
        {"params":{"tool":"rode_write_file","arguments":{"path":"native-source.py","text":"native controller\n","revision":null}}},
        {"params":{"tool":"exec_command","arguments":{"cmd":"touch forbidden"}}},
        {"params":{"tool":"rode_run_command","arguments":{"command":"/usr/bin/python3 -c 'import socket; socket.socket()' > offline-network 2>&1; result=$?; test \"$result\" -ne 0 && touch offline-command"}}}
    ]).to_string()).unwrap();
    let mut plan = rode::sandbox::Plan {
        root: fixture.root.to_string_lossy().into(),
        native_helper: Some(env!("CARGO_BIN_EXE_rode-sessiond").into()),
        ..Default::default()
    };
    if model_only {
        plan = rode::sandbox::prepare_with_helper(
            &plan.root,
            &rode::sandbox::Options {
                enabled: true,
                backend: rode::sandbox::Backend::Landlock,
                share_network: false,
                ..Default::default()
            },
            std::path::Path::new(env!("CARGO_BIN_EXE_rode-sessiond")),
        )
        .unwrap();
        if !plan.active {
            assert_ne!(
                std::env::var("RODE_TEST_REQUIRE_LANDLOCK").as_deref(),
                Ok("1"),
                "{}",
                plan.reason
            );
            return;
        }
    }
    let access = if model_only {
        rode_agent_core::Access::Project
    } else {
        rode_agent_core::Access::FilesOnly
    };
    let spec = Spec {
        id: rode_session::new_id().unwrap(),
        name: "File-only native fixture".into(),
        policy: "a".repeat(64),
        mode: "NORMAL MODE".into(),
        config: Config {
            codex: fixture.root.join("agent.py").to_string_lossy().into(),
            access,
            network: if model_only {
                rode_agent_core::network::Network::ModelOnly
            } else {
                Default::default()
            },
            ..Default::default()
        },
        plan: Plan {
            root: plan.root.clone(),
            active: plan.active,
            project_read_only: plan.project_read_only,
            prefix: plan.prefix.clone(),
        },
        file_tool_plan: Some(serde_json::to_value(&plan).unwrap()),
        executable: fixture.root.join("agent.py").to_string_lossy().into(),
        env: BTreeMap::from([("PATH".into(), "/usr/bin:/bin".into())]),
        python: "off".into(),
        persistent: true.into(),
        text: Some("edit files".into()),
        attachments: vec![],
    };
    let Response::Agent(info) = fixture
        .rpc(&Request::CreateAgent {
            spec: Box::new(spec),
        })
        .unwrap()
    else {
        panic!()
    };
    let view = fixture.attach(&info);
    let state = view.until(|state| state.chat.completed == 1);
    assert!(state.chat.last_turn_succeeded, "{:?}", state.chat.messages);
    assert_eq!(
        fs::read_to_string(fixture.root.join("native-source.py")).unwrap(),
        "native controller\n"
    );
    assert!(!fixture.root.join("forbidden").exists());
    assert_eq!(fixture.root.join("offline-command").exists(), model_only);
    if model_only {
        assert!(
            fs::read_to_string(fixture.root.join("offline-network"))
                .unwrap()
                .contains("PermissionError")
        );
    }
    drop(view);
    wait(|| {
        fixture
            .infos()
            .iter()
            .any(|i| i.id == info.id && !i.attached)
    });
    let mut view = fixture.attach(&info);
    let state = view.until(|state| state.chat.connected);
    assert_eq!(state.chat.config.access, access);
    // Recovery must rebuild the verified file-only tools, never resume a thread
    // with command tools enabled or repeat the completed edit automatically.
    let pid: i32 = fs::read_to_string(fixture.root.join("file-agent.pid"))
        .unwrap()
        .parse()
        .unwrap();
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
    let failed = view.until(|s| s.chat.recoverable && !s.chat.stopping && !s.chat.busy);
    let denied = view.queue(
        "file-only-cannot-resume",
        rode_agent_core::queue::Action::Recover {
            fresh: false,
            config: Box::new(failed.chat.config.clone()),
        },
    );
    assert!(denied.error.contains("Native-tool agents require"));
    view.queue(
        "restart-confined-tools",
        rode_agent_core::queue::Action::Recover {
            fresh: true,
            config: Box::new(failed.chat.config),
        },
    );
    let ready = view.until(|s| s.chat.connected && !s.chat.busy && !s.chat.recoverable);
    assert_eq!(ready.chat.config.access, access);
    assert!(!fixture.root.join("forbidden").exists());
    let calls: Vec<serde_json::Value> =
        fs::read_to_string(fixture.root.join("file-agent-rpc.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    assert_eq!(
        calls
            .iter()
            .filter(|c| c["method"] == "thread/start")
            .count(),
        2
    );
    assert_eq!(
        calls.iter().filter(|c| c["method"] == "turn/start").count(),
        1
    );
}
impl View {
    fn send(&mut self, action: Action) {
        serde_json::to_writer(&mut self.input, &action).unwrap();
        self.input.write_all(b"\n").unwrap();
        self.input.flush().unwrap();
    }
    fn queue(&mut self, request: &str, operation: rode_agent_core::queue::Action) -> State {
        self.send(Action::Queue {
            request: request.into(),
            operation,
        });
        self.until(|s| s.queue.acknowledged == request)
    }
    #[track_caller]
    fn until(&self, check: impl Fn(&State) -> bool) -> State {
        if let Some(state) = self.last.borrow().as_ref().filter(|state| check(state)) {
            return state.clone();
        }
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let state = self
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| panic!("Agent update {error}; {}", self.diagnostics()))
                .unwrap_or_else(|error| panic!("{error}; {}", self.diagnostics()));
            *self.last.borrow_mut() = Some(state.clone());
            if check(&state) {
                return state;
            }
            assert!(
                Instant::now() < deadline,
                "Agent state did not settle: {}",
                self.diagnostics()
            );
        }
    }
    fn diagnostics(&self) -> String {
        self.last.borrow().as_ref().map_or_else(
            || format!("view pid={}; no state received", self.child.id()),
            |state| {
                format!(
                    "provider={:?}; agent={}; status={}; chat={}; completed={}; error={}",
                    state.chat.config.provider,
                    state.info.id,
                    state.info.status,
                    state.chat.status,
                    state.chat.completed,
                    state.error,
                )
            },
        )
    }
}
impl Drop for View {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn native_claude_styles_use_a_helper_mounted_inside_the_captured_sandbox() {
    for mise in [false, true] {
        let fixture = Fixture::new();
        let program = fixture.root.join("agent.py");
        fs::write(&program, include_str!("fixtures/agent.py")).unwrap();
        let mut plan = rode::sandbox::prepare_with_helper(
            fixture.root.to_str().unwrap(),
            &rode::sandbox::Options {
                enabled: true,
                ..Default::default()
            },
            std::path::Path::new(env!("CARGO_BIN_EXE_rode-sessiond")),
        )
        .unwrap();
        if !plan.active {
            capabilities::skip("bwrap", &plan.reason);
            return;
        }
        let selected = fixture.root.join("selected-env");
        let python = if mise {
            let program = fixture.root.join("mise.py");
            fs::write(&program, include_str!("fixtures/mise.py")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            fs::create_dir(fixture.root.join("mise-bin")).unwrap();
            fs::write(fixture.root.join("mise-trusted"), "").unwrap();
            fs::write(fixture.root.join("record-environment"), "").unwrap();
            fs::create_dir_all(selected.join("bin")).unwrap();
            fs::write(selected.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
            fs::write(selected.join("bin/python"), "unused fixture interpreter").unwrap();
            plan.environment.mise = true;
            plan.environment
                .runtimes
                .insert("mise".into(), program.to_string_lossy().into());
            selected.to_string_lossy().into_owned()
        } else {
            "off".into()
        };
        let spec = Spec {
            id: rode_session::new_id().unwrap(),
            name: "Sandboxed Claude style".into(),
            policy: "a".repeat(64),
            mode: plan.label().into(),
            config: Config {
                personality: rode_agent_core::Personality::Panne,
                ..agent_peer::config(Provider::Claude, &program)
            },
            plan: Plan {
                root: plan.root.clone(),
                active: plan.active,
                project_read_only: plan.project_read_only,
                prefix: plan.execution_prefix(&python).unwrap(),
            },
            file_tool_plan: Some(serde_json::to_value(&plan).unwrap()),
            executable: program.to_string_lossy().into(),
            env: BTreeMap::from([("PATH".into(), "/usr/bin:/bin".into())]),
            python,
            persistent: Persistence::On,
            text: Some("first".into()),
            attachments: vec![],
        };
        let Response::Agent(info) = fixture
            .rpc(&Request::CreateAgent {
                spec: Box::new(spec),
            })
            .unwrap()
        else {
            panic!()
        };
        let mut view = fixture.attach(&info);
        let state = view.until(|state| !state.chat.busy);
        assert_eq!(
            state.chat.completed, 1,
            "{}: {:?}",
            state.chat.status, state.chat.messages
        );
        let style: serde_json::Value =
            serde_json::from_slice(&fs::read(fixture.root.join("claude-style.json")).unwrap())
                .unwrap();
        assert_eq!(style["coding"], true);
        if mise {
            let environment: serde_json::Value = serde_json::from_slice(
                &fs::read(fixture.root.join("claude-environment.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(environment["venv"], selected.to_string_lossy().as_ref());
            assert_eq!(
                environment["path"].as_str().unwrap().split(':').next(),
                selected.join("bin").to_str()
            );
        }
        assert!(!fixture.root.join(".claude").exists());
        view.send(Action::End);
        view.until(|state| !state.info.alive);
    }
}

#[test]
fn managed_fixture_reports_startup_failure_and_releases_the_runtime() {
    let fixture = Fixture::new();
    let source = "#!/usr/bin/python3 -I\nimport sys\nprint('deliberate model fixture failure', file=sys.stderr, flush=True)\nsys.exit(7)\n";
    let error = match fixture.model(source) {
        Ok(_) => panic!("A failed model was reported ready"),
        Err(error) => format!("{error:#}"),
    };
    assert!(
        error.contains("deliberate model fixture failure"),
        "{error}"
    );
    assert!(!error.contains("timed out"), "{error}");
    assert!(fixture.infos().is_empty(), "Failed setup started an agent");
    wait(|| fixture.models().is_empty());
    wait(|| !fixture.runtime.join("socket").exists());
}

#[test]
fn managed_fixture_survives_view_detachment_and_stops_with_its_last_agent() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("continue"), "yes").unwrap();
    let info = fixture.create(Provider::ClaudeLocal, Persistence::On, "first");
    let view = fixture.attach(&info);
    let state = view.until(|state| !state.chat.busy && state.chat.completed == 1);
    let control = state
        .chat
        .controls
        .iter()
        .find(|control| control.id == "model")
        .unwrap();
    assert_eq!(control.current, "colibri");
    assert!(control.options.iter().any(|option| option.id == "colibri"));
    let models = fixture.models();
    assert_eq!(models.len(), 1);
    assert_eq!(state.chat.config.model_server, models[0].id);
    assert!(
        !models[0].persistent,
        "The agent lease must keep the fixture alive"
    );
    let records: Vec<serde_json::Value> = fs::read_dir(&fixture.root)
        .unwrap()
        .map(|entry| entry.unwrap().path().join("worker.json"))
        .filter(|path| path.is_file())
        .map(|path| serde_json::from_slice(&fs::read(path).unwrap()).unwrap())
        .collect();
    assert_eq!(records.len(), 1, "Expected one model worker record");
    let workers = ["pid", "child_pid"].map(|key| records[0][key].as_u64().unwrap() as u32);
    assert!(workers.into_iter().all(fixture_process::running));
    drop(view);
    wait(|| fixture.infos().iter().all(|info| !info.attached));
    wait(|| fixture.models().iter().all(|info| !info.attached));
    assert!(
        fixture
            .models()
            .iter()
            .any(|info| info.alive && info.status == "Ready")
    );

    let mut view = fixture.attach(&info);
    view.until(|state| !state.chat.busy && state.chat.completed == 1);
    view.send(Action::Submit {
        text: "after reattachment".into(),
        attachments: vec![],
        config: Box::new(state.chat.config),
    });
    view.until(|state| !state.chat.busy && state.chat.completed == 2);
    fixture
        .rpc(&Request::EndAgent {
            id: info.id,
            policy: info.policy,
        })
        .unwrap();
    drop(view);
    wait(|| fixture.models().is_empty());
    wait(|| {
        workers
            .into_iter()
            .all(|pid| !fixture_process::running(pid))
    });
    wait(|| !fixture.runtime.join("socket").exists());
}

#[test]
fn large_replies_work_in_fresh_and_restored_native_controllers() {
    for provider in Provider::ALL {
        for restored in [false, true] {
            let fixture = Fixture::new();
            fs::write(
                fixture.root.join("agent.py"),
                include_str!("fixtures/agent.py"),
            )
            .unwrap();
            fs::write(
                fixture.root.join("history-fixture.json"),
                r#"{"replay_bytes":5242880}"#,
            )
            .unwrap();
            let info = fixture.create_agent(
                provider,
                true,
                if restored { None } else { Some("large-output") },
                vec![],
            );
            let mut view = fixture.attach(&info);
            if restored {
                view.until(|s| s.history.as_ref().is_some_and(|h| !h.busy && h.can_resume));
                view.send(Action::HistoryResume {
                    id: "saved-1".into(),
                });
                let state = view.until(|s| s.history.is_none() && s.chat.connected);
                view.send(Action::Submit {
                    text: "large-output".into(),
                    attachments: vec![],
                    config: Box::new(state.chat.config),
                });
            }
            let state = view.until(|s| s.chat.completed == 1 && !s.chat.busy);
            assert!(state.chat.last_turn_succeeded, "{:?}", state.chat.messages);
            assert!(state.chat.connected);
            assert!(!state.chat.recoverable);
            assert!(
                state
                    .chat
                    .messages
                    .iter()
                    .any(|m| m.role == rode_agent_core::protocol::Role::Tool
                        && m.text.contains("apply_patch verification failed")
                        && m.text.ends_with("[… truncated]")),
                "{:?}",
                state.chat.messages
            );
            assert!(
                state
                    .chat
                    .messages
                    .iter()
                    .map(|m| m.text.len())
                    .sum::<usize>()
                    < 512 * 1024
            );
            view.send(Action::End);
            view.until(|s| !s.info.alive);
        }
    }
}

#[test]
fn restored_prompt_recall_survives_native_deltas_and_reattachment() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let fixture = Fixture::new();
        fs::write(
            fixture.root.join("agent.py"),
            include_str!("fixtures/agent.py"),
        )
        .unwrap();
        fs::write(
            fixture.root.join("history-fixture.json"),
            r#"{"replay_tools":80}"#,
        )
        .unwrap();
        fs::write(
            fixture.root.join("commands-catalog.json"),
            r#"[{"name":"speckit-clarify","description":"Clarify the active feature"}]"#,
        )
        .unwrap();
        let info = fixture.create_agent(provider, true, None, vec![]);
        let mut view = fixture.attach(&info);
        view.until(|s| s.history.as_ref().is_some_and(|h| !h.busy && h.can_resume));
        view.send(Action::HistoryResume {
            id: "saved-1".into(),
        });
        let restored = view.until(|s| s.history.is_none() && s.chat.connected);
        if provider.is_acp() {
            assert_eq!(
                restored.chat.skills.as_ref().unwrap().entries[0].invocation,
                "/speckit-clarify"
            );
        }
        assert!(
            !restored
                .chat
                .messages
                .iter()
                .any(|m| m.text == "Earlier question 1")
        );
        assert_eq!(
            restored.chat.input_history.as_ref().unwrap(),
            &["Earlier question 1", "Earlier question 2"]
        );
        let mut delta = restored.clone();
        delta.chat.input_history = None;
        delta.chat.skills = None;
        delta.chat.messages.clear();
        let order = restored
            .chat
            .messages
            .iter()
            .map(|m| m.id.clone())
            .collect();
        let assembled = rode_agent_core::service::Update {
            state: delta,
            order,
        }
        .apply(Some(&restored))
        .unwrap();
        assert_eq!(assembled.chat.input_history, restored.chat.input_history);
        assert_eq!(assembled.chat.skills, restored.chat.skills);
        let mut incomplete = restored.clone();
        incomplete.chat.input_history = None;
        let order = incomplete
            .chat
            .messages
            .iter()
            .map(|m| m.id.clone())
            .collect();
        assert!(
            rode_agent_core::service::Update {
                state: incomplete,
                order
            }
            .apply(None)
            .is_err()
        );
        view.send(Action::Submit {
            text: "new follow-up".into(),
            attachments: vec![],
            config: Box::new(restored.chat.config),
        });
        let done = view.until(|s| s.chat.completed == 1 && !s.chat.busy);
        assert_eq!(done.chat.skills, restored.chat.skills);
        assert_eq!(
            done.chat.input_history.as_ref().unwrap(),
            &["Earlier question 1", "Earlier question 2", "new follow-up"]
        );
        drop(view);
        wait(|| {
            fixture
                .infos()
                .iter()
                .any(|i| i.id == info.id && !i.attached)
        });
        let mut reattached = fixture.attach(&info);
        let ready = reattached.until(|s| s.chat.connected && !s.chat.busy);
        assert_eq!(ready.chat.input_history, done.chat.input_history);
        assert_eq!(ready.chat.skills, done.chat.skills);
        reattached.send(Action::End);
        reattached.until(|s| !s.info.alive);
    }
}

#[test]
fn host_history_scope_is_explicit_and_cannot_restore_or_delete_other_projects() {
    use rode_agent_core::history::Scope;
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let fixture = Fixture::new();
        fs::write(
            fixture.root.join("agent.py"),
            include_str!("fixtures/agent.py"),
        )
        .unwrap();
        let info = fixture.create_agent(provider, false, None, vec![]);
        let mut view = fixture.attach(&info);
        let initial = view.until(|state| {
            state
                .history
                .as_ref()
                .is_some_and(|history| !history.busy && history.can_list)
        });
        assert_eq!(initial.history.unwrap().scope, Scope::Project);
        view.send(Action::HistoryScope {
            scope: Scope::AllProjects,
        });
        let listed = view.until(|state| {
            state
                .history
                .as_ref()
                .is_some_and(|history| !history.busy && history.scope == Scope::AllProjects)
        });
        let history = listed.history.unwrap();
        assert!(history.entries.iter().any(|entry| entry.id == "foreign"));
        assert!(!history.can_delete);
        view.send(Action::HistoryResume {
            id: "foreign".into(),
        });
        let rejected = view.until(|state| state.error.contains("from this project"));
        assert!(rejected.history.is_some());
        view.send(Action::HistoryDelete {
            id: None,
            protected: vec![],
        });
        view.until(|state| state.error.contains("Switch to Current project"));
        view.send(Action::HistoryScope {
            scope: Scope::Project,
        });
        let listed = view.until(|state| {
            state
                .history
                .as_ref()
                .is_some_and(|history| !history.busy && history.scope == Scope::Project)
        });
        assert!(
            listed
                .history
                .unwrap()
                .entries
                .iter()
                .all(|entry| entry.id != "foreign")
        );
        view.send(Action::HistoryResume {
            id: "saved-1".into(),
        });
        let restored = view.until(|state| state.history.is_none() && state.chat.connected);
        assert_eq!(restored.info.root, fixture.root.to_str().unwrap());
        let calls = fs::read_to_string(fixture.root.join("agent-rpc.jsonl")).unwrap();
        assert!(!calls.lines().any(|line| {
            let call: serde_json::Value = serde_json::from_str(line).unwrap();
            matches!(
                call["method"].as_str(),
                Some("turn/start" | "session/prompt" | "thread/delete" | "session/delete")
            )
        }));
    }
}

#[test]
fn history_marks_attached_and_detached_owners_without_trying_to_resume_them() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let fixture = Fixture::new();
        fs::write(
            fixture.root.join("agent.py"),
            include_str!("fixtures/agent.py"),
        )
        .unwrap();
        fs::write(
            fixture.root.join("history-fixture.json"),
            r#"{"include_open":true}"#,
        )
        .unwrap();
        let owner = fixture.create(provider, true, "current");
        let current = fixture.attach(&owner);
        let state = current.until(|s| s.chat.connected && s.chat.completed == 1);
        let conversation = state.chat.conversation;

        let info = fixture.create_agent(provider, false, None, vec![]);
        assert!(
            fixture
                .infos()
                .iter()
                .any(|item| item.id == info.id && item.history_browser),
            "A starting history browser must remain routable with its browser role"
        );
        let mut browser = fixture.attach(&info);
        let state = browser.until(|s| s.history.as_ref().is_some_and(|h| !h.busy && h.can_resume));
        let history = state.history.unwrap();
        assert_eq!(history.owners.get(&conversation), Some(&Owner::Attached));
        assert!(!history.owners.contains_key("saved-1"));
        assert!(
            fixture
                .infos()
                .iter()
                .any(|item| item.id == info.id && item.history_browser),
            "An idle history browser lost its role"
        );
        browser.send(Action::HistoryResume {
            id: conversation.clone(),
        });
        let state = browser.until(|s| !s.error.is_empty());
        assert!(state.error.contains("already has an active writer"));
        assert!(state.history.unwrap().can_resume);
        let calls = fs::read_to_string(fixture.root.join("agent-rpc.jsonl")).unwrap();
        assert!(!calls.lines().any(|line| {
            let call: serde_json::Value = serde_json::from_str(line).unwrap();
            matches!(
                call["method"].as_str(),
                Some("thread/resume" | "session/load")
            )
        }));

        drop(current);
        wait(|| {
            fixture
                .infos()
                .iter()
                .any(|i| i.id == owner.id && !i.attached)
        });
        browser.send(Action::HistoryMore);
        browser.until(|s| {
            s.history
                .as_ref()
                .is_some_and(|h| !h.busy && h.owners.get(&conversation) == Some(&Owner::Detached))
        });
        fixture
            .rpc(&Request::EndAgent {
                id: owner.id.clone(),
                policy: owner.policy.clone(),
            })
            .unwrap();
        // Finished records can already have been reaped by discovery.
        wait(|| fixture.infos().iter().all(|i| i.id != owner.id || !i.alive));

        let refreshed = fixture.create_agent(provider, false, None, vec![]);
        let restored_id = refreshed.id.clone();
        let mut refreshed = fixture.attach(&refreshed);
        let state =
            refreshed.until(|s| s.history.as_ref().is_some_and(|h| !h.busy && h.can_resume));
        assert!(!state.history.unwrap().owners.contains_key(&conversation));
        refreshed.send(Action::HistoryResume { id: conversation });
        refreshed.until(|s| s.history.is_none() && s.chat.connected);
        assert!(
            fixture
                .infos()
                .iter()
                .any(|item| item.id == restored_id && item.alive && !item.history_browser),
            "The restored chat did not appear in Running"
        );
        browser.send(Action::End);
        browser.until(|s| !s.info.alive);
        assert!(
            fixture
                .infos()
                .iter()
                .all(|item| item.id != info.id || item.history_browser),
            "A closed history browser appeared in Running"
        );
    }
}

#[test]
fn history_deletion_uses_host_backend_and_protects_another_open_controller() {
    for (provider, browser_provider) in [
        (Provider::Codex, Provider::Codex),
        (Provider::Claude, Provider::Claude),
        (Provider::Acp, Provider::Acp),
        (Provider::Claude, Provider::Acp),
        (Provider::Acp, Provider::Claude),
    ] {
        let fixture = Fixture::new();
        fs::write(
            fixture.root.join("agent.py"),
            include_str!("fixtures/agent.py"),
        )
        .unwrap();
        fs::write(
            fixture.root.join("history-fixture.json"),
            serde_json::json!({"include_open":true,"parents":
                if provider == Provider::Codex { serde_json::json!({"thread-1":"saved-1"}) } else { serde_json::json!({}) }
            }).to_string(),
        )
        .unwrap();
        let info = fixture.create(provider, true, "current");
        let mut current = fixture.attach(&info);
        let state = current.until(|s| s.chat.connected && s.chat.completed == 1);
        let conversation = state.chat.conversation.clone();
        let config = state.chat.config.clone();
        assert!(!conversation.is_empty());
        let info = fixture.create_agent(browser_provider, false, None, vec![]);
        let mut browser = fixture.attach(&info);
        let listed = browser.until(|s| s.history.as_ref().is_some_and(|h| !h.busy && h.can_delete));
        assert_eq!(
            listed.history.unwrap().owners.get(&conversation),
            Some(&Owner::Attached)
        );
        browser.send(Action::HistoryDelete {
            id: None,
            protected: vec![],
        });
        let state = browser.until(|s| {
            s.history
                .as_ref()
                .is_some_and(|h| !h.busy && h.status.starts_with("Deleted"))
        });
        let history = state.history.unwrap();
        assert!(
            history.status.contains(if provider == Provider::Codex {
                "kept 2"
            } else {
                "kept 1"
            }),
            "{}",
            history.status
        );
        let deleted: Vec<String> =
            serde_json::from_slice(&fs::read(fixture.root.join("history-deleted.json")).unwrap())
                .unwrap();
        assert_eq!(
            deleted,
            if provider == Provider::Codex {
                vec!["saved-2"]
            } else {
                vec!["saved-1", "saved-2"]
            }
        );
        assert!(history.entries.iter().any(|e| e.id == conversation));
        current.send(Action::Submit {
            text: "still open".into(),
            attachments: vec![],
            config: Box::new(config),
        });
        let state = current.until(|s| s.chat.completed == 2);
        assert_eq!(state.chat.conversation, conversation);
    }
}

#[test]
fn persistent_agents_finish_without_a_view_and_resume_the_same_conversation() {
    for provider in Provider::ALL {
        let fixture = Fixture::new();
        assert!(fixture.infos().is_empty());
        assert!(
            !fixture.runtime.join("socket").exists(),
            "Discovery started a service"
        );
        let info = fixture.create(provider, true, "work");
        let view = fixture.attach(&info);
        view.until(|s| s.chat.connected && s.chat.busy);
        wait(|| fixture.root.join("work-started").exists());
        drop(view);
        wait(|| {
            fixture
                .infos()
                .iter()
                .any(|i| i.id == info.id && !i.attached)
        });
        fs::write(fixture.root.join("continue"), "").unwrap();
        wait(|| fixture.root.join("work-done").exists());
        let mut view = fixture.attach(&info);
        let state = view.until(|s| s.chat.completed == 1 && !s.chat.busy);
        assert!(
            state
                .chat
                .messages
                .iter()
                .any(|m| m.text.contains("background complete 1"))
        );
        view.send(Action::Submit {
            attachments: vec![],
            text: "second".into(),
            config: Box::new(state.chat.config),
        });
        let state = view.until(|s| s.chat.completed == 2 && !s.chat.busy);
        assert_eq!(
            state
                .chat
                .messages
                .iter()
                .filter(|m| m.role == rode_agent_core::protocol::Role::User)
                .count(),
            2
        );
        view.send(Action::End);
        view.until(|s| !s.info.alive);
        drop(view);
        wait(|| fixture.infos().is_empty());
        wait(|| !fixture.runtime.join("socket").exists());
    }
}
#[test]
fn persistence_toggles_in_place_and_off_ends_the_last_view() {
    let fixture = Fixture::new();
    let info = fixture.create(Provider::Codex, false, "work");
    let mut view = fixture.attach(&info);
    view.until(|s| s.chat.connected);
    wait(|| fixture.root.join("agent.pid").exists());
    let pid = fs::read_to_string(fixture.root.join("agent.pid")).unwrap();
    view.send(Action::Persistence {
        persistent: true.into(),
    });
    view.until(|s| s.info.persistent == Persistence::On);
    drop(view);
    wait(|| {
        fixture
            .infos()
            .iter()
            .any(|i| i.id == info.id && !i.attached)
    });
    let mut view = fixture.attach(&info);
    view.until(|s| s.chat.connected);
    assert_eq!(
        fs::read_to_string(fixture.root.join("agent.pid")).unwrap(),
        pid
    );
    view.send(Action::Persistence {
        persistent: false.into(),
    });
    view.until(|s| s.info.persistent == Persistence::Off);
    drop(view);
    wait(|| fixture.infos().is_empty());
    assert!(!fixture.root.join("work-done").exists());
}

#[test]
fn auto_persist_finishes_detached_work_and_its_queue_then_reaps_the_backend() {
    use rode_agent_core::queue::Action as Queue;
    for provider in Provider::ALL {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("record-inputs"), "").unwrap();
        let info = fixture.create(provider, Persistence::Auto, "first task");
        let mut view = fixture.attach(&info);
        let state = view.until(|s| s.chat.connected && s.chat.busy);
        assert_eq!(state.info.persistent, Persistence::Auto);
        let pid: i32 = fs::read_to_string(fixture.root.join("agent.pid"))
            .unwrap()
            .parse()
            .unwrap();
        view.queue(
            "follow-up",
            Queue::Push {
                id: 1,
                text: "second task".into(),
                attachments: vec![],
            },
        );
        drop(view);
        wait(|| {
            fixture
                .infos()
                .iter()
                .any(|i| i.id == info.id && i.alive && !i.attached)
        });
        assert!(!fixture.root.join("work-done").exists());
        fs::write(fixture.root.join("continue"), "").unwrap();
        wait(|| fs::read_to_string(fixture.root.join("work-done")).is_ok_and(|done| done == "2"));
        wait(|| fixture.infos().is_empty());
        wait(|| unsafe { libc::kill(pid, 0) } != 0);
        assert_eq!(
            fs::read_to_string(fixture.root.join("recorded-inputs.jsonl"))
                .unwrap()
                .lines()
                .count(),
            2
        );
        wait(|| !fixture.runtime.join("socket").exists());
    }
}

#[test]
fn auto_persist_keeps_attached_idle_chats_usable_and_closes_them_on_detach() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("continue"), "").unwrap();
    let info = fixture.create(Provider::Codex, Persistence::Auto, "first task");
    let mut view = fixture.attach(&info);
    let state = view.until(|s| s.chat.completed == 1 && !s.chat.busy);
    let pid = fs::read_to_string(fixture.root.join("agent.pid")).unwrap();
    view.send(Action::Submit {
        text: "second task".into(),
        attachments: vec![],
        config: Box::new(state.chat.config),
    });
    view.until(|s| s.chat.completed == 2 && !s.chat.busy);
    assert_eq!(
        fs::read_to_string(fixture.root.join("agent.pid")).unwrap(),
        pid
    );
    assert!(
        fixture
            .infos()
            .iter()
            .any(|i| i.id == info.id && i.alive && i.attached)
    );
    drop(view);
    wait(|| fixture.infos().is_empty());
    wait(|| !fixture.runtime.join("socket").exists());
}

#[test]
fn switching_to_auto_preserves_active_work_without_restarting_the_backend() {
    let fixture = Fixture::new();
    let info = fixture.create(Provider::Codex, Persistence::Off, "work");
    let mut view = fixture.attach(&info);
    view.until(|s| s.chat.connected && s.chat.busy);
    let pid = fs::read_to_string(fixture.root.join("agent.pid")).unwrap();
    for mode in [Persistence::On, Persistence::Auto] {
        view.send(Action::Persistence { persistent: mode });
        view.until(|s| s.info.persistent == mode);
        assert_eq!(
            fs::read_to_string(fixture.root.join("agent.pid")).unwrap(),
            pid
        );
    }
    drop(view);
    wait(|| {
        fixture
            .infos()
            .iter()
            .any(|i| i.id == info.id && !i.attached)
    });
    fs::write(fixture.root.join("continue"), "").unwrap();
    wait(|| fixture.root.join("work-done").exists());
    wait(|| fixture.infos().is_empty());
}
#[test]
fn unanswered_questions_survive_detachment_and_hold_queued_work_until_an_explicit_answer() {
    let fixture = Fixture::new();
    let info = fixture.create(Provider::Codex, Persistence::Auto, "question");
    let mut view = fixture.attach(&info);
    let state = view.until(|s| s.chat.prompts.len() == 1);
    let question = state.chat.prompts[0].clone();
    assert!(state.chat.busy);
    assert!(question.blocking);
    assert_eq!(question.questions[0].descriptions, ["Run the full suite"]);
    view.queue(
        "after-question",
        rode_agent_core::queue::Action::Push {
            id: 1,
            text: "next task".into(),
            attachments: vec![],
        },
    );
    drop(view);
    fs::write(fixture.root.join("continue"), "").unwrap();
    wait(|| {
        fixture
            .infos()
            .iter()
            .any(|i| i.id == info.id && !i.attached)
    });
    let mut view = fixture.attach(&info);
    let state = view.until(|s| s.chat.prompts.len() == 1);
    assert!(state.chat.busy);
    assert_eq!(state.chat.completed, 0);
    assert_eq!(state.queue.items.len(), 1);
    assert!(!fixture.root.join("work-done").exists());
    assert!(!fixture.root.join("question-answer.json").exists());
    view.send(Action::Answer {
        id: question.id,
        result: serde_json::json!({"answers":{"scope":{"answers":["Focused tests please"]}}}),
    });
    view.until(|s| s.chat.completed == 2 && !s.chat.busy);
    let answer: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fixture.root.join("question-answer.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        answer["answers"]["scope"]["answers"][0],
        "Focused tests please"
    );
    view.send(Action::End);
    view.until(|s| !s.info.alive);
}

#[test]
fn offline_approvals_wait_and_wrong_policy_or_stale_answers_are_rejected() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let fixture = Fixture::new();
        let info = fixture.create(provider, true, "approval");
        let mut view = fixture.attach(&info);
        let state = view.until(|s| s.chat.prompts.len() == 1);
        let question = state.chat.prompts[0].clone();
        view.queue(
            "after-approval",
            rode_agent_core::queue::Action::Push {
                id: 1,
                text: "next queued task".into(),
                attachments: vec![],
            },
        );
        drop(view);
        wait(|| {
            fixture
                .infos()
                .iter()
                .any(|agent| agent.id == info.id && !agent.attached)
        });
        fs::write(fixture.root.join("continue"), "").unwrap();
        assert!(
            fixture
                .rpc(&Request::EndAgent {
                    id: info.id.clone(),
                    policy: "b".repeat(64)
                })
                .is_err()
        );
        let mut view = fixture.attach(&info);
        view.until(|s| s.chat.prompts.len() == 1);
        assert!(!fixture.root.join("work-done").exists());
        view.send(Action::Answer {
            id: "stale".into(),
            result: question.choices[0].result.clone(),
        });
        view.until(|s| !s.error.is_empty() && s.chat.prompts.len() == 1);
        view.send(Action::Answer {
            id: question.id,
            result: question.choices[0].result.clone(),
        });
        view.until(|s| s.chat.completed == 2 && !s.chat.busy);
        assert!(fixture.root.join("work-done").exists());
        view.send(Action::End);
        view.until(|s| !s.info.alive);
    }
}

#[test]
fn asynchronous_questions_survive_detachment_and_hold_queued_work_until_answered() {
    use rode_agent_core::queue::Action as Queue;
    let fixture = Fixture::new();
    fs::write(
        fixture.root.join("agent.py"),
        include_str!("fixtures/agent.py"),
    )
    .unwrap();
    let info = fixture.create(
        Provider::Codex,
        Persistence::Auto,
        "async-question-finished",
    );
    let mut view = fixture.attach(&info);
    let state = view.until(|state| !state.chat.busy && !state.chat.prompts.is_empty());
    let question_id = state.chat.prompts[0].id.clone();
    assert!(state.chat.prompts[0].is_async_message());
    view.queue(
        "held",
        Queue::Push {
            id: 1,
            text: "queued after the answer".into(),
            attachments: vec![],
        },
    );
    let state = view.until(|state| state.queue.items.len() == 1);
    assert_eq!(state.chat.completed, 1);
    assert!(!fixture.root.join("agent-created.txt").exists());
    drop(view);
    wait(|| {
        fixture
            .infos()
            .iter()
            .any(|agent| agent.id == info.id && !agent.attached)
    });
    let mut view = fixture.attach(&info);
    let state = view.until(|state| !state.chat.prompts.is_empty());
    assert_eq!(state.chat.prompts[0].id, question_id);
    assert!(state.chat.prompts[0].partial_answers);
    view.send(Action::Answer {
        id: question_id.clone(),
        result: serde_json::json!({"answers":{"question-0":{"answers":["Disabled"]}}}),
    });
    let state = view.until(|state| !state.chat.busy && state.chat.completed == 2);
    assert!(state.chat.prompts[0].questions[0].answered);
    assert!(!state.chat.prompts[0].questions[1].answered);
    assert_eq!(state.queue.items.len(), 1);
    assert!(!fixture.root.join("agent-created.txt").exists());
    drop(view);
    wait(|| {
        fixture
            .infos()
            .iter()
            .any(|agent| agent.id == info.id && !agent.attached)
    });
    let mut view = fixture.attach(&info);
    let state = view.until(|state| !state.chat.prompts.is_empty());
    assert!(state.chat.prompts[0].questions[0].answered);
    view.send(Action::Answer {
        id: question_id,
        result: serde_json::json!({"answers":{
            "question-1":{"answers":["Use the model-only connection"]}
        }}),
    });
    let state = view.until(|state| state.chat.completed == 4 && !state.chat.busy);
    assert!(state.chat.prompts.is_empty());
    assert!(state.queue.items.is_empty());
    assert!(
        fs::read_to_string(fixture.root.join("async-answers.json"))
            .unwrap()
            .contains("Use the model-only connection")
    );
    assert_eq!(
        fs::read_to_string(fixture.root.join("agent-created.txt")).unwrap(),
        "queued after the answer"
    );
    view.send(Action::End);
    view.until(|state| !state.info.alive);
}

#[test]
fn automatic_queue_preserves_pause_edit_and_failure_holds_while_detached() {
    use rode_agent_core::queue::Action as Queue;
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        for hold in ["pause", "edit", "failure"] {
            let fixture = Fixture::new();
            if hold == "failure" {
                fs::write(fixture.root.join("fail-first"), "").unwrap();
            }
            let info = fixture.create(provider, Persistence::Auto, "work");
            let mut view = fixture.attach(&info);
            view.until(|s| s.chat.connected && s.chat.busy);
            view.queue(
                "push",
                Queue::Push {
                    id: 1,
                    text: "held follow-up".into(),
                    attachments: vec![],
                },
            );
            match hold {
                "pause" => {
                    view.queue("hold", Queue::Pause { paused: true });
                }
                "edit" => {
                    view.queue("hold", Queue::Edit { id: 1 });
                }
                _ => {}
            }
            drop(view);
            wait(|| {
                fixture
                    .infos()
                    .iter()
                    .any(|i| i.id == info.id && !i.attached)
            });
            fs::write(fixture.root.join("continue"), "").unwrap();
            wait(|| fixture.root.join("work-done").exists());
            let mut view = fixture.attach(&info);
            let state = view.until(|s| s.chat.completed == 1 && !s.chat.busy);
            assert_eq!(state.queue.items.len(), 1, "{provider:?} {hold}");
            assert_eq!(
                fs::read_to_string(fixture.root.join("work-done")).unwrap(),
                "1"
            );
            if hold == "edit" {
                assert_eq!(state.queue.editing, Some(1));
                view.queue("release", Queue::CancelEdit { id: 1 });
            } else {
                assert!(state.queue.paused);
                view.queue("release", Queue::Pause { paused: false });
            }
            view.until(|s| s.chat.completed == 2 && !s.chat.busy && s.queue.items.is_empty());
            view.send(Action::End);
            view.until(|s| !s.info.alive);
        }
    }
}

#[test]
fn stop_holds_automatic_follow_ups_until_explicit_resume() {
    use rode_agent_core::queue::Action as Queue;
    let fixture = Fixture::new();
    let info = fixture.create(Provider::Codex, true, "work");
    let mut view = fixture.attach(&info);
    view.until(|s| s.chat.connected && s.chat.busy);
    view.queue(
        "push",
        Queue::Push {
            id: 1,
            text: "after stop".into(),
            attachments: vec![],
        },
    );
    view.send(Action::Cancel);
    view.until(|s| s.chat.completed == 1 && !s.chat.busy && s.queue.paused);
    drop(view);
    wait(|| {
        fixture
            .infos()
            .iter()
            .any(|i| i.id == info.id && !i.attached)
    });
    fs::write(fixture.root.join("continue"), "").unwrap();
    let mut view = fixture.attach(&info);
    let state = view.until(|s| s.chat.completed == 1 && !s.chat.busy && s.queue.paused);
    assert_eq!(state.queue.items.len(), 1);
    assert!(!fixture.root.join("work-done").exists());
    view.queue("resume", Queue::Pause { paused: false });
    view.until(|s| s.chat.completed == 2 && !s.chat.busy && s.queue.items.is_empty());
    view.send(Action::End);
    view.until(|s| !s.info.alive);
}

#[test]
fn automatic_queue_configuration_cannot_change_the_captured_backend() {
    use rode_agent_core::queue::Action as Queue;
    let fixture = Fixture::new();
    let info = fixture.create(Provider::Codex, true, "work");
    let mut view = fixture.attach(&info);
    let state = view.until(|s| s.chat.connected && s.chat.busy);
    let original = state.chat.config;
    let mut invalid = original.clone();
    invalid.codex = "/different-agent".into();
    let rejected = view.queue(
        "invalid",
        Queue::Configure {
            config: Box::new(invalid),
        },
    );
    assert!(!rejected.error.is_empty());
    assert!(rejected.queue.paused);
    assert_eq!(rejected.chat.config, original);
    view.queue(
        "push",
        Queue::Push {
            id: 1,
            text: "next task".into(),
            attachments: vec![],
        },
    );
    drop(view);
    wait(|| {
        fixture
            .infos()
            .iter()
            .any(|i| i.id == info.id && !i.attached)
    });
    fs::write(fixture.root.join("continue"), "").unwrap();
    let mut view = fixture.attach(&info);
    view.until(|s| s.chat.completed == 1 && !s.chat.busy && s.queue.paused);
    view.queue(
        "restore",
        Queue::Configure {
            config: Box::new(original),
        },
    );
    view.queue("resume", Queue::Pause { paused: false });
    view.until(|s| s.chat.completed == 2 && !s.chat.busy && s.queue.items.is_empty());
    view.send(Action::End);
    view.until(|s| !s.info.alive);
}

#[test]
fn native_agent_creation_and_follow_ups_preserve_large_document_snapshots() {
    use rode_agent_core::attachment::Attachment;
    for provider in [Provider::Codex, Provider::Claude] {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("record-inputs"), "").unwrap();
        let text = "complete document contents λ\n".repeat(180_000);
        assert!(text.len() > 4 * 1024 * 1024);
        let document = Attachment::Document {
            name: "large.txt".into(),
            text: text.clone(),
        };
        let info =
            fixture.create_with_attachments(provider, false, "first", vec![document.clone()]);

        fs::write(fixture.root.join("continue"), "").unwrap();
        let mut view = fixture.attach(&info);
        let state = view.until(|s| s.chat.completed == 1 && !s.chat.busy);
        assert!(
            state
                .chat
                .messages
                .iter()
                .any(|m| m.text.contains("Attachments: large.txt"))
        );
        assert!(
            !state
                .chat
                .messages
                .iter()
                .any(|m| m.text.contains("complete document contents"))
        );
        view.send(Action::Submit {
            text: "follow up".into(),
            attachments: vec![document],
            config: Box::new(state.chat.config),
        });
        let state = view.until(|s| s.chat.completed == 2 && !s.chat.busy);
        assert!(
            state
                .chat
                .messages
                .iter()
                .any(|m| m.text == "follow up\n\nAttachments: large.txt")
        );
        let inputs = fs::read_to_string(fixture.root.join("recorded-inputs.jsonl")).unwrap();
        let inputs: Vec<serde_json::Value> = inputs
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(inputs.len(), 2);
        for input in inputs {
            assert_eq!(
                input[1]["text"],
                format!("Attached document: large.txt\n\n{text}")
            );
        }
        view.send(Action::End);
        view.until(|s| !s.info.alive);
    }
}

#[test]
fn queued_prompts_and_files_survive_view_replacement_without_reordering_or_duplicate_dispatch() {
    use rode_agent_core::{attachment::Attachment, queue::Action as Queue};
    for provider in Provider::ALL {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("record-inputs"), "").unwrap();
        let info = fixture.create(provider, true, "work");

        let mut view = fixture.attach(&info);
        view.until(|s| s.chat.connected && s.chat.busy);
        let file = Attachment::Document {
            name: "snapshot.txt".into(),
            text: "Retained snapshot λ\n".repeat(18000),
        };
        view.queue(
            "push-first",
            Queue::Push {
                id: 1,
                text: "first".into(),
                attachments: vec![file],
            },
        );
        view.queue("pause", Queue::Pause { paused: true });
        view.queue(
            "push-second",
            Queue::Push {
                id: 2,
                text: "second".into(),
                attachments: vec![],
            },
        );
        view.queue(
            "reorder",
            Queue::Move {
                id: 2,
                earlier: true,
            },
        );
        view.queue("edit", Queue::Edit { id: 1 });
        view.queue(
            "save",
            Queue::Save {
                id: 1,
                text: "edited first".into(),
            },
        );
        drop(view);
        wait(|| {
            fixture
                .infos()
                .iter()
                .any(|i| i.id == info.id && !i.attached)
        });
        fs::write(fixture.root.join("continue"), "").unwrap();
        wait(|| fixture.root.join("work-done").exists());
        assert_eq!(
            fs::read_to_string(fixture.root.join("work-done")).unwrap(),
            "1"
        );
        let mut view = fixture.attach(&info);
        let state = view.until(|s| s.chat.completed == 1 && !s.chat.busy);
        assert!(state.queue.paused);
        assert_eq!(
            state
                .queue
                .items
                .iter()
                .map(|p| p.text.as_str())
                .collect::<Vec<_>>(),
            ["second", "edited first"]
        );
        assert_eq!(state.queue.items[1].files, ["snapshot.txt"]);
        assert!(
            serde_json::to_vec(&state).unwrap().len() < 64 * 1024,
            "Attachment contents must stay on the host"
        );
        view.queue("resume", Queue::Pause { paused: false });
        let state = view.until(|s| s.chat.completed == 3 && !s.chat.busy);
        let duplicate = view.queue(
            "duplicate",
            Queue::Dispatch {
                id: 2,
                config: Box::new(state.chat.config.clone()),
            },
        );
        assert!(duplicate.error.is_empty());
        assert!(duplicate.queue.items.is_empty());
        assert_eq!(duplicate.queue.dispatched.len(), 2);
        assert!(!duplicate.queue.paused);
        drop(view);
        wait(|| {
            fixture
                .infos()
                .iter()
                .any(|i| i.id == info.id && !i.attached)
        });
        let mut view = fixture.attach(&info);
        let state = view.until(|s| s.chat.completed == 3);
        assert!(state.queue.items.is_empty());
        let calls: Vec<serde_json::Value> =
            fs::read_to_string(fixture.root.join("recorded-inputs.jsonl"))
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[1][0]["text"], "second");
        assert_eq!(calls[2][0]["text"], "edited first");
        assert!(calls[2].as_array().unwrap().iter().any(|b| {
            b["text"]
                .as_str()
                .is_some_and(|s| s.contains("Retained snapshot λ"))
        }));
        view.send(Action::End);
        view.until(|s| !s.info.alive);
    }
}

#[test]
fn queued_prompts_dispatch_without_any_desktop_view_and_keep_captured_files_and_settings() {
    use rode_agent_core::{
        attachment::Attachment, personality::Personality, queue::Action as Queue,
    };
    for provider in Provider::ALL {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("record-inputs"), "").unwrap();
        let info = fixture.create(provider, true, "work");

        let mut view = fixture.attach(&info);
        let state = view.until(|s| s.chat.connected && s.chat.busy);
        let mut config = state.chat.config;
        config.personality = Personality::Panne;
        view.queue(
            "settings",
            Queue::Configure {
                config: Box::new(config.clone()),
            },
        );
        view.queue(
            "push-first",
            Queue::Push {
                id: 1,
                text: "detached first".into(),
                attachments: vec![Attachment::Document {
                    name: "snapshot.txt".into(),
                    text: "Immutable detached snapshot λ".into(),
                }],
            },
        );
        view.queue(
            "push-second",
            Queue::Push {
                id: 2,
                text: "detached second".into(),
                attachments: vec![],
            },
        );
        drop(view);
        wait(|| {
            fixture
                .infos()
                .iter()
                .any(|i| i.id == info.id && !i.attached)
        });
        fs::write(fixture.root.join("continue"), "").unwrap();
        wait(|| fs::read_to_string(fixture.root.join("work-done")).is_ok_and(|v| v == "3"));
        assert!(
            fixture
                .infos()
                .iter()
                .any(|i| i.id == info.id && !i.attached && i.alive)
        );
        let mut view = fixture.attach(&info);
        let state =
            view.until(|s| s.chat.completed == 3 && !s.chat.busy && s.queue.items.is_empty());
        assert_eq!(state.chat.config, config);
        assert_eq!(
            state
                .queue
                .dispatched
                .iter()
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>(),
            ["detached first", "detached second"]
        );
        assert!(!state.queue.paused);
        let calls: Vec<serde_json::Value> =
            fs::read_to_string(fixture.root.join("recorded-inputs.jsonl"))
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[1][0]["text"], "detached first");
        assert_eq!(calls[2][0]["text"], "detached second");
        assert!(
            calls[1]
                .to_string()
                .contains("Immutable detached snapshot λ")
        );
        if provider == Provider::Acp {
            assert!(calls[1].to_string().contains("panne"));
            assert!(calls[2].to_string().contains("panne"));
        } else {
            assert_eq!(calls[1].as_array().unwrap().len(), 2);
            assert_eq!(calls[2].as_array().unwrap().len(), 1);
            let requests: Vec<serde_json::Value> =
                fs::read_to_string(fixture.root.join("backend-rpc.jsonl"))
                    .unwrap()
                    .lines()
                    .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
                    .filter(|request| {
                        request["method"]
                            == if provider.is_claude() {
                                "session/prompt"
                            } else {
                                "turn/start"
                            }
                    })
                    .collect();
            assert_eq!(requests.len(), 3);
            assert!(
                requests
                    .iter()
                    .all(|request| request["params"].get("additionalContext").is_none())
            );
        }
        view.send(Action::End);
        view.until(|s| !s.info.alive);
    }
}

/// Transfer ownership without an idle-Auto gap or allowing an old destructor,
/// stale confirmation or mismatched policy to displace the new controller.
#[test]
fn confirmed_takeover_preserves_the_backend_and_rejects_stale_or_wrong_policy_claims() {
    use rode_agent_core::service::{Attachment, ViewOwner};
    for supervised in [false, true] {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("continue"), "").unwrap();
        let info = fixture.create(Provider::Codex, Persistence::Auto, "first task");
        let options = |host: &str, replace| Attachment {
            owner: ViewOwner {
                host: host.into(),
                display: ":17".into(),
            },
            replace,
        };
        let first = fixture.attach_options(&info, supervised, Some(options("old-desktop", None)));
        let state = first.until(|s| s.chat.completed == 1 && !s.chat.busy);
        let old = state.info.controller.as_ref().unwrap().clone();
        assert_eq!(old.owner.host, "old-desktop");
        let pid = fs::read_to_string(fixture.root.join("agent.pid")).unwrap();
        let mut second = fixture.attach_options(
            &info,
            supervised,
            Some(options("new-desktop", Some(old.id.clone()))),
        );
        let state = second.until(|s| {
            s.info
                .controller
                .as_ref()
                .is_some_and(|c| c.owner.host == "new-desktop")
        });
        let successor = state.info.controller.unwrap().id;
        assert_ne!(successor, old.id);
        drop(first); // An old lease's destructor must not clear its successor.
        for (policy, expected) in [
            (info.policy.as_str(), old.id.as_str()),
            ("wrong-policy", successor.as_str()),
        ] {
            let output = Command::new(env!("CARGO_BIN_EXE_rode-sessiond"))
                .args([
                    "attach-agent",
                    "--heartbeat",
                    &info.id,
                    policy,
                    &serde_json::to_string(&options("stale-desktop", Some(expected.into())))
                        .unwrap(),
                ])
                .env("RODE_SESSION_DIR", &fixture.runtime)
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert!(
                !output.status.success(),
                "A stale/wrong-policy takeover succeeded"
            );
        }
        let current = fixture
            .infos()
            .into_iter()
            .find(|i| i.id == info.id)
            .unwrap();
        assert_eq!(current.controller.unwrap().id, successor);
        assert!(current.alive && current.attached);
        second.send(Action::Submit {
            text: "second task".into(),
            attachments: vec![],
            config: Box::new(state.chat.config),
        });
        second.until(|s| s.chat.completed == 2 && !s.chat.busy);
        assert_eq!(
            fs::read_to_string(fixture.root.join("agent.pid")).unwrap(),
            pid
        );
        drop(second);
        wait(|| fixture.infos().is_empty());
    }
}
