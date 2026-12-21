//! Scroll position must follow the reader, independently of disposable textures
//! and changing cell measurements. No kernel, image worker or wall-clock delays.
use super::*;

fn app(ctx: &egui::Context) -> EditorApp {
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_notebook();
    let view = app.documents[0].notebook_mut().unwrap();
    view.render.focus = None;
    for index in 0..20 {
        let mut cell = Cell::new("code");
        cell.set_source(format!("# Reading cell {index}"));
        view.book.cells.push(cell);
    }
    app
}

fn frame(app: &mut EditorApp, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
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
                let document = app.documents[0].id;
                let id = ui.make_persistent_id(egui::Id::new(("notebook", document)));
                let wheel = ctx.input(|input| input.smooth_scroll_delta);
                ctx.data_mut(|data| {
                    data.insert_temp(egui::Id::new(("notebook-scroll-test", document)), id);
                    data.insert_temp(egui::Id::new(("notebook-scroll-wheel", document)), wheel);
                });
                app.notebook_ui(ui, ctx);
            });
        },
    )
}

fn scroll(ctx: &egui::Context, document: u64) -> (egui::Id, egui::scroll_area::State) {
    let id = ctx
        .data(|data| data.get_temp::<egui::Id>(egui::Id::new(("notebook-scroll-test", document))))
        .unwrap();
    (
        id,
        egui::scroll_area::State::load(ctx, id).expect("Notebook scroll state"),
    )
}

fn applied_wheel(ctx: &egui::Context, document: u64) -> f32 {
    -ctx.data(|data| {
        data.get_temp::<egui::Vec2>(egui::Id::new(("notebook-scroll-wheel", document)))
    })
    .unwrap()
    .y
}

fn image(app: &mut EditorApp, ctx: &egui::Context) -> u64 {
    let budget = app.image_budget.clone();
    let view = app.documents[0].notebook_mut().unwrap();
    let uid = view.book.cells[0].uid;
    view.book
        .apply_output(
            uid,
            0,
            Some(json!({
                "output_type":"display_data", "data":{"image/png":"held fixture"}, "metadata":{}
            })),
            None,
            false,
        )
        .unwrap();
    let identity = output_image::Identity::new(&view.book.cells[0].outputs()[0], 0);
    let decoded = crate::images::Decoded {
        animation: None,
        pixels: Arc::new(egui::ColorImage::filled([8, 2], egui::Color32::WHITE)),
        original: [2400, 600],
        format: "PNG".into(),
        encoded_bytes: 16,
        lease: Arc::new(budget.reserve(64).unwrap()),
    };
    view.render.pictures.insert(
        (uid, 0),
        CachedPicture {
            identity,
            picture: Picture::Ready(output_image::Image::new(ctx, "scroll plot".into(), decoded)),
        },
    );
    uid
}

fn wheel(point: egui::Pos2, delta: egui::Vec2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(point),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

#[test]
fn find_reveals_matches_inside_tall_cells_without_taking_keyboard_focus() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let document = app.documents[0].id;
    app.documents[0].notebook_mut().unwrap().book.cells[0]
        .set_source(format!("{}needle", "# padding\n".repeat(100)));
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![]);
    }
    let (id, mut state) = scroll(&ctx, document);
    state.offset.y = 0.;
    state.store(&ctx, id);
    app.editor.show_find = true;
    app.editor.find_focus = true;
    app.editor.find = "needle".into();
    let target = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().starts_with("# padding\n") => {
                    let cursor = text
                        .galley
                        .pos_from_cursor(egui::text::CCursor::new(
                            text.galley.text().chars().count(),
                        ))
                        .translate(text.pos.to_vec2());
                    Some((cursor.center(), shape.clip_rect))
                }
                _ => None,
            })
            .expect("Tall cell was not painted")
    };
    let before = frame(&mut app, &ctx, vec![]);
    let (cursor, clip) = target(&before);
    assert!(!clip.contains(cursor), "Fixture match was already visible");
    let field = ctx.memory(|memory| memory.focused()).unwrap();
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let painted = frame(&mut app, &ctx, vec![]);
    let (_, found) = scroll(&ctx, document);
    let (cursor, clip) = target(&painted);
    assert!(clip.contains(cursor), "Long-cell match was not revealed");
    assert_eq!(ctx.memory(|memory| memory.focused()), Some(field));
    frame(&mut app, &ctx, vec![]);
    let (_, settled) = scroll(&ctx, document);
    assert!(
        (settled.offset.y - found.offset.y).abs() < 1.,
        "Search kept resetting the scroll position"
    );
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let returned = frame(&mut app, &ctx, vec![]);
    let (cursor, clip) = target(&returned);
    assert!(!app.editor.show_find);
    assert_ne!(ctx.memory(|memory| memory.focused()), Some(field));
    assert!(
        clip.contains(cursor),
        "Closing search scrolled away from the matched text"
    );
}

