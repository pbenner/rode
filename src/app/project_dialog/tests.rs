use super::*;

fn frame(
    app: &mut EditorApp,
    ctx: &egui::Context,
    state: &std::path::Path,
    size: egui::Vec2,
    events: Vec<egui::Event>,
) -> serde_json::Value {
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
        |ctx| {
            app.dialogs(ctx);
            app.notice_ui(ctx);
        },
    );
    serde_json::from_slice(&std::fs::read(state).unwrap()).unwrap()
}

fn control(state: &serde_json::Value, name: &str) -> egui::Rect {
    let button = state["buttons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|button| button["name"] == name)
        .unwrap_or_else(|| panic!("Missing {name}: {state}"));
    assert_eq!(button["enabled"], true, "{name}: {state}");
    let [left, top, right, bottom]: [f32; 4] =
        serde_json::from_value(button["rect"].clone()).unwrap();
    egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom))
}

#[test]
fn expanded_access_rules_keep_help_wrapping_and_dialog_geometry_stable() {
    for theme in ["sumie-light", "carbon"] {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let directory = tempfile::tempdir().unwrap();
            let state = directory.path().join("ui.json");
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
            ctx.style_mut(|style| style.animation_time = 0.);
            ui_probe::install_at(&ctx, state.clone());
            app.set_dialog(Dialog::Folder);
            app.project_picker.needs_load = false;
            app.project_picker.loading = false;
            app.project_picker.sandbox.enabled = true;
            app.project_picker.path = "/project".into();
            app.project_picker.policy_path = "/project".into();
            app.project_picker.entries = (0..50)
                .map(|index| Entry {
                    path: format!("/project/child-{index}"),
                    name: format!("child-{index}"),
                    dir: true,
                })
                .collect();
            let initial = egui::vec2(1380., 900.);
            for _ in 0..5 {
                frame(&mut app, &ctx, &state, initial, vec![]);
            }
            let snapshot = frame(&mut app, &ctx, &state, initial, vec![]);
            let point = control(&snapshot, "project-dialog-options").center();
            for pressed in [true, false] {
                frame(
                    &mut app,
                    &ctx,
                    &state,
                    initial,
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
            for size in [
                initial,
                egui::vec2(850., 560.),
                egui::vec2(650., 480.),
                egui::vec2(520., 720.),
                egui::vec2(420., 720.),
                egui::vec2(1920., 1800.),
            ] {
                for _ in 0..5 {
                    frame(&mut app, &ctx, &state, size, vec![]);
                }
                let snapshot = frame(&mut app, &ctx, &state, size, vec![]);
                let open = control(&snapshot, "project-dialog-open");
                let point = egui::pos2(size.x / 2., open.top() - 60.);
                frame(
                    &mut app,
                    &ctx,
                    &state,
                    size,
                    vec![
                        egui::Event::PointerMoved(point),
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(0., -10000.),
                            modifiers: Default::default(),
                        },
                    ],
                );
                // Let scrolling settle, then keep rendering without input. The
                // regression alternated positions on every frame at 175% scale.
                let mut positions = Vec::new();
                for index in 0..80 {
                    let output = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                            ..Default::default()
                        },
                        |ctx| {
                            app.dialogs(ctx);
                        },
                    );
                    if index < 60 {
                        continue;
                    }
                    let snapshot: serde_json::Value =
                        serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
                    let help = output
                        .shapes
                        .iter()
                        .find_map(|shape| {
                            if let egui::Shape::Text(text) = &shape.shape
                                && text.galley.text().starts_with("Add any custom shell setup")
                            {
                                return Some((
                                    text.pos,
                                    text.galley.size(),
                                    text.galley
                                        .rows
                                        .iter()
                                        .map(|row| row.glyphs.len())
                                        .collect::<Vec<_>>(),
                                ));
                            }
                            None
                        })
                        .unwrap_or_else(|| panic!("Help not visible: {theme} {scale} {size:?}"));
                    positions.push((
                        control(&snapshot, "project-dialog-path"),
                        control(&snapshot, "project-dialog-open"),
                        help,
                        ctx.memory(|memory| memory.area_rect(egui::Id::new("dialog"))),
                    ));
                }
                for pair in positions.windows(2) {
                    assert_eq!(
                        pair[0], pair[1],
                        "{theme}, scale {scale}, viewport {size:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn project_validation_and_actions_stay_visible_when_rules_scroll_on_small_windows() {
    for theme in ["phosphor", "studio-neutral"] {
        for scale in [1., 1.5] {
            for (remote, encrypted) in [(false, false), (true, false), (false, true), (true, true)]
            {
                let directory = tempfile::tempdir().unwrap();
                let state = directory.path().join("ui.json");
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
                ctx.style_mut(|style| style.animation_time = 0.);
                ui_probe::install_at(&ctx, state.clone());
                if remote {
                    app.workspace
                        .set_fixture(Some(crate::app::tests::remote_workspace()));
                }
                app.set_dialog(Dialog::Folder);
                app.project_picker.encrypted = encrypted;
                app.project_picker.needs_load = false;
                app.project_picker.loading = false;
                app.project_picker.sandbox.enabled = true;
                app.notice = Some((
                    "An existing project notification must not cover the folder dialog's actions."
                        .repeat(3),
                    true,
                    Instant::now(),
                ));
                app.project_picker.path = "/work/a-long-project-path/selected-project".into();
                app.project_picker
                    .policy_path
                    .clone_from(&app.project_picker.path);
                app.project_picker.entries = (0..50)
                    .map(|index| Entry {
                        path: format!("{}/child-{index}", app.project_picker.path),
                        name: format!("child-{index}"),
                        dir: true,
                    })
                    .collect();
                let initial_size = egui::vec2(1380., 1000.);
                for _ in 0..3 {
                    frame(&mut app, &ctx, &state, initial_size, vec![]);
                }
                let snapshot = frame(&mut app, &ctx, &state, initial_size, vec![]);
                let point = control(&snapshot, "project-dialog-options").center();
                let pointer = |point, pressed| egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                frame(
                    &mut app,
                    &ctx,
                    &state,
                    initial_size,
                    vec![egui::Event::PointerMoved(point), pointer(point, true)],
                );
                frame(
                    &mut app,
                    &ctx,
                    &state,
                    initial_size,
                    vec![pointer(point, false)],
                );
                let snapshot = frame(&mut app, &ctx, &state, initial_size, vec![]);
                control(&snapshot, "project-dialog-options-open");
                app.project_picker.sandbox.read_only = vec!["relative/path".into()];
                let point = control(&snapshot, "project-dialog-open").center();
                frame(
                    &mut app,
                    &ctx,
                    &state,
                    initial_size,
                    vec![egui::Event::PointerMoved(point), pointer(point, true)],
                );
                frame(
                    &mut app,
                    &ctx,
                    &state,
                    initial_size,
                    vec![pointer(point, false)],
                );
                assert!(app.dialog == Dialog::Folder && app.project_picker.error.is_some());
                for size in [
                    egui::vec2(1380., 900.),
                    egui::vec2(850., 560.),
                    egui::vec2(650., 480.),
                ] {
                    for _ in 0..3 {
                        frame(&mut app, &ctx, &state, size, vec![]);
                    }
                    let snapshot = frame(&mut app, &ctx, &state, size, vec![]);
                    let open = control(&snapshot, "project-dialog-open");
                    let cancel = control(&snapshot, "project-dialog-cancel");
                    let path = control(&snapshot, "project-dialog-path");
                    let error = control(&snapshot, "project-dialog-error");
                    let viewport = ctx.content_rect().shrink(8.);
                    for rect in [open, cancel, path, error] {
                        assert!(
                            viewport.contains_rect(rect),
                            "{theme}, scale {scale}, remote {remote}, {size:?}: {rect:?} outside {viewport:?}"
                        );
                    }
                    assert!(cancel.right() < open.left());
                    assert!((open.center().y - cancel.center().y).abs() <= 1.);
                    assert!(path.bottom() < open.top());
                    assert!(path.bottom() <= error.top() && error.bottom() < open.top());
                    assert_eq!(
                        ctx.layer_id_at(open.center()).unwrap().order,
                        egui::Order::Foreground,
                        "A background notice covers Open project"
                    );
                    assert_eq!(
                        ctx.layer_id_at(cancel.center()).unwrap().order,
                        egui::Order::Foreground,
                        "A background notice covers Cancel"
                    );
                    assert_eq!(
                        app.project_picker.path,
                        "/work/a-long-project-path/selected-project"
                    );
                    assert_eq!(app.project_picker.remote, remote);
                    assert!(app.pending.is_none() && !app.workspace.preparing());
                }
                let size = egui::vec2(650., 480.);
                let snapshot = frame(&mut app, &ctx, &state, size, vec![]);
                let point = control(&snapshot, "project-dialog-cancel").center();
                frame(
                    &mut app,
                    &ctx,
                    &state,
                    size,
                    vec![egui::Event::PointerMoved(point), pointer(point, true)],
                );
                frame(&mut app, &ctx, &state, size, vec![pointer(point, false)]);
                assert!(app.dialog == Dialog::None);
                assert!(app.pending.is_none() && !app.workspace.preparing());
                assert!(app.notice.is_some(), "Browsing must retain the notice");
            }
        }
    }
}

#[test]
fn themed_folder_lists_reveal_the_last_row_without_clipping_its_label() {
    for theme in ["phosphor", "studio-neutral", "studio"] {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _app = EditorApp::new(
            &cc,
            Startup {
                theme: Some(theme.into()),
                ..Default::default()
            },
        );
        let entries: Vec<_> = (0..50)
            .map(|index| Entry {
                path: format!("/project/child-{index}"),
                name: format!("child-{index}"),
                dir: true,
            })
            .collect();
        let mut list = navigation::List::default();
        let mut output = egui::FullOutput::default();
        for _ in 0..4 {
            output = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(300., 120.),
                        Layout::top_down(Align::Min),
                        |ui| {
                            file_browser::rows(
                                ui,
                                "folders",
                                &entries,
                                false,
                                &mut list,
                                "fixture",
                                (0, false),
                                Some("/project/child-49"),
                                true,
                            );
                        },
                    );
                });
            });
        }
        let (bounds, clip) = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().ends_with("child-49") => Some((
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                    shape.clip_rect,
                )),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{theme}: the final folder was not rendered"));
        assert!(
            clip.contains_rect(bounds),
            "{theme}: {bounds:?} outside {clip:?}"
        );
    }
}

