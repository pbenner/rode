//! Agent chat layout, input, settings and reply rendering regressions.

use super::*;
use std::collections::BTreeMap;

#[test]
fn fresh_and_restored_chats_allow_sending_without_model_discovery_or_login_checks() {
    for provider in Provider::ALL {
        for restored in [false, true] {
            let mut agents = Agents::load(None);
            agents.config.provider = provider;
            agents.draft = "Continue working on this project".into();
            if restored {
                agents.chat =
                    Chat::test_style_view(agent::Personality::Default, agent::Personality::Default);
                agents.chat.fixture_mut().status = "Ready · restored conversation".into();
            }
            assert!(
                agents.send_blocker(false, false).is_none(),
                "{provider:?}, restored={restored}"
            );
            assert!(
                agents
                    .send_blocker(true, false)
                    .unwrap()
                    .contains("Reconnect")
            );
            assert!(agents.send_blocker(false, true).unwrap().contains("dialog"));
        }
    }
}

#[test]
fn blocked_drafts_have_actionable_reasons_and_are_never_discarded() {
    let mut agents = Agents::load(None);
    agents.draft = "Keep this draft".into();
    agents.history_open = true;
    assert!(
        agents
            .send_blocker(false, false)
            .unwrap()
            .contains("History")
    );
    agents.history_open = false;
    agents.attaching = true;
    assert!(
        agents
            .send_blocker(false, false)
            .unwrap()
            .contains("reattach")
    );
    agents.attaching = false;
    agents.files.pending = true;
    assert!(
        agents
            .send_blocker(false, false)
            .unwrap()
            .contains("attachments")
    );
    agents.files.pending = false;
    assert_eq!(agents.draft, "Keep this draft");
    agents.draft = "x".repeat(agent::PROMPT_LIMIT + 1);
    assert!(
        agents
            .send_blocker(false, false)
            .unwrap()
            .contains("32 KiB")
    );
    agents.draft.clear();
    assert!(
        agents
            .send_blocker(false, false)
            .unwrap()
            .contains("Write a message")
    );
}

#[test]
fn chat_surfaces_follow_transparency_without_fading_their_foreground() {
    for theme in [
        theme::Theme::carbon(),
        theme::Theme::builtin("sumie-light").unwrap(),
    ] {
        for (opacity, inset_opacity) in [(1., 1.), (0.6, 0.8), (0., 0.5)] {
            let ctx = egui::Context::default();
            let mut palette = theme.palette;
            palette.background_opacity = opacity;
            palette.popup_opacity = 0.2;
            theme::install(&ctx, palette);
            let mut agents = Agents::load(None);
            agents.config.provider = Provider::Acp;
            agents.draft = "Draft content".into();
            agents.queue.push("Queued content".into()).unwrap();
            for (id, role, text) in [
                ("user", Role::User, "User content"),
                ("assistant", Role::Assistant, "Assistant content"),
            ] {
                agents
                    .chat
                    .fixture_mut()
                    .messages
                    .push_back(agent::protocol::Message {
                        id: id.into(),
                        role,
                        title: id.into(),
                        text: text.into(),
                        tool_state: None,
                    });
            }
            let environment = controller::Environment {
                key: "fixture".into(),
                plan: sandbox::Plan {
                    root: "/project".into(),
                    ..Default::default()
                },
                remote: None,
                python: "python3".into(),
                has_project: true,
            };
            let mut render = || {
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(900., 900.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            agents.render(
                                ui,
                                ctx,
                                view::Facts {
                                    model_servers: &[],
                                    palette,
                                    root: "/project".into(),
                                    host: "Local".into(),
                                    environment: &environment,
                                    offline: false,
                                    unsaved: 0,
                                    modal: false,
                                },
                            );
                        });
                    },
                )
            };
            render();
            let output = render();
            let count = |fill| {
                output
                    .shapes
                    .iter()
                    .filter(|shape| {
                        matches!(
                            &shape.shape, egui::Shape::Rect(rect) if rect.fill == fill
                                && rect.rect.width() > 100. && rect.rect.height() > 30.
                        )
                    })
                    .count()
            };
            assert!(
                count(palette.raised.gamma_multiply(inset_opacity)) >= 1,
                "User message stayed opaque: {} at {opacity}",
                theme.id
            );
            assert!(
                count(palette.background.gamma_multiply(inset_opacity)) >= 2,
                "Reply or composer stayed opaque: {} at {opacity}",
                theme.id
            );
            assert!(
                count(palette.panel.gamma_multiply(inset_opacity)) >= 1,
                "Queue stayed opaque: {} at {opacity}",
                theme.id
            );
            for body in ["User content", "Assistant content", "Draft content"] {
                let text = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.job.text == body => Some(text),
                        _ => None,
                    })
                    .expect(body);
                assert!(
                    text.galley.job.sections.iter().all(|section| {
                        text.override_text_color.unwrap_or(section.format.color).a() == 255
                    }),
                    "Chat text faded with its surface: {body}"
                );
            }
        }
    }
}

