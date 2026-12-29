//! Codex/ACP protocol, cancellation, sandbox scope and owned subprocess cleanup using
//! deterministic peers.

#[path = "support/agent.rs"]
mod agent_peer;
#[path = "support/native.rs"]
mod native_peer;

use rode::{
    agent::{
        Access, Approval, Config, Launch, Personality, Provider,
        protocol::{Chat, Role},
    },
    sandbox,
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project ' 🦀");
    fs::create_dir(&root).unwrap();
    fs::write(temp.path().join("private.txt"), "not part of the project").unwrap();
    let program = root.join("agent.py");
    fs::write(&program, include_str!("fixtures/agent.py")).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    (temp, root, program)
}
fn launch(root: &Path, program: &Path, provider: Provider, isolated: bool) -> Launch {
    let plan = native_peer::prepare(
        root.to_str().unwrap(),
        &sandbox::Options {
            enabled: isolated,
            ..Default::default()
        },
    )
    .unwrap();
    Launch {
        config: agent_peer::config(provider, program),
        plan,
        remote: None,
        python: "auto".into(),
    }
}
#[track_caller]
fn wait(chat: &mut Chat, check: impl Fn(&Chat) -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        chat.poll();
        if check(chat) {
            return;
        }
        assert!(
            Instant::now() < until,
            "{}: {}",
            chat.status,
            chat.messages
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[track_caller]
fn submit(chat: &mut Chat, launch: Launch, text: &str) {
    let provider = launch.config.provider;
    chat.submit(launch, text.into(), Arc::new(|| {}))
        .unwrap_or_else(|error| panic!("{provider:?} fixture submission: {error:#}"));
}
fn log(root: &Path) -> Vec<Value> {
    fs::read_to_string(root.join("agent-rpc.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn skill_discovery_uses_the_captured_host_policy_without_login_or_a_conversation() {
    for isolated in [false, true] {
        let (_temp, root, program) = fixture();
        fs::write(
            root.join("history-fixture.json"),
            r#"{"auth_mode":null,"requires_auth":true}"#,
        )
        .unwrap();
        fs::write(root.join("skills-catalog.json"), r#"[{"name":"speckit-clarify","description":"Resolve questions","scope":"repo","enabled":true}]"#).unwrap();
        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        let wake = Arc::new(move || {
            let _ = wake_tx.send(());
        });
        let mut catalog = rode::agent::controls::discover_skills(
            launch(&root, &program, Provider::Codex, isolated),
            wake.clone(),
        );
        let finish = |catalog: &mut rode::agent::controls::Catalog| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while catalog.busy() {
                catalog.poll();
                if catalog.busy() {
                    wake_rx
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .expect("Skill discovery produced no feedback");
                }
            }
        };
        finish(&mut catalog);
        assert!(catalog.error.is_none(), "{:?}", catalog.error);
        assert_eq!(catalog.skills.entries[0].invocation, "$speckit-clarify");
        fs::write(
            root.join("skills-catalog.json"),
            r#"[{"name":"new-skill","enabled":true}]"#,
        )
        .unwrap();
        catalog.refresh(wake);
        assert_eq!(catalog.skills.entries[0].invocation, "$speckit-clarify");
        finish(&mut catalog);
        assert!(catalog.error.is_none(), "{:?}", catalog.error);
        assert_eq!(catalog.skills.entries[0].invocation, "$new-skill");
        for request in log(&root) {
            assert!(
                matches!(
                    request["method"].as_str(),
                    Some("initialize" | "initialized" | "skills/list")
                ),
                "Discovery started work: {request}"
            );
            if request["method"] == "skills/list" {
                assert_eq!(request["params"]["cwds"], json!([root]));
                assert_eq!(request["params"]["forceReload"], true);
            }
        }
    }
}

#[test]
fn codex_personalities_configure_native_instructions_when_a_chat_opens() {
    for provider in [Provider::Codex, Provider::Local] {
        for selected in Personality::ALL {
            let (_temp, root, program) = fixture();
            fs::write(
                root.join("history-fixture.json"),
                json!({"developer_instructions":"Keep the user's existing Codex rules"})
                    .to_string(),
            )
            .unwrap();
            let mut launch = launch(&root, &program, provider, false);
            launch.config.local_model = "fixture-local".into();
            launch.config.personality = selected;
            let mut chat = Chat::default();
            submit(&mut chat, launch.clone(), "first");
            wait(&mut chat, |chat| chat.completed == 1);
            let calls = log(&root);
            let started = calls
                .iter()
                .find(|call| call["method"] == "thread/start")
                .unwrap();
            if selected == Personality::Default {
                assert!(started["params"].get("developerInstructions").is_none());
            } else {
                let instructions = started["params"]["developerInstructions"].as_str().unwrap();
                assert!(instructions.starts_with("Keep the user's existing Codex rules\n\n"));
                assert!(instructions.contains(&format!("name=\"{}\"", selected.id())));
            }
            assert!(started["params"].get("personality").is_none());
            launch.config.personality = if selected == Personality::Default {
                Personality::Panne
            } else {
                Personality::Default
            };
            submit(&mut chat, launch.clone(), "second");
            wait(&mut chat, |chat| chat.completed == 2);
            let calls = log(&root);
            assert_eq!(
                calls
                    .iter()
                    .filter(|call| call["method"] == "initialize")
                    .count(),
                1
            );
            assert!(
                calls
                    .iter()
                    .filter(|call| call["method"] == "turn/start")
                    .all(|call| call["params"].get("additionalContext").is_none())
            );
            chat.disconnect();
            let mut next = Chat::default();
            submit(&mut next, launch.clone(), "new chat");
            wait(&mut next, |chat| chat.completed == 1);
            let calls = log(&root);
            let started = calls
                .iter()
                .rev()
                .find(|call| call["method"] == "thread/start")
                .unwrap();
            if launch.config.personality == Personality::Default {
                assert!(started["params"].get("developerInstructions").is_none());
            } else {
                assert!(
                    started["params"]["developerInstructions"]
                        .as_str()
                        .unwrap()
                        .contains("name=\"panne\"")
                );
            }
        }
    }
}

#[test]
fn codex_personality_configuration_errors_do_not_submit_an_unconfigured_turn() {
    let (_temp, root, program) = fixture();
    fs::write(
        root.join("history-fixture.json"),
        json!({"config_read_error":true}).to_string(),
    )
    .unwrap();
    let mut launch = launch(&root, &program, Provider::Codex, false);
    launch.config.personality = Personality::JacksonLamb;
    let mut chat = Chat::default();
    submit(&mut chat, launch, "Keep my task");
    wait(&mut chat, |chat| !chat.busy);
    assert!(
        !log(&root)
            .iter()
            .any(|call| matches!(call["method"].as_str(), Some("thread/start" | "turn/start")))
    );
    assert!(
        chat.messages
            .iter()
            .any(|message| message.text.contains("Codex configuration unavailable"))
    );
    assert!(
        chat.messages
            .iter()
            .any(|message| message.role == Role::User && message.text == "Keep my task")
    );
}

#[test]
fn custom_acp_personalities_use_reply_context_without_restarting_or_changing_permissions() {
    for personality in Personality::ALL
        .into_iter()
        .filter(|style| *style != Personality::Default)
    {
        check_acp_personality(personality);
    }
}

fn check_acp_personality(personality: Personality) {
    fn style(call: &Value) -> &Value {
        &call["params"]["prompt"][1]["text"]
    }
    let provider = Provider::Acp;
    for isolated in [false, true] {
        let (_temp, root, program) = fixture();
        let mut launch = launch(&root, &program, provider, isolated);
        let argv = launch.config.argv().unwrap();
        let original = launch.config.clone();
        let mut chat = Chat::default();
        submit(&mut chat, launch.clone(), "first");
        wait(&mut chat, |c| c.completed == 1);
        let calls = log(&root);
        let first = calls
            .iter()
            .find(|v| v["method"] == "session/prompt")
            .unwrap();
        assert_eq!(
            first["params"]["prompt"].as_array().unwrap().len(),
            1,
            "Fresh Default is unmodified"
        );
        assert!(first["params"].get("additionalContext").is_none());

        launch.config.personality = personality;
        assert!(original.same_process(&launch.config));
        assert_eq!(launch.config.argv().unwrap(), argv);
        submit(&mut chat, launch.clone(), "approve");
        wait(&mut chat, |c| !c.prompts.is_empty());
        assert!(!root.join("approved.txt").exists());
        chat.answer(chat.prompts[0].choices[1].result.clone())
            .unwrap();
        wait(&mut chat, |c| c.completed == 2);
        assert!(!root.join("approved.txt").exists());
        let calls = log(&root);
        let styled = calls
            .iter()
            .rev()
            .find(|v| v["method"] == first["method"])
            .unwrap();
        assert_eq!(styled["params"]["prompt"][0]["text"], "approve");
        assert_eq!(styled["params"]["prompt"].as_array().unwrap().len(), 2);
        let hint = style(styled).as_str().unwrap();
        assert!(hint.contains(&format!("name=\"{}\"", personality.id())));
        assert!(!hint.contains("version="));
        if personality == Personality::JacksonLamb {
            assert!(hint.contains("not assumed knowledge"));
        }
        assert!(hint.contains("final answer"));
        assert!(hint.contains("presentation guidance only"));
        assert_eq!(styled["params"]["sessionId"], first["params"]["sessionId"]);
        assert!(
            styled["params"].get("personality").is_none(),
            "Preserve the backend's own configured tone for Default"
        );
        assert!(styled["params"].get("additionalContext").is_none());
        for (index, message) in ["continue", "one more follow-up"].iter().enumerate() {
            submit(&mut chat, launch.clone(), message);
            wait(&mut chat, |c| c.completed == 3 + index as u64);
            let calls = log(&root);
            let follow_up = calls
                .iter()
                .rev()
                .find(|v| v["method"] == first["method"])
                .unwrap();
            assert_eq!(follow_up["params"]["prompt"][0]["text"], *message);
            assert_eq!(follow_up["params"]["prompt"].as_array().unwrap().len(), 2);
            assert_eq!(style(follow_up), hint);
            assert_eq!(
                follow_up["params"]["sessionId"],
                styled["params"]["sessionId"]
            );
        }
        launch.config.personality = Personality::Default;
        submit(&mut chat, launch.clone(), "normal again");
        wait(&mut chat, |c| c.completed == 5);
        let calls = log(&root);
        let reset = calls
            .iter()
            .rev()
            .find(|v| v["method"] == first["method"])
            .unwrap();
        assert!(style(reset).as_str().unwrap().contains("name=\"default\""));
        assert_eq!(
            calls.iter().filter(|v| v["method"] == "initialize").count(),
            1
        );
        assert_eq!(
            chat.messages
                .iter()
                .filter(|m| m.role == Role::User)
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>(),
            [
                "first",
                "approve",
                "continue",
                "one more follow-up",
                "normal again"
            ]
        );
        chat.disconnect();
        submit(&mut chat, launch, "fresh");
        wait(&mut chat, |c| c.completed == 6);
        let calls = log(&root);
        let fresh = calls
            .iter()
            .rev()
            .find(|v| v["method"] == first["method"])
            .unwrap();
        assert_eq!(fresh["params"]["prompt"].as_array().unwrap().len(), 1);
        assert!(fresh["params"].get("additionalContext").is_none());
    }
}

#[test]
fn claude_personalities_use_session_local_native_output_styles() {
    for provider in [Provider::Claude, Provider::ClaudeLocal] {
        for selected in Personality::ALL {
            for isolated in [false, true] {
                let (_temp, root, program) = fixture();
                let mut launch = launch(&root, &program, provider, isolated);
                launch.config.personality = selected;
                let mut chat = Chat::default();
                submit(&mut chat, launch.clone(), "first");
                wait(&mut chat, |chat| chat.completed == 1);
                let calls = log(&root);
                let started = calls
                    .iter()
                    .find(|call| call["method"] == "session/new")
                    .unwrap();
                let options = &started["params"]["_meta"]["claudeCode"]["options"];
                assert_eq!(
                    options["settings"]["outputStyle"].as_str(),
                    selected.claude_style()
                );
                if selected != Personality::Default {
                    let plugin = Path::new(options["plugins"][0]["path"].as_str().unwrap());
                    let snapshot: Value =
                        serde_json::from_slice(&fs::read(root.join("claude-style.json")).unwrap())
                            .unwrap();
                    assert_eq!(snapshot["plugin"], plugin.to_string_lossy().as_ref());
                    assert_eq!(snapshot["coding"], true);
                } else {
                    assert!(options.get("plugins").is_none());
                }
                if provider == Provider::ClaudeLocal {
                    assert_eq!(options["settings"]["disableAutoMode"], "disable");
                }
                launch.config.personality = Personality::Panne;
                submit(&mut chat, launch, "follow-up");
                wait(&mut chat, |chat| chat.completed == 2);
                let calls = log(&root);
                assert_eq!(
                    calls
                        .iter()
                        .filter(|call| call["method"] == "initialize")
                        .count(),
                    1
                );
                for prompt in calls
                    .iter()
                    .filter(|call| call["method"] == "session/prompt")
                {
                    assert_eq!(prompt["params"]["prompt"].as_array().unwrap().len(), 1);
                }
                assert!(!root.join(".claude").exists());
                chat.disconnect();
            }
        }
    }
}

#[test]
fn claude_style_setup_errors_are_reported_without_forwarding_the_session() {
    let (_temp, root, adapter) = fixture();
    fs::write(&adapter, "#!/usr/bin/python3 -I\nimport pathlib,sys\nfor line in sys.stdin:\n    pathlib.Path('forwarded').write_text(line)\n").unwrap();
    let mut command = std::process::Command::new(native_peer::binary());
    command.args([
        rode_host_core::agent_styles::FLAG,
        adapter.to_str().unwrap(),
    ]);
    command.current_dir(&root);
    let request = json!({"id":1,"method":"session/new","params":{"_meta":{"claudeCode":{"options":{
        "settings":{"outputStyle":"rode-tones:Panne"},"plugins":false
    }}}}});
    let mut input = serde_json::to_vec(&request).unwrap();
    input.push(b'\n');
    let output = rode::project::run(command, input, Duration::from_secs(10)).unwrap();
    assert!(!output.success());
    assert!(
        output.stderr.contains("Claude plugins must be an array"),
        "{}",
        output.stderr
    );
    assert!(!root.join("forwarded").exists());
}

#[test]
fn installed_claude_uses_native_styles_without_inference_or_changing_saved_settings() {
    let Ok(adapter) = std::env::var("RODE_TEST_CLAUDE") else {
        native_peer::capabilities::skip(
            "claude",
            "Set RODE_TEST_CLAUDE to check native output styles without inference",
        );
        return;
    };
    let (_temp, root, wrapper) = fixture();
    let home = root.join("claude-home");
    fs::create_dir(&home).unwrap();
    let settings = home.join("settings.json");
    let saved = "{\"outputStyle\":\"Concise\"}\n";
    fs::write(&settings, saved).unwrap();
    fs::write(&wrapper, format!(
        "#!/bin/sh\nexport HOME={}\nexport CLAUDE_CONFIG_DIR={}\nexport ANTHROPIC_API_KEY=rode-no-inference-fixture\nexport ANTHROPIC_AUTH_TOKEN=''\nexport ANTHROPIC_BASE_URL=http://127.0.0.1:9\nexport CLAUDE_CODE_USE_BEDROCK=0 CLAUDE_CODE_USE_VERTEX=0 CLAUDE_CODE_USE_FOUNDRY=0\nexport CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1\nexec {} \"$@\"\n",
        rode::ssh::quote(home.to_str().unwrap()), rode::ssh::quote(home.to_str().unwrap()), rode::ssh::quote(&adapter)
    )).unwrap();
    for selected in Personality::ALL {
        let mut launch = launch(&root, &wrapper, Provider::Claude, false);
        launch.config.personality = selected;
        let mut chat = Chat::default();
        let (sent, received) = std::sync::mpsc::channel();
        chat.submit(
            launch,
            "/output-style".into(),
            Arc::new(move || {
                let _ = sent.send(());
            }),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while chat.busy {
            chat.poll();
            if chat.busy {
                received
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap_or_else(|_| {
                        panic!(
                            "No native Claude style response: {}: {:?}",
                            chat.status, chat.messages
                        )
                    });
            }
        }
        assert!(
            chat.last_turn_succeeded,
            "{}: {:?}",
            chat.status, chat.messages
        );
        let expected = format!(
            "Output style: {}",
            selected.claude_style().unwrap_or("Concise")
        );
        assert!(
            chat.messages
                .iter()
                .any(|message| message.text.contains(&expected)),
            "{:?}",
            chat.messages
        );
        assert_eq!(fs::read_to_string(&settings).unwrap(), saved);
        assert!(!root.join(".claude").exists());
        chat.disconnect();
    }
}

#[test]
fn both_protocols_stream_keep_context_and_relay_explicit_approvals() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let (_temp, root, program) = fixture();
        let launch = launch(&root, &program, provider, false);
        let mut chat = Chat::default();
        submit(&mut chat, launch.clone(), "first");
        wait(&mut chat, |c| c.completed == 1);
        submit(&mut chat, launch.clone(), "second");
        wait(&mut chat, |c| c.completed == 2);
        assert!(chat.last_turn_succeeded);
        assert!(
            chat.messages
                .iter()
                .any(|m| m.role == Role::Assistant && m.text.contains("second (turn 2)"))
        );
        assert_eq!(
            log(&root)
                .iter()
                .filter(|m| m["method"] == "initialize")
                .count(),
            1
        );
        submit(&mut chat, launch.clone(), "approve");
        wait(&mut chat, |c| !c.prompts.is_empty());
        assert!(!root.join("approved.txt").exists());
        let decline = chat.prompts[0].choices[1].result.clone();
        chat.answer(decline).unwrap();
        wait(&mut chat, |c| c.completed == 3);
        assert!(!root.join("approved.txt").exists());
        submit(&mut chat, launch, "approve");
        wait(&mut chat, |c| !c.prompts.is_empty());
        let allow = chat.prompts[0].choices[0].result.clone();
        chat.answer(allow).unwrap();
        wait(&mut chat, |c| c.completed == 4);
        assert!(root.join("approved.txt").exists());
    }
}

#[test]
fn codex_models_and_reasoning_load_without_starting_a_conversation() {
    for isolated in [false, true] {
        let (_temp, root, program) = fixture();
        let launch = launch(&root, &program, Provider::Codex, isolated);
        let mut catalog = rode::agent::controls::discover(launch.clone(), Arc::new(|| {}));
        let until = Instant::now() + Duration::from_secs(10);
        while catalog.busy() {
            catalog.poll();
            assert!(Instant::now() < until, "Model discovery timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(catalog.error.is_none(), "{:?}", catalog.error);
        assert_eq!(catalog.models.len(), 2);
        assert_eq!(catalog.models[1].value.id, "fixture-deep");
        assert_eq!(catalog.models[1].efforts[1].id, "high");
        let calls = log(&root);
        let methods: Vec<_> = calls
            .iter()
            .filter_map(|call| call["method"].as_str())
            .collect();
        assert_eq!(
            methods,
            [
                "initialize",
                "initialized",
                "account/read",
                "model/list",
                "model/list"
            ]
        );
        let mut config = launch.config.clone();
        config.model = "fixture-deep".into();
        config.reasoning_effort = "high".into();
        assert!(catalog.matches(&config));
        config.codex = "/different/agent".into();
        assert!(!catalog.matches(&config));
    }
}

#[test]
fn model_catalog_checks_sign_in_and_preserves_choices_after_sign_out() {
    use std::sync::mpsc;
    let (_temp, root, program) = fixture();
    let options = root.join("history-fixture.json");
    fs::write(&options, json!({"auth_mode":null}).to_string()).unwrap();
    let (tx, rx) = mpsc::channel();
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let _ = tx.send(());
    });
    let finish = |catalog: &mut rode::agent::controls::Catalog| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while catalog.busy() {
            catalog.poll();
            if catalog.busy() {
                rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("No progress from model discovery");
            }
        }
    };
    let mut catalog = rode::agent::controls::discover(
        launch(&root, &program, Provider::Codex, false),
        wake.clone(),
    );
    finish(&mut catalog);
    assert!(
        catalog
            .error
            .as_ref()
            .is_some_and(|error| error.contains("not signed in"))
    );
    assert!(!catalog.has_snapshot());
    assert_eq!(
        catalog.account_status(),
        rode::agent::account::Status::Required
    );
    assert!(catalog.models.is_empty());
    assert!(!log(&root).iter().any(|call| call["method"] == "model/list"));
    fs::write(&options, "{}").unwrap();
    catalog.refresh(wake.clone());
    finish(&mut catalog);
    assert!(catalog.error.is_none(), "{:?}", catalog.error);
    assert_eq!(catalog.models.len(), 2);
    assert_eq!(
        catalog.account_status(),
        rode::agent::account::Status::SignedIn
    );
    fs::write(&options, json!({"auth_mode":null}).to_string()).unwrap();
    catalog.refresh(wake.clone());
    finish(&mut catalog);
    assert!(
        catalog
            .error
            .as_ref()
            .is_some_and(|error| error.contains("not signed in"))
    );
    assert_eq!(
        catalog.models.len(),
        2,
        "Sign-out keeps the last successful choices"
    );
    assert_eq!(
        catalog.account_status(),
        rode::agent::account::Status::Required
    );
    for fallback in [
        json!({"auth_mode":null,"requires_auth":false}),
        json!({"account_read_supported":false}),
    ] {
        fs::write(&options, fallback.to_string()).unwrap();
        catalog.refresh(wake.clone());
        finish(&mut catalog);
        assert!(catalog.error.is_none(), "{:?}", catalog.error);
        assert_eq!(catalog.models.len(), 2);
        assert_eq!(
            catalog.account_status(),
            if fallback["account_read_supported"] == false {
                rode::agent::account::Status::Unknown
            } else {
                rode::agent::account::Status::NotRequired
            }
        );
    }
    assert!(log(&root).iter().all(|call| matches!(
        call["method"].as_str(),
        Some("initialize" | "initialized" | "account/read" | "model/list")
    )));
}

#[test]
fn acp_accounts_use_only_advertised_read_only_status_without_creating_sessions() {
    use rode::agent::account::Status;
    use std::sync::mpsc;
    for provider in [Provider::Claude, Provider::Acp] {
        let (_temp, root, program) = fixture();
        let (tx, rx) = mpsc::channel();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = tx.send(());
        });
        let mut catalog = None;
        for (options, expected, requested) in [
            (
                json!({"auth_state":"unauthenticated"}),
                Status::Required,
                true,
            ),
            (
                json!({"auth_state":"authenticated"}),
                Status::SignedIn,
                true,
            ),
            (
                json!({"auth_state":"not_required"}),
                Status::NotRequired,
                true,
            ),
            (json!({"auth_state":"unknown"}), Status::Unknown, true),
            (json!({"auth_state":"future-state"}), Status::Unknown, true),
            (
                json!({"auth_status_supported":false}),
                Status::Unknown,
                false,
            ),
            (json!({"auth_status_error":-32601}), Status::Unknown, true),
            (json!({"auth_status_error":-32603}), Status::Unknown, true),
        ] {
            fs::write(root.join("history-fixture.json"), options.to_string()).unwrap();
            let before = if catalog.is_some() {
                log(&root).len()
            } else {
                0
            };
            let current: &mut rode::agent::controls::Catalog = catalog.get_or_insert_with(|| {
                rode::agent::controls::discover(
                    launch(&root, &program, provider, false),
                    wake.clone(),
                )
            });
            if before > 0 {
                current.refresh(wake.clone());
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            while current.busy() {
                current.poll();
                if current.busy() {
                    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .expect("No progress from account discovery");
                }
            }
            assert_eq!(current.account_status(), expected);
            assert_eq!(
                current.error.is_some(),
                options["auth_status_error"] == -32603
            );
            assert!(!current.has_snapshot() && current.models.is_empty());
            let calls = log(&root);
            let methods: Vec<_> = calls[before..]
                .iter()
                .map(|call| call["method"].as_str().unwrap())
                .collect();
            assert_eq!(
                methods,
                if requested {
                    vec!["initialize", "auth/status"]
                } else {
                    vec!["initialize"]
                }
            );
        }
    }
}

#[test]
fn model_catalog_refresh_replaces_choices_without_creating_a_conversation() {
    for (isolated, backend) in [
        (false, sandbox::Backend::Bwrap),
        (true, sandbox::Backend::Bwrap),
        (true, sandbox::Backend::Landlock),
    ] {
        model_catalog_refresh_case(isolated, backend);
    }
}

fn model_catalog_refresh_case(isolated: bool, backend: sandbox::Backend) {
    use std::sync::mpsc;
    fn finish(catalog: &mut rode::agent::controls::Catalog, wake: &mpsc::Receiver<()>) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while catalog.busy() {
            catalog.poll();
            if catalog.busy() {
                wake.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("No progress from model discovery");
            }
        }
    }
    let (_temp, root, program) = fixture();
    let mut launch = launch(&root, &program, Provider::Codex, false);
    launch.plan = native_peer::prepare(
        root.to_str().unwrap(),
        &sandbox::Options {
            enabled: isolated,
            backend,
            ..Default::default()
        },
    )
    .unwrap();
    let home = root.join("codex-home");
    fs::create_dir(&home).unwrap();
    let decoy = root.join("decoy-codex-home");
    fs::create_dir(&decoy).unwrap();
    let decoy_cache = json!({"fetched_at":"2099-01-01T00:00:00Z", "models":[]}).to_string();
    fs::write(decoy.join("models_cache.json"), &decoy_cache).unwrap();
    let wrapper = root.join("codex-wrapper");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nexport CODEX_HOME={}\nexec {} \"$@\"\n",
            rode::ssh::quote(home.to_str().unwrap()),
            rode::ssh::quote(program.to_str().unwrap())
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    launch.config.codex = wrapper.to_string_lossy().into();
    launch
        .plan
        .environment
        .variables
        .insert("CODEX_HOME".into(), decoy.to_string_lossy().into());
    fs::write(
        root.join("history-fixture.json"),
        json!({"model_cache":true}).to_string(),
    )
    .unwrap();
    let (tx, rx) = mpsc::channel();
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let _ = tx.send(());
    });
    let mut catalog = rode::agent::controls::discover(launch.clone(), wake.clone());
    finish(&mut catalog, &rx);
    assert!(catalog.has_snapshot());
    assert_eq!(catalog.models.len(), 2);
    fs::write(
        home.join("models_cache.json"),
        json!({"fetched_at":"2099-01-01T00:00:00Z", "models":[
            {"model":"fixture-fast"}, {"model":"fixture-deep"}
        ]})
        .to_string(),
    )
    .unwrap();
    fs::write(root.join("model-catalog.json"), json!([
        {"model":"new-model", "displayName":"New model", "supportedReasoningEfforts":[{"reasoningEffort":"new-effort"}]}
    ]).to_string()).unwrap();
    let mut reread = rode::agent::controls::discover(launch.clone(), wake.clone());
    finish(&mut reread, &rx);
    assert!(reread.error.is_none(), "{:?}", reread.error);
    assert_eq!(
        reread.models[0].value.id, "fixture-fast",
        "Reopening alone still uses the backend's fresh cache"
    );
    catalog.refresh(wake.clone());
    assert!(catalog.busy() && catalog.has_snapshot());
    assert_eq!(
        catalog.models.len(),
        2,
        "Keep the previous choices while loading"
    );
    catalog.refresh(wake.clone()); // Duplicate clicks cannot start a second request.
    finish(&mut catalog, &rx);
    assert!(catalog.error.is_none(), "{:?}", catalog.error);
    assert_eq!(catalog.models.len(), 1);
    assert_eq!(catalog.models[0].value.id, "new-model");
    assert_eq!(catalog.models[0].efforts[0].id, "new-effort");
    let cache = home.join("models_cache.json");
    let cached = fs::read(&cache).unwrap();
    fs::remove_file(&cache).unwrap();
    let credentials = home.join("auth.json");
    fs::write(&credentials, "keep credentials").unwrap();
    std::os::unix::fs::symlink(&credentials, &cache).unwrap();
    catalog.refresh(wake.clone());
    finish(&mut catalog, &rx);
    assert!(
        catalog
            .error
            .as_ref()
            .is_some_and(|error| error.contains("Cannot open Codex's model cache")),
        "{:?}",
        catalog.error
    );
    assert_eq!(catalog.models[0].value.id, "new-model");
    assert_eq!(
        fs::read_to_string(&credentials).unwrap(),
        "keep credentials"
    );
    fs::remove_file(&cache).unwrap();
    fs::write(&cache, cached).unwrap();
    fs::write(root.join("model-catalog-error"), "").unwrap();
    catalog.refresh(wake.clone());
    finish(&mut catalog, &rx);
    assert!(catalog.error.is_some());
    assert!(catalog.has_snapshot());
    assert_eq!(catalog.models[0].value.id, "new-model");
    fs::remove_file(root.join("model-catalog-error")).unwrap();
    fs::write(root.join("model-catalog.json"), "[]").unwrap();
    catalog.refresh(wake);
    finish(&mut catalog, &rx);
    assert!(catalog.error.is_none() && catalog.has_snapshot());
    assert!(
        catalog.models.is_empty(),
        "A valid empty response replaces the old choices"
    );
    let calls = log(&root);
    assert_eq!(
        calls
            .iter()
            .filter(|call| call["method"] == "initialize")
            .count(),
        5
    );
    assert!(calls.iter().all(|call| matches!(
        call["method"].as_str(),
        Some("initialize" | "initialized" | "account/read" | "model/list")
    )));
    assert!(catalog.matches(&launch.config));
    assert_eq!(
        fs::read_to_string(decoy.join("models_cache.json")).unwrap(),
        decoy_cache,
        "Refresh must use the backend's reported home, including wrapper overrides"
    );
}

