//! Notebook editing, layout and kernel lifecycle regressions.

use super::*;

#[test]
fn duplicate_parse_replies_cannot_stop_a_newer_kernel() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let python = root.path().join("python-stub");
    std::fs::write(&python, "#!/bin/sh\nwhile IFS= read -r line; do :; done\n").unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    let helper = std::env::var_os("RODE_TEST_SESSION_HELPER")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("rode-sessiond")
        });
    let plan =
        sandbox::prepare_with_helper(root.path().to_str().unwrap(), &Default::default(), &helper)
            .unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    app.toggle_notebook_source(&ctx);
    let id = app.documents[0].id;
    let version = app.documents[0].version();
    let (request, text) = app.documents[0].begin_notebook_parse().unwrap();
    assert!(
        app.documents[0].begin_notebook_parse().is_none(),
        "Repeated clicks must share the pending parse"
    );
    app.notebook_parsed(id, request, Ok(Notebook::parse(&text).unwrap()), &ctx);
    assert_eq!(app.documents[0].version(), version);
    let kernel = Kernel::start(
        plan,
        None,
        python.to_string_lossy().into(),
        "python3".into(),
        Arc::new(|| {}),
    )
    .unwrap();
    app.documents[0]
        .notebook_mut()
        .unwrap()
        .session
        .set_kernel_fixture(kernel);

    app.notebook_parsed(id, request, Ok(Notebook::parse(&text).unwrap()), &ctx);

    assert!(
        app.documents[0]
            .notebook()
            .unwrap()
            .session
            .kernel()
            .is_some(),
        "A duplicate reply stopped a newer kernel"
    );
}

#[test]
fn cancelled_parse_replies_cannot_consume_a_newer_request() {
    for reason in ["edit", "context", "replacement", "disable", "source_again"] {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.new_notebook();
        app.toggle_notebook_source(&ctx);
        let id = app.documents[0].id;
        let (old, text) = app.documents[0].begin_notebook_parse().unwrap();
        match reason {
            "edit" => app.documents[0].set_source(format!("{text} ")),
            "context" => app.documents[0].invalidate_context(true),
            "disable" => app
                .documents
                .disable_feature(crate::extensions::Feature::Notebooks.id()),
            _ => {
                if reason == "source_again" {
                    app.notebook_parsed(id, old, Ok(Notebook::parse(&text).unwrap()), &ctx);
                } else {
                    app.documents[0].install_notebook(
                        Notebook::parse(&text).unwrap(),
                        &app.markdown_images,
                        &app.notebook_shutdowns,
                        Replacement::Reloaded,
                    );
                }
                app.toggle_notebook_source(&ctx);
            }
        }
        let (current, text) = app.documents[0].begin_notebook_parse().unwrap();
        assert_ne!(old, current);
        app.notebook_parsed(id, old, Err("Obsolete error".into()), &ctx);
        assert!(
            app.documents[0].notebook().unwrap().source_mode(),
            "{reason}"
        );
        assert!(
            app.documents[0].begin_notebook_parse().is_none(),
            "Old reply consumed the newer request: {reason}"
        );
        app.notebook_parsed(id, current, Ok(Notebook::parse(&text).unwrap()), &ctx);
        assert!(
            !app.documents[0].notebook().unwrap().source_mode(),
            "{reason}"
        );
    }
}

#[test]
fn parse_results_wait_for_native_input_before_replacing_source() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    app.toggle_notebook_source(&ctx);
    let id = app.documents[0].id;
    let (request, text) = app.documents[0].begin_notebook_parse().unwrap();
    app.begin_editor_frame();
    app.submit_editor_operation(
        editor_operations::Operation::NotebookParsed {
            document: id,
            request,
            result: Box::new(Ok(Notebook::parse(&text).unwrap())),
        },
        &ctx,
    );
    assert!(app.documents[0].notebook().unwrap().source_mode());
    // The source widget commits an edit from this frame after the worker reply arrived.
    app.documents[0].edit_source(|edit| {
        egui::TextBuffer::insert_text(edit, " ", 0);
    });
    app.finish_editor_frame(&ctx);
    assert!(app.documents[0].notebook().unwrap().source_mode());
    assert_eq!(app.documents[0].text, format!(" {text}"));
    assert!(app.documents[0].begin_notebook_parse().is_some());
}

