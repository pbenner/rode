//! Image export uses the shared picker with a fixed, visible filename/action footer.
use super::*;

#[test]
fn image_save_dialog_keeps_fields_and_actions_aligned_at_small_sizes_and_large_scales() {
    let directory = tempfile::tempdir().unwrap();
    for theme in ["atelier-dark", "atelier-light"] {
        for (width, height) in [(640., 500.), (850., 560.), (1380., 900.)] {
            for scale in [0.75, 1., 1.5] {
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
                let path = directory.path().join("layout.json");
                ui_probe::install_at(&ctx, path.clone());
                app.set_dialog(Dialog::NotebookImage(Box::new(ImageExport {
                    document: 42,
                    suggested_path: "A long notebook name with 日本語-cell-1-output-2.png".into(),
                    extension: "png".into(),
                    data: String::new(),
                })));
                app.file_browser.needs_load = false;
                app.file_browser.loaded(files::Response {
                    path: "/project/日本語/long folder name/figures".into(),
                    entries: (0..100)
                        .map(|i| files::Entry {
                            path: format!("/project/image-{i}.png"),
                            name: format!("image-{i}.png"),
                            dir: false,
                        })
                        .collect(),
                    ..Default::default()
                });
                let frame = |app: &mut EditorApp| {
                    ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, height),
                            )),
                            ..Default::default()
                        },
                        |ctx| app.dialogs(ctx),
                    )
                };
                // Allow modal sizing and scrollbar geometry to settle.
                for _ in 0..5 {
                    frame(&mut app);
                }
                let painted = frame(&mut app);
                let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                let bounds = ctx.content_rect();
                let rect = |name: &str| {
                    let button = state["buttons"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|b| b["name"] == name)
                        .unwrap_or_else(|| {
                            panic!("Missing {name}: {theme}/{width}/{height}/{scale}")
                        });
                    let r = button["rect"].as_array().unwrap();
                    let values: Vec<f32> = r.iter().map(|v| v.as_f64().unwrap() as f32).collect();
                    let rect = egui::Rect::from_min_max(
                        egui::pos2(values[0], values[1]),
                        egui::pos2(values[2], values[3]),
                    );
                    assert!(
                        bounds.contains_rect(rect),
                        "Clipped {name}: {theme}/{width}/{height}/{scale}: {rect:?}"
                    );
                    rect
                };
                let up = rect("file-dialog-up");
                let location = rect("file-dialog-location");
                let browse = rect("file-dialog-browse");
                let hidden = rect("file-dialog-hidden");
                let list = rect("file-dialog-list");
                let filename = rect("file-dialog-path");
                let save = rect("file-dialog-submit");
                let cancel = rect("file-dialog-cancel");
                assert!(up.right() <= location.left() && location.right() <= browse.left());
                assert!((up.center().y - location.center().y).abs() < 1.);
                assert!((browse.center().y - location.center().y).abs() < 1.);
                assert!(hidden.bottom() <= location.top());
                assert!(list.bottom() < filename.top() && filename.bottom() < save.top());
                assert!(cancel.right() < save.left());
                assert!((save.center().y - cancel.center().y).abs() < 1.);
                assert!(painted.shapes.iter().any(|shape| matches!(&shape.shape,
                    egui::Shape::Text(text) if text.galley.text() == "Hidden" && text.galley.rows.len() == 1
                )), "Hidden wrapped: {theme}/{width}/{height}/{scale}");
                let visible_text = |painted: &egui::FullOutput, label: &str| {
                    let shape = painted
                        .shapes
                        .iter()
                        .find(|shape| {
                            matches!(&shape.shape,
                                egui::Shape::Text(text) if text.galley.text() == label
                            )
                        })
                        .unwrap_or_else(|| panic!("Missing {label}"));
                    let egui::Shape::Text(text) = &shape.shape else {
                        unreachable!()
                    };
                    let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                    assert!(
                        bounds.contains_rect(rect) && shape.clip_rect.contains_rect(rect),
                        "Clipped text {label}: {theme}/{width}/{height}/{scale}"
                    );
                };
                for label in ["Hidden", "Browse", "File name", "Save", "Cancel"] {
                    visible_text(&painted, label);
                }
                // Listing failures can be long; they may scroll the browser,
                // but the destination and both actions remain outside it.
                app.file_browser.error = Some("A very long directory listing error. ".repeat(100));
                for _ in 0..3 {
                    frame(&mut app);
                }
                let error_frame = frame(&mut app);
                for label in ["File name", "Save", "Cancel"] {
                    visible_text(&error_frame, label);
                }
                let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                for name in [
                    "file-dialog-path",
                    "file-dialog-submit",
                    "file-dialog-cancel",
                ] {
                    assert!(
                        state["buttons"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|b| b["name"] == name),
                        "Error hid {name}"
                    );
                }
            }
        }
    }
}
