//! Native rich paste for the focused composer. Clipboard access, local file reads
//! and image conversion run on a worker; no pasted image needs a temporary file.
//!
//! egui-winit emits text Paste on key-down, but only a key release for image-only
//! clipboards. Normalize both into one request. Preserve the following input in
//! order while focus stays in the composer, rather than inserting file URIs or
//! allowing Enter to submit an incomplete paste. Conversation tokens reject late
//! replies using the same boundary as the attachment picker.
use super::{attachments, *};
use anyhow::{Context, Result, ensure};
use rode_agent_core::attachment::{self, Attachment};

#[derive(Default)]
/// One clipboard request and the composer geometry for its actual native host.
pub(super) struct State {
    composer: Option<(egui::ViewportId, egui::Rect)>,
    input_frame: Option<(egui::ViewportId, u64)>,
    pending: Option<Pending>,
    skip_release: bool,
}

struct Pending {
    viewport: egui::ViewportId,
    token: u64,
    events: Vec<egui::Event>,
    reply: mpsc::Receiver<Result<Contents, String>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[derive(Debug)]
enum Contents {
    Text(String),
    Files(Vec<Attachment>),
}

/// Route the prompt's menu Paste through the same asynchronous attachment and
/// text reader as a keyboard paste, with the current conversation's ownership.
pub(super) fn menu_paste(ctx: &egui::Context, field: egui::Id) {
    let key = egui::Id::new(("composer-menu-paste", ctx.viewport_id(), field));
    ctx.data_mut(|data| data.insert_temp(key, true));
    ctx.request_repaint();
}

impl State {
    /// Embedded tool windows share the root input packet; discarded layout
    /// passes also must not capture or replay the same native paste twice.
    pub fn begin_frame(&mut self, ctx: &egui::Context) -> bool {
        let frame = (ctx.viewport_id(), ctx.cumulative_frame_nr());
        if self.input_frame == Some(frame) {
            return false;
        }
        self.input_frame = Some(frame);
        true
    }
    /// Hold prompt recall at its current draft until a pending paste resolves.
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    /// Native-window transfers invalidate queued input coordinates, while the
    /// existing draft and already captured attachments remain with the chat.
    pub fn relocate(&mut self, owner: egui::ViewportId, files: &mut attachments::State) {
        if self
            .pending
            .as_ref()
            .is_some_and(|job| job.viewport != owner)
        {
            let job = self.pending.take().unwrap();
            if files.accepts(job.token) {
                files.finish_many(
                    job.token,
                    Err(
                        "Paste cancelled because the chat moved to another window. Paste again."
                            .into(),
                    ),
                );
            }
            self.skip_release = false;
        }
    }
    /// Geometry only: admission uses the current viewport's actual focus state,
    /// rather than a cached focus value from a previous widget/layout pass.
    pub fn observe_composer(&mut self, response: &egui::Response) {
        self.composer = Some((response.ctx.viewport_id(), response.rect));
    }

