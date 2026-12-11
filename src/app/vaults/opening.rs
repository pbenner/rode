//! Capture opening requests and credentials before preparing an encrypted project.
use super::*;

impl EditorApp {
    /// A failed project-tool shutdown must not advance a pending host unmount.
    pub(in crate::app) fn abort_encrypted_lock(&mut self, error: &str) {
        if self.vaults.phase.preparing() {
            self.vaults.phase = LockPhase::Idle;
            self.vaults.form.message = format!("Still UNLOCKED. Project cleanup failed: {error}");
        }
    }
    /// Cancel the current unlock/create presentation and release any unfinished staged client.
    pub(in crate::app) fn cancel_encrypted_dialog(&mut self) {
        self.vaults.form.clear_credentials();
        self.vaults.form.unlock = None;
        self.project_bookmarks.encrypted_open = None;
        if let Some(client) = self.vaults.pending.take() {
            self.vaults.release(client);
        }
    }
    /// The encrypted-open command selects encryption in the standard picker.
    /// Active and interrupted mounts retain their separate management controls.
    pub(in crate::app) fn encrypted_dialog(&mut self) {
        if self.vaults.active.is_some() || self.vaults.cleanup_pending() {
            self.set_dialog(Dialog::Encrypted);
            return;
        }
        self.encrypted_open_dialog();
    }
    /// Reopening file access is an explicit recovery action, separate from
    /// verifying an interrupted mount for Close project or Quit.
    pub(super) fn encrypted_open_dialog(&mut self) {
        let remote = self
            .vaults
            .active
            .as_ref()
            .filter(|_| self.vaults.connection.lost())
            .map_or_else(
                || self.workspace.as_ref().is_some_and(|w| w.remote.is_some()),
                |client| client.remote.is_some(),
            );
        let path = self
            .vaults
            .active
            .as_ref()
            .filter(|_| self.vaults.connection.lost())
            .and_then(|client| client.info.as_ref())
            .map(|info| info.cipherdir.clone())
            .unwrap_or_else(|| self.vaults.form.settings.cipherdir.clone());
        self.set_dialog(Dialog::Folder);
        self.project_picker.encrypted = true;
        self.project_picker.remote = remote;
        if !path.is_empty() {
            self.project_picker.path = path;
            self.project_picker.policy_path.clear();
            if let Some(options) = self.saved_sandbox_for(&self.project_picker.path, remote) {
                self.project_picker.sandbox = options;
            }
        }
        self.vaults.form.clear_credentials();
    }
    /// Explorer preselection remains inert until the shared form is submitted.
    pub(in crate::app) fn encrypted_dialog_at(&mut self, path: String) {
        self.encrypted_dialog();
        if self.dialog == Dialog::Folder
            && self.vaults.pending.is_none()
            && self.vaults.staged.is_none()
            && !self.vaults.cleanup_pending()
        {
            self.project_picker.path = path;
            self.project_picker.policy_path.clear();
            self.vaults.form.create = false;
            self.vaults.form.message.clear();
        }
    }
    /// Snapshot the shared folder/host/access draft only at explicit submission.
    pub(in crate::app) fn open_encrypted_from_picker(
        &mut self,
        path: String,
        remote: bool,
        options: sandbox::Options,
        lock_only: bool,
        ctx: &egui::Context,
    ) {
        if !lock_only && let Some(error) = self.vaults.opening_error(false) {
            self.encrypted_open_failed(error.into());
            return;
        }
        if !lock_only || !self.vaults.needs_lock {
            self.vaults.form.settings.cipherdir = path;
            self.vaults.form.remote = remote;
            self.vaults.form.options = options;
        }
        if lock_only {
            self.open_encrypted(true, ctx);
        } else {
            self.prompt_encrypted_password(true);
        }
    }
    /// Configure first, then collect credentials in one dedicated transient modal.
    pub(in crate::app) fn prompt_encrypted_password(&mut self, from_picker: bool) -> bool {
        if let Some(error) = self.vaults.opening_error(false) {
            self.encrypted_open_failed(error.into());
            return false;
        }
        if let Err(error) = self
            .vaults
            .form
            .settings
            .validate()
            .and_then(|_| self.vaults.form.options.validate())
        {
            self.encrypted_open_failed(error.to_string());
            return false;
        }
        let remote = if self.vaults.form.remote {
            let Some(remote) = self
                .workspace
                .as_ref()
                .filter(|w| w.connected)
                .and_then(|w| w.remote.clone())
            else {
                self.encrypted_open_failed(
                    "Connect SSH before unlocking a remote encrypted project.".into(),
                );
                return false;
            };
            Some(remote)
        } else {
            None
        };
        self.set_dialog(Dialog::UnlockEncrypted);
        self.vaults.form.message.clear();
        self.vaults.form.unlock = Some(UnlockContext {
            generation: self.workers.generation(),
            remote,
            from_picker,
        });
        true
    }
    pub(super) fn encrypted_unlock_context_current(&self) -> bool {
        self.vaults.form.unlock.as_ref().is_some_and(|request| {
            request.generation == self.workers.generation()
                && request.remote.as_ref().is_none_or(|remote| {
                    self.workspace.as_ref().is_some_and(|workspace| {
                        workspace.connected
                            && workspace
                                .remote
                                .as_ref()
                                .is_some_and(|current| current.socket == remote.socket)
                    })
                })
        })
    }
    pub(super) fn submit_encrypted_password(&mut self, ctx: &egui::Context) {
        if !self.encrypted_unlock_context_current() {
            self.vaults.form.clear_credentials();
            self.encrypted_open_failed(
                "The project host changed. Cancel and reopen the encrypted project.".into(),
            );
            return;
        }
        self.open_encrypted(false, ctx);
    }
    pub(super) fn open_encrypted(&mut self, lock_only: bool, ctx: &egui::Context) {
        if lock_only && self.vaults.active.is_some() {
            self.guarded(Action::LockEncrypted, ctx);
            return;
        }
        if let Some(error) = self.vaults.opening_error(lock_only) {
            self.encrypted_open_failed(error.into());
            return;
        }
        if let Err(error) = self
            .vaults
            .form
            .settings
            .validate()
            .and_then(|_| self.vaults.form.options.validate())
        {
            self.encrypted_open_failed(error.to_string());
            return;
        }
        if !lock_only
            && self.vaults.form.create
            && self.vaults.form.password != self.vaults.form.confirmation
        {
            self.encrypted_open_failed("The new encrypted-project passwords do not match.".into());
            return;
        }
        let remote = if self.vaults.form.remote {
            let Some(remote) = self
                .workspace
                .as_ref()
                .filter(|w| w.connected)
                .and_then(|w| w.remote.clone())
            else {
                self.encrypted_open_failed(
                    "Connect SSH before unlocking a remote encrypted project.".into(),
                );
                return;
            };
            Some(remote)
        } else {
            None
        };
        let ctx = ctx.clone();
        let request = vault::Open {
            settings: self.vaults.form.settings.clone(),
            password: std::mem::take(&mut self.vaults.form.password),
            create: self.vaults.form.create && !lock_only,
            lock_only,
        };
        self.vaults.form.clear_credentials();
        match Client::start(request, remote, Arc::new(move || ctx.request_repaint())) {
            Ok(client) => {
                self.vaults.pending = Some(client);
                self.vaults.form.message =
                    "Contacting encrypted filesystem on the selected host…".into();
            }
            Err(error) => self.encrypted_open_failed(format!("{error:#}")),
        }
    }
    /// The shared form owns foreground feedback; background notices alone can
    /// be hidden behind it and must not swallow immediate validation failures.
    pub(super) fn encrypted_open_failed(&mut self, message: String) {
        self.vaults.form.message = message.clone();
        self.notify(message, true);
    }
}