#[test]
fn rejected_follow_up_keeps_the_draft_attachments_and_prompt_history() {
    let mut agents = Agents::load(None);
    agents.chat = Chat::test_style_view(agent::Personality::Default, agent::Personality::Default);
    agents.config.codex = "fixture-agent".into();
    agents.draft = "Continue this conversation".into();
    agents
        .files
        .files
        .push(rode_agent_core::attachment::Attachment::Document {
            name: "notes.txt".into(),
            text: "Keep these notes with the draft".into(),
        });
    agents.composer.remember_prompt("Previous prompt".into());
    let files = agents.files.files.clone();
    agents.send(
        &controller::Environment {
            key: "fixture".into(),
            plan: sandbox::Plan {
                root: "/project".into(),
                ..Default::default()
            },
            remote: None,
            python: "/a/different/python".into(),
            has_project: true,
        },
        &egui::Context::default(),
    );
    assert_eq!(agents.draft, "Continue this conversation");
    assert_eq!(agents.files.files, files);
    assert_eq!(
        agents.composer.history().collect::<Vec<_>>(),
        [&"Previous prompt"]
    );
    assert_eq!(agents.chat.native_id(), Some("fixture"));
    assert!(!agents.chat.busy);
    assert!(
        agents
            .chat
            .messages
            .back()
            .unwrap()
            .text
            .contains("Your draft has been kept")
    );
}

#[test]
fn provider_controls_follow_native_selection_and_settings_visibility_without_starting_a_chat() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("widgets.json");
    let ctx = egui::Context::default();
    ui_probe::install_at(&ctx, path.clone());
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.agents.config.codex = "fixture-agent".into();
    app.agents.settings = true;
    let frame = |app: &mut EditorApp, events| {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., 800.),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.agent_ui(ui, ctx));
            },
        );
        let snapshot = std::fs::read_to_string(&path).unwrap();
        assert!(!snapshot.contains("fixture-agent"));
        serde_json::from_str::<serde_json::Value>(&snapshot).unwrap()
    };
    let has = |state: &serde_json::Value, name: &str| {
        state["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|button| button["name"] == name && button["enabled"] == true)
    };
    let click = |app: &mut EditorApp, state: &serde_json::Value, name: &str| {
        let target = state["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|button| button["name"] == name)
            .unwrap();
        let rect: [f32; 4] = serde_json::from_value(target["rect"].clone()).unwrap();
        let point = egui::pos2((rect[0] + rect[2]) / 2., (rect[1] + rect[3]) / 2.);
        frame(app, vec![egui::Event::PointerMoved(point)]);
        for pressed in [true, false] {
            frame(
                app,
                vec![egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        frame(app, vec![])
    };
    frame(&mut app, vec![]);
    let state = frame(&mut app, vec![]);
    assert!(has(&state, "agent-codex-executable"));
    let menu = click(&mut app, &state, "agent-provider-menu");
    for provider in ["Codex", "Claude", "Local", "Acp"] {
        assert!(has(&menu, &format!("agent-provider-{provider}")));
    }
    let selected = click(&mut app, &menu, "agent-provider-Acp");
    assert_eq!(app.agents.config.provider, Provider::Acp);
    assert!(has(&selected, "agent-acp-executable"));
    assert!(!has(&selected, "agent-codex-executable"));
    let closed = click(&mut app, &selected, "agent-settings");
    assert!(!app.agents.settings);
    assert!(!has(&closed, "agent-acp-executable"));
    assert!(!app.agents.chat.busy && !app.agents.chat.connected());

    app.agents.settings = true;
    app.agents.chat.fixture_mut().busy = true;
    app.agents.chat.notice("Keep this conversation");
    let config = app.agents.config.clone();
    frame(&mut app, vec![]);
    let state = frame(&mut app, vec![]);
    assert!(has(&state, "agent-show-completed-tools"));
    click(&mut app, &state, "agent-show-completed-tools");
    assert!(app.agents.show_completed_tools && app.agents.pending);
    assert!(app.agents.chat.busy);
    assert_eq!(app.agents.config, config);
    assert_eq!(
        app.agents.chat.messages.back().unwrap().text,
        "Keep this conversation"
    );
}

#[test]
fn composer_empty_probe_tracks_processed_edits_without_exposing_the_draft() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("widgets.json");
    let ctx = egui::Context::default();
    ui_probe::install_at(&ctx, path.clone());
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.agents.config.codex = "fixture-agent".into();
    app.agents.draft = "Retained private draft\n".repeat(80);
    let frame = |app: &mut EditorApp, events| {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 700.),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.agent_ui(ui, ctx));
            },
        );
        let snapshot = std::fs::read_to_string(&path).unwrap();
        assert!(!snapshot.contains("Retained private draft"));
        serde_json::from_str::<serde_json::Value>(&snapshot).unwrap()
    };
    let empty = |state: &serde_json::Value| {
        state["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|button| button["name"] == "agent-composer-empty" && button["focused"] == true)
    };
    frame(&mut app, vec![]);
    let id = egui::Id::new("agent-composer");
    ctx.memory_mut(|memory| memory.request_focus(id));
    let retained = frame(&mut app, vec![]);
    assert!(!empty(&retained));
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let cleared = frame(
        &mut app,
        vec![
            key(Key::A, egui::Modifiers::COMMAND),
            key(Key::Backspace, egui::Modifiers::NONE),
        ],
    );
    assert!(app.agents.draft.is_empty());
    assert!(empty(&cleared));
    assert!(cleared["pass"].as_u64().unwrap() > retained["pass"].as_u64().unwrap());
    let typed = frame(&mut app, vec![egui::Event::Text("Next prompt".into())]);
    assert!(!empty(&typed));
    assert_eq!(app.agents.draft, "Next prompt");
    assert!(!app.agents.chat.busy);
    assert!(app.agents.chat.messages.is_empty());
}