#[test]
fn model_catalog_refresh_rejects_missing_or_relative_backend_homes() {
    use std::sync::mpsc;
    for home in [Value::Null, json!(""), json!("../another-home")] {
        let (_temp, root, program) = fixture();
        fs::write(
            root.join("history-fixture.json"),
            json!({"codex_home":home}).to_string(),
        )
        .unwrap();
        let (tx, rx) = mpsc::channel();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = tx.send(());
        });
        let mut catalog = rode::agent::controls::discover(
            launch(&root, &program, Provider::Codex, false),
            wake.clone(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while catalog.busy() {
            catalog.poll();
            if catalog.busy() {
                rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap();
            }
        }
        assert!(catalog.error.is_none(), "{:?}", catalog.error);
        assert_eq!(catalog.models.len(), 2);
        catalog.refresh(wake.clone());
        assert!(!catalog.busy());
        assert!(
            catalog
                .error
                .as_ref()
                .is_some_and(|error| error.contains("did not report its Codex home"))
        );
        assert_eq!(catalog.models.len(), 2);
        assert_eq!(
            log(&root)
                .iter()
                .filter(|call| call["method"] == "initialize")
                .count(),
            1
        );
        fs::write(
            root.join("history-fixture.json"),
            json!({"codex_home":home,"auth_mode":null}).to_string(),
        )
        .unwrap();
        catalog.check_account(wake);
        let deadline = Instant::now() + Duration::from_secs(10);
        while catalog.busy() {
            catalog.poll();
            if catalog.busy() {
                rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap();
            }
        }
        assert_eq!(
            catalog.account_status(),
            rode::agent::account::Status::Required
        );
        assert!(
            catalog
                .error
                .as_ref()
                .is_some_and(|error| error.contains("not signed in"))
        );
        assert_eq!(catalog.models.len(), 2);
    }
}