#[test]
fn closing_discovery_invalidates_replies_and_retains_the_inherited_access_draft() {
    let options = sandbox::Options {
        enabled: true,
        backend: sandbox::Backend::Landlock,
        project_read_only: true,
        ..Default::default()
    };
    let mut picker = State::default();
    picker.open(
        true,
        "/candidate".into(),
        "/candidate".into(),
        options.clone(),
    );
    let request = picker.begin("/candidate".into());
    assert!(picker.matches(request.token, &request.path));
    picker.reset();
    assert!(!picker.matches(request.token, &request.path));
    assert!(!picker.loading && !picker.needs_load && !picker.remote);
    assert_eq!(picker.sandbox, options);
    picker.open(false, "/next".into(), "/next".into(), Default::default());
    assert_eq!(picker.sandbox, sandbox::Options::default());
    assert!(!picker.matches(request.token, &request.path));
}

#[test]
fn mount_browser_defaults_to_storage_parent_and_keeps_an_explicit_destination() {
    for (storage, parent) in [
        ("/projects/encrypted", "/projects"),
        ("/projects/日本 encrypted/", "/projects"),
        ("/encrypted", "/"),
        ("/", "/"),
    ] {
        for remote in [false, true] {
            let mut picker = State::default();
            picker.open(remote, storage.into(), storage.into(), Default::default());
            picker.choose_mount("");
            assert_eq!(picker.path, parent);
            assert_eq!(picker.remote, remote);
            assert!(picker.finish_mount_choice());
            assert_eq!(picker.path, storage);
            picker.choose_mount("/chosen/mount");
            assert_eq!(picker.path, "/chosen/mount");
        }
    }
}

