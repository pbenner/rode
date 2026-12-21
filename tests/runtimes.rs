//! Native host-owned kernels/debuggers retain protocol state across desktop loss.
#[path = "support/gate.rs"]
mod gate;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rode::slurm::TargetExt as _;
use rode::{debugger, process, sandbox, sessions};
use rode_runtime_core::service::{
    Command as Action, DebugAction, Envelope, Info, Spec, Start, Update,
};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

#[path = "support/native.rs"]
mod native_peer;
use native_peer::capabilities;

struct Fixture {
    root: tempfile::TempDir,
    ids: Vec<(String, String)>,
    probe_backpressure: bool,
    agents: Vec<(String, String)>,
    allocations: Vec<(String, String)>,
}
impl Fixture {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
            ids: vec![],
            probe_backpressure: false,
            agents: vec![],
            allocations: vec![],
        }
    }
    fn runtime(&self) -> std::path::PathBuf {
        self.root.path().join("runtime")
    }
    fn rpc(&self, request: rode_session::Request) -> anyhow::Result<rode_session::Response> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rode-sessiond"))
            .arg("request")
            .env("RODE_SESSION_DIR", self.runtime())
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
    fn create(&mut self, start: Start, argv: Vec<String>, python: &str, persistent: bool) -> Info {
        self.create_target(start, argv, python, persistent, None)
    }
    fn create_target(
        &mut self,
        start: Start,
        argv: Vec<String>,
        python: &str,
        persistent: bool,
        target: Option<rode::slurm::Target>,
    ) -> Info {
        let plan = sandbox::Plan {
            root: self.root.path().to_string_lossy().into(),
            ..Default::default()
        };
        let spec = Spec {
            sources: BTreeMap::new(),
            id: rode_session::new_id().unwrap(),
            name: "Runtime test".into(),
            root: plan.root.clone(),
            policy: sessions::fingerprint(&plan),
            mode: plan.label().into(),
            document: self.root.path().join("demo.ipynb").to_string_lossy().into(),
            argv,
            prefix: vec![],
            env: BTreeMap::from([(
                "PATH".into(),
                format!(
                    "{}:/usr/bin:/bin",
                    std::path::Path::new(python)
                        .parent()
                        .unwrap_or(std::path::Path::new("/usr/bin"))
                        .display()
                ),
            )]),
            python: python.into(),
            python_program: false,
            persistent,
            target,
            start,
        };
        self.ids.push((spec.id.clone(), spec.policy.clone()));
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
    fn attach(&self, info: &Info) -> Attachment {
        let plan = sandbox::Plan {
            root: self.root.path().to_string_lossy().into(),
            ..Default::default()
        };
        let mut argv = vec![
            "env".into(),
            format!("RODE_SESSION_DIR={}", self.runtime().display()),
            env!("CARGO_BIN_EXE_rode-sessiond").into(),
            "attach-runtime".into(),
            info.id.clone(),
            info.policy.clone(),
        ];
        if self.probe_backpressure {
            let relay = self.root.path().join("backpressure_relay.py");
            fs::write(&relay, include_str!("fixtures/backpressure_relay.py")).unwrap();
            argv.splice(
                0..0,
                [
                    "python3".into(),
                    relay.to_string_lossy().into(),
                    self.root
                        .path()
                        .join("view-backpressured")
                        .to_string_lossy()
                        .into(),
                ],
            );
        }
        let session = process::Session::start(
            process::Launch {
                argv,
                plan,
                remote: None,
                python: "off".into(),
                python_program: false,
                native_debug: false,
                line_limit: rode_runtime_core::service::ATTACHMENT_LINE_LIMIT,
            },
            Arc::new(|| {}),
        )
        .unwrap();
        Attachment {
            session,
            incoming: Default::default(),
            cells: Default::default(),
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for (id, policy) in &self.agents {
            let _ = self.rpc(rode_session::Request::EndAgent {
                id: id.clone(),
                policy: policy.clone(),
            });
        }
        for (id, policy) in &self.ids {
            let _ = self.rpc(rode_session::Request::EndRuntime {
                id: id.clone(),
                policy: policy.clone(),
            });
        }
        for (id, policy) in &self.allocations {
            let _ = self.rpc(rode_session::Request::End {
                id: id.clone(),
                policy: policy.clone(),
            });
        }
        let until = Instant::now() + Duration::from_secs(9);
        while Instant::now() < until {
            let runtimes_ended = self.infos().is_empty();
            let allocations_ended = self.allocations.is_empty()
                || matches!(self.rpc(rode_session::Request::List),
                    Ok(rode_session::Response::Sessions(infos)) if infos.is_empty());
            if runtimes_ended && allocations_ended {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.rpc(rode_session::Request::Shutdown);
    }
}
struct Attachment {
    session: process::Session,
    incoming: std::cell::RefCell<rode_runtime_core::json_stream::Incoming>,
    cells: std::cell::RefCell<BTreeMap<String, rode_runtime_core::service::Cell>>,
}
impl std::ops::Deref for Attachment {
    type Target = process::Session;
    fn deref(&self) -> &Self::Target {
        &self.session
    }
}
impl Attachment {
    // Independently reconstruct logical cells for the end-to-end assertions.
    // Protocol tests separately inspect the actual incremental packets.
    fn update(&self, value: serde_json::Value) -> Option<Update> {
        use rode_runtime_core::service::OutputEdit;
        let update: Update = self.incoming.borrow_mut().message(value).unwrap()?;
        if let Update::State(state) = &update {
            self.incoming
                .borrow_mut()
                .output_limit(state.output_budget, state.output_retained_bytes)
                .unwrap();
        }
        match update {
            Update::Cell(cell) => {
                self.cells
                    .borrow_mut()
                    .insert(cell.run.cell.clone(), cell.clone());
                Some(Update::Cell(cell))
            }
            Update::CellDelta(delta) => {
                let mut cells = self.cells.borrow_mut();
                let cell = cells
                    .get_mut(&delta.run.cell)
                    .expect("Delta without initial replay");
                if delta.reset {
                    cell.outputs.clear();
                }
                for edit in delta.edits {
                    match edit {
                        OutputEdit::Append { output } => cell.outputs.push(output),
                        OutputEdit::Replace { index, output } => cell.outputs[index] = output,
                        OutputEdit::Text { index, text } => {
                            if let serde_json::Value::String(old) = &mut std::sync::Arc::make_mut(
                                &mut cell.outputs[index].value,
                            )["text"]
                            {
                                old.push_str(&text);
                            }
                        }
                    }
                }
                cell.count = delta.count;
                cell.done = delta.done;
                cell.revision = delta.revision;
                Some(Update::Cell(cell.clone()))
            }
            update => Some(update),
        }
    }
}
fn action(session: &process::Session, command: Action) -> String {
    let id = rode_session::new_id().unwrap();
    session
        .send(
            &serde_json::to_value(Envelope {
                id: id.clone(),
                command,
            })
            .unwrap(),
        )
        .unwrap();
    id
}
#[track_caller]
fn wait(session: &Attachment, mut check: impl FnMut(&Update) -> bool) -> Update {
    let until = Instant::now() + Duration::from_secs(35);
    let mut last = String::new();
    loop {
        while let Some(event) = session.poll() {
            match event {
                process::Event::Message(value) => {
                    let Some(update) = session.update(value) else {
                        continue;
                    };
                    if let Update::State(state) = &update {
                        last = format!(
                            "{}; alive={}; error={}; model={:?}",
                            state.info.status, state.info.alive, state.error, state.inference
                        );
                    }
                    if check(&update) {
                        return update;
                    }
                    if let Update::Error(error) = update {
                        panic!("{error}");
                    }
                }
                process::Event::Stderr(text) => eprintln!("Runtime attachment: {text}"),
                process::Event::Error(error) => panic!("{error}"),
                process::Event::Exited(code) => panic!("Unexpected view exit {code:?}"),
                _ => {}
            }
        }
        assert!(Instant::now() < until, "Runtime update timed out: {last}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[track_caller]
fn until(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !check() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Re-execute with a private deployable helper; Cargo's unstripped image can
/// exceed the compute deployment bound. Never modify the shared Cargo artifact.
fn model_helper_fixture(test: &str) -> bool {
    if std::env::var("RODE_MODEL_RUNTIME_CHILD").as_deref() == Ok(test) {
        return false;
    }
    let helper_dir = tempfile::tempdir().unwrap();
    let helper = helper_dir.path().join("rode-sessiond");
    native_peer::copy_deployable(
        std::path::Path::new(env!("CARGO_BIN_EXE_rode-sessiond")),
        &helper,
    )
    .unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture"])
        .env("RODE_MODEL_RUNTIME_CHILD", test)
        .env("RODE_SESSION_HELPER", &helper)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

#[test]
fn managed_models_stream_through_native_relays_and_follow_agent_ownership() {
    use std::os::unix::fs::PermissionsExt;
    if model_helper_fixture(
        "managed_models_stream_through_native_relays_and_follow_agent_ownership",
    ) {
        return;
    }
    use rode_runtime_core::inference::{Backend, Thinking, Vllm};
    for (backend, slurm, thinking) in [
        (Backend::Colibri, false, Thinking::Default),
        (Backend::Colibri, true, Thinking::Default),
        (Backend::Colibri, false, Thinking::On),
        (Backend::Colibri, true, Thinking::On),
        (Backend::Colibri, false, Thinking::Off),
        (Backend::Colibri, true, Thinking::Off),
        (Backend::Vllm, false, Thinking::Default),
        (Backend::Vllm, true, Thinking::Default),
        (Backend::Ollama, false, Thinking::Default),
        (Backend::Ollama, true, Thinking::Default),
    ] {
        let mut fixture = Fixture::new();
        let root = fixture.root.path().to_str().unwrap().to_string();
        let model = fixture.root.path().join("model");
        fs::create_dir(&model).unwrap();
        fs::write(
            model.join("delay-ready"),
            "wait for explicit acknowledgement",
        )
        .unwrap();
        let executable = fixture.root.path().join("model-peer");
        fs::write(&executable, include_str!("fixtures/model_server.py")).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let plan = sandbox::Plan {
            root: root.clone(),
            native_helper: Some(std::env::var("RODE_SESSION_HELPER").unwrap()),
            ..Default::default()
        };
        let target = if slurm {
            let tools = fixture.root.path().join("tools");
            fs::create_dir(&tools).unwrap();
            for name in ["squeue", "srun"] {
                let path = tools.join(name);
                fs::write(&path, include_str!("fixtures/slurm.py")).unwrap();
                fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            fs::create_dir(fixture.root.path().join("slurm-state")).unwrap();
            fs::write(
                fixture.root.path().join("slurm-state/job.json"),
                r#"{"id":"4242","state":"RUNNING","name":"model-job"}"#,
            )
            .unwrap();
            Some(rode::slurm::Target {
                id: "4242".into(),
                name: "model-job".into(),
                queue: tools.join("squeue").to_string_lossy().into(),
                runner: tools.join("srun").to_string_lossy().into(),
            })
        } else {
            None
        };
        let argv = match &target {
            Some(target) => target.inference_argv(&plan, "off").unwrap(),
            None => vec![
                env!("CARGO_BIN_EXE_rode-sessiond").into(),
                "--inference-worker".into(),
            ],
        };
        let model_id = format!("fixture-{}", backend.label().to_lowercase());
        let profile = rode_runtime_core::inference::Profile {
            backend,
            vllm: Vllm {
                tool_parser: "hermes".into(),
                tensor_parallel: if slurm { 2 } else { 1 },
                ..Default::default()
            },
            executable: executable.to_string_lossy().into(),
            model: if backend == Backend::Ollama {
                "fixture:latest".into()
            } else {
                model.to_string_lossy().into()
            },
            ollama_models: model.to_string_lossy().into(),
            model_id: model_id.clone(),
            gpu: slurm,
            colibri_thinking: thinking,
            ..Default::default()
        };
        let info = fixture.create_target(
            Start::Inference {
                scope: Some(rode_runtime_core::inference::ProfileScope::Host),
                profile: profile.clone(),
            },
            argv,
            "off",
            false,
            target.clone(),
        );
        let view = fixture.attach(&info);
        assert_eq!(
            info.profile_scope,
            Some(rode_runtime_core::inference::ProfileScope::Host)
        );
        wait(
            &view,
            |update| matches!(update, Update::State(state) if state.inference.as_ref().is_some_and(|v| v.logs.contains("loading"))),
        );
        assert!(
            fixture
                .infos()
                .iter()
                .find(|i| i.id == info.id)
                .unwrap()
                .busy
        );
        fs::write(model.join("model-ready"), "ready").unwrap();
        wait(
            &view,
            |update| matches!(update, Update::State(state) if state.info.status == "Ready" && !state.info.busy),
        );
        let token = action(&view, Action::Persistence { persistent: true });
        wait(
            &view,
            |u| matches!(u, Update::State(s) if s.info.persistent && s.acknowledgements.contains(&token)),
        );
        drop(view);
        until(|| {
            fixture
                .infos()
                .iter()
                .any(|i| i.id == info.id && !i.attached)
        });
        let view = fixture.attach(&info);
        let Update::State(state) = wait(
            &view,
            |u| matches!(u, Update::State(s) if s.info.status == "Ready"),
        ) else {
            panic!()
        };
        assert_eq!(state.info.profile_scope, info.profile_scope);
        assert_eq!(
            state
                .inference
                .as_ref()
                .and_then(|view| view.profile.as_ref()),
            Some(&profile),
            "Reattachment lost the server's captured launch settings"
        );
        let token = action(&view, Action::Persistence { persistent: false });
        wait(
            &view,
            |u| matches!(u, Update::State(s) if !s.info.persistent && s.acknowledgements.contains(&token)),
        );
        let worker: serde_json::Value =
            serde_json::from_slice(&fs::read(model.join("worker.json")).unwrap()).unwrap();
        assert_eq!(worker["gpu"], if slurm { "auto" } else { "none" });
        if slurm {
            assert_eq!(worker["job"], "4242");
            assert_eq!(worker["visible"], "0,1");
        }
        if backend == Backend::Vllm {
            assert_eq!(worker["backend"], "vllm");
            assert_eq!(worker["args"]["tool_call_parser"], "hermes");
            assert_eq!(
                worker["args"]["tensor_parallel_size"],
                if slurm { 2 } else { 1 }
            );
        }
        let id = rode_session::new_id().unwrap();
        let agent = rode_agent_core::service::Spec {
            id: id.clone(),
            name: "Model consumer".into(),
            policy: info.policy.clone(),
            mode: info.mode.clone(),
            config: rode_agent_core::Config {
                provider: rode_agent_core::Provider::ClaudeLocal,
                claude_program: executable.to_string_lossy().into(),
                model_server: info.id.clone(),
                ..Default::default()
            },
            plan: rode_agent_core::Plan {
                root: root.clone(),
                active: false,
                project_read_only: false,
                prefix: vec![],
            },
            file_tool_plan: None,
            executable: executable.to_string_lossy().into(),
            env: BTreeMap::from([("PATH".into(), "/usr/bin:/bin".into())]),
            python: "off".into(),
            persistent: rode_agent_core::service::Persistence::On,
            text: Some("Use managed model".into()),
            attachments: vec![],
        };
        let mut codex_agent = agent.clone();
        codex_agent.id = rode_session::new_id().unwrap();
        codex_agent.config.provider = rode_agent_core::Provider::Local;
        codex_agent.config.codex = executable.to_string_lossy().into();
        codex_agent.config.local_url = "unused invalid manual endpoint".into();
        let mut denied = agent.clone();
        denied.policy = "wrong-policy".into();
        assert!(
            fixture
                .rpc(rode_session::Request::CreateAgent {
                    spec: Box::new(denied)
                })
                .is_err()
        );
        let mut wrong_root = agent.clone();
        wrong_root.plan.root.push_str("/unrelated");
        assert!(
            fixture
                .rpc(rode_session::Request::CreateAgent {
                    spec: Box::new(wrong_root)
                })
                .is_err()
        );
        fixture.agents.push((id.clone(), info.policy.clone()));
        fixture
            .rpc(rode_session::Request::CreateAgent {
                spec: Box::new(agent),
            })
            .unwrap();
        until(|| fixture.root.path().join("model-agent-used.json").exists());
        let used: serde_json::Value = serde_json::from_slice(
            &fs::read(fixture.root.path().join("model-agent-used.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(used["model"], model_id, "{used}");
        assert_eq!(used["context"], "32768");
        assert_eq!(used["auth_token_present"], backend != Backend::Colibri);
        assert_eq!(
            used["gateway_owner"],
            serde_json::json!(backend.label().to_lowercase())
        );
        let received: serde_json::Value =
            serde_json::from_slice(&fs::read(model.join("request.json")).unwrap()).unwrap();
        assert_eq!(
            received["body"]["thinking"],
            match thinking {
                Thinking::Default => serde_json::json!({"type":"adaptive", "display":"omitted"}),
                Thinking::On => serde_json::json!({"type":"enabled"}),
                Thinking::Off => serde_json::json!({"type":"disabled"}),
            }
        );
        assert_eq!(used["permission_mode"], "default");
        let codex_id = codex_agent.id.clone();
        fixture.agents.push((codex_id.clone(), info.policy.clone()));
        fixture
            .rpc(rode_session::Request::CreateAgent {
                spec: Box::new(codex_agent),
            })
            .unwrap();
        until(|| fixture.root.path().join("codex-model-used.json").exists());
        let codex_used: serde_json::Value = serde_json::from_slice(
            &fs::read(fixture.root.path().join("codex-model-used.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(codex_used["model"], model_id);
        assert_eq!(codex_used["context"], 32768);

        drop(view);
        until(|| {
            fixture
                .infos()
                .iter()
                .any(|i| i.id == info.id && !i.attached)
        });
        assert!(
            fixture
                .infos()
                .iter()
                .find(|i| i.id == info.id)
                .unwrap()
                .alive,
            "The agent must retain its model independently of desktop attachment"
        );
        fixture
            .rpc(rode_session::Request::EndAgent {
                id,
                policy: info.policy.clone(),
            })
            .unwrap();
        assert!(
            fixture.infos().iter().any(|i| i.id == info.id && i.alive),
            "Codex must retain its model after Claude ends"
        );
        fixture
            .rpc(rode_session::Request::EndAgent {
                id: codex_id,
                policy: info.policy.clone(),
            })
            .unwrap();
        until(|| fixture.infos().iter().all(|i| i.id != info.id || !i.alive));
        assert!(
            !std::path::Path::new(&format!("/proc/{}", worker["pid"])).exists(),
            "Model subprocess survived its final owner"
        );
        let pid = worker["child_pid"].as_u64().unwrap();
        until(|| !std::path::Path::new(&format!("/proc/{pid}")).exists());
    }
    // Startup errors and cancellation while loading must reap the owned process,
    // without waiting for health readiness or touching the allocation itself.
    for invalid_model in [true, false] {
        let mut fixture = Fixture::new();
        let model = fixture.root.path().join("model");
        if !invalid_model {
            fs::create_dir(&model).unwrap();
            fs::write(model.join("delay-ready"), "wait").unwrap();
        }
        let executable = fixture.root.path().join("model-peer");
        fs::write(&executable, include_str!("fixtures/model_server.py")).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let info = fixture.create(
            Start::Inference {
                scope: Some(rode_runtime_core::inference::ProfileScope::Host),
                profile: rode_runtime_core::inference::Profile {
                    executable: executable.to_string_lossy().into(),
                    model: model.to_string_lossy().into(),
                    ..Default::default()
                },
            },
            vec![
                env!("CARGO_BIN_EXE_rode-sessiond").into(),
                "--inference-worker".into(),
            ],
            "off",
            false,
        );
        let view = fixture.attach(&info);
        if invalid_model {
            wait(
                &view,
                |u| matches!(u, Update::State(s) if !s.info.alive && s.error.contains("Model folder is unavailable")),
            );
        } else {
            wait(
                &view,
                |u| matches!(u, Update::State(s) if s.inference.as_ref().is_some_and(|v| v.logs.contains("loading"))),
            );
            fixture
                .rpc(rode_session::Request::EndRuntime {
                    id: info.id.clone(),
                    policy: info.policy.clone(),
                })
                .unwrap();
            until(|| fixture.infos().iter().all(|i| i.id != info.id));
            let worker: serde_json::Value =
                serde_json::from_slice(&fs::read(model.join("worker.json")).unwrap()).unwrap();
            assert!(!std::path::Path::new(&format!("/proc/{}", worker["pid"])).exists());
        }
    }
}

#[test]
fn installed_codex_executes_tools_through_the_managed_responses_adapter() {
    use std::os::unix::fs::PermissionsExt;
    let Ok(program) = std::env::var("RODE_TEST_CODEX") else {
        capabilities::skip(
            "codex",
            "Set RODE_TEST_CODEX for managed Responses tool execution with the real CLI",
        );
        return;
    };
    let mut fixture = Fixture::new();
    let root = fixture.root.path();
    let model = root.join("model");
    fs::create_dir(&model).unwrap();
    fs::write(model.join("real-codex"), "1").unwrap();
    let home = root.join("codex-home");
    fs::create_dir(&home).unwrap();
    fs::write(home.join("config.toml"), "[features]\ncode_mode = true\n").unwrap();
    let executable = root.join("model-peer");
    fs::write(&executable, include_str!("fixtures/model_server.py")).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let root = root.to_string_lossy().into_owned();
    let info = fixture.create(
        Start::Inference {
            scope: None,
            profile: rode_runtime_core::inference::Profile {
                executable: executable.to_string_lossy().into(),
                model: model.to_string_lossy().into(),
                gpu: false,
                ..Default::default()
            },
        },
        vec![
            env!("CARGO_BIN_EXE_rode-sessiond").into(),
            "--inference-worker".into(),
        ],
        "off",
        false,
    );
    let view = fixture.attach(&info);
    wait(
        &view,
        |u| matches!(u, Update::State(s) if s.info.status == "Ready"),
    );
    let id = rode_session::new_id().unwrap();
    fixture.agents.push((id.clone(), info.policy.clone()));
    fixture
        .rpc(rode_session::Request::CreateAgent {
            spec: Box::new(rode_agent_core::service::Spec {
                id: id.clone(),
                name: "Real local Codex".into(),
                policy: info.policy.clone(),
                mode: info.mode.clone(),
                config: rode_agent_core::Config {
                    provider: rode_agent_core::Provider::Local,
                    model_server: info.id.clone(),
                    codex: program.clone(),
                    access: rode_agent_core::Access::Full,
                    approval: rode_agent_core::Approval::Never,
                    ..Default::default()
                },
                plan: rode_agent_core::Plan {
                    root: root.clone(),
                    ..Default::default()
                },
                file_tool_plan: None,
                executable: program,
                env: BTreeMap::from([
                    ("PATH".into(), "/usr/bin:/bin".into()),
                    ("CODEX_HOME".into(), home.to_string_lossy().into()),
                    ("HOME".into(), root.clone()),
                ]),
                python: "off".into(),
                persistent: rode_agent_core::service::Persistence::On,
                text: Some("Write the requested fixture file, then finish.".into()),
                attachments: vec![],
            }),
        })
        .unwrap();
    let until = Instant::now() + Duration::from_secs(30);
    let file = std::path::Path::new(&root).join("rode-tool-result.txt");
    while !matches!(fs::read_to_string(&file).as_deref(), Ok("RODE_TOOL_OK")) {
        assert!(
            Instant::now() < until,
            "Real Codex did not execute the managed tool; latest backend request: {}",
            fs::read_to_string(model.join("codex-request.json")).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    until_result(&model);

    fn until_result(model: &std::path::Path) {
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            let request = fs::read(model.join("codex-request.json"))
                .ok()
                .and_then(|v| serde_json::from_slice::<serde_json::Value>(&v).ok());
            if request.is_some_and(|v| {
                v["body"]["messages"]
                    .as_array()
                    .is_some_and(|messages| messages.iter().any(|m| m["role"] == "tool"))
            }) {
                return;
            }
            assert!(
                Instant::now() < until,
                "Codex did not return its tool result to the managed model"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

#[test]
fn unavailable_models_fail_cleanly_on_project_and_compute_hosts_without_starting_an_agent() {
    use std::os::unix::fs::PermissionsExt;
    if model_helper_fixture(
        "unavailable_models_fail_cleanly_on_project_and_compute_hosts_without_starting_an_agent",
    ) {
        return;
    }
    use rode_runtime_core::inference::{Backend, Vllm};
    for (backend, slurm) in [
        (Backend::Colibri, false),
        (Backend::Colibri, true),
        (Backend::Vllm, false),
        (Backend::Vllm, true),
        (Backend::Ollama, false),
        (Backend::Ollama, true),
    ] {
        for failure in [
            "missing-name",
            "missing-path",
            "permissions",
            "interpreter",
            "installation",
            "gpu-fallback",
        ] {
            if failure == "gpu-fallback" && backend != Backend::Colibri {
                continue;
            }
            let mut fixture = Fixture::new();
            let root = fixture.root.path().to_str().unwrap().to_string();
            let model = fixture.root.path().join("model");
            fs::create_dir(&model).unwrap();
            let executable = fixture.root.path().join("model-not-installed");
            if failure == "gpu-fallback" {
                fs::write(model.join("no-gpu"), "GPU initialization failed").unwrap();
                fs::write(&executable, include_str!("fixtures/model_server.py")).unwrap();
                fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
            }
            if ["permissions", "interpreter", "installation"].contains(&failure) {
                let code = if failure == "interpreter" {
                    "#!/rode-nonexistent-python\n"
                } else {
                    "#!/bin/sh\nprintf 'ModuleNotFoundError: model_fixture_dependency\n' >&2\nexit 1\n"
                };
                fs::write(&executable, code).unwrap();
                fs::set_permissions(
                    &executable,
                    fs::Permissions::from_mode(if failure == "permissions" {
                        0o600
                    } else {
                        0o700
                    }),
                )
                .unwrap();
            }
            let plan = sandbox::Plan {
                root: root.clone(),
                native_helper: Some(std::env::var("RODE_SESSION_HELPER").unwrap()),
                ..Default::default()
            };
            let target = if slurm {
                let tools = fixture.root.path().join("tools");
                fs::create_dir(&tools).unwrap();
                for name in ["squeue", "srun"] {
                    let path = tools.join(name);
                    fs::write(&path, include_str!("fixtures/slurm.py")).unwrap();
                    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
                }
                fs::create_dir(fixture.root.path().join("slurm-state")).unwrap();
                fs::write(
                    fixture.root.path().join("slurm-state/job.json"),
                    r#"{"id":"4242","state":"RUNNING","name":"missing-colibri"}"#,
                )
                .unwrap();
                Some(rode::slurm::Target {
                    id: "4242".into(),
                    name: "missing-colibri".into(),
                    queue: tools.join("squeue").to_string_lossy().into(),
                    runner: tools.join("srun").to_string_lossy().into(),
                })
            } else {
                None
            };
            let argv = match &target {
                Some(target) => target.inference_argv(&plan, "off").unwrap(),
                None => vec![
                    env!("CARGO_BIN_EXE_rode-sessiond").into(),
                    "--inference-worker".into(),
                ],
            };
            let info = fixture.create_target(
                Start::Inference {
                    scope: Some(rode_runtime_core::inference::ProfileScope::Host),
                    profile: rode_runtime_core::inference::Profile {
                        backend,
                        vllm: Vllm {
                            tool_parser: "hermes".into(),
                            ..Default::default()
                        },
                        executable: if failure == "missing-name" {
                            "rode-model-absence-fixture-c12a7f".into()
                        } else {
                            executable.to_string_lossy().into()
                        },
                        model: if backend == Backend::Ollama {
                            "fixture:latest".into()
                        } else {
                            model.to_string_lossy().into()
                        },
                        ollama_models: model.to_string_lossy().into(),
                        ..Default::default()
                    },
                },
                argv,
                "off",
                true,
                target.clone(),
            );
            let view = fixture.attach(&info);
            let Update::State(state) = wait(
                &view,
                |u| matches!(u, Update::State(s) if !s.info.alive && !s.error.is_empty()),
            ) else {
                panic!()
            };
            assert_eq!(state.info.status, "Failed", "{failure}: {}", state.error);
            assert!(!state.info.busy, "{failure}");
            let captured = state
                .inference
                .as_ref()
                .and_then(|view| view.profile.as_ref())
                .expect("Failed server lost its launch settings");
            assert_eq!(captured.backend, backend);
            assert_eq!(
                captured.executable,
                if failure == "missing-name" {
                    "rode-model-absence-fixture-c12a7f".into()
                } else {
                    executable.to_string_lossy().into_owned()
                },
            );
            let expected = match failure {
                "permissions" => "Check executable permissions".into(),
                "installation" => format!("{} failed before becoming ready", backend.label()),
                "gpu-fallback" => "could not use a GPU and fell back to CPU".into(),
                _ => format!(
                    "Install {} there or select its full executable path",
                    backend.label()
                ),
            };
            assert!(
                state.error.contains(&expected),
                "{failure}: {}",
                state.error
            );
            if failure == "installation" {
                assert!(
                    state
                        .inference
                        .as_ref()
                        .unwrap()
                        .logs
                        .contains("ModuleNotFoundError: model_fixture_dependency"),
                    "Startup diagnostics were lost"
                );
            }
            if failure == "gpu-fallback" {
                assert!(
                    state
                        .inference
                        .as_ref()
                        .unwrap()
                        .logs
                        .contains("[qtier] no visible CUDA devices -> CPU path")
                );
                let worker: serde_json::Value =
                    serde_json::from_slice(&fs::read(model.join("worker.json")).unwrap()).unwrap();
                assert_eq!(
                    worker["job"],
                    if slurm {
                        serde_json::json!("4242")
                    } else {
                        serde_json::Value::Null
                    }
                );
                for pid in [&worker["pid"], &worker["child_pid"]] {
                    until(|| !std::path::Path::new(&format!("/proc/{pid}")).exists());
                }
            }
            // Selecting a failed managed server must fail before an ACP process
            // is launched, rather than silently using the default cloud provider.
            let marker = fixture.root.path().join("unexpected-agent-start");
            let adapter = fixture.root.path().join("unexpected-adapter");
            fs::write(
                &adapter,
                "#!/bin/sh\ntouch unexpected-agent-start\nexit 1\n",
            )
            .unwrap();
            fs::set_permissions(&adapter, fs::Permissions::from_mode(0o700)).unwrap();
            let denied = fixture
                .rpc(rode_session::Request::CreateAgent {
                    spec: Box::new(rode_agent_core::service::Spec {
                        id: rode_session::new_id().unwrap(),
                        name: "Must not start".into(),
                        policy: info.policy.clone(),
                        mode: info.mode.clone(),
                        config: rode_agent_core::Config {
                            provider: rode_agent_core::Provider::ClaudeLocal,
                            claude_program: adapter.to_string_lossy().into(),
                            model_server: info.id.clone(),
                            ..Default::default()
                        },
                        plan: rode_agent_core::Plan {
                            root,
                            active: false,
                            project_read_only: false,
                            prefix: vec![],
                        },
                        file_tool_plan: None,
                        executable: adapter.to_string_lossy().into(),
                        env: BTreeMap::new(),
                        python: "off".into(),
                        persistent: rode_agent_core::service::Persistence::Off,
                        text: Some("Do not send".into()),
                        attachments: vec![],
                    }),
                })
                .unwrap_err();
            assert!(
                denied.to_string().contains("Model server is not ready"),
                "{denied:#}"
            );
            assert!(!marker.exists());
            fixture
                .rpc(rode_session::Request::EndRuntime {
                    id: info.id.clone(),
                    policy: info.policy,
                })
                .unwrap();
            until(|| fixture.infos().iter().all(|i| i.id != info.id));
            if slurm {
                assert!(
                    fixture.root.path().join("slurm-state/job.json").exists(),
                    "Failed inference cancelled its allocation"
                );
            }
        }
    }
}

#[test]
fn allocations_follow_live_kernels_instead_of_retained_output_or_persistence() {
    use rode_session::{Request, Response};
    use std::os::unix::fs::PermissionsExt;

    for keep in [false, true] {
        let mut fixture = Fixture::new();
        let allocation_project = fixture.root.path().join("allocation-project");
        fs::create_dir(&allocation_project).unwrap();
        let plan = sandbox::Plan {
            root: allocation_project.to_string_lossy().into(),
            ..Default::default()
        };
        let tools = fixture.root.path().join("tools");
        fs::create_dir(&tools).unwrap();
        for name in ["salloc", "srun"] {
            let path = tools.join(name);
            fs::write(&path, include_str!("fixtures/slurm.py")).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let id = rode_session::new_id().unwrap();
        let launch = rode::slurm::Allocation {
            allocator: tools.join("salloc").to_string_lossy().into(),
            ..Default::default()
        }
        .reserve(&id)
        .unwrap();
        fixture
            .allocations
            .push((id.clone(), sessions::fingerprint(&plan)));
        let Response::Session(owner) = fixture
            .rpc(Request::Create {
                id,
                name: "Shared notebook allocation".into(),
                root: plan.root.clone(),
                policy: sessions::fingerprint(&plan),
                mode: plan.label().into(),
                argv: launch.argv,
                initial_input: String::new(),
                env: BTreeMap::from([("PATH".into(), "/usr/bin:/bin".into())]),
                // Hold the reservation until consumer startup is acknowledged.
                persistent: true,
                allocation: Some(launch.job_name.clone()),
                execution_target: None,
            })
            .unwrap()
        else {
            panic!()
        };
        let state = fixture.root.path().join("slurm-state");
        until(|| state.join("job.json").exists());
        fs::write(state.join("grant"), "").unwrap();
        until(|| state.join("command.pid").exists());
        let target = rode::slurm::Target {
            id: "4242".into(),
            name: launch.job_name,
            runner: tools.join("srun").to_string_lossy().into(),
            queue: "squeue".into(),
        };
        let mut consumers = vec![];
        for persistent in [false, true] {
            // A minimal protocol peer exercises host ownership without requiring
            // Jupyter. The simulated scheduler still runs and revokes each step.
            let info = fixture.create_target(
                Start::Notebook {
                    name: "python3".into(),
                },
                vec![
                    target.runner.clone(),
                    "--jobid=4242".into(),
                    "--overlap".into(),
                    "--export=ALL".into(),
                    "--nodes=1".into(),
                    "--ntasks=1".into(),
                    "python3".into(),
                    "-u".into(),
                    "-c".into(),
                    include_str!("fixtures/notebook_bridge.py").into(),
                ],
                "python3",
                persistent,
                Some(target.clone()),
            );
            let view = fixture.attach(&info);
            wait(
                &view,
                |u| matches!(u, Update::State(s) if !s.language.is_null()),
            );
            consumers.push((info, view));
        }
        let set_keep = |keep| {
            fixture
                .rpc(Request::SetPersistence {
                    id: owner.id.clone(),
                    policy: owner.policy.clone(),
                    persistent: keep,
                })
                .unwrap();
        };
        let owner_alive = || {
            let Response::Sessions(infos) = fixture.rpc(Request::List).unwrap() else {
                panic!()
            };
            infos
                .iter()
                .any(|info| info.id == owner.id && info.alive && info.clients == 0)
        };
        set_keep(keep);
        for (info, mut view) in consumers {
            // Both foreground and persistent kernels retain their allocation.
            // The persistent one also survives its controlling desktop leaving.
            if info.persistent {
                drop(view);
                until(|| {
                    fixture
                        .infos()
                        .iter()
                        .any(|i| i.id == info.id && !i.attached)
                });
                view = fixture.attach(&info);
            }
            set_keep(keep);
            let token = action(
                &view,
                Action::Persistence {
                    persistent: info.persistent,
                },
            );
            wait(
                &view,
                |u| matches!(u, Update::State(s) if s.info.alive && s.acknowledgements.contains(&token)),
            );
            assert!(
                owner_alive(),
                "A live kernel lost its allocation (keep={keep})"
            );
            assert!(state.join("job.json").exists());
            action(&view, Action::Stop);
            wait(&view, |u| matches!(u, Update::State(s) if !s.info.alive));
            drop(view);
        }
        until(|| {
            let infos = fixture.infos();
            infos.len() == 1 && infos.iter().all(|i| !i.alive)
        });
        assert_eq!(
            fixture.infos().len(),
            1,
            "Completed persistent output should remain available"
        );
        if keep {
            assert!(
                owner_alive(),
                "Keep after disconnect must retain an unused allocation"
            );
            set_keep(false);
        }
        // Completed output must not pin the reservation. Cleanup is acknowledged
        // by the scheduler and by removal of the native owner's registry entry.
        until(|| state.join("ended").exists() && !state.join("job.json").exists());
        until(|| !owner_alive());
    }
}

#[test]
fn missing_notebook_dependencies_report_the_interpreter_and_install_command() {
    let mut fixture = Fixture::new();
    let python = "/usr/bin/python3";
    let info = fixture.create(
        Start::Notebook {
            name: "python3".into(),
        },
        vec![
            python.into(),
            "-S".into(), // Exclude installed site packages, even on hosts with Jupyter.
            "-u".into(),
            "-c".into(),
            include_str!("../crates/rode-host-core/src/notebook_kernel.py").into(),
        ],
        python,
        false,
    );
    let session = fixture.attach(&info);
    let Update::State(state) = wait(
        &session,
        |update| matches!(update, Update::State(state) if !state.info.alive && !state.error.is_empty()),
    ) else {
        panic!()
    };
    assert!(
        state.error.contains("Notebook dependencies are missing"),
        "{}",
        state.error
    );
    assert!(state.error.contains(python), "{}", state.error);
    assert!(
        state.error.contains("uv pip install --python"),
        "{}",
        state.error
    );
    assert!(
        state.error.contains("jupyter_client ipykernel"),
        "{}",
        state.error
    );
    assert!(!state.error.contains("connection ended"), "{}", state.error);
    assert_eq!(state.execution, "Project host");
    assert!(!state.info.busy);
}

/// Publish a test completion signal only after its payload is written and closed.
/// The kernel runs asynchronously after detachment, so existence alone must be safe.
fn publish_python_marker(path: &std::path::Path, value: &str) -> String {
    let pending = path.with_extension("pending");
    format!(
        "__import__('pathlib').Path({0:?}).write_text({value})\n__import__('os').replace({0:?}, {1:?})",
        pending.to_string_lossy(),
        path.to_string_lossy()
    )
}

#[test]
fn real_kernel_queue_variables_and_outputs_survive_detach_and_exclusive_reattachment() {
    let Ok(python) = std::env::var("RODE_TEST_JUPYTER") else {
        capabilities::skip(
            "jupyter",
            "Set RODE_TEST_JUPYTER for real persistent notebook coverage",
        );
        return;
    };
    let mut fixture = Fixture::new();
    let info = fixture.create(
        Start::Notebook {
            name: "python3".into(),
        },
        vec![
            python.clone(),
            "-u".into(),
            "-c".into(),
            include_str!("../crates/rode-host-core/src/notebook_kernel.py").into(),
        ],
        &python,
        true,
    );
    let session = fixture.attach(&info);
    wait(
        &session,
        |u| matches!(u,Update::State(s)if!s.language.is_null()),
    );
    let marker = fixture.root.path().join("done");
    let started = fixture.root.path().join("started");
    let (mut release, gate) = gate::python(fixture.root.path(), "queue-release");
    let runs = vec![
        rode_runtime_core::notebook::Run {
            uid: 1,
            cell: "first".into(),
            version: 0,
            code: format!(
                "counter=41\n{}\n{gate}\nprint(counter)",
                publish_python_marker(&started, "'ready'")
            ),
        },
        rode_runtime_core::notebook::Run {
            uid: 2,
            cell: "second".into(),
            version: 0,
            code: format!(
                "counter+=1\nprint(counter)\n{}",
                publish_python_marker(&marker, "str(counter)")
            ),
        },
    ];
    let token = action(
        &session,
        Action::Run {
            output_budget: (4 * 1024 * 1024).try_into().unwrap(),
            runs: runs.clone(),
        },
    );
    wait(
        &session,
        |u| matches!(u,Update::State(s)if s.acknowledgements.contains(&token)),
    );
    until(|| started.exists());
    drop(session);
    until(|| !fixture.infos()[0].attached);
    assert!(!marker.exists(), "Queued work escaped its release gate");
    release.write_all(b"!").unwrap();
    until(|| marker.exists());
    assert_eq!(fs::read_to_string(&marker).unwrap(), "42");
    until(|| !fixture.infos()[0].attached);
    let mut wrong = info.clone();
    wrong.policy = "0".repeat(64);
    let error = fixture
        .rpc(rode_session::Request::AttachRuntime {
            id: wrong.id,
            policy: wrong.policy,
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains("original project"), "{error}");
    let session = fixture.attach(&info);
    let result = wait(
        &session,
        |u| matches!(u,Update::Cell(c)if c.run.cell=="second"&&c.done.is_some()),
    );
    let Update::Cell(cell) = result else { panic!() };
    assert_eq!(cell.run.code, runs[1].code);
    assert!(cell.outputs.iter().any(|o| o.value["text"] == "42\n"));
    let duplicate = fixture.attach(&info);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut denied = false;
    while !denied {
        while let Some(event) = duplicate.poll() {
            if matches!(event, process::Event::Exited(_) | process::Event::Error(_)) {
                denied = true;
            }
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(duplicate);
    let pid_file = fixture.root.path().join("kernel.pid");
    let token = action(
        &session,
        Action::Run {
            output_budget: Default::default(),
            runs: vec![rode_runtime_core::notebook::Run {
                uid: 3,
                cell: "third".into(),
                version: 0,
                code: format!(
                    "import os\ncounter+=1\nprint(counter)\nopen({:?},'w').write(str(os.getpid()))",
                    pid_file.to_string_lossy()
                ),
            }],
        },
    );
    wait(
        &session,
        |u| matches!(u,Update::State(s)if s.acknowledgements.contains(&token)),
    );
    let result = wait(
        &session,
        |u| matches!(u,Update::Cell(c)if c.run.cell=="third"&&c.done.is_some()),
    );
    let Update::Cell(cell) = result else { panic!() };
    assert!(cell.outputs.iter().any(|o| o.value["text"] == "43\n"));

    // An atomic Run All can exceed the ordinary 4 MiB service-request limit.
    // Its acknowledgement and discovery state must not repeat all that source.
    let marker = fixture.root.path().join("large-queue-done");
    let padding = "x".repeat(116 * 1024);
    let (mut release, gate) = gate::python(fixture.root.path(), "large-queue-release");
    let runs: Vec<_> = (0..40)
        .map(|index| rode_runtime_core::notebook::Run {
            uid: 100 + index,
            cell: format!("large-{index}"),
            version: 0,
            code: format!(
                "#{padding}\n{}counter+=1\n{}",
                if index == 0 {
                    format!("{gate}\n")
                } else {
                    String::new()
                },
                if index == 39 {
                    format!(
                        "print(counter)\n{}",
                        publish_python_marker(&marker, "str(counter)")
                    )
                } else {
                    String::new()
                }
            ),
        })
        .collect();
    assert!(serde_json::to_vec(&runs).unwrap().len() > 4 * 1024 * 1024);
    let token = action(
        &session,
        Action::Run {
            output_budget: Default::default(),
            runs,
        },
    );
    let update = wait(
        &session,
        |u| matches!(u,Update::State(s)if s.acknowledgements.contains(&token)),
    );
    assert!(serde_json::to_vec(&update).unwrap().len() < 32 * 1024);
    drop(session);
    until(|| !fixture.infos()[0].attached);
    assert!(!marker.exists(), "Large queue escaped its release gate");
    release.write_all(b"!").unwrap();
    until(|| marker.exists());
    assert_eq!(fs::read_to_string(marker).unwrap(), "83");
    until(|| !fixture.infos()[0].attached);
    let session = fixture.attach(&info);
    let result = wait(
        &session,
        |u| matches!(u,Update::Cell(c)if c.run.cell=="large-39"&&c.done.is_some()),
    );
    let Update::Cell(cell) = result else { panic!() };
    assert!(cell.outputs.iter().any(|o| o.value["text"] == "83\n"));
    let token = action(&session, Action::Persistence { persistent: false });
    wait(
        &session,
        |u| matches!(u,Update::State(s)if!s.info.persistent&&s.acknowledgements.contains(&token)),
    );
    drop(session);
    until(|| fixture.infos().is_empty());
    let pid = fs::read_to_string(pid_file).unwrap();
    assert!(
        !std::path::Path::new(&format!("/proc/{pid}")).exists(),
        "Runtime removal was acknowledged before its kernel exited"
    );
}

#[test]
fn debugger_pause_stack_variables_and_terminal_survive_detach_with_epoch_guards() {
    let mut fixture = Fixture::new();
    let root = fixture.root.path();
    let file = root.join("main.py");
    fs::write(&file, "answer=42\n").unwrap();
    let adapter = root.join("adapter.py");
    fs::write(&adapter, include_str!("fixtures/debug_adapter.py")).unwrap();
    let mut settings = debugger::Settings::default();
    settings.config.backend = debugger::Backend::Custom;
    settings.config.adapter = "python3".into();
    settings.config.adapter_arguments = vec![adapter.to_string_lossy().into()];
    let start = debugger::Start {
        root: root.to_string_lossy().into(),
        file: file.to_string_lossy().into(),
        python: "python3".into(),
        config: settings.config.clone(),
    };
    let info = fixture.create(
        Start::Debugger {
            launch: Box::new(start),
            settings: Box::new(settings),
        },
        vec![
            env!("CARGO_BIN_EXE_rode-sessiond").into(),
            "--debug-helper".into(),
        ],
        "/usr/bin/python3",
        true,
    );
    let session = fixture.attach(&info);
    wait(
        &session,
        |u| matches!(u,Update::State(s)if s.debugger.as_ref().is_some_and(|d|d.phase==debugger::protocol::Phase::Paused&&!d.variables.is_empty())),
    );
    drop(session);
    until(|| !fixture.infos()[0].attached);
    let session = fixture.attach(&info);
    let state = wait(
        &session,
        |u| matches!(u,Update::State(s)if s.debugger.as_ref().is_some_and(|d|d.phase==debugger::protocol::Phase::Paused&&!d.variables.is_empty())),
    );
    let Update::State(state) = state else {
        panic!()
    };
    let view = state.debugger.unwrap();
    assert!(!view.frames.is_empty());
    assert!(!view.scopes.is_empty());
    let wrong = action(
        &session,
        Action::Debug {
            epoch: view.epoch.wrapping_sub(1),
            operation: Box::new(DebugAction::Evaluate {
                expression: "answer".into(),
            }),
        },
    );
    let rejected = wait(
        &session,
        |u| matches!(u,Update::State(s)if s.acknowledgements.contains(&wrong)),
    );
    let Update::State(rejected) = rejected else {
        panic!()
    };
    assert!(
        rejected.error.contains("stop changed"),
        "{}",
        rejected.error
    );
    let token = action(
        &session,
        Action::Debug {
            epoch: view.epoch,
            operation: Box::new(DebugAction::Control {
                command: "next".into(),
            }),
        },
    );
    let changed = wait(
        &session,
        |u| matches!(u,Update::State(s)if s.acknowledgements.contains(&token)&&s.debugger.as_ref().is_some_and(|d|d.phase==debugger::protocol::Phase::Paused&&d.epoch>view.epoch)),
    );
    let Update::State(changed) = changed else {
        panic!()
    };
    assert!(changed.debugger.unwrap().epoch > view.epoch);
    fixture
        .rpc(rode_session::Request::EndRuntime {
            id: info.id,
            policy: info.policy,
        })
        .unwrap();
    until(|| fixture.infos().is_empty());
    drop(session);
}

#[test]
fn slow_debugger_views_keep_their_terminal_and_controls_during_output_bursts() {
    for detach_after_stall in [false, true] {
        let mut fixture = Fixture::new();
        fixture.probe_backpressure = true;
        let root = fixture.root.path();
        let file = root.join("main.py");
        fs::write(&file, "answer=42\n").unwrap();
        let adapter = root.join("adapter.py");
        fs::write(&adapter, include_str!("fixtures/debug_adapter.py")).unwrap();
        let mut settings = debugger::Settings::default();
        settings.config.backend = debugger::Backend::Custom;
        settings.config.adapter = "python3".into();
        settings.config.adapter_arguments = vec![adapter.to_string_lossy().into()];
        settings.config.extra = serde_json::json!({"flood": true, "outputGate": "release-output"});
        let start = debugger::Start {
            root: root.to_string_lossy().into(),
            file: file.to_string_lossy().into(),
            python: "python3".into(),
            config: settings.config.clone(),
        };
        let info = fixture.create(
            Start::Debugger {
                launch: Box::new(start),
                settings: Box::new(settings),
            },
            vec![
                env!("CARGO_BIN_EXE_rode-sessiond").into(),
                "--debug-helper".into(),
            ],
            "/usr/bin/python3",
            true,
        );
        let session = fixture.attach(&info);
        let mut terminal = None;
        let mut epoch = None;
        wait(&session, |update| {
            if let Update::Terminal(debugger::Event::Terminal { id, .. }) = update {
                terminal = Some(*id);
            }
            if let Update::State(state) = update
                && let Some(view) = &state.debugger
                && view.phase == debugger::protocol::Phase::Paused
            {
                epoch = Some(view.epoch);
            }
            terminal.is_some() && epoch.is_some()
        });
        let epoch = epoch.unwrap();
        fs::write(fixture.root.path().join("release-output"), "go").unwrap();
        // Do not drain the view until its actual bounded transport blocks.
        until(|| fixture.root.path().join("view-backpressured").exists());
        let session = if detach_after_stall {
            drop(session);
            until(|| fixture.infos().iter().all(|runtime| !runtime.attached));
            // Detaching must release backpressure; a persistent target keeps running
            // with only its bounded screen retained, even without a reader.
            until(|| fixture.root.path().join("output-ready").exists());
            fixture.attach(&info)
        } else {
            session
        };
        let token = action(
            &session,
            Action::Debug {
                epoch,
                operation: Box::new(DebugAction::Control {
                    command: "next".into(),
                }),
            },
        );
        let mut stepped = false;
        let mut output = String::new();
        wait(&session, |update| {
            stepped |= matches!(update, Update::State(s) if s.acknowledgements.contains(&token) && s.debugger.as_ref().is_some_and(|d| d.phase == debugger::protocol::Phase::Paused && d.epoch > epoch));
            if let Update::Terminal(debugger::Event::Data { data, .. }) = update {
                output.push_str(&String::from_utf8_lossy(&STANDARD.decode(data).unwrap()));
            }
            stepped && output.contains("Name:")
        });
        assert!(fixture.root.path().join("output-ready").exists());
        if !detach_after_stall {
            assert_eq!(output.matches("output burst").count(), 250000);
        }
        action(
            &session,
            Action::Debug {
                epoch,
                operation: Box::new(DebugAction::Terminal {
                    command: debugger::Command::Input {
                        id: terminal.unwrap(),
                        data: STANDARD.encode(b"RODE\n"),
                    },
                }),
            },
        );
        wait(&session, |update| {
            matches!(
                update,
                Update::Terminal(debugger::Event::TerminalExited { .. })
            )
        });
        assert_eq!(
            fs::read_to_string(fixture.root.path().join("input-result")).unwrap(),
            "RODE"
        );
        assert!(
            fixture
                .infos()
                .iter()
                .any(|runtime| runtime.id == info.id && runtime.attached && runtime.alive)
        );
    }
}

#[test]
fn display_update_overflow_preserves_outputs_and_keeps_kernel_reusable() {
    const SEEDS: usize = 160;
    let mut fixture = Fixture::new();
    let bridge = r#"
import sys, json

def emit(kind, **values):
    print(json.dumps(dict(kind=kind, **values)), flush=True)

for line in sys.stdin:
    message = json.loads(line)
    if message['cmd'] == 'start':
        emit('ready', python='/usr/bin/python3', language_info={'name':'python'}, host='fixture')
    elif message['cmd'] == 'execute':
        update = message['code'] == 'update'
        emit('output', id=message['id'],
             output={'output_type':'display_data', 'data':{'text/plain':'x'*(512*1024 if update else 1)}, 'metadata':{}},
             display_id='shared', update=update)
        emit('done', id=message['id'], status='ok')
    elif message['cmd'] == 'shutdown':
        break
"#;
    let info = fixture.create(
        Start::Notebook {
            name: "python3".into(),
        },
        vec!["python3".into(), "-u".into(), "-c".into(), bridge.into()],
        "/usr/bin/python3",
        true,
    );
    let session = fixture.attach(&info);
    wait(
        &session,
        |u| matches!(u, Update::State(s) if !s.language.is_null()),
    );
    let runs = (0..SEEDS)
        .map(|uid| rode_runtime_core::notebook::Run {
            uid: uid as u64,
            cell: format!("cell-{uid}"),
            version: 0,
            code: format!("seed-{uid}"),
        })
        .collect();
    let token = action(
        &session,
        Action::Run {
            output_budget: 64.try_into().unwrap(),
            runs,
        },
    );
    wait(
        &session,
        |u| matches!(u, Update::State(s) if !s.info.busy && s.acknowledgements.contains(&token)),
    );
    action(
        &session,
        Action::Run {
            output_budget: 64.try_into().unwrap(),
            runs: vec![rode_runtime_core::notebook::Run {
                uid: 200,
                cell: "update".into(),
                version: 0,
                code: "update".into(),
            }],
        },
    );
    wait(
        &session,
        |u| matches!(u, Update::State(s) if s.info.alive && !s.info.busy && s.error.contains("64 MiB")),
    );
    drop(session);
    until(|| !fixture.infos()[0].attached);
    let session = fixture.attach(&info);
    let mut replayed = BTreeMap::new();
    wait(&session, |update| {
        if let Update::Cell(cell) = update
            && cell.run.cell.starts_with("cell-")
        {
            replayed.insert(cell.run.cell.clone(), cell.clone());
        }
        replayed.len() == SEEDS
    });
    assert_eq!(replayed.len(), SEEDS);
    for cell in replayed.values() {
        assert_eq!(cell.outputs.len(), 1);
        assert_eq!(cell.outputs[0].value["data"]["text/plain"], "x");
        assert_eq!(cell.done.as_deref(), Some("ok"));
    }
    assert!(
        serde_json::to_vec(&replayed).unwrap().len()
            < rode_runtime_core::notebook::outputs::MemoryBudget::default().bytes()
    );
    action(
        &session,
        Action::Run {
            output_budget: 64.try_into().unwrap(),
            runs: vec![rode_runtime_core::notebook::Run {
                uid: 201,
                cell: "probe".into(),
                version: 0,
                code: "reuse".into(),
            }],
        },
    );
    wait(
        &session,
        |update| matches!(update, Update::Cell(cell) if cell.run.cell == "probe" && cell.done.as_deref() == Some("ok")),
    );
    assert!(fixture.infos()[0].alive);
}

#[test]
fn ollama_checks_installed_models_and_cancels_loading_without_leaving_runners() {
    use std::os::unix::fs::PermissionsExt;
    if model_helper_fixture(
        "ollama_checks_installed_models_and_cancels_loading_without_leaving_runners",
    ) {
        return;
    }
    for (case, expected) in [
        ("missing-model", "is unavailable"),
        ("no-tools", "tool-calling support"),
        ("wrong-context", "fixes num_ctx"),
        ("wrong-processor", "does not match"),
        ("delay-load", ""),
    ] {
        let mut fixture = Fixture::new();
        let model = fixture.root.path().join("model");
        fs::create_dir(&model).unwrap();
        fs::write(model.join(case), "fixture condition").unwrap();
        let program = fixture.root.path().join("model-peer");
        fs::write(&program, include_str!("fixtures/model_server.py")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let info = fixture.create_target(
            Start::Inference {
                scope: Some(rode_runtime_core::inference::ProfileScope::Host),
                profile: rode_runtime_core::inference::Profile {
                    backend: rode_runtime_core::inference::Backend::Ollama,
                    executable: program.to_string_lossy().into(),
                    model: if case == "missing-model" {
                        "missing:latest"
                    } else {
                        "fixture:latest"
                    }
                    .into(),
                    ollama_models: model.to_string_lossy().into(),
                    gpu: false,
                    ..Default::default()
                },
            },
            vec![
                env!("CARGO_BIN_EXE_rode-sessiond").into(),
                "--inference-worker".into(),
            ],
            "off",
            false,
            None,
        );
        let view = fixture.attach(&info);
        if case == "delay-load" {
            until(|| model.join("load.json").exists());
            fixture
                .rpc(rode_session::Request::EndRuntime {
                    id: info.id.clone(),
                    policy: info.policy.clone(),
                })
                .unwrap();
        } else {
            let Update::State(state) = wait(
                &view,
                |update| matches!(update, Update::State(state) if state.info.status == "Failed"),
            ) else {
                panic!()
            };
            assert!(state.error.contains(expected), "{case}: {}", state.error);
        }
        let worker: serde_json::Value =
            serde_json::from_slice(&fs::read(model.join("worker.json")).unwrap()).unwrap();
        for pid in [
            worker["pid"].as_u64().unwrap(),
            worker["child_pid"].as_u64().unwrap(),
        ] {
            until(|| !std::path::Path::new(&format!("/proc/{pid}")).exists());
        }
        assert!(
            model.join(case).exists(),
            "Stopping Ollama changed its model store"
        );
    }
}