#[test]
fn mismatched_host_tones_show_the_actual_setting_and_keep_the_draft_and_queue() {
    for (width, height) in [(650., 900.), (320., 650.)] {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.agents.config.codex = "fixture-agent".into();
        app.agents.config.personality = agent::Personality::Panne;
        app.agents.chat =
            Chat::test_style_view(agent::Personality::Panne, agent::Personality::Default);
        app.agents.draft = "Keep this draft".into();
        app.agents
            .queue
            .push("Keep this queued task".into())
            .unwrap();
        let head = app.agents.queue.head_id();
        let mut render = |events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, height),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.agent_ui(ui, ctx));
                },
            )
        };
        render(vec![]);
        let output = render(vec![]);
        let (button, clip) = layout::tests::button_frame(&output, "Use Default tone");
        assert!(clip.contains_rect(button));
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,egui::Shape::Text(text) if text.galley.text().contains("Tone not applied: Panne"))));
        app.send_agent(&ctx);
        assert_eq!(app.agents.config.personality, agent::Personality::Panne);
        assert_eq!(app.agents.draft, "Keep this draft");
        assert_eq!(app.agents.queue.head_id(), head);
        assert!(!app.agents.chat.busy);
        let target = button.center();
        // Acceptance is explicit and still waits for a correlated reply; it
        // must not send the held draft or resume the queue as a side effect.
        for pressed in [true, false] {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, height),
                    )),
                    events: vec![
                        egui::Event::PointerMoved(target),
                        egui::Event::PointerButton {
                            pos: target,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.agent_ui(ui, ctx));
                },
            );
        }
        assert_eq!(app.agents.config.personality, agent::Personality::Default);
        assert_eq!(app.agents.draft, "Keep this draft");
        assert_eq!(app.agents.queue.head_id(), head);
        assert!(matches!(
            app.agents
                .chat
                .response_style_status(agent::Personality::Default),
            Some(agent::response_style::Status::Pending(_))
        ));
    }
}

