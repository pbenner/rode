//! Notebook match navigation retains find focus; source editing starts only
//! after leaving the find bar. Match anchors follow cell identities and revisions.
use super::*;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Direction {
    Previous,
    Next,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Hit {
    uid: u64,
    version: u64,
    range: (usize, usize),
}
#[derive(Default)]
pub(super) struct State {
    field: Option<egui::Id>,
    composing: bool,
    query: String,
    case_sensitive: bool,
    current: Option<Hit>,
    attempted: bool,
}
impl State {
    fn invalidate(&mut self) {
        self.current = None;
        self.attempted = false;
    }
    fn query(&mut self, query: &str, sensitive: bool) {
        if self.query != query || self.case_sensitive != sensitive {
            self.invalidate();
            self.query = query.into();
            self.case_sensitive = sensitive;
        }
    }
    pub(super) fn highlight(&self, ctx: &egui::Context, cell: &Cell) -> Option<(usize, usize)> {
        let hit = self
            .current
            .filter(|hit| hit.uid == cell.uid && hit.version == cell.version)?;
        if !self
            .field
            .is_some_and(|id| ctx.memory(|memory| memory.has_focus(id)))
        {
            return None;
        }
        Some((
            cell.source[..hit.range.0].chars().count(),
            cell.source[..hit.range.1].chars().count(),
        ))
    }
    fn step(
        &mut self,
        book: &Notebook,
        active: u64,
        query: &str,
        sensitive: bool,
        direction: Direction,
    ) -> Option<Hit> {
        self.query(query, sensitive);
        self.attempted = !query.is_empty();
        let start = book
            .cells
            .iter()
            .position(|cell| cell.uid == active)
            .unwrap_or(0);
        let anchor = self.current.filter(|hit| {
            book.cells
                .get(start)
                .is_some_and(|cell| cell.uid == hit.uid && cell.version == hit.version)
        });
        self.current = None;
        if query.is_empty() || book.cells.is_empty() {
            return None;
        }
        let count = book.cells.len();
        for offset in 0..=count {
            let at = match direction {
                Direction::Next => (start + offset) % count,
                Direction::Previous => (start + count - offset % count) % count,
            };
            let cell = &book.cells[at];
            let matches = find_matches(&cell.source, query, sensitive);
            let eligible = |range: &&(usize, usize)| {
                offset != 0
                    || anchor.is_none_or(|hit| match direction {
                        Direction::Next => range.0 >= hit.range.1,
                        Direction::Previous => range.1 <= hit.range.0,
                    })
            };
            let range = match direction {
                Direction::Next => matches.iter().find(eligible),
                Direction::Previous => matches.iter().rev().find(eligible),
            };
            if let Some(&range) = range {
                let hit = Hit {
                    uid: cell.uid,
                    version: cell.version,
                    range,
                };
                self.current = Some(hit);
                return Some(hit);
            }
        }
        None
    }
}

impl EditorApp {
    pub(super) fn notebook_find(&mut self, ui: &mut egui::Ui, view: &mut View) {
        ui.horizontal_wrapped(|ui| {
            let id =
                ui.make_persistent_id(("notebook-find", self.documents.active().map(|d| d.id)));
            view.render.find.field = Some(id);
            view.render
                .find
                .query(&self.editor.find, self.editor.case_sensitive);
            let focus = self.editor.find_focus && ui.is_enabled();
            if focus {
                ui.memory_mut(|memory| memory.request_focus(id));
                self.editor.find_focus = false;
                view.render.focus = None;
            }
            // egui releases native focus at the start of an Escape frame.
            // Only the find field's prior focus may close this bar; cell and
            // IME Escape retain their ordinary editing behavior.
            let mut close = ui.is_enabled()
                && ui.memory(|memory| memory.had_focus_last_frame(id))
                && !view.render.find.composing
                && !ui.input(|input| {
                    input
                        .events
                        .iter()
                        .any(|event| {
                            matches!(event, egui::Event::Ime(event) if !matches!(event, egui::ImeEvent::Disabled))
                        })
                })
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape));
            let allowed = crate::keyboard::text_shortcuts_allowed(
                ui,
                id,
                false,
                &mut view.render.find.composing,
            );
            let mut direction = None;

            if allowed {
                ui.input_mut(|input| {
                    input.events.retain(|event| {
                        if let egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } = event
                        {
                            if *key == Key::Enter
                                && (*modifiers == egui::Modifiers::NONE
                                    || *modifiers == egui::Modifiers::SHIFT)
                            {
                                direction = Some(if modifiers.shift {
                                    Direction::Previous
                                } else {
                                    Direction::Next
                                });
                                return false;
                            }
                            if *key == Key::Escape && *modifiers == egui::Modifiers::NONE {
                                close = true;
                                return false;
                            }
                        }
                        true
                    })
                });
            }
            let controls = ["Previous", "Next", "Close"]
                .map(|s| layout::button_width(ui, s))
                .iter()
                .sum::<f32>()
                + 3. * ui.spacing().item_spacing.x
                + 2. * ui.spacing().button_padding.x;
            let response = ui.add(crate::keyboard::named(
                "Find in cell sources…",
                layout::text_input(ui, &mut self.editor.find)
                    .id(id)
                    .return_key(None)
                    .hint_text("Find in cell sources…")
                    .desired_width((ui.available_width() - controls).clamp(80., 280.)),
            ));
            if focus {
                response.request_focus();
            }
            if response.changed() {
                view.render.find.invalidate();
            }
            ui_probe::button(ui, "notebook-find", &response);
            ui_probe::value(ui, "notebook-find-value", &response, &self.editor.find);
            for (step, label, name, hint) in [
                (
                    Direction::Previous,
                    "Previous",
                    "notebook-find-previous",
                    "Previous match · Shift+Enter",
                ),
                (
                    Direction::Next,
                    "Next",
                    "notebook-find-next",
                    "Next match · Enter",
                ),
            ] {
                let button = ui
                    .add_enabled(
                        !self.editor.find.is_empty(),
                        crate::keyboard::Button::new(label),
                    )
                    .on_hover_text(hint);
                ui_probe::button(ui, name, &button);
                if button.clicked() {
                    crate::keyboard::consume_activation(&button);
                    direction = Some(step);
                }
            }
            if let Some(direction) = direction {
                if let Some(hit) = view.render.find.step(
                    &view.book,
                    view.render.active,
                    &self.editor.find,
                    self.editor.case_sensitive,
                    direction,
                ) {
                    let cell = view
                        .book
                        .cells
                        .iter()
                        .find(|cell| cell.uid == hit.uid)
                        .unwrap();
                    view.render.active = hit.uid;
                    view.render.selection = Some((
                        hit.uid,
                        cell.source[..hit.range.0].chars().count(),
                        cell.source[..hit.range.1].chars().count(),
                    ));
                    view.render.reveal = true;
                    view.render.cells.entry(hit.uid).or_default().previewing = false;
                }
                view.render.focus = None;
                response.request_focus();
            }
            if let Some(hit) = view.render.find.current {
                ui_probe::button(
                    ui,
                    &format!(
                        "notebook-find-result:{}:{}:{}",
                        hit.uid, hit.range.0, hit.range.1
                    ),
                    &response,
                );
            } else if view.render.find.attempted {
                let empty = ui.label("No matches");
                ui_probe::button(ui, "notebook-find-empty", &empty);
            }
            let button =
                crate::keyboard::button(ui, "Close").on_hover_text("Close search · Escape");
            ui_probe::button(ui, "notebook-find-close", &button);
            if button.clicked() {
                crate::keyboard::consume_activation(&button);
                close = true;
            }
            if close {
                self.editor.show_find = false;
                self.editor.find_focus = false;
                view.render.find.composing = false;
                view.render.focus = Some(view.render.active);
                view.render.reveal = true;
            }
        });
    }
}
