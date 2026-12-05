//! Keyboard selection over the explorer's cached flattened directory rows.
//!
//! Expand directories lazily and retain selection by host path across refreshes. Navigation
//! requests existing guarded open actions rather than doing filesystem work from key
//! handling.

use super::*;
use navigation::Pane;
enum TreeIntent {
    List(String),
    Open(String),
    FocusEditor,
}

#[derive(Default)]
/// Explorer keyboard selection, bounded type-ahead prefix and scroll-reveal state.
pub(in crate::app) struct Selection {
    pub path: Option<String>,
    prefix: String,
    typed: Option<Instant>,
    typed_viewport: Option<egui::ViewportId>,
    pub reveal: bool,
    pub scroll: HashMap<egui::ViewportId, (f32, f32)>,
}
impl Selection {
    fn reset_typeahead(&mut self) {
        self.prefix.clear();
        self.typed = None;
    }
}
impl EditorApp {
    /// Handle explorer keys only while its pane owns focus, selecting cached rows
    /// and delegating opens/listings through the ordinary host-aware app paths.
    pub(in crate::app) fn tree_keyboard(&mut self, ctx: &egui::Context) {
        let id = Pane::Explorer.id_in(ctx.viewport_id());
        let focused = ctx.input(|input| input.focused) && ctx.memory(|m| m.has_focus(id));
        if !focused && self.explorer_state.selection.typed_viewport == Some(ctx.viewport_id()) {
            self.explorer_state.selection.reset_typeahead();
        }
        if !focused
            || self.explorer_state.tree_rows.is_empty()
            || egui::Popup::is_any_open(ctx)
            || self.dialog != Dialog::None
            || self.pending.modal()
            || self.workbench_modal()
        {
            return;
        }
        let Some(root) = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.root.clone())
        else {
            return;
        };
        for intent in self.explorer_state.keyboard(ctx, &root, self.show_hidden) {
            match intent {
                TreeIntent::List(path) => self.list(path, ctx),
                TreeIntent::Open(path) => self.open_file(path, ctx),
                TreeIntent::FocusEditor => self.focus_pane(Pane::Editor, ctx),
            }
        }
    }
}

