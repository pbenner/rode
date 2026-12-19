//! Scoped source editing; the owner publishes metadata before any caller can observe the result.
use super::Document;
use eframe::egui;

impl Document {
    /// Record one source replacement in the same history used by the text editor.
    pub(in crate::app) fn replace_range_undo(
        &mut self,
        ctx: &egui::Context,
        range: std::ops::Range<usize>,
        text: &str,
    ) {
        if self.text[range.clone()] == *text {
            return;
        }
        let id = egui::Id::new(("document", self.id));
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let cursor = state.cursor.char_range().unwrap_or_else(|| {
            egui::text::CCursorRange::one(egui::text::CCursor::new(
                self.last_cursor.min(self.text.chars().count()),
            ))
        });
        let mut undo = state.undoer();
        undo.add_undo(&(cursor, self.text.clone()));
        let point = self.text[..range.start].chars().count();
        self.edit_source(|source| source.replace_range(range, text));
        let cursor = egui::text::CCursorRange::one(egui::text::CCursor::new(point));
        let after = (cursor, self.text.clone());
        undo.feed_state(ctx.input(|input| input.time), &after);
        undo.add_undo(&after);
        state.set_undoer(undo);
        state.cursor.set_char_range(Some(cursor));
        state.store(ctx, id);
        self.selection = Some((point, point));
        self.last_cursor = point;
        self.cursor = (
            self.text
                .chars()
                .take(point)
                .filter(|ch| *ch == '\n')
                .count()
                + 1,
            1,
        );
    }

    /// Apply native text history while a source-backed table owns keyboard focus.
    pub(in crate::app) fn source_undo(&mut self, ctx: &egui::Context, redo: bool) {
        let id = egui::Id::new(("document", self.id));
        let Some(mut state) = egui::TextEdit::load_state(ctx, id) else {
            return;
        };
        let cursor = state.cursor.char_range().unwrap_or_default();
        let mut current = (cursor, self.text.clone());
        let mut undo = state.undoer();
        undo.feed_state(ctx.input(|input| input.time), &current);
        loop {
            let next = if redo {
                undo.redo(&current)
            } else {
                undo.undo(&current)
            };
            let Some(next) = next.cloned() else {
                break;
            };
            current = next;
            if current.1 != self.text {
                break;
            }
        }
        if current.1 != self.text {
            let len = self.text.len();
            self.edit_source(|source| source.replace_range(0..len, &current.1));
            state.cursor.set_char_range(Some(current.0));
            self.last_cursor = current.0.primary.index;
            self.selection = Some((current.0.primary.index, current.0.secondary.index));
        }
        state.set_undoer(undo);
        state.store(ctx, id);
    }
}

/// A scoped native/programmatic edit. Mutations publish one source version,
/// dirty state and line count when the scope ends, including during unwinding.
/// No mutable `String` escapes this owner, and unchanged frames do no copying.
#[must_use]
pub(in crate::app) struct Edit<'a> {
    document: &'a mut Document,
    changed: bool,
}
impl<'a> Edit<'a> {
    /// Begin a scoped source edit; Drop publishes metadata if any operation mutated the text.
    /// A mutation followed by its inverse still advances the source version once.
    pub(super) fn new(document: &'a mut Document) -> Self {
        Self {
            document,
            changed: false,
        }
    }
    /// Replace UTF-8 byte offsets captured from this same source snapshot.
    pub(in crate::app) fn replace_range(&mut self, range: std::ops::Range<usize>, text: &str) {
        if &self.document.content.text[range.clone()] != text {
            self.document.content.text.replace_range(range, text);
            self.changed = true;
        }
    }
}
impl egui::TextBuffer for Edit<'_> {
    fn is_mutable(&self) -> bool {
        true
    }
    fn as_str(&self) -> &str {
        &self.document.content.text
    }
    fn insert_text(&mut self, text: &str, index: usize) -> usize {
        let inserted = egui::TextBuffer::insert_text(&mut self.document.content.text, text, index);
        self.changed |= inserted != 0;
        inserted
    }
    fn delete_char_range(&mut self, range: std::ops::Range<usize>) {
        let length = self.document.content.text.len();
        egui::TextBuffer::delete_char_range(&mut self.document.content.text, range);
        self.changed |= length != self.document.content.text.len();
    }
    fn clear(&mut self) {
        self.changed |= !self.document.content.text.is_empty();
        self.document.content.text.clear();
    }
    fn replace_with(&mut self, text: &str) {
        if self.document.content.text != text {
            text.clone_into(&mut self.document.content.text);
            self.changed = true;
        }
    }
    fn take(&mut self) -> String {
        let text = std::mem::take(&mut self.document.content.text);
        self.changed |= !text.is_empty();
        text
    }
    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Edit<'static>>()
    }
}
impl Drop for Edit<'_> {
    fn drop(&mut self) {
        if self.changed {
            self.document.source_changed();
        }
    }
}

/// The byte buffer tracks real mutations independently of presentation caches.
pub(super) struct BinaryEdit<'a> {
    document: &'a mut Document,
    revision: u64,
}
impl<'a> BinaryEdit<'a> {
    /// Capture the binary view’s current edit revision so Drop can publish real byte changes once.
    pub(super) fn new(document: &'a mut Document, revision: u64) -> Self {
        Self { document, revision }
    }
    /// Borrow the captured binary view only inside this closure. The view must still exist; its
    /// final revision determines whether document metadata advances.
    pub(super) fn apply<R>(
        &mut self,
        edit: impl FnOnce(&mut super::binary_view::HexView) -> R,
    ) -> R {
        edit(self.document.hex_mut().expect("captured binary view"))
    }
}
impl Drop for BinaryEdit<'_> {
    fn drop(&mut self) {
        let view = self.document.hex().expect("captured binary view");
        if view.buffer.revision() != self.revision {
            let dirty = view.buffer.dirty();
            self.document.binary_changed(dirty);
        }
    }
}
