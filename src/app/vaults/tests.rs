//! Encrypted-project ownership, locking and presentation regressions.
use super::*;
use crate::agent;
fn active(locked: bool) -> (EditorApp, egui::Context) {
    active_reply(locked, "Stop jobs first")
}
pub(in crate::app) fn active_reply(locked: bool, message: &str) -> (EditorApp, egui::Context) {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    let reply = serde_json::json!({"kind":"closed", "info":{"cipherdir":"/cipher","mountpoint":"/plain"}, "locked":locked, "message":message});
    let code = format!(
        "import json,sys\nfor line in sys.stdin:\n print({},flush=True)\n",
        serde_json::to_string(&reply.to_string()).unwrap()
    );
    let code = code
        + &format!(
            " if json.loads(line).get('action')=='release' or (json.loads(line).get('action')=='close' and {}): break\n",
            if locked || message.starts_with("Another RODE window") {
                "True"
            } else {
                "False"
            }
        );
    let mut client = fixture_client(code);
    client.info = Some(vault::Info {
        cipherdir: "/cipher".into(),
        mountpoint: "/plain".into(),
    });
    app.vaults.active = Some(client);
    app.workspace.activate(
        "/plain".into(),
        None,
        sandbox::Plan {
            root: "/plain".into(),
            ..Default::default()
        },
        Default::default(),
    );
    app.new_file();
    app.documents[0].set_dirty_fixture(false);
    (app, ctx)
}
pub(super) fn fixture_client(code: String) -> Client {
    let session = crate::process::Session::start(
        crate::process::Launch {
            native_debug: false,
            argv: vec!["python3".into(), "-u".into(), "-c".into(), code],
            plan: sandbox::Plan {
                root: "/".into(),
                ..Default::default()
            },
            remote: None,
            python: String::new(),
            python_program: false,
            line_limit: 64 * 1024,
        },
        Arc::new(|| {}),
    )
    .unwrap();
    Client {
        settings: vault::Settings::default(),
        session,
        info: None,
        remote: None,
        finished: false,
    }
}

#[test]
fn close_releases_temporary_shells_and_waits_for_process_cleanup() {
    for hidden in [false, true] {
        let (mut app, ctx) = active(true);
        let (terminal, stream) = Terminal::fixture_native(&ctx, "Automatic project shell".into());
        app.add_terminal_view(terminal, "project-shell".into(), "Project shell".into());
        let _other = if hidden {
            let (terminal, stream) = Terminal::stream(&ctx, "Debugger output".into(), |_| {});
            app.add_terminal_view(terminal, "debug-output".into(), "Debugger output".into());
            Some(stream)
        } else {
            None
        };
        app.guarded(Action::CloseProject, &ctx);
        assert!(app.vaults.phase.active());
        app.poll_vaults(&ctx);
        assert!(app.terminal.is_none());
        assert!(app.sessions.lifetime_pending());
        assert!(!app.vaults.phase.awaiting_unmount());
        assert!(!app.documents.is_empty());
        // The actual terminal waiter publishes this only after reaping.
        stream.end();
        let until = Instant::now() + Duration::from_secs(5);
        while app.vaults.has_active() {
            app.poll_vaults(&ctx);
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.documents.is_empty());
    }
}

fn agent_view(persistence: agent::Persistence, busy: bool, queued: bool) -> agent::protocol::Chat {
    let mut client = crate::agent::background::Client::test_style_view(
        agent::Personality::Default,
        agent::Personality::Default,
    );
    let state = client.state.as_mut().unwrap();
    state.info.persistent = persistence;
    state.info.busy = busy;
    state.chat.connected = true;
    state.chat.busy = busy;
    if queued {
        state.queue.items.push(rode_agent_core::queue::Item {
            id: 1,
            text: "Accepted work".into(),
            files: vec![],
        });
    }
    let mut chat = agent::protocol::Chat::default();
    chat.restore(agent::history::Restored::Native(Box::new(client)));
    chat
}

