//! Window session policy, queued command and guarded lifetime regressions.
use super::*;

#[test]
fn commands_from_a_closing_modal_restore_terminal_focus_after_the_release_frame() {
    for passes in [1, 2, 4] {
        for batched in [false, true] {
            let ctx = egui::Context::default();
            ctx.options_mut(|options| {
                options.max_passes = std::num::NonZeroUsize::new(passes).unwrap()
            });
            let cc = eframe::CreationContext::_new_kittest(ctx.clone());
            let mut app = EditorApp::new(&cc, Startup::default());
            let mut workspace = crate::app::tests::remote_workspace();
            workspace.remote = None;
            app.workspace.set_fixture(Some(workspace));
            let (terminal, _stream) = Terminal::fixture_native(&ctx, "Shell".into());
            app.add_terminal_view(terminal, "shell".into(), "Shell".into());
            app.new_file();
            // Opening a file can leave its focus transfer pending while the
            // command palette owns the next frame.
            app.focus_editor(&ctx);
            let mut open = true;
            let mut button = egui::Rect::NOTHING;
            let mut render = |app: &mut EditorApp, events| {
                let _ = ctx.run(
                    egui::RawInput {
                        events,
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1380., 900.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        app.navigation.begin_layout();
                        app.route_input(ctx);
                        app.workspace_content(ctx);
                        if open {
                            egui::Modal::new(egui::Id::new("command-modal")).show(ctx, |ui| {
                                let response = ui.button("Run command");
                                button = response.rect;
                                if response.clicked() {
                                    open = false;
                                    app.dialog = Dialog::None;
                                    app.send_terminal_command(":".into(), app.session_plan(), ctx);
                                    ctx.request_repaint();
                                }
                            });
                        }
                        app.navigation_finish(ctx);
                    },
                );
                button
            };
            app.dialog = Dialog::Commands;
            render(&mut app, vec![]);
            let pos = render(&mut app, vec![]).center();
            let event = |pressed| egui::Event::PointerButton {
                pos,
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: egui::Modifiers::NONE,
            };
            if batched {
                render(
                    &mut app,
                    vec![egui::Event::PointerMoved(pos), event(true), event(false)],
                );
            } else {
                render(&mut app, vec![egui::Event::PointerMoved(pos), event(true)]);
                render(&mut app, vec![event(false)]);
            }
            for _ in 0..8 {
                render(&mut app, vec![]);
            }
            assert!(app.dialog == Dialog::None, "Command was not selected");
            assert!(
                Terminal::project_focused(&ctx),
                "Closing modal lost terminal focus (passes={passes}, batched={batched})"
            );
            render(
                &mut app,
                vec![egui::Event::Key {
                    key: Key::P,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                }],
            );
            assert!(
                app.dialog == Dialog::Commands,
                "The next palette shortcut was trapped in hidden source input"
            );
        }
    }
}

#[test]
fn delayed_attachments_preserve_newer_dialogs_and_their_focus() {
    for hidden in [false, true] {
        for dialog in [Dialog::Commands, Dialog::Folder, Dialog::Sessions] {
            let ctx = egui::Context::default();
            let cc = eframe::CreationContext::_new_kittest(ctx.clone());
            let mut app = EditorApp::new(&cc, Startup::default());
            let mut workspace = crate::app::tests::remote_workspace();
            workspace.remote = None;
            app.workspace.set_fixture(Some(workspace));
            let plan = app.session_plan();
            let info: rode_session::Info = serde_json::from_value(serde_json::json!({
                "id": "retained", "name": "Retained shell", "root": plan.root,
                "policy": service::fingerprint(&plan), "mode": plan.label(), "alive": true,
                "clients": 1, "created": 0, "exit_code": null, "persistent": false
            }))
            .unwrap();
            let (terminal, _stream) = Terminal::fixture_native(&ctx, "Retained shell".into());
            app.add_terminal_view(terminal, info.id.clone(), info.name.clone());
            let _other_stream = if hidden {
                let (terminal, stream) = Terminal::fixture_native(&ctx, "Other shell".into());
                app.add_terminal_view(terminal, "other".into(), "Other shell".into());
                Some(stream)
            } else {
                None
            };
            let sessions = dialog == Dialog::Sessions;
            app.set_dialog(dialog);
            let focus = egui::Id::new("newer-dialog-input");
            ctx.memory_mut(|memory| memory.request_focus(focus));
            // The session reply was sent before a newer palette/picker opened.
            app.attach_info(info, &ctx, true);
            if sessions {
                assert!(
                    app.dialog == Dialog::None,
                    "Explicit session selection must still close its own manager"
                );
            } else {
                assert!(
                    app.dialog != Dialog::None,
                    "A late attachment closed the newer dialog (hidden={hidden})"
                );
                assert!(
                    ctx.memory(|memory| memory.has_focus(focus)),
                    "A late attachment stole dialog focus"
                );
            }
        }
    }
}

