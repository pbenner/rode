//! Account login and private key entry stay outside chat and preferences.
use super::*;
use crate::agent::authentication::Job;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Choice {
    Browser,
    DeviceCode,
    ApiKey,
}

struct ApiKeyForm {
    launch: Launch,
    key: Zeroizing<String>,
    composing: bool,
    ctx: egui::Context,
}
impl Drop for ApiKeyForm {
    fn drop(&mut self) {
        layout::forget_credentials(&self.ctx, &["agent-api-key"]);
    }
}

#[derive(Default)]
pub(super) struct State {
    pub open: bool,
    job: Option<Job>,
    error: String,
    title: String,
    focus_terminal: bool,
    retired: Vec<Arc<AtomicBool>>,
    api_key: Option<ApiKeyForm>,
}
impl State {
    pub fn start(&mut self, launch: Launch, choice: Choice, ctx: &egui::Context) {
        self.reset();
        self.open = true;
        self.focus_terminal = true;
        let action = if choice == Choice::ApiKey {
            "OpenAI API key"
        } else if launch.config.provider == Provider::Claude {
            "Sign in to Claude Code"
        } else {
            "Sign in with ChatGPT"
        };
        let host = launch
            .remote
            .as_ref()
            .map(|remote| remote.profile.endpoint())
            .unwrap_or_else(|| "this computer".into());
        self.title = format!("{action} · {host} · {}", launch.plan.label());
        if choice == Choice::ApiKey {
            self.api_key = Some(ApiKeyForm {
                launch,
                key: Zeroizing::new(String::new()),
                composing: false,
                ctx: ctx.clone(),
            });
            return;
        }
        match Job::start(launch, choice == Choice::DeviceCode, ctx) {
            Ok(job) => self.job = Some(job),
            Err(error) => self.error = format!("{error:#}"),
        }
    }

    pub fn poll(&mut self, visible: bool) {
        self.retired.retain(|done| !done.load(Ordering::Acquire));
        if let Some(job) = &mut self.job {
            job.poll();
            if let Some(session) = &job.session {
                session.terminal.set_visible(visible && self.open);
            }
        }
    }

