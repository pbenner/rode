//! Host allocation management preserves workload policy and compact form layout.
use super::*;

fn app(ctx: &egui::Context, requested: bool, active: bool) -> EditorApp {
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    let mut workspace = crate::app::tests::remote_workspace();
    workspace.remote = None;
    workspace.plan.requested = requested;
    workspace.plan.active = active;
    workspace.plan.prefix = vec!["sandbox-fixture".into(), "--".into()];
    workspace.plan.reason = if requested && !active {
        "Fixture sandbox unavailable".into()
    } else {
        String::new()
    };
    app.workspace.set_fixture(Some(workspace));
    app
}

#[test]
fn opening_allocations_preserves_saved_resources_and_terminal_preferences() {
    for (requested, active) in [(false, false), (true, false), (true, true)] {
        for terminal_mode in [false, true] {
            let ctx = egui::Context::default();
            let mut app = app(&ctx, requested, active);
            app.workbench.save_terminal_sandbox(terminal_mode);
            app.workbench.save_slurm_allocation(slurm::Allocation {
                gpus: 3,
                cpus: 4,
                ..Default::default()
            });
            let project = app.session_plan();
            // Observe opening the form without starting scheduler discovery.
            app.slurm.busy = true;
            app.open_slurm(&ctx);
            assert_eq!(app.slurm.draft.gpus, 3);
            assert_eq!(app.slurm.draft.cpus, 4);
            assert!(!app.slurm.keep);
            assert_eq!(app.workbench.terminal_sandbox(), terminal_mode);
            assert_eq!(
                service::fingerprint(&app.session_plan()),
                service::fingerprint(&project)
            );
            assert_eq!(app.sessions.view_count(), 0);
        }
    }
}

#[test]
fn allocation_creation_controls_require_host_readiness_without_a_sandbox_choice() {
    for width in [430., 900.] {
        for active in [false, true] {
            for busy in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                let path = directory.path().join("allocation.json");
                let ctx = egui::Context::default();
                let mut app = app(&ctx, true, active);
                app.sessions.starting = busy;
                let preferred = app.workbench.terminal_sandbox();
                super::super::super::ui_probe::install_at(&ctx, path.clone());
                let render = |app: &mut EditorApp| {
                    let _ = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 1000.),
                            )),
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| app.slurm_dialog(ui, ctx));
                        },
                    );
                    serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap())
                        .unwrap()
                };
                render(&mut app);
                let snapshot = render(&mut app);
                let controls = snapshot["buttons"].as_array().unwrap();
                for name in ["slurm-cpus", "slurm-gpus"] {
                    assert!(
                        controls
                            .iter()
                            .any(|button| button["name"] == name && button["enabled"] == true),
                        "Missing primary resource control {name}: {snapshot}"
                    );
                }
                let rect = |name| {
                    let [left, top, right, bottom]: [f32; 4] = serde_json::from_value(
                        controls
                            .iter()
                            .find(|button| button["name"] == name)
                            .unwrap()["rect"]
                            .clone(),
                    )
                    .unwrap();
                    egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom))
                };
                let cpus = rect("slurm-cpus");
                let gpus = rect("slurm-gpus");
                assert!(!cpus.intersects(gpus));
                if width > 460. {
                    assert!((cpus.center().y - gpus.center().y).abs() <= 1.);
                    assert!(cpus.right() < gpus.left());
                } else {
                    assert!(cpus.bottom() < gpus.top());
                }
                assert!(!controls.iter().any(|button| {
                    let name = button["name"].as_str().unwrap();
                    name.starts_with("slurm-mode-") || name.starts_with("slurm-execution-mode:")
                }));
                let create = controls
                    .iter()
                    .find(|button| button["name"] == "slurm-create")
                    .unwrap();
                assert_eq!(create["enabled"], !busy);
                app.workspace.as_mut().unwrap().ready = false;
                let snapshot = render(&mut app);
                let create = snapshot["buttons"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|button| button["name"] == "slurm-create")
                    .unwrap();
                assert_eq!(create["enabled"], false);
                assert_eq!(app.workbench.terminal_sandbox(), preferred);
                assert_eq!(app.session_plan().active, active);
                assert_eq!(app.sessions.view_count(), 0);
            }
        }
    }
}