#[test]
fn a_refused_session_end_keeps_the_allocation_available_for_retry() {
    let plan = sandbox::Plan::default();
    let mut sessions = Sessions::default();
    let info: rode_session::Info = serde_json::from_value(serde_json::json!({
        "id": "owner", "name": "Allocation", "root": plan.root,
        "policy": "policy", "mode": "NORMAL MODE", "alive": true,
        "clients": 1, "created": 0, "exit_code": null, "persistent": true
    }))
    .unwrap();
    sessions.available.push(info);
    let reply = |response| {
        Ok(project::Response::Sessions(service::Reply {
            response,
            executable: "fixture-helper".into(),
            prefix: vec![],
        }))
    };
    let failed = sessions
        .complete(
            &Job::End("owner".into()),
            reply(rode_session::Response::Error("End refused".into())),
            &plan,
        )
        .unwrap();
    assert_eq!(failed.notice.as_deref(), Some("End refused"));
    assert!(failed.ended.is_none());
    assert_eq!(sessions.available.len(), 1);
    let accepted = sessions
        .complete(
            &Job::End("owner".into()),
            reply(rode_session::Response::Ok),
            &plan,
        )
        .unwrap();
    assert_eq!(accepted.ended.as_deref(), Some("owner"));
    sessions.finish_end(&mut None, "owner");
    assert!(sessions.available.is_empty());
}

#[test]
fn discovery_does_not_block_mutations_or_overwrite_newer_session_state() {
    for discovery_first in [false, true] {
        for stale_error in [false, true] {
            let mut sessions = Sessions::default();
            let plan = sandbox::Plan::default();
            let reply = |response| {
                Ok(project::Response::Sessions(service::Reply {
                    response,
                    executable: "fixture-helper".into(),
                    prefix: vec![],
                }))
            };
            let fresh: rode_session::Info = serde_json::from_value(serde_json::json!({
                "id": "owner", "name": "Allocation", "root": plan.root,
                "policy": "policy", "mode": "NORMAL MODE", "alive": true,
                "clients": 1, "created": 0, "exit_code": null, "persistent": true
            }))
            .unwrap();

            assert!(sessions.begin_request(&Job::List));
            assert!(
                !sessions.busy(),
                "Background discovery disabled user controls"
            );
            assert!(!sessions.begin_request(&Job::List));
            assert!(sessions.begin_request(&Job::Persistence));
            sessions.persistence_pending = true;
            assert!(!sessions.begin_request(&Job::Rename));
            let mut terminal = None;
            for discovery in [discovery_first, !discovery_first] {
                if discovery {
                    // This reply was captured before the lifetime edit. Neither
                    // an old empty list nor an old error may undo its state.
                    let result = if stale_error {
                        Err("Old discovery connection failed".into())
                    } else {
                        reply(rode_session::Response::Sessions(vec![]))
                    };
                    sessions.complete(&Job::List, result, &plan).unwrap();
                    assert_eq!(sessions.busy(), discovery_first);
                    assert_eq!(sessions.persistence_pending, discovery_first);
                } else {
                    let completion = sessions
                        .complete(
                            &Job::Persistence,
                            reply(rode_session::Response::Session(fresh.clone())),
                            &plan,
                        )
                        .unwrap();
                    sessions.update_info(&mut terminal, completion.info.unwrap());
                }
            }
            assert_eq!(sessions.available.len(), 1);
            assert!(sessions.available[0].persistent);
            assert!(!sessions.busy());
            assert!(!sessions.lifetime_pending());
            // A subsequent, non-overlapping discovery is still authoritative.
            assert!(sessions.begin_request(&Job::List));
            sessions
                .complete(
                    &Job::List,
                    reply(rode_session::Response::Sessions(vec![])),
                    &plan,
                )
                .unwrap();
            assert!(sessions.available.is_empty());
        }
    }
}

