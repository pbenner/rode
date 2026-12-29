//! Agent presentation consumes immutable application facts and returns explicit actions.
//! Rendering can mutate its own chat/composer state but cannot save documents,
//! switch projects or focus another application surface directly.
use super::*;

/// Read-only facts projected by the application before borrowing the agent view.
pub(super) struct Facts<'a> {
    pub model_servers: &'a [rode_runtime_core::service::Info],
    pub palette: theme::Palette,
    pub root: String,
    pub host: String,
    pub environment: &'a controller::Environment,
    pub offline: bool,
    pub unsaved: usize,
    pub modal: bool,
}

/// Explicit user intents applied in the same order as the original UI commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Metadata {
    Account,
    Models,
}

#[derive(Default)]
pub(super) struct Actions {
    pub reopen: bool,
    pub images: Vec<(u64, String)>,
    pub visualizations: Vec<(u64, String, bool)>,
    pub open_file: Option<String>,
    pub model_servers: bool,
    pub undo: bool,
    pub save: bool,
    pub attach: bool,
    pub metadata: Option<Metadata>,
    pub skills: bool,
    pub send: bool,
    pub history: history::Action,
    pub refresh_documents: bool,
    pub running: bool,
    pub recover: Option<bool>,
}

fn mode_detail(environment: &controller::Environment) -> String {
    let plan = &environment.plan;
    if plan.active {
        format!(
            "{} is active. Project tools have {} network access.\n{}{}",
            plan.backend.label(),
            if plan.prefix.iter().any(|arg| arg == "--share-net") {
                "enabled"
            } else {
                "blocked"
            },
            if plan.project_read_only {
                "The project is read only.\n"
            } else {
                ""
            },
            plan.reason
        )
    } else if plan.requested {
        format!(
            "The requested {} sandbox is unavailable; the project is in normal mode. Agent access controls still apply.\n{}",
            plan.backend.label(),
            plan.reason
        )
    } else {
        "No outer project sandbox is active. Agent access controls still apply.".to_owned()
    }
}