#[test]
fn model_catalog_refresh_keeps_the_existing_choices_when_the_sandbox_denies_cache_writes() {
    use std::sync::mpsc;
    for backend in [sandbox::Backend::Bwrap, sandbox::Backend::Landlock] {
        let (_temp, root, program) = fixture();
        let home = root.parent().unwrap().join("codex-home");
        fs::create_dir(&home).unwrap();
        let cache = home.join("models_cache.json");
        let cached = json!({"fetched_at":"2099-01-01T00:00:00Z", "models":[]}).to_string();
        fs::write(&cache, &cached).unwrap();
        let mut launch = launch(&root, &program, Provider::Codex, false);
        launch.plan = native_peer::prepare(
            root.to_str().unwrap(),
            &sandbox::Options {
                enabled: true,
                backend,
                read_only: vec![home.to_string_lossy().into()],
                ..Default::default()
            },
        )
        .unwrap();
        if !launch.plan.active {
            native_peer::capabilities::skip(
                match backend {
                    sandbox::Backend::Bwrap => "bwrap",
                    sandbox::Backend::Landlock => "landlock",
                },
                &launch.plan.reason,
            );
            continue;
        }
        launch
            .plan
            .environment
            .variables
            .insert("CODEX_HOME".into(), home.to_string_lossy().into());
        let (tx, rx) = mpsc::channel();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = tx.send(());
        });
        let mut catalog = rode::agent::controls::discover(launch, wake.clone());
        let finish = |catalog: &mut rode::agent::controls::Catalog| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while catalog.busy() {
                catalog.poll();
                if catalog.busy() {
                    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .expect("No progress from model discovery");
                }
            }
        };
        finish(&mut catalog);
        assert!(catalog.error.is_none(), "{:?}", catalog.error);
        assert_eq!(catalog.models.len(), 2);
        catalog.refresh(wake.clone());
        finish(&mut catalog);
        assert!(catalog.error.is_some(), "Cache refresh escaped {backend:?}");
        assert_eq!(catalog.models.len(), 2);
        assert_eq!(fs::read_to_string(&cache).unwrap(), cached);
        catalog.check_account(wake.clone());
        finish(&mut catalog);
        assert!(
            catalog.error.is_none(),
            "Account checks must not expire the read-only cache: {:?}",
            catalog.error
        );
        assert_eq!(
            catalog.account_status(),
            rode::agent::account::Status::SignedIn
        );
        fs::write(
            root.join("history-fixture.json"),
            json!({"auth_mode":null}).to_string(),
        )
        .unwrap();
        catalog.check_account(wake);
        finish(&mut catalog);
        assert_eq!(
            catalog.account_status(),
            rode::agent::account::Status::Required
        );
        assert_eq!(catalog.models.len(), 2);
        assert_eq!(fs::read_to_string(&cache).unwrap(), cached);
    }
}

