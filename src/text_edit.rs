//! Native text inputs with one shared, theme-aware editing menu.
//!
//! Menus preserve the field's selection and dispatch editing through TextEdit,
//! so undo, character limits and callers' change handling remain native. No
//! clipboard contents or field buffers are retained by the menu.
use eframe::egui::{self, Id, Response, TextBuffer, Ui, Widget};
use std::sync::Arc;

/// Application text input. Builders keep egui's widget IDs and layout behavior.
pub(crate) struct TextEdit<'a> {
    inner: egui::TextEdit<'a>,
    id: Option<Id>,
    salt: Option<Id>,
    mutable: bool,
    password: bool,
    interactive: bool,
    paste: Option<fn(&egui::Context, Id)>,
}

macro_rules! builders {
    ($($name:ident($argument:ident: $ty:ty);)*) => {$(
        pub(crate) fn $name(mut self, $argument: $ty) -> Self {
            self.inner = self.inner.$name($argument);
            self
        }
    )*};
}

impl<'a> TextEdit<'a> {
    pub(crate) fn singleline(text: &'a mut dyn TextBuffer) -> Self {
        let mutable = text.is_mutable();
        Self::new(egui::TextEdit::singleline(text), mutable)
    }
    pub(crate) fn multiline(text: &'a mut dyn TextBuffer) -> Self {
        let mutable = text.is_mutable();
        Self::new(egui::TextEdit::multiline(text), mutable)
    }
    fn new(inner: egui::TextEdit<'a>, mutable: bool) -> Self {
        Self {
            inner,
            id: None,
            salt: None,
            mutable,
            password: false,
            interactive: true,
            paste: None,
        }
    }
    pub(crate) fn id(mut self, id: Id) -> Self {
        self.inner = self.inner.id(id);
        self.id = Some(id);
        self
    }
    pub(crate) fn id_salt(mut self, salt: impl std::hash::Hash) -> Self {
        self.salt = Some(Id::new(&salt));
        self.inner = self.inner.id_salt(salt);
        self
    }
    pub(crate) fn password(mut self, password: bool) -> Self {
        self.password = password;
        self.inner = self.inner.password(password);
        self
    }
    pub(crate) fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self.inner = self.inner.interactive(interactive);
        self
    }
    /// Let a specialized input reuse its existing paste controller, e.g. for
    /// prompt attachments. Ordinary fields use the native desktop clipboard.
    pub(crate) fn on_paste(mut self, paste: fn(&egui::Context, Id)) -> Self {
        self.paste = Some(paste);
        self
    }
    pub(crate) fn code_editor(mut self) -> Self {
        self.inner = self.inner.code_editor();
        self
    }
    builders! {
        desired_width(width: f32);
        desired_rows(rows: usize);
        char_limit(limit: usize);
        frame(frame: bool);
        margin(margin: impl Into<egui::Margin>);
        min_size(size: egui::Vec2);
        hint_text(text: impl Into<egui::WidgetText>);
        font(font: impl Into<egui::FontSelection>);
        cursor_at_end(at_end: bool);
        text_color(color: egui::Color32);
        vertical_align(align: egui::Align);
        return_key(shortcut: impl Into<Option<egui::KeyboardShortcut>>);
    }
    pub(crate) fn layouter(
        mut self,
        layouter: &'a mut dyn FnMut(&Ui, &dyn TextBuffer, f32) -> Arc<egui::Galley>,
    ) -> Self {
        self.inner = self.inner.layouter(layouter);
        self
    }

    pub(crate) fn show(self, ui: &mut Ui) -> egui::text_edit::TextEditOutput {
        let id = self.id.unwrap_or_else(|| {
            self.salt
                .map_or_else(|| ui.next_auto_id(), |salt| ui.make_persistent_id(salt))
        });
        let secondary =
            ui.input(|input| input.pointer.button_pressed(egui::PointerButton::Secondary));
        let previous_state = egui::TextEdit::load_state(ui.ctx(), id);
        let previous = previous_state
            .as_ref()
            .and_then(|state| state.cursor.char_range());
        // TextEdit feeds pointer caret changes into its undoer before returning.
        // Opening a menu must preserve redo as well as the visible selection.
        let undoer = secondary
            .then(|| previous_state.as_ref().map(|state| state.undoer()))
            .flatten();
        let mut output = self.inner.show(ui);
        debug_assert_eq!(id, output.response.id);
        if secondary
            && output.response.contains_pointer()
            && let Some(selection) = previous
        {
            if !output.response.changed()
                && let Some(undoer) = undoer
            {
                output.state.set_undoer(undoer);
            }
            output.state.cursor.set_char_range(Some(selection));
            output.cursor_range = output.state.cursor.range(&output.galley);
            output.state.clone().store(ui.ctx(), id);
        }
        if !self.interactive || !output.response.enabled() {
            return output;
        }
        let selection = output
            .state
            .cursor
            .range(&output.galley)
            .filter(|range| !range.is_empty());
        let popup_id = egui::Popup::default_response_id(&output.response);
        let was_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
        let escape = ui.input(|input| input.key_pressed(egui::Key::Escape));
        crate::keyboard::context_menu(&output.response, |ui| {
            let editable = self.mutable;
            for (label, enabled, command) in [
                (
                    "Cut",
                    editable && !self.password && selection.is_some(),
                    egui::ViewportCommand::RequestCut,
                ),
                (
                    "Copy",
                    !self.password && selection.is_some(),
                    egui::ViewportCommand::RequestCopy,
                ),
                ("Paste", editable, egui::ViewportCommand::RequestPaste),
            ] {
                let response = ui.add_enabled(enabled, crate::keyboard::Button::new(label));
                crate::app::ui_probe::button(
                    ui,
                    &format!("text-menu-{}", label.to_lowercase()),
                    &response,
                );
                if response.clicked() {
                    crate::keyboard::consume_activation(&response);
                    ui.close();
                    ui.memory_mut(|memory| memory.request_focus(id));
                    if matches!(&command, egui::ViewportCommand::RequestPaste)
                        && let Some(paste) = self.paste
                    {
                        paste(ui.ctx(), id);
                    } else {
                        ui.ctx().send_viewport_cmd(command);
                    }
                }
            }
            ui.separator();
            let select = ui.add_enabled(
                !output.galley.job.text.is_empty(),
                crate::keyboard::Button::new("Select all"),
            );
            crate::app::ui_probe::button(ui, "text-menu-select-all", &select);
            if select.clicked() {
                crate::keyboard::consume_activation(&select);
                output
                    .state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        output.galley.end(),
                    )));
                output.cursor_range = output.state.cursor.range(&output.galley);
                output.state.clone().store(ui.ctx(), id);
                ui.close();
                ui.memory_mut(|memory| memory.request_focus(id));
            }
        });
        if was_open && escape && !egui::Popup::is_id_open(ui.ctx(), popup_id) {
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        output
    }
}
impl Widget for TextEdit<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        self.show(ui).response
    }
}

#[cfg(test)]
mod tests;