#[test]
fn rollback_retains_execution_choices_and_resets_content_derived_state() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx);
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    let doc = &mut app.documents[0];
    let source = doc.text.clone();
    let version = doc.version();
    let mut view = doc.take_notebook().unwrap();
    let execution = Execution {
        target: None,
        sandboxed: false,
    };
    view.set_execution(execution.clone());
    view.session.kernel_name = "selected-kernel".into();
    view.session.set_persistent(true, true).unwrap();
    let cell = Cell::new("code");
    let uid = cell.uid;
    view.book.cells.push(cell);
    view.render.active = uid;
    view.render.focus = Some(uid);
    view.render.selection = Some((uid, 0, 0));
    let old_sender = view.render.tx.clone();

    // Inject at the serialization-failure boundary without exhausting memory or corrupting files.
    view.rollback(doc, "Synthetic serialization failure".into());

    assert_eq!(doc.text, source);
    assert_eq!(doc.version(), version);
    assert_eq!(view.book.serialize().unwrap(), source);
    assert_eq!(view.render.active, view.book.cells[0].uid);
    assert_eq!(view.render.focus, Some(view.render.active));
    assert!(view.render.selection.is_none());
    assert_eq!(view.render.error, "Synthetic serialization failure");
    assert_eq!(view.session.kernel_name, "selected-kernel");
    assert!(view.session.effective_persistent());
    assert!(view.execution(&sandbox::Plan::default()) == execution);
    assert!(
        old_sender
            .send(PictureResult {
                target: Target::Output {
                    uid,
                    generation: 0,
                    index: 0
                },
                result: Err("obsolete".into()),
            })
            .is_err()
    );
    doc.restore_notebook(view);
}

#[test]
fn malformed_host_reload_keeps_native_notebook_preferences_until_source_is_fixed() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx);
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    let doc = &mut app.documents[0];
    let view = doc.notebook_mut().unwrap();
    let execution = Execution {
        target: Some(crate::slurm::Target {
            id: "42".into(),
            name: "selected-allocation".into(),
            queue: "squeue".into(),
            runner: "srun".into(),
        }),
        sandboxed: false,
    };
    view.set_execution(execution.clone());
    view.session.set_persistent(true, true).unwrap();
    view.session.kernel_name = "selected-kernel".into();
    let repaired = view.book.serialize().unwrap();
    let response = crate::files::Response {
        path: "/project/demo.ipynb".into(),
        text: "{broken JSON".into(),
        revision: "invalid-revision".into(),
        notebook: Some(Err("Invalid notebook JSON".into())),
        ..Default::default()
    };
    doc.reload(response, &app.markdown_images, &app.notebook_shutdowns);
    assert_eq!(doc.text, "{broken JSON");
    assert!(doc.source_visible());
    assert_eq!(
        doc.notebook().unwrap().render.error,
        "Invalid notebook JSON"
    );

    doc.reload(
        crate::files::Response {
            path: "/project/demo.ipynb".into(),
            text: repaired.clone(),
            revision: crate::files::digest(repaired.as_bytes()),
            notebook: Some(Ok(Notebook::parse(&repaired).unwrap())),
            ..Default::default()
        },
        &app.markdown_images,
        &app.notebook_shutdowns,
    );
    let view = doc.notebook().unwrap();
    assert!(!view.source_mode());
    assert!(view.render.error.is_empty());
    assert!(view.execution(&sandbox::Plan::default()) == execution);
    assert_eq!(view.session.kernel_name, "selected-kernel");
    assert!(view.session.effective_persistent());
}