#[test]
fn closing_an_ordinary_project_releases_hidden_shells_and_keeps_cleanup_pending() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.workspace
        .set_fixture(Some(crate::app::tests::remote_workspace()));
    let mut streams = Vec::new();
    for name in ["Hidden shell", "Active shell"] {
        let (terminal, stream) = Terminal::fixture_native(&ctx, name.into());
        app.add_terminal_view(terminal, name.into(), name.into());
        streams.push(stream);
    }
    app.guarded(Action::CloseProject, &ctx);
    assert!(app.terminal.is_none());
    assert!(app.sessions.tabs().is_empty());
    assert!(app.sessions.lifetime_pending());
    streams[0].end();
    assert!(app.sessions.lifetime_pending());
    streams[1].end();
    assert!(!app.sessions.lifetime_pending());
}

#[test]
fn reattachment_accepts_both_user_modes_but_not_other_roots_or_policies() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx);
    let mut app = EditorApp::new(&cc, Startup::default());
    let mut workspace = crate::app::tests::remote_workspace();
    workspace.plan = sandbox::Plan {
        root: workspace.root.clone(),
        active: true,
        requested: true,
        prefix: vec!["sandbox".into(), "--".into()],
        ..Default::default()
    };
    app.workspace.set_fixture(Some(workspace));
    for sandboxed in [false, true] {
        let plan = app.terminal_plan(sandboxed);
        let mut info: rode_session::Info = serde_json::from_value(serde_json::json!({
            "id": "session", "name": "shell", "root": plan.root,
            "policy": service::fingerprint(&plan), "mode": plan.label(),
            "alive": true, "clients": 1, "created": 0, "exit_code": null, "persistent": false, "allocation": null
        }))
        .unwrap();
        assert!(app.compatible_session(&info));
        info.root = "/another-project".into();
        assert!(!app.compatible_session(&info));
        info.root = plan.root.clone();
        let mut changed = plan;
        changed.project_read_only = true;
        info.policy = service::fingerprint(&changed);
        assert!(!app.compatible_session(&info));
    }
    assert!(app.workspace.as_ref().unwrap().plan.active);
}

#[test]
fn allocation_owners_use_host_access_while_shells_keep_their_selected_policy() {
    for (requested, active) in [(false, false), (true, false), (true, true)] {
        let project = sandbox::Plan {
            root: "/project".into(),
            requested,
            active,
            project_read_only: true,
            host_context: Some("restricted-context".into()),
            native_helper: Some("/host/helper".into()),
            prefix: vec!["sandbox-fixture".into(), "--".into()],
            ..Default::default()
        };
        for reserve in [false, true] {
            let mut sessions = Sessions::default();
            let expected = if reserve {
                execution::outside_sandbox(&project)
            } else {
                project.clone()
            };
            let (operation, job) = sessions
                .prepare_create(controller::Create {
                    plan: project.clone(),
                    persistent: false,
                    kind: if reserve {
                        Start::Allocation(Default::default())
                    } else {
                        Start::Shell(None)
                    },
                    ready: true,
                    python: "off".into(),
                    environment: Default::default(),
                })
                .unwrap()
                .unwrap();
            let service::Operation::Create {
                plan,
                policy,
                allocation,
                ..
            } = operation
            else {
                panic!("Expected session creation");
            };
            assert_eq!(plan.root, project.root);
            assert_eq!(plan.environment, project.environment);
            assert_eq!(plan.native_helper, project.native_helper);
            assert_eq!(plan.prefix, expected.prefix);
            assert_eq!(plan.active, expected.active);
            assert_eq!(plan.requested, expected.requested);
            assert_eq!(plan.host_context, expected.host_context);
            assert_eq!(plan.project_read_only, expected.project_read_only);
            assert_eq!(policy, service::fingerprint(&expected));
            let Job::Create {
                policy: acknowledged,
                ..
            } = job
            else {
                panic!("Expected creation acknowledgement");
            };
            assert_eq!(acknowledged, policy);
            assert_eq!(allocation.is_some(), reserve);
        }
    }
}

