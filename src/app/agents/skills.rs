//! Searchable backend skills. The picker owns only presentation/discovery state;
//! selection edits the composer and never submits or starts an agent turn.
use super::*;
use egui::text::{CCursor, CCursorRange};
use rode_agent_core::skills::{Entry, List};
use std::ops::Range;

#[derive(Default)]
pub(super) struct State {
    catalog: Option<agent::controls::Catalog>,
    open: bool,
    focus_search: bool,
    filter: String,
    cursor: Option<Range<usize>>,
    composing: bool,
    insert_error: bool,
}

impl State {
    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn poll(&mut self, config: &Config, ctx: &egui::Context) {
        if self
            .catalog
            .as_ref()
            .is_some_and(|catalog| !catalog.matches(config))
        {
            self.clear();
        }
        if let Some(catalog) = &mut self.catalog {
            catalog.poll();
            if catalog.busy() {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
    }

    pub fn discover(&mut self, launch: Launch, ctx: &egui::Context) {
        if launch.config.provider.is_acp()
            || self
                .catalog
                .as_ref()
                .is_some_and(agent::controls::Catalog::busy)
        {
            return;
        }
        let context = ctx.clone();
        let wake = Arc::new(move || context.request_repaint());
        if let Some(catalog) = &mut self.catalog {
            catalog.refresh(wake);
        } else {
            self.catalog = Some(agent::controls::discover_skills(launch, wake));
        }
    }

    /// Remember the editor's character selection before a toolbar click moves focus.
    /// A newly typed invocation prefix opens the same picker as the Skills button.
    pub fn observe(
        &mut self,
        draft: &str,
        output: &egui::text_edit::TextEditOutput,
        prefix: char,
        enabled: bool,
    ) {
        if !enabled {
            self.open = false;
            return;
        }
        if self.open {
            return;
        }
        if let Some(range) = output.cursor_range {
            let range = range.as_sorted_char_range();
            self.cursor = Some(range.clone());
            if output.response.changed()
                && output.response.has_focus()
                && range.is_empty()
                && !output.response.ctx.input(|input| {
                    input
                        .events
                        .iter()
                        .any(|event| matches!(event, egui::Event::Paste(_)))
                })
            {
                let before: String = draft.chars().take(range.start).collect();
                if before.ends_with(prefix)
                    && before.chars().rev().nth(1).is_none_or(char::is_whitespace)
                {
                    self.cursor = Some(range.start.saturating_sub(1)..range.start);
                    self.open = true;
                    self.focus_search = true;
                    self.filter.clear();
                    self.insert_error = false;
                }
            }
        }
    }

    /// Return whether Codex discovery was explicitly requested. ACP commands come
    /// from the live session, including updates restored by its host service.
    pub fn button(
        &mut self,
        ui: &mut egui::Ui,
        config: &Config,
        chat: &Chat,
        draft: &mut String,
        enabled: bool,
    ) -> (bool, bool) {
        let button = ui.add_enabled(enabled, crate::keyboard::Button::new("Skills…"))
            .on_hover_text("Browse this agent's skills and commands. Select one to insert it into your message.");
        ui_probe::button(ui, "agent-skills", &button);
        if !enabled {
            self.open = false;
        } else if button.clicked() {
            self.open = !self.open;
            self.focus_search = self.open;
            self.filter.clear();
            self.insert_error = false;
            if self.open
                && let Some(range) = &mut self.cursor
            {
                *range = invocation_range(
                    draft,
                    range.clone(),
                    if config.provider.is_acp() { '/' } else { '$' },
                );
            }
        }
        let acp = config.provider.is_acp();
        let mut request = self.open && !acp && self.catalog.is_none();
        let empty = List::default();
        let list = if acp && chat.controls_match(config) {
            &chat.skills
        } else if !acp {
            self.catalog
                .as_ref()
                .map(|catalog| &catalog.skills)
                .unwrap_or(&empty)
        } else {
            &empty
        };
        let busy = self
            .catalog
            .as_ref()
            .is_some_and(agent::controls::Catalog::busy);
        let error = self
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.error.as_deref())
            .or(list.error.as_deref());
        let popup_id = ui.make_persistent_id("agent-skills-popup");
        let command = (button.clicked() || self.focus_search || !enabled)
            .then_some(egui::SetOpenCommand::Bool(self.open));
        let mut selected = None;
        let screen = ui.ctx().content_rect();
        let popup_width = (screen.width() - 24.).clamp(1., 480.);
        let left = button.rect.left().clamp(
            screen.left() + 12.,
            (screen.right() - popup_width - 12.).max(screen.left() + 12.),
        );
        let anchor = button
            .rect
            .translate(egui::vec2(left - button.rect.left(), 0.));
        let frame = egui::Frame::popup(ui.style()).inner_margin(12);
        let content_width = (popup_width - frame.total_margin().sum().x).max(1.);
        egui::Popup::from_response(&button)
            .id(popup_id)
            .open_memory(command)
            .anchor(anchor)
            .align(egui::RectAlign::TOP_START)
            .kind(egui::PopupKind::Menu)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(popup_width)
            .frame(frame)
            .layout(egui::Layout::top_down(Align::Min))
            .show(|ui| {
                // Area remembers the loading panel's old size. Let an arriving
                // list grow above the composer instead of retaining that tiny viewport.
                ui.set_max_height(ui.ctx().content_rect().height() * 0.6);
                ui.set_width(content_width);
                ui.spacing_mut().item_spacing.y = 8.;
                let header = ui.horizontal(|ui| {
                    ui.strong(if acp { "Skills and commands" } else { "Skills" });
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if !acp {
                            let refresh = ui
                                .add_enabled(!busy, crate::keyboard::Button::new("Refresh"))
                                .on_hover_text("Reload skills from the project host.")
                                .on_disabled_hover_text("Loading skills…");
                            ui_probe::button(ui, "agent-skills-refresh", &refresh);
                            request |= refresh.clicked();
                        }
                        if busy {
                            ui.spinner();
                        }
                    });
                });
                ui_probe::button(ui, "agent-skills-header", &header.response);
                let search_id = ui.make_persistent_id("agent-skills-search");
                let enter = crate::keyboard::text_submit(ui, search_id, false, &mut self.composing);
                let search = ui.add(
                    layout::text_input(ui, &mut self.filter)
                        .id(search_id)
                        .hint_text("Search by name or description…")
                        .desired_width(f32::INFINITY),
                );
                ui_probe::button(ui, "agent-skills-search", &search);
                crate::keyboard::field_target(ui, "Search skills", &search);
                if self.focus_search {
                    search.request_focus();
                    self.focus_search = false;
                }
                if let Some(error) = error {
                    let response = ui.add(egui::Label::new(error).wrap());
                    ui_probe::button(ui, "agent-skills-error", &response);
                }
                if self.insert_error {
                    let response = ui.add(
                        egui::Label::new(
                            "This message is too long to insert the skill. Shorten it first.",
                        )
                        .wrap(),
                    );
                    ui_probe::button(ui, "agent-skills-insert-error", &response);
                }
                let status = if busy || request {
                    Some(("agent-skills-loading", "Loading skills…"))
                } else if error.is_some() {
                    None
                } else if list.unsupported {
                    Some((
                        "agent-skills-unsupported",
                        "This agent does not support listing skills.",
                    ))
                } else if !list.loaded && error.is_none() {
                    Some((
                        "agent-skills-unavailable",
                        if acp && !chat.connected() {
                            "Start a conversation to see this agent's skills and commands."
                        } else {
                            "This agent has not advertised skills or commands."
                        },
                    ))
                } else if list.loaded && list.entries.is_empty() {
                    Some((
                        "agent-skills-empty",
                        "No skills are available for this project.",
                    ))
                } else {
                    None
                };
                if let Some((id, status)) = status {
                    let response = ui.add(egui::Label::new(status).wrap());
                    ui_probe::button(ui, id, &response);
                }
                let query = self.filter.to_lowercase();
                let entries: Vec<_> = list
                    .entries
                    .iter()
                    .filter(|entry| {
                        [&entry.name, &entry.label, &entry.description, &entry.scope]
                            .iter()
                            .any(|text| text.to_lowercase().contains(&query))
                    })
                    .collect();
                if enter && let Some(entry) = entries.first() {
                    selected = Some(entry.invocation.clone());
                }
                if entries.is_empty() && !list.entries.is_empty() {
                    ui.label("No matching skills.");
                }
                let rows = egui::ScrollArea::vertical()
                    .id_salt("agent-skills-list")
                    .max_height((ui.ctx().content_rect().height() * 0.45).min(360.))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 2.;
                        for entry in entries {
                            let response = ui
                                .push_id((&entry.invocation, &entry.path), |ui| {
                                    skill_row(ui, entry)
                                })
                                .inner;
                            ui_probe::button(
                                ui,
                                &format!("agent-skill:{}", entry.invocation),
                                &response,
                            );
                            if response.clicked() {
                                selected = Some(entry.invocation.clone());
                            }
                        }
                    });
                let bounds = ui.interact(
                    rows.inner_rect,
                    ui.id().with("skills-list-bounds"),
                    Sense::hover(),
                );
                ui_probe::button(ui, "agent-skills-list", &bounds);
                ui.separator();
                let hint = ui.add(
                    egui::Label::new(
                        egui::RichText::new("Enter to insert · Esc to close")
                            .small()
                            .weak(),
                    )
                    .truncate(),
                );
                ui_probe::button(ui, "agent-skills-footer", &hint);
                if acp {
                    hint.on_hover_text(
                        "This list updates automatically with the current conversation.",
                    );
                }
            });
        let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
        if self.open && !open && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            ui.memory_mut(|memory| memory.request_focus(egui::Id::new("agent-composer")));
        }
        self.open = open;
        let mut inserted = false;
        if let Some(invocation) = selected {
            let count = draft.chars().count();
            let range = self.cursor.clone().unwrap_or(count..count);
            if let Some(cursor) = insert(draft, range, &invocation) {
                let id = egui::Id::new("agent-composer");
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                    state
                        .cursor
                        .set_char_range(Some(CCursorRange::one(CCursor::new(cursor))));
                    state.store(ui.ctx(), id);
                }
                ui.memory_mut(|memory| memory.request_focus(id));
                inserted = true;
                self.open = false;
                egui::Popup::close_id(ui.ctx(), popup_id);
                self.insert_error = false;
            } else {
                self.insert_error = true;
            }
        }
        (request, inserted)
    }
}

