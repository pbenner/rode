//! Explicit answers to app-server questions. The form replaces the composer
//! temporarily; drafts, attachments and queued turns remain owned by the chat.
use super::*;
use crate::agent::protocol::Prompt;

/// Deferred actions keep rendering separate from transport and cancellation.
#[derive(Default)]
pub(super) struct Action {
    pub answer: Option<serde_json::Value>,
    pub stop: bool,
}

/// Keep cursor and IME state attached to a question across host snapshots.
fn answer_id(request: &serde_json::Value, question: &str) -> egui::Id {
    egui::Id::new(("agent-question-answer", request.to_string(), question))
}

/// Fill the available chat space, keeping the actions outside the scroll area.
/// A non-blocking question must not claim that the agent has stopped working.
pub(super) fn show(
    ui: &mut egui::Ui,
    prompt: &mut Prompt,
    enabled: bool,
    working: bool,
    palette: crate::theme::Palette,
) -> Action {
    let mut action = Action::default();
    ui.label(RichText::new(&prompt.title).strong().color(palette.accent));
    let state = ui.add(
        egui::Label::new(if prompt.blocking {
            "The agent is waiting for your answer. Your message draft and queued work are kept."
        } else if working {
            "The agent can continue independent work while you answer. Your message draft is kept."
        } else {
            "The agent has finished this turn. Send your answer to continue the conversation. Your message draft is kept."
        })
        .wrap(),
    );
    ui_probe::button(
        ui,
        if working {
            "agent-question-working"
        } else {
            "agent-question-idle"
        },
        &state,
    );
    let remaining = prompt.questions.iter().filter(|q| !q.answered).count();
    ui.small(if prompt.partial_answers {
        format!("{remaining} unanswered. Send the answers you have; the others remain available.")
    } else {
        format!("Answer all {remaining} remaining questions before sending.")
    });
    ui.small("Enter sends answers · Shift+Enter inserts a new line");
    let editable = enabled && !prompt.sending;
    let mut keyboard_send = false;
    let mut focus_next = prompt
        .questions
        .iter()
        .any(|q| q.answered && ui.memory(|m| m.has_focus(answer_id(&prompt.id, &q.id))));
    let footer = crate::app::layout::control_height(ui) + 2. * ui.spacing().item_spacing.y;
    egui::ScrollArea::vertical()
        .id_salt(("agent-questions", prompt.id.to_string()))
        .auto_shrink([false, false])
        .max_height((ui.available_height() - footer).max(1.))
        .show(ui, |ui| {
            if !prompt.error.is_empty() {
                ui.add(egui::Label::new(RichText::new(&prompt.error).color(palette.error)).wrap());
            }
            ui.add_enabled_ui(editable, |ui| {
                for (index, question) in prompt.questions.iter_mut().enumerate() {
                    if question.answered {
                        continue;
                    }
                    ui.push_id((&prompt.id.to_string(), &question.id), |ui| {
                        egui::Frame::new()
                            .fill(palette.inset_fill(palette.raised))
                            .inner_margin(10)
                            .corner_radius(8)
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                if !question.header.is_empty() {
                                    let response = ui.label(
                                        RichText::new(&question.header)
                                            .small()
                                            .color(palette.muted),
                                    );
                                    ui_probe::button(
                                        ui,
                                        &format!("agent-question-{index}-header"),
                                        &response,
                                    );
                                }
                                ui.add(
                                    egui::Label::new(RichText::new(&question.text).strong()).wrap(),
                                );
                                let mut selected_option = false;
                                for (option_index, option) in question.options.iter().enumerate() {
                                    let selected = question.answer == *option;
                                    let response = ui.add(
                                        crate::keyboard::Button::new(option)
                                            .selected(selected)
                                            .wrap(),
                                    );
                                    ui_probe::button(
                                        ui,
                                        &format!("agent-question-{index}-option-{option_index}"),
                                        &response,
                                    );
                                    if response.clicked() {
                                        question.answer = option.clone();
                                        selected_option = true;
                                    }
                                    if let Some(description) = question
                                        .descriptions
                                        .get(option_index)
                                        .filter(|s| !s.is_empty())
                                    {
                                        let response = ui.add(
                                            egui::Label::new(
                                                RichText::new(description)
                                                    .small()
                                                    .color(palette.muted),
                                            )
                                            .wrap(),
                                        );
                                        ui_probe::button(
                                            ui,
                                            &format!(
                                                "agent-question-{index}-description-{option_index}"
                                            ),
                                            &response,
                                        );
                                    }
                                }
                                ui.label(if question.options.is_empty() {
                                    "Your answer"
                                } else {
                                    "Choose an option or write your own answer"
                                });
                                let id = answer_id(&prompt.id, &question.id);
                                let composing_id = id.with("composing");
                                let mut composing = ui
                                    .data_mut(|data| data.get_temp::<bool>(composing_id))
                                    .unwrap_or(false);
                                keyboard_send |= text_submit(ui, id, !editable, &mut composing);
                                ui.data_mut(|data| data.insert_temp(composing_id, composing));
                                let editor =
                                    crate::text_edit::TextEdit::multiline(&mut question.answer)
                                        .id(id)
                                        .desired_rows(2)
                                        .return_key(egui::KeyboardShortcut::new(
                                            egui::Modifiers::SHIFT,
                                            Key::Enter,
                                        ))
                                        .password(question.secret)
                                        .desired_width(f32::INFINITY)
                                        .char_limit(8192);
                                let mut output = editor.show(ui);
                                let response = output.response;
                                crate::keyboard::field_target(
                                    ui,
                                    &format!("Answer to question {}", index + 1),
                                    &response,
                                );
                                if editable && (selected_option || focus_next) {
                                    response.request_focus();
                                    focus_next = false;
                                    if selected_option {
                                        output.state.cursor.set_char_range(Some(
                                            egui::text::CCursorRange::one(
                                                egui::text::CCursor::new(
                                                    question.answer.chars().count(),
                                                ),
                                            ),
                                        ));
                                        output.state.store(ui.ctx(), id);
                                    }
                                }
                                ui_probe::button(
                                    ui,
                                    &format!("agent-question-{index}-answer"),
                                    &response,
                                );
                            });
                        ui.add_space(6.);
                    });
                }
            });
        });
    ui.horizontal_wrapped(|ui| {
        let result = prompt.answers();
        let send = ui
            .add_enabled(
                enabled && !prompt.sending && result.is_some(),
                crate::keyboard::Button::new(if prompt.sending {
                    "Sending answers…"
                } else {
                    "Send answers"
                }),
            )
            .on_disabled_hover_text(if prompt.sending {
                "Waiting for the agent to acknowledge your answer."
            } else if prompt.partial_answers {
                "Enter an answer or choose an option before sending."
            } else {
                "Answer every question before sending."
            });
        ui_probe::button(ui, "agent-question-send", &send);
        if send.clicked() || keyboard_send && editable {
            action.answer = result;
        }
        let stop = ui
            .add_enabled(
                enabled && (working || !prompt.sending || !prompt.error.is_empty()),
                crate::keyboard::Button::new(if working { "Stop" } else { "Dismiss question" }),
            )
            .on_hover_text(if working {
                "Cancel the questions and stop the current turn."
            } else {
                "Dismiss this question without sending an answer."
            });
        ui_probe::button(ui, "agent-question-stop", &stop);
        action.stop = stop.clicked();
    });
    action
}

#[cfg(test)]
mod tests;