#[test]
fn model_discovery_errors_finish_without_submitting_a_prompt() {
    let (_temp, root, program) = fixture();
    fs::write(root.join("model-catalog-error"), "").unwrap();
    let mut launch = launch(&root, &program, Provider::Codex, false);
    let mut catalog = rode::agent::controls::discover(launch.clone(), Arc::new(|| {}));
    let until = Instant::now() + Duration::from_secs(10);
    while catalog.busy() {
        catalog.poll();
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(catalog.error.as_deref(), Some("No model catalog"));
    assert!(catalog.models.is_empty());
    assert!(log(&root).iter().all(|call| matches!(
        call["method"].as_str(),
        Some("initialize" | "initialized" | "account/read" | "model/list")
    )));
    launch.config.codex = "invalid\0program".into();
    let mut catalog = rode::agent::controls::discover(launch, Arc::new(|| {}));
    catalog.poll();
    assert!(!catalog.busy());
    assert!(catalog.error.is_some());
}

#[test]
fn routing_failure_guidance_uses_the_controller_policy_in_chat_catalog_and_history() {
    use rode::agent::{Network, history::Browser};

    for (isolated, shared, network, blocked) in [
        (true, false, Network::Project, true),
        (true, true, Network::Project, false),
        (true, false, Network::ModelOnly, false),
        (false, false, Network::Project, false),
    ] {
        let (_temp, root, program) = fixture();
        fs::write(
            root.join("agent-startup-error"),
            "workspace routing discovery failed",
        )
        .unwrap();
        let mut launch = launch(&root, &program, Provider::Codex, false);
        launch.config.network = network;
        launch.config.access = Access::ReadOnly;
        launch.plan = native_peer::prepare(
            root.to_str().unwrap(),
            &sandbox::Options {
                enabled: isolated,
                backend: sandbox::Backend::Landlock,
                share_network: shared,
                ..Default::default()
            },
        )
        .unwrap();
        if isolated && !launch.plan.active {
            assert_ne!(
                std::env::var("RODE_TEST_REQUIRE_LANDLOCK").as_deref(),
                Ok("1"),
                "{}",
                launch.plan.reason
            );
            eprintln!("Routing policy test unavailable: {}", launch.plan.reason);
            continue;
        }
        let original = launch.plan.prefix.clone();
        let check = |message: &str| {
            assert!(
                message.contains("workspace routing discovery failed"),
                "{message}"
            );
            assert_eq!(
                message.contains("sandbox blocks network"),
                blocked,
                "{message}"
            );
            assert!(
                message.contains(if blocked {
                    "Model connection only"
                } else {
                    "CA certificate"
                }),
                "{message}"
            );
        };
        let mut chat = Chat::default();
        chat.submit(
            launch.clone(),
            "Do not send a model request".into(),
            Arc::new(|| {}),
        )
        .unwrap();
        wait(&mut chat, |chat| chat.recoverable());
        assert!(!chat.busy);
        check(&chat.messages.back().unwrap().text);

        let mut catalog = rode::agent::controls::discover(launch.clone(), Arc::new(|| {}));
        let until = Instant::now() + Duration::from_secs(10);
        while catalog.busy() {
            catalog.poll();
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
        check(catalog.error.as_deref().unwrap());

        let mut history = Browser::open(launch.clone(), Arc::new(|| {})).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while history.busy {
            history.poll();
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
        check(&history.status);
        assert_eq!(launch.plan.prefix, original);
        assert!(log(&root).iter().all(|call| call["method"] == "initialize"));
    }
}

#[test]
fn offline_policy_context_covers_all_providers_without_guessing_error_wording() {
    use rode::agent::history::Browser;

    for provider in [
        Provider::Codex,
        Provider::Local,
        Provider::Claude,
        Provider::Acp,
    ] {
        for blocked in [false, true] {
            let (_temp, root, program) = fixture();
            let error = "Provider connection failed (fixture)";
            fs::write(root.join("agent-startup-error"), error).unwrap();
            let mut launch = launch(&root, &program, provider, false);
            launch.config.local_model = "fixture-local-model".into();
            launch.plan = native_peer::prepare(
                root.to_str().unwrap(),
                &sandbox::Options {
                    enabled: true,
                    backend: sandbox::Backend::Landlock,
                    share_network: !blocked,
                    ..Default::default()
                },
            )
            .unwrap();
            if !launch.plan.active {
                assert_ne!(
                    std::env::var("RODE_TEST_REQUIRE_LANDLOCK").as_deref(),
                    Ok("1"),
                    "{}",
                    launch.plan.reason
                );
                eprintln!("Offline policy test unavailable: {}", launch.plan.reason);
                continue;
            }
            let original = launch.plan.prefix.clone();
            let check = |message: &str| {
                assert!(message.contains(error), "{provider:?}: {message}");
                assert_eq!(
                    message.contains("sandbox blocks network"),
                    blocked,
                    "{provider:?}: {message}"
                );
                assert_eq!(
                    message.contains("choose Access →"),
                    blocked && !provider.is_acp(),
                    "{provider:?}: {message}"
                );
                assert_eq!(
                    message.contains("not supported for this provider"),
                    blocked && provider.is_acp(),
                    "{provider:?}: {message}"
                );
            };
            let mut chat = Chat::default();
            submit(
                &mut chat,
                launch.clone(),
                "Fail before requesting inference",
            );
            wait(&mut chat, |chat| chat.recoverable());
            check(&chat.messages.back().unwrap().text);
            assert!(!chat.busy);

            let mut history = Browser::open(launch.clone(), Arc::new(|| {})).unwrap();
            let until = Instant::now() + Duration::from_secs(10);
            while history.busy {
                history.poll();
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(10));
            }
            check(&history.status);
            assert_eq!(launch.plan.prefix, original);
            assert!(log(&root).iter().all(|call| call["method"] == "initialize"));
        }
    }
}

#[test]
fn an_offline_acp_agent_can_complete_a_turn_without_network_access() {
    let (_temp, root, program) = fixture();
    let mut launch = launch(&root, &program, Provider::Acp, false);
    launch.plan = native_peer::prepare(
        root.to_str().unwrap(),
        &sandbox::Options {
            enabled: true,
            backend: sandbox::Backend::Landlock,
            share_network: false,
            ..Default::default()
        },
    )
    .unwrap();
    if !launch.plan.active {
        assert_ne!(
            std::env::var("RODE_TEST_REQUIRE_LANDLOCK").as_deref(),
            Ok("1"),
            "{}",
            launch.plan.reason
        );
        eprintln!("Offline ACP test unavailable: {}", launch.plan.reason);
        return;
    }
    let original = launch.plan.prefix.clone();
    let mut chat = Chat::default();
    submit(
        &mut chat,
        launch.clone(),
        "An offline fixture does not need a model connection",
    );
    wait(&mut chat, |chat| chat.completed == 1);
    assert!(chat.last_turn_succeeded, "{}", chat.status);
    assert!(
        chat.messages
            .iter()
            .any(|message| message.role == Role::Assistant)
    );
    assert!(
        !chat
            .messages
            .iter()
            .any(|message| message.text.contains("sandbox blocks network"))
    );
    assert_eq!(launch.plan.prefix, original);
}

#[test]
fn codex_model_reasoning_and_access_changes_apply_to_the_next_turn() {
    let (_temp, root, program) = fixture();
    let mut launch = launch(&root, &program, Provider::Codex, false);
    launch.config.model = "fixture-fast".into();
    launch.config.reasoning_effort = "low".into();
    let mut chat = Chat::default();
    submit(&mut chat, launch.clone(), "first");
    wait(&mut chat, |c| c.completed == 1 && c.models.len() == 2);
    assert!(chat.models.iter().all(|m| m.value.id != "hidden"));
    launch.config.model = "fixture-deep".into();
    launch.config.reasoning_effort = "high".into();
    launch.config.access = Access::Full;
    launch.config.approval = Approval::Never;
    submit(&mut chat, launch, "second");
    wait(&mut chat, |c| c.completed == 2);
    let log = log(&root);
    assert_eq!(
        log.iter().filter(|r| r["method"] == "initialize").count(),
        1
    );
    let request = log.iter().rfind(|r| r["method"] == "turn/start").unwrap();
    assert_eq!(request["params"]["model"], "fixture-deep");
    assert_eq!(request["params"]["effort"], "high");
    assert_eq!(request["params"]["approvalPolicy"], "never");
    assert_eq!(
        request["params"]["sandboxPolicy"]["type"],
        "dangerFullAccess"
    );
}

#[test]
fn never_ask_declines_requests_for_both_protocols_without_ending_the_conversation() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let (_temp, root, program) = fixture();
        let mut launch = launch(&root, &program, provider, false);
        launch.config.approval = Approval::Never;
        let mut chat = Chat::default();
        submit(&mut chat, launch.clone(), "approve");
        wait(&mut chat, |c| c.completed == 1);
        assert!(chat.prompts.is_empty());
        assert!(!root.join("approved.txt").exists());
        assert!(chat.connected());
        submit(&mut chat, launch, "next");
        wait(&mut chat, |c| c.completed == 2);
    }
}