#[test]
fn json_reparsing_preserves_execution_preferences_and_accepts_explicit_kernel_edits() {
    for edit_kernel in [false, true] {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        let project = sandbox::Plan {
            root: "/project".into(),
            active: true,
            requested: true,
            ..Default::default()
        };
        app.workspace.set_fixture(Some(Workspace {
            root: project.root.clone(),
            remote: None,
            connected: true,
            ready: true,
            plan: project.clone(),
            sandbox_options: Default::default(),
        }));
        app.new_notebook();
        let selected = Execution {
            target: Some(crate::slurm::Target {
                id: "42".into(),
                name: "saved-allocation".into(),
                queue: "squeue".into(),
                runner: "srun".into(),
            }),
            sandboxed: false,
        };
        let view = app.documents[0].notebook_mut().unwrap();
        view.set_execution(selected.clone());
        view.session.set_persistent(true, true).unwrap();
        view.session.kernel_name = "python-custom".into();
        view.book.set_kernel("python-custom").unwrap();
        let raw = view.book.serialize().unwrap();
        app.documents[0].set_source(raw);
        app.toggle_notebook_source(&ctx);
        let id = app.documents[0].id;
        let (request, _) = app.documents[0].begin_notebook_parse().unwrap();
        app.notebook_parsed(id, request, Err("Invalid JSON".into()), &ctx);
        assert!(app.documents[0].notebook().unwrap().source_mode());
        let mut book = Notebook::parse(&app.documents[0].text).unwrap();
        if edit_kernel {
            book.set_kernel("python-other").unwrap();
        }
        app.documents[0].set_source(book.serialize().unwrap());
        let (request, _) = app.documents[0].begin_notebook_parse().unwrap();
        app.notebook_parsed(id, request, Ok(book), &ctx);
        let view = app.documents[0].notebook().unwrap();
        assert!(!view.render.source_mode);
        assert!(view.execution(&project) == selected);
        assert!(view.session.effective_persistent());
        assert_eq!(
            view.session.kernel_name,
            if edit_kernel {
                "python-other"
            } else {
                "python-custom"
            }
        );
    }
}

#[test]
fn kernel_mode_defaults_to_actual_project_policy_and_explicit_sandbox_never_falls_back() {
    let mut view = View::new(
        Notebook::default(),
        Arc::new(markdown::Images::default()),
        Shutdowns::default(),
    );
    let mut project = sandbox::Plan {
        root: "/project".into(),
        active: true,
        requested: true,
        project_read_only: true,
        host_context: Some("sandbox-context".into()),
        prefix: vec!["sandbox-launcher".into(), "--".into()],
        ..Default::default()
    };
    assert!(view.session.execution_plan(&project).unwrap().active);
    view.set_execution(Execution {
        target: None,
        sandboxed: false,
    });
    let outside = view.session.execution_plan(&project).unwrap();
    assert!(!outside.active && !outside.project_read_only);
    assert!(outside.prefix.is_empty() && outside.host_context.is_none());
    assert_eq!(outside.root, project.root);
    assert!(project.active && project.project_read_only);
    view.set_execution(Execution {
        target: None,
        sandboxed: true,
    });
    assert_eq!(
        view.session.execution_plan(&project).unwrap().prefix,
        project.prefix
    );
    project.active = false;
    assert!(
        view.session
            .execution_plan(&project)
            .unwrap_err()
            .to_string()
            .contains("Enable the project sandbox")
    );
    view.session.sandboxed = None;
    assert!(!view.session.execution_plan(&project).unwrap().active);
}

#[test]
fn next_cell_focus_survives_old_output_shrinking_before_it_is_rendered() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    let document = app.documents[0].id;
    let view = app.documents[0].notebook_mut().unwrap();
    let first = view.render.active;
    view.book
        .apply_output(
            first,
            0,
            Some(serde_json::json!({
                "output_type":"stream", "name":"stdout", "text":"Old output\n".repeat(1000)
            })),
            None,
            false,
        )
        .unwrap();
    view.book.cells.extend((0..20).map(|_| Cell::new("code")));
    let target = view.book.cells[1].uid;
    let frame = |app: &mut EditorApp| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800., 600.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.notebook_ui(ui, ctx));
            },
        )
    };
    frame(&mut app);
    frame(&mut app);
    let view = app.documents[0].notebook_mut().unwrap();
    assert!(view.render.cells[&first].height > 5000.);
    view.focus_next_cell();
    view.book.cells[0].clear_outputs();
    for _ in 0..4 {
        frame(&mut app);
    }
    let view = app.documents[0].notebook().unwrap();
    assert_eq!(view.render.active, target);
    assert_eq!(view.render.focus, None);
    assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new((
        "notebook-source",
        document,
        target
    )))));
}

#[test]
fn rejected_source_edit_with_shift_enter_keeps_source_and_focus_in_place() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    let view = app.documents[0].notebook_mut().unwrap();
    view.book.cells[0].change_kind("raw");
    view.book.cells[0].set_source("keep this source".into());
    view.book.cells.push(Cell::new("code"));
    let first = view.render.active;
    let before = view.book.serialize().unwrap();
    let frame = |app: &mut EditorApp, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800., 600.),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.notebook_ui(ui, ctx));
            },
        )
    };
    frame(&mut app, vec![]);
    frame(
        &mut app,
        vec![
            egui::Event::Paste("🦀".repeat(notebook::MAX_SOURCE / 4 + 1)),
            egui::Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            },
        ],
    );
    let view = app.documents[0].notebook().unwrap();
    assert_eq!(view.render.active, first);
    assert_eq!(view.book.serialize().unwrap(), before);
    assert_eq!(view.render.error, "Cell source exceeds 256 KiB.");
    assert!(view.session.kernel().is_none());
}

