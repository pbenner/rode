//! Editor lifecycle, document and appearance regressions.

use super::*;
use std::collections::BTreeMap;

#[test]
fn workspace_status_fits_the_footer_and_open_project_stays_in_the_header() {
    for scale in [0.75, 1., 1.5] {
        for width in [1380., 850., 480.] {
            for (file_mode, long_path) in [(false, false), (false, true), (true, false)] {
                let ctx = egui::Context::default();
                let cc = eframe::CreationContext::_new_kittest(ctx.clone());
                let mut app = EditorApp::new(&cc, Startup::default());
                ctx.set_zoom_factor(scale);
                if file_mode {
                    app.new_file();
                    app.documents[0].fixture_content().path = Some("/tmp/standalone.rs".into());
                } else {
                    app.workspace.set_fixture(Some(remote_workspace()));
                    if long_path {
                        app.workspace.as_mut().unwrap().root = format!(
                            "/scratch/{}/研究 notebook project",
                            "a-long-project-parent/".repeat(20)
                        );
                    }
                    let plan = &mut app.workspace.as_mut().unwrap().plan;
                    plan.requested = true;
                    plan.reason = "Sandbox unavailable on this host".into();
                }
                let temp = tempfile::tempdir().unwrap();
                let path = temp.path().join("status.json");
                ui_probe::install_at(&ctx, path.clone());
                for theme in [
                    "phosphor",
                    "studio",
                    "studio-neutral",
                    "studio-hacker",
                    "phosphor",
                ] {
                    app.select_theme(theme, &ctx);
                    let mut output = None;
                    for _ in 0..2 {
                        output = Some(ctx.run(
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
                                app.update_window_title(ctx);
                                app.statusbar(ctx);
                                assert_eq!(
                                    ctx.available_rect().top(),
                                    top,
                                    "Workspace status consumed a banner row"
                                );
                            },
                        ));
                    }
                    if ctx.content_rect().width() >= 850. && !long_path {
                        for label in if file_mode {
                            ["LOCAL", "No project folder", "File mode"]
                        } else {
                            [
                                "SSH · researcher@test-host",
                                "/scratch/researcher/project",
                                "Normal · unavailable",
                            ]
                        } {
                            let galley = output
                                .as_ref()
                                .unwrap()
                                .shapes
                                .iter()
                                .find_map(|shape| match &shape.shape {
                                    egui::Shape::Text(text) if text.galley.text() == label => {
                                        Some(&text.galley)
                                    }
                                    _ => None,
                                })
                                .unwrap_or_else(|| panic!("Missing status text {label}"));
                            assert!(
                                !galley.elided,
                                "Status text {label} was unnecessarily truncated in {theme} at {width}/{scale}"
                            );
                        }
                    }
                    let state: serde_json::Value =
                        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                    let buttons = state["buttons"].as_array().unwrap();
                    let rect = |name: &str| {
                        let value = &buttons
                            .iter()
                            .find(|button| button["name"] == name)
                            .unwrap_or_else(|| panic!("Missing {name}: {state}"))["rect"];
                        let r: [f32; 4] = serde_json::from_value(value.clone()).unwrap();
                        egui::Rect::from_min_max(egui::pos2(r[0], r[1]), egui::pos2(r[2], r[3]))
                    };
                    let bounds = ctx.content_rect();
                    let footer = egui::Rect::from_min_max(
                        egui::pos2(bounds.left(), bounds.bottom() - 27.),
                        bounds.max,
                    );
                    let connection = rect("status-connection");
                    let project = rect("status-project");
                    let mode = rect("status-access");
                    let appearance = rect("appearance-menu");
                    for control in [connection, project, mode, appearance] {
                        assert!(
                            footer.contains_rect(control),
                            "Footer control escapes in {theme}/{scale}: {state}"
                        );
                    }
                    assert!(
                        !connection.intersects(project)
                            && !project.intersects(mode)
                            && !project.intersects(appearance)
                            && !connection.intersects(mode)
                            && !connection.intersects(appearance)
                            && !mode.intersects(appearance),
                        "Overlapping status controls: {state}"
                    );
                    if file_mode {
                        assert!(!buttons.iter().any(|b| b["name"] == "disconnect-ssh"));
                    } else {
                        let disconnect = rect("disconnect-ssh");
                        let open = rect("close-project");
                        assert!(
                            disconnect.right() <= open.left() && !disconnect.intersects(open),
                            "{state}"
                        );
                        assert!(ctx.content_rect().contains_rect(disconnect), "{state}");
                    }
                    assert!(
                        rect(if file_mode {
                            "open-project"
                        } else {
                            "close-project"
                        })
                        .bottom()
                            < footer.top(),
                        "Open project is not in the top header: {state}"
                    );
                }
            }
        }
    }
}

