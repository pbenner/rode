//! Project-scoped agent chat and preferences. Processes/transcripts are kept
//! out of app preferences; authentication remains with the installed agent.
//! The completed-tool display preference is desktop-wide and stored separately
//! from the host/project execution configuration; changing it cannot relaunch
//! a controller or change the agent's retained conversation.
//!
//! Chat checks provider account/model metadata without starting a conversation.
//! A submitted message, explicit History or automatic reopening starts a conversation
//! process. Workspace/settings/feature changes stop the old process; approvals remain
//! bounded by the enclosing sandbox. Replies may refresh clean disk-backed documents
//! but never overwrite dirty buffers.
use super::*;
use crate::agent::{
    self, Config, Launch, Preferences, Provider,
    protocol::{Chat, Role},
};
use crate::keyboard::text_submit;
#[cfg(test)]
use serde_json::json;
pub(super) mod attachments;
mod authentication;
mod background;
mod clipboard;
mod composer;
mod controller;
mod controls;
mod footer;
mod header;
mod history;
mod images;
mod message;
mod prompt_recall;
mod questions;
mod queue;
mod recovery;
mod reopen;
mod runtime;
mod skills;
mod splitter;
mod transcript;
mod view;
mod visualizations;

/// Window-owned chat presentation, host-keyed configuration and disposable backend views.
/// Only bounded settings enter preferences; live transcripts and queued attachments
/// belong to the controller, and retired views retain unfinished lifetime acknowledgements.
pub(super) struct Agents {
    pub chat: Chat,
    catalog: Option<agent::controls::Catalog>,
    preferences: Preferences,
    config: Config,
    key: String,
    draft: String,
    draft_private: bool,
    composing: bool,
    composer: composer::State,
    skills: skills::State,
    queue: queue::Queue,
    pub(super) files: attachments::State,
    pub(super) images: images::State,
    pub(super) visualizations: visualizations::State,
    clipboard: clipboard::State,
    arguments: String,
    argument_error: String,
    settings: bool,
    /// Desktop-wide `agent_show_completed_tools` preference, defaulting to false.
    /// Separate from Config so active work can change presentation without a
    /// backend configuration request, restart or host/project preference edit.
    show_completed_tools: bool,
    /// Write the display scalar only after an explicit choice in this window.
    /// Serializing an untouched default could overwrite a newer window's edit.
    show_completed_tools_edited: bool,
    /// Desktop-wide startup choice; backend history remains on its original host.
    reopen_last_conversation: bool,
    /// Preserve another window's edit until this window explicitly changes the option.
    reopen_last_conversation_edited: std::cell::Cell<bool>,
    reopen: reopen::State,
    pending: bool,
    pub focus: bool,
    completed: u64,
    undo_revision: u64,
    local_root: String,
    browser: Option<agent::history::Browser>,
    history_open: bool,
    history_filter: String,
    history_scope: agent::history::Scope,
    history_delete: Option<history::Delete>,
    runtime: runtime::Runtime,
    authentication: authentication::State,
    running: background::Running,
    retired: Vec<Chat>,
    attaching: bool,
    prompt_reader: Option<agent::prompt_history::Reader>,
    prompt_reader_failed: bool,
}
impl Agents {
    pub(in crate::app) fn model_server_picker_visible(&self) -> bool {
        self.config.provider.is_local()
    }
    /// Restore a bounded host/project configuration map and the global display
    /// choice. Initialize inert chat/history/setup views without starting work.
    pub(super) fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        let mut preferences: Preferences = storage
            .and_then(|s| s.get_string("agent_preferences"))
            .filter(|s| s.len() <= 256 * 1024)
            .and_then(|s| serde_json::from_str::<Preferences>(&s).ok())
            .filter(|p| p.len() <= 128)
            .unwrap_or_default();
        for config in preferences.values_mut() {
            config.migrate_provider();
        }
        Self {
            chat: Chat::default(),
            catalog: None,
            preferences,
            config: Config::default(),
            key: String::new(),
            draft: String::new(),
            draft_private: false,
            composing: false,
            composer: composer::State::default(),
            skills: skills::State::default(),
            queue: queue::Queue::default(),
            files: attachments::State::default(),
            images: images::State::default(),
            visualizations: visualizations::State::default(),
            clipboard: Default::default(),
            arguments: "[]".into(),
            argument_error: String::new(),
            settings: false,
            show_completed_tools: storage
                .and_then(|s| s.get_string("agent_show_completed_tools"))
                .as_deref()
                == Some("true"),
            show_completed_tools_edited: false,
            reopen_last_conversation: storage
                .and_then(|s| s.get_string("agent_reopen_last_conversation"))
                .as_deref()
                != Some("false"),
            reopen_last_conversation_edited: std::cell::Cell::new(false),
            reopen: reopen::State::load(storage),
            pending: false,
            focus: false,
            completed: 0,
            undo_revision: 0,
            browser: None,
            history_open: false,
            history_filter: String::new(),
            history_scope: agent::history::Scope::Project,
            history_delete: None,
            runtime: runtime::Runtime::default(),
            authentication: authentication::State::default(),
            running: Default::default(),
            retired: vec![],
            attaching: false,
            prompt_reader: None,
            prompt_reader_failed: false,
            local_root: std::env::current_dir()
                .unwrap_or_else(|_| files::expand_home("~"))
                .to_string_lossy()
                .into(),
        }
    }
    /// Save bounded configuration and conversation references plus global display
    /// and startup choices, excluding transcripts, credentials and live jobs.
    pub(super) fn store(&self, storage: &mut dyn eframe::Storage) {
        self.reopen.store(storage);
        if self.reopen_last_conversation_edited.replace(false) {
            storage.set_string(
                "agent_reopen_last_conversation",
                self.reopen_last_conversation.to_string(),
            );
        }
        if self.show_completed_tools_edited {
            storage.set_string(
                "agent_show_completed_tools",
                self.show_completed_tools.to_string(),
            );
        }
        if let Ok(data) = serde_json::to_string(&self.preferences) {
            storage.set_string("agent_preferences", data);
        }
    }
    /// Record an explicit display choice, including resetting an implicit false
    /// default. Execution settings and the running conversation stay untouched.
    fn set_show_completed_tools(&mut self, enabled: bool) {
        self.show_completed_tools = enabled;
        self.show_completed_tools_edited = true;
        self.pending = true;
    }
    /// Startup preferences do not reconfigure a working agent.
    fn set_reopen_last_conversation(&mut self, enabled: bool) {
        self.reopen_last_conversation = enabled;
        self.reopen_last_conversation_edited.set(true);
        self.pending = true;
        if enabled {
            self.reopen.reset_attempt();
        } else {
            self.cancel_reopen();
        }
    }
    /// Record the current host/project configuration while keeping the saved map within
    /// its entry and serialized-byte budgets; mark the preference write pending.
    fn save_config(&mut self) {
        if !self.key.is_empty() {
            self.preferences
                .insert(self.key.clone(), self.config.clone());
            while self.preferences.len() > 128
                || serde_json::to_vec(&self.preferences).is_ok_and(|v| v.len() > 256 * 1024)
            {
                let key = self
                    .preferences
                    .keys()
                    .find(|key| *key != &self.key)
                    .cloned();
                if let Some(key) = key {
                    self.preferences.remove(&key);
                } else {
                    break;
                }
            }
            self.pending = true;
        }
    }
    /// Transfer pending queue edits to a hosted chat while transport capacity permits.
    /// Remove a command only after it is accepted; failures remain visible and retryable.
    fn flush_queue(&mut self) {
        if !self.queue.hosted() {
            return;
        }
        while self.chat.queue_capacity() {
            let Some(operation) = self.queue.command().cloned() else {
                break;
            };
            if agent::response_style::requires_confirmation(&operation)
                && self
                    .chat
                    .response_style_status(self.config.personality)
                    .is_some()
            {
                break;
            }
            match self.chat.queue_action(operation) {
                Ok(()) => self.queue.command_sent(),
                Err(error) => {
                    self.chat
                        .notice(&format!("Queue changes were not saved: {error:#}"));
                    break;
                }
            }
        }
    }
    /// New chat must not replace a working controller or an unfinished Stop.
    fn can_start_new_chat(&self) -> bool {
        !self.chat.busy && !self.chat.stopping()
    }

    /// Reset an idle conversation without starting a backend. Recheck here so
    /// a stale UI action cannot bypass the disabled header control.
    fn start_new_chat(&mut self) -> bool {
        if !self.can_start_new_chat() {
            return false;
        }
        self.cancel_reopen();
        self.pending |= self.reopen.forget_current();
        self.browser = None;
        self.history_open = false;
        self.replace_chat();
        self.completed = 0;
        self.focus = true;
        true
    }

    /// Release the old conversation view and invalidate pending composer attachment reads.
    fn replace_chat(&mut self) {
        self.release_chat();
        self.files.clear();
    }
    /// Flush queued edits before dropping presentation state; retain a retiring chat
    /// while startup or lifetime work still requires acknowledgement.
    fn release_chat(&mut self) {
        self.images.clear();
        self.visualizations.clear();
        self.flush_queue();
        self.composer.clear_history();
        self.prompt_reader = None;
        self.prompt_reader_failed = false;
        self.queue.clear();
        let old = std::mem::take(&mut self.chat);
        if old.work_pending() {
            old.cancel_startup_for_exit();
            self.retired.push(old);
        }
        self.attaching = false;
    }
}