#[test]
fn reloading_a_plot_texture_keeps_its_allocated_height() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let uid = image(&mut app, &ctx);
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    let height = app.documents[0].notebook().unwrap().render.cells[&uid].height;
    assert!(height > 300.);
    let view = app.documents[0].notebook_mut().unwrap();
    view.render.pictures.get_mut(&(uid, 0)).unwrap().picture = Picture::Pending;
    assert_eq!(
        app.image_budget.used(),
        0,
        "Layout must not retain decoded pixels"
    );
    frame(&mut app, &ctx, vec![]);
    let pending = app.documents[0].notebook().unwrap().render.cells[&uid].height;
    assert!(
        (height - pending).abs() < 1.,
        "Texture reload collapsed a cell: {height} -> {pending}"
    );
}

#[test]
fn markdown_image_geometry_survives_discarding_its_preview_and_pixels() {
    let ctx = egui::Context::default();
    let budget = Arc::new(crate::images::Budget::default());
    let images = Arc::new(markdown::Images::default());
    ctx.add_texture_loader(images.clone());
    let embedded = HashMap::from([("attachment:plot".into(), "plot".into())]);
    let source = "Before the image\n\n![Plot](attachment:plot)\n\nAfter the image";
    let mut preview = markdown::Preview::new_notebook(images.clone());
    let requests = preview.prepare_embedded(0, "/project/demo.ipynb", source, &embedded);
    assert_eq!(requests.len(), 1);
    preview.complete(
        requests[0].0.clone(),
        Ok(crate::images::Decoded {
            animation: None,
            pixels: Arc::new(egui::ColorImage::filled([200, 200], egui::Color32::WHITE)),
            original: [200, 200],
            format: "PNG".into(),
            encoded_bytes: 16,
            lease: Arc::new(budget.reserve(160_000).unwrap()),
        }),
        &ctx,
    );
    let render = |preview: &mut markdown::Preview| {
        let mut height = 0.;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let top = ui.cursor().top();
                preview.inline_ui(ui, 14., theme::Palette::default());
                height = ui.cursor().top() - top;
            });
        });
        height
    };
    let before = render(&mut preview);
    assert!(before > 200.);
    let dimensions = preview.image_dimensions();
    drop(preview);
    assert_eq!(
        budget.used(),
        0,
        "Remembered image sizes retained decoded pixels"
    );
    let mut preview = markdown::Preview::new_notebook(images);
    preview.prepare_embedded(0, "/project/demo.ipynb", source, &embedded);
    preview.reserve_image_dimensions(&dimensions);
    let pending = render(&mut preview);
    assert!(
        (before - pending).abs() < 1.,
        "Markdown image reload collapsed its layout: {before} -> {pending}"
    );
}