#[test]
fn custom_gres_can_be_cleared_without_hiding_cpu_or_gpu_settings() {
    for width in [430., 900.] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("allocation.json");
        let ctx = egui::Context::default();
        let mut app = app(&ctx, false, false);
        app.slurm.draft.cpus = 4;
        app.slurm.draft.gpus = 3;
        app.slurm.draft.gres = "gpu:a100:2".into();
        super::super::super::ui_probe::install_at(&ctx, path.clone());
        let render = |app: &mut EditorApp, events| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 1000.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.slurm_dialog(ui, ctx));
                },
            );
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap()
        };
        let control = |snapshot: &serde_json::Value, name: &str| {
            snapshot["buttons"]
                .as_array()
                .unwrap()
                .iter()
                .find(|button| button["name"] == name)
                .unwrap_or_else(|| panic!("Missing {name}: {snapshot}"))
                .clone()
        };
        render(&mut app, vec![]);
        let snapshot = render(&mut app, vec![]);
        assert_eq!(control(&snapshot, "slurm-cpus")["enabled"], true);
        assert_eq!(control(&snapshot, "slurm-gpus")["enabled"], false);
        assert_eq!(control(&snapshot, "slurm-gres-override")["enabled"], true);
        let [left, top, right, bottom]: [f32; 4] =
            serde_json::from_value(control(&snapshot, "slurm-use-gpu-total")["rect"].clone())
                .unwrap();
        let point = egui::pos2((left + right) / 2., (top + bottom) / 2.);
        for pressed in [true, false] {
            render(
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
        let snapshot = render(&mut app, vec![]);
        assert!(app.slurm.draft.gres.is_empty());
        assert_eq!(app.slurm.draft.cpus, 4);
        assert_eq!(app.slurm.draft.gpus, 3);
        assert_eq!(control(&snapshot, "slurm-gpus")["enabled"], true);
        assert!(
            !snapshot["buttons"]
                .as_array()
                .unwrap()
                .iter()
                .any(|button| button["name"] == "slurm-gres-override")
        );
    }
}