    pub fn pending(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|job| !job.done.load(Ordering::Acquire))
            || self
                .retired
                .iter()
                .any(|done| !done.load(Ordering::Acquire))
    }

    pub fn reset(&mut self) {
        if let Some(job) = self.job.take() {
            self.retired.push(job.done.clone());
        }
        self.open = false;
        self.api_key = None;
        self.error.clear();
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, palette: theme::Palette) {
        ui.heading(&self.title);
        if self.api_key.is_some() {
            self.api_key_form(ui);
            return;
        }
        ui.add(egui::Label::new("Complete the provider's login below. Open or copy its URL in your browser when requested. Credentials stay on this project host; the existing sandbox still applies.").wrap());
        let running = self.job.as_ref().is_some_and(|job| {
            !job.complete
                && job.error.is_empty()
                && job
                    .session
                    .as_ref()
                    .is_none_or(|session| session.terminal.is_alive())
        });
        let close = ui.add(crate::keyboard::Button::new(if running {
            "Cancel sign-in"
        } else {
            "Return to Chat"
        }));
        ui_probe::button(ui, "agent-login-close", &close);
        if close.clicked() {
            self.reset();
            return;
        }
        if let Some(job) = &mut self.job {
            if let Some(session) = &mut job.session {
                if session.terminal.is_alive()
                    && let Some(url) = session.browser_url()
                {
                    browser_buttons(ui, &url);
                }
                if self.focus_terminal
                    && ui.is_enabled()
                    && ui.memory(|memory| memory.allows_interaction(ui.layer_id()))
                {
                    ui.memory_mut(|memory| {
                        memory.request_focus(crate::terminal::Terminal::login_id())
                    });
                    self.focus_terminal = false;
                }
                if !session.terminal.is_alive() {
                    ui.label("Login command ended. Check its output, then return to Chat and retry or choose Recover agent. RODE has not resent your message.");
                }
                let view = session.terminal.ui_with_id(
                    ui,
                    14.,
                    palette,
                    crate::terminal::Terminal::login_id(),
                );
                ui_probe::button(ui, "agent-login-terminal", &view.response);
                if let Some(error) = view.error {
                    self.error = error;
                }
            } else if job.complete {
                let ready = ui.label("OpenAI API key saved by Codex on this project host. Return to Chat and start a new chat to use these credentials.");
                ui_probe::button(ui, "agent-login-complete", &ready);
            } else if job.error.is_empty() {
                let label = ui.label("Preparing sign-in on the project host…");
                ui_probe::button(ui, "agent-login-preparing", &label);
                ui.ctx().request_repaint_after(Duration::from_millis(50));
            }
            if !job.error.is_empty() {
                ui.add(egui::Label::new(&job.error).wrap().selectable(true));
            }
        }
        if !self.error.is_empty() {
            ui.add(egui::Label::new(&self.error).wrap().selectable(true));
        }
    }

    fn api_key_form(&mut self, ui: &mut egui::Ui) {
        let form = self.api_key.as_mut().unwrap();
        ui.add(egui::Label::new("Use an OpenAI API key for separately billed API usage. ChatGPT subscription usage is available through Sign in with ChatGPT instead.").wrap());
        let link = ui.hyperlink_to(
            "Manage OpenAI API keys",
            "https://platform.openai.com/api-keys",
        );
        crate::keyboard::target(ui, "Manage OpenAI API keys", &link);
        ui.label("API key");
        let (input, enter) = layout::CredentialInput::new("agent-api-key", "OpenAI API key")
            .desired_width(ui.available_width().min(560.))
            .show(ui, &mut form.key, &mut form.composing);
        if self.focus_terminal && ui.is_enabled() {
            input.request_focus();
            self.focus_terminal = false;
        }
        ui.add(egui::Label::new("The key is sent to Codex through private standard input. Codex stores it in its credential store on this project host; RODE does not save it in preferences or chat.").wrap());
        let mut submit = enter && !form.key.trim().is_empty();
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            let save = ui.add_enabled(
                !form.key.trim().is_empty(),
                crate::keyboard::Button::new("Use API key"),
            );
            ui_probe::button(ui, "agent-api-key-submit", &save);
            submit |= save.clicked();
            let close = crate::keyboard::button(ui, "Cancel");
            ui_probe::button(ui, "agent-login-close", &close);
            cancel = close.clicked();
        });
        if cancel {
            self.reset();
        } else if submit {
            let mut form = self.api_key.take().unwrap();
            let key = std::mem::take(&mut form.key);
            match Job::api_key(form.launch.clone(), key, ui.ctx()) {
                Ok(job) => self.job = Some(job),
                Err(error) => self.error = format!("{error:#}"),
            }
        }
    }
}

