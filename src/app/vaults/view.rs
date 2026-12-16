//! Nonsecret mount options in the project picker, transient credentials in a
//! dedicated modal, and management of verified active mounts.
use super::*;

/// Narrow form access: the project picker can edit nonsecret mount and tool settings,
/// but cannot mutate mount leases or their lifecycle.
pub(in crate::app) struct Opening<'a> {
    form: &'a mut Form,
    busy: bool,
}

pub(in crate::app) enum OpeningIntent {
    LockExisting,
    ChooseMount,
}

impl State {
    pub(in crate::app) fn opening(&mut self) -> Opening<'_> {
        Opening {
            busy: self.pending.is_some() || self.staged.is_some() || !self.closing.is_empty(),
            form: &mut self.form,
        }
    }
}

impl Opening<'_> {
    pub(in crate::app) fn busy(&self) -> bool {
        self.busy
    }

    pub(in crate::app) fn message(&self) -> &str {
        &self.form.message
    }

    pub(in crate::app) fn clear_credentials(&mut self) {
        self.form.clear_credentials();
    }

    pub(in crate::app) fn mountpoint(&self) -> &str {
        &self.form.settings.mountpoint
    }

    pub(in crate::app) fn set_mountpoint(&mut self, path: String) {
        self.form.settings.mountpoint = path;
    }

    /// Render only encryption-specific inputs. Folder, host, sandbox selection
    /// and submission belong to the standard project picker.
    pub(in crate::app) fn ui(&mut self, ui: &mut egui::Ui) -> Option<OpeningIntent> {
        let state = &mut self.form;
        ui.small("Select gocryptfs storage. It is unlocked on the selected host before the project sandbox is prepared. Passwords are never saved.");
        let mut intent = None;
        ui.label("Mount folder (optional)");
        ui.horizontal(|ui| {
            let width = (ui.available_width()
                - layout::button_width(ui, "Browse…")
                - ui.spacing().item_spacing.x)
                .max(1.);
            let field = ui.add_sized(
                [width, layout::control_height(ui)],
                crate::keyboard::named(
                    "Decrypted mount folder",
                    crate::text_edit::TextEdit::singleline(&mut state.settings.mountpoint)
                        .hint_text("Default: RODE private temporary folder")
                        .desired_width(f32::INFINITY),
                ),
            );
            ui_probe::button(ui, "vault-mountpoint", &field);
            ui_probe::value(
                ui,
                "vault-mountpoint-value",
                &field,
                &state.settings.mountpoint,
            );
            let browse = crate::keyboard::button(ui, "Browse…");
            ui_probe::button(ui, "vault-mount-browse", &browse);
            if browse.clicked() {
                intent = Some(OpeningIntent::ChooseMount);
            }
        });
        if !state.settings.mountpoint.is_empty() {
            let reset = crate::keyboard::button(ui, "Use default mount folder");
            ui_probe::button(ui, "vault-mount-default", &reset);
            if reset.clicked() {
                state.settings.mountpoint.clear();
            }
        }
        ui.small("Choose a separate, empty folder on the storage host. It remains browsable but read-only while locked.");
        let create = crate::keyboard::checkbox(
            ui,
            &mut state.create,
            "Create new encrypted storage in an empty folder",
        );
        ui_probe::button(ui, "vault-create", &create);
        let advanced = crate::keyboard::CollapsingHeader::new("Encryption tools and recovery")
            .id_salt("vault-advanced")
            .show(ui, |ui| {
                for (label, value, name, hint) in [
                    (
                        "gocryptfs executable",
                        &mut state.settings.program,
                        "vault-program",
                        "gocryptfs",
                    ),
                    (
                        "Unmount executable (blank: automatic)",
                        &mut state.settings.unmount_program,
                        "vault-unmount",
                        "fusermount3",
                    ),
                ] {
                    ui.label(label);
                    let field = ui.add(crate::keyboard::named(
                        label,
                        crate::text_edit::TextEdit::singleline(value)
                            .desired_width(f32::INFINITY)
                            .hint_text(hint),
                    ));
                    ui_probe::button(ui, name, &field);
                    ui_probe::value(ui, &format!("{name}-value"), &field, value);
                }
                let lock = crate::keyboard::button(ui, "Lock existing mount");
                ui_probe::button(ui, "vault-lock-existing", &lock);
                if lock.clicked() {
                    intent = Some(OpeningIntent::LockExisting);
                }
            });
        ui_probe::button(ui, "vault-advanced", &advanced.header_response);
        intent
    }
}

