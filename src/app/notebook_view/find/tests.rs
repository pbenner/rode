//! Match order is independent of render timing, and UTF-8 ranges remain valid
//! across query changes, edits, insertion and deletion.
use super::*;

fn book() -> Notebook {
    Notebook::parse(&json!({"nbformat":4,"nbformat_minor":5,"metadata":{},"cells":[
        {"cell_type":"code","metadata":{},"source":"π hit then hit","outputs":[],"execution_count":null},
        {"cell_type":"markdown","metadata":{},"source":"other HIT"},
        {"cell_type":"raw","metadata":{},"source":"last hit"}
    ]}).to_string()).unwrap()
}

#[test]
fn next_and_previous_visit_every_occurrence_and_wrap() {
    let book = book();
    let mut state = State::default();
    let mut active = book.cells[0].uid;
    for (direction, expected) in [
        (Direction::Next, (0, 3)),
        (Direction::Next, (0, 12)),
        (Direction::Next, (1, 6)),
        (Direction::Next, (2, 5)),
        (Direction::Next, (0, 3)),
        (Direction::Previous, (2, 5)),
        (Direction::Previous, (1, 6)),
        (Direction::Previous, (0, 12)),
        (Direction::Previous, (0, 3)),
        (Direction::Previous, (2, 5)),
    ] {
        let hit = state.step(&book, active, "hit", false, direction).unwrap();
        assert_eq!(
            (hit.uid, hit.range),
            (book.cells[expected.0].uid, (expected.1, expected.1 + 3))
        );
        active = hit.uid;
    }
}

#[test]
fn changed_queries_edits_and_removed_cells_do_not_reuse_stale_ranges() {
    let mut book = book();
    let mut state = State::default();
    let first = book.cells[0].uid;
    state
        .step(&book, first, "hit", false, Direction::Next)
        .unwrap();
    let previous = state
        .step(&book, first, "HIT", true, Direction::Previous)
        .unwrap();
    assert_eq!(previous.uid, book.cells[1].uid);
    book.cells[1].set_source("HIT".into());
    assert_eq!(
        state
            .step(&book, previous.uid, "HIT", true, Direction::Next)
            .unwrap()
            .range,
        (0, 3)
    );
    book.cells.remove(1);
    assert!(
        state
            .step(&book, previous.uid, "HIT", true, Direction::Next)
            .is_none()
    );
    assert!(
        state
            .step(&book, first, "", false, Direction::Previous)
            .is_none()
    );
    book.cells.clear();
    assert!(
        state
            .step(&book, first, "hit", false, Direction::Next)
            .is_none()
    );
}

#[test]
fn a_single_cell_cycles_in_both_directions_and_respects_the_selected_cell() {
    let mut book = book();
    let mut state = State::default();
    let first = book.cells[0].uid;
    let last = book.cells[2].uid;
    state
        .step(&book, first, "hit", false, Direction::Next)
        .unwrap();
    assert_eq!(
        state
            .step(&book, last, "hit", false, Direction::Previous)
            .unwrap()
            .uid,
        last
    );
    book.cells.truncate(1);
    let a = state
        .step(&book, first, "hit", false, Direction::Previous)
        .unwrap();
    let b = state
        .step(&book, first, "hit", false, Direction::Previous)
        .unwrap();
    let c = state
        .step(&book, first, "hit", false, Direction::Previous)
        .unwrap();
    assert_eq!((a.range, b.range, c.range), ((12, 15), (3, 6), (12, 15)));
}