impl EditorApp {
    /// Rich paste is scoped to the visible, focused chat owner and the desktop
    /// clipboard, independently of the project's SSH transport or sandbox policy.
    pub(super) fn agent_clipboard_input(&mut self, ctx: &egui::Context) {
        self.agents.files.policy = self.agents.chat.attachment_policy(&self.agents.config);
        let owner = if ctx.embed_viewports() {
            egui::ViewportId::ROOT
        } else {
            self.tool_viewport(ToolTab::Panel(Panel::Agent))
        };
        self.agents
            .clipboard
            .relocate(owner, &mut self.agents.files);
        if ctx.viewport_id() != owner || !self.agents.clipboard.begin_frame(ctx) {
            return;
        }
        let enabled = self.feature(crate::extensions::Feature::Agents)
            && self.panel_visible(Panel::Agent)
            && ctx.memory(|memory| memory.has_focus(egui::Id::new("agent-composer")))
            && !egui::Popup::is_any_open(ctx)
            && self.dialog == Dialog::None
            && !self.pending.modal()
            && !self.workbench_modal()
            && !self.agents.history_open
            && !self
                .agents
                .chat
                .prompts
                .front()
                .is_some_and(|prompt| !prompt.questions.is_empty());
        // Immediate viewports bypass eframe's raw-input hook. Use this same
        // boundary inside each viewport's pass, while its focus state is valid.
        let viewport = ctx.viewport_id();
        let mut raw = ctx.input_mut(|input| egui::RawInput {
            viewport_id: viewport,
            events: std::mem::take(&mut input.events),
            modifiers: input.modifiers,
            focused: input.focused,
            ..Default::default()
        });
        self.agents.clipboard.input(
            &mut raw,
            enabled,
            &mut self.agents.files,
            &self.image_budget,
            ctx,
        );
        ctx.input_mut(|input| input.events = raw.events);
        // Native paste has already left egui's event list. Keep an older-page
        // jump from replacing its draft/caret while the clipboard is pending.
        if self.agents.clipboard.busy() {
            self.agents.composer.finish_older();
        }
    }

