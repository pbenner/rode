//! Conversation lifecycle, protocol-routing and bounded-output regressions.
use super::*;

#[test]
fn acp_skill_updates_follow_the_confirmed_session_and_survive_view_replacement() {
    let mut chat = Chat {
        config: Config {
            provider: Provider::Claude,
            ..Default::default()
        },
        ..Default::default()
    };
    let notification = |session: &str, name: &str| {
        json!({
            "method":"session/update", "params":{"sessionId":session,"update":{
                "sessionUpdate":"available_commands_update", "availableCommands":[{"name":name,"description":"A skill"}]
            }}
        })
    };
    chat.calls.insert(10, Call::Conversation);
    chat.receive(notification("new-session", "speckit-clarify"))
        .unwrap();
    chat.receive(notification("stale-session", "foreign"))
        .unwrap();
    assert!(
        !chat.skills.loaded,
        "An unconfirmed session published commands"
    );
    chat.receive(json!({"id":10,"result":{"sessionId":"new-session"}}))
        .unwrap();
    assert_eq!(chat.skills.entries[0].invocation, "/speckit-clarify");
    chat.receive(notification("stale-session", "foreign"))
        .unwrap();
    assert_eq!(chat.skills.entries[0].name, "speckit-clarify");
    let view = chat.view();
    let mut replacement = Chat::default();
    replacement.apply_view(serde_json::from_value(serde_json::to_value(view).unwrap()).unwrap());
    assert_eq!(replacement.skills.entries[0].invocation, "/speckit-clarify");
    chat.receive(notification("new-session", "updated"))
        .unwrap();
    assert_eq!(chat.skills.entries.len(), 1);
    assert_eq!(chat.skills.entries[0].name, "updated");
    chat.receive(
        json!({"method":"session/update","params":{"sessionId":"new-session","update":{
            "sessionUpdate":"available_commands_update","availableCommands":[]
        }}}),
    )
    .unwrap();
    assert!(chat.skills.loaded && chat.skills.entries.is_empty());
    let mut legacy = serde_json::to_value(replacement.view()).unwrap();
    legacy.as_object_mut().unwrap().remove("skills");
    replacement.apply_view(serde_json::from_value(legacy).unwrap());
    assert!(!replacement.skills.loaded);
    chat.disconnect();
    assert!(!chat.skills.loaded);
}