#[test]
fn encrypted_lock_ends_idle_auto_agents_and_waits_for_shutdown_acknowledgement() {
    for persistence in [agent::Persistence::Auto, agent::Persistence::Off] {
        let (mut app, ctx) = active(true);
        app.agents.chat = agent_view(persistence, false, false);
        app.guarded(Action::CloseProject, &ctx);
        assert!(app.vaults.phase.active(), "{persistence:?}");
        assert!(app.agents.chat.stopping());
        assert!(app.agents.chat.work_pending());
        assert_eq!(app.agents.chat.persistence(), persistence);
        app.poll_vaults(&ctx);
        assert!(
            !app.vaults.phase.awaiting_unmount(),
            "Agent shutdown is not acknowledged"
        );
        assert!(app.vaults.has_active());
        assert!(!app.documents.is_empty());
    }
}

#[test]
fn encrypted_lock_preserves_busy_auto_agents_queued_work_and_explicit_persistence() {
    for (persistence, busy, queued) in [
        (agent::Persistence::Auto, true, false),
        (agent::Persistence::Auto, false, true),
        (agent::Persistence::On, false, false),
        (agent::Persistence::On, true, false),
    ] {
        let (mut app, ctx) = active(true);
        app.agents.chat = agent_view(persistence, busy, queued);
        app.guarded(Action::CloseProject, &ctx);
        assert!(!app.vaults.phase.active() && !app.vaults.phase.awaiting_unmount());
        assert!(!app.agents.chat.stopping());
        assert!(app.agents.chat.connected());
        assert_eq!(app.agents.chat.busy, busy);
        assert_eq!(app.agents.chat.persistence(), persistence);
        assert_eq!(
            app.agents.chat.queue_view().unwrap().items.len(),
            usize::from(queued)
        );
        assert!(app.vaults.has_active());
        assert!(!app.documents.is_empty());
    }
}

