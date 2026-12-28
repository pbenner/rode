use super::*;

#[derive(Default)]
struct Storage(BTreeMap<String, String>);
impl eframe::Storage for Storage {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.into(), value);
    }
    fn flush(&mut self) {}
}

fn environment(key: &str) -> Environment {
    Environment {
        key: key.into(),
        plan: crate::sandbox::Plan {
            root: "/project".into(),
            ..Default::default()
        },
        remote: None,
        python: "python3".into(),
        has_project: true,
    }
}

fn remember(state: &mut State, location: &str, id: &str) {
    state.observe_context(&environment(location), &Config::default());
    assert!(state.remember(id, Some("native-id")));
}

#[test]
fn opaque_references_roundtrip_and_merge_only_this_windows_changes() {
    let mut storage = Storage::default();
    let mut first = State::load(None);
    let mut second = State::load(None);
    remember(&mut first, "local/project-one", "first-thread");
    first.store(&mut storage);
    remember(&mut second, "ssh/project-two", "second-thread");
    second.store(&mut storage);
    let saved = State::load(Some(&storage));
    assert_eq!(saved.records.len(), 2);
    assert!(
        saved
            .records
            .values()
            .any(|entry| entry.conversation == "first-thread")
    );
    assert!(
        saved
            .records
            .values()
            .any(|entry| entry.conversation == "second-thread")
    );
    // Saving an untouched older window cannot put a deleted reference back.
    let mut latest = State::load(Some(&storage));
    latest.observe_context(&environment("local/project-one"), &Config::default());
    assert!(latest.forget_current());
    latest.store(&mut storage);
    first.store(&mut storage);
    assert_eq!(State::load(Some(&storage)).records.len(), 1);
    assert!(!storage.0[STORAGE_KEY].contains("/project"));
}

#[test]
fn project_host_provider_and_permissions_isolate_references_but_tone_and_model_do_not() {
    let mut state = State::default();
    let env = environment("local/project");
    let config = Config::default();
    state.observe_context(&env, &config);
    let key = state.context.as_ref().unwrap().key.clone();
    let mut controls = config.clone();
    controls.model = "another-model".into();
    controls.reasoning_effort = "high".into();
    state.observe_context(&env, &controls);
    assert_eq!(state.context.as_ref().unwrap().key, key);
    controls.claude_program = "/another/claude-adapter".into();
    state.observe_context(&env, &controls);
    assert_eq!(state.context.as_ref().unwrap().key, key);
    for location in ["ssh/project", "local/other-project"] {
        state.observe_context(&environment(location), &config);
        assert_ne!(state.context.as_ref().unwrap().key, key);
    }
    let mut backend = config.clone();
    backend.provider = agent::Provider::Claude;
    state.observe_context(&env, &backend);
    assert_ne!(state.context.as_ref().unwrap().key, key);
    let mut permission = config.clone();
    permission.access = agent::Access::ReadOnly;
    state.observe_context(&env, &permission);
    assert_ne!(state.context.as_ref().unwrap().key, key);
}

#[test]
fn records_and_untrusted_preferences_stay_bounded() {
    let mut state = State::default();
    let mut storage = Storage::default();
    for number in 0..MAX_ENTRIES + 20 {
        remember(
            &mut state,
            &format!("project-{number}"),
            &format!("thread-{number}"),
        );
    }
    state.store(&mut storage);
    assert!(state.records.len() <= MAX_ENTRIES);
    assert!(State::load(Some(&storage)).records.len() <= MAX_ENTRIES);
    assert!(storage.0[STORAGE_KEY].len() <= MAX_BYTES);
    storage
        .0
        .insert(STORAGE_KEY.into(), "x".repeat(MAX_BYTES + 1));
    assert!(State::load(Some(&storage)).records.is_empty());
    storage.0.insert(STORAGE_KEY.into(), "{bad json}".into());
    assert!(State::load(Some(&storage)).records.is_empty());
}

#[test]
fn reopening_respects_opt_out_and_does_not_replace_a_draft_or_an_active_chat() {
    let mut agents = Agents::load(None);
    let env = environment("project");
    remember(&mut agents.reopen, "project", "thread-id");
    let context = egui::Context::default();
    agents.set_reopen_last_conversation(false);
    agents.begin_reopen(&env, &context);
    assert!(!agents.reopen.active());
    agents.set_reopen_last_conversation(true);
    agents.draft = "An unsent prompt".into();
    agents.begin_reopen(&env, &context);
    assert!(!agents.reopen.active());
    assert_eq!(agents.draft, "An unsent prompt");
    agents.draft.clear();
    let config = agents.config.clone();
    agents
        .chat
        .fixture_mut()
        .apply_view(rode_agent_core::service::ChatView {
            connected: true,
            conversation: "current".into(),
            config,
            ..Default::default()
        });
    agents.begin_reopen(&env, &context);
    assert!(!agents.reopen.active());
    assert_eq!(agents.chat.conversation_id(), Some("current"));
}

#[test]
fn new_chat_clears_the_current_reference_and_pending_discovery_without_sending() {
    let mut agents = Agents::load(None);
    remember(&mut agents.reopen, "project", "thread-id");
    let (sender, reply) = mpsc::channel();
    agents.reopen.job = Some(Job::Discovery {
        saved: Saved {
            conversation: "thread-id".into(),
            native: None,
        },
        reply,
    });
    assert!(agents.start_new_chat());
    assert!(sender.send(Ok(vec![])).is_err());
    assert!(!agents.reopen.active());
    assert!(agents.reopen.attempted);
    assert!(agents.reopen.records.is_empty());
    assert!(!agents.chat.connected());
    assert!(agents.chat.native_id().is_none());
}