#[test]
fn new_chat_rejects_active_work_without_discarding_the_conversation_or_queue() {
    let mut agents = Agents::load(None);
    assert_eq!(agents.chat.persistence(), agent::Persistence::Auto);
    agents.chat.set_persistence(agent::Persistence::On).unwrap();
    agents.draft = "unsent draft".into();
    agents.queue.push("queued work".into()).unwrap();
    agents
        .chat
        .fixture_mut()
        .messages
        .push_back(agent::protocol::Message {
            id: "working-message".into(),
            role: Role::User,
            title: "You".into(),
            text: "current work".into(),
            tool_state: None,
        });
    agents.chat.fixture_mut().busy = true;
    let queued = agents.queue.head_id();
    assert!(!agents.start_new_chat());
    assert!(agents.chat.busy);
    assert_eq!(agents.chat.messages.len(), 1);
    assert_eq!(agents.queue.head_id(), queued);
    assert_eq!(agents.draft, "unsent draft");
    // Pending attachment is busy too. A failed attachment can retain its UI
    // marker after becoming idle; that marker must not block recovery forever.
    agents.attaching = true;
    assert!(!agents.start_new_chat());
    assert_eq!(agents.chat.messages.len(), 1);
    assert_eq!(agents.queue.head_id(), queued);
    agents.chat.fixture_mut().busy = false;
    assert!(agents.start_new_chat());
    assert_eq!(agents.chat.persistence(), agent::Persistence::Auto);
    assert!(!agents.attaching);
    assert!(agents.chat.messages.is_empty());
    assert!(agents.queue.is_empty());
    assert_eq!(agents.draft, "unsent draft");
    assert!(agents.focus);
}

#[test]
fn recovery_actions_fit_the_panel_and_preserve_unsent_work() {
    for scale in [0.75, 1., 1.5] {
        for width in [320., 650.] {
            let ctx = egui::Context::default();
            let cc = eframe::CreationContext::_new_kittest(ctx.clone());
            let mut app = EditorApp::new(
                &cc,
                Startup {
                    theme: Some("studio-neutral".into()),
                    ..Default::default()
                },
            );
            ctx.set_zoom_factor(scale);
            app.agents.config.provider = Provider::Acp;
            app.agents.draft = "unsent draft".into();
            app.agents
                .chat
                .fixture_mut()
                .apply_view(rode_agent_core::service::ChatView {
                    recoverable: true,
                    conversation: "saved-thread".into(),
                    config: app.agents.config.clone(),
                    ..Default::default()
                });
            let mut render = || {
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 900.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| app.agent_ui(ui, ctx));
                    },
                )
            };
            render();
            let output = render();
            for label in ["Recover agent", "Recovery options"] {
                let (rect, clip) = layout::tests::button_frame(&output, label);
                assert!(
                    clip.contains_rect(rect),
                    "{label} clipped at {width}, scale {scale}: {rect:?} in {clip:?}"
                );
            }
            assert_eq!(app.agents.draft, "unsent draft");
            assert!(app.agents.chat.recoverable());
        }
    }
}