#[test]
fn persistent_shells_still_require_explicit_end_without_dropping_the_view() {
    let (mut app, ctx) = active(true);
    let (terminal, _stream) =
        Terminal::fixture_native_with_persistence(&ctx, "Persistent shell".into(), true);
    app.add_terminal_view(
        terminal,
        "persistent-shell".into(),
        "Persistent shell".into(),
    );
    app.guarded(Action::CloseProject, &ctx);
    app.poll_vaults(&ctx);
    assert!(!app.vaults.phase.active() && !app.vaults.phase.awaiting_unmount());
    assert!(app.terminal.as_ref().unwrap().is_alive());
    assert!(!app.documents.is_empty());
    assert!(app.vaults.form.message.contains("persistent terminal"));
}
#[test]
fn close_and_disconnect_wait_for_verified_encrypted_unmount() {
    for disconnect in [false, true] {
        for locked in [false, true] {
            let (mut app, ctx) = active(locked);
            let mut workspace = crate::app::tests::remote_workspace();
            workspace.root = "/plain".into();
            workspace.plan.root = "/plain".into();
            workspace.remote.as_mut().unwrap().profile.root = "/plain".into();
            app.vaults.active.as_mut().unwrap().remote = workspace.remote.clone();
            app.workspace.set_fixture(Some(workspace));
            app.presentation.show_connections();
            let area = app.presentation.area;
            let sidebar = app.presentation.sidebar;
            let work = app.vaults.work();
            app.guarded(
                if disconnect {
                    Action::Disconnect
                } else {
                    Action::CloseProject
                },
                &ctx,
            );
            assert!(app.vaults.phase.active() && !app.vaults.phase.awaiting_unmount());
            assert!(app.workspace.as_ref().unwrap().connected);
            assert_eq!(app.documents.len(), 1);
            drop(work);
            let until = Instant::now() + Duration::from_secs(5);
            while app.vaults.phase.active() {
                assert!(Instant::now() < until, "Lock response was not processed");
                app.poll_vaults(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(app.documents.is_empty(), locked);
            assert_eq!(app.vaults.has_active(), !locked);
            if locked && disconnect {
                assert!(app.workspace.is_none());
            } else {
                assert!(app.workspace.as_ref().unwrap().connected);
                assert_eq!(app.workspace.project_open(), !locked);
            }
            if disconnect {
                assert_eq!(app.presentation.area, area);
                assert_eq!(app.presentation.sidebar, sidebar);
            }
            if locked && !disconnect {
                assert_eq!(app.presentation.area, areas::Area::Welcome);
            } else if !locked {
                assert!(app.vaults.form.message.contains("Still UNLOCKED"));
            }
        }
    }
}
#[test]
fn disconnected_vault_dialog_and_footer_do_not_claim_a_verified_unlock() {
    for lost in [false, true] {
        let (mut app, ctx) = active(true);
        app.vaults.connection = if lost {
            Connection::Unknown
        } else {
            Connection::Verified
        };
        app.encrypted_dialog();
        let mut output = None;
        for _ in 0..3 {
            output = Some(ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1100., 900.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    app.statusbar(ctx);
                    app.dialogs(ctx);
                },
            ));
        }
        let output = output.unwrap();
        let text = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let expected = if lost {
            "LOCK STATE UNKNOWN"
        } else {
            "UNLOCKED"
        };
        assert!(
            text.contains(if lost {
                "Encrypted · unknown"
            } else {
                "Encrypted · unlocked"
            }),
            "{text}"
        );
        assert!(app.dialog == Dialog::Encrypted);
        assert!(text.contains(&format!("{expected} · /cipher")), "{text}");
        if lost {
            assert!(!text.contains("UNLOCKED"), "{text}");
            assert!(text.contains("Verify & lock"), "{text}");
        }
    }
}
#[test]
fn encrypted_footer_fits_and_opens_lock_controls_without_an_extra_header() {
    for remote in [false, true] {
        let (mut app, ctx) = active(true);
        if remote {
            let mut workspace = super::super::tests::remote_workspace();
            workspace.root = "/plain".into();
            app.vaults.active.as_mut().unwrap().remote = workspace.remote.clone();
            app.workspace.set_fixture(Some(workspace));
        }
        // A long path must yield room to the encryption and host indicators.
        app.workspace.as_mut().unwrap().root =
            format!("/plain/{}", "long-project-folder/".repeat(20));
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("footer.json");
        ui_probe::install_at(&ctx, path.clone());
        for (lost, locking) in [(false, false), (false, true), (true, true)] {
            app.vaults.connection = if lost {
                Connection::Unknown
            } else {
                Connection::Verified
            };
            app.vaults.set_locking_fixture(locking);
            // Keep the remote lease visible even if recovery restores local CWD.
            if lost {
                app.workspace.as_mut().unwrap().remote = None;
            }
            let status = app.vaults.status().unwrap();
            assert!(status.details.contains(if remote {
                "SSH · researcher@test-host"
            } else {
                "LOCAL"
            }));
            assert_eq!(status.uncertain, lost);
            if lost {
                assert!(!status.details.contains("UNLOCKED"));
                assert_eq!(status.compact_label, "Unknown");
            }
            for (width, scale) in [(1380., 1.), (850., 1.), (480., 1.), (480., 1.5)] {
                ctx.set_zoom_factor(scale);
                for theme in ["studio", "phosphor", "sumie-dark", "atelier-light"] {
                    app.select_theme(theme, &ctx);
                    for _ in 0..2 {
                        let _ = ctx.run(
                            egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    egui::vec2(width, 900.),
                                )),
                                ..Default::default()
                            },
                            |ctx| {
                                app.titlebar(ctx);
                                let top = ctx.available_rect().top();
                                app.statusbar(ctx);
                                assert_eq!(
                                    ctx.available_rect().top(),
                                    top,
                                    "Encrypted status consumed an extra header"
                                );
                            },
                        );
                    }
                    let state: serde_json::Value =
                        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                    let buttons = state["buttons"].as_array().unwrap();
                    let controls: Vec<_> = [
                        "status-connection",
                        "status-project",
                        "status-encryption",
                        "status-access",
                        "appearance-menu",
                    ]
                    .into_iter()
                    .map(|name| {
                        let control = buttons
                            .iter()
                            .find(|b| b["name"] == name)
                            .unwrap_or_else(|| panic!("Missing {name}: {state}"));
                        let [x1, y1, x2, y2]: [f32; 4] =
                            serde_json::from_value(control["rect"].clone()).unwrap();
                        egui::Rect::from_min_max(egui::pos2(x1, y1), egui::pos2(x2, y2))
                    })
                    .collect();
                    let bounds = ctx.content_rect();
                    let footer = egui::Rect::from_min_max(
                        egui::pos2(bounds.left(), bounds.bottom() - 27.),
                        bounds.max,
                    );
                    for (i, control) in controls.iter().enumerate() {
                        assert!(
                            footer.contains_rect(*control),
                            "Footer escapes at {width}/{scale}/{theme}: {state}"
                        );
                        assert!(
                            controls[i + 1..]
                                .iter()
                                .all(|other| !other.intersects(*control)),
                            "Overlapping footer at {width}/{scale}/{theme}: {state}"
                        );
                    }
                }
            }
        }
        app.vaults.phase = LockPhase::Idle;
        // Activate the real footer control; it must retain access to recovery/lock UI.
        ctx.set_zoom_factor(1.);
        let frame = |app: &mut EditorApp, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1100., 900.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.statusbar(ctx),
            )
        };
        for _ in 0..3 {
            let _ = frame(&mut app, vec![]);
        }
        let state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let button = state["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["name"] == "status-encryption")
            .unwrap();
        let [x1, y1, x2, y2]: [f32; 4] = serde_json::from_value(button["rect"].clone()).unwrap();
        assert_eq!(button["enabled"], true, "{state}");
        let point = egui::pos2((x1 + x2) / 2., (y1 + y2) / 2.);
        let _ = frame(&mut app, vec![egui::Event::PointerMoved(point)]);
        for pressed in [true, false] {
            let _ = frame(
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
        assert!(app.dialog == Dialog::Encrypted);
        app.encrypted_open_dialog();
        assert!(app.dialog == Dialog::Folder && app.project_picker.encrypted);
        assert_eq!(app.project_picker.path, "/cipher");
        assert_eq!(app.project_picker.remote, remote);
    }
}
#[test]
fn lost_leases_cannot_reactivate_through_folder_open_or_a_late_preparation() {
    for prepared in [false, true] {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().to_string_lossy().into_owned();
        let (mut app, ctx) = active(true);
        app.vaults
            .active
            .as_mut()
            .unwrap()
            .info
            .as_mut()
            .unwrap()
            .mountpoint = root.clone();
        app.workspace.activate(
            root.clone(),
            None,
            sandbox::Plan {
                root: root.clone(),
                ..Default::default()
            },
            Default::default(),
        );
        let action = if prepared {
            let response = files::local(&Request::Prepare {
                path: root.clone(),
                sandbox: Default::default(),
            })
            .unwrap();
            let id = app.workspace.begin_preparation();
            assert!(app.workspace.finish_preparation(id));
            app.workspace.hold_prepared(
                id,
                workspace::Prepared {
                    policy: workspace::PreparationPolicy::Given,
                    response,
                    remote: false,
                    options: Default::default(),
                    open_file: None,
                    keep_buffers: true,
                    approved_documents: app.documents.versions(),
                },
            );
            Action::PreparedProject { id }
        } else {
            Action::Project {
                path: root.clone(),
                remote: false,
                options: Default::default(),
            }
        };
        app.vaults.connection.lose();
        app.workspace.suspend_project();
        app.guarded(action, &ctx);
        assert!(
            !app.workspace.preparing(),
            "An unknown lease must not admit project preparation"
        );
        assert!(
            !app.workspace.as_ref().unwrap().ready,
            "A late plaintext preparation must not restore encrypted access"
        );
        assert!(app.vaults.connection.lost());
        assert!(app.pending.is_none());
        assert!(app.notice.as_ref().unwrap().0.contains("Unlock"));
        // An explicit unlock is allowed to stage a newly verified lease.
        let (mut unlocked, _) = active(true);
        let mut lease = unlocked.vaults.active.take().unwrap();
        lease.info.as_mut().unwrap().mountpoint = root.clone();
        app.vaults.staged = Some(lease);
        assert_eq!(
            app.vaults.admission(Transition::Project(&root, None)),
            Barrier::None
        );
    }
}
#[test]
fn project_release_retires_every_lease_once_and_waits_for_captured_work() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    let client = || {
        let reply = serde_json::json!({"kind":"closed", "info":{"cipherdir":"/cipher","mountpoint":"/plain"}, "locked":true,"message":"Locked"});
        let mut client = fixture_client(format!(
            "import sys\nfor line in sys.stdin:\n print({},flush=True)\n break\n",
            serde_json::to_string(&reply.to_string()).unwrap()
        ));
        client.info = Some(vault::Info {
            cipherdir: "/cipher".into(),
            mountpoint: "/plain".into(),
        });
        client
    };
    app.vaults.active = Some(client());
    app.vaults.pending = Some(client());
    app.vaults.staged = Some(client());
    let work = app.vaults.work();
    app.vaults.release_project();
    app.vaults.release_project();
    assert!(
        app.vaults.active.is_none() && app.vaults.pending.is_none() && app.vaults.staged.is_none()
    );
    assert_eq!(app.vaults.closing.len(), 3);
    app.poll_vaults(&ctx);
    assert!(app.vaults.closing.iter().all(|(_, sent)| !sent));
    drop(work);
    let until = Instant::now() + Duration::from_secs(5);
    while !app.vaults.closing.is_empty() {
        assert!(
            Instant::now() < until,
            "Lease releases were not acknowledged"
        );
        app.poll_vaults(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!app.vaults.cleanup_pending());
}
#[test]
fn staged_lease_survives_nonmodal_input_wait_and_releases_after_cancellation() {
    let project = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_file();
    app.documents[0].acknowledge_save("source.txt".into(), "".into(), "revision".into());
    let input = |events| egui::RawInput {
        events,
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000., 700.),
        )),
        ..Default::default()
    };
    for _ in 0..2 {
        let _ = ctx.run(input(vec![]), |ctx| {
            app.route_input(ctx);
            app.editor(ctx);
        });
    }
    app.vaults.staged = Some(fixture_client(
        "import sys\nfor line in sys.stdin: pass\n".into(),
    ));
    let mut request = Some(Action::Project {
        path: project.path().to_string_lossy().into(),
        remote: false,
        options: Default::default(),
    });
    let _ = ctx.run(
        input(vec![egui::Event::Text("pending edit".into())]),
        |ctx| {
            app.route_input(ctx);
            if let Some(action) = request.take() {
                app.guarded(action, ctx);
                assert!(app.pending.as_ref().is_some());
                assert!(!app.pending.modal());
                app.poll_vaults(ctx);
                assert!(
                    app.vaults.staged.is_some(),
                    "Input admission still owns the staged lease"
                );
                assert!(app.vaults.closing.is_empty());
            }
            app.editor(ctx);
            app.handle_close_request(ctx);
        },
    );
    assert_eq!(app.documents[0].text, "pending edit");
    assert!(app.pending.modal());
    assert!(app.vaults.staged.is_some());
    app.cancel_guarded_action();
    app.poll_vaults(&ctx);
    assert!(app.vaults.staged.is_none());
    assert_eq!(app.vaults.closing.len(), 1);
}
#[test]
fn failed_unlock_preserves_cleanup_refusal_and_keeps_exit_guarded() {
    for locked in [true, false] {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        let error = serde_json::json!({"kind":"error", "message":"No verified encrypted mount"});
        let closed = serde_json::json!({"kind":"closed", "info":{"cipherdir":"/cipher","mountpoint":"/plain"}, "locked":locked, "message":"Cannot verify other mount namespaces; project remains unlocked"});
        let code = format!(
            "print({}, flush=True)\nprint({}, flush=True)\n",
            serde_json::to_string(&error.to_string()).unwrap(),
            serde_json::to_string(&closed.to_string()).unwrap(),
        );
        let client = fixture_client(code);
        let until = Instant::now() + Duration::from_secs(5);
        // Put both replies in the same poll, as on a fast CI helper.
        while !client.session.is_finished() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        app.vaults.pending = Some(client);
        app.poll_vaults(&ctx);
        assert!(
            app.vaults
                .form
                .message
                .contains("No verified encrypted mount")
        );
        assert_eq!(
            app.vaults
                .form
                .message
                .contains("Cannot verify other mount namespaces"),
            !locked
        );
        assert_eq!(app.vaults.needs_lock, !locked);
        crate::app::lifecycle::tests::native_close(&mut app, &ctx);
        assert_eq!(app.exit.closing(), locked);
    }
}
#[test]
fn native_window_close_waits_for_verified_lock_even_with_clean_buffers() {
    for locked in [false, true] {
        let (mut app, ctx) = active(locked);
        let work = app.vaults.work();
        crate::app::lifecycle::tests::native_close(&mut app, &ctx);
        assert!(app.vaults.phase.active());
        assert!(!app.exit.closing());
        app.poll_vaults(&ctx);
        assert!(!app.vaults.phase.awaiting_unmount());
        drop(work);
        let until = Instant::now() + Duration::from_secs(5);
        while app.vaults.phase.active() {
            assert!(Instant::now() < until);
            app.poll_vaults(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.exit.closing(), locked);
        assert_eq!(app.vaults.active.is_none(), locked);
    }
}
#[test]
fn locking_waits_for_operations_and_failed_lock_preserves_buffers_and_prevents_exit() {
    let (mut app, ctx) = active(false);
    app.documents[0].fixture_content().text = "keep text".into();
    let work = app.vaults.work();
    app.lock_encrypted(AfterLock::Quit, &ctx);
    assert_eq!(app.vaults.phase, LockPhase::ClosingViews(AfterLock::Quit));
    app.poll_vaults(&ctx);
    assert_eq!(app.vaults.phase, LockPhase::DrainingWork(AfterLock::Quit));
    assert!(!app.exit.closing());
    drop(work);
    app.send_encrypted_lock(|_, _| unreachable!("A verified lease keeps its original client"))
        .unwrap();
    assert_eq!(
        app.vaults.phase,
        LockPhase::AwaitingUnmount(AfterLock::Quit)
    );
    let until = Instant::now() + Duration::from_secs(5);
    while app.vaults.phase.active() {
        assert!(Instant::now() < until);
        app.poll_vaults(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.vaults.active.is_some());
    assert!(!app.exit.closing());
    assert_eq!(app.documents[0].text, "keep text");
    assert!(app.vaults.form.message.contains("UNLOCKED"));
    assert_eq!(app.vaults.phase, LockPhase::Idle);
    assert_eq!(app.vaults.phase.after(), AfterLock::Project);
}

#[test]
fn cancelled_lock_does_not_resume_its_quit_when_captured_work_finishes() {
    let (mut app, ctx) = active(true);
    let work = app.vaults.work();
    app.lock_encrypted(AfterLock::Quit, &ctx);
    app.poll_vaults(&ctx);
    assert_eq!(app.vaults.phase, LockPhase::DrainingWork(AfterLock::Quit));
    app.abort_encrypted_lock("Project cleanup was cancelled");
    drop(work);
    app.poll_vaults(&ctx);
    assert_eq!(app.vaults.phase, LockPhase::Idle);
    assert!(app.vaults.has_active());
    assert!(!app.exit.closing());
}
#[test]
fn a_shared_view_can_exit_and_a_lost_connection_cannot_claim_to_lock() {
    let (mut app, ctx) = active_reply(
        false,
        "Another RODE window still has this encrypted project open.",
    );
    app.lock_encrypted(AfterLock::Quit, &ctx);
    let until = Instant::now() + Duration::from_secs(5);
    while !app.exit.closing() {
        assert!(Instant::now() < until);
        app.poll_vaults(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.vaults.active.is_none());
    assert!(app.status.contains("another RODE window"));
    let (mut app, ctx) = active(true);
    app.vaults.connection.lose();
    app.lock_encrypted(AfterLock::Quit, &ctx);
    assert!(!app.exit.closing() && app.vaults.phase.active());
    assert!(app.dialog == Dialog::Encrypted);
    assert!(!app.vaults.phase.awaiting_unmount());
    assert!(!app.documents.is_empty());
}
#[test]
fn unexpected_host_cleanup_preserves_dirty_buffers() {
    let (mut app, ctx) = active(true);
    app.documents[0].fixture_content().text = "do not discard on network loss".into();
    app.documents[0].set_dirty_fixture(true);
    app.vaults
        .active
        .as_ref()
        .unwrap()
        .session
        .send(&serde_json::json!({"action":"release"}))
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !app.vaults.connection.lost() {
        assert!(Instant::now() < until);
        app.poll_vaults(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.documents[0].text, "do not discard on network loss");
    assert!(app.documents[0].dirty());
    assert!(app.vaults.active.is_some());
    assert!(!app.exit.closing());
    assert!(app.vaults.connection.released());
    app.guarded(Action::Quit, &ctx);
    assert!(matches!(app.pending.as_ref(), Some(Action::Quit)));
    app.cancel_guarded_action(); // Explicitly discard through the existing guard.
    app.perform_fixture(Action::Quit, &ctx);
    assert!(app.exit.closing());
}
#[test]
fn ssh_loss_restores_local_cwd_without_adopting_late_encrypted_lease_events() {
    let (mut app, ctx) = active(true);
    let mut workspace = crate::app::tests::remote_workspace();
    workspace.root = "/plain".into();
    workspace.remote.as_mut().unwrap().profile.root = "/plain".into();
    app.vaults.active.as_mut().unwrap().remote = workspace.remote.clone();
    app.workspace.set_fixture(Some(workspace));
    app.documents[0].fixture_content().path = Some("/plain/main.rs".into());
    app.documents[0].fixture_content().text = "unsaved encrypted source".into();
    app.documents[0].set_dirty_fixture(true);
    app.detach_ssh(documents::Retention::Keep, &ctx);
    assert!(app.workspace.is_none());
    assert!(app.vaults.active.is_some());
    assert!(app.vaults.connection.lost());
    assert!(app.documents[0].path.is_none());
    assert_eq!(app.documents[0].text, "unsaved encrypted source");
    app.encrypted_dialog();
    assert!(app.dialog == Dialog::Encrypted);
    app.encrypted_open_dialog();
    assert!(app.project_picker.remote);
    app.lock_encrypted(AfterLock::Quit, &ctx);
    assert!(!app.exit.closing() && !app.vaults.phase.active());
    app.restore_neutral_workspace(&ctx);
    let until = Instant::now() + Duration::from_secs(5);
    while app.workspace.preparing() {
        assert!(Instant::now() < until);
        app.poll(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.project_ready());
    let cwd = app.workspace.as_ref().unwrap().root.clone();
    assert!(app.workspace.as_ref().unwrap().remote.is_none());
    assert!(app.vaults.recovery_required());
    assert_eq!(
        app.vaults.admission(Transition::Connection),
        Barrier::MustLock
    );
    app.new_file();
    app.documents[1].fixture_content().text = "local draft".into();
    app.vaults
        .active
        .as_ref()
        .unwrap()
        .session
        .send(&serde_json::json!({"action":"release"}))
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !app.vaults.active.as_ref().unwrap().session.is_finished() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    app.poll_vaults(&ctx);
    assert!(
        app.project_ready(),
        "The old lease cannot suspend the local CWD"
    );
    assert_eq!(app.workspace.as_ref().unwrap().root, cwd);
    assert_eq!(app.documents[0].text, "unsaved encrypted source");
    assert_eq!(app.documents[1].text, "local draft");
    assert!(app.documents[0].is_recovery());
    assert!(app.vaults.recovery_required());
}
#[test]
fn cancelled_unlock_cleanup_waits_for_file_operations_and_exit_waits_for_cleanup() {
    let (mut app, ctx) = active(true);
    let client = app.vaults.active.take().unwrap();
    let work = app.vaults.work();
    app.vaults.release(client);
    app.poll_vaults(&ctx);
    assert_eq!(app.vaults.closing.len(), 1);
    assert!(!app.vaults.closing[0].1);
    app.perform_fixture(Action::Quit, &ctx);
    assert!(!app.exit.closing());
    drop(work);
    let until = Instant::now() + Duration::from_secs(5);
    while app.vaults.cleanup_pending() {
        assert!(Instant::now() < until);
        app.poll_vaults(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    app.perform_fixture(Action::Quit, &ctx);
    assert!(app.exit.closing());
}
#[test]
fn lock_and_exit_keep_unsaved_change_protection() {
    let (mut app, ctx) = active(true);
    app.documents[0].fixture_content().text = "unsaved".into();
    app.documents[0].set_dirty_fixture(true);
    app.guarded(Action::LockEncrypted, &ctx);
    assert!(matches!(app.pending.as_ref(), Some(Action::LockEncrypted)));
    assert!(!app.vaults.phase.active());
    app.cancel_guarded_action();
    app.guarded(Action::Quit, &ctx);
    assert!(matches!(app.pending.as_ref(), Some(Action::Quit)));
    assert!(!app.exit.closing() && !app.vaults.phase.active());
}
#[test]
fn successful_lock_clears_plaintext_tabs_and_dialog_cancel_clears_passwords() {
    let (mut app, ctx) = active(true);
    app.vaults.form.password = "secret".into();
    app.vaults.form.confirmation = "secret".into();
    app.cancel_encrypted_dialog();
    assert!(app.vaults.form.password.is_empty() && app.vaults.form.confirmation.is_empty());
    app.lock_encrypted(AfterLock::Project, &ctx);
    let until = Instant::now() + Duration::from_secs(5);
    while app.vaults.active.is_some() {
        assert!(Instant::now() < until);
        app.poll_vaults(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.documents.is_empty());
    assert!(app.workspace.is_none());
    assert_eq!(app.status, "Encrypted project locked");
}
