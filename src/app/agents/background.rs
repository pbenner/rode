//! Native live-agent discovery is separate from backend saved history. Listing
//! starts no agent or model; an attachment keeps the original host and policy.
use super::*;
use rode_agent_core::service::Info;
use std::sync::mpsc;

mod rows;

#[derive(Default)]
/// Cached live-agent discovery and at most one captured worker; confirmed End
/// requests keep their original host identity across project changes.
pub(super) struct Running {
    items: Vec<Info>,
    pending: Option<mpsc::Receiver<Result<rode_session::Response, String>>>,
    pub(super) mutating: bool,
    last: Option<Instant>,
    error: String,
    confirm: Option<Confirmation>,
}
/// Confirmation captures the observed lease, so a refresh cannot redirect an action.
#[derive(Clone)]
enum Confirmation {
    End(Info),
    TakeOver(Info),
}
impl Running {
    /// Discovery belongs to the selected project. An approved mutation keeps its
    /// captured worker and acknowledgement even after that project is closed.
    pub(super) fn reset_context(&mut self) {
        let pending = if self.mutating {
            self.pending.take()
        } else {
            None
        };
        *self = Self {
            mutating: pending.is_some(),
            pending,
            ..Self::default()
        };
    }
}
/// Render the acknowledged lifetime mode and submit an explicit in-place policy change.
pub(super) fn persistence(
    ui: &mut egui::Ui,
    chat: &mut Chat,
    palette: theme::Palette,
    enabled: bool,
) {
    let mode = chat.persistence();
    let mut selected = mode;
    let response = ui.add_enabled_ui(enabled && chat.persistence_ready(), |ui| {
        crate::keyboard::ComboBox::new("agent-persistence", "Agent persistence")
            .width(100.)
            .selected_text(RichText::new(format!("Persist: {}", mode.label())).color(
                if mode.enabled() { palette.accent } else { palette.text },
            ))
            .show_ui(ui, |ui| {
                for choice in agent::Persistence::ALL {
                    let hint = match choice {
                        agent::Persistence::Auto => "Finish work after closing the window or losing SSH, then exit. Pending questions and queued prompts stay available. New chats default to Auto.",
                        agent::Persistence::On => "Keep this agent running after its window closes, including while idle, until you explicitly end it.",
                        agent::Persistence::Off => "Stop this agent when its window closes or disconnects.",
                    };
                    let option = crate::keyboard::selectable_value(ui, &mut selected, choice, choice.label()).on_hover_text(hint);
                    super::super::ui_probe::button(ui, &format!("agent-persist-{}", choice.label().to_lowercase()), &option);
                }
            })
    }).inner.response;
    super::super::ui_probe::button(ui, "agent-persistence", &response);
    super::super::ui_probe::button(
        ui,
        &format!("agent-persistence:{}", mode.label().to_lowercase()),
        &response,
    );
    response.on_hover_text("Auto finishes detached work and then exits. On retains idle chats; Off stops when the view closes. Permissions still require your answers.")
        .on_disabled_hover_text("Waiting for native agent startup or persistence acknowledgement.");
    if selected != mode
        && let Err(error) = chat.set_persistence(selected)
    {
        chat.notice(&error.to_string());
    }
}
impl EditorApp {
    /// Open live-session discovery and request metadata without starting a coding agent.
    pub(in crate::app) fn open_background_agents(&mut self, ctx: &egui::Context) {
        if !self.feature(crate::extensions::Feature::Agents) {
            return;
        }
        self.set_dialog(Dialog::AgentSessions);
        self.refresh_background_agents(None, ctx);
    }
    /// Submit discovery or a confirmed end using captured agent authority.
    fn refresh_background_agents(&mut self, end: Option<Info>, ctx: &egui::Context) {
        let launch = self.agent_launch();
        self.agents.refresh_background_agents(launch, end, ctx);
    }
    /// Fixture adapter for the same controller path used by normal agent polling.
    #[cfg(test)]
    pub(super) fn poll_background_agents(&mut self, ctx: &egui::Context) {
        let launch = self.agent_launch();
        if let Some(error) =
            self.agents
                .poll_background(&launch, self.dialog == Dialog::AgentSessions, ctx)
        {
            self.abort_lifecycle(error, ctx);
        }
    }
    /// Render cached live sessions and their compatibility constraints; attachments
    /// retain the original project/sandbox identity and End requires confirmation.
    pub(in crate::app) fn background_agents_dialog(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
    ) {
        let palette = self.themes.active().palette;
        let (root, host, _) = self.agent_location();
        let launch = self.agent_launch();
        let mode = launch.plan.label();
        layout::header(
            ui,
            "Running agents",
            "Live chats on this host · attach with their original project and sandbox",
            palette,
            |ui| {
                let refresh = ui.add_enabled(
                    self.agents.running.pending.is_none(),
                    crate::keyboard::Button::new("Refresh"),
                );
                super::super::ui_probe::button(ui, "agent-running-refresh", &refresh);
                if refresh.clicked() {
                    self.refresh_background_agents(None, ctx);
                }
                if self.agents.running.pending.is_some() {
                    ui.spinner();
                }
            },
        );
        ui.add(egui::Label::new(palette.tag(format!("{host} · {mode}"))).truncate());
        ui.add(egui::Label::new(format!("Current project: {root}")).truncate())
            .on_hover_text(&root);
        ui.add(egui::Label::new(RichText::new("Auto finishes detached work, then exits. On also retains idle chats.").small().color(palette.muted)).wrap())
            .on_hover_text("Only one window can control a chat. Pending prompts and permission requests remain available until you reattach; they are never automatically approved.");
        let mut attach = None;
        if let Some(confirmation) = self.agents.running.confirm.clone() {
            let (info, label, message) = match &confirmation {
                Confirmation::End(info) => (
                    info,
                    "Confirm end",
                    format!(
                        "End agent '{}' in {}? This stops its current task and tools.",
                        info.name, info.root
                    ),
                ),
                Confirmation::TakeOver(info) => (
                    info,
                    "Confirm takeover",
                    format!(
                        "Take over '{}' from {}? That window will lose control. The current task, conversation and sandbox remain active.",
                        info.name,
                        info.controller
                            .as_ref()
                            .map(|c| c.owner.label())
                            .unwrap_or_default()
                    ),
                ),
            };
            ui.separator();
            ui.add(egui::Label::new(RichText::new(message).color(palette.error)).wrap());
            ui.horizontal(|ui| {
                if crate::keyboard::button(ui, "Cancel").clicked() {
                    self.agents.running.confirm = None;
                }
                let confirm = ui.add_enabled(
                    self.agents.running.pending.is_none(),
                    crate::keyboard::Button::new(label),
                );
                ui_probe::button(
                    ui,
                    if matches!(confirmation, Confirmation::TakeOver(_)) {
                        "agent-running-confirm-takeover"
                    } else {
                        "agent-running-confirm-end"
                    },
                    &confirm,
                );
                if confirm.clicked() {
                    self.agents.running.confirm = None;
                    match confirmation.clone() {
                        Confirmation::End(_) => {
                            self.refresh_background_agents(Some(info.clone()), ctx)
                        }
                        Confirmation::TakeOver(_) => attach = Some((info.clone(), true)),
                    }
                }
            });
        }
        if !self.agents.running.error.is_empty() {
            ui.colored_label(palette.error, &self.agents.running.error);
        }
        let policy = crate::sessions::fingerprint(&launch.plan);
        let current = self
            .agents
            .chat
            .native_id()
            .filter(|_| self.agents.chat.connected() || self.agents.chat.busy)
            .map(str::to_owned);
        let context = rows::Context {
            current: current.as_deref(),
            root: &root,
            policy: &policy,
            mode,
            can_leave: !self.agents.chat.busy || self.agents.chat.persistent(),
        };
        let selected = egui::ScrollArea::vertical()
            .id_salt("running-agents")
            .auto_shrink([false, true])
            .min_scrolled_height(0.)
            .max_height((ctx.content_rect().height() - 300.).clamp(140., 520.))
            .show(ui, |ui| {
                if self.agents.running.items.is_empty() {
                    layout::empty(
                        ui,
                        "No running agents on this host",
                        "Saved conversations are available through History.",
                        palette,
                    );
                }
                rows::show(ui, &self.agents.running.items, &context, palette)
            })
            .inner;
        if let Some((id, action)) = selected {
            match action {
                rows::Action::Show => {
                    self.agents.browser = None;
                    self.agents.history_open = false;
                    self.agents.history_delete = None;
                    self.dialog = Dialog::None;
                    self.reveal_panel(Panel::Agent, ctx);
                }
                rows::Action::Attach => {
                    attach = self
                        .agents
                        .running
                        .items
                        .iter()
                        .find(|info| info.id == id)
                        .cloned()
                        .map(|info| (info, false));
                }
                rows::Action::TakeOver | rows::Action::End => {
                    self.agents.running.confirm = self
                        .agents
                        .running
                        .items
                        .iter()
                        .find(|info| info.id == id)
                        .cloned()
                        .map(|info| {
                            if action == rows::Action::TakeOver {
                                Confirmation::TakeOver(info)
                            } else {
                                Confirmation::End(info)
                            }
                        });
                }
            }
        }
        if let Some((info, takeover)) = attach {
            if !context.permits(&info, takeover) {
                self.agents.running.error = "The project, policy or current chat changed. Refresh Running agents before attaching.".into();
            } else {
                self.attach_running_agent(info, takeover, ctx);
                self.dialog = Dialog::None;
                self.reveal_panel(Panel::Agent, ctx);
            }
        }
        if crate::keyboard::button(ui, "Close").clicked() {
            self.dialog = Dialog::None;
        }
    }
    /// Attach or take over the controller explicitly selected in Running agents.
    fn attach_running_agent(&mut self, info: Info, takeover: bool, ctx: &egui::Context) {
        let launch = self.agent_launch();
        self.agents.attach_running(launch, info, takeover, ctx);
    }
}