#[test]
fn queued_commands_keep_their_policy_and_never_fall_through_to_a_host_shell() {
    use crate::terminal::StreamControl;
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    let mut workspace = crate::app::tests::remote_workspace();
    workspace.plan = sandbox::Plan {
        root: workspace.root.clone(),
        active: true,
        requested: true,
        prefix: vec!["sandbox".into(), "--".into()],
        ..Default::default()
    };
    app.workspace.set_fixture(Some(workspace));
    let project = app.session_plan();
    let host = app.terminal_plan(false);
    let (tx, rx) = std::sync::mpsc::channel();
    let (terminal, _stream) = Terminal::stream(&ctx, "host shell".into(), move |event| {
        if let StreamControl::Input(bytes) = event {
            let _ = tx.send(bytes);
        }
    });
    app.terminal = Some(terminal);
    app.sessions.active = Some(Meta {
        key: "host".into(),
        order: 0,
        name: "host shell".into(),
        native: None,
        policy: service::fingerprint(&host),
        mode: host.label().into(),
    });
    app.sessions.busy = true;
    app.queue_terminal_command("host-command".into(), host.clone(), &ctx);
    app.queue_terminal_command("project-command".into(), project.clone(), &ctx);
    // A queued command retains the plan captured at submission, even if
    // the workspace changes before it is considered for execution.
    app.workspace.as_mut().unwrap().plan = host;
    assert_eq!(
        service::fingerprint(&app.sessions.queued[1].plan),
        service::fingerprint(&project)
    );
    app.workspace.as_mut().unwrap().ready = false;
    app.sessions.busy = false;
    app.drain_terminal_commands(&ctx, None);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        b"host-command\n"
    );
    assert!(
        rx.try_recv().is_err(),
        "Project command entered the unrestricted shell"
    );
    assert!(app.sessions.queued.is_empty());
    assert!(!app.sessions.starting);
}

#[test]
fn a_failed_new_terminal_drops_queued_commands_without_an_automatic_retry() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    let mut workspace = crate::app::tests::remote_workspace();
    workspace.plan.root = workspace.root.clone();
    app.workspace.set_fixture(Some(workspace));
    let plan = app.session_plan();
    let policy = service::fingerprint(&plan);
    let (terminal, stream) = Terminal::stream(&ctx, "Failed shell".into(), |_| {});
    app.terminal = Some(terminal);
    app.sessions.active = Some(Meta {
        key: "failed".into(),
        order: 0,
        name: "Failed shell".into(),
        native: None,
        policy: policy.clone(),
        mode: plan.label().into(),
    });
    app.sessions.queued.push_back(QueuedCommand {
        command: "must-not-retry".into(),
        plan,
    });
    stream.end();
    assert!(!app.terminal.as_ref().unwrap().is_alive());
    app.drain_terminal_commands(&ctx, Some(&policy));
    assert!(!app.sessions.starting);
    assert!(!app.sessions.busy);
    assert!(app.sessions.queued.is_empty());
    assert!(app.notice.as_ref().is_some_and(|(message, error, _)| {
        *error && message.contains("Remaining queued commands were not sent")
    }));
}

