use super::*;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Vec2};

struct Harness {
    ctx: egui::Context,
    directory: tempfile::TempDir,
    text: String,
    id: Id,
    response: Option<Response>,
    selection: Option<std::ops::Range<usize>>,
    password: bool,
    editable: bool,
    enabled: bool,
    limit: usize,
}
impl Harness {
    fn new(text: &str) -> Self {
        let ctx = egui::Context::default();
        let directory = tempfile::tempdir().unwrap();
        crate::keyboard::install(&ctx);
        crate::app::ui_probe::install_at(&ctx, directory.path().join("ui.json"));
        Self {
            ctx,
            directory,
            text: text.into(),
            id: Id::new("text-field"),
            response: None,
            selection: None,
            password: false,
            editable: true,
            enabled: true,
            limit: usize::MAX,
        }
    }
    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(700., 500.))),
                events,
                ..Default::default()
            },
            |ctx| {
                crate::keyboard::prepare(ctx, Id::new("text-test"));
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut read_only = self.text.as_str();
                    let text: &mut dyn TextBuffer = if self.editable {
                        &mut self.text
                    } else {
                        &mut read_only
                    };
                    if !self.enabled {
                        ui.disable();
                    }
                    let output = TextEdit::multiline(text)
                        .id(self.id)
                        .password(self.password)
                        .desired_width(500.)
                        .char_limit(self.limit)
                        .show(ui);
                    self.selection = output
                        .cursor_range
                        .map(|range| range.as_sorted_char_range());
                    self.response = Some(output.response);
                });
                crate::keyboard::finish(ctx);
            },
        )
    }
    fn select(&mut self, start: usize, end: usize) {
        self.ctx.memory_mut(|memory| memory.request_focus(self.id));
        let mut state = egui::TextEdit::load_state(&self.ctx, self.id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(start),
                egui::text::CCursor::new(end),
            )));
        state.store(&self.ctx, self.id);
        self.frame(vec![]);
    }
    fn open(&mut self) {
        let pos = self.response.as_ref().unwrap().rect.left_center() + Vec2::new(5., 0.);
        self.frame(pointer(pos, PointerButton::Secondary));
        self.frame(vec![]);
    }
    fn controls(&self) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(self.directory.path().join("ui.json")).unwrap())
            .unwrap()
    }
    fn item(&self, name: &str) -> serde_json::Value {
        self.controls()["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name)
            .unwrap_or_else(|| panic!("Missing {name}: {}", self.controls()))
            .clone()
    }
    fn choose(&mut self, name: &str) -> egui::FullOutput {
        let rect: [f32; 4] = serde_json::from_value(self.item(name)["rect"].clone()).unwrap();
        self.frame(pointer(
            Pos2::new((rect[0] + rect[2]) / 2., (rect[1] + rect[3]) / 2.),
            PointerButton::Primary,
        ))
    }
}
fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}
fn pointer(pos: Pos2, button: PointerButton) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        Event::PointerButton {
            pos,
            button,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]
}
fn requested(output: &egui::FullOutput, action: egui::ViewportCommand) -> bool {
    output
        .viewport_output
        .values()
        .any(|viewport| viewport.commands.contains(&action))
}

#[test]
fn right_click_preserves_unicode_selection_and_native_copy_cut_focus() {
    let mut field = Harness::new("alpha 日本語 omega");
    field.frame(vec![]);
    field.select(6, 9);
    field.open();
    let range = egui::TextEdit::load_state(&field.ctx, field.id)
        .unwrap()
        .cursor
        .char_range()
        .unwrap();
    assert_eq!(range.as_sorted_char_range(), 6..9);
    let output = field.choose("text-menu-copy");
    assert!(requested(&output, egui::ViewportCommand::RequestCopy));
    assert!(field.ctx.memory(|m| m.has_focus(field.id)));
    let output = field.frame(vec![Event::Copy]);
    assert!(
        output
            .platform_output
            .commands
            .iter()
            .any(|command| matches!(command,egui::OutputCommand::CopyText(text) if text=="日本語"))
    );
    field.open();
    let output = field.choose("text-menu-cut");
    assert!(requested(&output, egui::ViewportCommand::RequestCut));
    field.frame(vec![Event::Cut]);
    assert_eq!(field.text, "alpha  omega");
}

#[test]
fn paste_limits_select_all_and_keyboard_undo_redo_use_native_editing() {
    let mut field = Harness::new("old");
    field.limit = 5;
    field.frame(vec![]);
    field.select(0, 3);
    field.open();
    assert!(requested(
        &field.choose("text-menu-paste"),
        egui::ViewportCommand::RequestPaste
    ));
    field.frame(vec![Event::Paste("日本語abcdef".into())]);
    assert_eq!(field.text, "日本語ab");
    field.open();
    field.frame(vec![key(Key::Escape, Modifiers::NONE)]);
    field.frame(vec![key(Key::Z, Modifiers::COMMAND)]);
    assert_eq!(field.text, "old");
    field.open();
    field.frame(vec![key(Key::Escape, Modifiers::NONE)]);
    field.frame(vec![key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT)]);
    assert_eq!(field.text, "日本語ab");
    field.open();
    field.choose("text-menu-select-all");
    assert_eq!(field.selection, Some(0..5));
    let range = egui::TextEdit::load_state(&field.ctx, field.id)
        .unwrap()
        .cursor
        .char_range()
        .unwrap();
    assert_eq!(range.as_sorted_char_range(), 0..5);
}

#[test]
fn read_only_password_and_disabled_fields_apply_their_own_menu_policy() {
    for (password, editable) in [(true, true), (false, false)] {
        let mut field = Harness::new("secret");
        field.password = password;
        field.editable = editable;
        field.frame(vec![]);
        field.select(0, 6);
        field.open();
        assert_eq!(field.item("text-menu-copy")["enabled"], !password);
        assert_eq!(
            field.item("text-menu-cut")["enabled"],
            editable && !password
        );
        assert_eq!(field.item("text-menu-paste")["enabled"], editable);
        assert_eq!(field.text, "secret");
    }
    let mut field = Harness::new("disabled");
    field.enabled = false;
    field.frame(vec![]);
    field.open();
    assert!(
        !field.controls()["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "text-menu-paste")
    );
}

#[test]
fn keyboard_context_menu_and_native_auto_and_salted_ids_work() {
    let mut field = Harness::new("keyboard");
    field.frame(vec![]);
    field.select(0, 8);
    field.frame(vec![Event::Key {
        key: Key::F10,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::SHIFT,
    }]);
    field.frame(vec![]);
    assert_eq!(field.item("text-menu-copy")["enabled"], true);
    let ctx = egui::Context::default();
    let mut value = String::new();
    let _ = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            TextEdit::singleline(&mut value).show(ui);
            let expected = ui.make_persistent_id(Id::new("salt"));
            assert_eq!(
                TextEdit::singleline(&mut value)
                    .id_salt("salt")
                    .show(ui)
                    .response
                    .id,
                expected
            );
        });
    });
}