    /// Normalize keyboard input before controller shortcuts or widgets consume
    /// it. Pointer state already belongs to egui; never queue or replay pointer
    /// events, and cancel on focus/caret changes rather than pasting elsewhere.
    pub fn input(
        &mut self,
        raw: &mut egui::RawInput,
        enabled: bool,
        files: &mut attachments::State,
        budget: &Arc<crate::images::Budget>,
        ctx: &egui::Context,
    ) {
        let menu_request = ctx
            .data_mut(|data| {
                data.remove_temp::<bool>(egui::Id::new((
                    "composer-menu-paste",
                    raw.viewport_id,
                    egui::Id::new("agent-composer"),
                )))
            })
            .unwrap_or(false);
        if self
            .pending
            .as_ref()
            .is_some_and(|job| !files.accepts(job.token))
        {
            self.pending = None;
            self.skip_release = false;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|job| job.viewport != raw.viewport_id)
        {
            return;
        }
        let pointer_edit = raw
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::PointerButton { pressed: true, .. }));
        if !enabled || !raw.focused || self.pending.is_some() && pointer_edit {
            // A modal, replacement chat or hidden tools view must never receive
            // a deferred paste intended for the old composer.
            if let Some(job) = self.pending.take() {
                files.finish_many(
                    job.token,
                    Err("Paste cancelled because the prompt changed.".into()),
                );
            }
            self.skip_release = false;
            return;
        }
        if self
            .composer
            .is_none_or(|(viewport, _)| viewport != raw.viewport_id)
        {
            return;
        }
        let mut restored_text = false;
        if let Some(job) = &mut self.pending {
            let result = match job.reply.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => {
                    defer_keyboard(&mut raw.events, &mut job.events);
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => Err("Clipboard reader stopped.".into()),
            };
            let mut job = self.pending.take().unwrap();
            let mut events = Vec::new();
            let result = match result {
                Ok(Contents::Text(text)) => {
                    events.push(egui::Event::Paste(text));
                    restored_text = true;
                    Ok(vec![])
                }
                Ok(Contents::Files(incoming)) => Ok(incoming),
                Err(error) => Err(error),
            };
            files.finish_many(job.token, result);
            events.append(&mut job.events);
            events.append(&mut raw.events);
            raw.events = events;
        }
        if files.pending {
            return;
        }
        if menu_request {
            raw.events.insert(0, egui::Event::Paste(String::new()));
        }
        let events = std::mem::take(&mut raw.events);
        let keyboard_paste = raw.modifiers.command || events.iter().any(paste_release);
        let mut events = events.into_iter().enumerate();
        while let Some((index, event)) = events.next() {
            if restored_text && index == 0 {
                raw.events.push(event);
                continue;
            }
            // Modifier releases can precede the paste key's release. It still
            // completes the text Paste already captured from that key-down.
            if self.skip_release
                && matches!(
                    event,
                    egui::Event::Key {
                        key: Key::V | Key::Paste | Key::Insert,
                        pressed: false,
                        ..
                    }
                )
            {
                self.skip_release = false;
                raw.events.push(event);
                continue;
            }
            // A preceding click can transfer focus before the Paste in this
            // same native packet. Leave that input to its new widget.
            if matches!(&event, egui::Event::PointerButton { pos, pressed: true, .. }
                if !self.composer.unwrap().1.contains(*pos))
            {
                raw.events.push(event);
                raw.events.extend(events.map(|(_, event)| event));
                break;
            }
            let fallback = if let egui::Event::Paste(text) = event {
                self.skip_release = keyboard_paste;
                Some(if menu_request && index == 0 {
                    None
                } else {
                    Some(text)
                })
            } else if paste_release(&event) {
                // Keep native key-up receipts and egui's held-key bookkeeping.
                raw.events.push(event);
                Some(None)
            } else {
                raw.events.push(event);
                None
            };
            if let Some(fallback) = fallback {
                let token = files.begin();
                let (tx, reply) = mpsc::channel();
                let cancel = Arc::new(AtomicBool::new(false));
                let mut tail = events.map(|(_, event)| event).collect();
                let mut deferred = Vec::new();
                defer_keyboard(&mut tail, &mut deferred);
                raw.events.extend(tail);
                self.pending = Some(Pending {
                    viewport: raw.viewport_id,
                    token,
                    events: deferred,
                    reply,
                    cancel: cancel.clone(),
                });
                let budget = budget.clone();
                let ctx = ctx.clone();
                let viewport = raw.viewport_id;
                let available = attachment::MAX_ATTACHMENTS.saturating_sub(files.files.len());
                ctx.request_repaint_of(viewport);
                std::thread::spawn(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        read(fallback, available, &budget, &cancel)
                    }))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("Clipboard conversion failed.")))
                    .map_err(|error| format!("Cannot paste attachment: {error:#}"));
                    let _ = tx.send(result);
                    ctx.request_repaint_of(viewport);
                });
                break;
            }
        }
    }
}

/// Only text/keyboard input can be replayed into a stable composer. Pointer,
/// wheel and focus events keep their original frame and native bookkeeping.
fn defer_keyboard(events: &mut Vec<egui::Event>, deferred: &mut Vec<egui::Event>) {
    for event in std::mem::take(events) {
        if matches!(
            event,
            egui::Event::Key { .. }
                | egui::Event::Text(_)
                | egui::Event::Paste(_)
                | egui::Event::Cut
                | egui::Event::Copy
                | egui::Event::Ime(_)
        ) {
            deferred.push(event);
        } else {
            events.push(event);
        }
    }
}

fn paste_release(event: &egui::Event) -> bool {
    matches!(event, egui::Event::Key { key, pressed: false, modifiers, .. }
        if *key == Key::Paste
            || (*key == Key::V && modifiers.command)
            || (cfg!(target_os = "windows") && *key == Key::Insert && modifiers.shift))
}