#[test]
fn shift_enter_renders_and_focuses_the_next_cell_even_beyond_the_viewport() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    let view = app.documents[0].notebook_mut().unwrap();
    view.book.cells[0].change_kind("markdown");
    view.book.cells[0].set_source("# First section".into());
    let first = view.book.cells[0].uid;
    view.render.cells.entry(first).or_default().previewing = false;
    let mut raw = Cell::new("raw");
    raw.set_source("Raw line\n".repeat(100));
    let middle = raw.uid;
    let mut last = Cell::new("markdown");
    last.set_source("# Last section".into());
    let final_uid = last.uid;
    view.book.cells.extend([raw, last]);
    let before = view.book.serialize().unwrap();
    let frame = |app: &mut EditorApp, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800., 600.),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.notebook_ui(ui, ctx));
            },
        )
    };
    let enter = |modifiers| {
        vec![egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]
    };
    let document = app.documents[0].id;
    frame(&mut app, vec![]);
    frame(&mut app, vec![]);
    for expected in [middle, final_uid] {
        frame(&mut app, enter(egui::Modifiers::SHIFT));
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        let view = app.documents[0].notebook().unwrap();
        assert_eq!(view.render.active, expected);
        assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new((
            "notebook-source",
            document,
            expected
        )))));
        assert!(!view.render.cells[&expected].previewing);
    }
    frame(&mut app, enter(egui::Modifiers::SHIFT));
    frame(&mut app, vec![]);
    let view = app.documents[0].notebook().unwrap();
    assert_eq!(view.render.active, final_uid);
    assert!(view.render.cells[&first].previewing && view.render.cells[&final_uid].previewing);
    assert!(
        view.session.kernel().is_none(),
        "Markdown/raw traversal must not start a kernel"
    );
    assert_eq!(view.book.serialize().unwrap(), before);
}

#[test]
fn output_paging_keeps_all_saved_records_and_reveals_the_rest_on_request() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    let view = app.documents[0].notebook_mut().unwrap();
    view.render.focus = None;
    let uid = view.book.cells[0].uid;
    for row in 0..80 {
        view.book
            .apply_output(
                uid,
                0,
                Some(serde_json::json!({
                    "output_type":"display_data", "data":{"text/plain":format!("Output row {row}")}
                })),
                None,
                false,
            )
            .unwrap();
    }
    let before = view.book.serialize().unwrap();
    let frame = |app: &mut EditorApp, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 5000.),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.notebook_ui(ui, ctx));
            },
        )
    };
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    let more = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Show more outputs (16 remaining)" => {
                Some(text)
            }
            _ => None,
        })
        .expect("More outputs must be reachable");
    assert_eq!(
        app.documents[0].notebook().unwrap().render.cells[&uid].output_limit,
        64
    );
    let point = more.pos + more.galley.size() / 2.;
    for pressed in [true, false] {
        frame(
            &mut app,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    let output = frame(&mut app, vec![]);
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.text() == "Output row 79"
    )));
    let view = app.documents[0].notebook().unwrap();
    assert_eq!(view.render.cells[&uid].output_limit, 128);
    assert_eq!(view.book.serialize().unwrap(), before);
}