/// Implicit CWD must be usable even when stored policy would reject HOME or
/// fail validation, without changing the policy an explicit reopen will use.
#[test]
fn implicit_cwd_opens_normal_without_restoring_or_saving_sandbox_grants() {
    let home = files::expand_home("~").canonicalize().unwrap();
    let project = tempfile::tempdir_in(&home).unwrap();
    let alias = project.path().join("home-alias");
    std::os::unix::fs::symlink(&home, &alias).unwrap();
    for root in [
        home.clone(),
        home.parent().unwrap().to_owned(),
        project.path().to_owned(),
        alias,
    ] {
        for backend in [sandbox::Backend::Bwrap, sandbox::Backend::Landlock] {
            let ctx = egui::Context::default();
            let mut storage = MemoryStorage::default();
            let defaults = sandbox::Options {
                enabled: true,
                backend,
                read_only: vec!["invalid relative grant".into()],
                project_read_only: true,
                ..Default::default()
            };
            let canonical = root.canonicalize().unwrap();
            let key = EditorApp::project_settings_key_for(canonical.to_str().unwrap(), None);
            let saved = serde_json::json!({ key.clone(): {"sandbox": defaults, "ruff":"retained formatter"} });
            storage.0.insert(
                "sandbox_defaults".into(),
                serde_json::to_string(&defaults).unwrap(),
            );
            storage
                .0
                .insert("project_preferences".into(), saved.to_string());
            let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
            cc.storage = Some(&storage);
            let mut app = EditorApp::new(
                &cc,
                Startup {
                    cwd: Some(root.clone()),
                    ..Default::default()
                },
            );
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.workspace.preparing() {
                app.poll(&ctx);
                assert!(
                    Instant::now() < deadline,
                    "CWD preparation stalled: {:?}",
                    app.notice
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            let workspace = app
                .workspace
                .as_ref()
                .unwrap_or_else(|| panic!("CWD {root:?} was not opened: {:?}", app.notice));
            assert!(workspace.ready && workspace.connected);
            assert_eq!(workspace.root, canonical.to_string_lossy());
            assert!(
                !workspace.plan.requested
                    && !workspace.plan.active
                    && !workspace.plan.project_read_only
            );
            assert_eq!(workspace.sandbox_options, sandbox::Options::default());
            assert!(
                app.notice.as_ref().is_none_or(|notice| !notice.1),
                "{:?}",
                app.notice
            );
            assert_eq!(app.presentation.area, areas::Area::Welcome);
            assert!(app.presentation.sidebar.is_none());
            assert_eq!(app.sandbox_defaults, defaults);
            assert_eq!(
                app.saved_sandbox_for(canonical.to_str().unwrap(), false),
                Some(defaults)
            );
            assert!(
                !app.workbench.preferences_pending,
                "Implicit startup must not rewrite saved grants"
            );
            assert!(app.terminal.is_none() && !app.agents.chat.busy);
            app.set_explorer_visible(egui::ViewportId::ROOT, true);
            assert_eq!(app.presentation.area, areas::Area::Projects);
            assert!(app.explorer_visible(egui::ViewportId::ROOT));
            assert!(
                app.explorer_state
                    .directories
                    .contains_key(canonical.to_str().unwrap())
            );
        }
    }
}

#[test]
fn explicit_startup_sandbox_requests_are_not_downgraded_to_normal_cwd() {
    let home = files::expand_home("~").canonicalize().unwrap();
    for implicit in [false, true] {
        let ctx = egui::Context::default();
        let mut app = EditorApp::new(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            Startup {
                cwd: implicit.then(|| home.clone()),
                local: (!implicit).then(|| home.clone()),
                sandbox: true,
                ..Default::default()
            },
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.workspace.preparing() {
            app.poll(&ctx);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            app.workspace.is_none(),
            "Explicit whole-home sandbox must still be rejected"
        );
        assert!(
            app.notice.as_ref().is_some_and(|(message, error, _)| *error
                && message.contains("Sandboxing the whole home directory")),
            "{:?}",
            app.notice
        );
    }
}

#[test]
fn local_startup_home_file_opens_without_a_project_and_saves_safely() {
    let file = tempfile::Builder::new()
        .prefix(".rode-startup-")
        .suffix(".txt")
        .tempfile_in(files::expand_home("~"))
        .unwrap();
    std::fs::write(file.path(), "standalone contents\n").unwrap();
    let path = file.path().canonicalize().unwrap();
    let ctx = egui::Context::default();
    let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let defaults = sandbox::Options {
        enabled: true,
        ..Default::default()
    };
    let mut storage = MemoryStorage::default();
    storage.0.insert(
        "sandbox_defaults".into(),
        serde_json::to_string(&defaults).unwrap(),
    );
    cc.storage = Some(&storage);
    let mut app = EditorApp::new(
        &cc,
        Startup {
            local: Some(path.clone()),
            ..Default::default()
        },
    );
    // A late startup result must not discard a buffer edited while it was loading.
    app.new_file();
    app.documents[0].fixture_content().text = "keep these edits".into();
    app.documents[0].set_dirty_fixture(true);
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.workspace.preparing() || app.documents.has_pending_opens() {
        app.poll(&ctx);
        assert!(
            Instant::now() < deadline,
            "Startup stalled: {:?}",
            app.notice
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.documents.len(), 2, "{:?}", app.notice);
    assert_eq!(app.documents[0].text, "keep these edits");
    assert!(app.documents[0].dirty());
    assert!(app.workspace.is_none() && !app.project_ready());
    assert!(app.terminal.is_none() && app.explorer_state.directories.is_empty());
    assert_eq!(app.sandbox_defaults, defaults);
    assert!(app.sandbox_policies_for_host(false).is_empty());
    let doc = app.documents.active_mut().unwrap();
    assert_eq!(doc.path.as_deref(), path.to_str());
    assert_eq!(doc.text, "standalone contents\n");
    doc.fixture_content().text.push_str("edited\n");
    doc.set_dirty_fixture(true);
    doc.advance_version_fixture();
    app.save_active(&ctx, false);
    while app.documents[app.documents.active_index()].saving {
        app.poll(&ctx);
        assert!(Instant::now() < deadline, "Save stalled: {:?}", app.notice);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "standalone contents\nedited\n"
    );
    assert!(!app.documents[app.documents.active_index()].dirty());
    // Standalone writes still enforce revision checks against external edits.
    std::fs::write(&path, "external change\n").unwrap();
    app.documents
        .active_mut()
        .unwrap()
        .fixture_content()
        .text
        .push_str("unsaved edit\n");
    app.documents.active_mut().unwrap().set_dirty_fixture(true);
    app.documents
        .active_mut()
        .unwrap()
        .advance_version_fixture();
    app.save_active(&ctx, false);
    while app.documents[app.documents.active_index()].saving {
        app.poll(&ctx);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "external change\n");
    assert!(app.documents[app.documents.active_index()].dirty());
    let _ = ctx.run(Default::default(), |ctx| app.update_window_title(ctx));
    assert!(app.last_window_title.ends_with("[File mode]"));
}

#[test]
fn startup_file_mode_never_overrides_explicit_policies_or_directory_requests() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let project = home.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let file = home.join("notes λ.txt");
    let project_file = project.join("notes.txt");
    std::fs::write(&file, "home").unwrap();
    std::fs::write(&project_file, "project").unwrap();
    let alias = directory.path().join("home-alias");
    std::os::unix::fs::symlink(&home, &alias).unwrap();
    for (input, force, saved, standalone) in [
        (file.clone(), false, false, true),
        (alias.join("notes λ.txt"), false, false, true),
        (file.clone(), true, false, false),
        (file.clone(), false, true, false),
        (home.clone(), false, false, false),
        (project_file, false, false, false),
    ] {
        let options = sandbox::Options {
            enabled: true,
            ..Default::default()
        };
        let mut request = Request::Prepare {
            path: input.to_string_lossy().into_owned(),
            sandbox: Default::default(),
        };
        let mut job = Job::Prepare {
            remote: false,
            options: options.clone(),
            keep_buffers: false,
            token: workspace::PreparationId::fixture(7),
            documents_at_start: vec![],
            policy: workspace::PreparationPolicy::Saved(force),
            open_file: None,
        };
        let policies = if saved {
            BTreeMap::from([(
                home.canonicalize().unwrap().to_string_lossy().into_owned(),
                options,
            )])
        } else {
            BTreeMap::new()
        };
        workers::resolve_startup_path(&mut request, &mut job, &policies, &alias).unwrap();
        assert_eq!(
            matches!(job, Job::StandaloneFile { token, .. } if token == workspace::PreparationId::fixture(7)),
            standalone,
            "{input:?}, force={force}, saved={saved}"
        );
    }
    // An unresolvable HOME is an error, not a reason to drop the requested policy.
    assert!(sandbox::project_root_contains_home(&home, &directory.path().join("missing")).is_err());
}

#[test]
fn local_startup_opens_files_and_directories_and_saves_to_the_original_file() {
    // Relative input stays relative to the process cwd without changing that
    // shared cwd while other tests run. Include spaces, Unicode and a symlink.
    let directory = tempfile::Builder::new()
        .prefix(".rode-startup-")
        .tempdir_in(".")
        .unwrap();
    let file = directory.path().join("individual file λ.txt");
    std::fs::write(&file, "startup contents\n").unwrap();
    let absolute_file = file.canonicalize().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let link = directory.path().join("linked-file.txt");
    std::os::unix::fs::symlink(&absolute_file, &link).unwrap();

    for path in [
        directory.path().to_owned(),
        root.clone(),
        file.clone(),
        absolute_file.clone(),
        link,
    ] {
        let is_file = path.is_file();
        std::fs::write(&file, "startup contents\n").unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(
            &cc,
            Startup {
                local: Some(path.clone()),
                ..Default::default()
            },
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.workspace.preparing() || app.documents.has_pending_opens() {
            app.poll(&ctx);
            assert!(
                Instant::now() < deadline,
                "Startup did not finish: {path:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let workspace = app
            .workspace
            .as_ref()
            .unwrap_or_else(|| panic!("Startup failed for {path:?}: {:?}", app.notice));
        assert_eq!(workspace.root, root.to_string_lossy());
        assert!(workspace.ready && workspace.connected);
        assert_eq!(app.documents.len(), usize::from(is_file));
        if is_file {
            let doc = app.documents.active_mut().unwrap();
            assert_eq!(doc.path.as_deref(), absolute_file.to_str());
            assert_eq!(doc.text, "startup contents\n");
            assert!(!doc.dirty());
            assert_eq!(app.presentation.surface, tool_windows::Surface::Editor);
            doc.fixture_content().text.push_str("edited\n");
            doc.set_dirty_fixture(true);
            doc.advance_version_fixture();
            app.save_active(&ctx, false);
            while app.documents[app.documents.active_index()].saving {
                app.poll(&ctx);
                assert!(Instant::now() < deadline, "Save did not finish: {path:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                std::fs::read_to_string(&file).unwrap(),
                "startup contents\nedited\n"
            );
            assert!(!app.documents[app.documents.active_index()].dirty());
        }
    }
}

#[test]
fn local_startup_missing_path_reports_an_error_without_creating_a_workspace() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("missing.txt");
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(
        &cc,
        Startup {
            local: Some(path.clone()),
            ..Default::default()
        },
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.workspace.preparing() {
        app.poll(&ctx);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.workspace.is_none() && app.documents.is_empty());
    assert!(
        app.notice
            .as_ref()
            .is_some_and(|(text, error, _)| { *error && text.contains("missing.txt") })
    );
    assert!(!path.exists());
}

#[test]
fn extensions_shortcut_handles_native_cut_events_without_consuming_plain_cut() {
    let shortcut = egui::Modifiers::CTRL | egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    for (modifiers, events, opens, cut_remains) in [
        (shortcut, vec![egui::Event::Cut], true, false),
        (
            egui::Modifiers::NONE,
            vec![
                egui::Event::Cut,
                egui::Event::Key {
                    key: Key::X,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: shortcut,
                },
            ],
            true,
            false,
        ),
        (
            egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
            vec![egui::Event::Cut],
            false,
            true,
        ),
        (
            shortcut | egui::Modifiers::ALT,
            vec![egui::Event::Cut],
            false,
            true,
        ),
    ] {
        let ctx = egui::Context::default();
        let _ = ctx.run(
            egui::RawInput {
                modifiers,
                events,
                ..Default::default()
            },
            |ctx| {
                assert_eq!(consume_extensions_shortcut(ctx), opens);
                assert_eq!(
                    ctx.input(|i| i.events.contains(&egui::Event::Cut)),
                    cut_remains
                );
            },
        );
    }
}

#[test]
fn terminal_navigation_reaches_the_pty_on_the_first_frame_after_focus() {
    use portable_pty::CommandBuilder;
    for (key, modifiers, bytes) in [
        (Key::Tab, egui::Modifiers::NONE, b"\t".as_slice()),
        (Key::Tab, egui::Modifiers::SHIFT, b"\x1b[Z".as_slice()),
        (Key::ArrowUp, egui::Modifiers::NONE, b"\x1b[A".as_slice()),
        (Key::ArrowLeft, egui::Modifiers::NONE, b"\x1b[D".as_slice()),
        (Key::Escape, egui::Modifiers::NONE, b"\x1b".as_slice()),
    ] {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.new_file();
        let mut command = CommandBuilder::new("python3");
        command.args(["-u", "-c", &format!("import sys,tty;tty.setraw(0);print('READY',flush=True);data=sys.stdin.buffer.read({});print('BYTES_'+data.hex(),flush=True)", bytes.len())]);
        app.terminal = Some(Terminal::spawn(&ctx, command, "Input recorder".into()).unwrap());
        app.show_terminal = true;
        app.terminal_intent();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.terminal.as_ref().unwrap().contents().contains("READY") {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let frame = |time| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(850., 560.),
            )),
            time: Some(time),
            ..Default::default()
        };
        let _ = ctx.run(frame(0.), |ctx| {
            app.workspace_content(ctx);
            Terminal::focus(ctx);
        });
        let mut input = frame(0.1);
        input.modifiers = modifiers;
        input.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
        let _ = ctx.run(input, |ctx| {
            app.shortcuts(ctx);
            app.workspace_content(ctx);
        });
        // Back-tab navigation can schedule a focus change for the next frame.
        let _ = ctx.run(frame(0.2), |ctx| {
            app.shortcuts(ctx);
            app.workspace_content(ctx);
        });
        assert!(
            Terminal::focused(&ctx),
            "{modifiers:?}+{key:?} moved terminal focus into editor controls"
        );
        let expected = format!(
            "BYTES_{}",
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app
            .terminal
            .as_ref()
            .unwrap()
            .contents()
            .contains(&expected)
        {
            assert!(
                Instant::now() < deadline,
                "{modifiers:?}+{key:?} did not reach the PTY"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.documents[0].text.is_empty());
    }
}

#[test]
fn edits_made_while_a_project_opens_are_not_silently_discarded() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());

    let preparation = app.workspace.begin_preparation();
    // The request started with no buffers, but the user edited while waiting.
    app.new_file();
    app.documents[0].fixture_content().text = "typed during slow project opening".into();
    let project = tempfile::tempdir().unwrap();
    let file = project.path().join("startup.txt");
    std::fs::write(&file, "open after confirmation").unwrap();
    let response = files::local(&Request::Prepare {
        path: project.path().to_string_lossy().into(),
        sandbox: Default::default(),
    })
    .unwrap();
    app.workers
        .workspace(&ctx)
        .send(WorkspaceEvent::Done {
            job: Job::Prepare {
                remote: false,
                options: Default::default(),
                keep_buffers: false,
                token: preparation,
                documents_at_start: vec![],
                policy: workspace::PreparationPolicy::Given,
                open_file: Some(file.to_string_lossy().into_owned()),
            },
            result: Box::new(Ok(response)),
        })
        .unwrap();
    app.poll(&ctx);
    assert!(matches!(
        app.pending.as_ref(),
        Some(Action::PreparedProject { id }) if app.workspace.prepared(*id).and_then(|p| p.open_file.as_deref()) == file.to_str()
    ));
    assert_eq!(app.documents[0].text, "typed during slow project opening");
    assert!(app.workspace.is_none());
    // Superseding work invalidates the old confirmation without discarding the buffer.
    let obsolete = app.pending.as_ref().unwrap().clone();
    app.cancel_guarded_action();
    let current = app.workspace.begin_preparation();
    app.perform_fixture(obsolete, &ctx);
    assert!(app.workspace.preparing());
    assert!(app.workspace.prepared(preparation).is_none());
    assert!(app.workspace.is_none());
    assert!(app.workspace.finish_preparation(current));
    assert_eq!(app.documents.len(), 1);
}

#[test]
fn file_operations_wait_until_the_requested_project_environment_is_ready() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    let mut workspace = remote_workspace();
    workspace.ready = false;
    app.workspace.set_fixture(Some(workspace));
    app.new_file();
    app.documents[0].fixture_content().text = "keep edits".into();
    app.save_document(app.documents[0].id, "/not-written.rs".into(), true, &ctx);
    assert!(!app.documents[0].saving);
    assert_eq!(app.documents[0].text, "keep edits");
    assert!(
        app.notice
            .as_ref()
            .is_some_and(|(text, _, _)| text.contains("environment to be ready"))
    );
    app.open_file("/not-read.rs".into(), &ctx);
    assert!(!app.documents.has_pending_opens());
    assert_eq!(app.documents.len(), 1);
}

pub(super) fn remote_workspace() -> Workspace {
    let remote = Remote::new(Profile {
        host: "test-host".into(),
        user: "researcher".into(),
        ..Default::default()
    })
    .unwrap();
    Workspace {
        root: "/scratch/researcher/project".into(),
        remote: Some(remote),
        connected: true,
        ready: true,
        plan: Default::default(),
        sandbox_options: Default::default(),
    }
}

#[test]
fn transport_loss_preserves_dirty_remote_buffers_and_invalidates_host_work() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.workspace.set_fixture(Some(remote_workspace()));
    let remote = app.workspace.as_ref().unwrap().remote.clone().unwrap();
    std::fs::write(&remote.socket, "owned connection fixture").unwrap();
    app.new_file();
    let doc = &mut app.documents[0];
    doc.fixture_content().path = Some("/scratch/researcher/project/main.rs".into());
    doc.fixture_content().revision = Some("remote revision".into());
    doc.fixture_content().text = "unsaved remote edits".into();
    doc.set_dirty_fixture(true);
    doc.set_version_fixture(3);
    doc.selection = Some((2, 5));
    let generation = app.workers.generation();
    let project_token = app.workspace.preparation_identity();
    let folder_token = app.project_picker.token;
    let cancel = app.workspace.connection_cancellation().clone();
    app.workspace.begin_preparation();
    app.detach_ssh(documents::Retention::Keep, &ctx);
    assert!(app.workspace.is_none());
    assert!(!app.project_ready());
    assert!(!app.workspace.preparing());
    assert!(cancel.load(Ordering::Acquire));
    assert!(!remote.socket.exists());
    assert!(app.workers.generation() > generation);
    assert_ne!(app.workspace.preparation_identity(), project_token);
    assert!(app.project_picker.token > folder_token);
    assert_eq!(app.documents[0].text, "unsaved remote edits");
    assert!(app.documents[0].dirty());
    assert_eq!(app.documents[0].version(), 3);
    assert_eq!(app.documents[0].selection, Some((2, 5)));
    assert!(app.documents[0].path.is_none());
    assert!(app.documents[0].revision.is_none());
    assert_eq!(app.documents[0].name(), "main.rs");
    assert_eq!(
        app.documents[0].display_path(),
        Some("/scratch/researcher/project/main.rs")
    );
    assert!(app.pending.is_none());
    assert!(app.ssh_master.is_none());
    assert!(app.terminal.is_none());
    app.workers
        .workspace_at(&ctx, generation)
        .send(WorkspaceEvent::Connected { result: Ok(()) })
        .unwrap();
    app.poll(&ctx);
    assert!(app.workspace.is_none());
    app.set_dialog(Dialog::Folder);
    assert!(!app.project_picker.remote);
    assert_eq!(
        app.project_picker.path,
        std::env::current_dir().unwrap().to_string_lossy()
    );
    app.update_window_title(&ctx);
    assert_eq!(app.last_window_title, "RODE");
    app.save_document(app.documents[0].id, "/not-local.rs".into(), false, &ctx);
    assert!(!app.documents[0].saving);
    assert_eq!(app.documents[0].text, "unsaved remote edits");
}

#[test]
fn open_folder_defaults_to_the_remote_host_and_local_open_is_explicit() {
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.workspace.set_fixture(Some(remote_workspace()));
    let socket = app
        .workspace
        .as_ref()
        .unwrap()
        .remote
        .as_ref()
        .unwrap()
        .socket
        .clone();
    app.set_dialog(Dialog::Folder);
    assert!(app.project_picker.remote);
    assert_eq!(app.project_picker.path, "/scratch/researcher/project");
    app.open_local_folder_dialog();
    assert!(!app.project_picker.remote);
    assert_eq!(
        app.workspace
            .as_ref()
            .unwrap()
            .remote
            .as_ref()
            .unwrap()
            .socket,
        socket
    );
}

#[test]
fn project_switch_still_protects_unsaved_buffers() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.workspace.set_fixture(Some(remote_workspace()));
    app.new_file();
    app.documents[0].fixture_content().text = "unsaved remote edits".into();
    app.guarded(
        Action::Project {
            path: "/scratch/other".into(),
            remote: true,
            options: Default::default(),
        },
        &ctx,
    );
    assert!(app.pending.is_some());
    assert!(!app.workspace.preparing());
    assert_eq!(app.documents[0].text, "unsaved remote edits");
    assert_eq!(
        app.workspace.as_ref().unwrap().root,
        "/scratch/researcher/project"
    );
}

#[test]
fn late_folder_browse_cannot_overwrite_another_dialog_or_user_input() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.set_dialog(Dialog::Folder);
    let old = app.project_picker.path.clone();
    let token = app.project_picker.token;
    app.set_dialog(Dialog::Open);
    app.dialog_input = "keep-this.rs".into();
    let response = files::Response {
        path: "/old/folder".into(),
        image: None,
        binary: None,
        pdf: None,
        hex: None,
        attachment: None,
        notebook_codec: None,
        notebook: None,
        preview: None,
        entries: vec![],
        text: String::new(),
        revision: String::new(),
        project: None,
        tool: None,
    };
    app.workers
        .workspace(&ctx)
        .send(WorkspaceEvent::Done {
            job: Job::Browse {
                remote: false,
                token,
                path: old,
                options: app.project_picker.sandbox.clone(),
            },
            result: Box::new(Ok(response.clone())),
        })
        .unwrap();
    app.poll(&ctx);
    assert_eq!(app.dialog_input, "keep-this.rs");
    app.set_dialog(Dialog::Folder);
    let old = app.project_picker.path.clone();
    let token = app.project_picker.token;
    app.project_picker.path = "/newly/typed/path".into();
    app.workers
        .workspace(&ctx)
        .send(WorkspaceEvent::Done {
            job: Job::Browse {
                remote: false,
                token,
                path: old,
                options: app.project_picker.sandbox.clone(),
            },
            result: Box::new(Ok(response)),
        })
        .unwrap();
    app.poll(&ctx);
    assert_eq!(app.project_picker.path, "/newly/typed/path");
}

#[derive(Default)]
struct MemoryStorage(HashMap<String, String>, usize);

impl eframe::Storage for MemoryStorage {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.into(), value);
    }
    fn flush(&mut self) {
        self.1 += 1;
    }
}