/// Read only native file-list/image formats. A copied pathname or URL in plain
/// text stays text; clipboard files always belong to the desktop, even over SSH.
fn read(
    fallback: Option<String>,
    available: usize,
    budget: &Arc<crate::images::Budget>,
    cancel: &AtomicBool,
) -> Result<Contents> {
    ensure!(!cancel.load(Ordering::Acquire), "Paste cancelled.");
    let mut clipboard = match arboard::Clipboard::new() {
        Ok(clipboard) => clipboard,
        Err(_) if fallback.is_some() => return Ok(Contents::Text(fallback.unwrap())),
        Err(error) => return Err(error).context("Cannot open the desktop clipboard"),
    };
    if let Ok(paths) = clipboard.get().file_list()
        && !paths.is_empty()
    {
        let _io = budget.io.lock().unwrap_or_else(|error| error.into_inner());
        ensure!(
            paths.len() <= available,
            "Attach at most 8 files per message. Remove a file and paste again."
        );
        let files = paths
            .into_iter()
            .map(|path| {
                ensure!(
                    path.is_absolute(),
                    "Clipboard file paths must be local and absolute."
                );
                let path = path
                    .to_str()
                    .context("Clipboard filename is not valid UTF-8")?;
                let response = rode_host_core::files::dispatch(&Request::ReadAttachment {
                    path: path.into(),
                })?;
                attachments::prepare(
                    &response.path,
                    &response.binary.context("Missing attachment contents")?,
                    budget,
                    cancel,
                )
            })
            .collect::<Result<Vec<_>>>()?;
        attachment::validate("", &files)?;
        return Ok(Contents::Files(files));
    }
    match clipboard.get_image() {
        Ok(image) => {
            ensure!(!cancel.load(Ordering::Acquire), "Paste cancelled.");
            let _io = budget.io.lock().unwrap_or_else(|error| error.into_inner());
            ensure!(
                available > 0,
                "Attach at most 8 files per message. Remove a file and paste again."
            );
            let bytes = image
                .width
                .checked_mul(image.height)
                .and_then(|pixels| pixels.checked_mul(4));
            ensure!(
                image.width > 0
                    && image.height > 0
                    && image.width <= crate::images::MAX_DIMENSION as usize
                    && image.height <= crate::images::MAX_DIMENSION as usize
                    && bytes
                        .is_some_and(|bytes| bytes <= crate::images::MAX_DECODED
                            && bytes == image.bytes.len()),
                "Clipboard image exceeds the supported image dimensions or memory budget."
            );
            let _lease = budget.reserve(bytes.unwrap())?;
            let rgba = image::RgbaImage::from_raw(
                image.width as u32,
                image.height as u32,
                image.bytes.into_owned(),
            )
            .context("Invalid clipboard image pixels")?;
            Ok(Contents::Files(vec![attachments::prepare_image(
                "clipboard.png".into(),
                rgba,
            )?]))
        }
        Err(arboard::Error::ContentNotAvailable) => {
            let text = fallback.or_else(|| clipboard.get_text().ok()).context(
                "The clipboard contains no supported image, files or text. Use Attach… to choose a file.",
            )?;
            Ok(Contents::Text(text))
        }
        Err(error) if fallback.is_none() => Err(error).context("Cannot read the clipboard image"),
        Err(_) => Ok(Contents::Text(fallback.unwrap())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers,
        }
    }

    fn waiting(files: &mut attachments::State) -> (State, mpsc::Sender<Result<Contents, String>>) {
        let (tx, reply) = mpsc::channel();
        (
            State {
                composer: Some((
                    egui::ViewportId::ROOT,
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 200.)),
                )),
                pending: Some(Pending {
                    viewport: egui::ViewportId::ROOT,
                    token: files.begin(),
                    events: vec![],
                    reply,
                    cancel: Arc::new(AtomicBool::new(false)),
                }),
                skip_release: true,
                input_frame: None,
            },
            tx,
        )
    }

    #[test]
    fn native_paste_replays_text_and_following_input_once_in_order() {
        let ctx = egui::Context::default();
        let budget = Arc::new(crate::images::Budget::default());
        for modifiers in [egui::Modifiers::COMMAND, egui::Modifiers::NONE] {
            let mut files = attachments::State::default();
            let (mut clipboard, tx) = waiting(&mut files);
            let release = key(Key::V, modifiers);
            let pointer = egui::Event::PointerMoved(egui::pos2(10., 20.));
            let mut raw = egui::RawInput {
                events: vec![
                    release.clone(),
                    pointer.clone(),
                    egui::Event::Text(" after".into()),
                ],
                ..Default::default()
            };
            clipboard.input(&mut raw, true, &mut files, &budget, &ctx);
            assert_eq!(raw.events, [pointer]);
            raw.events.clear();
            let original = "file:///tmp/a%20file.txt\nordinary URL and text λ";
            tx.send(Ok(Contents::Text(original.into()))).unwrap();
            let enter = egui::Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            raw.events.push(enter.clone());
            clipboard.input(&mut raw, true, &mut files, &budget, &ctx);
            assert_eq!(
                raw.events,
                [
                    egui::Event::Paste(original.into()),
                    release,
                    egui::Event::Text(" after".into()),
                    enter
                ]
            );
            assert!(!files.pending);
            assert!(files.files.is_empty());
            assert!(clipboard.pending.is_none());
            assert!(!clipboard.skip_release);
        }
    }

    #[test]
    fn replacement_chats_modals_and_other_windows_cannot_receive_deferred_pastes() {
        let ctx = egui::Context::default();
        let budget = Arc::new(crate::images::Budget::default());
        for replaced in [false, true] {
            let mut files = attachments::State::default();
            let (mut clipboard, tx) = waiting(&mut files);
            clipboard
                .pending
                .as_mut()
                .unwrap()
                .events
                .push(egui::Event::Text("old typing".into()));
            tx.send(Ok(Contents::Files(vec![Attachment::Document {
                name: "private.txt".into(),
                text: "old chat".into(),
            }])))
            .unwrap();
            let mut raw = egui::RawInput {
                events: vec![egui::Event::Text("new typing".into())],
                ..Default::default()
            };
            raw.viewport_id = egui::ViewportId::from_hash_of("other-window");
            clipboard.input(&mut raw, true, &mut files, &budget, &ctx);
            assert_eq!(raw.events, [egui::Event::Text("new typing".into())]);
            assert!(files.files.is_empty());
            raw.viewport_id = egui::ViewportId::ROOT;
            if replaced {
                files.clear();
            } else {
                // The widget may already have lost focus or stopped rendering.
                // A pending reader must still release the attachment send hold.
                clipboard.composer = None;
            }
            clipboard.input(&mut raw, replaced, &mut files, &budget, &ctx);
            assert_eq!(raw.events, [egui::Event::Text("new typing".into())]);
            assert!(files.files.is_empty());
            assert!(!files.pending);
            assert!(clipboard.pending.is_none());
        }
    }

    #[test]
    fn successful_rich_paste_discards_uri_text_and_preserves_the_following_enter() {
        let ctx = egui::Context::default();
        let budget = Arc::new(crate::images::Budget::default());
        let mut files = attachments::State::default();
        let (mut clipboard, tx) = waiting(&mut files);
        let doc = Attachment::Document {
            name: "copied.txt".into(),
            text: "snapshot".into(),
        };
        tx.send(Ok(Contents::Files(vec![doc.clone()]))).unwrap();
        let enter = egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let mut raw = egui::RawInput {
            events: vec![key(Key::V, egui::Modifiers::COMMAND), enter.clone()],
            ..Default::default()
        };
        clipboard.input(&mut raw, true, &mut files, &budget, &ctx);
        assert_eq!(files.files, [doc]);
        assert_eq!(raw.events, [key(Key::V, egui::Modifiers::COMMAND), enter]);
        assert!(!files.pending);
    }

    #[test]
    fn moving_chat_cancels_native_input_and_conversion_without_clearing_existing_files() {
        let mut files = attachments::State::default();
        let existing = Attachment::Document {
            name: "keep.txt".into(),
            text: "existing draft attachment".into(),
        };
        files.files.push(existing.clone());
        let (mut clipboard, tx) = waiting(&mut files);
        let cancel = clipboard.pending.as_ref().unwrap().cancel.clone();
        clipboard.relocate(egui::ViewportId::from_hash_of("detached-chat"), &mut files);
        assert!(cancel.load(Ordering::Acquire));
        assert!(!files.pending);
        assert!(clipboard.pending.is_none());
        assert_eq!(files.files, [existing]);
        assert!(tx.send(Ok(Contents::Text("late".into()))).is_err());
    }

    #[test]
    fn pointer_edits_cancel_a_deferred_paste_without_replaying_input_into_another_field() {
        let ctx = egui::Context::default();
        let budget = Arc::new(crate::images::Budget::default());
        let mut files = attachments::State::default();
        let (mut clipboard, tx) = waiting(&mut files);
        clipboard
            .pending
            .as_mut()
            .unwrap()
            .events
            .push(egui::Event::Text("old typing".into()));
        let click = egui::Event::PointerButton {
            pos: egui::pos2(500., 500.),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        let mut raw = egui::RawInput {
            events: vec![click.clone()],
            ..Default::default()
        };
        clipboard.input(&mut raw, true, &mut files, &budget, &ctx);
        assert_eq!(raw.events, [click]);
        assert!(!files.pending);
        assert!(clipboard.pending.is_none());
        assert!(tx.send(Ok(Contents::Text("late paste".into()))).is_err());
    }

    #[test]
    fn embedded_windows_and_discarded_layout_passes_normalize_input_once_per_frame() {
        let ctx = egui::Context::default();
        let mut clipboard = State::default();
        let mut fresh = 0;
        let output = ctx.run(Default::default(), |ctx| {
            if clipboard.begin_frame(ctx) {
                fresh += 1;
                assert!(!clipboard.begin_frame(ctx));
                ctx.request_discard("test input admission across layout passes");
            }
        });
        assert_eq!(output.platform_output.num_completed_passes, 2);
        assert_eq!(fresh, 1);
        let _ = ctx.run(Default::default(), |ctx| {
            assert!(clipboard.begin_frame(ctx))
        });
    }
}