#[test]
fn markdown_previews_are_compact_and_keep_html_source_through_editing() {
    for theme in ["atelier-dark", "atelier-light"] {
        for width in [650., 1280.] {
            for scale in [1., 1.25, 2.] {
                let ctx = egui::Context::default();
                let cc = eframe::CreationContext::_new_kittest(ctx.clone());
                let mut app = EditorApp::new(
                    &cc,
                    Startup {
                        theme: Some(theme.into()),
                        ..Default::default()
                    },
                );
                ctx.set_pixels_per_point(scale);
                app.new_notebook();
                let view = app.documents[0].notebook_mut().unwrap();
                let source = "## A section\n\n<p>A short <strong>HTML paragraph</strong>.</p>";
                view.book.cells[0].change_kind("markdown");
                view.book.cells[0].set_source(source.into());
                view.render.focus = None;
                let uid = view.book.cells[0].uid;
                let mut next = Cell::new("code");
                next.set_source("answer = 42".into());
                view.book.cells.push(next);
                let original = view.book.serialize().unwrap();
                let frame = |app: &mut EditorApp, events| {
                    ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 800.),
                            )),
                            events,
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| {
                                app.notebook_ui(ui, ctx);
                            });
                        },
                    )
                };
                frame(&mut app, vec![]);
                let output = frame(&mut app, vec![]);
                let view = app.documents[0].notebook().unwrap();
                assert!(
                    view.render.cells[&uid].height < 125.,
                    "{theme}/{width}/{scale}: {}",
                    view.render.cells[&uid].height
                );
                assert_eq!(view.book.cells[0].source, source);
                assert_eq!(view.book.serialize().unwrap(), original);
                let text: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) => Some(text),
                        _ => None,
                    })
                    .collect();
                assert!(
                    text.iter()
                        .any(|text| text.galley.text() == "HTML paragraph")
                );
                assert!(
                    !text
                        .iter()
                        .any(|text| text.galley.text().contains("<strong>"))
                );
                let edit = text
                    .iter()
                    .find(|text| text.galley.text() == "Edit")
                    .unwrap();
                assert!(!text.iter().any(|text| text.galley.text() == "Cell…"));
                let edit_rect = egui::Rect::from_min_size(edit.pos, edit.galley.size());
                assert!(
                    output.shapes.iter().any(|shape| matches!(&shape.shape,
                        egui::Shape::Rect(rect) if rect.rect.contains_rect(edit_rect)
                            && rect.rect.width() < 100. && rect.rect.height() < 35.
                            && rect.fill != egui::Color32::TRANSPARENT
                    )),
                    "Edit must have a visible button background: {theme}/{width}/{scale}"
                );
                let point = edit.pos + edit.galley.size() / 2.;
                frame(
                    &mut app,
                    vec![
                        egui::Event::PointerMoved(point),
                        egui::Event::PointerButton {
                            pos: point,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
                frame(
                    &mut app,
                    vec![egui::Event::PointerButton {
                        pos: point,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
                let editing = frame(&mut app, vec![]);
                for label in ["markdown", "Preview", "Up", "Down", "Delete"] {
                    assert!(
                        editing.shapes.iter().any(|shape| matches!(&shape.shape,
                            egui::Shape::Text(text) if text.galley.text() == label
                        )),
                        "Missing editing control {label}: {theme}/{width}/{scale}"
                    );
                }
                let view = app.documents[0].notebook().unwrap();
                assert!(!view.render.cells[&uid].previewing);
                assert_eq!(view.book.cells[0].source, source);
                assert_eq!(view.book.serialize().unwrap(), original);
            }
        }
    }
}

#[test]
fn cell_sources_expand_to_fit_and_wheel_scrolls_the_notebook() {
    let multiline = (0..80)
        .map(|line| format!("# Source line {line}\n"))
        .collect::<String>();
    let wrapped = "A long source line should wrap inside the cell. ".repeat(100);
    for (kind, source) in [
        ("code", &multiline),
        ("markdown", &wrapped),
        ("raw", &multiline),
    ] {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.new_notebook();
        let view = app.documents[0].notebook_mut().unwrap();
        let cell = &mut view.book.cells[0];
        cell.change_kind(kind);
        cell.set_source(source.clone());
        let uid = cell.uid;
        view.render.cells.entry(uid).or_default().previewing = false;
        view.render.focus = None;
        let mut next = Cell::new("code");
        next.set_source("next_cell = True".into());
        view.book.cells.push(next);

        let frame = |app: &mut EditorApp, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800., 700.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        app.notebook_ui(ui, ctx);
                    });
                },
            )
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let source_text = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == source => Some(text),
                _ => None,
            })
            .expect("cell source was rendered");
        assert!(source_text.galley.size().y > 320.);
        let height = app.documents[0].notebook().unwrap().render.cells[&uid].height;
        assert!(
            height >= source_text.galley.size().y,
            "{kind} cell clips its source: cell={height}, text={}",
            source_text.galley.size().y
        );
        let has_header = |output: &egui::FullOutput| {
            output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Cell 1"))
        };
        assert!(has_header(&output));
        let point = source_text.pos + egui::vec2(20., 40.);
        frame(
            &mut app,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., -400.),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let mut output = frame(&mut app, vec![]);
        for _ in 0..12 {
            output = frame(&mut app, vec![]);
        }
        assert!(
            !has_header(&output),
            "Scrolling over {kind} source left the cell header fixed"
        );
        assert_eq!(
            app.documents[0].notebook().unwrap().book.cells[0].source,
            *source
        );

        let view = app.documents[0].notebook_mut().unwrap();
        view.book.cells[0].set_source("short source".into());
        view.render.reveal = true;
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        assert!(
            app.documents[0].notebook().unwrap().render.cells[&uid].height < 320.,
            "Shortened {kind} cell did not shrink"
        );
    }
}

