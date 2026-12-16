//! Shared transient credential fields, including native keyboard and IME behavior.
use super::*;

/// A credential editor with no undo history or value-bearing UI probe metadata.
pub(in crate::app) struct CredentialInput<'a> {
    name: &'a str,
    label: &'a str,
    masked: bool,
    limit: usize,
    width: f32,
}
impl<'a> CredentialInput<'a> {
    pub(in crate::app) fn new(name: &'a str, label: &'a str) -> Self {
        Self {
            name,
            label,
            masked: true,
            limit: 4096,
            width: f32::INFINITY,
        }
    }
    pub(in crate::app) fn masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }
    pub(in crate::app) fn char_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }
    pub(in crate::app) fn desired_width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
    /// Return the native response and a fresh Enter belonging to this field.
    /// Composition confirmations and Enter on another control are never submitted.
    pub(in crate::app) fn show(
        self,
        ui: &mut egui::Ui,
        value: &mut String,
        composing: &mut bool,
    ) -> (egui::Response, bool) {
        let id = egui::Id::new(self.name);
        let submit = crate::keyboard::text_submit(ui, id, false, composing);
        let mut output = text_input(ui, value)
            .id(id)
            .password(self.masked)
            .char_limit(self.limit)
            .desired_width(self.width)
            .show(ui);
        output.state.clear_undoer();
        output.state.store(ui.ctx(), output.response.id);
        crate::keyboard::field_target(ui, self.label, &output.response);
        crate::app::ui_probe::button(ui, self.name, &output.response);
        (output.response, submit)
    }
}

/// Remove a closed credential form's native editor state from the UI context.
pub(in crate::app) fn forget_credentials(ctx: &egui::Context, names: &[&str]) {
    ctx.data_mut(|data| {
        for name in names {
            data.remove::<egui::text_edit::TextEditState>(egui::Id::new(name));
        }
    });
}