fn fixture(ctx: &egui::Context) -> EditorApp {
    let mut app = EditorApp::new(
        &eframe::CreationContext::_new_kittest(ctx.clone()),
        Startup::default(),
    );
    app.new_notebook();
    let book = book();
    app.documents[0].fixture_content().text = book.serialize().unwrap();
    app.documents[0].set_notebook_fixture(View::new(
        book,
        app.markdown_images.clone(),
        app.notebook_shutdowns.clone(),
    ));
    app.editor.show_find = false;
    app.editor.find = "hit".into();
    app.editor.find_focus = false;
    for _ in 0..3 {
        frame(&mut app, ctx, vec![]);
    }
    app.editor.show_find = true;
    app.editor.find_focus = true;
    app
}
fn frame(app: &mut EditorApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200., 800.),
            )),
            events,
            ..Default::default()
        },
        |ctx| app.editor(ctx),
    );
}
fn key_events(key: Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
    [true, false]
        .into_iter()
        .map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        })
        .collect()
}
#[test]
fn find_owns_enter_until_escape_and_cell_enter_keeps_editing() {
    let ctx = egui::Context::default();
    let mut app = fixture(&ctx);
    let before = app.documents[0].text.clone();
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![]);
    }
    for (modifiers, range) in [
        (egui::Modifiers::NONE, (3, 6)),
        (egui::Modifiers::NONE, (12, 15)),
        (egui::Modifiers::SHIFT, (3, 6)),
    ] {
        frame(&mut app, &ctx, key_events(Key::Enter, modifiers));
        let view = app.documents[0].notebook().unwrap();
        assert_eq!(view.render.find.current.unwrap().range, range);
        assert!(ctx.memory(|memory| memory.has_focus(view.render.find.field.unwrap())));
        assert_eq!(
            app.documents[0].text, before,
            "Search changed notebook contents"
        );
        assert!(!view.session.execution_blocked(), "Search executed a cell");
        assert_eq!(
            view.render.find.highlight(&ctx, &view.book.cells[0]),
            Some((range.0 - 1, range.1 - 1))
        );
    }
    frame(
        &mut app,
        &ctx,
        key_events(Key::Escape, egui::Modifiers::NONE),
    );
    assert!(!app.editor.show_find);
    let view = app.documents[0].notebook().unwrap();
    let source = egui::Id::new((
        "notebook-source",
        app.documents[0].id,
        view.book.cells[0].uid,
    ));
    assert!(ctx.memory(|memory| memory.has_focus(source)));
    frame(
        &mut app,
        &ctx,
        key_events(Key::Enter, egui::Modifiers::NONE),
    );
    assert_ne!(
        app.documents[0].text, before,
        "Enter in a cell no longer inserts a newline"
    );
}

#[test]
fn ime_confirmation_retains_find_focus_without_navigating() {
    let ctx = egui::Context::default();
    let mut app = fixture(&ctx);
    app.editor.find.clear();
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![]);
    }
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Ime(egui::ImeEvent::Enabled)],
    );
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit("hit".into()))],
    );
    let mut events = vec![egui::Event::Ime(egui::ImeEvent::Commit("hit".into()))];
    events.extend(key_events(Key::Enter, egui::Modifiers::NONE));
    frame(&mut app, &ctx, events);
    let view = app.documents[0].notebook().unwrap();
    assert!(view.render.find.current.is_none());
    assert!(ctx.memory(|memory| memory.has_focus(view.render.find.field.unwrap())));
    assert_eq!(app.editor.find, "hit");
    frame(
        &mut app,
        &ctx,
        key_events(Key::Enter, egui::Modifiers::NONE),
    );
    assert!(
        app.documents[0]
            .notebook()
            .unwrap()
            .render
            .find
            .current
            .is_some()
    );
}

#[test]
fn a_disabled_ime_notification_without_composition_keeps_normal_search_keys() {
    let ctx = egui::Context::default();
    let mut app = fixture(&ctx);
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![]);
    }
    for (modifiers, uid) in [(egui::Modifiers::NONE, 0), (egui::Modifiers::SHIFT, 2)] {
        let mut events = vec![egui::Event::Ime(egui::ImeEvent::Disabled)];
        events.extend(key_events(Key::Enter, modifiers));
        frame(&mut app, &ctx, events);
        let view = app.documents[0].notebook().unwrap();
        assert_eq!(
            view.render.find.current.unwrap().uid,
            view.book.cells[uid].uid
        );
        assert!(ctx.memory(|memory| memory.has_focus(view.render.find.field.unwrap())));
    }
    let mut events = vec![egui::Event::Ime(egui::ImeEvent::Disabled)];
    events.extend(key_events(Key::Escape, egui::Modifiers::NONE));
    frame(&mut app, &ctx, events);
    assert!(!app.editor.show_find);
}