#[test]
fn python_notebooks_default_to_the_environment_without_rewriting_saved_metadata() {
    for (language, saved, expected) in [
        ("python", "old-venv", "python3"),
        ("julia", "julia-1.12", "julia-1.12"),
    ] {
        let mut book = Notebook::default();
        book.set_kernel(saved).unwrap();
        book.data["metadata"]["language_info"] = serde_json::json!({"name": language});
        let original = book.serialize().unwrap();
        let view = View::new(
            book,
            Arc::new(markdown::Images::default()),
            Shutdowns::default(),
        );
        assert_eq!(view.session.kernel_name, expected);
        assert_eq!(view.book.serialize().unwrap(), original);
        assert!(view.session.kernel().is_none());
    }
}
#[test]
fn a_disconnected_notebook_cannot_start_a_local_kernel_or_read_external_images() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    app.documents[0].fixture_content().path = Some("/remote/work.ipynb".into());
    let first = app.documents[0].notebook().unwrap().render.active;
    app.documents[0]
        .notebook_mut()
        .unwrap()
        .book
        .cells
        .push(Cell::new("code"));
    app.workspace
        .set_fixture(Some(crate::app::tests::remote_workspace()));
    app.detach_ssh(documents::Retention::Keep, &ctx);
    app.execute_command(Command::NotebookRun, &ctx);
    assert!(
        app.documents[0]
            .notebook()
            .unwrap()
            .session
            .kernel()
            .is_none()
    );
    assert_eq!(
        app.documents[0].notebook().unwrap().render.active,
        first,
        "Rejected execution must not advance"
    );
    assert!(
        app.notice
            .as_ref()
            .unwrap()
            .0
            .contains("disconnected notebook")
    );
    let view = app.documents[0].notebook().unwrap();
    app.notebook_picture_jobs(
        view,
        vec![PictureJob {
            target: Target::Markdown {
                uid: 1,
                token: 1,
                uri: "outside.png".into(),
            },
            encoded: None,
            path: "/remote/outside.png".into(),
            cancel: Arc::new(AtomicBool::new(false)),
        }],
        &ctx,
    );
    let result = view.render.rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        result
            .result
            .err()
            .unwrap()
            .contains("Reconnect or Save As")
    );
}