#[test]
fn terminal_lifetime_controls_wait_for_attachment_and_pending_mutations() {
    for width in [400., 1000.] {
        for persistent in [false, true] {
            for attached in [false, true] {
                for pending in [false, true] {
                    let directory = tempfile::tempdir().unwrap();
                    let path = directory.path().join("terminal-state.json");
                    let ctx = egui::Context::default();
                    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
                    let mut app = EditorApp::new(&cc, Startup::default());
                    let (terminal, _stream) = Terminal::fixture_native_with_persistence(
                        &ctx,
                        "Retained shell".into(),
                        persistent,
                    );
                    if attached {
                        terminal.fixture_acknowledge_attachment();
                    }
                    app.add_terminal_view(terminal, "retained".into(), "Retained shell".into());
                    let plan = app.session_plan();
                    app.sessions.active.as_mut().unwrap().native = Some(
                        serde_json::from_value(serde_json::json!({
                            "id": "retained", "name": "Retained shell", "root": plan.root,
                            "policy": service::fingerprint(&plan), "mode": plan.label(),
                            "alive": true, "clients": usize::from(attached), "created": 0,
                            "exit_code": null, "persistent": persistent
                        }))
                        .unwrap(),
                    );
                    if pending {
                        assert!(app.sessions.begin_request(&Job::Persistence));
                        app.sessions.persistence_pending = true;
                    }
                    ui_probe::install_at(&ctx, path.clone());
                    for _ in 0..2 {
                        let _ = ctx.run(
                            egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    egui::vec2(width, 500.),
                                )),
                                ..Default::default()
                            },
                            |ctx| {
                                egui::CentralPanel::default()
                                    .show(ctx, |ui| app.terminal_header(ui, ctx));
                            },
                        );
                    }
                    let snapshot: serde_json::Value =
                        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
                    let name = if persistent {
                        "terminal-persist:on"
                    } else {
                        "terminal-persist:off"
                    };
                    let button = snapshot["buttons"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|button| button["name"] == name)
                        .unwrap();
                    assert_eq!(
                        button["enabled"],
                        attached && !pending,
                        "Persist: width={width}, persistent={persistent}, attached={attached}, pending={pending}"
                    );
                    if width >= 600. {
                        let detach = snapshot["buttons"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|button| button["name"] == "terminal-detach")
                            .unwrap();
                        assert_eq!(
                            detach["enabled"],
                            persistent && attached && !pending,
                            "Detach: persistent={persistent}, attached={attached}, pending={pending}"
                        );
                    }
                    if !attached || pending {
                        app.toggle_terminal_persistence(&ctx);
                        assert_eq!(
                            app.sessions.persistence_pending, pending,
                            "A blocked toggle submitted a request"
                        );
                        app.detach_terminal(&ctx);
                        assert!(
                            app.sessions.has_view("retained"),
                            "A pending lifetime change lost its controlling attachment"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn quitting_waits_for_a_toggle_and_keeps_the_window_open_if_it_fails() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.sessions.persistence_pending = true;
    app.request_exit(&ctx);
    assert!(!app.exit.closing());
    assert!(app.dialog == Dialog::TerminalExit);
    app.handle_session(Job::Persistence, Err("Host connection lost".into()), &ctx);
    assert!(!app.exit.closing());
    assert!(!app.exit.waiting());
    assert!(app.dialog == Dialog::None);
    assert!(
        app.notice
            .as_ref()
            .is_some_and(|(message, error, _)| *error && message.contains("Host connection lost"))
    );
}

#[test]
fn edits_received_while_exit_waits_for_cleanup_still_require_a_dirty_buffer_decision() {
    for (approved_discard, later_edit) in [(false, true), (true, true), (true, false)] {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.new_file();
        app.documents[0].acknowledge_save("source.txt".into(), "".into(), "rev".into());
        if approved_discard {
            app.documents[0].fixture_content().text = "already approved discard".into();
            app.documents[0].set_dirty_fixture(true);
            app.documents[0].advance_version_fixture();
        }
        app.sessions.persistence_pending = true;
        if approved_discard {
            app.perform_fixture(Action::Quit, &ctx); // Explicit Discard in the shared dirty-buffer guard.
        } else {
            app.guarded(Action::Quit, &ctx);
        }
        assert!(app.exit_pending());

        // An already submitted tool may deliver accepted source edits during cleanup.
        if later_edit {
            app.documents[0].fixture_content().text = "late worker edit".into();
            app.documents[0].set_dirty_fixture(true);
            app.documents[0].advance_version_fixture();
        }
        app.sessions.persistence_pending = false;
        app.project_services_tick(&ctx);
        assert_eq!(app.exit.closing(), !later_edit);
        assert!(!app.exit_pending());
        if later_edit {
            assert!(matches!(app.pending.as_ref(), Some(Action::Quit)));
            assert_eq!(app.documents[0].text, "late worker edit");
            // Keep editing cancels this quit; an idle tick cannot restart it.
            app.cancel_guarded_action();
            app.project_services_tick(&ctx);
            assert!(!app.exit.closing());
        }
    }
}

#[test]
fn transport_loss_cannot_turn_a_missing_persistence_acknowledgement_into_a_clean_exit() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.workspace
        .set_fixture(Some(crate::app::tests::remote_workspace()));
    app.sessions.persistence_pending = true;
    app.request_exit(&ctx);
    assert!(app.exit_pending());
    app.detach_ssh(documents::Retention::Keep, &ctx);
    app.project_services_tick(&ctx);
    assert!(!app.exit_pending());
    assert!(!app.exit.closing());
    assert!(app.workspace.is_none());
    assert!(app.notice.as_ref().is_some_and(|(message, error, _)| {
        *error && message.contains("Workspace changed while closing")
    }));
}

#[test]
fn quit_still_guards_unsaved_source_before_any_terminal_cleanup() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_file();
    app.documents[0].fixture_content().text = "keep these edits".into();
    app.documents[0].set_dirty_fixture(true);
    app.guarded(Action::Quit, &ctx);
    assert!(matches!(app.pending.as_ref(), Some(Action::Quit)));
    assert!(!app.exit.closing());
    assert!(!app.exit.waiting());
    assert_eq!(app.documents[0].text, "keep these edits");
}

#[test]
fn disconnect_waits_for_terminal_startup_and_persistence_changes() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.workspace
        .set_fixture(Some(crate::app::tests::remote_workspace()));
    for starting in [true, false] {
        app.sessions.starting = starting;
        app.sessions.persistence_pending = !starting;
        let generation = app.workers.generation();
        app.disconnect_ssh(&ctx);
        assert!(app.workspace.as_ref().unwrap().connected);
        assert_eq!(app.workers.generation(), generation);
        assert!(
            !app.workspace
                .connection_cancellation()
                .load(Ordering::Acquire)
        );
    }
}