impl State {
    /// Consume keys only after the coordinator has established native pane focus.
    fn keyboard(&mut self, ctx: &egui::Context, root: &str, hidden: bool) -> Vec<TreeIntent> {
        let mut intents = Vec::new();
        let id = Pane::Explorer.id_in(ctx.viewport_id());
        if self.selection.typed_viewport != Some(ctx.viewport_id()) {
            self.selection.reset_typeahead();
            self.selection.typed_viewport = Some(ctx.viewport_id());
        }
        let (events, cancel_focus_move) = ctx.input_mut(|input| {
            // egui computes directional focus before rendering. Its focus lock
            // only takes effect after a full focused frame, so the first arrow
            // after a handoff must also cancel the already queued focus move.
            // Keep a subsequent Tab/modified arrow's ordinary focus behaviour.
            let cancel_focus_move = input
                .events
                .iter()
                .rev()
                .find_map(|event| {
                    if let egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } = event
                        && matches!(
                            key,
                            Key::ArrowUp
                                | Key::ArrowDown
                                | Key::ArrowLeft
                                | Key::ArrowRight
                                | Key::Tab
                                | Key::Escape
                        )
                    {
                        Some(modifiers.is_none() && *key != Key::Tab)
                    } else {
                        None
                    }
                })
                .unwrap_or(false);
            let text = !input.modifiers.ctrl && !input.modifiers.alt && !input.modifiers.command;
            let (owned, remaining) =
                std::mem::take(&mut input.events)
                    .into_iter()
                    .partition(|event| match event {
                        egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } => {
                            modifiers.is_none()
                                && matches!(
                                    key,
                                    Key::ArrowDown
                                        | Key::ArrowUp
                                        | Key::Home
                                        | Key::End
                                        | Key::PageDown
                                        | Key::PageUp
                                        | Key::ArrowLeft
                                        | Key::ArrowRight
                                        | Key::Enter
                                        | Key::Escape
                                )
                        }
                        egui::Event::Text(_) => text,
                        _ => false,
                    });
            input.events = remaining;
            (owned, cancel_focus_move)
        });
        ctx.memory_mut(|m| {
            if cancel_focus_move {
                m.move_focus(egui::FocusDirection::None);
            }
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    tab: false,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
        if !self
            .selection
            .path
            .as_ref()
            .is_some_and(|path| self.tree_rows.iter().any(|row| row.entry.path == *path))
            && let Some(row) = self.tree_rows.first()
        {
            self.selection.reveal |= self.selection.path.is_none();
            self.selection.path = Some(row.entry.path.clone());
        }
        // Process each event against the tree produced by the previous event.
        // Collapsing a parent changes the next Down/Right target even when all
        // keys arrived during one slow native frame.
        for event in events {
            if self.tree_rows.is_empty() {
                break;
            }
            let mut index = self
                .selection
                .path
                .as_ref()
                .and_then(|path| {
                    self.tree_rows
                        .iter()
                        .position(|row| row.entry.path == *path)
                })
                .unwrap_or(0);
            let old = index;
            let entry = self.tree_rows[index].entry.clone();
            let expanded = self.expanded.contains(&entry.path);
            let mut projection_changed = false;
            match event {
                egui::Event::Key { key, .. } => match key {
                    Key::ArrowDown => index = (index + 1).min(self.tree_rows.len() - 1),
                    Key::ArrowUp => index = index.saturating_sub(1),
                    Key::Home => index = 0,
                    Key::End => index = self.tree_rows.len() - 1,
                    Key::PageDown => index = (index + 10).min(self.tree_rows.len() - 1),
                    Key::PageUp => index = index.saturating_sub(10),
                    Key::ArrowLeft => {
                        if entry.dir && expanded {
                            self.expanded.remove(&entry.path);
                            projection_changed = true;
                        } else if let Some(parent) = (0..index)
                            .rev()
                            .find(|i| self.tree_rows[*i].depth < self.tree_rows[index].depth)
                        {
                            index = parent;
                        }
                    }
                    Key::ArrowRight | Key::Enter if entry.dir => {
                        if expanded && key == Key::ArrowRight {
                            if index + 1 < self.tree_rows.len()
                                && self.tree_rows[index + 1].depth > self.tree_rows[index].depth
                            {
                                index += 1;
                            }
                        } else {
                            if expanded {
                                self.expanded.remove(&entry.path);
                            } else {
                                self.expanded.insert(entry.path.clone());
                                if !self.directories.contains_key(&entry.path) {
                                    intents.push(TreeIntent::List(entry.path));
                                }
                            }
                            projection_changed = true;
                        }
                    }
                    Key::Enter => intents.push(TreeIntent::Open(entry.path)),
                    Key::Escape => intents.push(TreeIntent::FocusEditor),
                    _ => {}
                },
                egui::Event::Text(ref text) => {
                    if self
                        .selection
                        .typed
                        .is_none_or(|at| at.elapsed() > Duration::from_millis(800))
                    {
                        self.selection.prefix.clear();
                    }
                    self.selection.typed = Some(Instant::now());
                    if self.selection.prefix.len() + text.len() <= 128 {
                        self.selection.prefix.push_str(&text.to_lowercase());
                    }
                    if let Some(found) = (0..self.tree_rows.len())
                        .map(|n| (index + n) % self.tree_rows.len())
                        .find(|i| {
                            self.tree_rows[*i]
                                .entry
                                .name
                                .to_lowercase()
                                .starts_with(&self.selection.prefix)
                        })
                    {
                        index = found;
                    }
                }
                _ => {}
            }
            self.selection.path = Some(self.tree_rows[index].entry.path.clone());
            self.selection.reveal |= index != old
                || projection_changed
                || matches!(
                    event,
                    egui::Event::Key {
                        key: Key::ArrowLeft | Key::ArrowRight,
                        ..
                    }
                );
            if projection_changed {
                self.tree_dirty = true;
                self.project(root, hidden);
            }
            if matches!(
                event,
                egui::Event::Key {
                    key: Key::Enter | Key::Escape,
                    ..
                }
            ) {
                self.selection.reset_typeahead();
            }
        }
        intents
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expanded_tree() -> State {
        let folder = Entry {
            name: "a-folder".into(),
            path: "/project/a-folder".into(),
            dir: true,
        };
        let child = Entry {
            name: "inside.txt".into(),
            path: "/project/a-folder/inside.txt".into(),
            dir: false,
        };
        let file = Entry {
            name: "b-first.txt".into(),
            path: "/project/b-first.txt".into(),
            dir: false,
        };
        let mut state = State::default();
        state
            .directories
            .insert("/project".into(), vec![folder.clone(), file]);
        state
            .directories
            .insert(folder.path.clone(), vec![child.clone()]);
        state.expanded.insert(folder.path);
        state.selection.path = Some(child.path);
        state.project("/project", false);
        state
    }

    fn pressed(key: Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn first_arrow_after_focus_handoff_stays_in_the_tree() {
        let ctx = egui::Context::default();
        let tree = Pane::Explorer.id();
        let adjacent = egui::Id::new("adjacent-control");
        let mut state = expanded_tree();
        for frame in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600., 300.),
                    )),
                    events: if frame == 2 {
                        vec![pressed(Key::ArrowLeft)]
                    } else {
                        vec![]
                    },
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.interact(
                            egui::Rect::from_min_max(egui::pos2(10., 10.), egui::pos2(100., 290.)),
                            adjacent,
                            egui::Sense::focusable_noninteractive(),
                        );
                        ui.interact(
                            egui::Rect::from_min_max(egui::pos2(150., 10.), egui::pos2(590., 290.)),
                            tree,
                            egui::Sense::focusable_noninteractive(),
                        );
                        if frame < 2 {
                            ctx.memory_mut(|m| {
                                m.request_focus(if frame == 0 { adjacent } else { tree })
                            });
                        }
                        if frame > 0 {
                            state.keyboard(ctx, "/project", false);
                        }
                    });
                },
            );
        }
        assert_eq!(state.selection.path.as_deref(), Some("/project/a-folder"));
        assert_eq!(
            ctx.memory(|m| m.focused()),
            Some(tree),
            "The handled Left key moved focus out of Explorer"
        );
    }

    #[test]
    fn a_batched_parent_collapse_and_next_row_matches_separate_frames() {
        let ctx = egui::Context::default();
        let mut state = expanded_tree();
        let _ = ctx.run(
            egui::RawInput {
                events: vec![
                    pressed(Key::ArrowLeft),
                    pressed(Key::ArrowLeft),
                    pressed(Key::ArrowDown),
                ],
                ..Default::default()
            },
            |ctx| {
                state.keyboard(ctx, "/project", false);
            },
        );
        assert_eq!(
            state.selection.path.as_deref(),
            Some("/project/b-first.txt")
        );
        assert!(!state.expanded.contains("/project/a-folder"));
    }

    #[test]
    fn queued_tree_events_preserve_order_across_projection_changes() {
        for keys in [
            vec![Key::ArrowLeft, Key::ArrowLeft, Key::ArrowDown],
            vec![
                Key::ArrowLeft,
                Key::ArrowLeft,
                Key::ArrowRight,
                Key::ArrowRight,
            ],
            vec![Key::Home, Key::Enter, Key::ArrowDown],
        ] {
            let mut batched = expanded_tree();
            let mut paced = expanded_tree();
            let batch_ctx = egui::Context::default();
            let paced_ctx = egui::Context::default();
            let _ = batch_ctx.run(
                egui::RawInput {
                    events: keys.iter().copied().map(pressed).collect(),
                    ..Default::default()
                },
                |ctx| {
                    batched.keyboard(ctx, "/project", false);
                },
            );
            for key in &keys {
                let _ = paced_ctx.run(
                    egui::RawInput {
                        events: vec![pressed(*key)],
                        ..Default::default()
                    },
                    |ctx| {
                        paced.keyboard(ctx, "/project", false);
                    },
                );
            }
            assert_eq!(batched.selection.path, paced.selection.path, "{keys:?}");
            assert_eq!(batched.expanded, paced.expanded, "{keys:?}");
            assert_eq!(
                batched
                    .tree_rows
                    .iter()
                    .map(|r| &r.entry.path)
                    .collect::<Vec<_>>(),
                paced
                    .tree_rows
                    .iter()
                    .map(|r| &r.entry.path)
                    .collect::<Vec<_>>(),
                "{keys:?}"
            );
        }
    }

    #[test]
    fn tab_and_modified_arrows_remain_available_to_normal_focus_navigation() {
        let ctx = egui::Context::default();
        let mut state = expanded_tree();
        let mut modified = pressed(Key::ArrowDown);
        if let egui::Event::Key { modifiers, .. } = &mut modified {
            modifiers.ctrl = true;
        }
        let events = vec![modified, pressed(Key::Tab)];
        let _ = ctx.run(
            egui::RawInput {
                events: events.clone(),
                ..Default::default()
            },
            |ctx| {
                state.keyboard(ctx, "/project", false);
                assert_eq!(ctx.input(|input| input.events.clone()), events);
            },
        );
        assert_eq!(
            state.selection.path.as_deref(),
            Some("/project/a-folder/inside.txt")
        );
    }

    #[test]
    fn missing_selection_falls_back_and_horizontal_keys_reveal_the_selected_row() {
        let ctx = egui::Context::default();
        let mut state = expanded_tree();
        state.selection.path = Some("/project/removed.txt".into());
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            state.keyboard(ctx, "/project", false);
        });
        assert_eq!(state.selection.path.as_deref(), Some("/project/a-folder"));
        state.selection.path = Some("/project/b-first.txt".into());
        state.selection.reveal = false;
        let _ = ctx.run(
            egui::RawInput {
                events: vec![pressed(Key::ArrowRight)],
                ..Default::default()
            },
            |ctx| {
                state.keyboard(ctx, "/project", false);
            },
        );
        assert_eq!(
            state.selection.path.as_deref(),
            Some("/project/b-first.txt")
        );
        assert!(
            state.selection.reveal,
            "Horizontal navigation must reveal the selected row even at a boundary"
        );
    }

    #[test]
    fn opening_a_file_ends_typeahead_before_an_immediate_new_search() {
        let ctx = egui::Context::default();
        let mut state = State {
            tree_rows: ["b-first.txt", "c-second.txt"]
                .into_iter()
                .map(|name| TreeRow {
                    entry: Entry {
                        name: name.into(),
                        path: format!("/project/{name}"),
                        dir: false,
                    },
                    depth: 0,
                })
                .collect(),
            ..Default::default()
        };
        let _ = ctx.run(egui::RawInput {
            events: vec![egui::Event::Text("b".into()), egui::Event::Key {
                key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default(),
            }],
            ..Default::default()
        }, |ctx| {
            assert!(matches!(&state.keyboard(ctx, "/project", false)[..], [TreeIntent::Open(path)] if path == "/project/b-first.txt"));
        });
        let _ = ctx.run(
            egui::RawInput {
                events: vec![egui::Event::Text("c".into())],
                ..Default::default()
            },
            |ctx| {
                state.keyboard(ctx, "/project", false);
            },
        );
        assert_eq!(
            state.selection.path.as_deref(),
            Some("/project/c-second.txt")
        );
    }
}