#[test]
fn attachment_capabilities_follow_the_conversation_and_selected_process() {
    let config = Config {
        provider: Provider::Claude,
        ..Default::default()
    };
    let mut chat = Chat {
        config: config.clone(),
        attachment_limits: attachment::Advertised {
            images: Some(false),
            document_bytes: Some(4096),
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(chat.attachment_policy(&config).document().maximum, 4096);
    assert_eq!(chat.attachment_policy(&config).image().maximum, 0);
    let mut reattached = Chat::default();
    reattached.apply_view(chat.view());
    assert_eq!(
        reattached.attachment_policy(&config),
        chat.attachment_policy(&config)
    );

    let changed = Config {
        provider: Provider::Codex,
        ..config.clone()
    };
    assert_eq!(chat.attachment_policy(&changed).image().maximum, 5_000_000);
    let changed = Config {
        model: "another-model".into(),
        ..config.clone()
    };
    assert_eq!(
        chat.attachment_policy(&changed).document().maximum,
        attachment::DOCUMENT_LIMIT
    );
    let mut changed = config.clone();
    changed
        .acp_options_mut()
        .insert("model".into(), json!("another-model"));
    assert_eq!(
        chat.attachment_policy(&changed).document().maximum,
        attachment::DOCUMENT_LIMIT
    );
    assert_eq!(chat.attachment_policy(&changed).image().maximum, 0);
    chat.disconnect();
    assert_eq!(chat.attachment_policy(&config).image().maximum, 5_000_000);
}

#[test]
fn codex_image_support_comes_from_the_selected_models_advertised_modalities() {
    let mut chat = Chat {
        models: controls::models(&json!({"data":[
            {"model":"text-only", "isDefault":true, "inputModalities":["text"]},
            {"model":"vision", "inputModalities":["text","image"]},
            {"model":"unknown"}
        ]})),
        ..Default::default()
    };
    let config = Config::default();
    assert_eq!(chat.attachment_policy(&config).image().maximum, 0);
    let vision = Config {
        model: "vision".into(),
        ..config.clone()
    };
    assert_eq!(chat.attachment_policy(&vision).image().maximum, 5_000_000);
    let unknown = Config {
        model: "unknown".into(),
        ..config
    };
    assert_eq!(
        chat.attachment_policy(&unknown).image().source,
        attachment::Source::Compatibility
    );
    chat.models.clear();
    assert_eq!(chat.attachment_policy(&unknown).image().maximum, 5_000_000);
}

#[test]
fn acp_message_ids_keep_markdown_replies_separate_and_chunks_contiguous() {
    for provider in [Provider::Claude, Provider::Acp] {
        for (example, start, expected) in [
            (
                "```markdown\n**literal example**\n```",
                "# Heading\n**bo",
                "# Heading\n**bold** and *italic*.",
            ),
            ("**Earlier reply**", "**bo", "**bold** and *italic*."),
        ] {
            let mut chat = Chat {
                config: Config {
                    provider,
                    ..Default::default()
                },
                ..Default::default()
            };
            let update = |id: &str, text: &str| {
                json!({
                    "sessionUpdate":"agent_message_chunk", "messageId":id,
                    "content":{"type":"text", "text":text}
                })
            };
            chat.acp_update(&update("example", example));
            chat.acp_update(&update("reply", start));
            chat.notice("Background status");
            chat.acp_update(&update("reply", "ld** and *italic*."));
            let replies: Vec<_> = chat
                .messages
                .iter()
                .filter(|m| m.role == Role::Assistant)
                .collect();
            assert_eq!(replies.len(), 2, "Separate ACP messages must not merge");
            assert_eq!(replies[0].text, example);
            assert_eq!(replies[1].text, expected);
            assert_ne!(replies[0].id, replies[1].id);
            let mut attached = Chat::default();
            attached.apply_view(
                serde_json::from_slice(&serde_json::to_vec(&chat.view()).unwrap()).unwrap(),
            );
            assert_eq!(attached.messages, chat.messages);
        }
    }
}

#[test]
fn acp_replies_without_message_ids_keep_streaming_into_the_current_response() {
    let mut chat = Chat::default();
    for text in ["**bo", "ld** and *italic*."] {
        chat.acp_update(&json!({
            "sessionUpdate":"agent_message_chunk",
            "content":{"type":"text", "text":text}
        }));
    }
    assert_eq!(chat.messages.len(), 1);
    assert_eq!(chat.messages[0].role, Role::Assistant);
    assert_eq!(chat.messages[0].text, "**bold** and *italic*.");
}

#[test]
fn managed_model_requires_acknowledged_manual_mode_before_sending_a_prompt() {
    struct Peer(std::sync::mpsc::Sender<Value>);
    impl crate::Transport for Peer {
        fn send(&self, value: &Value) -> Result<()> {
            self.0.send(value.clone())?;
            Ok(())
        }
        fn poll(&self) -> Option<Event> {
            None
        }
        fn stop(&self) {}
    }
    let response = |mode: &str| {
        json!({"configOptions":[{
            "id":"mode", "type":"select", "currentValue":mode,
            "options":[{"value":"auto"},{"value":"default"}]
        }]})
    };
    for saved in [None, Some("auto")] {
        for acknowledged in [false, true] {
            let (sent, received) = std::sync::mpsc::channel();
            let mut config = Config {
                provider: Provider::Claude,
                model_server: "s-model".into(),
                ..Default::default()
            };
            if let Some(value) = saved {
                config.claude_options.insert("mode".into(), json!(value));
            }
            let before = config.clone();
            let mut chat = Chat {
                config,
                session: Some(Session::new(Peer(sent))),
                conversation: "saved-session".into(),
                pending: Some(("Run a command".into(), vec![])),
                busy: true,
                controls: controls::acp(&response("auto")),
                ..Default::default()
            };
            chat.begin_turn().unwrap();
            let request = received.try_recv().unwrap();
            assert_eq!(request["method"], "session/set_config_option");
            assert_eq!(request["params"]["value"], "default");
            assert!(
                received.try_recv().is_err(),
                "A mode change is not an acknowledgement"
            );
            let reply = json!({"id":request["id"],"result":response(if acknowledged {"default"} else {"auto"})});
            if acknowledged {
                chat.receive(reply).unwrap();
                assert_eq!(received.try_recv().unwrap()["method"], "session/prompt");
            } else {
                assert!(chat.receive(reply).is_err());
                assert!(
                    received.try_recv().is_err(),
                    "Unreviewed Auto mode must not receive a prompt"
                );
            }
            assert_eq!(chat.config, before);
        }
    }
}

#[test]
fn tool_lifecycle_survives_streaming_snapshots_and_turn_exit() {
    let mut chat = Chat {
        busy: true,
        ..Default::default()
    };
    let command =
        json!({"item":{"id":"command","type":"commandExecution","command":"cargo check"}});
    chat.codex_update("item/started", &command).unwrap();
    let running = chat.messages.back().unwrap().clone();
    assert_eq!(running.tool_state, Some(ToolState::Running));
    chat.codex_update("item/completed", &command).unwrap();
    let completed = chat.messages.back().unwrap();
    assert_eq!(completed.tool_state, Some(ToolState::Completed));
    assert_eq!(completed.text, running.text);
    assert_eq!(completed.title, running.title);
    assert_ne!(
        completed, &running,
        "A status-only change must reach native views"
    );
    let wire = serde_json::to_vec(&chat.view()).unwrap();
    let mut attached = Chat::default();
    attached.apply_view(serde_json::from_slice(&wire).unwrap());
    assert_eq!(attached.messages, chat.messages);

    chat.codex_update(
        "item/completed",
        &json!({"item":{
            "id":"failed-command","type":"commandExecution","exitCode":1,"status":"completed"
        }}),
    )
    .unwrap();
    assert_eq!(
        chat.messages.back().unwrap().tool_state,
        Some(ToolState::Failed)
    );
    chat.acp_update(
        &json!({"sessionUpdate":"tool_call","toolCallId":"acp","status":"in_progress"}),
    );
    assert_eq!(
        chat.messages.back().unwrap().tool_state,
        Some(ToolState::Running)
    );
    chat.acp_update(
        &json!({"sessionUpdate":"tool_call_update","toolCallId":"acp","status":"completed"}),
    );
    assert_eq!(
        chat.messages.back().unwrap().tool_state,
        Some(ToolState::Completed)
    );
    chat.acp_update(
        &json!({"sessionUpdate":"tool_call","toolCallId":"interrupted","status":"pending"}),
    );
    chat.finish(false, None);
    assert_eq!(
        chat.messages.back().unwrap().tool_state,
        Some(ToolState::Failed)
    );
    assert_eq!(chat.messages[0].tool_state, Some(ToolState::Completed));

    let legacy: Message = serde_json::from_value(json!({
        "id":"old-helper", "role":"Tool", "title":"Command", "text":"output"
    }))
    .unwrap();
    assert_eq!(legacy.tool_state, None);
}

#[test]
fn offline_guidance_covers_failed_turns_and_timeouts_for_every_provider() {
    for provider in [
        Provider::Codex,
        Provider::Local,
        Provider::Claude,
        Provider::Acp,
    ] {
        for offline in [false, true] {
            let mut chat = Chat {
                config: Config {
                    provider,
                    ..Default::default()
                },
                controller_offline: offline,
                busy: true,
                conversation: "saved-thread".into(),
                ..Default::default()
            };
            chat.finish(false, Some("Unable to connect to model"));
            assert!(!chat.busy);
            assert!(!chat.last_turn_succeeded);
            assert!(!chat.recoverable());
            assert_eq!(chat.conversation_id(), Some("saved-thread"));
            let text = &chat.messages.back().unwrap().text;
            assert!(text.starts_with("Unable to connect to model"));
            assert_eq!(text.contains("sandbox blocks network"), offline);

            chat.busy = true;
            chat.deadline = Some(Instant::now());
            chat.poll();
            assert!(chat.recoverable());
            assert!(!chat.busy);
            let text = &chat.messages.back().unwrap().text;
            assert!(text.starts_with("Agent startup timed out."));
            assert_eq!(text.contains("sandbox blocks network"), offline);
        }
    }
}

#[test]
fn routing_errors_keep_recovery_and_explain_catalog_failures_without_ending_the_chat() {
    for offline in [false, true] {
        let mut chat = Chat {
            controller_offline: offline,
            busy: true,
            conversation: "saved-thread".into(),
            last_stderr: "backend diagnostic".into(),
            ..Default::default()
        };
        chat.calls.insert(1, Call::Models);
        chat.receive(json!({"id":1,"error":{"message":"workspace routing discovery failed"}}))
            .unwrap();
        assert!(chat.busy);
        assert!(!chat.recoverable());
        assert!(
            !chat
                .messages
                .back()
                .unwrap()
                .text
                .contains("does not provide a model catalog")
        );

        chat.calls.insert(2, Call::Conversation);
        let error = chat
            .receive(json!({"id":2,"error":{"message":"workspace routing discovery failed"}}))
            .unwrap_err();
        chat.fail(&error.to_string());
        assert!(!chat.busy);
        assert!(chat.recoverable());
        assert_eq!(chat.conversation_id(), Some("saved-thread"));
        let text = &chat.messages.back().unwrap().text;
        assert!(text.starts_with("Agent: workspace routing discovery failed"));
        assert!(text.ends_with("backend diagnostic"));
        assert_eq!(text.contains("sandbox blocks network"), offline);
        assert_eq!(chat.config.network, super::super::network::Network::Project);
        let mut view = Chat::default();
        view.apply_view(chat.view());
        assert_eq!(view.messages.back().unwrap().text, *text);
    }
}

#[test]
fn questions_need_all_answers_and_preserve_request_lifetimes() {
    let mut chat = Chat {
        busy: true,
        conversation: "thread".into(),
        ..Default::default()
    };
    for (id, blocking) in [(401, false), (402, true)] {
        chat.receive(
            json!({"id":id,"method":"item/tool/requestUserInput","params":{
                "threadId":"thread", "isBlocking":blocking, "questions":[
                    {"id":"scope","header":"Scope","question":"Which tests?","options":[
                        {"label":"All","description":"Run everything"}]},
                    {"id":"note","header":"Note","question":"Anything else?","isSecret":true}
                ]
            }}),
        )
        .unwrap();
    }
    assert_eq!(chat.status, "Waiting for you");
    let prompt = &mut chat.prompts[0];
    assert!(prompt.answers().is_none());
    prompt.questions[0].answer = "All".into();
    prompt.questions[1].answer = "  ".into();
    assert!(prompt.answers().is_none());
    prompt.questions[1].answer = "Keep this exact text\nplease".into();
    assert_eq!(
        prompt.answers().unwrap(),
        json!({"answers":{
            "scope":{"answers":["All"]}, "note":{"answers":["Keep this exact text\nplease"]}
        }})
    );
    let mut incomplete = serde_json::to_value(&*prompt).unwrap();
    incomplete.as_object_mut().unwrap().remove("blocking");
    assert!(serde_json::from_value::<Prompt>(incomplete).is_err());
    chat.codex_update(
        "serverRequest/resolved",
        &json!({"threadId":"other","requestId":402}),
    )
    .unwrap();
    assert_eq!(chat.prompts.len(), 2);
    chat.codex_update(
        "serverRequest/resolved",
        &json!({"threadId":"thread","requestId":402}),
    )
    .unwrap();
    assert_eq!(chat.prompts.len(), 1);
    assert_eq!(chat.status, "Question awaiting your answer · agent working");
    chat.codex_update(
        "serverRequest/resolved",
        &json!({"threadId":"thread","requestId":401}),
    )
    .unwrap();
    assert!(chat.prompts.is_empty());
    assert_eq!(chat.status, "Working…");
    assert!(
        chat.busy,
        "Resolving a question must not complete the turn or release its queue"
    );
}

#[test]
fn escaped_prompt_history_keeps_snapshots_within_the_desktop_line_limit() {
    let mut chat = Chat::default();
    let text = "\0".repeat(crate::PROMPT_LIMIT);
    for n in 0..32 {
        let id = format!("user-{n}");
        chat.input_history.remember(&id, &text);
        chat.push(id, Role::User, "You".into(), text.clone());
    }
    assert!(serde_json::to_vec(&chat.view()).unwrap().len() < crate::LINE_LIMIT);
}

#[test]
fn stopping_a_slow_file_tool_does_not_block_or_publish_a_late_result() {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    struct Slow {
        started: mpsc::Sender<()>,
        cancelled: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl crate::Factory for Slow {
        fn start(&self, _: &Launch, _: bool, _: Arc<dyn Fn() + Send + Sync>) -> Result<Session> {
            unreachable!()
        }
        fn file_tool(&self, _: &str, _: &Value, cancel: &AtomicBool) -> Result<Value> {
            self.started.send(())?;
            let until = Instant::now() + Duration::from_secs(5);
            while !cancel.load(Ordering::Acquire) {
                ensure!(Instant::now() < until, "Cancellation was not delivered");
                std::thread::yield_now();
            }
            self.cancelled.send(())?;
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))?;
            Ok(json!({"late":true}))
        }
    }
    struct Capture(mpsc::Sender<Value>);
    impl crate::Transport for Capture {
        fn send(&self, message: &Value) -> Result<()> {
            self.0.send(message.clone())?;
            Ok(())
        }
        fn poll(&self) -> Option<Event> {
            None
        }
        fn stop(&self) {}
    }
    let (started, ready) = mpsc::channel();
    let (cancelled, stopped) = mpsc::channel();
    let (release, cleanup) = mpsc::channel();
    let (sent, received) = mpsc::channel();
    let mut chat = Chat {
        busy: true,
        conversation: "thread".into(),
        turn: "turn".into(),
        config: Config {
            access: Access::FilesOnly,
            ..Default::default()
        },
        session: Some(Session::new(Capture(sent))),
        file_factory: Some(Arc::new(Slow {
            started,
            cancelled,
            release: Mutex::new(cleanup),
        })),
        file_wake: Some(Arc::new(|| {})),
        ..Default::default()
    };
    for id in 10..15 {
        chat.file_request(json!(id), &json!({"tool":"rode_read_file","threadId":"thread","turnId":"turn","arguments":{"path":"slow"}})).unwrap();
    }
    for _ in 0..4 {
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    chat.cancel();
    for _ in 0..4 {
        stopped.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    assert!(chat.file_work_pending());
    assert!(chat.stopping());
    chat.disconnect();
    for _ in 0..4 {
        release.send(()).unwrap();
    }
    let until = Instant::now() + Duration::from_secs(5);
    while chat.file_work_pending() {
        chat.poll();
        assert!(Instant::now() < until);
        std::thread::yield_now();
    }
    chat.poll();
    let replies: Vec<_> = received
        .try_iter()
        .filter(|v| (10..15).any(|id| v["id"] == id))
        .collect();
    assert_eq!(replies.len(), 5);
    assert!(
        replies
            .iter()
            .all(|reply| reply["result"]["success"] == false)
    );
    assert!(!chat.messages.iter().any(|m| m.text.contains("late")));
}

#[test]
fn only_successful_uninterrupted_turns_allow_follow_ups() {
    let mut chat = Chat::default();
    for (success, cancelling, expected) in [
        (true, false, true),
        (false, false, false),
        (true, true, false),
    ] {
        chat.busy = true;
        chat.cancelling = cancelling;
        chat.finish(success, None);
        assert_eq!(chat.last_turn_succeeded, expected);
        let mut attached = Chat::default();
        attached.apply_view(chat.view());
        assert_eq!(attached.last_turn_succeeded, expected);
    }
    chat.busy = true;
    chat.finish(true, None);
    chat.disconnect();
    assert!(!chat.last_turn_succeeded);
    let mut incomplete = serde_json::to_value(chat.view()).unwrap();
    incomplete
        .as_object_mut()
        .unwrap()
        .remove("last_turn_succeeded");
    assert!(serde_json::from_value::<crate::service::ChatView>(incomplete).is_err());
}

#[test]
fn streamed_unicode_is_bounded_even_at_small_remaining_limits() {
    let text = "🦀é界".repeat(100);
    for limit in 0..200 {
        assert!(clip(&text, limit).len() <= limit);
        let mut output = "x".repeat(limit.saturating_sub(2));
        append_bounded(&mut output, &text, limit);
        assert!(output.len() <= limit);
    }
}