#[test]
fn project_read_only_overrides_full_access_and_cannot_be_approved_away() {
    let (_temp, root, program) = fixture();
    let mut launch = launch(&root, &program, Provider::Codex, false);
    launch.plan.project_read_only = true;
    launch.config.access = Access::Full;
    let mut chat = Chat::default();
    submit(&mut chat, launch, "approve");
    wait(&mut chat, |c| c.completed == 1);
    assert!(!root.join("approved.txt").exists());
    let log = log(&root);
    assert_eq!(
        log.iter().find(|r| r["method"] == "thread/start").unwrap()["params"]["sandbox"],
        "read-only"
    );
    let turn = log.iter().find(|r| r["method"] == "turn/start").unwrap();
    assert_eq!(turn["params"]["sandboxPolicy"]["type"], "readOnly");
    assert_eq!(turn["params"]["approvalPolicy"], "never");
}

#[test]
fn acp_controls_are_acknowledged_in_dependency_order_before_the_next_prompt() {
    for provider in [Provider::Claude, Provider::Acp] {
        let (_temp, root, program) = fixture();
        let mut launch = launch(&root, &program, provider, false);
        let mut chat = Chat::default();
        submit(&mut chat, launch.clone(), "first");
        wait(&mut chat, |c| c.completed == 1);
        assert_eq!(chat.controls.len(), 4);
        *launch.config.acp_options_mut() = std::collections::BTreeMap::from([
            ("model".into(), json!("fixture-deep")),
            ("mode".into(), json!("code")),
            ("effort".into(), json!("high")),
            ("automatic".into(), json!(true)),
        ]);
        submit(&mut chat, launch, "second");
        wait(&mut chat, |c| c.completed == 2);
        let log = log(&root);
        assert_eq!(
            log.iter().filter(|r| r["method"] == "initialize").count(),
            1
        );
        let configured: Vec<_> = log
            .iter()
            .filter(|r| r["method"] == "session/set_config_option")
            .collect();
        assert_eq!(configured.len(), 4);
        assert_eq!(configured[0]["params"]["configId"], "model");
        assert_eq!(configured[3]["params"]["type"], "boolean");
        assert!(
            chat.controls
                .iter()
                .any(|c| c.id == "effort" && c.current == "high")
        );
        let prompt = log
            .iter()
            .rposition(|r| r["method"] == "session/prompt")
            .unwrap();
        let last_set = log
            .iter()
            .rposition(|r| r["method"] == "session/set_config_option")
            .unwrap();
        assert!(prompt > last_set);
    }
}