    /// Derive the execution root, display host and configuration key from the selected
    /// workspace; SSH configuration participates in the key to separate transport contexts.
    fn agent_location(&self) -> (String, String, String) {
        let root = self
            .workspace
            .as_ref()
            .map(|w| w.root.clone())
            .unwrap_or_else(|| self.agents.local_root.clone());
        let host = self
            .workspace
            .as_ref()
            .and_then(|w| w.remote.as_ref())
            .map(|r| {
                format!(
                    "SSH {}{}",
                    r.profile.endpoint(),
                    if r.profile.port.is_empty() {
                        String::new()
                    } else {
                        format!(":{}", r.profile.port)
                    }
                )
            })
            .unwrap_or_else(|| "LOCAL".into());
        let key = serde_json::to_string(&(
            host.as_str(),
            &root,
            self.workspace
                .as_ref()
                .and_then(|w| w.remote.as_ref())
                .map(|r| r.profile.config.as_str())
                .unwrap_or_default(),
        ))
        .unwrap_or_default();
        (root, host, key)
    }

    /// Apply cross-domain effects returned by the agent owner, then admit queued sends.
    pub(super) fn poll_agents(&mut self, ctx: &egui::Context) {
        let environment = self.agent_environment();
        let visible = self.panel_visible(Panel::Agent);
        let effects = self.agents.poll(
            &environment,
            visible,
            self.dialog == Dialog::AgentSessions,
            ctx,
        );
        for error in effects.failures {
            self.abort_lifecycle(error, ctx);
        }
        if effects.refresh_documents {
            self.reload_clean_documents(ctx);
        }
        self.agents.flush_queue();
        self.dispatch_agent_queue(ctx);
        self.agents.schedule_poll(ctx);
    }

