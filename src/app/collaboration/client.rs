//! One captured project/provider connection. No worker owns mutable documents.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, PartialEq)]
pub(super) struct Configuration {
    pub provider: String,
    pub generation: u64,
    pub root: String,
    pub policy: String,
    pub program: String,
    pub args: Vec<String>,
    pub settings: BTreeMap<String, serde_json::Value>,
}
pub(super) struct Binding {
    pub path: String,
    pub uri: String,
    pub text: String,
    pub version: u64,
    pub editor_revision: u64,
    pub daemon_revision: u64,
    pub opened: bool,
    pub checkpoint: bool,
    pub checkpoint_pending: bool,
    pub cursor: Option<Vec<protocol::Range>>,
    pub cursor_pending: bool,
}
pub(super) enum Pending {
    Initialize,
    Open(u64),
    Edit(u64),
    Close(String),
    Checkpoint(u64),
}
impl Pending {
    fn document(&self) -> Option<u64> {
        match self {
            Self::Open(id) | Self::Edit(id) | Self::Checkpoint(id) => Some(*id),
            Self::Initialize | Self::Close(_) => None,
        }
    }
}
/// A native controller with bounded queues and disposable project-host transport.
#[derive(Default)]
pub(in crate::app) struct State {
    pub(super) session: Option<crate::process::Session>,
    pub(super) configuration: Option<Configuration>,
    pub(super) bindings: BTreeMap<u64, Binding>,
    pub(super) pending: BTreeMap<u64, Pending>,
    pub(super) deadlines: BTreeMap<u64, Instant>,
    pub(super) retry: bool,
    pub(super) failed: BTreeSet<u64>,
    pub(super) cursors: BTreeMap<String, protocol::Cursor>,
    pub(super) sequence: u64,
    pub(super) ready: bool,
    pub(super) status: String,
    pub(super) join_code: String,
    pub(super) diagnostics: String,
    pub(super) provider: String,
}
impl State {
    /// Old notifications must drain through the close acknowledgement before
    /// the same URI gets a new revision-zero binding.
    pub(super) fn closing(&self, uri: &str) -> bool {
        self.pending
            .values()
            .any(|pending| matches!(pending, Pending::Close(closed) if closed == uri))
    }
    /// Retire replies with their binding, even when the same document is rebound.
    pub(super) fn retire_binding(&mut self, id: u64) {
        if let Some(binding) = self.bindings.remove(&id) {
            self.cursors.retain(|_, cursor| cursor.uri != binding.uri);
        }
        self.pending.retain(|request, pending| {
            if pending.document() == Some(id) {
                self.deadlines.remove(request);
                false
            } else {
                true
            }
        });
    }
    pub(in crate::app) fn disconnect(&mut self) {
        self.session = None;
        self.configuration = None;
        self.bindings.clear();
        self.pending.clear();
        self.deadlines.clear();
        self.retry = false;
        self.failed.clear();
        self.cursors.clear();
        self.join_code.clear();
        self.ready = false;
        self.status = "Editor disconnected".into();
    }
    pub(super) fn fail(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.disconnect();
        self.status = message
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .take(2048)
            .collect();
    }
    pub(super) fn diagnostic(&mut self, text: &str) {
        let text: String = text
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .take(2048)
            .collect();
        if self.diagnostics.len() + text.len() > 16 * 1024 {
            self.diagnostics.clear();
        }
        self.diagnostics.push_str(&text);
        if !self.diagnostics.ends_with('\n') {
            self.diagnostics.push('\n');
        }
    }
    pub(super) fn request(
        &mut self,
        method: &str,
        params: serde_json::Value,
        pending: Pending,
    ) -> anyhow::Result<bool> {
        if self.pending.len() >= 128 {
            self.retry = true;
            return Ok(false);
        }
        let id = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Collaboration request counter exhausted"))?;
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Collaboration is disconnected"))?;
        if !session.writer().try_send(
            &serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        )? {
            self.retry = true;
            return Ok(false);
        }
        self.sequence = id;
        self.pending.insert(id, pending);
        self.deadlines
            .insert(id, Instant::now() + Duration::from_secs(30));
        Ok(true)
    }
    /// Publish cursor changes without touching the document or exposing source in metadata.
    pub(in crate::app) fn cursor(
        &mut self,
        id: u64,
        text: &str,
        selection: Option<egui::text::CCursorRange>,
    ) {
        let Some(binding) = self.bindings.get_mut(&id) else {
            return;
        };
        let Some(selection) = selection else {
            return;
        };
        let byte = |index| {
            text.char_indices()
                .map(|(i, _)| i)
                .chain(std::iter::once(text.len()))
                .nth(index)
                .unwrap_or(text.len())
        };
        let ranges = vec![protocol::Range {
            start: protocol::position(text, byte(selection.secondary.index)),
            end: protocol::position(text, byte(selection.primary.index)),
        }];
        if binding.cursor.as_ref() != Some(&ranges) {
            binding.cursor = Some(ranges);
            binding.cursor_pending = true;
        }
    }
    pub(in crate::app) fn paint(
        &self,
        ui: &egui::Ui,
        output: &egui::text_edit::TextEditOutput,
        id: u64,
        text: &str,
        palette: theme::Palette,
    ) {
        let Some(binding) = self.bindings.get(&id) else {
            return;
        };
        let painter = ui
            .painter()
            .with_clip_rect(output.response.rect.intersect(ui.clip_rect()));
        // Resolve scalar positions in one pass. Re-scanning a large source for
        // every peer selection turns normal repainting into quadratic work.
        let visible: Vec<_> = self
            .cursors
            .values()
            .filter(|peer| peer.uri == binding.uri)
            .flat_map(|peer| {
                peer.ranges
                    .iter()
                    .take(16)
                    .enumerate()
                    .map(move |(index, range)| (peer, index, range))
            })
            .take(32)
            .collect();
        let mut wanted: BTreeSet<_> = visible
            .iter()
            .flat_map(|(_, _, range)| [range.start, range.end])
            .collect();
        let mut offsets = BTreeMap::new();
        let mut position = protocol::Position::default();
        for (index, character) in text
            .chars()
            .map(Some)
            .chain(std::iter::once(None))
            .enumerate()
        {
            if wanted.remove(&position) {
                offsets.insert(position, index);
            }
            if wanted.is_empty() {
                break;
            }
            let Some(character) = character else {
                break;
            };
            if character == '\n' {
                position.line += 1;
                position.character = 0;
            } else {
                position.character += 1;
            }
        }
        for (peer, index, range) in visible {
            let name = peer
                .name
                .as_deref()
                .filter(|name| !name.is_empty())
                .unwrap_or("Peer");
            let (Some(&start), Some(&end)) = (offsets.get(&range.start), offsets.get(&range.end))
            else {
                continue;
            };
            let position = |index| {
                output
                    .galley
                    .pos_from_cursor(egui::text::CCursor::new(index))
                    .translate(output.galley_pos.to_vec2())
            };
            let a = position(start);
            let b = position(end);
            let response = ui.interact(
                b.expand(2.),
                egui::Id::new(("collaboration-peer", id, &peer.userid, index)),
                Sense::hover(),
            );
            ui_probe::value(ui, "collaboration-peer-name", &response, name);
            if (a.top() - b.top()).abs() < 1. && a.left() != b.left() {
                painter.rect_filled(
                    egui::Rect::from_two_pos(a.left_top(), b.right_bottom()),
                    0,
                    palette.accent.gamma_multiply(0.18),
                );
            }
            painter.line_segment(
                [b.left_top(), b.left_bottom()],
                Stroke::new(2.0_f32, palette.accent),
            );
            painter.text(
                b.left_top() - egui::vec2(0., 2.),
                egui::Align2::LEFT_BOTTOM,
                name,
                FontId::proportional(11.),
                palette.accent,
            );
        }
    }
}