#[test]
fn acp_unacknowledged_options_never_send_a_prompt() {
    let (_temp, root, program) = fixture();
    let mut launch = launch(&root, &program, Provider::Acp, false);
    launch.config.acp_arguments = vec!["--ignore-controls".into()];
    let mut chat = Chat::default();
    submit(&mut chat, launch.clone(), "first");
    wait(&mut chat, |c| c.completed == 1);
    launch
        .config
        .acp_options
        .insert("mode".into(), json!("code"));
    submit(&mut chat, launch, "second");
    wait(&mut chat, |c| !c.busy);
    assert_eq!(
        log(&root)
            .iter()
            .filter(|r| r["method"] == "session/prompt")
            .count(),
        1
    );
    assert!(!chat.connected());
    assert!(
        chat.messages
            .iter()
            .any(|m| m.text.contains("did not acknowledge"))
    );
}

#[test]
fn cancelling_pending_acp_settings_never_submits_the_queued_prompt() {
    let (_temp, root, program) = fixture();
    let mut launch = launch(&root, &program, Provider::Acp, false);
    launch.config.acp_arguments = vec!["--wait-controls".into()];
    launch
        .config
        .acp_options
        .insert("mode".into(), json!("code"));
    let mut chat = Chat::default();
    submit(&mut chat, launch, "must not run");
    wait(&mut chat, |c| c.status == "Applying agent controls…");
    assert!(chat.has_deadline());
    chat.cancel();
    assert!(!chat.busy && !chat.connected());
    assert!(!log(&root).iter().any(|r| r["method"] == "session/prompt"));
}