impl Agents {
    /// Render cached conversation, approvals, settings and composer state; dispatch
    /// explicit actions only after capturing the current host, policy and source context.
    pub(super) fn render(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        facts: Facts<'_>,
    ) -> Option<Actions> {
        let Facts {
            model_servers,
            palette,
            root,
            host,
            environment,
            offline,
            unsaved,
            modal,
        } = facts;
        let mode = environment.plan.label();
        self.images.begin(&environment.plan.root);
        self.visualizations.begin(
            &environment.plan.root,
            &self.chat.messages,
            !offline && !modal,
        );
        // The chat can be detached from the main project banner. Keep the
        // applied grants and fallback reason reachable in that window too.
        let mode_detail = mode_detail(environment);
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        // A parent may retain a larger minimum width after a resize. Size all
        // chat controls against the visible panel rather than that stale width.
        let rect = rect.intersect(ui.clip_rect());
        if !rect.is_positive() {
            self.visualizations.pause();
            return None;
        }
        if self.authentication.open {
            self.visualizations.pause();
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                if modal {
                    ui.disable();
                }
                self.authentication.ui(ui, palette);
            });
            if !self.authentication.open {
                // Recheck the same host after login, including a login performed
                // externally while the embedded login view was open.
                self.catalog = None;
            }
            return Some(Actions::default());
        }
        // Hover/focus frames extend beyond widget bounds. Keep that paint space
        // inside the panel instead of clipping it at the header or composer.
        let paint_margin = ui.visuals().clip_rect_margin;
        // Give history the full compact panel; retain Stop while a turn is running.
        self.composer.set_attachment_height(self.files.height());
        let answering = self
            .chat
            .prompts
            .front()
            .is_some_and(|p| !p.questions.is_empty());
        if answering {
            // Questions take precedence over a history browser opened while
            // the turn was running. Never hide an outstanding input request.
            self.history_open = false;
            self.browser = None;
        }
        let hide_composer = answering || self.history_open && !self.chat.busy;
        let read_only = environment.plan.project_read_only;
        let isolated = environment.plan.active;
        let footer = footer::Layout::new(
            ui,
            rect.shrink(paint_margin).width(),
            &self.chat,
            self.chat.busy || self.queue.waiting_for_reply() || !self.queue.is_empty(),
        );
        self.composer.set_toolbar_extra(footer.extra);
        let layout = self.composer.layout(
            ui,
            rect.shrink(paint_margin),
            unsaved > 0,
            hide_composer,
            !modal,
        );
        let composer = layout.input;
        let (content, queue_rect) = self
            .queue
            .layout(ui, layout.content, !hide_composer, !modal);
        let mut manage_models = false;
        let mut send = false;
        let mut attach = false;
        let mut stop = false;
        let mut new_chat = false;
        let mut recover = None;
        let mut running = false;
        let mut save = false;
        let mut answer = None;
        let mut use_host_tone = None;
        let mut history_action = history::Action::default();
        let mut undo_last = false;
        let remote = environment.remote.clone();
        self.files.policy = self.chat.attachment_policy(&self.config);
        let agents = self;
        let installing = agents.runtime.installing();
        let runtime_kind = match agents.config.provider {
            Provider::Codex | Provider::Local => Some(crate::bundled::Kind::Codex),
            Provider::Claude | Provider::ClaudeLocal => Some(crate::bundled::Kind::Claude),
            Provider::Acp => None,
        };
        let mut install_requested = None;
        let mut sign_in = None;
        let install_enabled = !offline
            && !agents.authentication.pending()
            && !modal
            && !agents.chat.busy
            && !agents.chat.queue_pending()
            && runtime_kind.is_some_and(|kind| std::env::var_os(kind.bundle_env()).is_none());
        let runtime_available = if let Some(kind) = runtime_kind {
            if offline {
                None
            } else {
                let executable = if kind == crate::bundled::Kind::Claude {
                    &agents.config.claude_program
                } else {
                    &agents.config.codex
                };
                agents.runtime.check(
                    ui,
                    kind,
                    executable,
                    std::path::Path::new(&environment.plan.root),
                    remote.as_ref(),
                )
            }
        } else {
            Some(true)
        };
        // Reuse account/model metadata discovery once when Chat opens.
        // This starts no conversation and avoids a second account-probe worker.
        let discover_metadata = !agents.config.provider.is_local()
            && agents.catalog.is_none()
            && !(agents.chat.controls_match(&agents.config)
                && matches!(
                    agents.chat.account_status(),
                    agent::account::Status::SignedIn | agent::account::Status::NotRequired
                ))
            && !agents.settings
            && runtime_available == Some(true)
            && !offline
            && !modal
            && !installing
            && !agents.authentication.pending()
            && !agents.chat.busy
            && !agents.chat.stopping();
        let mut metadata = discover_metadata.then_some(Metadata::Account);
        let mut discover_skills = false;
        let before = agents.config.clone();
        ui.scope_builder(egui::UiBuilder::new().max_rect(content),|ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(content.expand(paint_margin)));
            let new_chat_enabled = agents.can_start_new_chat();
            let actions = header::show(ui, &mut agents.config, agents.chat.busy, agents.chat.queue_pending(), offline, new_chat_enabled);
            if actions.provider_changed {
                agents.settings = agents.config.provider == Provider::Acp;
                if !agents.config.provider.is_local() { agents.config.model_server.clear(); }
                if agents.config.provider.is_claude() { agents.config.claude_options.remove("model"); }
                agents.arguments = serde_json::to_string(agents.config.acp_arguments()).unwrap_or_else(|_| "[]".into());
                agents.argument_error.clear();
            }
            if actions.settings { agents.settings = !agents.settings; }
            new_chat |= actions.new_chat;
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::Label::new(palette.tag(format!("{host} · {mode}"))).truncate()).on_hover_text(&mode_detail);
                if let Some(undo) = agents.chat.undo_view() {
                    let enabled = !undo.files.is_empty() && !agents.chat.busy && !offline && !modal && unsaved == 0 && !read_only && !agents.history_open && !agents.chat.queue_pending();
                    let reason = if unsaved > 0 { "Save or discard editor changes before undoing agent edits." } else if agents.chat.busy { "Wait for the agent to finish." } else { &undo.reason };
                    let button = ui.add_enabled(enabled, crate::keyboard::Button::new("Undo last edits"))
                        .on_hover_text(format!("Undo all recorded file edits from the last prompt, including repeated edits. Later edits are protected. Unreported changes, including some shell-command edits, are not covered.\n{}", undo.files.join("\n")))
                        .on_disabled_hover_text(reason);
                    ui_probe::button(ui, "agent-undo", &button);
                    ui_probe::value(ui, "agent-undo-revision", &button, &undo.revision.to_string());
                    undo_last = button.clicked();
                }
                let history = ui.add_enabled(!offline && !installing && !answering,crate::keyboard::Button::new("History").selected(agents.history_open)).on_hover_text("Browse saved conversations for this project or other projects on this host");
                ui_probe::button(ui, "agent-history", &history);
                if history.clicked() {
                    agents.history_open = !agents.history_open;
                    if agents.history_open {history_action.refresh=true;} else {agents.browser=None;}
                }
                let running_button = ui.add_enabled(!offline, crate::keyboard::Button::new("Running")).on_hover_text("Reattach or stop background agent sessions on this host");
                ui_probe::button(ui, "agent-running", &running_button);
                if running_button.clicked() { running = true; }
                if agents.reopen.active() { ui.spinner(); }
                let account = authentication::status(agents);
                let account_label = if account == agent::account::Status::Required {Some(account.label())}
                    else if account == agent::account::Status::Unknown && !agents.chat.busy {
                        Some(if agents.catalog.as_ref().is_some_and(agent::controls::Catalog::busy) {"Checking account…"} else {account.label()})
                    } else {None};
                let status = ui.add(egui::Label::new(RichText::new(if agents.reopen.active() { "Reopening last conversation…" } else { account_label.unwrap_or(if agents.chat.status.is_empty() {"Ready to start"} else {&agents.chat.status}) }).size(12.).color(if offline || account == agent::account::Status::Required {palette.error}else{palette.accent})).truncate());
                ui_probe::button(ui, "agent-status", &status);
                if agents.chat.connected() {
                    if let Some(id) = agents.chat.native_id() { ui_probe::value(ui, "agent-native-id", &status, id); }
                    if let Some(id) = agents.chat.conversation_id() { ui_probe::value(ui, "agent-conversation-id", &status, id); }
                }
            });
            ui.add(egui::Label::new(palette.tag(&root)).truncate()).on_hover_text(&root);
            if agents.config.provider.is_local() && !answering {
                ui.add_enabled_ui(!agents.chat.busy && !agents.chat.queue_pending() && !offline, |ui| {
                    controls::model_server(ui, &mut agents.config, model_servers, &crate::sessions::fingerprint(&environment.plan));
                    let manage = crate::keyboard::button(ui, "Manage model servers…");
                    ui_probe::button(ui, "agent-manage-model-servers", &manage);
                    manage_models |= manage.clicked();
                    if agents.config.provider == Provider::Local && agents.config.model_server.is_empty() {
                        ui.label("API base URL");
                        let url = ui.add(crate::keyboard::named("Model server URL", crate::text_edit::TextEdit::singleline(&mut agents.config.local_url).desired_width(f32::INFINITY).char_limit(2048)));
                        ui_probe::button(ui, "agent-local-url", &url);
                        ui.label("Model ID");
                        let model = ui.add(crate::keyboard::named("Installed model name", crate::text_edit::TextEdit::singleline(&mut agents.config.local_model).desired_width(f32::INFINITY).hint_text("Model served by this endpoint").char_limit(256)));
                        ui_probe::button(ui, "agent-local-model", &model);
                    }
                });
            }
            if agents.settings && !answering {
                let frame = layout::settings_frame(palette);
                let height = ((ui.available_height()-90.).clamp(60.,240.) - frame.total_margin().sum().y).max(1.);
                let settings = frame.show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("agent-settings-scroll")
                    .auto_shrink([false, true])
                    .max_height(height).show(ui,|ui| {
                    // Presentation stays editable while the execution controls
                    // below are disabled for an active or queued turn.
                    let activity = crate::keyboard::checkbox(ui, &mut agents.show_completed_tools, "Keep completed tool activity visible")
                        .on_hover_text("Keep finished commands, file changes and tool calls in the conversation. Output remains expandable. This display preference applies to all projects and can change while the agent is working.");
                    ui_probe::button(ui, "agent-show-completed-tools", &activity);
                    if activity.changed() { agents.set_show_completed_tools(agents.show_completed_tools); }
                    let reopen = crate::keyboard::checkbox(ui, &mut agents.reopen_last_conversation, "Automatically reopen the last conversation")
                        .on_hover_text("Reopen the conversation you last had open for this project and agent. Reconnect to a free running chat or restore its history; never take over another window or send a message. This preference applies to all projects.");
                    ui_probe::button(ui, "agent-reopen-last-conversation", &reopen);
                    if reopen.changed() { agents.set_reopen_last_conversation(agents.reopen_last_conversation); }
                    ui.add_enabled_ui(!agents.chat.busy && !agents.chat.queue_pending(),|ui| {
                        if agents.config.provider.is_acp() {
                            let claude = agents.config.provider.is_claude();
                            ui.label(if claude { "Claude executable (auto: discover adapter)" } else { "ACP executable on this host" });
                            let program = if claude { &mut agents.config.claude_program } else { &mut agents.config.acp_program };
                            let executable = ui.add(crate::keyboard::named("Agent executable", crate::text_edit::TextEdit::singleline(program).desired_width(f32::INFINITY).hint_text(if claude { "auto, or /path/to/claude-agent-acp" } else { "agent executable or absolute path" }).char_limit(4096)));
                            ui_probe::button(ui, if claude { "agent-claude-executable" } else { "agent-acp-executable" }, &executable);
                            ui.label("Arguments (JSON array)");
                            if ui.add(crate::keyboard::named("Agent arguments", crate::text_edit::TextEdit::singleline(&mut agents.arguments).desired_width(f32::INFINITY).hint_text("[\"acp\"]").char_limit(16384))).changed() {
                                match serde_json::from_str::<Vec<String>>(&agents.arguments) {
                                    Ok(args) => { *agents.config.acp_arguments_mut()=args; agents.argument_error.clear(); }
                                    Err(_) => agents.argument_error="Use a JSON array of argument strings.".into(),
                                }
                            }
                            if !agents.argument_error.is_empty() { ui.colored_label(palette.error,&agents.argument_error); }
                            ui.label(palette.tag("Agent must provide its own file and command tools."));
                            if claude {
                                if !agents.config.model_server.is_empty() { ui.small("Inference uses the selected managed server. Agent tools stay on the project host. Start and manage servers in Model servers."); }
                                else { ui.add(egui::Label::new("Use Install Claude Code in Chat, then sign in here, or choose an existing ACP adapter. Claude uses your project-host login or ANTHROPIC_API_KEY.").wrap()); }
                                let setup = ui.hyperlink_to("Claude adapter setup", "https://github.com/agentclientprotocol/claude-agent-acp");
                                crate::keyboard::target(ui, "Claude adapter setup", &setup);
                            }
                            if crate::keyboard::small_button(ui, "Reset saved agent controls").clicked() {
                                agents.config.acp_options_mut().clear();
                                agents.queue.clear();
                                agents.chat.disconnect();
                                agents.chat.notice("Agent controls reset. The next message starts a fresh conversation.");
                            }
                        } else {
                            ui.label("Codex executable (auto: discover)");
                            let executable = ui.add(crate::keyboard::named("Codex executable", crate::text_edit::TextEdit::singleline(&mut agents.config.codex).desired_width(f32::INFINITY).hint_text("auto, or /path/to/codex").char_limit(4096))).on_hover_text("Use Install Codex in Chat and sign in from Settings, or choose an installed executable. SSH projects use Codex and credentials on that host.");
                            ui_probe::button(ui, "agent-codex-executable", &executable);
                            ui_probe::value(ui, "agent-codex-executable-value", &executable, &agents.config.codex);
                            if agents.config.provider == Provider::Codex {
                                ui.label("Model (blank: Codex default)");
                                ui.add(crate::keyboard::named("Model", crate::text_edit::TextEdit::singleline(&mut agents.config.model).desired_width(f32::INFINITY).char_limit(256)));
                            }
                        }
                    });
                    if runtime_available == Some(true) {
                        let account_settings = authentication::settings(ui, agents.config.provider,
                            authentication::status(agents),
                            !offline && !modal && !installing && !agents.chat.busy
                                && !agents.chat.stopping() && !agents.chat.queue_pending()
                                && agents.queue.next().is_none() && !agents.queue.waiting_for_reply()
                                && !agents.authentication.pending(), remote.is_some(), agents.catalog.as_ref().is_some_and(agent::controls::Catalog::busy));
                        sign_in = account_settings.sign_in;
                        if account_settings.check { metadata = Some(Metadata::Account); }
                    }
                    ui.label(RichText::new("Agent settings are saved for this project; display and startup preferences apply to all projects. Model and Access controls are below. Executable/provider changes start a new conversation. Use the agent's login or environment for credentials.").small().color(palette.muted));
                });
                });
                ui_probe::button(ui, "agent-settings-panel", &settings.response);
            }
            let account = authentication::status(agents);
            if !agents.config.provider.is_local()
                && (account == agent::account::Status::Required
                    || account == agent::account::Status::Unknown && agents.catalog.as_ref().is_some_and(|catalog| !catalog.busy())) {
                match authentication::notice(ui, palette, agents.config.provider, account,
                    agents.catalog.as_ref().and_then(|catalog| catalog.error.as_deref()),
                    !offline && !modal && !installing && !agents.authentication.pending(), agents.catalog.as_ref().is_some_and(agent::controls::Catalog::busy)) {
                    Some(authentication::NoticeAction::Settings) => agents.settings = true,
                    Some(authentication::NoticeAction::Check) => metadata = Some(Metadata::Account),
                    None => {}
                }
            }
            if let Some(status) = agents.chat.response_style_status(agents.config.personality) {
                let mismatch = matches!(status, agent::response_style::Status::Mismatch { .. });
                let response = ui.add(egui::Label::new(RichText::new(status.message())
                    .small().color(if mismatch { palette.error } else { palette.muted })).wrap().selectable(true));
                ui_probe::button(ui, if mismatch { "agent-tone-mismatch" } else { "agent-tone-pending" }, &response);
                if let agent::response_style::Status::Mismatch { applied, .. } = status {
                    let accept = ui.add_enabled(!agents.chat.busy && !offline && !modal,
                        crate::keyboard::Button::new(format!("Use {} tone", applied.label())));
                    ui_probe::button(ui, "agent-tone-use-host", &accept);
                    if accept.clicked() { use_host_tone = Some(applied); }
                }
            }
            if answering {
                let working = agents.chat.busy;
                let action = agents.chat.edit_answers(|prompt| questions::show(ui, prompt, !offline && !modal, working, palette)).unwrap();
                answer = action.answer;
                stop = action.stop;
                return;
            }
            recover = recovery::ui(ui, &agents.chat, !offline && !modal && !installing, &agents.config);
            if agents.history_open {
                let panel=history::ui(ui,agents.browser.as_ref(),&mut agents.history_filter,!agents.chat.busy && !modal,agents.chat.conversation_id(),&mut agents.history_delete,palette);
                history_action.refresh |= panel.refresh;
                history_action.more=panel.more;
                history_action.scope=panel.scope;
                history_action.resume=panel.resume;
                history_action.running=panel.running;
                history_action.close=panel.close;
                history_action.delete=panel.delete;
                return;
            }
            if let Some(prompt) = agents.chat.prompts.front() {
                egui::Frame::new().fill(palette.inset_fill(palette.raised)).stroke(Stroke::new(1.0_f32,palette.accent)).inner_margin(8).corner_radius(4).show(ui,|ui| {
                    egui::ScrollArea::vertical().id_salt("agent-request").max_height((ui.available_height()*0.65).clamp(60.,200.)).show(ui,|ui| {
                        ui.label(RichText::new(&prompt.title).strong().color(palette.accent));
                        if !prompt.summary.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&prompt.summary).monospace().size(12.)).wrap().selectable(true));
                        }
                        if prompt.questions.is_empty() {
                            crate::keyboard::collapsing(ui, "Details",|ui| { ui.add(egui::Label::new(RichText::new(&prompt.detail).monospace().size(11.)).wrap().selectable(true)); });
                        }
                        ui.horizontal_wrapped(|ui| {
                            for (index, choice) in prompt.choices.iter().enumerate() {
                                let response = crate::keyboard::button(ui, &choice.label);
                                ui_probe::button(ui, &format!("agent-permission-choice-{index}"), &response);
                                if response.clicked() {answer=Some(choice.result.clone());}
                            }
                        });
                    });
                });
            }
            let transcript_height = ui.available_height().max(1.);
            let transcript = egui::ScrollArea::vertical().id_salt("agent-transcript").stick_to_bottom(true).auto_shrink([false,false]).max_height(transcript_height).show(ui,|ui| {
                let setup = runtime_kind.filter(|_| runtime_available != Some(true) || agents.runtime.installing());
                if let Some(kind) = setup {
                    let height = if agents.chat.messages.is_empty() { transcript_height } else { 0. };
                    if agents.runtime.ui(ui, kind, remote.as_ref(), install_enabled, runtime_available, height) {
                        install_requested = Some(kind);
                    }
                } else if agents.chat.messages.is_empty() {
                    ui.add_space(8.);
                    ui.label(RichText::new("Work on this project with an agent").strong());
                    ui.add(egui::Label::new("Ask a question, request a change, or investigate an issue. The agent works in the folder above.").wrap());
                    if agents.config.provider == Provider::Local { ui.add(egui::Label::new("Select a ready model server above, or enter a compatible Responses endpoint and model ID.").wrap()); }
                    else if agents.config.provider == Provider::ClaudeLocal { ui.add(egui::Label::new("Select a ready model server above. Claude Code provides the tools; the selected server runs inference.").wrap()); }
                    else if agents.config.provider == Provider::Claude { ui.add(egui::Label::new("Sign-in options are in Settings if needed. Model, effort and permission choices come from Claude.").wrap()); }
                    else if agents.config.provider == Provider::Acp { ui.add(egui::Label::new("Install and authenticate your agent on this host before sending a message.").wrap()); }
                }
                transcript::show(ui, &agents.chat.messages, agents.chat.busy, agents.show_completed_tools, palette, (&mut agents.images, &mut agents.visualizations));
            });
            let mut gutter = transcript.inner_rect;
            gutter.min.x = (gutter.max.x - 4.).max(gutter.min.x);
            let scroll = ui.interact(gutter, ui.id().with("agent-transcript-scroll"), Sense::hover());
            ui_probe::button(ui, "agent-transcript-scroll", &scroll);
        });
        if queue_rect.is_positive() {
            ui.scope_builder(egui::UiBuilder::new().max_rect(queue_rect), |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(queue_rect.expand(paint_margin)));
                agents.queue.ui(
                    ui,
                    palette,
                    !offline
                        && !modal
                        && !agents.history_open
                        && agents.chat.queue_capacity()
                        && agents
                            .chat
                            .response_style_status(agents.config.personality)
                            .is_none(),
                    !agents.chat.recoverable(),
                );
                agents.flush_queue();
            });
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(composer), |ui| {
            if hide_composer {
                return;
            }
            ui.set_clip_rect(ui.clip_rect().intersect(composer.expand(paint_margin)));
            ui.separator();
            if unsaved > 0 {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{unsaved} unsaved · agent reads disk"))
                            .size(11.)
                            .color(palette.accent),
                    );
                    if crate::keyboard::small_button(ui, "Save all").clicked() {
                        save = true;
                    }
                });
            }
            agents.files.ui(ui, !modal && !offline);
            let id = egui::Id::new("agent-composer");
            let shortcut = text_submit(ui, id, modal || agents.skills.is_open(), &mut agents.composing);
            agents.composer.recall(
                ui, &mut agents.draft, id,
                !modal && !agents.composing,
            );
            let output = composer::editor(ui, &mut agents.draft, id, layout.stretch, footer.extra, palette.inset_fill(palette.background)).inner;
            agents.skills.observe(&agents.draft, &output, if agents.config.provider.is_acp() { '/' } else { '$' }, !offline && !modal && !agents.composing);
            let at_start = output.cursor_range.is_some_and(|range| range.is_empty() && range.primary.index == 0);
            let response = output.response;
            if agents.focus && !modal {
                if ui.memory(|m| m.allows_interaction(ui.layer_id())) {
                    response.request_focus();
                    agents.focus = false;
                } else {
                    ctx.request_repaint();
                }
            }
            agents.clipboard.observe_composer(&response);
            ui_probe::button(ui, "agent-composer", &response);
            crate::keyboard::field_target(ui, "Message", &response);
            if agents.draft.len() <= 64 * 1024 {
                ui_probe::value(ui, "agent-composer-value", &response, &agents.draft);
            }
            if agents.draft.is_empty() {
                ui_probe::button(ui, "agent-composer-empty", &response);
            }
            if agents.config.personality == before.personality
                && agents.chat.response_style_status(agents.config.personality).is_none() {
                ui_probe::button(ui, "agent-tone-ready", &response);
            }
            if at_start {
                ui_probe::button(ui, "agent-composer-at-start", &response);
            }
            if !agents.chat.busy && !agents.chat.work_pending() && !agents.chat.queue_pending()
                && !agents.queue.waiting_for_reply() && agents.queue.is_empty() && !agents.attaching
                && !agents.history_open && !offline && !modal
            {
                ui_probe::button(ui, "agent-idle", &response);
            }
            footer.show(ui, |ui, group| match group {
                footer::Group::Persistence => background::persistence(ui, &mut agents.chat, palette, !offline && !modal),
                footer::Group::Controls => {
                    ui.add_enabled_ui(!agents.chat.busy && !offline, |ui| {
                        if controls::buttons(ui, &mut agents.config, &agents.chat, agents.catalog.as_ref(), read_only, isolated) {
                            metadata = Some(Metadata::Models);
                        }
                    });
                }
                footer::Group::Actions => {
                            let blocker = agents.send_blocker(offline, modal);
                            let enabled = blocker.is_none();
                            let send_button = ui
                                .add_enabled(enabled, crate::keyboard::Button::new(if agents.chat.busy || agents.queue.waiting_for_reply() || !agents.queue.is_empty() { "Queue" } else { "Send" }))
                                .on_hover_text("Enter sends when idle or queues a follow-up while working.\nShift+Enter inserts a new line.")
                                .on_disabled_hover_text(blocker.as_deref().unwrap_or_default());
                            ui_probe::button(ui, "agent-send", &send_button);
                            if send_button.clicked()
                                || (shortcut && enabled && !agents.skills.is_open())
                            {
                                send = true;
                            }
                            if agents.chat.busy {
                                let button = crate::keyboard::button(ui, if agents.chat.stopping() {
                                        "Close process"
                                    } else {
                                        "Stop"
                                    });
                                ui_probe::button(ui, "agent-stop", &button);
                                if button.clicked() { stop = true; }
                            }
                            if !agents.chat.busy
                                && agents.chat.connected()
                                && ui
                                    .add_enabled(!agents.chat.work_pending(), crate::keyboard::Button::new(if agents.chat.persistent() {
                                        "Detach"
                                    } else {
                                        "Disconnect"
                                    }))
                                    .clicked()
                            {
                                if agents.chat.persistent() {
                                    agents.chat.detach();
                                    agents.chat.notice("Agent detached. The next message starts a new conversation.");
                                } else {
                                    agents.chat.disconnect();
                                    agents.chat.notice("Agent disconnected. Choose New chat before sending another message.");
                                }
                                agents.queue.clear();
                            }
                            let attach_button = ui.add_enabled(!offline && !modal && !agents.history_open && !agents.files.pending && agents.files.files.len() < agents.files.policy.files().maximum,
                                crate::keyboard::Button::new("Attach…")).on_hover_text(format!("Attach images, PDF text, or UTF-8 documents, or paste copied files. Files stay with this message, including when queued.\n\n{}", agents.files.policy.describe()));
                            ui_probe::button(ui, "agent-attach", &attach_button);
                            if attach_button.clicked() { attach = true; }
                            let (refresh, inserted) = agents.skills.button(ui, &agents.config, &agents.chat, &mut agents.draft,
                                !offline && !modal && !agents.history_open && !installing);
                            discover_skills |= refresh;
                            if agents.skills.is_open() { agents.composer.finish_older(); }
                            if inserted { agents.composer.reset_recall(); }
                            if ui.available_width() > 100. {
                                let hint = ui.add(
                                    egui::Label::new(palette.tag(if !agents.draft.trim().is_empty() && blocker.is_some() {
                                        blocker.as_deref().unwrap()
                                    } else if agents.composer.waiting_older() { "Loading earlier prompts…" } else { "Enter · Shift+Enter" })).truncate(),
                                )
                                .on_hover_text(blocker.as_deref().unwrap_or("Enter to send; Shift+Enter for a new line. At the start of the message, Up/Down recalls sent messages; Down returns to your draft."));
                                ui_probe::button(ui, if agents.composer.waiting_older() { "agent-prompt-recall-loading" } else { "agent-prompt-recall-ready" }, &hint);
                            }
                }
            });
        });
        if let Some(style) = use_host_tone {
            agents.config.personality = style;
        }
        if let Some(kind) = install_requested {
            match kind {
                crate::bundled::Kind::Codex => agents.config.codex = "auto".into(),
                crate::bundled::Kind::Claude => agents.config.claude_program = "auto".into(),
            }
        }
        if agents.config != before {
            let native_tone_changed = agents.config.provider != Provider::Acp
                && agents.config.personality != before.personality;
            if native_tone_changed && agents.chat.connected() {
                agents.chat.notice("The selected tone applies when you open a new chat or restore a saved chat. The current conversation keeps its existing tone.");
            }
            let refresh_history = native_tone_changed && agents.history_open;
            if !before.same_process(&agents.config) {
                agents.catalog = None;
                agents.skills.clear();
                discover_skills = false;
                metadata = None;
                agents.runtime.reset();
                agents.authentication.reset();
                agents.release_chat();
                agents.completed = 0;
            }
            agents.browser = None;
            agents.history_open = false;
            if agents.config.model() != before.model() {
                agents.config.reasoning_effort.clear();
            }
            agents.save_config();
            // A pure response-style edit must not configure operating modes or
            // revalidate unrelated ACP controls before there is another task.
            let mut execution_before = before;
            execution_before.personality = agents.config.personality;
            let style_only = execution_before == agents.config;
            if (agents.chat.native_id().is_some() || !style_only)
                && let Err(error) = agents.chat.configure_idle(&agents.config)
            {
                agents.queue.pause();
                if !style_only {
                    agents.chat.disconnect();
                }
                agents
                    .chat
                    .notice(&format!("Agent control was not applied: {error}"));
            }
            if refresh_history {
                // Refresh after the configuration edit has retired the browser,
                // so a selected saved chat receives the newly captured tone.
                agents.open_history(environment, ui.ctx());
            }
        }
        if let Some(kind) = install_requested {
            agents.runtime.start(kind, remote, ui.ctx());
        }
        if let Some(choice) = sign_in {
            let launch = agents.launch(environment);
            agents.authentication.start(launch, choice, ui.ctx());
        }
        let refresh = stop && agents.chat.stopping() && agents.chat.busy;
        if new_chat {
            agents.start_new_chat();
        }
        if stop {
            agents.queue.pause();
            if agents.chat.stopping() {
                agents.chat.force_close();
            } else {
                agents.chat.cancel();
            }
        }
        if let Some(answer) = answer
            && let Err(error) = agents.chat.answer(answer)
        {
            agents.chat.notice(&error.to_string());
        }
        Some(Actions {
            // Live discovery can reattach an existing controller without a runnable
            // backend executable. New history connections validate their own startup.
            reopen: agents.reopen_last_conversation
                && !offline
                && !modal
                && !installing
                && !agents.authentication.open
                && !agents.authentication.pending(),
            images: if offline || modal {
                vec![]
            } else {
                agents.images.requests()
            },
            visualizations: agents.visualizations.requests(),
            open_file: agents
                .images
                .open
                .take()
                .or_else(|| agents.visualizations.open.take()),
            model_servers: manage_models,
            undo: undo_last,
            save,
            attach,
            metadata,
            skills: discover_skills,
            send,
            history: history_action,
            refresh_documents: refresh,
            running,
            recover,
        })
    }
}