#[test]
fn chat_header_actions_fit_inside_the_visible_panel() {
    for scale in [0.75, 1., 1.25, 1.5] {
        for theme in ["phosphor", "studio", "studio-neutral", "studio-hacker"] {
            for (width, oversized, personality) in [
                (1100., false, agent::Personality::Default),
                (650., false, agent::Personality::Default),
                (320., false, agent::Personality::Default),
                (260., false, agent::Personality::Default),
                (650., true, agent::Personality::Default),
                (320., false, agent::Personality::Panne),
                (260., false, agent::Personality::Panne),
                (650., true, agent::Personality::Panne),
            ] {
                let ctx = egui::Context::default();
                let cc = eframe::CreationContext::_new_kittest(ctx.clone());
                let mut app = EditorApp::new(
                    &cc,
                    Startup {
                        theme: Some(theme.into()),
                        ..Default::default()
                    },
                );
                ctx.set_zoom_factor(scale);
                app.agents.config.provider = Provider::Claude;
                app.agents.config.personality = personality;
                let status_text = agent::account::Status::Unknown.label();
                let mut render = || {
                    ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 800.),
                            )),
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| {
                                if oversized {
                                    ui.set_min_width(width * 2.);
                                }
                                app.agent_ui(ui, ctx);
                            });
                        },
                    )
                };
                render();
                let output = render();
                let button_bounds = |label| layout::tests::button_frame(&output, label).0;
                let model = button_bounds("Model: agent");
                let access = button_bounds("Permissions");
                let send = button_bounds("Send");
                let persist = button_bounds("Persist: Auto");
                if width >= 650. {
                    for rect in [model, access, persist] {
                        assert!(
                            (rect.center().y - send.center().y).abs() <= 1.,
                            "Composer controls must share the Send row in {theme}, width={width}, scale={scale}: {send:?} vs {rect:?}"
                        );
                    }
                    assert!(
                        send.right() < model.left()
                            && model.right() < access.left()
                            && access.right() < persist.left()
                    );
                    let history = button_bounds("History");
                    let running = button_bounds("Running");
                    let status = layout::tests::text_bounds(&output, status_text);
                    assert!(
                        (history.center().y - running.center().y).abs() <= 1.
                            && (status.center().y - running.center().y).abs() <= 1.,
                        "Session controls must share one header row"
                    );
                }
                assert!(
                    (model.top() - access.top()).abs() <= 0.5
                        && (model.bottom() - access.bottom()).abs() <= 0.5,
                    "Model/Access misaligned in {theme} at {width}, scale={scale}: {model:?} vs {access:?}"
                );
                for label in [
                    "Send",
                    "Model: agent",
                    "Permissions",
                    personality.button(),
                    "New chat",
                    "History",
                    "Running",
                    "Attach…",
                    "Skills…",
                    "Persist: Auto",
                ] {
                    let (rect, clip) = layout::tests::button_frame(&output, label);
                    assert!(
                        clip.shrink(1.).contains_rect(rect),
                        "{label} clipped in {theme} at {width}, scale={scale}, oversized={oversized}: button={rect:?}, clip={clip:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn compact_chat_toolbars_fit_working_and_stopping_agents() {
    for theme in ["phosphor", "studio", "studio-hacker"] {
        for width in [220., 260., 320., 650.] {
            for (stopping, active) in [(false, "Stop"), (true, "Close process")] {
                let ctx = egui::Context::default();
                let mut app = EditorApp::new(
                    &eframe::CreationContext::_new_kittest(ctx.clone()),
                    Startup {
                        theme: Some(theme.into()),
                        ..Default::default()
                    },
                );
                app.agents.config.provider = Provider::Claude;
                // An in-flight turn awaiting initialization needs no backend
                // process. Cancellation still enters the real stopping state.
                let chat = app.agents.chat.fixture_mut();
                chat.apply_view(rode_agent_core::service::ChatView {
                    conversation: "layout-fixture".into(),
                    busy: true,
                    status: "Working".into(),
                    ..Default::default()
                });
                if stopping {
                    chat.cancel();
                }
                assert!(app.agents.chat.busy);
                assert_eq!(app.agents.chat.stopping(), stopping);
                let mut frame = || {
                    ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 800.),
                            )),
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| app.agent_ui(ui, ctx));
                        },
                    )
                };
                frame();
                let output = frame();
                let mut buttons = Vec::new();
                for label in [
                    "Queue",
                    active,
                    "Attach…",
                    "Model: agent",
                    "Permissions",
                    "Persist: Auto",
                ] {
                    let (rect, clip) = layout::tests::button_frame(&output, label);
                    assert!(
                        clip.shrink(1.).contains_rect(rect),
                        "{label} clipped in {theme}, width={width}, stopping={stopping}: {rect:?} vs {clip:?}"
                    );
                    for (previous_label, previous) in &buttons {
                        assert!(
                            rect.intersect(*previous).area() <= 0.,
                            "Toolbar buttons {label}/{previous_label} overlap in {theme}, width={width}: {rect:?} vs {previous:?}"
                        );
                    }
                    buttons.push((label, rect));
                }
            }
        }
    }
}

#[test]
fn long_responses_wrap_to_the_visible_chat_width_after_resizing() {
    for (body, code) in [
        (
            "A long response should remain readable in the chat panel. ".repeat(80),
            false,
        ),
        (
            format!("https://example.invalid/{}", "longpath".repeat(200)),
            false,
        ),
        (format!("    result = '{}'", "value".repeat(200)), true),
    ] {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.agents.config.provider = Provider::Acp;
        app.agents
            .chat
            .fixture_mut()
            .messages
            .push_back(agent::protocol::Message {
                id: "wrapped-response".into(),
                tool_state: None,
                role: Role::Assistant,
                title: "Agent".into(),
                text: if code {
                    format!("```text\n{body}\n```")
                } else {
                    body.clone()
                },
            });
        for (width, oversized) in [
            (1100., false),
            (500., false),
            (320., false),
            (1100., true),
            (500., true),
        ] {
            let mut output = None;
            for _ in 0..2 {
                output = Some(ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 800.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            if oversized {
                                ui.set_min_width(width * 2.);
                            }
                            app.agent_ui(ui, ctx);
                        });
                    },
                ));
            }
            let output = output.unwrap();
            let (shape, text) = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == body.trim_end() => {
                        Some((shape, text))
                    }
                    _ => None,
                })
                .expect("rendered response text");
            assert!(text.galley.rows.len() > 1);
            assert!(
                text.pos.x + text.galley.size().x <= shape.clip_rect.right() + 1.,
                "response overruns visible chat: width={width}, right={}, clip={}",
                text.pos.x + text.galley.size().x,
                shape.clip_rect.right()
            );
            assert!(!text.galley.elided);
        }
    }
}