#[test]
fn idle_acp_model_changes_refresh_capabilities_without_a_prompt_or_completed_turn() {
    fn model_choices(chat: &Chat) -> Vec<String> {
        chat.controls
            .iter()
            .find(|control| control.id == "model")
            .unwrap()
            .options
            .iter()
            .map(|option| option.id.clone())
            .collect()
    }
    for provider in [Provider::Claude, Provider::Acp] {
        let (_temp, root, program) = fixture();
        let launch = launch(&root, &program, provider, false);
        let mut chat = Chat::default();
        submit(&mut chat, launch.clone(), "first");
        wait(&mut chat, |c| c.completed == 1);
        let choices = model_choices(&chat);
        let mut next = launch.config;
        next.acp_options_mut()
            .insert("model".into(), json!("fixture-deep"));
        chat.configure_idle(&next).unwrap();
        wait(&mut chat, |c| !c.busy);
        assert_eq!(chat.completed, 1);
        assert_eq!(model_choices(&chat), choices);
        let effort = chat.controls.iter().find(|c| c.id == "effort").unwrap();
        assert!(effort.accepts(&json!("high")));
        assert_eq!(
            log(&root)
                .iter()
                .filter(|r| r["method"] == "session/prompt")
                .count(),
            1
        );
    }
}

#[test]
fn unavailable_saved_acp_options_do_not_leave_an_idle_session_busy() {
    for idle_change in [false, true] {
        let (_temp, root, program) = fixture();
        let mut launch = launch(&root, &program, Provider::Acp, false);
        let mut chat = Chat::default();
        submit(&mut chat, launch.clone(), "first");
        wait(&mut chat, |c| c.completed == 1);
        launch
            .config
            .acp_options
            .insert("unavailable-option".into(), json!("value"));
        let result = if idle_change {
            chat.configure_idle(&launch.config)
        } else {
            chat.submit(launch, "must not run".into(), Arc::new(|| {}))
        };
        assert!(result.is_err());
        assert!(!chat.busy && !chat.connected());
        assert_eq!(
            log(&root)
                .iter()
                .filter(|r| r["method"] == "session/prompt")
                .count(),
            1
        );
    }
}

#[test]
fn questions_interrupts_and_final_output_survive_process_exit() {
    let (_temp, root, program) = fixture();
    let launch = launch(&root, &program, Provider::Codex, false);
    let mut chat = Chat::default();
    submit(&mut chat, launch.clone(), "question");
    wait(&mut chat, |c| !c.prompts.is_empty());
    assert!(chat.busy);
    assert_eq!(chat.status, "Waiting for you");
    assert_eq!(chat.prompts[0].questions[0].header, "Tests");
    assert_eq!(
        chat.prompts[0].questions[0].descriptions,
        ["Run the full suite"]
    );
    assert!(chat.prompts[0].answers().is_none());
    // A fresh controller view must carry the unanswered question through
    // reattachment; refreshing it must retain any local answer draft.
    let mut restored = rode_agent_core::protocol::Chat::default();
    restored.apply_view(chat.view());
    restored.prompts[0].questions[0].answer = "My answer".into();
    restored.apply_view(chat.view());
    assert_eq!(restored.prompts[0].questions[0].answer, "My answer");
    assert_eq!(
        restored.prompts[0].questions[0].descriptions,
        ["Run the full suite"]
    );
    chat.answer(json!({"answers":{"test_mode":{"answers":["All"]}}}))
        .unwrap();
    wait(&mut chat, |c| c.completed == 1);
    assert!(
        fs::read_to_string(root.join("answers.json"))
            .unwrap()
            .contains("All")
    );
    submit(&mut chat, launch.clone(), "wait");
    wait(&mut chat, |c| {
        c.messages.iter().any(|m| m.text.contains("long task"))
    });
    chat.cancel();
    wait(&mut chat, |c| !c.busy);
    assert!(!chat.last_turn_succeeded);
    assert!(chat.connected());
    submit(&mut chat, launch, "exit");
    wait(&mut chat, |c| !c.busy);
    wait(&mut chat, |c| !c.connected());
    assert!(
        chat.messages
            .iter()
            .any(|m| m.text.contains("Last reply before exit"))
    );
}

#[test]
fn cancelling_acp_permission_requests_returns_cancelled_and_keeps_the_session() {
    let (_temp, root, program) = fixture();
    let launch = launch(&root, &program, Provider::Acp, false);
    let mut chat = Chat::default();
    submit(&mut chat, launch, "approve");
    wait(&mut chat, |c| !c.prompts.is_empty());
    chat.cancel();
    wait(&mut chat, |c| !c.busy);
    assert!(
        log(&root)
            .iter()
            .any(|v| v["result"]["outcome"]["outcome"] == "cancelled")
    );
    assert!(chat.connected());
    assert!(!root.join("approved.txt").exists());
}

#[test]
fn actual_sandbox_encloses_the_agent_and_tools_without_fallback() {
    agent_sandbox(sandbox::Backend::Bwrap);
}

#[test]
fn actual_landlock_encloses_the_agent_and_tools_without_fallback() {
    agent_sandbox(sandbox::Backend::Landlock);
}

fn agent_sandbox(backend: sandbox::Backend) {
    let (_temp, root, program) = fixture();
    // Match the fixture's policy-covered system runtime for its child probes.
    let mut launch = launch(&root, &program, Provider::Codex, true);
    launch.python = "/usr/bin/python3".into();
    launch.config.access = Access::Full;
    launch.config.approval = Approval::Never;
    launch.plan = native_peer::prepare(
        root.to_str().unwrap(),
        &sandbox::Options {
            enabled: true,
            backend,
            share_network: false,
            ..Default::default()
        },
    )
    .unwrap();
    let active = launch.plan.active;
    if backend == sandbox::Backend::Landlock && !active {
        assert_ne!(
            std::env::var("RODE_TEST_REQUIRE_LANDLOCK").as_deref(),
            Ok("1"),
            "{}",
            launch.plan.reason
        );
    }
    let mut chat = Chat::default();
    submit(&mut chat, launch, "sandbox");
    wait(&mut chat, |c| c.completed == 1);
    assert!(
        chat.last_turn_succeeded,
        "{}: {:?}",
        chat.status, chat.messages
    );
    let scope: Value =
        serde_json::from_str(&fs::read_to_string(root.join("agent-scope.json")).unwrap()).unwrap();
    assert_eq!(scope["cwd"], root.to_string_lossy().as_ref());
    assert_eq!(scope["private_readable"], !active);
    if backend == sandbox::Backend::Bwrap {
        assert_eq!(scope["private_visible"], !active);
    }
    assert_eq!(
        fs::read_to_string(root.join("agent-created.txt")).unwrap(),
        "sandbox"
    );
    let turns = log(&root);
    let turn = turns.iter().find(|v| v["method"] == "turn/start").unwrap();
    if active {
        assert_eq!(turn["params"]["sandboxPolicy"]["type"], "externalSandbox");
        assert_eq!(
            turn["params"]["sandboxPolicy"]["networkAccess"],
            "restricted"
        );
    } else {
        assert_eq!(turn["params"]["sandboxPolicy"]["type"], "dangerFullAccess");
        eprintln!("Host cannot start bwrap; explicit normal-mode launch checked.");
    }
}

#[test]
fn malformed_or_oversized_output_stops_the_process_and_reports_an_error() {
    for input in ["bad-protocol", "overflow"] {
        let (_temp, root, program) = fixture();
        let launch = launch(&root, &program, Provider::Codex, false);
        let mut chat = Chat::default();
        submit(&mut chat, launch, input);
        wait(&mut chat, |c| !c.busy);
        assert!(!chat.connected());
        assert!(!chat.last_turn_succeeded);
        assert!(chat.messages.iter().any(|m| m.role == Role::Notice));
    }
}