#[test]
fn interface_scale_tracks_monitor_dpi_and_preserves_editor_state() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_file();
    app.documents[0].fixture_content().text = "unsaved work".into();
    app.font_size = 19.;
    app.set_ui_scale(0.75, &ctx);
    let mut storage = MemoryStorage::default();
    app.persist_ui_scale(Some(&mut storage));
    assert_eq!(storage.0["ui_scale"], "0.75");
    assert_eq!(storage.1, 1);
    app.persist_ui_scale(Some(&mut storage));
    assert_eq!(storage.1, 1, "Idle frames must not save scale repeatedly");
    for native_dpi in [1., 2.] {
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(native_dpi);
        let _ = ctx.run(input, |ctx| {
            assert_eq!(ctx.pixels_per_point(), native_dpi * 0.75);
        });
    }
    app.select_theme("carbon", &ctx);
    assert_eq!(ctx.zoom_factor(), 0.75);
    assert_eq!(app.font_size, 19.);
    assert_eq!(app.documents[0].text, "unsaved work");
    assert!(app.documents[0].dirty());
    let restored_ctx = egui::Context::default();
    let mut cc = eframe::CreationContext::_new_kittest(restored_ctx.clone());
    // Ignore stale scale in egui's private GUI snapshot on restart.
    restored_ctx.options_mut(|options| options.zoom_factor = 2.);
    cc.storage = Some(&storage);
    let restored = EditorApp::new(&cc, Startup::default());
    assert_eq!(restored.ui_scale, 0.75);
    let _ = restored_ctx.run(Default::default(), |ctx| {
        assert_eq!(ctx.zoom_factor(), 0.75);
        assert!(!ctx.options(|options| options.zoom_with_keyboard));
    });
    assert!(!restored.ui_scale_save_pending);
}