#[test]
fn clearing_outputs_forgets_display_targets_only_for_that_cell() {
    let mut view = View::new(
        Notebook::default(),
        Arc::new(markdown::Images::default()),
        Shutdowns::default(),
    );
    let uid = view.book.cells[0].uid;
    view.render
        .display_ids
        .insert("clear".into(), vec![(uid, 0, 0)]);
    view.render
        .display_ids
        .insert("other".into(), vec![(uid + 100, 0, 0)]);
    view.drop_displays(uid);
    assert!(!view.render.display_ids.contains_key("clear"));
    assert!(view.render.display_ids.contains_key("other"));
}
#[test]
fn kernel_startup_failure_preserves_saved_outputs_and_a_clean_buffer() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join(".venv/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let python = bin.join("python");
    std::fs::write(&python,"#!/bin/sh\nprintf '%s\\n' '{\"kind\":\"error\",\"message\":\"missing optional packages\"}'\n").unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    let book = Notebook::parse(include_str!("../../../tests/fixtures/notebook.ipynb")).unwrap();
    let text = book.serialize().unwrap();
    app.documents[0].fixture_content().text = text.clone();
    app.documents[0].fixture_content().saved_text = text.clone();
    app.documents[0].set_dirty_fixture(false);
    app.documents[0].set_notebook_fixture(View::new(
        book,
        app.markdown_images.clone(),
        app.notebook_shutdowns.clone(),
    ));
    app.workspace.set_fixture(Some(Workspace {
        root: root.path().to_string_lossy().into(),
        remote: None,
        ready: true,
        connected: true,
        plan: sandbox::prepare_with_helper(
            root.path().to_str().unwrap(),
            &Default::default(),
            &std::env::var_os("RODE_TEST_SESSION_HELPER")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::current_exe()
                        .unwrap()
                        .parent()
                        .unwrap()
                        .parent()
                        .unwrap()
                        .join("rode-sessiond")
                }),
        )
        .unwrap(),
        sandbox_options: Default::default(),
    }));
    app.run_notebook(true, &ctx);
    let start = Instant::now();
    while app.documents[0].notebook().unwrap().render.error.is_empty() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
        app.poll_notebooks(&ctx);
    }
    assert_eq!(app.documents[0].text, text);
    assert!(!app.documents[0].dirty());
    assert_eq!(
        app.documents[0].notebook().unwrap().book.cells[2].outputs()[0]["text"],
        json!(["42\n"])
    );
}
#[test]
fn missing_slurm_target_preserves_outputs_and_never_starts_a_host_kernel() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let queue = root.path().join("queue");
    std::fs::write(&queue, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&queue, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    let book = Notebook::parse(include_str!("../../../tests/fixtures/notebook.ipynb")).unwrap();
    let text = book.serialize().unwrap();
    app.documents[0].fixture_content().text = text.clone();
    app.documents[0].fixture_content().saved_text = text.clone();
    let mut view = View::new(
        book,
        app.markdown_images.clone(),
        app.notebook_shutdowns.clone(),
    );
    app.documents[0].set_dirty_fixture(false);
    let target = crate::slurm::Target {
        id: "4242".into(),
        name: "expired".into(),
        queue: queue.to_string_lossy().into(),
        runner: "/bin/false".into(),
    };
    view.set_execution(Execution {
        target: Some(target.clone()),
        sandboxed: false,
    });
    app.documents[0].set_notebook_fixture(view);
    app.workspace.set_fixture(Some(Workspace {
        root: root.path().to_string_lossy().into(),
        remote: None,
        ready: true,
        connected: true,
        plan: sandbox::prepare_with_helper(
            root.path().to_str().unwrap(),
            &Default::default(),
            &std::env::var_os("RODE_TEST_SESSION_HELPER")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::current_exe()
                        .unwrap()
                        .parent()
                        .unwrap()
                        .parent()
                        .unwrap()
                        .join("rode-sessiond")
                }),
        )
        .unwrap(),
        sandbox_options: Default::default(),
    }));
    app.run_notebook(true, &ctx);
    let start = Instant::now();
    while app.documents[0].notebook().unwrap().render.error.is_empty() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
        app.poll_notebooks(&ctx);
    }
    let view = app.documents[0].notebook_mut().unwrap();
    assert!(view.session.kernel().is_none());
    assert_eq!(view.session.execution_target, Some(target));
    assert!(
        view.render.error.contains("no longer your running job"),
        "{}",
        view.render.error
    );
    view.set_execution(Execution {
        target: None,
        sandboxed: false,
    });
    assert!(view.render.error.is_empty());
    assert!(!view.uses_slurm());
    assert_eq!(app.documents[0].text, text);
    assert!(!app.documents[0].dirty());
}

#[test]
fn enter_in_notebook_find_reveals_and_selects_a_matching_cell() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    let book = Notebook::parse(include_str!("../../../tests/fixtures/notebook.ipynb")).unwrap();
    let expected = book.cells[1].uid;
    app.documents[0].fixture_content().text = book.serialize().unwrap();
    app.documents[0].set_notebook_fixture(View::new(
        book,
        app.markdown_images.clone(),
        app.notebook_shutdowns.clone(),
    ));
    app.editor.show_find = true;
    app.editor.find = "counter = 40".into();
    app.editor.find_focus = true;
    let frame = |app: &mut EditorApp, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                app.editor(ctx);
            },
        )
    };
    frame(&mut app, vec![]);
    frame(
        &mut app,
        vec![egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }],
    );
    assert_eq!(app.documents[0].notebook().unwrap().render.active, expected);
}

#[test]
fn unchanged_notebook_reload_keeps_view_state_and_source_identity() {
    let mut docs = documents::Documents::default();
    let images = Arc::new(markdown::Images::default());
    let shutdowns = notebook_view::Shutdowns::default();
    let book = crate::notebook::Notebook::default();
    let response = Response {
        path: "book.ipynb".into(),
        text: book.serialize().unwrap(),
        revision: "r1".into(),
        notebook: Some(Ok(book)),
        ..Default::default()
    };
    docs.open(response.clone(), &images, &shutdowns);
    let doc = docs.active_mut().unwrap();
    doc.notebook_mut().unwrap().render.error = "retained view state".into();
    doc.reload(response, &images, &shutdowns);
    assert_eq!(doc.notebook().unwrap().render.error, "retained view state");
    assert_eq!(doc.version(), 0);
}