#[test]
fn large_tool_results_and_unterminated_diagnostics_keep_all_agent_backends_connected() {
    for provider in Provider::ALL {
        let (_temp, root, program) = fixture();
        let mut launch = launch(&root, &program, provider, false);
        launch.config.local_model = "fixture-local".into();
        let mut chat = Chat::default();
        submit(&mut chat, launch.clone(), "large-output");
        wait(&mut chat, |c| c.completed == 1 && !c.busy);
        assert!(chat.connected(), "{:?}", chat.messages);
        assert!(chat.last_turn_succeeded);
        assert!(
            chat.messages.iter().any(|m| m.role == Role::Tool
                && m.text.contains("apply_patch verification failed")
                && m.text.ends_with("[… truncated]")),
            "{:?}",
            chat.messages
        );
        assert!(chat.messages.iter().map(|m| m.text.len()).sum::<usize>() < 512 * 1024);

        // The latest diagnostic survives noisy startup and is reported if this
        // same process subsequently exits; a successful turn does not erase it.
        submit(&mut chat, launch, "exit");
        wait(&mut chat, |c| !c.connected());
        assert!(
            chat.messages.iter().any(|m| m.role == Role::Notice
                && m.text
                    .contains("apply_patch verification failed: source changed 界🦀")),
            "{:?}",
            chat.messages
        );
    }
}

#[test]
fn local_provider_uses_only_the_configured_endpoint_and_no_cloud_credentials() {
    let config = Config {
        provider: Provider::Local,
        local_model: "installed-model".into(),
        local_url: "http://127.0.0.1:11434/v1".into(),
        ..Default::default()
    };
    let args = config.argv().unwrap();
    assert!(
        args.iter()
            .any(|a| a == "model_providers.rode_local.base_url=\"http://127.0.0.1:11434/v1\"")
    );
    assert!(
        args.iter()
            .any(|a| a == "model_providers.rode_local.requires_openai_auth=false")
    );
    assert!(
        Config {
            provider: Provider::Local,
            ..Default::default()
        }
        .argv()
        .is_err()
    );
    let mut bad = config;
    bad.local_url = "file:///etc/passwd".into();
    assert!(bad.argv().is_err());
}

#[test]
fn read_only_projects_block_agent_writes_when_bwrap_is_available() {
    let (_temp, root, program) = fixture();
    let mut request = launch(&root, &program, Provider::Codex, false);
    request.plan = native_peer::prepare(
        root.to_str().unwrap(),
        &sandbox::Options {
            enabled: true,
            project_read_only: true,
            ..Default::default()
        },
    )
    .unwrap();
    if !request.plan.active {
        native_peer::capabilities::skip(
            "bwrap",
            "Host cannot start bwrap for the read-only agent test",
        );
        return;
    }
    let mut chat = Chat::default();
    submit(&mut chat, request, "try-write");
    wait(&mut chat, |c| c.completed == 1);
    assert!(!root.join("blocked.txt").exists());
    assert!(
        chat.messages
            .iter()
            .any(|m| m.text.contains("Write blocked"))
    );
}

#[test]
fn dropping_a_session_stops_its_agent_and_command_children() {
    let (_temp, root, program) = fixture();
    let request = launch(&root, &program, Provider::Codex, false);
    let mut chat = Chat::default();
    submit(&mut chat, request, "wait");
    wait(&mut chat, |c| {
        c.messages.iter().any(|m| m.text.contains("long task"))
    });
    let pid = fs::read_to_string(root.join("agent-child.pid")).unwrap();
    drop(chat);
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let running = fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|s| s.split_whitespace().nth(2) != Some("Z"));
        if !running {
            break;
        }
        assert!(
            Instant::now() < until,
            "agent command child is still running"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_brief_executable_write_does_not_break_agent_startup() {
    let (_temp, root, program) = fixture();
    let writing = fs::OpenOptions::new().write(true).open(&program).unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        drop(writing);
    });
    let mut chat = Chat::default();
    submit(
        &mut chat,
        launch(&root, &program, Provider::Codex, false),
        "busy-script",
    );
    wait(&mut chat, |c| c.completed == 1);
    release.join().unwrap();
    assert!(
        chat.messages
            .iter()
            .any(|m| m.role == Role::Assistant && m.text.contains("busy-script"))
    );
}

#[test]
fn file_contents_reach_codex_local_and_capable_acp_agents_without_payloads_in_transcripts() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use rode_agent_core::attachment::Attachment;
    let image = image::RgbImage::from_fn(360, 360, |x, y| {
        let n = (x + y * 360).wrapping_mul(2654435761);
        image::Rgb([n as u8, (n >> 8) as u8, (n >> 16) as u8])
    });
    let mut bytes = std::io::Cursor::new(vec![]);
    image::DynamicImage::ImageRgb8(image)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let data = STANDARD.encode(bytes.into_inner());
    assert!(
        data.len() > 256 * 1024,
        "Exercise the larger image-bearing transport"
    );
    for provider in Provider::ALL {
        let (_temp, root, program) = fixture();
        let mut launch = launch(&root, &program, provider, false);
        launch.config.local_model = "fixture-local".into();
        *launch.config.acp_arguments_mut() = vec!["--image-input".into()];
        let mut chat = Chat::default();
        let files = vec![
            Attachment::Image {
                name: "view.png".into(),
                mime_type: "image/png".into(),
                data: data.clone(),
            },
            Attachment::Document {
                name: "notes.md".into(),
                text: "Document body λ".into(),
            },
        ];
        chat.submit_with_attachments(launch, "Compare these".into(), files, Arc::new(|| {}))
            .unwrap();
        wait(&mut chat, |c| c.completed == 1 && !c.busy);
        let calls = log(&root);
        let turn = calls
            .iter()
            .find(|v| matches!(v["method"].as_str(), Some("turn/start" | "session/prompt")))
            .unwrap();
        let blocks = if provider.is_acp() {
            &turn["params"]["prompt"]
        } else {
            &turn["params"]["input"]
        };
        assert_eq!(blocks[0]["text"], "Compare these");
        let image = blocks
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["type"] == "image")
            .unwrap();
        if provider.is_acp() {
            assert_eq!(image["data"], data);
            assert_eq!(image["mimeType"], "image/png");
        } else {
            assert_eq!(image["url"], format!("data:image/png;base64,{data}"));
        }
        assert!(blocks.as_array().unwrap().iter().any(|b| {
            b["text"]
                .as_str()
                .is_some_and(|s| s.contains("Document body λ"))
        }));
        let user = chat.messages.iter().find(|m| m.role == Role::User).unwrap();
        assert!(user.text.contains("view.png, notes.md"));
        assert!(!user.text.contains(&data[..100]));
        assert!(!user.text.contains("Document body"));
    }
}

#[test]
fn acp_agents_without_image_capability_never_receive_image_blocks() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use rode_agent_core::attachment::Attachment;
    let (_temp, root, program) = fixture();
    let mut chat = Chat::default();
    let file = Attachment::Image {
        name: "image.png".into(),
        mime_type: "image/png".into(),
        data: STANDARD.encode(b"\x89PNG\r\n\x1a\n"),
    };
    chat.submit_with_attachments(
        launch(&root, &program, Provider::Acp, false),
        "inspect".into(),
        vec![file],
        Arc::new(|| {}),
    )
    .unwrap();
    wait(&mut chat, |c| !c.busy);
    assert!(
        chat.messages
            .iter()
            .any(|m| m.text.contains("does not advertise image input"))
    );
    assert!(!log(&root).iter().any(|v| v["method"] == "session/prompt"));
}

#[test]
fn ssh_stdio_supervisor_forwards_attachment_sized_messages_without_an_ssh_server() {
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Command, Stdio},
        sync::mpsc,
    };
    let root = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rode-sessiond"))
        .arg("--process")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let launch = json!({"root":root.path(),"prefix":[],"argv":["python3","-c","import sys; print(len(sys.stdin.buffer.readline()), flush=True)"],"python":"off", "environment":{}, "python_program":false});
    writeln!(input, "{launch}").unwrap();
    let payload = serde_json::to_vec(&json!({"image":"a".repeat(400_000)})).unwrap();
    input.write_all(&payload).unwrap();
    input.write_all(b"\n").unwrap();
    input.flush().unwrap();
    let output = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(output).read_line(&mut line);
        let _ = tx.send(line);
    });
    let result = rx.recv_timeout(Duration::from_secs(10));
    if result.is_err() {
        let _ = child.kill();
    }
    let line = result.expect("Remote supervisor did not forward the attachment payload");
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("Remote supervisor did not exit");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success());
    assert_eq!(line.trim().parse::<usize>().unwrap(), payload.len() + 1);
}