#[test]
fn changing_context_or_typing_discards_late_discovery_results() {
    let mut agents = Agents::load(None);
    agents.set_reopen_last_conversation(true);
    remember(&mut agents.reopen, "project", "thread-id");
    for typing in [true, false] {
        let (sender, reply) = mpsc::channel();
        agents.reopen.job = Some(Job::Discovery {
            saved: Saved {
                conversation: "thread-id".into(),
                native: None,
            },
            reply,
        });
        if typing {
            agents.draft = "Keep my draft".into();
            agents.poll_reopen(&environment("project"), &egui::Context::default());
            assert_eq!(agents.draft, "Keep my draft");
        } else {
            agents
                .reopen
                .observe_context(&environment("another-project"), &Config::default());
        }
        assert!(!agents.reopen.active());
        assert!(sender.send(Ok(vec![])).is_err());
        assert!(!agents.chat.connected());
    }
}

#[test]
fn adding_an_attachment_cancels_pending_reopening_and_preserves_the_read_token() {
    for completed in [false, true] {
        let mut agents = Agents::load(None);
        let env = environment("project");
        remember(&mut agents.reopen, "project", "thread-id");
        let (sender, reply) = mpsc::channel();
        agents.reopen.job = Some(Job::Discovery {
            saved: Saved {
                conversation: "thread-id".into(),
                native: None,
            },
            reply,
        });
        let file = rode_agent_core::attachment::Attachment::Document {
            name: "notes.txt".into(),
            text: "Keep this attachment".into(),
        };
        let token = agents.files.begin();
        if completed {
            agents.files.finish(token, Ok(file.clone()));
        }
        agents.poll_reopen(&env, &egui::Context::default());
        assert!(!agents.reopen.active());
        assert!(sender.send(Ok(vec![])).is_err());
        if !completed {
            assert!(agents.files.accepts(token));
            agents.files.finish(token, Ok(file.clone()));
        }
        assert_eq!(agents.files.files, vec![file]);
        assert!(!agents.chat.connected());
    }
}

#[test]
fn an_owned_running_chat_is_not_taken_over_or_replaced_with_another_history_entry() {
    let mut agents = Agents::load(None);
    agents.set_reopen_last_conversation(true);
    let env = environment("project");
    remember(&mut agents.reopen, "project", "thread-id");
    let (sender, reply) = mpsc::channel();
    agents.reopen.job = Some(Job::Discovery {
        saved: Saved {
            conversation: "thread-id".into(),
            native: Some("native-id".into()),
        },
        reply,
    });
    sender
        .send(Ok(vec![Info {
            history_browser: false,
            id: "native-id".into(),
            name: "Existing work".into(),
            root: "/project".into(),
            policy: crate::sessions::fingerprint(&env.plan),
            mode: "Normal".into(),
            provider: agent::Provider::Codex,
            alive: true,
            busy: true,
            status: "Working".into(),
            attached: true,
            controller: None,
            persistent: agent::Persistence::On,
            created: 0,
        }]))
        .unwrap();
    agents.poll_reopen(&env, &egui::Context::default());
    assert!(!agents.reopen.active());
    assert!(agents.chat.native_id().is_none());
    assert!(agents.browser.is_none());
    assert!(!agents.reopen.records.is_empty());
    assert!(
        agents
            .chat
            .messages
            .iter()
            .any(|message| message.text.contains("controlled by another window"))
    );
}

#[test]
fn workspace_reconnection_rearms_the_same_context_without_losing_its_reference() {
    let mut agents = Agents::load(None);
    remember(&mut agents.reopen, "ssh/project", "thread-id");
    agents.reopen.finish();
    agents.leave_project();
    agents
        .reopen
        .observe_context(&environment("ssh/project"), &Config::default());
    assert!(!agents.reopen.attempted);
    assert_eq!(agents.reopen.records.len(), 1);
    agents.reopen.finish();
    agents.stop_project();
    assert!(!agents.reopen.attempted);
    assert_eq!(agents.reopen.records.len(), 1);
}

#[test]
fn startup_preference_roundtrips_without_reconfiguring_or_copying_the_conversation() {
    let mut storage = Storage::default();
    let stale = Agents::load(None);
    let mut agents = Agents::load(None);
    assert!(agents.reopen_last_conversation);
    assert!(Agents::load(Some(&storage)).reopen_last_conversation);
    let config = agents.config.clone();
    agents.chat.notice("Private conversation text");
    agents.set_reopen_last_conversation(true);
    agents.store(&mut storage);
    stale.store(&mut storage);
    assert!(Agents::load(Some(&storage)).reopen_last_conversation);
    assert_eq!(agents.config, config);
    assert!(
        !serde_json::to_string(&storage.0)
            .unwrap()
            .contains("Private conversation text")
    );
    agents.set_reopen_last_conversation(false);
    agents.store(&mut storage);
    assert!(!Agents::load(Some(&storage)).reopen_last_conversation);
    // A window that already saved its explicit edit must not repeat that old
    // choice over a newer edit when unrelated preferences are flushed later.
    let mut other = Agents::load(Some(&storage));
    other.set_reopen_last_conversation(true);
    other.store(&mut storage);
    agents.store(&mut storage);
    assert!(Agents::load(Some(&storage)).reopen_last_conversation);
}