#[test]
fn toolbar_is_compact_and_expanded_settings_leave_a_separated_cell_viewport() {
    for theme in ["atelier-dark", "atelier-light"] {
        for width in [320., 650., 1100.] {
            for scale in [1., 1.5, 2.] {
                let directory = tempfile::tempdir().unwrap();
                let state_path = directory.path().join("kernel-settings.json");
                let ctx = egui::Context::default();
                ui_probe::install_at(&ctx, state_path.clone());
                let cc = eframe::CreationContext::_new_kittest(ctx.clone());
                let mut app = EditorApp::new(
                    &cc,
                    Startup {
                        theme: Some(theme.into()),
                        ..Default::default()
                    },
                );
                ctx.set_pixels_per_point(scale);
                app.new_notebook();
                let mut view = app.documents[0].take_notebook().unwrap();
                view.session.kernel_name =
                    "Research kernel with a deliberately long display name ".repeat(10);
                let mut closed_height = 0.;
                for expanded in [false, true] {
                    view.render.settings_open = expanded;
                    for _ in 0..3 {
                        let mut body = egui::Rect::NOTHING;
                        let mut top = 0.;
                        let output = ctx.run(
                            egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    egui::vec2(width, 560.),
                                )),
                                ..Default::default()
                            },
                            |ctx| {
                                egui::CentralPanel::default().show(ctx, |ui| {
                                    top = ui.cursor().top();
                                    app.notebook_toolbar(ui, ctx, 0, &mut view);
                                    body = ui.available_rect_before_wrap();
                                });
                            },
                        );
                        assert!(
                            body.height() >= 100.,
                            "{theme}/{width}/{scale}, expanded={expanded}: {body:?}"
                        );
                        if !expanded {
                            closed_height = body.top() - top;
                            assert!(
                                closed_height < if width >= 1100. { 65. } else { 155. },
                                "Header too tall: {theme}/{width}/{scale}: {closed_height}"
                            );
                        } else {
                            assert!(body.top() - top <= closed_height + 260.);
                            if width >= 650. {
                                let state: serde_json::Value =
                                    serde_json::from_slice(&std::fs::read(&state_path).unwrap())
                                        .unwrap();
                                let controls = state["buttons"].as_array().unwrap();
                                let fields: Vec<[f32; 4]> = [
                                    "notebook-target",
                                    "notebook-mode",
                                    "notebook-python",
                                    "notebook-kernel",
                                ]
                                .into_iter()
                                .map(|name| {
                                    let field = controls
                                        .iter()
                                        .find(|field| field["name"] == name)
                                        .unwrap_or_else(|| panic!("Missing {name}: {state}"));
                                    serde_json::from_value(field["rect"].clone()).unwrap()
                                })
                                .collect();
                                for field in &fields {
                                    assert!(
                                        (field[0] - fields[0][0]).abs() < 1.
                                            && (field[2] - fields[0][2]).abs() < 1.,
                                        "Unaligned kernel selectors: {theme}/{width}/{scale}: {fields:?}"
                                    );
                                    assert!(
                                        field[2] - field[0] <= 261.,
                                        "Long selection widened the form: {field:?}"
                                    );
                                }
                                assert!(
                                    fields.windows(2).all(|pair| pair[0][3] <= pair[1][1]),
                                    "Execution fields must follow target, mode, environment, kernel order"
                                );
                            }
                        }
                        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                            egui::Shape::Rect(rect) if rect.fill == app.themes.active().palette.panel
                                && rect.rect.width() >= width - 20. && (rect.rect.top() - top).abs() < 1.
                        )), "Toolbar surface must span the cell viewport");
                        assert!(
                            output.shapes.iter().any(|shape| matches!(&shape.shape,
                                egui::Shape::LineSegment { points, stroke } if stroke.width == 1.5
                                    && points[0].y < body.top() && points[0].y > top
                                    && (points[1].x - points[0].x) >= width - 20.
                            )),
                            "Missing full-width toolbar boundary: {theme}/{width}/{scale}"
                        );
                    }
                }
                assert!(view.session.kernel().is_none());
            }
        }
    }
}