impl EditorApp {
    /// Credentials never enter the folder form, bookmarks or persisted preferences.
    pub(in crate::app) fn encrypted_password_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let top = ui.cursor().min.y;
        let busy = self.vaults.pending.is_some()
            || self.vaults.staged.is_some()
            || !self.vaults.closing.is_empty();
        let mut submit_by_key = false;
        let palette = self.themes.active().palette;
        ui.heading(if self.vaults.form.create {
            "Create encrypted project"
        } else {
            "Unlock encrypted project"
        });
        let host = self
            .vaults
            .form
            .unlock
            .as_ref()
            .and_then(|request| request.remote.as_ref())
            .map_or_else(
                || "This computer".into(),
                |remote| format!("SSH · {}", remote.profile.endpoint()),
            );
        ui.weak(host);
        ui.add(egui::Label::new(&self.vaults.form.settings.cipherdir).truncate())
            .on_hover_text(&self.vaults.form.settings.cipherdir);
        ui.add_space(12.);
        let body_height = (ctx.content_rect().height()
            - 64.
            - (ui.cursor().min.y - top)
            - layout::control_height(ui)
            - 24.)
            .max(1.);
        egui::ScrollArea::vertical()
            .id_salt("vault-password-body")
            .auto_shrink([false, true])
            .min_scrolled_height(0.)
            .max_height(body_height)
            .show(ui, |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    ui.label("Password");
                    let (password, enter) =
                        layout::CredentialInput::new("vault-password", "Password")
                            .char_limit(1000)
                            .show(
                                ui,
                                &mut self.vaults.form.password,
                                &mut self.vaults.form.password_composing,
                            );
                    submit_by_key |= enter;
                    if self.dialog_focus && !ui.is_sizing_pass() {
                        self.dialog_focus = false;
                        password.request_focus();
                    }
                    if self.vaults.form.create {
                        ui.label("Confirm new password");
                        let (_, enter) = layout::CredentialInput::new(
                            "vault-confirmation",
                            "Confirm new password",
                        )
                        .char_limit(1000)
                        .show(
                            ui,
                            &mut self.vaults.form.confirmation,
                            &mut self.vaults.form.confirmation_composing,
                        );
                        submit_by_key |= enter;
                    } else {
                        ui.small("Leave blank to reuse an already-unlocked RODE mount.");
                    }
                });
                ui.small("The password is used only to unlock this project and is never saved.");
                if !self.vaults.form.message.is_empty() {
                    ui.label(&self.vaults.form.message);
                    if !busy {
                        ui_probe::button(ui, "vault-operation-complete", &ui.response());
                    }
                }
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Contacting encrypted filesystem…");
                    });
                }
            });
        ui.add_space(8.);
        ui.separator();
        ui.add_space(8.);
        ui.horizontal(|ui| {
            if self
                .vaults
                .form
                .unlock
                .as_ref()
                .is_some_and(|request| request.from_picker)
            {
                let back = ui.add_enabled(!busy, crate::keyboard::Button::new("Back"));
                ui_probe::button(ui, "vault-password-back", &back);
                if back.clicked() {
                    self.cancel_encrypted_dialog();
                    self.dialog = Dialog::Folder;
                    self.dialog_focus = true;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let submit = ui
                    .add_enabled_ui(!busy, |ui| {
                        palette.primary(
                            ui,
                            if self.vaults.form.create {
                                "Create & unlock"
                            } else {
                                "Unlock & open"
                            },
                        )
                    })
                    .inner;
                ui_probe::button(ui, "vault-unlock", &submit);
                if submit.clicked() || submit_by_key {
                    self.submit_encrypted_password(ctx);
                }
                let cancel = crate::keyboard::button(ui, "Cancel");
                ui_probe::button(ui, "vault-password-cancel", &cancel);
                if cancel.clicked() {
                    self.cancel_encrypted_dialog();
                    self.dialog = Dialog::None;
                }
            });
        });
    }
    /// Manage an active or interrupted mount. Opening always uses Dialog::Folder.
    pub(in crate::app) fn encrypted_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.vaults.phase.active() {
            ui.heading("Locking encrypted project");
            ui.spinner();
            ui.label("Waiting for operations or the project host…");
            let cancel = if self.vaults.connection.lost() {
                "Cancel verification"
            } else {
                "Keep unlocked"
            };
            if self.vaults.phase.preparing() && crate::keyboard::button(ui, cancel).clicked() {
                self.vaults.phase = LockPhase::Idle;
                self.dialog = Dialog::None;
            }
            return;
        }
        let palette = self.themes.active().palette;
        ui.heading("Encrypted project");
        if let Some(info) = self
            .vaults
            .active
            .as_ref()
            .and_then(|client| client.info.clone())
        {
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "{} · {}",
                        self.vaults.lock_status(),
                        info.cipherdir
                    ))
                    .color(palette.accent),
                )
                .truncate(),
            )
            .on_hover_text(&info.cipherdir);
            ui.add(egui::Label::new(format!("Project view: {}", info.mountpoint)).truncate())
                .on_hover_text(&info.mountpoint);
            ui.small("Locking closes temporary terminals and document readers. End persistent or shared jobs first, and release other RODE views of this project. Unsaved changes are checked before tabs close.");
            if self.vaults.connection.lost() {
                ui.label("The lock state is unknown. Verify and lock the existing mount without reopening the project. For SSH storage, reconnect to its host first.");
                if crate::keyboard::button(ui, "Verify & lock").clicked() {
                    self.guarded(Action::LockEncrypted, ctx);
                }
                if crate::keyboard::button(ui, "Unlock again…").clicked() {
                    self.encrypted_open_dialog();
                }
            } else if crate::keyboard::button(ui, "Stop project tools & lock").clicked() {
                self.guarded(Action::LockEncrypted, ctx);
            }
        } else if self.vaults.needs_lock {
            ui.label(format!(
                "Encrypted storage: {}",
                self.vaults.form.settings.cipherdir
            ));
            let lock = crate::keyboard::button(ui, "Lock existing mount");
            ui_probe::button(ui, "vault-lock-existing", &lock);
            if lock.clicked() {
                self.open_encrypted(true, ctx);
            }
        }
        if !self.vaults.form.message.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("vault-active-message")
                .max_height((ctx.content_rect().height() / 3.).max(20.))
                .show(ui, |ui| {
                    ui.label(&self.vaults.form.message);
                });
        }
        if self.vaults.pending.is_some() || !self.vaults.closing.is_empty() {
            ui.spinner();
            ui.label("Finishing encrypted-project cleanup…");
        }
        if crate::keyboard::button(ui, "Close").clicked() {
            self.dialog = Dialog::None;
        }
    }
}