#[test]
fn mount_browsing_preserves_the_storage_policy_and_rejects_replies_after_returning() {
    let mut picker = State::default();
    let options = sandbox::Options {
        enabled: true,
        project_read_only: true,
        ..Default::default()
    };
    picker.open(true, "/cipher".into(), "/cipher".into(), options.clone());
    picker.encrypted = true;
    let storage_request = picker.begin("/cipher".into());
    picker.choose_mount("/custom");
    assert!(!picker.matches(storage_request.token, &storage_request.path));
    assert!(picker.remote && picker.encrypted);
    let mount_request = picker.begin("/custom".into());
    picker.loaded(
        Response {
            path: "/custom".into(),
            ..Default::default()
        },
        &options,
        Some(Default::default()),
    );
    assert_eq!(picker.sandbox, options);
    assert_eq!(picker.policy_path, "/cipher");
    assert!(picker.finish_mount_choice());
    assert!(!picker.matches(mount_request.token, &mount_request.path));
    assert_eq!(picker.path, "/cipher");
    assert_eq!(picker.sandbox, options);
    assert!(picker.needs_load && !picker.loading);
    assert!(!picker.finish_mount_choice());
}

#[test]
fn mount_folder_selection_keeps_actions_visible_on_compact_and_scaled_windows() {
    for (size, scale) in [(egui::vec2(850., 560.), 1.), (egui::vec2(640., 360.), 1.5)] {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("ui.json");
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        ctx.set_zoom_factor(scale);
        ui_probe::install_at(&ctx, state.clone());
        app.encrypted_dialog_at("/cipher".into());
        app.project_picker.choose_mount("/custom");
        app.project_picker.needs_load = false;
        for _ in 0..4 {
            frame(&mut app, &ctx, &state, size, vec![]);
        }
        let snapshot = frame(&mut app, &ctx, &state, size, vec![]);
        let select = control(&snapshot, "vault-mount-select");
        let cancel = control(&snapshot, "vault-mount-cancel");
        for rect in [select, cancel, control(&snapshot, "project-dialog-path")] {
            assert!(
                ctx.content_rect().contains_rect(rect),
                "{size}/{scale}: {snapshot}"
            );
        }
        assert!(!select.intersects(cancel));
        assert!(!app.vaults.opening().busy());
    }
}