#[test]
fn allocation_footer_stays_visible_with_expanded_options_errors_and_scaled_windows() {
    fn control(snapshot: &serde_json::Value, name: &str) -> egui::Rect {
        let button = snapshot["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|button| button["name"] == name)
            .unwrap_or_else(|| panic!("Missing {name}: {snapshot}"));
        let [left, top, right, bottom]: [f32; 4] =
            serde_json::from_value(button["rect"].clone()).unwrap();
        egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom))
    }

    for theme in ["carbon", "sumie-light"] {
        for scale in [0.75, 1., 1.5] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("allocation.json");
            let ctx = egui::Context::default();
            let mut app = app(&ctx, true, true);
            app.themes.select(theme, &ctx).unwrap();
            ctx.set_zoom_factor(scale);
            ctx.style_mut(|style| style.animation_time = 0.);
            app.set_dialog(Dialog::Slurm);
            super::super::super::ui_probe::install_at(&ctx, path.clone());
            let render = |app: &mut EditorApp, size, events| {
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                        events,
                        ..Default::default()
                    },
                    |ctx| app.dialogs(ctx),
                );
                let snapshot =
                    serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap())
                        .unwrap();
                (snapshot, output)
            };
            let large = egui::vec2(1380., 1000.);
            for _ in 0..5 {
                render(&mut app, large, vec![]);
            }
            // A short form must keep its actions beside the content instead of
            // centring them in unused viewport space. Text fields share their
            // row's control height even when the interface is zoomed out.
            let (snapshot, output) = render(&mut app, large, vec![]);
            let actions = control(&snapshot, "slurm-create");
            let lifetime = control(&snapshot, "slurm-keep");
            assert!(
                actions.top() - lifetime.bottom() <= 2. * actions.height(),
                "Detached footer at {theme}/{scale}: {lifetime:?}, {actions:?}"
            );
            for value in ["2", "80"] {
                let (field, clip) = crate::app::layout::tests::button_frame(&output, value);
                assert!(clip.contains_rect(field));
                assert!(
                    (field.height() - actions.height()).abs() <= 1.,
                    "Uneven controls at {theme}/{scale}: field {field:?}, action {actions:?}"
                );
            }
            // Open real disclosure controls before resizing, so retained grid
            // widths and long content exercise the same modal as native input.
            for name in ["slurm-advanced"] {
                let (snapshot, _) = render(&mut app, large, vec![]);
                let point = control(&snapshot, name).center();
                for pressed in [true, false] {
                    render(
                        &mut app,
                        large,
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
            }
            app.slurm.error = "Scheduler temporarily unavailable. ".repeat(20);
            app.slurm.form_error = "Invalid allocation setting. ".repeat(20);
            for size in [
                large,
                egui::vec2(850., 560.),
                egui::vec2(650., 480.),
                egui::vec2(480., 640.),
            ] {
                for _ in 0..5 {
                    render(&mut app, size, vec![]);
                }
                let (snapshot, output) = render(&mut app, size, vec![]);
                let viewport = ctx.content_rect().shrink(8.);
                let buttons = ["slurm-create", "slurm-close"].map(|name| control(&snapshot, name));
                for (index, rect) in buttons.iter().enumerate() {
                    assert!(
                        viewport.contains_rect(*rect),
                        "{theme}/{scale}/{size:?}: {rect:?} outside {viewport:?}"
                    );
                    assert!(
                        rect.height()
                            >= app
                                .themes
                                .active()
                                .palette
                                .ui
                                .unwrap_or_default()
                                .control_height
                                - 1.
                    );
                    for other in &buttons[index + 1..] {
                        assert!(
                            !rect.intersects(*other),
                            "Overlapping actions: {rect:?}, {other:?}"
                        );
                    }
                }
                for shape in &output.shapes {
                    if let egui::Shape::Text(text) = &shape.shape
                        && ["Create allocation", "Close"].contains(&text.galley.text())
                    {
                        let bounds = egui::Rect::from_min_size(text.pos, text.galley.size());
                        assert!(
                            shape.clip_rect.contains_rect(bounds),
                            "Clipped action: {} at {theme}/{scale}/{size:?}",
                            text.galley.text()
                        );
                    }
                }
            }
            // Submitting invalid input must reveal feedback even when the
            // expanded form is scrolled away from the validation message.
            app.slurm.error.clear();
            app.slurm.form_error.clear();
            app.slurm.draft.time = "2:99".into();
            let size = egui::vec2(850., 560.);
            for _ in 0..5 {
                render(&mut app, size, vec![]);
            }
            let (snapshot, _) = render(&mut app, size, vec![]);
            let point = control(&snapshot, "slurm-create").center();
            for pressed in [true, false] {
                render(
                    &mut app,
                    size,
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
            for _ in 0..5 {
                render(&mut app, size, vec![]);
            }
            let (_, output) = render(&mut app, size, vec![]);
            assert!(!app.slurm.form_error.is_empty());
            assert!(
                output.shapes.iter().any(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape {
                        text.galley.text() == app.slurm.form_error
                            && shape.clip_rect.contains_rect(egui::Rect::from_min_size(
                                text.pos,
                                text.galley.size(),
                            ))
                    } else {
                        false
                    }
                }),
                "Validation feedback is hidden at {theme}/{scale}: {}",
                app.slurm.form_error
            );
        }
    }
}
