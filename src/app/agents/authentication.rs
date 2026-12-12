//! Login output stays in its own temporary terminal, outside chat and preferences.
use super::*;
use crate::agent::authentication::Job;

#[derive(Default)]
pub(super) struct State {
    pub open: bool,
    job: Option<Job>,
    error: String,
    title: String,
    focus_terminal: bool,
    retired: Vec<Arc<AtomicBool>>,
}
impl State {
    pub fn start(&mut self, launch: Launch, device_code: bool, ctx: &egui::Context) {
        self.reset();
        self.open = true;
        self.focus_terminal = true;
        let action = if launch.config.provider == Provider::Claude {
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
        match Job::start(launch, device_code, ctx) {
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
        self.error.clear();
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, palette: theme::Palette) {
        ui.heading(&self.title);
        ui.add(egui::Label::new("Complete the provider's login below. Open or copy its URL in your browser when requested. Credentials stay on this project host; the existing sandbox still applies.").wrap());
        let running = self.job.as_ref().is_some_and(|job| {
            job.error.is_empty()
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

pub(super) fn buttons(
    ui: &mut egui::Ui,
    provider: Provider,
    enabled: bool,
    remote: bool,
) -> Option<bool> {
    let label = match provider {
        Provider::Codex => "Sign in with ChatGPT",
        Provider::Claude => "Sign in to Claude Code",
        _ => return None,
    };
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        let button = ui.add_enabled(enabled, crate::keyboard::Button::new(label));
        ui_probe::button(ui, "agent-sign-in", &button);
        if button.clicked() {
            action = Some(remote && provider == Provider::Codex);
        }
        if provider == Provider::Codex && !remote {
            let device = ui.add_enabled(enabled, crate::keyboard::Button::new("Use device code"));
            ui_probe::button(ui, "agent-sign-in-device", &device);
            if device.clicked() {
                action = Some(true);
            }
        }
    });
    ui.weak(if provider == Provider::Codex {
        "Sign in with ChatGPT to use your subscription. Already signed in or using an API key? Send your message as usual."
    } else {
        "Already signed in or using an API key? Send your message as usual."
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;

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
            (Provider::Codex, false, "Sign in with ChatGPT", false),
            (Provider::Codex, false, "Use device code", true),
            (Provider::Codex, true, "Sign in with ChatGPT", true),
            (Provider::Claude, false, "Sign in to Claude Code", false),
            (Provider::Claude, true, "Sign in to Claude Code", false),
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
                            action = buttons(ui, provider, enabled, remote);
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