#[test]
fn invalid_interface_scale_uses_system_display_scaling() {
    for invalid in ["NaN", "inf", "bad", "0", "-1", "5"] {
        let mut storage = MemoryStorage::default();
        storage.0.insert("ui_scale".into(), invalid.into());
        let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        cc.storage = Some(&storage);
        let app = EditorApp::new(&cc, Startup::default());
        assert_eq!(app.ui_scale, 1., "{invalid}");
    }
}

#[test]
fn word_wrap_persists_immediately_and_preserves_unsaved_source() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    assert!(!app.word_wrap);
    app.new_file();
    app.documents[0].fixture_content().text = "unsaved long source ".repeat(80);
    let source = app.documents[0].text.clone();
    let id = app.documents[0].id;
    let version = app.documents[0].version();
    app.execute_command(Command::WordWrap, &ctx);
    assert!(app.word_wrap);
    assert!(app.command_selected(Command::WordWrap, &ctx));
    assert_eq!(app.documents[0].id, id);
    assert_eq!(app.documents[0].version(), version);
    assert_eq!(app.documents[0].text, source);
    let mut storage = MemoryStorage::default();
    app.persist_word_wrap(Some(&mut storage));
    assert_eq!(storage.0["word_wrap"], "true");
    assert_eq!(storage.1, 1);
    app.persist_word_wrap(Some(&mut storage));
    assert_eq!(storage.1, 1);
    let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    cc.storage = Some(&storage);
    assert!(EditorApp::new(&cc, Startup::default()).word_wrap);
    app.execute_command(Command::WordWrap, &ctx);
    app.persist_word_wrap(Some(&mut storage));
    assert_eq!(storage.0["word_wrap"], "false");
    assert_eq!(app.documents[0].text, source);
}