#[test]
fn one_terminal_creation_menu_requires_a_mode_without_changing_the_current_shell() {
    for width in [430., 1100.] {
        for sandboxed in [None, Some(false), Some(true)] {
            for busy in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                let state = directory.path().join("terminal-ui.json");
                let ctx = egui::Context::default();
                let cc = eframe::CreationContext::_new_kittest(ctx.clone());
                let mut app = EditorApp::new(&cc, Startup::default());
                if let Some(active) = sandboxed {
                    let mut workspace = crate::app::tests::remote_workspace();
                    workspace.remote = None;
                    workspace.plan.active = active;
                    workspace.plan.requested = true;
                    app.workspace.set_fixture(Some(workspace));
                }
                let (terminal, _stream) =
                    Terminal::stream(&ctx, "Existing shell / NORMAL MODE".into(), |_| {});
                app.adopt_terminal(
                    terminal,
                    Meta {
                        key: "existing".into(),
                        order: 0,
                        name: "Existing shell".into(),
                        native: None,
                        policy: "existing-policy".into(),
                        mode: "NORMAL MODE".into(),
                    },
                );
                app.sessions.starting = busy;
                app.slurm.last = Some(Instant::now());
                let preferred_mode = app.workbench.terminal_sandbox();
                ui_probe::install_at(&ctx, state.clone());
                let frame = |app: &mut EditorApp, events: Vec<egui::Event>| {
                    ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 500.),
                            )),
                            events,
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default()
                                .show(ctx, |ui| app.terminal_header(ui, ctx));
                        },
                    )
                };
                frame(&mut app, vec![]);
                let output = frame(&mut app, vec![]);
                let buttons = layout::tests::button_frames(&output, "New terminal");
                assert_eq!(buttons.len(), 1);
                assert!(layout::tests::button_frames(&output, "New").is_empty());
                assert!(layout::tests::button_frames(&output, "Copy").is_empty());
                assert!(layout::tests::button_frames(&output, "Slurm…").is_empty());
                let snapshot: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
                let controls = snapshot["buttons"].as_array().unwrap();
                assert!(
                    !controls
                        .iter()
                        .any(|button| button["name"] == "terminal-target:host")
                );
                let create = controls
                    .iter()
                    .find(|b| b["name"] == "terminal-new-menu")
                    .unwrap();
                assert_eq!(create["enabled"], !busy);
                assert!(
                    !controls
                        .iter()
                        .any(|b| b["name"] == "terminal-execution-mode")
                );
                if busy {
                    continue;
                }
                let point = buttons[0].0.center();
                for pressed in [true, false] {
                    frame(
                        &mut app,
                        vec![
                            egui::Event::PointerMoved(point),
                            egui::Event::PointerButton {
                                pos: point,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: Default::default(),
                            },
                        ],
                    );
                }
                frame(&mut app, vec![]);
                let output = frame(&mut app, vec![]);
                let snapshot: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
                let controls = snapshot["buttons"].as_array().unwrap();
                assert!(
                    controls
                        .iter()
                        .any(|button| button["name"] == "terminal-target:host")
                );
                for (name, enabled) in [
                    ("terminal-new-host", true),
                    ("terminal-new-sandbox", sandboxed == Some(true)),
                ] {
                    let choice = controls.iter().find(|b| b["name"] == name).unwrap();
                    assert_eq!(choice["enabled"], enabled, "{width}, {sandboxed:?}: {name}");
                }
                layout::tests::text_bounds(&output, "NORMAL MODE");
                assert!(app.terminal.as_ref().unwrap().is_alive());
                assert_eq!(app.sessions.active.as_ref().unwrap().key, "existing");
                assert_eq!(app.sessions.view_count(), 1);
                assert!(!app.session_busy());
                assert_eq!(app.workbench.terminal_sandbox(), preferred_mode);
            }
        }
    }
}

#[test]
fn project_commands_do_not_enter_an_allocated_shell_with_the_same_policy() {
    let ctx = egui::Context::default();
    let (terminal, _stream) = Terminal::stream(&ctx, "Compute shell".into(), |_| {});
    let plan = sandbox::Plan {
        root: "/project".into(),
        ..Default::default()
    };
    let policy = service::fingerprint(&plan);
    let native = serde_json::from_value(serde_json::json!({
        "id": "step", "name": "Compute shell", "root": plan.root,
        "policy": policy, "mode": "NORMAL MODE", "alive": true,
        "clients": 1, "created": 0, "exit_code": null, "persistent": false,
        "allocation": "shared allocation"
    }))
    .unwrap();
    let mut sessions = Sessions {
        active: Some(Meta {
            key: "step".into(),
            order: 0,
            name: "Compute shell".into(),
            native: Some(native),
            policy,
            mode: "NORMAL MODE".into(),
        }),
        ..Default::default()
    };
    sessions
        .enqueue("project-host-command".into(), plan.clone())
        .unwrap();
    let requested = sessions
        .drain_commands(Some(&terminal), None)
        .unwrap()
        .unwrap();
    assert_eq!(requested.root, plan.root);
    assert_eq!(sessions.queued.len(), 1);
}