impl Agents {
    /// Apply a history action without access to document, workspace or session mutation.
    pub(super) fn apply_history(
        &mut self,
        history_action: history::Action,
        environment: &controller::Environment,
        enabled: bool,
        ctx: &egui::Context,
    ) {
        if history_action.close
            || history_action.refresh
            || history_action.more
            || history_action.resume.is_some()
            || history_action.scope.is_some()
            || history_action.delete.is_some()
            || history_action.running
        {
            self.reopen.finish();
        }
        if history_action.close {
            self.browser = None;
            self.history_open = false;
            self.history_delete = None;
        } else if history_action.refresh {
            self.history_delete = None;
            if enabled {
                self.open_history(environment, ctx);
            }
        } else if let Some(browser) = &mut self.browser {
            let result = if let Some(scope) = history_action.scope {
                self.history_delete = None;
                self.history_scope = scope;
                browser.set_scope(scope)
            } else if let Some(selected) = history_action.delete {
                let protected = self
                    .chat
                    .conversation_id()
                    .map(str::to_owned)
                    .into_iter()
                    .collect();
                let id = match &selected {
                    history::Delete::One { id, .. } => Some(id.as_str()),
                    history::Delete::All => None,
                };
                browser.delete(id, protected)
            } else if let Some(id) = history_action.resume {
                browser.resume(&id)
            } else if history_action.more {
                browser.load_more()
            } else {
                Ok(())
            };
            if let Err(error) = result {
                self.chat.notice(&error.to_string());
            }
        }
    }

