//! Transient opening recipe and credentials, independent of mount ownership.
use super::*;

#[derive(Default)]
pub(super) struct Form {
    pub(super) settings: vault::Settings,
    pub(super) password: String,
    pub(super) confirmation: String,
    pub(super) password_composing: bool,
    pub(super) confirmation_composing: bool,
    pub(super) unlock: Option<UnlockContext>,
    pub(super) create: bool,
    pub(super) remote: bool,
    pub(super) options: sandbox::Options,
    pub(super) message: String,
}

/// A password authorizes one captured host generation, never a later connection.
pub(super) struct UnlockContext {
    pub(super) generation: u64,
    pub(super) remote: Option<Remote>,
    pub(super) from_picker: bool,
}
impl Form {
    /// Clear transient field state without changing the saved mount recipe.
    pub(super) fn clear_credentials(&mut self) {
        self.password.clear();
        self.confirmation.clear();
        self.password_composing = false;
        self.confirmation_composing = false;
    }
}

pub(super) fn password_field(
    ui: &mut egui::Ui,
    value: &mut String,
    name: &str,
    label: &str,
    composing: &mut bool,
) -> (egui::Response, bool) {
    let id = egui::Id::new(name);
    let submit = crate::keyboard::text_submit(ui, id, false, composing);
    let mut output = crate::text_edit::TextEdit::singleline(value)
        .id(id)
        .password(true)
        .char_limit(1000)
        .desired_width(f32::INFINITY)
        .show(ui);
    crate::keyboard::field_target(ui, label, &output.response);
    ui_probe::button(ui, name, &output.response);
    output.state.clear_undoer();
    output.state.store(ui.ctx(), output.response.id);
    (output.response, submit)
}

impl State {
    /// Present reconnect recovery guidance without rebinding files or assuming that the encrypted
    /// mount has been recovered.
    pub(in crate::app) fn reconnected(&mut self) {
        self.form.message = "SSH reconnected. Unlock the encrypted project to restore file access; unsaved buffers are preserved.".into();
    }
    /// Adopt a validated saved recipe without opening storage or retaining a secret.
    pub(in crate::app) fn configure_opening(
        &mut self,
        settings: vault::Settings,
        remote: bool,
        options: sandbox::Options,
    ) {
        self.form.settings = settings;
        self.form.create = false;
        self.form.remote = remote;
        self.form.options = options;
    }
}