#[test]
fn copy_response_copies_displayed_content_without_code_fences() {
    for (source, expected) in [
        (
            "```text\nCommit title\n\n- change\n```",
            "Commit title\n\n- change",
        ),
        (
            "Intro\n\n```rust\n  let value = `literal`;\n```\n\nOutro",
            "Intro\n\n  let value = `literal`;\n\nOutro",
        ),
        (
            "**Math** \\(v\\mapsto Rv\\) and $x_i$\n\n\\[W Rv=R Wv\\]\n\n```latex\n\\frac{1}{2}\n```",
            "Math \\(v\\mapsto Rv\\) and $x_i$\n\n\\[W Rv=R Wv\\]\n\n\\frac{1}{2}",
        ),
    ] {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.agents.config.provider = Provider::Acp;
        app.agents
            .chat
            .fixture_mut()
            .apply_view(rode_agent_core::service::ChatView {
                config: app.agents.config.clone(),
                account: agent::account::Status::SignedIn,
                ..Default::default()
            });
        app.agents
            .chat
            .fixture_mut()
            .messages
            .push_back(agent::protocol::Message {
                id: "copy-response-test".into(),
                tool_state: None,
                role: Role::Assistant,
                title: "Agent".into(),
                text: source.into(),
            });
        let mut frame = |events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900., 760.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.agent_ui(ui, ctx));
                },
            )
        };
        let output = frame(vec![]);
        let point = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Agent" => Some(
                    text.pos
                        + egui::vec2(text.galley.size().x + 8. + 13., text.galley.size().y / 2.),
                ),
                _ => None,
            })
            .expect("assistant message header");
        let pointer = |pressed| egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(point), pointer(true)]);
        let output = frame(vec![pointer(false)]);
        assert!(
            output.platform_output.commands.iter().any(|command| {
                matches!(command, egui::OutputCommand::CopyText(text) if text == expected)
            }),
            "Copy response did not copy the displayed text"
        );
    }
}

#[test]
fn busy_submission_queues_without_starting_another_turn_and_replacement_clears_it() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.agents.chat.fixture_mut().busy = true;
    app.agents.draft = "Follow up after this task".into();
    app.send_agent(&ctx);
    assert_eq!(app.agents.queue.next(), Some("Follow up after this task"));
    assert!(app.agents.draft.is_empty());
    assert!(!app.agents.chat.connected());
    assert!(app.agents.chat.messages.is_empty());
    app.agents.chat.fixture_mut().busy = false;
    app.dialog = Dialog::Shortcuts;
    app.dispatch_agent_queue(&ctx);
    assert_eq!(app.agents.queue.next(), Some("Follow up after this task"));
    app.agents.replace_chat();
    assert!(app.agents.queue.is_empty());
}

#[test]
fn failed_queue_submission_keeps_the_prompt_and_draft_and_pauses_dispatch() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.agents.config.codex = "invalid\0executable".into();
    app.agents.queue.push("retained follow-up".into()).unwrap();
    app.agents.draft = "unfinished draft".into();
    app.dispatch_agent_queue(&ctx);
    assert!(!app.agents.queue.is_empty());
    assert!(app.agents.queue.next().is_none());
    assert_eq!(app.agents.draft, "unfinished draft");
    assert!(!app.agents.chat.busy);
    assert!(
        app.agents
            .chat
            .messages
            .iter()
            .any(|message| message.text.contains("Queued prompt was not sent"))
    );
}