    /// Account/model discovery uses captured execution authority and no conversation turn.
    pub(super) fn discover_metadata(
        &mut self,
        environment: &controller::Environment,
        request: Metadata,
        ctx: &egui::Context,
    ) {
        // A requested check supersedes previously observed live status. Only a
        // new backend update may override the result, not a replayed snapshot.
        self.chat.take_account_status();
        let context = ctx.clone();
        let wake = Arc::new(move || context.request_repaint());
        if let Some(catalog) = &mut self.catalog
            && catalog.matches(&self.config)
        {
            match request {
                Metadata::Account => catalog.check_account(wake),
                Metadata::Models => catalog.refresh(wake),
            }
        } else {
            self.catalog = Some(agent::controls::discover(self.launch(environment), wake));
        }
    }

    /// Reconnect the current agent view while keeping drafts and queued work with its owner.
    pub(super) fn recover(
        &mut self,
        environment: &controller::Environment,
        fresh: bool,
        ctx: &egui::Context,
    ) {
        let launch = self.launch(environment);
        let context = ctx.clone();
        if let Err(error) =
            self.chat
                .recover(launch, fresh, Arc::new(move || context.request_repaint()))
        {
            self.chat
                .notice(&format!("Agent recovery failed: {error:#}"));
        }
    }
}