#[test]
fn appearance_defaults_preserve_saved_choices_and_cli_precedence() {
    let storage = MemoryStorage::default();
    let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    cc.storage = Some(&storage);
    let app = EditorApp::new(&cc, Startup::default());
    assert_eq!(app.themes.active().id, "monokai-vibrant");
    assert_eq!(app.themes.active().palette.background_opacity, 0.7);
    assert_eq!(app.themes.active().palette.popup_opacity, 0.7);
    assert!(
        !app.theme_save_pending
            && !app.background_opacity_save_pending
            && !app.popup_opacity_save_pending
    );

    for (background, popup) in [(0., 1.), (1., 0.), (0.85, 0.6)] {
        let mut storage = MemoryStorage::default();
        storage.0.insert(theme::STORAGE_KEY.into(), "carbon".into());
        storage
            .0
            .insert(theme::OPACITY_STORAGE_KEY.into(), background.to_string());
        storage
            .0
            .insert(theme::POPUP_OPACITY_STORAGE_KEY.into(), popup.to_string());
        let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        cc.storage = Some(&storage);
        for requested in [None, Some("phosphor".to_owned())] {
            let app = EditorApp::new(
                &cc,
                Startup {
                    theme: requested.clone(),
                    ..Default::default()
                },
            );
            assert_eq!(
                app.themes.active().id,
                requested.as_deref().unwrap_or("carbon")
            );
            assert_eq!(app.themes.active().palette.background_opacity, background);
            assert_eq!(app.themes.active().palette.popup_opacity, popup);
        }
    }
}

