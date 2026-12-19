//! Snapshot-bound hunk restoration. Git remains read-only; the editor adapter
//! records one native undo step and leaves disk/index writes to explicit Save/stage.
use super::*;
use std::ops::Range;

/// Only the inspector can mint a revert for the document and baseline it displayed.
pub(in crate::app) struct Request {
    key: Key,
    version: u64,
    index: usize,
    baseline: Arc<str>,
}

impl State {
    /// Capture an editor-only hunk revert for the exact current source/baseline. Return `None` for
    /// a stale document or missing hunk; later application revalidates the capture.
    pub(super) fn revert_request(&self, doc: &Document, index: usize) -> Option<Request> {
        self.current(doc)?.hunks.get(index)?;
        Some(Request {
            key: self.key.clone()?,
            version: doc.version(),
            index,
            baseline: self.baseline.as_ref()?.text.clone(),
        })
    }

    /// Reject edits, document switches, renames and baseline refreshes since the click.
    fn replacement(&self, doc: &Document, request: &Request) -> Option<(Range<usize>, String)> {
        if doc.version() != request.version
            || self.key.as_ref() != Some(&request.key)
            || !Arc::ptr_eq(&self.baseline.as_ref()?.text, &request.baseline)
        {
            return None;
        }
        let hunk = self.current(doc)?.hunks.get(request.index)?;
        Some(replacement(&request.baseline, &doc.text, hunk))
    }
}

/// Translate logical line ranges back into original UTF-8 bytes. Restore final
/// newlines exactly and use the buffer's line endings without rewriting its context.
fn replacement(old: &str, new: &str, hunk: &diff::Hunk) -> (Range<usize>, String) {
    let offset = |text: &str, line| text.split_inclusive('\n').take(line).map(str::len).sum();
    let range = offset(new, hunk.new.start)..offset(new, hunk.new.end);
    let original = &old[offset(old, hunk.old.start)..offset(old, hunk.old.end)];
    let endings = |text: &str| {
        text.find('\n')
            .map(|at| at > 0 && text.as_bytes()[at - 1] == b'\r')
    };
    let crlf = endings(&new[range.clone()])
        .or_else(|| endings(new))
        .or_else(|| endings(old))
        .unwrap_or(false);
    let mut text = original.replace("\r\n", "\n");
    if crlf {
        text = text.replace('\n', "\r\n");
    }
    (range, text)
}

impl EditorApp {
    /// Restore only the inspected block, retaining ordinary native undo/redo history.
    pub(in crate::app) fn revert_git_change(&mut self, request: Request, ctx: &egui::Context) {
        let Some(doc) = self.documents.active_mut() else {
            return;
        };
        let Some((range, replacement)) = self.editor.git_gutter.replacement(doc, &request) else {
            return;
        };
        doc.replace_range_undo(ctx, range, &replacement);
        self.editor.git_gutter.peek = None;
        self.focus_editor(ctx);
        self.status = "Change reverted in editor · Save to update the file".into();
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests;