#[test]
fn changed_output_above_the_viewport_preserves_the_reading_position() {
    for wheel_delta in [0., 25.] {
        let ctx = egui::Context::default();
        let mut app = app(&ctx);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        if let Some(focus) = ctx.memory(|memory| memory.focused()) {
            ctx.memory_mut(|memory| memory.surrender_focus(focus));
        }
        let uid = app.documents[0].notebook().unwrap().book.cells[0].uid;
        let before = app.documents[0].notebook().unwrap().render.cells[&uid].height;
        let (id, mut state) = scroll(&ctx, app.documents[0].id);
        state.offset.y = before + 20.;
        state.store(&ctx, id);
        frame(&mut app, &ctx, vec![]);
        let offset = scroll(&ctx, app.documents[0].id).1.offset.y;
        let view = app.documents[0].notebook_mut().unwrap();
        view.book
            .apply_output(
                uid,
                0,
                Some(json!({
                    "output_type":"stream", "name":"stdout", "text":"Late output above the reader\n"
                })),
                None,
                false,
            )
            .unwrap();
        frame(
            &mut app,
            &ctx,
            wheel(egui::pos2(350., 400.), egui::vec2(0., -wheel_delta)),
        );
        let after = app.documents[0].notebook().unwrap().render.cells[&uid].height;
        assert!(after > before);
        let corrected = scroll(&ctx, app.documents[0].id).1.offset.y;
        let wheel_movement = applied_wheel(&ctx, app.documents[0].id);
        assert!(
            (corrected - offset - (after - before) - wheel_movement).abs() < 1.,
            "Growing a preceding cell moved the reader: offset {offset} -> {corrected}, wheel {wheel_delta}, growth {}",
            after - before
        );
        app.documents[0].notebook_mut().unwrap().book.cells[0].clear_outputs();
        frame(&mut app, &ctx, vec![]);
        let wheel_movement = wheel_movement + applied_wheel(&ctx, app.documents[0].id);
        assert!(
            (scroll(&ctx, app.documents[0].id).1.offset.y - offset - wheel_movement).abs() < 1.
        );
    }
}

#[test]
fn vertical_wheel_over_a_wide_plot_scrolls_the_notebook_and_horizontal_wheel_pans() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    image(&mut app, &ctx);
    frame(&mut app, &ctx, vec![]);
    let painted = frame(&mut app, &ctx, vec![]);
    let actual = painted
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "100%" => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
        .unwrap();
    for pressed in [true, false] {
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(actual),
                egui::Event::PointerButton {
                    pos: actual,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    let image = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.brush.is_some() && rect.rect.width() > 2000. => {
                    Some((rect.rect, shape.clip_rect))
                }
                _ => None,
            })
            .unwrap()
    };
    let painted = frame(&mut app, &ctx, vec![]);
    let (rect, clip) = image(&painted);
    let left_edge = rect.left();
    let offset = scroll(&ctx, app.documents[0].id).1.offset.y;
    frame(
        &mut app,
        &ctx,
        wheel(rect.intersect(clip).center(), egui::vec2(-100., 0.)),
    );
    let panned = frame(&mut app, &ctx, vec![]);
    assert!(
        image(&panned).0.left() < rect.left() - 1.,
        "Horizontal panning stopped working"
    );
    assert!(
        (scroll(&ctx, app.documents[0].id).1.offset.y - offset).abs() < 1.,
        "Horizontal panning moved the notebook vertically"
    );
    let (rect, clip) = image(&panned);
    frame(
        &mut app,
        &ctx,
        wheel(rect.intersect(clip).center(), egui::vec2(0., -100.)),
    );
    frame(&mut app, &ctx, vec![]);
    assert!(
        scroll(&ctx, app.documents[0].id).1.offset.y > offset + 1.,
        "The plot consumed the notebook's vertical wheel input"
    );
    // Reach the horizontal boundary while vertical smoothing is still active.
    // Only that observed Y input may move the notebook, including on the next
    // frame when the plot cannot consume the remainder of the X gesture.
    let painted = frame(&mut app, &ctx, vec![]);
    let (rect, clip) = image(&painted);
    let before_edge = scroll(&ctx, app.documents[0].id).1.offset.y;
    frame(
        &mut app,
        &ctx,
        wheel(rect.intersect(clip).center(), egui::vec2(10_000., 0.)),
    );
    let vertical = applied_wheel(&ctx, app.documents[0].id);
    let edge = frame(&mut app, &ctx, vec![]);
    let vertical = vertical + applied_wheel(&ctx, app.documents[0].id);
    assert!(
        (image(&edge).0.left() - left_edge).abs() < 1.,
        "Plot did not reach its left boundary"
    );
    assert!(
        (scroll(&ctx, app.documents[0].id).1.offset.y - before_edge - vertical).abs() < 1.,
        "Horizontal input at the plot boundary moved the notebook vertically"
    );
}
