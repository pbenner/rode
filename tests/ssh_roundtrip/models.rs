//! Managed inference crosses the SSH and scheduler boundaries without exposing an endpoint.
use super::*;
use rode::slurm::TargetExt as _;
use rode_runtime_core::{
    inference::{Backend as Engine, Profile as Model, Thinking},
    service::{Spec, Start},
};
use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt, sync::Arc};

fn agent_request(
    plan: &rode::sandbox::Plan,
    remote: &Remote,
    request: rode_session::Request,
) -> anyhow::Result<rode::sessions::Reply> {
    rode::sessions::on_host(
        plan,
        Some(remote),
        rode::sessions::Operation::Agents {
            mise: plan.environment.mise,
            request: Box::new(request),
        },
    )
}

struct Owned {
    plan: rode::sandbox::Plan,
    remote: Remote,
    agent: Option<String>,
    runtime: Option<rode_runtime_core::service::Info>,
}
impl Drop for Owned {
    fn drop(&mut self) {
        if let Some(id) = self.agent.take() {
            let _ = agent_request(
                &self.plan,
                &self.remote,
                rode_session::Request::EndAgent {
                    id,
                    policy: rode::sessions::fingerprint(&self.plan),
                },
            );
        }
        if let Some(info) = self.runtime.take() {
            let _ = rode::runtime::end(&self.plan, Some(&self.remote), &info);
        }
        self.remote.cleanup();
    }
}