fn browser_buttons(ui: &mut egui::Ui, url: &str) {
    ui.horizontal_wrapped(|ui| {
        let open = crate::keyboard::button(ui, "Open sign-in in browser");
        ui_probe::button(ui, "agent-login-browser", &open);
        if open.clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
        let copy = crate::keyboard::button(ui, "Copy sign-in link");
        ui_probe::button(ui, "agent-login-copy-link", &copy);
        if copy.clicked() {
            ui.ctx().copy_text(url.to_owned());
        }
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NoticeAction {
    Settings,
    Check,
}

/// Prefer explicit metadata and new live observations; local inference has no cloud account.
pub(super) fn status(agents: &Agents) -> agent::account::Status {
    use agent::account::Status;
    if agents.config.provider.is_local() {
        return Status::NotRequired;
    }
    let metadata = agents
        .catalog
        .as_ref()
        .filter(|catalog| catalog.matches(&agents.config));
    if let Some(metadata) = metadata {
        metadata.account_status()
    } else if agents.chat.controls_match(&agents.config) {
        agents.chat.account_status()
    } else {
        Status::Unknown
    }
}

/// A persistent account notice outside the transcript, using the existing login settings.
pub(super) fn notice(
    ui: &mut egui::Ui,
    palette: theme::Palette,
    provider: Provider,
    status: agent::account::Status,
    error: Option<&str>,
    enabled: bool,
    checking: bool,
) -> Option<NoticeAction> {
    use agent::account::Status;
    let mut action = None;
    let frame = layout::settings_frame(palette).show(ui, |ui| {
        let required = status == Status::Required;
        let title = if !required { "Account status is unknown.".into() }
            else if provider == Provider::Acp { "This agent requires sign-in on this host.".into() }
            else {format!("{} is not signed in on this host.", provider.label())};
        ui.colored_label(if required {palette.error} else {palette.muted}, title);
        let detail = match (provider, required) {
            (Provider::Codex, true) => "Sign in with ChatGPT or an OpenAI API key in Chat settings.",
            (Provider::Claude, true) => "Sign in to Claude Code in Chat settings, or configure its provider credentials on this host.",
            (Provider::Acp, true) => "Use the agent's sign-in command on this project host, then check again.",
            _ => "The agent has not confirmed whether sign-in is required. You can try sending a message or check again after signing in.",
        };
        ui.add(egui::Label::new(detail).wrap());
        if let Some(error) = error.filter(|_| !required) {
            ui.add(egui::Label::new(egui::RichText::new(error).small()).wrap().selectable(true));
        }
        ui.horizontal_wrapped(|ui| {
            let settings =
                ui.add_enabled(enabled, crate::keyboard::Button::new("Account settings"));
            ui_probe::button(ui, "agent-account-settings", &settings);
            if settings.clicked() {
                action = Some(NoticeAction::Settings);
            }
            let check = ui.add_enabled(
                enabled && !checking,
                crate::keyboard::Button::new(if checking {
                    "Checking…"
                } else {
                    "Check again"
                }),
            );
            ui_probe::button(ui, "agent-account-recheck", &check);
            if check.clicked() {
                action = Some(NoticeAction::Check);
            }
        });
    });
    ui_probe::button(
        ui,
        if status == Status::Required {
            "agent-sign-in-required"
        } else {
            "agent-account-unknown"
        },
        &frame.response,
    );
    action
}

/// Account choices live in settings, independently of conversation state.
#[derive(Default)]
pub(super) struct SettingsAction {
    pub sign_in: Option<Choice>,
    pub check: bool,
}

pub(super) fn settings(
    ui: &mut egui::Ui,
    provider: Provider,
    status: agent::account::Status,
    enabled: bool,
    remote: bool,
    checking: bool,
) -> SettingsAction {
    if provider.is_local() {
        return SettingsAction::default();
    }
    let mut action = SettingsAction::default();
    ui.separator();
    ui.label("Account");
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(status.label());
        ui_probe::button(ui, &format!("agent-account-status-{status:?}"), &label);
        let check = ui.add_enabled(
            enabled && !checking,
            crate::keyboard::Button::new(if checking {
                "Checking…"
            } else {
                "Check account"
            }),
        );
        ui_probe::button(ui, "agent-account-check", &check);
        action.check = check.clicked();
    });
    let label = match provider {
        Provider::Codex => "Sign in with ChatGPT",
        Provider::Claude => "Sign in to Claude Code",
        _ => {
            ui.add(egui::Label::new("Authentication is managed by this agent. Use its sign-in command on this project host, then choose Check again in Chat.").wrap());
            return action;
        }
    };
    ui.horizontal_wrapped(|ui| {
        let button = ui.add_enabled(enabled, crate::keyboard::Button::new(label));
        ui_probe::button(ui, "agent-sign-in", &button);
        if button.clicked() {
            action.sign_in = Some(if remote && provider == Provider::Codex {
                Choice::DeviceCode
            } else {
                Choice::Browser
            });
        }
        if provider == Provider::Codex && !remote {
            let device = ui.add_enabled(enabled, crate::keyboard::Button::new("Use device code"));
            ui_probe::button(ui, "agent-sign-in-device", &device);
            if device.clicked() {
                action.sign_in = Some(Choice::DeviceCode);
            }
        }
        if provider == Provider::Codex {
            let key = ui.add_enabled(enabled, crate::keyboard::Button::new("Use OpenAI API key"));
            ui_probe::button(ui, "agent-sign-in-api-key", &key);
            if key.clicked() {
                action.sign_in = Some(Choice::ApiKey);
            }
        }
    });
    ui.add(
        egui::Label::new(
            egui::RichText::new(
                "Sign in on this project host. Start a new chat after changing credentials.",
            )
            .weak(),
        )
        .wrap(),
    );
    ui.separator();
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_notice_actions_wrap_and_respect_disabled_and_loading_states() {
        for width in [300., 720.] {
            for checking in [false, true] {
                let ctx = egui::Context::default();
                let frame = |events, enabled| {
                    let mut action = None;
                    let output = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 400.),
                            )),
                            events,
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| {
                                action = notice(
                                    ui,
                                    theme::Palette::default(),
                                    Provider::Codex,
                                    agent::account::Status::Required,
                                    None,
                                    enabled,
                                    checking,
                                );
                            });
                        },
                    );
                    (output, action)
                };
                frame(vec![], true);
                for (label, expected) in [
                    ("Account settings", Some(NoticeAction::Settings)),
                    (
                        if checking {
                            "Checking…"
                        } else {
                            "Check again"
                        },
                        (!checking).then_some(NoticeAction::Check),
                    ),
                ] {
                    let rect = layout::tests::button_frame(&frame(vec![], true).0, label).0;
                    assert!(rect.left() >= 0. && rect.right() <= width);
                    let pos = rect.center();
                    for enabled in [false, true] {
                        frame(vec![], enabled);
                        let mut action = None;
                        for pressed in [true, false] {
                            action = frame(
                                vec![
                                    egui::Event::PointerMoved(pos),
                                    egui::Event::PointerButton {
                                        pos,
                                        button: egui::PointerButton::Primary,
                                        pressed,
                                        modifiers: egui::Modifiers::NONE,
                                    },
                                ],
                                enabled,
                            )
                            .1
                            .or(action);
                        }
                        assert_eq!(action, if enabled { expected } else { None });
                    }
                }
            }
        }
    }

    #[test]
    fn api_key_form_is_private_and_reset_discards_its_editor_state() {
        let ctx = egui::Context::default();
        let launch = Launch {
            config: Config::default(),
            plan: sandbox::Plan {
                root: "/project".into(),
                ..Default::default()
            },
            remote: None,
            python: "off".into(),
        };
        let mut state = State::default();
        state.start(launch, Choice::ApiKey, &ctx);
        let secret = "sk-rode-private-form-fixture";
        state.api_key.as_mut().unwrap().key.push_str(secret);
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| state.ui(ui, theme::Palette::default()));
        });
        assert!(
            state.job.is_none(),
            "Entering a key must not start a process"
        );
        assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().contains(secret))));
        assert!(egui::TextEdit::load_state(&ctx, egui::Id::new("agent-api-key")).is_some());
        state.reset();
        assert!(state.api_key.is_none());
        assert!(egui::TextEdit::load_state(&ctx, egui::Id::new("agent-api-key")).is_none());
        assert!(!state.open);
    }

    #[test]
    fn browser_actions_use_the_complete_authorization_url() {
        let url = "https://auth.openai.com/oauth/authorize?client_id=fixture&redirect_uri=http%3A%2F%2Flocalhost%3A1455&state=keep-all";
        let ctx = egui::Context::default();
        let frame = |events| {
            ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| browser_buttons(ui, url));
                },
            )
        };
        frame(vec![]);
        for label in ["Open sign-in in browser", "Copy sign-in link"] {
            let point = layout::tests::button_frame(&frame(vec![]), label)
                .0
                .center();
            let mut observed = false;
            for pressed in [true, false] {
                let output = frame(vec![
                    egui::Event::PointerMoved(point),
                    egui::Event::PointerButton {
                        pos: point,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
                observed |= output
                    .platform_output
                    .commands
                    .iter()
                    .any(|command| match command {
                        egui::OutputCommand::OpenUrl(open) => {
                            label == "Open sign-in in browser" && open.url == url
                        }
                        egui::OutputCommand::CopyText(text) => {
                            label == "Copy sign-in link" && text == url
                        }
                        _ => false,
                    });
            }
            assert!(observed, "{label}");
        }
    }

    #[test]
    fn login_and_pending_cleanup_preserve_drafts_and_block_queue_dispatch() {
        let ctx = egui::Context::default();
        let environment = controller::Environment {
            key: "login-test".into(),
            plan: sandbox::Plan {
                root: "/project".into(),
                ..Default::default()
            },
            remote: None,
            python: "off".into(),
            has_project: true,
        };
        for cleanup in [false, true] {
            let mut agents = Agents::load(None);
            agents.config.codex = "/must-not-start-during-login".into();
            agents.draft = "Keep this draft".into();
            agents.queue.push("Keep this queued prompt".into()).unwrap();
            agents.authentication.open = !cleanup;
            if cleanup {
                agents
                    .authentication
                    .retired
                    .push(Arc::new(AtomicBool::new(false)));
                assert!(
                    agents
                        .send_blocker(false, false)
                        .unwrap()
                        .contains("Closing sign-in")
                );
            }
            agents.send(&environment, &ctx);
            agents.dispatch_queue(&environment, true, &ctx);
            assert_eq!(agents.draft, "Keep this draft");
            assert_eq!(agents.queue.next(), Some("Keep this queued prompt"));
            assert!(!agents.chat.busy && !agents.chat.connected());
            assert!(
                agents
                    .chat
                    .messages
                    .iter()
                    .all(|message| message.role == Role::Notice)
            );
            agents.queue.sent();
            assert!(
                agents.queue.is_empty(),
                "Sign-in must not enqueue the draft"
            );
        }
    }

    #[test]
    fn login_view_obeys_the_application_modal_barrier() {
        let ctx = egui::Context::default();
        let mut agents = Agents::load(None);
        agents.authentication.open = true;
        let environment = controller::Environment {
            key: "login-test".into(),
            plan: sandbox::Plan {
                root: "/project".into(),
                ..Default::default()
            },
            remote: None,
            python: "off".into(),
            has_project: true,
        };
        let frame = |agents: &mut Agents, modal, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(440., 300.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        agents.render(
                            ui,
                            ctx,
                            view::Facts {
                                model_servers: &[],
                                palette: theme::Palette::default(),
                                root: "/project".into(),
                                host: "LOCAL".into(),
                                environment: &environment,
                                offline: false,
                                unsaved: 0,
                                modal,
                            },
                        );
                    });
                },
            )
        };
        frame(&mut agents, true, vec![]);
        let pos = layout::tests::button_frame(&frame(&mut agents, true, vec![]), "Return to Chat")
            .0
            .center();
        for modal in [true, false] {
            frame(&mut agents, modal, vec![]);
            for pressed in [true, false] {
                frame(
                    &mut agents,
                    modal,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
            assert_eq!(agents.authentication.open, modal);
        }
    }

    #[test]
    fn sign_in_controls_choose_remote_device_auth_and_obey_busy_barriers() {
        for (provider, remote, name, device) in [
            (
                Provider::Codex,
                false,
                "Sign in with ChatGPT",
                Choice::Browser,
            ),
            (
                Provider::Codex,
                false,
                "Use device code",
                Choice::DeviceCode,
            ),
            (Provider::Codex, false, "Use OpenAI API key", Choice::ApiKey),
            (Provider::Codex, true, "Use OpenAI API key", Choice::ApiKey),
            (
                Provider::Codex,
                true,
                "Sign in with ChatGPT",
                Choice::DeviceCode,
            ),
            (
                Provider::Claude,
                false,
                "Sign in to Claude Code",
                Choice::Browser,
            ),
            (
                Provider::Claude,
                true,
                "Sign in to Claude Code",
                Choice::Browser,
            ),
        ] {
            let ctx = egui::Context::default();
            let frame = |events, enabled| {
                let mut action = None;
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(440., 300.),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            action = settings(
                                ui,
                                provider,
                                agent::account::Status::Unknown,
                                enabled,
                                remote,
                                false,
                            )
                            .sign_in;
                        });
                    },
                );
                (output, action)
            };
            frame(vec![], true);
            let pos = layout::tests::button_frame(&frame(vec![], true).0, name)
                .0
                .center();
            for enabled in [false, true] {
                frame(vec![], enabled);
                let mut action = None;
                for pressed in [true, false] {
                    action = frame(
                        vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                        enabled,
                    )
                    .1
                    .or(action);
                }
                assert_eq!(action, enabled.then_some(device));
            }
        }
    }
}