#[test]
fn background_opacity_preserves_colors_edits_and_saved_theme_choices() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_file();
    app.documents[0].fixture_content().text = "unsaved work".into();
    let palette = app.themes.active().palette;
    let version = app.documents[0].version();
    assert_eq!(palette.background_opacity, theme::DEFAULT_OPACITY);
    app.set_background_opacity(0.85, &ctx);
    let translucent = app.themes.active().palette;
    assert_eq!(translucent.background, palette.background);
    assert_eq!(translucent.terminal_background, palette.terminal_background);
    assert_eq!(translucent.text, palette.text);
    assert_eq!(translucent.surface_fill(translucent.background).a(), 217);
    assert_eq!(
        ctx.style().visuals.window_fill,
        palette.popup_fill(palette.panel)
    );
    assert_eq!(
        ctx.style().visuals.text_edit_bg_color,
        Some(palette.background)
    );
    assert_eq!(ctx.style().visuals.widgets.inactive.bg_fill, palette.raised);
    assert_eq!(
        eframe::App::clear_color(&app, &ctx.style().visuals),
        [0.; 4]
    );
    let mut storage = MemoryStorage::default();
    storage.0.insert("font_size".into(), "19".into());
    app.persist_theme_choice(Some(&mut storage));
    assert_eq!(storage.0[theme::OPACITY_STORAGE_KEY], "0.85");
    assert_eq!(storage.0["font_size"], "19");
    assert_eq!(storage.1, 1);
    app.persist_theme_choice(Some(&mut storage));
    assert_eq!(storage.1, 1, "Idle frames must not rewrite opacity");
    app.select_theme("carbon", &ctx);
    assert_eq!(app.themes.active().palette.background_opacity, 0.85);
    assert_eq!(app.documents[0].version(), version);
    assert_eq!(app.documents[0].text, "unsaved work");
    let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    cc.storage = Some(&storage);
    let restored = EditorApp::new(&cc, Startup::default());
    assert_eq!(restored.themes.active().palette.background_opacity, 0.85);
    assert!(!restored.background_opacity_save_pending);
    app.set_background_opacity(0., &ctx);
    assert_eq!(
        app.themes.active().palette.surface_fill(palette.panel),
        egui::Color32::TRANSPARENT
    );
    assert_eq!(
        ctx.style().visuals.window_fill,
        app.themes
            .active()
            .palette
            .popup_fill(app.themes.active().palette.panel)
    );
}