#[test]
#[ignore = "requires the isolated sshd started by scripts/test-ssh.sh"]
fn managed_model_streams_over_both_ssh_backends_and_proxyjump() {
    let config = std::env::var("RODE_TEST_SSH_CONFIG").expect("Use scripts/test-ssh.sh");
    for backend in [rode::ssh::Backend::Russh, rode::ssh::Backend::OpenSsh] {
        for (jump, engine) in [
            ("", Engine::Colibri),
            ("rode-jump", Engine::Colibri),
            ("", Engine::Vllm),
            ("rode-jump", Engine::Vllm),
            ("", Engine::Ollama),
            ("rode-jump", Engine::Ollama),
        ] {
            let base = tempfile::tempdir().unwrap();
            let root = base.path();
            let model = root.join("model");
            fs::create_dir(&model).unwrap();
            let tools = root.join("tools");
            fs::create_dir(&tools).unwrap();
            for (name, source) in [
                ("srun", include_str!("../fixtures/slurm.py")),
                ("squeue", include_str!("../fixtures/slurm.py")),
                ("model-peer", include_str!("../fixtures/model_server.py")),
            ] {
                let file = tools.join(name);
                fs::write(&file, source).unwrap();
                fs::set_permissions(file, fs::Permissions::from_mode(0o700)).unwrap();
            }
            fs::create_dir(root.join("slurm-state")).unwrap();
            fs::write(
                root.join("slurm-state/job.json"),
                r#"{"id":"4242","state":"RUNNING","name":"model-job"}"#,
            )
            .unwrap();
            let remote = Remote::new(Profile {
                backend,
                host: "rode-test".into(),
                config: config.clone(),
                jump: jump.into(),
                ..Default::default()
            })
            .unwrap();
            let login = Terminal::remote(&eframe::egui::Context::default(), &remote).unwrap();
            let until = Instant::now() + Duration::from_secs(15);
            while !remote.connected() {
                assert!(
                    login.is_alive() && Instant::now() < until,
                    "{}",
                    login.contents()
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            let plan = remote
                .request(&Request::Prepare {
                    path: root.to_string_lossy().into(),
                    sandbox: Default::default(),
                })
                .unwrap()
                .project
                .unwrap();
            let mut owned = Owned {
                plan: plan.clone(),
                remote: remote.clone(),
                agent: None,
                runtime: None,
            };
            let target = rode::slurm::Target {
                id: "4242".into(),
                name: "model-job".into(),
                queue: tools.join("squeue").to_string_lossy().into(),
                runner: tools.join("srun").to_string_lossy().into(),
            };
            let program = tools.join("model-peer").to_string_lossy().into_owned();
            let model_id = format!("ssh-{}", engine.label().to_lowercase());
            let thinking = if engine != Engine::Colibri {
                Thinking::Default
            } else if jump.is_empty() {
                Thinking::On
            } else {
                Thinking::Off
            };
            let mut client = rode::runtime::Client::start(
                plan.clone(),
                Some(remote.clone()),
                Spec {
                    sources: Default::default(),
                    id: rode_session::new_id().unwrap(),
                    name: format!("SSH {}", engine.label()),
                    root: plan.root.clone(),
                    policy: String::new(),
                    mode: String::new(),
                    document: String::new(),
                    argv: target.inference_argv(&plan, "off").unwrap(),
                    prefix: vec![],
                    env: BTreeMap::new(),
                    python: "off".into(),
                    python_program: false,
                    persistent: false,
                    target: Some(target),
                    start: Start::Inference {
                        scope: Some(rode_runtime_core::inference::ProfileScope::Host),
                        profile: Model {
                            backend: engine,
                            colibri_thinking: thinking,
                            executable: program.clone(),
                            model: if engine == Engine::Ollama {
                                "fixture:latest".into()
                            } else {
                                model.to_string_lossy().into()
                            },
                            ollama_models: model.to_string_lossy().into(),
                            model_id: model_id.clone(),
                            vllm: rode_runtime_core::inference::Vllm {
                                tool_parser: "hermes".into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        },
                    },
                },
                Arc::new(|| {}),
            )
            .unwrap();
            let until = Instant::now() + Duration::from_secs(30);
            loop {
                client.poll();
                if let Some(info) = &client.info {
                    owned.runtime = Some(info.clone());
                }
                assert!(client.error.is_none(), "{:?}", client.error);
                if client
                    .state
                    .as_ref()
                    .is_some_and(|s| s.info.status == "Ready")
                {
                    break;
                }
                assert!(
                    Instant::now() < until,
                    "{:?}",
                    client.state.as_ref().map(|s| (&s.info.status, &s.error))
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(
                client.info.as_ref().unwrap().profile_scope,
                Some(rode_runtime_core::inference::ProfileScope::Host)
            );
            let worker: serde_json::Value =
                serde_json::from_slice(&fs::read(model.join("worker.json")).unwrap()).unwrap();
            assert_eq!(worker["job"], "4242");
            assert_eq!(worker["visible"], "0,1");
            let agent_id = rode_session::new_id().unwrap();
            owned.agent = Some(agent_id.clone());
            let reply = agent_request(
                &plan,
                &remote,
                rode_session::Request::CreateAgent {
                    spec: Box::new(rode_agent_core::service::Spec {
                        id: agent_id,
                        name: "SSH model consumer".into(),
                        policy: rode::sessions::fingerprint(&plan),
                        mode: plan.label().into(),
                        config: rode_agent_core::Config {
                            provider: rode_agent_core::Provider::Claude,
                            claude_program: program.clone(),
                            model_server: client.info.as_ref().unwrap().id.clone(),
                            ..Default::default()
                        },
                        plan: rode_agent_core::Plan {
                            root: plan.root.clone(),
                            active: false,
                            project_read_only: false,
                            prefix: vec![],
                        },
                        file_tool_plan: None,
                        executable: program,
                        env: BTreeMap::new(),
                        python: "off".into(),
                        persistent: rode_agent_core::service::Persistence::On,
                        text: Some("Use compute inference".into()),
                        attachments: vec![],
                    }),
                },
            )
            .unwrap();
            assert!(
                matches!(reply.response, rode_session::Response::Agent(_)),
                "{:?}",
                reply.response
            );
            let used = root.join("model-agent-used.json");
            let until = Instant::now() + Duration::from_secs(15);
            while !used.exists() {
                assert!(
                    Instant::now() < until,
                    "SSH agent did not receive the model stream"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            let used: serde_json::Value = serde_json::from_slice(&fs::read(used).unwrap()).unwrap();
            assert_eq!(used["model"], model_id, "{used}");
            if engine == Engine::Colibri {
                let request: serde_json::Value =
                    serde_json::from_slice(&fs::read(model.join("request.json")).unwrap()).unwrap();
                assert_eq!(
                    request["body"]["thinking"]["type"],
                    if thinking == Thinking::On {
                        "enabled"
                    } else {
                        "disabled"
                    }
                );
                assert_eq!(used["gateway_owner"], "colibri");
            }
            // Explicit stop is synchronous through the native host and reaps compute.
            rode::runtime::end(&plan, Some(&remote), client.info.as_ref().unwrap()).unwrap();
            owned.runtime = None;
            assert!(root.join("slurm-state/job.json").exists());
            assert!(!std::path::Path::new(&format!("/proc/{}", worker["pid"])).exists());
            drop(client);
            drop(owned);
            drop(login);
        }
    }
}