    /// Invalidate discovery/queue state and disconnect the current controller after project settings change.
    pub(super) fn stop_project_agent(&mut self) {
        self.agents.stop_project()
    }

    /// Release the current conversation on a context change while retaining pending cleanup work.
    pub(super) fn leave_project_agent(&mut self) {
        self.agents.leave_project()
    }

    /// Clean exit lets owned setup workers release temporary files and locks.
    pub(super) fn cancel_agent_installation(&mut self) {
        self.agents.cancel_installation()
    }

    /// Include setup, confirmed background mutations and current/retired chat lifetime
    /// work when deciding whether normal application exit must wait.
    pub(super) fn agent_installation_pending(&self) -> bool {
        self.agents.installation_pending()
    }

    /// Queue changed configuration preferences and a storage flush, reporting unavailable storage.
    pub(super) fn persist_agent_preferences(
        &mut self,
        storage: Option<&mut (dyn eframe::Storage + 'static)>,
    ) {
        if !self.agents.pending {
            return;
        }
        self.agents.pending = false;
        if let Some(storage) = storage {
            self.agents.store(storage);
            storage.flush();
        } else {
            self.notify(
                "Agent settings applied, but preference storage is unavailable.",
                true,
            );
        }
    }

    /// Project immutable UI facts, render the agent owner, then apply cross-domain actions in order.
    pub(super) fn agent_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.agents.visualizations.enabled = self.feature(crate::extensions::Feature::Html);
        self.agents.visualizations.network_allowed = self
            .workspace
            .as_ref()
            .is_none_or(|w| !w.sandbox_options.enabled || w.sandbox_options.share_network);
        let model_servers = self.model_server_infos();
        let environment = self.agent_environment();
        let (root, host, _) = self.agent_location();
        let Some(actions) = self.agents.render(
            ui,
            ctx,
            view::Facts {
                model_servers: &model_servers,
                palette: self.themes.active().palette,
                root,
                host,
                environment: &environment,
                offline: self
                    .workspace
                    .as_ref()
                    .is_some_and(|w| !w.ready || (w.remote.is_some() && !w.connected)),
                unsaved: self.documents.iter().filter(|d| d.dirty()).count(),
                modal: self.dialog != Dialog::None
                    || self.pending.modal()
                    || self.workbench_modal(),
            },
        ) else {
            return;
        };
        for (token, path) in actions.images {
            self.dispatch(
                Request::ReadImage { path: path.clone() },
                Job::AgentImage { token, path },
                ctx,
            );
        }
        for (token, path, network) in actions.visualizations {
            self.dispatch(
                Request::Read { path: path.clone() },
                Job::AgentVisualization {
                    token,
                    path,
                    network,
                },
                ctx,
            );
        }
        if let Some(path) = actions.open_file {
            self.open_file(path, ctx);
        }
        if actions.model_servers {
            self.reveal_panel(Panel::Models, ctx);
        }
        if actions.save {
            self.save_all(ctx);
        }
        if actions.attach {
            self.set_dialog(Dialog::AgentAttachLocal);
        }
        if let Some(metadata) = actions.metadata {
            self.agents.discover_metadata(&environment, metadata, ctx);
        }
        if actions.skills {
            self.agents
                .skills
                .discover(self.agents.launch(&environment), ctx);
        }
        if actions.send {
            self.send_agent(ctx);
        }
        if actions.undo {
            if self.documents.iter().any(|document| document.dirty()) {
                self.agents
                    .chat
                    .notice("Save or discard editor changes before undoing agent edits.");
            } else if let Err(error) = self
                .agents
                .chat
                .undo_last_prompt(&self.agents.launch(&environment))
            {
                self.agents
                    .chat
                    .notice(&format!("Cannot undo agent edits: {error:#}"));
            }
        }
        let running = actions.running || actions.history.running;
        self.agents.apply_history(
            actions.history,
            &environment,
            self.feature(crate::extensions::Feature::Agents),
            ctx,
        );
        if actions.refresh_documents {
            self.reload_clean_documents(ctx);
        }
        if running {
            self.open_background_agents(ctx);
        }
        if let Some(fresh) = actions.recover {
            self.agents.recover(&environment, fresh, ctx);
        }
        if actions.reopen {
            self.agents.begin_reopen(&environment, ctx);
        }
        self.agents.flush_queue();
    }

