//! Transient SSH challenge UI. Authentication belongs to the login, not a project or profile.
use super::*;
use zeroize::Zeroizing;

#[derive(Default)]
pub(in crate::app) struct State {
    pub(in crate::app) broker: Option<ssh::authentication::Broker>,
    prompt: Option<Challenge>,
}
struct Challenge {
    question: ssh::authentication::Prompt,
    answer: Zeroizing<String>,
    composing: bool,
    ctx: egui::Context,
}
impl Drop for Challenge {
    fn drop(&mut self) {
        layout::forget_credentials(&self.ctx, &["ssh-auth-response"]);
    }
}

impl EditorApp {
    pub(in crate::app) fn poll_ssh_authentication(&mut self, ctx: &egui::Context) {
        if self
            .ssh_auth
            .prompt
            .as_ref()
            .is_some_and(|prompt| !prompt.question.pending())
        {
            self.ssh_auth.prompt = None;
            if self.dialog == Dialog::SshAuthentication {
                self.dialog = Dialog::None;
            }
        }
        if self.ssh_auth.prompt.is_some() {
            return;
        }
        if let Some(question) = self
            .ssh_auth
            .broker
            .as_ref()
            .and_then(|broker| broker.poll())
        {
            self.ssh_auth.prompt = Some(Challenge {
                question,
                answer: Zeroizing::new(String::new()),
                composing: false,
                ctx: ctx.clone(),
            });
            // This automatic challenge must preserve saved encrypted-project intent.
            self.dialog = Dialog::SshAuthentication;
            self.dialog_events.clear();
            self.dialog_viewport = egui::ViewportId::ROOT;
            self.dialog_focus = true;
            self.navigation.cancel_input();
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    pub(in crate::app) fn clear_ssh_authentication(&mut self) {
        self.ssh_auth = State::default();
        if self.dialog == Dialog::SshAuthentication {
            self.dialog = Dialog::None;
        }
    }

    pub(in crate::app) fn cancel_ssh_authentication(&mut self, ctx: &egui::Context) {
        self.clear_ssh_authentication();
        self.detach_ssh(documents::Retention::Keep, ctx);
        self.status = "SSH connection cancelled · local mode".into();
        ctx.request_repaint();
    }

    pub(in crate::app) fn ssh_authentication_dialog(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
    ) {
        let Some(prompt) = &mut self.ssh_auth.prompt else {
            self.dialog = Dialog::None;
            return;
        };
        let palette = self.themes.active().palette;
        let heading = ui.heading("SSH authentication");
        ui_probe::button(ui, "ssh-auth-form", &heading);
        if let Some(remote) = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.remote.as_ref())
        {
            ui.label(remote.profile.endpoint());
        }
        ui.add_space(8.);
        egui::ScrollArea::vertical()
            .id_salt("ssh-auth-challenge")
            .max_height(200.)
            .show(ui, |ui| {
                ui.add(egui::Label::new(&prompt.question.label).wrap())
            });
        let (input, enter) =
            layout::CredentialInput::new("ssh-auth-response", "SSH authentication response")
                .masked(!prompt.question.echo)
                .show(ui, &mut prompt.answer, &mut prompt.composing);
        if self.dialog_focus && !ui.is_sizing_pass() {
            input.request_focus();
            self.dialog_focus = false;
        }
        ui.label(
            RichText::new("Used for this connection only. Passwords are never saved.")
                .small()
                .color(palette.muted),
        );
        let valid = prompt.answer.len() <= 4096;
        if !valid {
            ui.colored_label(
                palette.error,
                "The response is too long (maximum 4096 bytes).",
            );
        }
        ui.add_space(12.);
        let mut submit = valid && enter;
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            let button = ui
                .add_enabled_ui(valid, |ui| palette.primary(ui, "Continue"))
                .inner;
            ui_probe::button(ui, "ssh-auth-submit", &button);
            submit |= button.clicked();
            let button = crate::keyboard::button(ui, "Cancel connection");
            ui_probe::button(ui, "ssh-auth-cancel", &button);
            cancel = button.clicked();
        });
        if cancel {
            self.cancel_ssh_authentication(ctx);
        } else if submit {
            let mut prompt = self.ssh_auth.prompt.take().unwrap();
            let answer = std::mem::take(&mut prompt.answer);
            prompt.question.respond(Some(answer));
            self.dialog = Dialog::None;
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (
        EditorApp,
        egui::Context,
        tokio::sync::oneshot::Receiver<Option<Zeroizing<String>>>,
    ) {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.workspace
            .set_fixture(Some(crate::app::tests::remote_workspace()));
        let (question, response) = ssh::authentication::Prompt::fixture("Password: ", false);
        app.ssh_auth.prompt = Some(Challenge {
            question,
            answer: Zeroizing::new(String::new()),
            composing: false,
            ctx: ctx.clone(),
        });
        app.dialog = Dialog::SshAuthentication;
        app.dialog_focus = true;
        (app, ctx, response)
    }
    fn frame(
        app: &mut EditorApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800., 600.),
                )),
                events,
                ..Default::default()
            },
            |ctx| app.dialogs(ctx),
        )
    }
    fn key(key: Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn release(which: Key) -> egui::Event {
        let mut event = key(which);
        if let egui::Event::Key { pressed, .. } = &mut event {
            *pressed = false;
        }
        event
    }

    #[test]
    fn password_dialog_focuses_masks_and_submits_batched_input_with_enter() {
        let (mut app, ctx, mut response) = setup();
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new("ssh-auth-response"))));
        let output = frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("temporary-secret-🦀".into())],
        );
        assert_eq!(
            app.ssh_auth.prompt.as_ref().unwrap().answer.as_str(),
            "temporary-secret-🦀"
        );
        for shape in output.shapes {
            if let egui::Shape::Text(text) = shape.shape {
                assert!(!text.galley.text().contains("temporary-secret"));
            }
        }
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("-tail".into()), key(Key::Enter)],
        );
        assert_eq!(
            response.try_recv().unwrap().unwrap().as_str(),
            "temporary-secret-🦀-tail"
        );
        assert!(app.ssh_auth.prompt.is_none() && app.dialog == Dialog::None);
        assert!(
            egui::text_edit::TextEditState::load(&ctx, egui::Id::new("ssh-auth-response"))
                .is_none()
        );
    }

    #[test]
    fn escape_cancels_the_login_and_discards_the_pending_response() {
        let (mut app, ctx, mut response) = setup();
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("discard-this-password".into())],
        );
        frame(&mut app, &ctx, vec![key(Key::Escape)]);
        assert!(response.try_recv().is_err());
        assert!(app.ssh_auth.prompt.is_none() && app.ssh_auth.broker.is_none());
        assert!(app.dialog == Dialog::None);
        assert!(app.status.contains("cancelled"));
    }

    #[test]
    fn enter_on_the_cancel_button_does_not_submit_a_password() {
        let (mut app, ctx, mut response) = setup();
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("discard-this-password".into())],
        );
        let mut focused = false;
        for _ in 0..8 {
            let output = frame(&mut app, &ctx, vec![key(Key::Tab), release(Key::Tab)]);
            if output.platform_output.events.iter().any(|event| {
                matches!(event,
                egui::output::OutputEvent::FocusGained(info)
                    if info.label.as_deref() == Some("Cancel connection"))
            }) {
                focused = true;
                break;
            }
        }
        assert!(focused, "Cancel connection did not receive keyboard focus");
        frame(&mut app, &ctx, vec![key(Key::Enter)]);
        assert!(app.dialog == Dialog::None && app.ssh_auth.prompt.is_none());
        assert_eq!(
            response.try_recv().unwrap_err(),
            tokio::sync::oneshot::error::TryRecvError::Closed
        );
        assert!(app.status.contains("cancelled"));
    }

    #[test]
    fn ime_confirmation_does_not_submit_the_authentication_response() {
        let (mut app, ctx, mut response) = setup();
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Ime(egui::ImeEvent::Enabled),
                egui::Event::Ime(egui::ImeEvent::Preedit("仮".into())),
            ],
        );
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Ime(egui::ImeEvent::Commit("確定".into())),
                key(Key::Enter),
                release(Key::Enter),
            ],
        );
        assert!(app.dialog == Dialog::SshAuthentication && app.ssh_auth.prompt.is_some());
        assert_eq!(
            response.try_recv().unwrap_err(),
            tokio::sync::oneshot::error::TryRecvError::Empty
        );
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("ssh-auth-response")));
        frame(&mut app, &ctx, vec![key(Key::Enter), release(Key::Enter)]);
        assert!(response.try_recv().unwrap().is_some());
        assert!(app.dialog == Dialog::None && app.ssh_auth.prompt.is_none());
    }
}
