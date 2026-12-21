//! Image-cache lifetime and interaction regressions for immutable notebook outputs.
use super::*;

fn picture_fixture(budget: &Arc<crate::images::Budget>) -> crate::images::Decoded {
    crate::images::Decoded {
        animation: None,
        pixels: Arc::new(egui::ColorImage::filled([2, 2], egui::Color32::WHITE)),
        original: [200, 200],
        format: "PNG".into(),
        encoded_bytes: 16,
        lease: Arc::new(budget.reserve(16).unwrap()),
    }
}

#[test]
fn content_replacement_discards_queued_decodes_and_resets_only_presentation() {
    let budget = Arc::new(crate::images::Budget::default());
    let mut view = View::new(
        Notebook::default(),
        Arc::new(markdown::Images::default()),
        Shutdowns::default(),
    );
    let old_sender = view.render.tx.clone();
    let uid = view.book.cells[0].uid;
    let target = Target::Output {
        uid,
        generation: 0,
        index: 0,
    };
    old_sender
        .send(PictureResult {
            target: target.clone(),
            result: Ok(picture_fixture(&budget)),
        })
        .unwrap();
    view.render.cells.insert(uid, CellUi::default());
    view.render.source_mode = true;
    view.render.settings_open = true;
    view.session.kernel_name = "selected-kernel".into();
    view.session.set_persistent(true, true).unwrap();
    assert_eq!(budget.used(), 16);

    view.replace(Notebook::default(), Replacement::Parsed);

    assert_eq!(
        budget.used(),
        0,
        "Discarded decodes must release their RAM leases"
    );
    assert!(
        old_sender
            .send(PictureResult {
                target,
                result: Err("obsolete".into())
            })
            .is_err()
    );
    assert!(view.render.cells.is_empty() && view.render.pictures.is_empty());
    assert!(!view.source_mode() && !view.render.settings_open);
    assert_eq!(view.render.focus, Some(view.book.cells[0].uid));
    assert_eq!(view.session.kernel_name, "selected-kernel");
    assert!(view.session.effective_persistent());
}

#[test]
fn image_decodes_survive_unrelated_outputs_but_replacements_reject_stale_replies() {
    let ctx = egui::Context::default();
    let budget = Arc::new(crate::images::Budget::default());
    let mut view = View::new(
        Notebook::default(),
        Arc::new(markdown::Images::default()),
        Shutdowns::default(),
    );
    let uid = view.book.cells[0].uid;
    view.book
        .apply_output(
            uid,
            0,
            Some(json!({"output_type":"display_data", "data":{"image/png":"plot"}, "metadata":{}})),
            None,
            false,
        )
        .unwrap();
    let generation = view.book.cells[0].outputs_version;
    let identity = output_image::Identity::new(&view.book.cells[0].outputs()[0], generation);
    view.render
        .cells
        .entry(uid)
        .or_default()
        .image_views
        .insert(0, output_image::Presentation::new(identity.clone()));
    view.render.pictures.insert(
        (uid, 0),
        CachedPicture {
            identity,
            picture: Picture::Pending,
        },
    );
    view.book
        .apply_output(
            uid,
            0,
            Some(json!({"output_type":"stream", "name":"stdout", "text":"More text\n"})),
            None,
            false,
        )
        .unwrap();
    assert_ne!(view.book.cells[0].outputs_version, generation);
    view.prune_pictures(uid);
    view.render
        .tx
        .send(PictureResult {
            target: Target::Output {
                uid,
                generation,
                index: 0,
            },
            result: Ok(picture_fixture(&budget)),
        })
        .unwrap();
    view.pictures(&ctx);
    assert!(
        matches!(view.render.pictures[&(uid, 0)].picture, Picture::Ready(_)),
        "Unrelated text discarded a valid decode"
    );
    // Virtualized cells release textures without releasing the size preference.
    view.render.pictures.clear();
    assert_eq!(budget.used(), 0);
    assert_eq!(
        view.render.cells[&uid].image_views[&0].identity.generation,
        generation
    );
    assert!(view.render.cells[&uid].image_views[&0].matches(&view.book.cells[0].outputs()[0]));
    // A display replacement at the same index gets a fresh image/menu identity.
    view.book.update_display_outputs(&[(uid, 0, 0)], &json!({"output_type":"display_data", "data":{"image/png":"replacement"}, "metadata":{}})).unwrap();
    view.prune_pictures(uid);
    assert!(view.render.cells[&uid].image_views.is_empty());
    let replacement = view.book.cells[0].outputs_version;
    view.render.pictures.insert(
        (uid, 0),
        CachedPicture {
            identity: output_image::Identity::new(&view.book.cells[0].outputs()[0], replacement),
            picture: Picture::Pending,
        },
    );
    view.render
        .tx
        .send(PictureResult {
            target: Target::Output {
                uid,
                generation,
                index: 0,
            },
            result: Ok(picture_fixture(&budget)),
        })
        .unwrap();
    view.pictures(&ctx);
    assert!(matches!(
        view.render.pictures[&(uid, 0)].picture,
        Picture::Pending
    ));
    assert_eq!(budget.used(), 0, "Stale pixels retained their memory lease");
    view.render
        .tx
        .send(PictureResult {
            target: Target::Output {
                uid,
                generation: replacement,
                index: 0,
            },
            result: Ok(picture_fixture(&budget)),
        })
        .unwrap();
    view.pictures(&ctx);
    assert!(matches!(
        view.render.pictures[&(uid, 0)].picture,
        Picture::Ready(_)
    ));
    view.book.cells[0].clear_outputs();
    view.prune_pictures(uid);
    assert!(view.render.pictures.is_empty());
    assert_eq!(budget.used(), 0);
}

#[test]
fn appended_cell_text_keeps_the_plot_texture_and_zoom_input_focus() {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    let decoded = picture_fixture(&app.image_budget);
    let view = app.documents[0].notebook_mut().unwrap();
    let uid = view.render.active;
    view.render.focus = None;
    view.book
        .apply_output(
            uid,
            0,
            Some(json!({"output_type":"display_data", "data":{"image/png":"plot"}, "metadata":{}})),
            None,
            false,
        )
        .unwrap();
    let generation = view.book.cells[0].outputs_version;
    view.render.pictures.insert(
        (uid, 0),
        CachedPicture {
            identity: output_image::Identity::new(&view.book.cells[0].outputs()[0], generation),
            picture: Picture::Ready(output_image::Image::new(&ctx, "plot".into(), decoded)),
        },
    );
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
    let painted = frame(&mut app, vec![]);
    let point = painted
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "100%" => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
        .next_back()
        .unwrap();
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
    let focused = ctx
        .memory(|memory| memory.focused())
        .expect("zoom editor has focus");
    let view = app.documents[0].notebook_mut().unwrap();
    view.book
        .apply_output(
            uid,
            0,
            Some(json!({"output_type":"stream", "name":"stdout", "text":"Streaming progress\n"})),
            None,
            false,
        )
        .unwrap();
    view.prune_pictures(uid);
    frame(&mut app, vec![]);
    frame(&mut app, vec![]);
    assert_eq!(
        ctx.memory(|memory| memory.focused()),
        Some(focused),
        "Appended text replaced the zoom control"
    );
    let view = app.documents[0].notebook().unwrap();
    assert!(
        matches!(view.render.pictures[&(uid, 0)].picture, Picture::Ready(_)),
        "An unchanged plot was redecoded"
    );
    assert_eq!(
        view.render.cells[&uid].image_views[&0].identity.generation,
        generation
    );
}