    fn send_agent(&mut self, ctx: &egui::Context) {
        if self.feature(crate::extensions::Feature::Agents) {
            let environment = self.agent_environment();
            self.agents.send(&environment, ctx);
        }
    }

    /// Supply UI admission facts; the agent controller owns queue ordering and submission.
    fn dispatch_agent_queue(&mut self, ctx: &egui::Context) {
        let allowed = !self.exit.closing()
            && self.dialog == Dialog::None
            && !self.pending.modal()
            && !self.workbench_modal()
            && self.feature(crate::extensions::Feature::Agents)
            && self
                .workspace
                .as_ref()
                .is_none_or(|w| w.ready && (w.connected || w.remote.is_none()));
        let environment = self.agent_environment();
        self.agents.dispatch_queue(&environment, allowed, ctx);
    }

    fn agent_launch(&self) -> Launch {
        self.agents.launch(&self.agent_environment())
    }

    /// Capture project authority and interpreter selection without giving the controller application access.
    fn agent_environment(&self) -> controller::Environment {
        let (root, _, key) = self.agent_location();
        let target = execution::Target::capture(self.workspace.as_ref(), execution::Scope::Project);
        controller::Environment {
            key,
            plan: target.plan().cloned().unwrap_or_else(|| sandbox::Plan {
                root,
                ..Default::default()
            }),
            remote: target.remote().cloned(),
            python: self.agent_python(),
            has_project: self.workspace.is_some(),
        }
    }
}

/// Use one immutable text buffer so selection can span prose and fenced code.
#[cfg(test)]
fn render_message(
    ui: &mut egui::Ui,
    text: &str,
    palette: theme::Palette,
    copy_response: bool,
) -> egui::text_edit::TextEditOutput {
    render_message_previews(ui, text, palette, copy_response, None, None)
}

fn render_message_previews(
    ui: &mut egui::Ui,
    text: &str,
    palette: theme::Palette,
    copy_response: bool,
    mut images: Option<&mut images::State>,
    mut visualizations: Option<&mut visualizations::State>,
) -> egui::text_edit::TextEditOutput {
    let layout = message::layout_with_previews(
        ui,
        text,
        palette,
        images.as_deref_mut(),
        visualizations.as_deref_mut(),
    );
    // A parent can request more width than the visible transcript, especially
    // during resizing. Wrap to the visible edge rather than that larger layout.
    let visible_width = ui
        .available_width()
        .min(ui.clip_rect().right() - ui.next_widget_position().x)
        .max(1.);
    let id = ui.make_persistent_id("message-text");
    let viewport =
        egui::Rect::from_min_size(ui.next_widget_position(), egui::vec2(visible_width, 0.));
    let render = |ui: &mut egui::Ui| {
        render_message_layout(
            ui,
            &layout,
            palette,
            copy_response,
            viewport,
            id,
            (images, visualizations),
        )
    };
    if layout.has_tables() {
        egui::ScrollArea::horizontal()
            .id_salt(id.with("table-scroll"))
            .max_width(visible_width)
            .auto_shrink([false, true])
            .show(ui, render)
            .inner
    } else {
        render(ui)
    }
}