/// One full-width target contains both the skill title and its description.
/// Scope occupies a trailing column; long text elides without widening the popup.
fn skill_row(ui: &mut egui::Ui, entry: &Entry) -> egui::Response {
    let width = ui.available_width();
    let mut frame = egui::Frame::new()
        .corner_radius(ui.visuals().widgets.hovered.corner_radius)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .begin(ui);
    let content = &mut frame.content_ui;
    content.set_width((width - 20.).max(1.));
    content.spacing_mut().item_spacing = egui::vec2(8., 4.);
    content.horizontal(|ui| {
        let scope = match entry.scope.as_str() {
            "repo" => "Project",
            "user" => "User",
            "system" => "System",
            "admin" => "Admin",
            other => other,
        };
        let scope_width = if scope.is_empty() {
            0.
        } else {
            let font = egui::TextStyle::Small.resolve(ui.style());
            ui.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(scope.into(), font, ui.visuals().weak_text_color())
                    .size()
                    .x
            })
            .min(ui.available_width() * 0.3)
                + ui.spacing().item_spacing.x
        };
        let title_width = (ui.available_width() - scope_width).max(1.);
        let title = ui
            .allocate_ui_with_layout(
                egui::vec2(title_width, ui.text_style_height(&egui::TextStyle::Body)),
                egui::Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(title_width);
                    ui.add(
                        egui::Label::new(egui::RichText::new(&entry.invocation).strong())
                            .truncate()
                            .selectable(false),
                    )
                },
            )
            .inner;
        ui_probe::button(
            ui,
            &format!("agent-skill-title:{}", entry.invocation),
            &title,
        );
        if !scope.is_empty() {
            let scope = ui.add(
                egui::Label::new(egui::RichText::new(scope).small().weak())
                    .truncate()
                    .selectable(false),
            );
            ui_probe::button(
                ui,
                &format!("agent-skill-scope:{}", entry.invocation),
                &scope,
            );
        }
    });
    if !entry.description.is_empty() {
        let description = content.add(
            egui::Label::new(egui::RichText::new(&entry.description).small().weak())
                .truncate()
                .selectable(false),
        );
        ui_probe::button(
            content,
            &format!("agent-skill-description:{}", entry.invocation),
            &description,
        );
    }
    let rect = frame.frame.outer_rect(frame.content_ui.min_rect());
    let response = ui
        .interact(
            rect,
            ui.id().with("skill-row"),
            crate::keyboard::button_sense(ui, &entry.invocation, Sense::click()),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!(
            "{}\n{}\n{}\n{}",
            entry.label, entry.description, entry.hint, entry.path
        ));
    if response.hovered() || response.has_focus() || response.is_pointer_button_down_on() {
        frame.frame.fill = ui.style().interact(&response).weak_bg_fill;
    }
    frame.end(ui);
    crate::theme::button_focus(ui, &response, None);
    crate::keyboard::target(ui, &entry.invocation, &response);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &entry.invocation)
    });
    response
}