#[test]
fn popup_opacity_changes_floating_surfaces_and_saves_only_its_own_preference() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    let palette = app.themes.active().palette;
    assert_eq!(palette.popup_opacity, theme::DEFAULT_OPACITY);
    app.set_popup_opacity(0.85, &ctx);
    let style = ctx.style();
    let fill = palette.panel.gamma_multiply(0.85);
    for frame in [
        egui::Frame::menu(&style),
        egui::Frame::popup(&style),
        egui::Frame::window(&style),
        theme::dialog_frame(&style, app.themes.active().palette),
    ] {
        assert_eq!(frame.fill, fill);
    }
    assert_eq!(
        style.visuals.panel_fill,
        palette.surface_fill(palette.background)
    );
    assert_eq!(style.visuals.widgets.inactive.fg_stroke.color, palette.text);
    assert_eq!(style.visuals.text_edit_bg_color, Some(palette.background));
    assert_eq!(
        app.themes.active().palette.background_opacity,
        theme::DEFAULT_OPACITY
    );
    // Another running window may have changed desktop opacity. A menu-only
    // edit must not overwrite that unrelated saved value with this view's copy.
    let mut storage = MemoryStorage::default();
    storage
        .0
        .insert(theme::OPACITY_STORAGE_KEY.into(), "0.6".into());
    app.persist_theme_choice(Some(&mut storage));
    assert_eq!(storage.0[theme::POPUP_OPACITY_STORAGE_KEY], "0.85");
    assert_eq!(storage.0[theme::OPACITY_STORAGE_KEY], "0.6");
    assert_eq!(storage.1, 1);
    app.persist_theme_choice(Some(&mut storage));
    assert_eq!(storage.1, 1);
    app.select_theme("carbon", &ctx);
    assert_eq!(app.themes.active().palette.popup_opacity, 0.85);
    let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    cc.storage = Some(&storage);
    let mut restored = EditorApp::new(&cc, Startup::default());
    assert_eq!(restored.themes.active().palette.background_opacity, 0.6);
    assert_eq!(restored.themes.active().palette.popup_opacity, 0.85);
    assert!(!restored.popup_opacity_save_pending);
    restored.set_background_opacity(1., &cc.egui_ctx);
    assert_eq!(restored.themes.active().palette.popup_opacity, 0.85);
    restored.set_popup_opacity(0., &cc.egui_ctx);
    assert_eq!(
        cc.egui_ctx.style().visuals.window_fill,
        egui::Color32::TRANSPARENT
    );
    assert_eq!(
        cc.egui_ctx.style().visuals.widgets.inactive.fg_stroke.color,
        restored.themes.active().palette.text
    );
}

#[test]
fn invalid_saved_opacity_uses_the_initial_defaults() {
    for (key, invalid) in [theme::OPACITY_STORAGE_KEY, theme::POPUP_OPACITY_STORAGE_KEY]
        .into_iter()
        .flat_map(|key| ["NaN", "inf", "bad", "-1", "2"].map(|invalid| (key, invalid)))
    {
        let mut storage = MemoryStorage::default();
        storage.0.insert(key.into(), invalid.into());
        let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        cc.storage = Some(&storage);
        let app = EditorApp::new(&cc, Startup::default());
        assert_eq!(
            app.themes.active().palette.background_opacity,
            theme::DEFAULT_OPACITY,
            "{invalid}"
        );
        assert_eq!(
            app.themes.active().palette.popup_opacity,
            theme::DEFAULT_OPACITY,
            "{key}: {invalid}"
        );
    }
}