/// Keep one selection and clipboard path for wrapped prose and aligned table rows.
fn render_message_layout(
    ui: &mut egui::Ui,
    layout: &message::MessageLayout,
    palette: theme::Palette,
    copy_response: bool,
    viewport: egui::Rect,
    id: egui::Id,
    previews: (
        Option<&mut images::State>,
        Option<&mut visualizations::State>,
    ),
) -> egui::text_edit::TextEditOutput {
    let job = &layout.job;
    let visible_width = viewport.width();
    let mut display = job.text.as_str();
    let mut layouter = |ui: &egui::Ui, _: &dyn egui::TextBuffer, width: f32| {
        let prose_offset = (viewport.left() - ui.next_widget_position().x).max(0.);
        layout.galley(ui, width.min(visible_width).max(1.), prose_offset)
    };
    let previous_selection =
        if ui.input(|input| input.pointer.button_pressed(egui::PointerButton::Secondary)) {
            egui::TextEdit::load_state(ui.ctx(), id)
                .and_then(|state| state.cursor.char_range())
                .filter(|range| !range.is_empty())
        } else {
            None
        };
    let commands_before = ui.ctx().output(|output| output.commands.len());
    // Rendered prose uses the TeX-aware Copy selection menu below, rather than
    // the generic editing menu used by editable fields.
    let mut output = egui::TextEdit::multiline(&mut display)
        .id(id)
        .frame(false)
        .margin(egui::Vec2::ZERO)
        .desired_width(visible_width)
        .desired_rows(1)
        .layouter(&mut layouter)
        .show(ui);
    crate::keyboard::field_target(ui, "Message text", &output.response);
    // TextEdit moves the caret on any pointer press, including a context-menu click.
    if output.response.contains_pointer()
        && let Some(selection) = previous_selection
    {
        output.state.cursor.set_char_range(Some(selection));
        output.cursor_range = output.state.cursor.range(&output.galley);
        output.state.clone().store(ui.ctx(), id);
    }
    layout.paint(ui, &output, palette);
    // TextEdit owns keyboard selection/copy. Replace only commands it just emitted,
    // expanding the single-character formula slots into portable TeX source.
    if let Some(range) = output
        .state
        .cursor
        .char_range()
        .filter(|range| !range.is_empty())
    {
        ui.ctx().output_mut(|output| {
            for command in output.commands.iter_mut().skip(commands_before) {
                if let egui::OutputCommand::CopyText(text) = command {
                    *text = layout.copy(range.as_sorted_char_range());
                }
            }
        });
    }
    if copy_response {
        ui.ctx().copy_text(layout.copy(0..job.text.chars().count()));
    }
    crate::keyboard::context_menu(&output.response, |ui| {
        // The popup can take keyboard focus; use the stored, clamped selection.
        let selection = output
            .state
            .cursor
            .range(&output.galley)
            .filter(|range| !range.is_empty());
        if ui
            .add_enabled(
                selection.is_some(),
                crate::keyboard::Button::new("Copy selection"),
            )
            .clicked()
        {
            if let Some(selection) = selection {
                ui.ctx()
                    .copy_text(layout.copy(selection.as_sorted_char_range()));
            }
            ui.close();
        }
    });
    layout.interact(ui, &output, palette, previews.0, previews.1);
    output
}

#[cfg(test)]
mod tests;

impl Agents {
    /// Taint follows an unsent encrypted-project draft until it is emptied.
    /// Desktop crash recovery uses this privacy decision before checkpointing.
    pub(super) fn checkpoint_draft(&mut self, encrypted: bool) -> Option<&str> {
        self.draft_private = !self.draft.is_empty() && (self.draft_private || encrypted);
        (!self.draft_private).then_some(self.draft.as_str())
    }
    /// Unsaved composer text only; transcripts and accepted prompts stay on the host.
    pub(super) fn recovery_draft(&self) -> &str {
        &self.draft
    }
}