#[test]
fn response_selection_copies_across_prose_and_code_without_editing() {
    let ctx = egui::Context::default();
    let source = "**Alpha** *βeta*\n\n```rust\nlet value = 1;\n```\n\nOmega end";
    let frame = |events| {
        let mut output = None;
        let full = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    output = Some(render_message(ui, source, theme::Palette::default(), false));
                });
            },
        );
        (full, output.unwrap())
    };
    let (_, output) = frame(vec![]);
    let display = output.galley.text().to_owned();
    assert_eq!(display, "Alpha βeta\n\nlet value = 1;\n\nOmega end");
    let start = 6;
    let end = display.chars().count() - 4;
    let position = |index| {
        output.galley_pos
            + output
                .galley
                .pos_from_cursor(egui::text::CCursor::new(index))
                .center()
                .to_vec2()
    };
    let from = position(start);
    let to = position(end);
    let pointer = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(vec![egui::Event::PointerMoved(from), pointer(from, true)]);
    frame(vec![egui::Event::PointerMoved(to)]);
    let (_, output) = frame(vec![pointer(to, false)]);
    assert!(output.response.has_focus());
    assert_eq!(
        output.cursor_range.unwrap().as_sorted_char_range(),
        start..end
    );
    let (full, _) = frame(vec![egui::Event::Copy]);
    let expected: String = display.chars().skip(start).take(end - start).collect();
    assert!(full.platform_output.commands.iter().any(
        |command| matches!(command, egui::OutputCommand::CopyText(text) if text == &expected)
    ));
    let secondary = |pressed| egui::Event::PointerButton {
        pos: to,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(vec![secondary(true)]);
    frame(vec![secondary(false)]);
    let (full, output) = frame(vec![]);
    assert_eq!(
        output
            .state
            .cursor
            .range(&output.galley)
            .unwrap()
            .as_sorted_char_range(),
        start..end
    );
    let copy_position = full
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Copy selection" => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            _ => None,
        })
        .expect("copy selection menu item");
    frame(vec![
        egui::Event::PointerMoved(copy_position),
        pointer(copy_position, true),
    ]);
    let (full, _) = frame(vec![pointer(copy_position, false)]);
    assert!(full.platform_output.commands.iter().any(
        |command| matches!(command, egui::OutputCommand::CopyText(text) if text == &expected)
    ));
    output.response.request_focus();
    let (_, output) = frame(vec![
        egui::Event::Text("replacement".into()),
        egui::Event::Paste("injected".into()),
        egui::Event::Cut,
    ]);
    assert!(output.response.has_focus());
    assert_eq!(output.galley.text(), display);
}

#[test]
fn response_selection_survives_streaming_updates() {
    let ctx = egui::Context::default();
    let frame = |text: &str, events| {
        let mut output = None;
        let full = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    output = Some(render_message(ui, text, theme::Palette::default(), false));
                });
            },
        );
        (full, output.unwrap())
    };
    let (_, mut output) = frame("Alpha **βeta**", vec![]);
    output
        .state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(6),
            egui::text::CCursor::new(10),
        )));
    output.state.store(&ctx, output.response.id);
    output.response.request_focus();
    let (full, output) = frame(
        "Alpha **βeta**\n\n```rust\nlet value = 1;\n```",
        vec![egui::Event::Copy],
    );
    assert_eq!(output.cursor_range.unwrap().as_sorted_char_range(), 6..10);
    assert!(
        full.platform_output.commands.iter().any(
            |command| matches!(command, egui::OutputCommand::CopyText(text) if text == "βeta")
        )
    );
}