#[test]
fn theme_change_flushes_preferences_without_exiting_or_waiting_for_autosave() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    let mut storage = MemoryStorage::default();
    storage.0.insert("font_size".into(), "19".into());
    app.persist_theme_choice(Some(&mut storage));
    assert_eq!(storage.1, 0);
    app.select_theme("carbon", &ctx);
    app.persist_theme_choice(Some(&mut storage));
    assert_eq!(storage.0[theme::STORAGE_KEY], "carbon");
    assert_eq!(storage.0["font_size"], "19");
    assert_eq!(storage.1, 1);
    app.persist_theme_choice(Some(&mut storage));
    assert_eq!(
        storage.1, 1,
        "Unchanged frames must not repeatedly flush storage"
    );
    app.select_theme("phosphor", &ctx);
    app.persist_theme_choice(Some(&mut storage));
    assert_eq!(storage.0[theme::STORAGE_KEY], "phosphor");
    assert_eq!(storage.1, 2);
}

#[test]
fn missing_preference_storage_reports_that_the_theme_could_not_be_saved() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.select_theme("carbon", &ctx);
    app.persist_theme_choice(None);
    assert_eq!(app.themes.active().id, "carbon");
    assert!(
        app.notice
            .as_ref()
            .is_some_and(|(text, error, _)| *error && text.contains("could not be saved"))
    );
    assert!(!app.theme_save_pending);
}

#[test]
fn theme_choice_persists_without_touching_unsaved_edits_or_font_size() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    assert_eq!(app.themes.active().id, theme::DEFAULT_THEME_ID);
    app.new_file();
    app.documents[0].fixture_content().text = "unsaved work".into();
    app.font_size = 19.0;
    app.select_theme("carbon", &ctx);
    assert_eq!(app.documents.len(), 1);
    assert_eq!(app.documents[0].text, "unsaved work");
    assert!(app.documents[0].dirty());
    assert_eq!(app.font_size, 19.0);
    let mut storage = MemoryStorage::default();
    eframe::App::save(&mut app, &mut storage);
    let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    cc.storage = Some(&storage);
    let restored = EditorApp::new(&cc, Startup::default());
    assert_eq!(restored.themes.active().id, "carbon");
    assert_eq!(restored.font_size, 19.0);
    let overridden = EditorApp::new(
        &cc,
        Startup {
            theme: Some("phosphor".into()),
            ..Default::default()
        },
    );
    assert_eq!(overridden.themes.active().id, "phosphor");
    let mut legacy_storage = MemoryStorage::default();
    legacy_storage
        .0
        .insert(theme::STORAGE_KEY.into(), "phosphor".into());
    cc.storage = Some(&legacy_storage);
    let legacy_choice = EditorApp::new(&cc, Startup::default());
    assert_eq!(legacy_choice.themes.active().id, "phosphor");
}

#[test]
fn syntax_selection_saves_only_its_own_preference_and_restores_independently() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_file();
    app.documents[0].fixture_content().text = "unsaved text".into();
    app.font_size = 19.;
    let mut storage = MemoryStorage::default();
    storage.0.insert(theme::STORAGE_KEY.into(), "neon".into());
    app.select_syntax_theme("dracula", &ctx);
    app.persist_theme_choice(Some(&mut storage));
    assert_eq!(storage.0[theme::syntax::STORAGE_KEY], "dracula");
    assert_eq!(storage.0[theme::STORAGE_KEY], "neon");
    assert_eq!(storage.1, 1);
    app.persist_theme_choice(Some(&mut storage));
    assert_eq!(storage.1, 1);
    assert_eq!(app.documents[0].text, "unsaved text");
    assert_eq!(app.font_size, 19.);
    assert!(app.documents[0].dirty());
    app.select_theme("carbon", &ctx);
    app.persist_theme_choice(Some(&mut storage));
    assert_eq!(storage.0[theme::syntax::STORAGE_KEY], "dracula");
    assert_eq!(app.themes.active_syntax().id, "dracula");
    let mut cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    cc.storage = Some(&storage);
    let restored = EditorApp::new(&cc, Startup::default());
    assert_eq!(restored.themes.active().id, "carbon");
    assert_eq!(restored.themes.active_syntax().id, "dracula");
    let override_app = EditorApp::new(
        &cc,
        Startup {
            syntax_theme: Some("nord".into()),
            ..Default::default()
        },
    );
    assert_eq!(override_app.themes.active().id, "carbon");
    assert_eq!(override_app.themes.active_syntax().id, "nord");
    let fallback = EditorApp::new(
        &cc,
        Startup {
            syntax_theme: Some("absent".into()),
            ..Default::default()
        },
    );
    assert_eq!(fallback.themes.active_syntax().id, "ui");
    assert!(fallback.notice.is_some());
}

#[test]
fn save_acknowledgement_keeps_edits_typed_during_save() {
    let mut documents = documents::Documents::default();
    documents.new_file();
    let document = documents.active_mut().unwrap();
    document.fixture_content().text = "original".into();
    document.acknowledge_save("file.rs".into(), "original".into(), "old".into());
    document.fixture_content().text = "submitted edits".into();
    document.sync_source_fixture();
    document.fixture_content().saving = true;
    document.fixture_content().text = "newer edits".into();
    document.sync_source_fixture();
    let version = document.version();
    document.acknowledge_save(
        "file.rs".into(),
        "submitted edits".into(),
        "new revision".into(),
    );
    assert!(document.dirty());
    assert_eq!(document.version(), version);
    assert!(!document.saving);
    assert_eq!(document.text, "newer edits");
    assert_eq!(document.revision.as_deref(), Some("new revision"));
}
