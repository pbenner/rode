use super::*;

fn fixture(text: &str) -> (EditorApp, egui::Context, u64) {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.new_file();
    let doc = app.documents.active_mut().unwrap();
    doc.set_source(text.into());
    doc.acknowledge_save("/project/a.txt".into(), text.into(), "a".repeat(64));
    let id = doc.id;
    app.collaboration.bindings.insert(
        id,
        Binding {
            path: "/project/a.txt".into(),
            uri: "file:///project/a.txt".into(),
            text: text.into(),
            version: doc.version(),
            editor_revision: 0,
            daemon_revision: 0,
            opened: true,
            checkpoint: false,
            checkpoint_pending: false,
            cursor: None,
            cursor_pending: false,
        },
    );
    (app, ctx, id)
}
fn remote(before: &str, after: &str, revision: u64) -> Value {
    json!({"jsonrpc":"2.0","method":"edit","params":{"uri":"file:///project/a.txt","revision":revision,"delta":protocol::difference(before,after)}})
}
#[test]
fn remote_unicode_edits_preserve_selection_and_form_an_undo_boundary_without_echo() {
    let (mut app, ctx, id) = fixture("a😀bc\nλ");
    let cursor = egui::text::CCursorRange::one(egui::text::CCursor::new(4));
    let mut state = egui::text_edit::TextEditState::default();
    state.cursor.set_char_range(Some(cursor));
    let mut undo = state.undoer();
    undo.feed_state(0., &(cursor, "old local value".into()));
    state.set_undoer(undo);
    state.store(&ctx, egui::Id::new(("document", id)));
    let mut message = remote("a😀bc\nλ", "prefix a😀bc\nλ!", 0);
    message["params"]["delta"] = json!([
        {"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"replacement":"prefix "},
        {"range":{"start":{"line":1,"character":1},"end":{"line":1,"character":1}},"replacement":"!"}
    ]);
    app.collaboration_message(message, &ctx).unwrap();
    let doc = app.documents.by_id(id).unwrap();
    assert_eq!(doc.text, "prefix a😀bc\nλ!");
    let state = egui::TextEdit::load_state(&ctx, egui::Id::new(("document", id))).unwrap();
    assert_eq!(state.cursor.char_range().unwrap().primary.index, 11);
    assert!(
        !state
            .undoer()
            .has_undo(&(state.cursor.char_range().unwrap(), doc.text.clone()))
    );
    let binding = &app.collaboration.bindings[&id];
    assert_eq!(binding.daemon_revision, 1);
    assert_eq!(binding.editor_revision, 0);
    assert_eq!(binding.text, doc.text);
    assert_eq!(binding.version, doc.version());
    assert!(binding.checkpoint);
}
#[test]
fn stale_revisions_and_unsent_local_changes_cannot_be_overwritten() {
    let (mut app, ctx, id) = fixture("initial");
    app.collaboration
        .bindings
        .get_mut(&id)
        .unwrap()
        .editor_revision = 2;
    app.collaboration_message(remote("initial", "wrong", 1), &ctx)
        .unwrap();
    assert_eq!(app.documents.by_id(id).unwrap().text, "initial");
    app.documents
        .by_id_mut(id)
        .unwrap()
        .set_source("local edit".into());
    app.collaboration_message(remote("initial", "wrong", 2), &ctx)
        .unwrap();
    assert_eq!(app.documents.by_id(id).unwrap().text, "local edit");
    assert_eq!(app.collaboration.bindings[&id].daemon_revision, 0);
}
#[test]
fn invalid_remote_deltas_are_atomic_and_unknown_documents_are_ignored() {
    let (mut app, ctx, id) = fixture("initial");
    let mut message = remote("initial", "updated", 0);
    message["params"]["delta"][0]["range"]["end"]["character"] = json!(999);
    assert!(app.collaboration_message(message, &ctx).is_err());
    assert_eq!(app.documents.by_id(id).unwrap().text, "initial");
    let mut message = remote("initial", "updated", 0);
    message["params"]["uri"] = json!("file:///other-project/a.txt");
    app.collaboration_message(message, &ctx).unwrap();
    assert_eq!(app.documents.by_id(id).unwrap().text, "initial");
}
#[test]
fn checkpoints_acknowledge_only_matching_contents_and_bound_paths() {
    use sha2::Digest;
    let (mut app, ctx, id) = fixture("initial");
    app.documents
        .by_id_mut(id)
        .unwrap()
        .set_source("local edit".into());
    for (number, uri, text) in [
        (1, "file:///project/a.txt", "initial"),
        (2, "file:///elsewhere/a.txt", "local edit"),
        (3, "file:///project/a.txt", "local edit"),
    ] {
        app.collaboration
            .pending
            .insert(number, Pending::Checkpoint(id));
        app.collaboration_message(json!({"jsonrpc":"2.0","id":number,"result":{"uri":uri,"content":text,"revision":format!("{:x}",sha2::Sha256::digest(text.as_bytes()))}}),&ctx).unwrap();
        assert_eq!(app.documents.by_id(id).unwrap().dirty(), number != 3);
    }
    assert_eq!(
        app.documents.by_id(id).unwrap().path.as_deref(),
        Some("/project/a.txt")
    );
}
#[test]
fn unknown_and_late_rpc_replies_cannot_change_closed_documents() {
    let (mut app, ctx, id) = fixture("initial");
    app.collaboration.pending.insert(1, Pending::Open(id));
    app.collaboration.disconnect();
    app.collaboration_message(json!({"jsonrpc":"2.0","id":1,"result":{}}), &ctx)
        .unwrap();
    app.collaboration_message(remote("initial", "wrong", 0), &ctx)
        .unwrap();
    assert!(!app.collaboration.ready);
    assert_eq!(app.documents.by_id(id).unwrap().text, "initial");
}
#[test]
fn retired_requests_cannot_change_a_replacement_binding_or_keep_its_deadlines_alive() {
    let (mut app, ctx, id) = fixture("initial");
    for (number, pending) in [
        (1, Pending::Open(id)),
        (2, Pending::Edit(id)),
        (3, Pending::Checkpoint(id)),
        (4, Pending::Close("file:///project/a.txt".into())),
    ] {
        app.collaboration.pending.insert(number, pending);
        app.collaboration.deadlines.insert(number, Instant::now());
    }
    let mut binding = app.collaboration.bindings.remove(&id).unwrap();
    // Reuse the same document ID and URI, as when a source view is reopened.
    binding.opened = false;
    binding.checkpoint = false;
    app.collaboration.retire_binding(id);
    app.collaboration.bindings.insert(id, binding);
    for number in 1..=3 {
        for reply in [
            json!({"jsonrpc":"2.0","id":number,"result":null}),
            json!({"jsonrpc":"2.0","id":number,"error":{"code":-1,"message":"old binding failed"}}),
        ] {
            app.collaboration_message(reply, &ctx).unwrap();
        }
        assert!(!app.collaboration.deadlines.contains_key(&number));
    }
    assert!(!app.collaboration.bindings[&id].opened);
    assert!(!app.collaboration.bindings[&id].checkpoint);
    assert!(!app.collaboration.failed.contains(&id));
    assert!(app.collaboration.pending.contains_key(&4));
    assert!(app.collaboration.deadlines.contains_key(&4));
    assert_eq!(app.documents.by_id(id).unwrap().text, "initial");
}
#[test]
fn a_reopened_uri_waits_for_close_to_drain_old_notifications() {
    let (mut app, ctx, id) = fixture("initial");
    let uri = "file:///project/a.txt";
    app.collaboration
        .pending
        .insert(1, Pending::Close(uri.into()));
    app.collaboration.retire_binding(id);
    assert!(app.collaboration.closing(uri));
    app.collaboration_message(remote("initial", "old remote edit", 0), &ctx)
        .unwrap();
    assert_eq!(app.documents.by_id(id).unwrap().text, "initial");
    app.collaboration_message(json!({"jsonrpc":"2.0","id":1,"result":null}), &ctx)
        .unwrap();
    assert!(!app.collaboration.closing(uri));
    app.collaboration
        .pending
        .insert(2, Pending::Close(uri.into()));
    assert!(
        app.collaboration_message(
            json!({"jsonrpc":"2.0","id":2,"error":{"code":-1,"message":"still owned"}}),
            &ctx
        )
        .is_err()
    );
    assert_eq!(app.documents.by_id(id).unwrap().text, "initial");
}
#[test]
fn cursor_state_only_queues_actual_selection_changes() {
    let (mut app, _ctx, id) = fixture("😀text");
    let selection = Some(egui::text::CCursorRange::one(egui::text::CCursor::new(1)));
    app.collaboration.cursor(id, "😀text", selection);
    assert!(app.collaboration.bindings[&id].cursor_pending);
    app.collaboration
        .bindings
        .get_mut(&id)
        .unwrap()
        .cursor_pending = false;
    app.collaboration.cursor(id, "😀text", selection);
    assert!(!app.collaboration.bindings[&id].cursor_pending);
    assert_eq!(
        app.collaboration.bindings[&id].cursor.as_ref().unwrap()[0]
            .end
            .character,
        1
    );
}
#[test]
fn departed_peers_remove_their_cursor_and_failure_keeps_unsaved_buffers() {
    let (mut app, ctx, id) = fixture("initial");
    let mut message = json!({"jsonrpc":"2.0","method":"cursor","params":{
        "uri":"file:///project/a.txt","userid":"peer","name":"Partner",
        "ranges":[{"start":{"line":0,"character":1},"end":{"line":0,"character":1}}]
    }});
    app.collaboration_message(message.clone(), &ctx).unwrap();
    assert_eq!(app.collaboration.cursors.len(), 1);
    message["params"]["ranges"] = json!([]);
    app.collaboration_message(message, &ctx).unwrap();
    assert!(app.collaboration.cursors.is_empty());
    app.documents
        .by_id_mut(id)
        .unwrap()
        .set_source("unsaved local edit".into());
    app.collaboration.join_code = "1-temporary-secret".into();
    app.collaboration_failed("Failed\u{1b}".repeat(4096));
    assert_eq!(app.collaboration.status.chars().count(), 2048);
    assert!(!app.collaboration.status.contains('\u{1b}'));
    assert!(app.collaboration.bindings.is_empty());
    assert!(app.collaboration.join_code.is_empty());
    let doc = app.documents.by_id(id).unwrap();
    assert_eq!(doc.text, "unsaved local edit");
    assert!(doc.dirty());
}