#[test]
fn composer_sends_enter_preserves_multiline_text_and_confirms_ime_without_sending() {
    let ctx = egui::Context::default();
    let mut draft = String::new();
    let mut composing = false;
    let id = egui::Id::new("agent-composer");
    let mut frame = |mut events: Vec<egui::Event>, focused: bool, modal: bool| {
        events.push(egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        let mut send = false;
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.memory_mut(|m| m.request_focus(if focused { id } else { id.with("other") }));
                    send = text_submit(ui, id, modal, &mut composing);
                    ui.add(
                        crate::text_edit::TextEdit::multiline(&mut draft)
                            .id(id)
                            .return_key(egui::KeyboardShortcut::new(
                                egui::Modifiers::SHIFT,
                                Key::Enter,
                            )),
                    );
                });
            },
        );
        (send, draft.clone())
    };
    let enter = |modifiers, repeat| egui::Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers,
    };
    assert!(!frame(vec![egui::Event::Text("one".into())], true, false).0);
    assert_eq!(
        frame(vec![enter(egui::Modifiers::SHIFT, false)], true, false),
        (false, "one\n".into())
    );
    assert_eq!(
        frame(vec![egui::Event::Paste("two\nthree".into())], true, false),
        (false, "one\ntwo\nthree".into())
    );
    assert_eq!(
        frame(vec![enter(egui::Modifiers::NONE, false)], true, false),
        (true, "one\ntwo\nthree".into())
    );
    // egui derives repeat from its held-key state, not the raw event flag.
    ctx.input_mut(|input| {
        input.keys_down.insert(Key::Enter);
    });
    assert!(!frame(vec![enter(egui::Modifiers::NONE, true)], true, false).0);
    assert!(!frame(vec![enter(egui::Modifiers::NONE, false)], true, true).0);
    assert!(!frame(vec![enter(egui::Modifiers::NONE, false)], false, false).0);
    assert!(!frame(vec![egui::Event::Ime(egui::ImeEvent::Enabled)], true, false).0);
    assert!(
        !frame(
            vec![
                egui::Event::Ime(egui::ImeEvent::Preedit("候".into())),
                enter(egui::Modifiers::NONE, false)
            ],
            true,
            false
        )
        .0
    );
    assert!(
        !frame(
            vec![
                egui::Event::Ime(egui::ImeEvent::Commit("候".into())),
                enter(egui::Modifiers::NONE, false)
            ],
            true,
            false
        )
        .0
    );
    assert!(frame(vec![enter(egui::Modifiers::NONE, false)], true, false).0);
}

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
#[test]
fn untouched_agent_display_preferences_preserve_another_windows_explicit_choice() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("app.ron");
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
    let mut stale_storage = crate::persistence::Preferences::open(path.clone(), wake.clone());
    let stale = Agents::load(Some(&stale_storage));
    let mut reset_storage = crate::persistence::Preferences::open(path.clone(), wake.clone());
    let mut reset = Agents::load(Some(&reset_storage));
    let mut editing_storage = crate::persistence::Preferences::open(path.clone(), wake.clone());
    let mut editing = Agents::load(Some(&editing_storage));
    editing.set_show_completed_tools(true);
    editing.store(&mut editing_storage);
    drop(editing_storage);

    // Closing an unchanged window must not serialize its implicit false value
    // over an explicit choice written since that window's initial load.
    stale.store(&mut stale_storage);
    drop(stale_storage);
    let latest = crate::persistence::Preferences::open(path.clone(), wake.clone());
    assert!(Agents::load(Some(&latest)).show_completed_tools);
    drop(latest);

    // An intentional reset still wins even though it equals this window's
    // original implicit default; do not confuse it with an untouched default.
    reset.set_show_completed_tools(false);
    reset.store(&mut reset_storage);
    drop(reset_storage);
    let latest = crate::persistence::Preferences::open(path, wake);
    assert!(!Agents::load(Some(&latest)).show_completed_tools);
}

#[test]
fn project_preferences_restore_without_persisting_conversation_content() {
    let mut agents = Agents::load(None);
    assert!(!agents.show_completed_tools);
    agents.set_show_completed_tools(true);
    agents.key = "host /project".into();
    agents.config.provider = Provider::Local;
    agents.config.local_model = "installed-model".into();
    agents.chat.notice("private conversation content");
    agents.save_config();
    let mut storage = Storage::default();
    agents.store(&mut storage);
    let restored = Agents::load(Some(&storage));
    assert!(restored.show_completed_tools);
    assert_eq!(
        restored.preferences["host /project"].local_model,
        "installed-model"
    );
    assert!(!storage.0["agent_preferences"].contains("private conversation content"));
}

#[test]
fn encrypted_composer_taint_is_shared_by_checkpoint_consumers_until_the_draft_is_empty() {
    let mut agents = Agents::load(None);
    agents.draft = "Private unsent text".into();
    assert!(agents.checkpoint_draft(true).is_none());
    assert!(agents.checkpoint_draft(false).is_none());
    agents.draft.push_str(" after disconnect");
    assert!(agents.checkpoint_draft(false).is_none());
    agents.draft.clear();
    assert_eq!(agents.checkpoint_draft(false), Some(""));
    agents.draft = "Ordinary draft".into();
    assert_eq!(agents.checkpoint_draft(false), Some("Ordinary draft"));
}