impl Agents {
    /// Share the same ownership-checked attachment for Running and automatic reopening.
    pub(super) fn attach_running(
        &mut self,
        launch: Launch,
        info: Info,
        takeover: bool,
        ctx: &egui::Context,
    ) {
        self.cancel_reopen();
        let wake = ctx.clone();
        self.browser = None;
        self.history_open = false;
        self.history_delete = None;
        self.replace_chat();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake.request_repaint());
        if takeover {
            self.chat.take_over(launch, info, wake);
        } else {
            self.chat.attach(launch, info, wake);
        }
        self.attaching = true;
        self.focus = true;
    }
}

impl Agents {
    /// Queue either read-only discovery or an already confirmed termination on the captured host.
    pub(super) fn refresh_background_agents(
        &mut self,
        launch: Launch,
        end: Option<Info>,
        ctx: &egui::Context,
    ) {
        if self.running.pending.is_some() {
            return;
        }
        self.running.mutating = end.is_some();
        if end.is_some() {
            self.running.error.clear();
        }
        let request = end
            .map(|info| rode_session::Request::EndAgent {
                id: info.id,
                policy: info.policy,
            })
            .unwrap_or(rode_session::Request::Agents);
        let (sender, receiver) = mpsc::channel();
        self.running.pending = Some(receiver);
        self.running.last = Some(Instant::now());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = agent::background::request(&launch, request)
                .map(|reply| reply.response)
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(result);
            ctx.request_repaint();
        });
    }

    /// Drain discovery/mutation acknowledgements and preserve shutdown errors for a waiting exit.
    pub(super) fn poll_background(
        &mut self,
        launch: &Launch,
        visible: bool,
        ctx: &egui::Context,
    ) -> Option<String> {
        let mut failure = None;
        let result = self
            .running
            .pending
            .as_ref()
            .and_then(|r| match r.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                    "Background-agent worker disconnected; inspect Running agents before exiting"
                        .into(),
                )),
            });
        if let Some(result) = result {
            self.running.pending = None;
            let mutating = std::mem::take(&mut self.running.mutating);
            match result {
                Ok(rode_session::Response::Agents(items)) if !mutating => {
                    self.running.items = items
                        .into_iter()
                        .filter(|info| !info.history_browser)
                        .collect();
                    self.running.error.clear();
                }
                Ok(rode_session::Response::Ok) => {
                    self.running.last = None;
                }
                Ok(rode_session::Response::Error(error)) | Err(error) => self.running.error = error,
                _ => self.running.error = "Unexpected background-agent service reply".into(),
            }
            if mutating && !self.running.error.is_empty() {
                failure = Some(self.running.error.clone());
            }
        }
        if self.running.mutating {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if visible {
            if self
                .running
                .last
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(3))
            {
                self.refresh_background_agents(launch.clone(), None, ctx);
            }
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        failure
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_hides_browser_roles_and_keeps_restored_chat_metadata() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        // A restored chat can retain the browser title, so filter the explicit
        // role rather than its display name.
        let chat: Info = serde_json::from_value(serde_json::json!({
            "id": "chat", "name": "Saved conversations", "root": "/project",
            "policy": "policy", "mode": "NORMAL MODE", "provider": "codex",
            "alive": true, "busy": false, "status": "Ready", "attached": true,
            "persistent": false, "created": 0, "history_browser": false
        }))
        .unwrap();
        assert!(!chat.history_browser);
        let mut browser = chat.clone();
        browser.id = "browser".into();
        browser.history_browser = true;
        let (reply, receiver) = mpsc::channel();
        app.agents.running.pending = Some(receiver);
        reply
            .send(Ok(rode_session::Response::Agents(vec![browser, chat])))
            .unwrap();
        app.poll_background_agents(&ctx);
        assert_eq!(app.agents.running.items.len(), 1);
        assert_eq!(app.agents.running.items[0].id, "chat");
    }

    #[test]
    fn project_switch_keeps_pending_agent_end() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.poll_agents(&ctx);
        let (reply, receiver) = mpsc::channel();
        app.agents.running.pending = Some(receiver);
        app.agents.running.mutating = true;
        assert!(app.agent_installation_pending());
        let replacement = tempfile::tempdir().unwrap();
        app.guarded(
            Action::Project {
                path: replacement.path().to_string_lossy().into(),
                remote: false,
                options: sandbox::Options::default(),
            },
            &ctx,
        );
        let until = Instant::now() + Duration::from_secs(5);
        while app.workspace.preparing() {
            app.poll(&ctx);
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        app.poll_agents(&ctx);
        app.request_exit(&ctx);
        assert!(app.exit_pending());
        assert!(!app.exit.closing());
        assert!(
            reply
                .send(Err("End agent failed on the original host".into()))
                .is_ok(),
            "Project switching discarded the mutation receiver"
        );
        app.poll_agents(&ctx);
        assert!(app.agents.running.error.contains("End agent failed"));
        assert!(!app.exit_pending());
        assert!(!app.exit.closing());
    }

    #[test]
    fn disconnected_shutdown_worker_aborts_exit_instead_of_waiting_forever() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.poll_agents(&ctx);
        let (reply, receiver) = mpsc::channel();
        app.agents.running.pending = Some(receiver);
        app.agents.running.mutating = true;
        app.request_exit(&ctx);
        assert!(app.exit_pending());
        drop(reply);
        app.poll_agents(&ctx);
        assert!(!app.agent_installation_pending());
        assert!(!app.exit_pending());
        assert!(!app.exit.closing());
        assert!(app.agents.running.error.contains("worker disconnected"));
    }
}