/// Replace an existing invocation token when reopening the picker at its end.
/// Ordinary prose, paths and a user's explicit selection retain their exact range.
fn invocation_range(draft: &str, range: Range<usize>, prefix: char) -> Range<usize> {
    if !range.is_empty() {
        return range;
    }
    let before: Vec<_> = draft.chars().take(range.start).collect();
    let start = before
        .iter()
        .rposition(|c| c.is_whitespace())
        .map_or(0, |i| i + 1);
    if before.get(start) == Some(&prefix)
        && before[start + 1..]
            .iter()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
    {
        start..range.end
    } else {
        range
    }
}

/// Insert at a character selection, retaining surrounding Unicode and word boundaries.
fn insert(draft: &mut String, range: Range<usize>, invocation: &str) -> Option<usize> {
    let start = draft
        .char_indices()
        .nth(range.start)
        .map_or(draft.len(), |(byte, _)| byte);
    let end = draft
        .char_indices()
        .nth(range.end)
        .map_or(draft.len(), |(byte, _)| byte);
    let before = &draft[..start];
    let after = &draft[end..];
    let leading = before.chars().last().is_some_and(|c| !c.is_whitespace());
    let trailing = after.chars().next().is_none_or(|c| !c.is_whitespace());
    let replacement = format!(
        "{}{invocation}{}",
        if leading { " " } else { "" },
        if trailing { " " } else { "" }
    );
    if draft.len() - (end - start) + replacement.len() > agent::PROMPT_LIMIT {
        return None;
    }
    let cursor = before.chars().count() + replacement.chars().count() + usize::from(!trailing);
    draft.replace_range(start..end, &replacement);
    Some(cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batched_invocation_prefix_and_enter_open_the_picker_without_sending() {
        let ctx = egui::Context::default();
        let mut agents = Agents::load(None);
        agents.config.provider = Provider::Acp;
        let environment = controller::Environment {
            key: "local /project".into(),
            plan: crate::sandbox::Plan {
                root: "/project".into(),
                ..Default::default()
            },
            remote: None,
            python: "off".into(),
            has_project: true,
        };
        let mut frame = |events| {
            let mut action = None;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900., 900.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        action = agents.render(
                            ui,
                            ctx,
                            view::Facts {
                                model_servers: &[],
                                palette: theme::Palette::default(),
                                root: "/project".into(),
                                host: "Local".into(),
                                environment: &environment,
                                offline: false,
                                unsaved: 0,
                                modal: false,
                            },
                        );
                    });
                },
            );
            action.unwrap()
        };
        frame(vec![]);
        frame(vec![]);
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("agent-composer")));
        let action = frame(vec![
            egui::Event::Text("/".into()),
            egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        assert!(!action.send);
        assert!(agents.skills.is_open());
        assert!(
            egui::Popup::is_any_open(&ctx),
            "Other chat shortcuts did not see the picker"
        );
        assert_eq!(agents.draft, "/");
    }

    #[test]
    fn skill_insertion_preserves_unicode_selection_and_existing_prompt_text() {
        for (draft, range, expected, cursor) in [
            ("", 0..0, "$review ", 8),
            ("🦀 $", 2..3, "🦀 $review ", 10),
            ("Run OLD against café", 4..7, "Run $review against café", 12),
            ("🦀 instructions", 0..0, "$review 🦀 instructions", 8),
        ] {
            let mut draft = draft.to_owned();
            assert_eq!(insert(&mut draft, range, "$review"), Some(cursor));
            assert_eq!(draft, expected);
        }
        let mut draft = "x".repeat(agent::PROMPT_LIMIT);
        let original = draft.clone();
        assert!(insert(&mut draft, 1..1, "$review").is_none());
        assert_eq!(draft, original, "An oversized insertion changed the draft");
    }

    #[test]
    fn reopening_a_partial_invocation_replaces_its_prefix_without_touching_prose_or_paths() {
        for (text, caret, prefix, expected) in [
            ("$", 1, '$', 0..1),
            ("🦀 $speckit", 10, '$', 2..10),
            ("/speckit", 8, '/', 0..8),
            ("Use prose", 9, '$', 9..9),
            ("/home/file", 10, '/', 10..10),
        ] {
            assert_eq!(invocation_range(text, caret..caret, prefix), expected);
        }
        assert_eq!(invocation_range("$review", 1..4, '$'), 1..4);
    }
}
