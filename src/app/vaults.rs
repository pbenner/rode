//! Encrypted-project UI and host leases, independent of editor buffers/saves.
//!
//! Unlock stages a verified host lease before committing a project. Lock gates new work,
//! drains tracked operations and requires relevant jobs to stop; a busy, failed or
//! unreachable unmount must preserve recoverable state without claiming the mount is locked.
use super::*;
use crate::vault::{self, Client};
use std::sync::atomic::AtomicUsize;

#[cfg(test)]
mod opening_tests;
#[cfg(test)]
mod recovery_tests;

mod view;
pub(super) use view::{Opening, OpeningIntent};

/// RAII count of captured operations that may still use the decrypted mount;
/// dropping the last guard allows the lock sequence to proceed.
pub(super) struct Work(Arc<AtomicUsize>);

/// Requested ownership change, projected without giving the guard access to leases.
pub(super) enum Transition<'a> {
    Stay,
    Project(&'a str, Option<&'a Remote>),
    Connection,
    RecoveryConnection,
    Close,
}
/// Lease-owner admission result for a proposed project/host transition. A nonempty barrier prevents
/// the adapter from changing file-I/O authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Barrier {
    None,
    Locking,
    Cleanup,
    MustLock,
    Recovery,
}
/// Vault exit policy stays with the lease owner; the adapter executes these effects.
pub(super) enum QuitPolicy {
    Close,
    ClearLostProject,
    Lock,
    RecoveryRequired,
}
/// A lock acknowledgement owns its continuation. No project or SSH teardown is
/// allowed to run merely because unmount was requested.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum AfterLock {
    #[default]
    Project,
    Disconnect,
    Quit,
}
/// A lease held across project-view teardown stays opaque to other components.
#[must_use = "Return retained encrypted leases to the vault owner after teardown"]
pub(super) struct RetainedLease(Option<Client>);
/// Read-only footer state belongs to the retained lease, even after SSH loss
/// restores a different workspace. Its tooltip identifies the storage host.
pub(super) struct Status {
    pub label: &'static str,
    pub compact_label: &'static str,
    pub details: String,
    pub uncertain: bool,
}
impl Barrier {
    /// User-facing explanation of a denied or delayed transition; an absent barrier has an empty
    /// message.
    pub fn message(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Locking => "Wait for encrypted-project locking to finish.",
            Self::Cleanup => {
                "Finish locking the encrypted project before switching projects or hosts."
            }
            Self::MustLock => "Lock the encrypted project before switching projects or hosts.",
            Self::Recovery => "Unlock the encrypted project again before reopening its files.",
        }
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
#[derive(Default)]
/// Staged/active verified mount leases and lock-form state. Closing leases and
/// work counters remain window-owned until normal unmount is acknowledged.
pub(super) struct State {
    active: Option<Client>,
    pending: Option<Client>,
    staged: Option<Client>,
    closing: Vec<(Client, bool)>,
    needs_lock: bool,
    locking: bool,
    lock_sent: bool,
    close_views: bool,
    after_lock: AfterLock,
    lost: bool,
    released: bool,
    work: Arc<AtomicUsize>,
    settings: vault::Settings,
    password: String,
    confirmation: String,
    password_composing: bool,
    confirmation_composing: bool,
    unlock: Option<UnlockContext>,
    create: bool,
    remote: bool,
    options: sandbox::Options,
    message: String,
}

/// A password authorizes one captured host generation, never a later connection.
struct UnlockContext {
    generation: u64,
    remote: Option<Remote>,
    from_picker: bool,
}
impl State {
    /// Clear transient field state without changing the saved mount recipe.
    fn clear_credentials(&mut self) {
        self.password.clear();
        self.confirmation.clear();
        self.password_composing = false;
        self.confirmation_composing = false;
    }
    /// All opening surfaces share admission; a denied new request must not
    /// replace the backing identity still needed for mount recovery.
    fn opening_error(&self, lock_only: bool) -> Option<&'static str> {
        if self.pending.is_some() || self.staged.is_some() {
            Some("Finish the other encrypted-project operation before opening another one.")
        } else if !self.closing.is_empty() || (self.needs_lock && !lock_only) {
            Some(
                "Finish locking the previous encrypted mount before opening another project. Use Lock existing mount.",
            )
        } else if self.active.is_some() && !self.lost {
            Some("Lock the current encrypted project before opening another one.")
        } else {
            None
        }
    }
    /// Keep lock controls reachable without exposing lease lifecycle mutations
    /// to the chrome. A disconnected lease must never imply a verified unlock.
    pub(super) fn status(&self) -> Option<Status> {
        let client = self.active.as_ref()?;
        let info = client.info.as_ref()?;
        let (label, compact_label) = if self.lost {
            ("Encrypted · unknown", "Unknown")
        } else if self.locking {
            ("Encrypted · locking…", "Locking…")
        } else {
            ("Encrypted · unlocked", "Unlocked")
        };
        let host = client.remote.as_ref().map_or_else(
            || "LOCAL".into(),
            |remote| format!("SSH · {}", remote.profile.endpoint()),
        );
        Some(Status {
            label,
            compact_label,
            details: format!(
                "ENCRYPTED PROJECT · {}\nStorage host: {host}\nEncrypted folder: {}\nDecrypted folder: {}\nOpen encryption and lock controls",
                self.lock_status(),
                info.cipherdir,
                info.mountpoint
            ),
            uncertain: self.lost,
        })
    }
    /// Every encrypted-project surface must distinguish an acknowledged mount
    /// from a disconnected lease whose current state cannot be verified.
    fn lock_status(&self) -> &'static str {
        if self.lost {
            "LOCK STATE UNKNOWN"
        } else {
            "UNLOCKED"
        }
    }
    /// Present locking state without exposing mutation of the lease lifecycle.
    pub(super) fn locking(&self) -> bool {
        self.locking
    }
    /// Retire every project lease exactly once; captured work still delays release.
    pub(super) fn release_project(&mut self) {
        for client in [self.active.take(), self.staged.take(), self.pending.take()]
            .into_iter()
            .flatten()
        {
            self.release(client);
        }
    }
    /// Present reconnect recovery guidance without rebinding files or assuming that the encrypted
    /// mount has been recovered.
    pub(super) fn reconnected(&mut self) {
        self.message = "SSH reconnected. Unlock the encrypted project to restore file access; unsaved buffers are preserved.".into();
    }
    /// Set synthetic pending-cleanup state for lifecycle admission tests.
    #[cfg(test)]
    pub(super) fn set_cleanup_required_fixture(&mut self, required: bool) {
        self.needs_lock = required;
    }
    /// Set synthetic locking state for lifecycle admission tests.
    #[cfg(test)]
    pub(super) fn set_locking_fixture(&mut self, locking: bool) {
        self.locking = locking;
    }
    #[cfg(test)]
    /// Inspect whether host unmount has been requested in lifecycle regressions.
    pub(super) fn lock_sent_fixture(&self) -> bool {
        self.lock_sent
    }
    /// Project the next quit action from active, lost and cleanup lease state. Unacknowledged
    /// cleanup cannot be reported as a closed mount.
    pub(super) fn quit_policy(&self) -> QuitPolicy {
        if self.pending.is_some() || self.staged.is_some() || self.cleanup_pending() {
            QuitPolicy::RecoveryRequired
        } else if self.active.is_some() && self.lost && self.released {
            QuitPolicy::ClearLostProject
        } else if self.active.is_some() {
            QuitPolicy::Lock
        } else {
            QuitPolicy::Close
        }
    }
    /// Whether an active encrypted lease is retained, including a disconnected recovery lease.
    pub(super) fn has_active(&self) -> bool {
        self.active.is_some()
    }
    /// Bookmark only a verified mount, using its captured recipe rather than
    /// mutable form drafts or its temporary decrypted path.
    pub(in crate::app) fn bookmark_settings(
        &self,
        root: &str,
        remote: Option<&Remote>,
    ) -> Option<vault::Settings> {
        if self.lost || self.locking {
            return None;
        }
        let client = self
            .active
            .as_ref()
            .filter(|client| client.matches(root, remote))?;
        let mut settings = client.settings.clone();
        settings
            .cipherdir
            .clone_from(&client.info.as_ref()?.cipherdir);
        Some(settings)
    }
    /// Adopt a validated saved recipe without opening storage or retaining a secret.
    pub(in crate::app) fn configure_opening(
        &mut self,
        settings: vault::Settings,
        remote: bool,
        options: sandbox::Options,
    ) {
        self.settings = settings;
        self.create = false;
        self.remote = remote;
        self.options = options;
    }
    /// Whether an active lease was lost with its connection and requires explicit unlock recovery.
    pub(super) fn recovery_required(&self) -> bool {
        self.lost && self.active.is_some()
    }
    /// Recover mount management from retained storage identity without reopening
    /// decrypted files or accepting a different host from the project picker.
    fn recovery_lock_request(
        &self,
        workspace: Option<&Workspace>,
    ) -> anyhow::Result<(vault::Open, Option<Remote>)> {
        let client = self.active.as_ref().ok_or_else(|| {
            anyhow::anyhow!("No encrypted project is available for lock verification.")
        })?;
        let info = client.info.as_ref().ok_or_else(|| {
            anyhow::anyhow!("The encrypted project's storage identity is unavailable.")
        })?;
        let remote = if let Some(previous) = &client.remote {
            Some(
                workspace
                    .filter(|workspace| workspace.connected)
                    .and_then(|workspace| workspace.remote.as_ref())
                    .filter(|remote| {
                        workspace::ConnectionId::for_profile(&remote.profile)
                            == workspace::ConnectionId::for_profile(&previous.profile)
                    })
                    .cloned()
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "Reconnect SSH to {} before verifying and locking this encrypted project. Unlocking it again is not required.",
                            previous.profile.endpoint()
                        )
                    })?,
            )
        } else {
            None
        };
        let mut settings = self.settings.clone();
        settings.cipherdir = info.cipherdir.clone();
        settings.mountpoint = info.mountpoint.clone();
        Ok((
            vault::Open {
                settings,
                password: String::new(),
                create: false,
                lock_only: true,
            },
            remote,
        ))
    }
    /// Move the active lease into an opaque handoff before project-view teardown. The caller must
    /// return it to this owner afterward.
    pub(super) fn retain_for_disconnect(&mut self) -> RetainedLease {
        RetainedLease(self.active.take())
    }
    /// Restore a retained lease as lost-connection recovery state without granting access through
    /// its old binding.
    pub(super) fn disconnected(&mut self, retained: RetainedLease) {
        if let Some(client) = retained.0 {
            self.active = Some(client);
            self.lost = true;
        }
    }
    /// Whether a verified, non-lost lease matches both the requested root and authenticated remote
    /// context.
    pub(super) fn can_restore_bindings(&self, root: &str, remote: &Remote) -> bool {
        !self.lost
            && self
                .active
                .as_ref()
                .is_some_and(|client| client.matches(root, Some(remote)))
    }
    /// Adopt a verified staged lease as the active project authority and clear lost/released
    /// recovery markers.
    pub(super) fn activate_project(&mut self, client: RetainedLease) {
        self.active = client.0;
        self.lost = false;
        self.released = false;
    }
    /// Evaluate lease barriers without moving resources. Recovery reconnect may preserve lost
    /// state, but project switches must honor lock and cleanup requirements.
    pub(super) fn admission(&self, transition: Transition<'_>) -> Barrier {
        if self.locking {
            return Barrier::Locking;
        }
        if matches!(transition, Transition::RecoveryConnection) {
            return if self.active.is_some() && !self.lost {
                Barrier::MustLock
            } else if self.pending.is_some() || self.staged.is_some() {
                Barrier::Cleanup
            } else {
                Barrier::None
            };
        }
        if matches!(transition, Transition::Stay) {
            return Barrier::None;
        }
        if self.cleanup_pending() {
            return Barrier::Cleanup;
        }
        if matches!(transition, Transition::Close)
            && (self.pending.is_some() || self.staged.is_some())
        {
            return Barrier::Cleanup;
        }
        if matches!(transition, Transition::Project(..))
            && self.lost
            && self.active.is_some()
            && self.staged.is_none()
        {
            return Barrier::Recovery;
        }
        let leaves = match transition {
            Transition::Stay | Transition::Close => false,
            Transition::Connection => {
                self.active.is_some() || self.pending.is_some() || self.staged.is_some()
            }
            Transition::RecoveryConnection => unreachable!("handled above"),
            Transition::Project(path, remote) => {
                self.active
                    .as_ref()
                    .is_some_and(|client| !client.matches(path, remote))
                    && self.staged.is_none()
            }
        };
        if leaves {
            Barrier::MustLock
        } else {
            Barrier::None
        }
    }
    /// Retain decrypted-mount work ownership before spawning a background operation.
    pub(super) fn work(&self) -> Work {
        self.work.fetch_add(1, Ordering::AcqRel);
        Work(self.work.clone())
    }
    /// Retain an unfinished mount client for asynchronous release rather than forgetting its lease.
    pub(super) fn release(&mut self, client: Client) {
        if client.finished {
            return;
        }
        self.closing.push((client, false));
    }
    /// Report required lock/release work that normal exit must not abandon.
    pub(super) fn cleanup_pending(&self) -> bool {
        self.needs_lock || !self.closing.is_empty()
    }
    /// Transfer a staged or active lease only when its root and host match the project being prepared.
    pub(super) fn take_project(&mut self, root: &str, remote: Option<&Remote>) -> RetainedLease {
        let client = if self
            .staged
            .as_ref()
            .is_some_and(|client| client.matches(root, remote))
        {
            self.staged.take()
        } else if self
            .active
            .as_ref()
            .is_some_and(|client| client.matches(root, remote))
        {
            self.active.take()
        } else {
            None
        };
        RetainedLease(client)
    }
}
impl EditorApp {
    /// A failed project-tool shutdown must not advance a pending host unmount.
    pub(super) fn abort_encrypted_lock(&mut self, error: &str) {
        if self.vaults.locking && !self.vaults.lock_sent {
            self.vaults.locking = false;
            self.vaults.after_lock = AfterLock::Project;
            self.vaults.message = format!("Still UNLOCKED. Project cleanup failed: {error}");
        }
    }
    /// Cancel the current unlock/create presentation and release any unfinished staged client.
    pub(super) fn cancel_encrypted_dialog(&mut self) {
        self.vaults.clear_credentials();
        self.vaults.unlock = None;
        self.project_bookmarks.encrypted_open = None;
        if let Some(client) = self.vaults.pending.take() {
            self.vaults.release(client);
        }
    }
    /// The encrypted-open command selects encryption in the standard picker.
    /// Active and interrupted mounts retain their separate management controls.
    pub(super) fn encrypted_dialog(&mut self) {
        if self.vaults.active.is_some() || self.vaults.cleanup_pending() {
            self.set_dialog(Dialog::Encrypted);
            return;
        }
        self.encrypted_open_dialog();
    }
    /// Reopening file access is an explicit recovery action, separate from
    /// verifying an interrupted mount for Close project or Quit.
    fn encrypted_open_dialog(&mut self) {
        let remote = self
            .vaults
            .active
            .as_ref()
            .filter(|_| self.vaults.lost)
            .map_or_else(
                || self.workspace.as_ref().is_some_and(|w| w.remote.is_some()),
                |client| client.remote.is_some(),
            );
        let path = self
            .vaults
            .active
            .as_ref()
            .filter(|_| self.vaults.lost)
            .and_then(|client| client.info.as_ref())
            .map(|info| info.cipherdir.clone())
            .unwrap_or_else(|| self.vaults.settings.cipherdir.clone());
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
        self.vaults.clear_credentials();
    }
    /// Explorer preselection remains inert until the shared form is submitted.
    pub(super) fn encrypted_dialog_at(&mut self, path: String) {
        self.encrypted_dialog();
        if self.dialog == Dialog::Folder
            && self.vaults.pending.is_none()
            && self.vaults.staged.is_none()
            && !self.vaults.cleanup_pending()
        {
            self.project_picker.path = path;
            self.project_picker.policy_path.clear();
            self.vaults.create = false;
            self.vaults.message.clear();
        }
    }
    /// Snapshot the shared folder/host/access draft only at explicit submission.
    pub(super) fn open_encrypted_from_picker(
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
            self.vaults.settings.cipherdir = path;
            self.vaults.remote = remote;
            self.vaults.options = options;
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
            .settings
            .validate()
            .and_then(|_| self.vaults.options.validate())
        {
            self.encrypted_open_failed(error.to_string());
            return false;
        }
        let remote = if self.vaults.remote {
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
        self.vaults.message.clear();
        self.vaults.unlock = Some(UnlockContext {
            generation: self.workers.generation(),
            remote,
            from_picker,
        });
        true
    }
    fn encrypted_unlock_context_current(&self) -> bool {
        self.vaults.unlock.as_ref().is_some_and(|request| {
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
    fn submit_encrypted_password(&mut self, ctx: &egui::Context) {
        if !self.encrypted_unlock_context_current() {
            self.vaults.clear_credentials();
            self.encrypted_open_failed(
                "The project host changed. Cancel and reopen the encrypted project.".into(),
            );
            return;
        }
        self.open_encrypted(false, ctx);
    }
    fn open_encrypted(&mut self, lock_only: bool, ctx: &egui::Context) {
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
            .settings
            .validate()
            .and_then(|_| self.vaults.options.validate())
        {
            self.encrypted_open_failed(error.to_string());
            return;
        }
        if !lock_only && self.vaults.create && self.vaults.password != self.vaults.confirmation {
            self.encrypted_open_failed("The new encrypted-project passwords do not match.".into());
            return;
        }
        let remote = if self.vaults.remote {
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
            settings: self.vaults.settings.clone(),
            password: std::mem::take(&mut self.vaults.password),
            create: self.vaults.create && !lock_only,
            lock_only,
        };
        self.vaults.clear_credentials();
        match Client::start(request, remote, Arc::new(move || ctx.request_repaint())) {
            Ok(client) => {
                self.vaults.pending = Some(client);
                self.vaults.message =
                    "Contacting encrypted filesystem on the selected host…".into();
            }
            Err(error) => self.encrypted_open_failed(format!("{error:#}")),
        }
    }
    /// The shared form owns foreground feedback; background notices alone can
    /// be hidden behind it and must not swallow immediate validation failures.
    fn encrypted_open_failed(&mut self, message: String) {
        self.vaults.message = message.clone();
        self.notify(message, true);
    }
    /// Begin guarded locking only after owned jobs/views can stop. The captured
    /// continuation runs after verified cleanup; refusal keeps the window recoverable.
    pub(super) fn lock_encrypted(&mut self, after: AfterLock, ctx: &egui::Context) {
        if self.vaults.active.is_none() {
            return;
        }
        if self.vaults.pending.is_some()
            || self.vaults.staged.is_some()
            || self.vaults.cleanup_pending()
        {
            self.set_dialog(Dialog::Encrypted);
            self.notify("Finish the other encrypted-project operation and its cleanup before locking this project or exiting.", true);
            return;
        }
        if self.vaults.lost
            && let Err(error) = self.vaults.recovery_lock_request(self.workspace.as_ref())
        {
            self.vaults.message = error.to_string();
            self.set_dialog(Dialog::Encrypted);
            self.notify(error.to_string(), true);
            return;
        }
        if let Err(error) = self.agents.stop_for_lock() {
            self.notify(error, true);
            return;
        }
        self.transfers.reset();
        self.documents
            .leave_notebooks(workspace::LeaveReason::VaultLock);
        self.stop_debugger();
        self.stop_latex();
        self.cancel_extensions();
        self.documents.invalidate_previews();
        self.close_project_readers(ctx);
        self.vaults.locking = true;
        self.vaults.lock_sent = false;
        self.vaults.close_views = true;
        self.vaults.after_lock = after;
        self.vaults.message = "Waiting for project operations to finish before locking…".into();
        self.set_dialog(Dialog::Encrypted);
        ctx.request_repaint();
    }
    /// A lost coordinator is replaced with a one-shot lock-only client. Normal
    /// leases retain their existing command protocol and shared-view policy.
    fn send_encrypted_lock(
        &mut self,
        start: impl FnOnce(vault::Open, Option<Remote>) -> anyhow::Result<Client>,
    ) -> anyhow::Result<()> {
        if self.vaults.lost {
            let (request, remote) = self.vaults.recovery_lock_request(self.workspace.as_ref())?;
            if let Some(previous) = &self.vaults.active
                && !previous.session.is_finished()
            {
                // Its own lingering lease must not be mistaken for another
                // window's responsibility when Quit checks shared ownership.
                previous.session.stop();
                self.vaults.message =
                    "Waiting for the interrupted encrypted-project helper to finish…".into();
                return Ok(());
            }
            let info = self
                .vaults
                .active
                .as_ref()
                .and_then(|client| client.info.clone());
            let mut client = start(request, remote)?;
            client.info = info;
            self.vaults.active = Some(client);
        } else if let Some(client) = &self.vaults.active {
            client.session.send(&serde_json::json!({
                "action": if self.vaults.after_lock == AfterLock::Quit { "close" } else { "lock" }
            }))?;
        }
        self.vaults.lock_sent = true;
        self.vaults.message = "Verifying and locking encrypted filesystem…".into();
        Ok(())
    }
    /// Advance unlock/lease/unmount acknowledgements, waiting for tracked work and
    /// controller cleanup before sending lock; failures never publish a locked state.
    pub(super) fn poll_vaults(&mut self, ctx: &egui::Context) {
        if self.vaults.locking && !self.vaults.lock_sent && self.vaults.close_views {
            let root = self.session_plan().root;
            match if self.sessions.starting
                || self.sessions.persistence_pending
                || self.models.lifetime_pending()
            {
                Ok(false)
            } else {
                self.slurm
                    .close_for_lock(&root)
                    .and_then(|()| self.models.close_for_lock(&root))
                    .and_then(|()| self.sessions.close_for_lock(&mut self.terminal))
            } {
                Ok(closed) => self.vaults.close_views = !closed,
                Err(error) => {
                    self.abort_encrypted_lock(&error);
                    self.notify(error, true);
                }
            }
        }
        if self.vaults.locking
            && !self.vaults.lock_sent
            && !self.vaults.close_views
            && !self.runtime_work_pending()
            && !self.agent_installation_pending()
            && self.vaults.work.load(Ordering::Acquire) == 0
            && self.vaults.active.is_some()
        {
            let wake = ctx.clone();
            if let Err(error) = self.send_encrypted_lock(|request, remote| {
                Client::start(request, remote, Arc::new(move || wake.request_repaint()))
            }) {
                self.vaults.locking = false;
                self.vaults.message = error.to_string();
                self.notify(error.to_string(), true);
            }
        }
        // A disconnected lease can outlive its project. Its late events must not suspend or
        // discard the local CWD and new buffers installed after the SSH transport was released.
        // Recovery may have replaced the old SSH transport with its authenticated successor.
        let active_project = self.vaults.active.as_ref().is_some_and(|client| {
            self.workspace
                .as_ref()
                .is_some_and(|w| client.matches(&w.root, w.remote.as_ref()))
        });
        let mut open = None;
        let mut closed = None;
        let mut errors = vec![];
        if let Some(client) = &mut self.vaults.pending {
            while let Some(event) = client.session.poll() {
                match event {
                    crate::process::Event::Message(value) => {
                        match serde_json::from_value::<vault::Reply>(value) {
                            Ok(vault::Reply::Opened { info }) => {
                                client.info = Some(info.clone());
                                open = Some(info);
                            }
                            Ok(vault::Reply::Closed {
                                info,
                                locked,
                                message,
                            }) => {
                                closed = Some((info, locked, message, false));
                            }
                            Ok(vault::Reply::Error { message }) => errors.push(message),
                            Err(error) => {
                                errors.push(format!("Invalid encrypted-project response: {error}"))
                            }
                        }
                    }
                    crate::process::Event::Error(error) | crate::process::Event::Stderr(error) => {
                        errors.push(error)
                    }
                    crate::process::Event::Exited(_) => {
                        client.finished = true;
                        if open.is_none() && closed.is_none() && errors.is_empty() {
                            errors.push("Encrypted-project helper exited before unlocking. Check gocryptfs and FUSE on the selected host.".into());
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(client) = &mut self.vaults.active {
            while let Some(event) = client.session.poll() {
                match event {
                    crate::process::Event::Message(value) => {
                        match serde_json::from_value::<vault::Reply>(value) {
                            Ok(vault::Reply::Closed {
                                info,
                                locked,
                                message,
                            }) => {
                                if self.vaults.locking && self.vaults.lock_sent {
                                    if self.vaults.lost {
                                        // Lock-only recovery returns once, including on refusal.
                                        client.finished = true;
                                    }
                                    closed = Some((info, locked, message, true));
                                } else {
                                    self.vaults.lost = true;
                                    self.vaults.released = locked || message.starts_with("Another RODE window still has this encrypted project open.");
                                    if active_project {
                                        self.workspace.suspend_project();
                                    }
                                    errors.push(if locked {
                                        "The encrypted filesystem closed on its host. Unsaved buffers are preserved; unlock again to restore file access.".into()
                                    } else {
                                        format!("Encrypted-project connection ended. Buffers are preserved; the filesystem may remain unlocked: {message}")
                                    });
                                }
                            }
                            Ok(vault::Reply::Error { message }) => errors.push(message),
                            _ => {}
                        }
                    }
                    crate::process::Event::Error(error) => {
                        let retiring =
                            self.vaults.lost && self.vaults.locking && !self.vaults.lock_sent;
                        self.vaults.lost = true;
                        if active_project {
                            self.workspace.suspend_project();
                        }
                        if !retiring {
                            errors.push(error);
                        }
                    }
                    crate::process::Event::Exited(_) => {
                        let expected = client.finished
                            || (self.vaults.lost && self.vaults.locking && !self.vaults.lock_sent);
                        client.finished = true;
                        if closed.is_none() && !expected {
                            self.vaults.lost = true;
                            errors.push("Encrypted-project connection ended; its lock state is unknown. Reconnect SSH if needed, then verify and lock the mount or unlock it to restore file access.".into());
                            if active_project {
                                self.workspace.suspend_project();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let can_release = self.vaults.work.load(Ordering::Acquire) == 0;
        self.vaults.closing.retain_mut(|(client, sent)| {
            if !*sent && can_release { client.release(); *sent = true; }
            while let Some(event) = client.session.poll() {
                match event {
                    crate::process::Event::Message(value) => match serde_json::from_value(value) {
                        Ok(vault::Reply::Opened { info }) => client.info = Some(info),
                        Ok(vault::Reply::Closed { info, locked: false, message }) if !message.starts_with("Another RODE window still has this encrypted project open.") => {
                                client.info = None;
                                self.vaults.needs_lock = true;
                                self.vaults.settings.cipherdir = info.cipherdir;
                                self.vaults.remote = client.remote.is_some();
                                errors.push(format!("Encrypted project remains unlocked at {}. Stop its jobs and use Lock existing mount: {message}", info.mountpoint));
                        },
                        Ok(vault::Reply::Closed { .. }) => client.info = None,
                        _ => {},
                    },
                    crate::process::Event::Exited(_) => {
                        if let Some(info) = &client.info {
                            self.vaults.needs_lock = true;
                            self.vaults.settings.cipherdir = info.cipherdir.clone();
                            self.vaults.remote = client.remote.is_some();
                            errors.push("Encrypted mount cleanup ended without confirmation. Use Lock existing mount before exiting.".into());
                        }
                        return false;
                    },
                    _ => {},
                }
            }
            true
        });
        if open.is_some() && !self.encrypted_unlock_context_current() {
            self.cancel_encrypted_dialog();
            open = None;
            errors.push("The project host changed while unlocking. The old mount is being released; reopen the encrypted project.".into());
        }
        if let Some(info) = open {
            self.vaults.create = false;
            self.vaults.unlock = None;
            let bookmark = self.take_unlocked_bookmark(&info);
            self.vaults.staged = self.vaults.pending.take();
            self.dialog = Dialog::None;
            let keep_buffers = self.workspace.as_ref().is_some_and(|w| {
                PathBuf::from(&w.root).starts_with(&info.mountpoint)
                    && w.remote.is_some() == self.vaults.remote
            });
            if keep_buffers {
                self.prepare_project(
                    info.mountpoint.clone(),
                    self.vaults.options.clone(),
                    self.vaults.remote,
                    true,
                    workspace::PreparationPolicy::Given,
                    ctx,
                );
            } else {
                self.guarded(
                    Action::Project {
                        path: info.mountpoint.clone(),
                        options: self.vaults.options.clone(),
                        remote: self.vaults.remote,
                    },
                    ctx,
                );
            }
            if let Some(bookmark) = bookmark {
                self.restore_encrypted_bookmark_shares(bookmark, &info.mountpoint);
            }
        }
        if let Some((info, locked, message, active)) = closed {
            let shared_exit = active
                && self.vaults.after_lock == AfterLock::Quit
                && !locked
                && message
                    .starts_with("Another RODE window still has this encrypted project open.");
            self.vaults.locking = false;
            self.vaults.message = if locked {
                format!("Locked · {}", info.cipherdir)
            } else {
                format!(
                    "Still UNLOCKED at {}. Stop jobs and other views before locking: {message}",
                    info.mountpoint
                )
            };
            if active && (locked || shared_exit) {
                let after = std::mem::take(&mut self.vaults.after_lock);
                self.vaults.active = None;
                self.vaults.needs_lock = false;
                if active_project {
                    match after {
                        AfterLock::Disconnect => {
                            self.finish_project_close(
                                workspace::CloseTarget::Disconnect,
                                workspace::LeaveReason::VaultLock,
                                ctx,
                            );
                        }
                        AfterLock::Project => self.finish_project_close(
                            workspace::CloseTarget::Welcome,
                            workspace::LeaveReason::VaultLock,
                            ctx,
                        ),
                        AfterLock::Quit => {
                            self.clear_project(
                                documents::Retention::Discard,
                                workspace::LeaveReason::VaultLock,
                            );
                            self.workspace.clear_project_context();
                        }
                    }
                }
                self.status = if shared_exit {
                    "Encrypted project remains open in another RODE window"
                } else if after == AfterLock::Disconnect {
                    "SSH disconnected · encrypted project locked"
                } else {
                    "Encrypted project locked"
                }
                .into();
                self.dialog = Dialog::None;
                if after == AfterLock::Quit {
                    self.request_exit(ctx);
                }
            } else if !active {
                self.vaults.pending = None;
                self.vaults.needs_lock = !locked
                    && !message
                        .starts_with("Another RODE window still has this encrypted project open.");
            }
            if !locked && !shared_exit {
                // Unlock failure and cleanup refusal can arrive in one poll.
                // Preserve both: the cleanup reason explains why exit is blocked.
                errors.push(self.vaults.message.clone());
            }
        }
        if !errors.is_empty() {
            self.vaults.locking = false;
            self.vaults.message = errors.join("\n");
            let mut end = self.vaults.message.len().min(16 * 1024);
            while !self.vaults.message.is_char_boundary(end) {
                end -= 1;
            }
            self.vaults.message.truncate(end);
            if let Some(client) = self.vaults.pending.take() {
                self.vaults.release(client);
            }
            self.notify(self.vaults.message.clone(), true);
        }
        if !self.workspace.preparing()
            && self.pending.as_ref().is_none()
            && let Some(client) = self.vaults.staged.take()
        {
            self.vaults.release(client);
        }
        if !self.vaults.locking && self.vaults.work.load(Ordering::Acquire) == 0 {
            self.documents.resume_readers();
        }
        if self.vaults.locking || !self.vaults.closing.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

fn password_field(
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

#[cfg(test)]
pub(in crate::app) mod tests {
    use super::*;
    use crate::agent;
    fn active(locked: bool) -> (EditorApp, egui::Context) {
        active_reply(locked, "Stop jobs first")
    }
    pub(in crate::app) fn active_reply(locked: bool, message: &str) -> (EditorApp, egui::Context) {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        let reply = serde_json::json!({"kind":"closed", "info":{"cipherdir":"/cipher","mountpoint":"/plain"}, "locked":locked, "message":message});
        let code = format!(
            "import json,sys\nfor line in sys.stdin:\n print({},flush=True)\n",
            serde_json::to_string(&reply.to_string()).unwrap()
        );
        let code = code
            + &format!(
                " if json.loads(line).get('action')=='release' or (json.loads(line).get('action')=='close' and {}): break\n",
                if locked || message.starts_with("Another RODE window") {
                    "True"
                } else {
                    "False"
                }
            );
        let mut client = fixture_client(code);
        client.info = Some(vault::Info {
            cipherdir: "/cipher".into(),
            mountpoint: "/plain".into(),
        });
        app.vaults.active = Some(client);
        app.workspace.activate(
            "/plain".into(),
            None,
            sandbox::Plan {
                root: "/plain".into(),
                ..Default::default()
            },
            Default::default(),
        );
        app.new_file();
        app.documents[0].set_dirty_fixture(false);
        (app, ctx)
    }
    pub(super) fn fixture_client(code: String) -> Client {
        let session = crate::process::Session::start(
            crate::process::Launch {
                native_debug: false,
                argv: vec!["python3".into(), "-u".into(), "-c".into(), code],
                plan: sandbox::Plan {
                    root: "/".into(),
                    ..Default::default()
                },
                remote: None,
                python: String::new(),
                python_program: false,
                line_limit: 64 * 1024,
            },
            Arc::new(|| {}),
        )
        .unwrap();
        Client {
            settings: vault::Settings::default(),
            session,
            info: None,
            remote: None,
            finished: false,
        }
    }

    #[test]
    fn close_releases_temporary_shells_and_waits_for_process_cleanup() {
        for hidden in [false, true] {
            let (mut app, ctx) = active(true);
            let (terminal, stream) =
                Terminal::fixture_native(&ctx, "Automatic project shell".into());
            app.add_terminal_view(terminal, "project-shell".into(), "Project shell".into());
            let _other = if hidden {
                let (terminal, stream) = Terminal::stream(&ctx, "Debugger output".into(), |_| {});
                app.add_terminal_view(terminal, "debug-output".into(), "Debugger output".into());
                Some(stream)
            } else {
                None
            };
            app.guarded(Action::CloseProject, &ctx);
            assert!(app.vaults.locking);
            app.poll_vaults(&ctx);
            assert!(app.terminal.is_none());
            assert!(app.sessions.lifetime_pending());
            assert!(!app.vaults.lock_sent);
            assert!(!app.documents.is_empty());
            // The actual terminal waiter publishes this only after reaping.
            stream.end();
            let until = Instant::now() + Duration::from_secs(5);
            while app.vaults.has_active() {
                app.poll_vaults(&ctx);
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.documents.is_empty());
        }
    }

    fn agent_view(
        persistence: agent::Persistence,
        busy: bool,
        queued: bool,
    ) -> agent::protocol::Chat {
        let mut client = crate::agent::background::Client::test_style_view(
            agent::Personality::Default,
            agent::Personality::Default,
        );
        let state = client.state.as_mut().unwrap();
        state.info.persistent = persistence;
        state.info.busy = busy;
        state.chat.connected = true;
        state.chat.busy = busy;
        if queued {
            state.queue.items.push(rode_agent_core::queue::Item {
                id: 1,
                text: "Accepted work".into(),
                files: vec![],
            });
        }
        let mut chat = agent::protocol::Chat::default();
        chat.restore(agent::history::Restored::Native(Box::new(client)));
        chat
    }

    #[test]
    fn encrypted_lock_ends_idle_auto_agents_and_waits_for_shutdown_acknowledgement() {
        for persistence in [agent::Persistence::Auto, agent::Persistence::Off] {
            let (mut app, ctx) = active(true);
            app.agents.chat = agent_view(persistence, false, false);
            app.guarded(Action::CloseProject, &ctx);
            assert!(app.vaults.locking, "{persistence:?}");
            assert!(app.agents.chat.stopping());
            assert!(app.agents.chat.work_pending());
            assert_eq!(app.agents.chat.persistence(), persistence);
            app.poll_vaults(&ctx);
            assert!(!app.vaults.lock_sent, "Agent shutdown is not acknowledged");
            assert!(app.vaults.has_active());
            assert!(!app.documents.is_empty());
        }
    }

    #[test]
    fn encrypted_lock_preserves_busy_auto_agents_queued_work_and_explicit_persistence() {
        for (persistence, busy, queued) in [
            (agent::Persistence::Auto, true, false),
            (agent::Persistence::Auto, false, true),
            (agent::Persistence::On, false, false),
            (agent::Persistence::On, true, false),
        ] {
            let (mut app, ctx) = active(true);
            app.agents.chat = agent_view(persistence, busy, queued);
            app.guarded(Action::CloseProject, &ctx);
            assert!(!app.vaults.locking && !app.vaults.lock_sent);
            assert!(!app.agents.chat.stopping());
            assert!(app.agents.chat.connected());
            assert_eq!(app.agents.chat.busy, busy);
            assert_eq!(app.agents.chat.persistence(), persistence);
            assert_eq!(
                app.agents.chat.queue_view().unwrap().items.len(),
                usize::from(queued)
            );
            assert!(app.vaults.has_active());
            assert!(!app.documents.is_empty());
        }
    }

    #[test]
    fn persistent_shells_still_require_explicit_end_without_dropping_the_view() {
        let (mut app, ctx) = active(true);
        let (terminal, _stream) =
            Terminal::fixture_native_with_persistence(&ctx, "Persistent shell".into(), true);
        app.add_terminal_view(
            terminal,
            "persistent-shell".into(),
            "Persistent shell".into(),
        );
        app.guarded(Action::CloseProject, &ctx);
        app.poll_vaults(&ctx);
        assert!(!app.vaults.locking && !app.vaults.lock_sent);
        assert!(app.terminal.as_ref().unwrap().is_alive());
        assert!(!app.documents.is_empty());
        assert!(app.vaults.message.contains("persistent terminal"));
    }
    #[test]
    fn close_and_disconnect_wait_for_verified_encrypted_unmount() {
        for disconnect in [false, true] {
            for locked in [false, true] {
                let (mut app, ctx) = active(locked);
                let mut workspace = crate::app::tests::remote_workspace();
                workspace.root = "/plain".into();
                workspace.plan.root = "/plain".into();
                workspace.remote.as_mut().unwrap().profile.root = "/plain".into();
                app.vaults.active.as_mut().unwrap().remote = workspace.remote.clone();
                app.workspace.set_fixture(Some(workspace));
                app.presentation.show_connections();
                let area = app.presentation.area;
                let sidebar = app.presentation.sidebar;
                let work = app.vaults.work();
                app.guarded(
                    if disconnect {
                        Action::Disconnect
                    } else {
                        Action::CloseProject
                    },
                    &ctx,
                );
                assert!(app.vaults.locking && !app.vaults.lock_sent);
                assert!(app.workspace.as_ref().unwrap().connected);
                assert_eq!(app.documents.len(), 1);
                drop(work);
                let until = Instant::now() + Duration::from_secs(5);
                while app.vaults.locking {
                    assert!(Instant::now() < until, "Lock response was not processed");
                    app.poll_vaults(&ctx);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(app.documents.is_empty(), locked);
                assert_eq!(app.vaults.has_active(), !locked);
                if locked && disconnect {
                    assert!(app.workspace.is_none());
                } else {
                    assert!(app.workspace.as_ref().unwrap().connected);
                    assert_eq!(app.workspace.project_open(), !locked);
                }
                if disconnect {
                    assert_eq!(app.presentation.area, area);
                    assert_eq!(app.presentation.sidebar, sidebar);
                }
                if locked && !disconnect {
                    assert_eq!(app.presentation.area, areas::Area::Welcome);
                } else if !locked {
                    assert!(app.vaults.message.contains("Still UNLOCKED"));
                }
            }
        }
    }
    #[test]
    fn disconnected_vault_dialog_and_footer_do_not_claim_a_verified_unlock() {
        for lost in [false, true] {
            let (mut app, ctx) = active(true);
            app.vaults.lost = lost;
            app.encrypted_dialog();
            let mut output = None;
            for _ in 0..3 {
                output = Some(ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1100., 900.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        app.statusbar(ctx);
                        app.dialogs(ctx);
                    },
                ));
            }
            let output = output.unwrap();
            let text = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            let expected = if lost {
                "LOCK STATE UNKNOWN"
            } else {
                "UNLOCKED"
            };
            assert!(
                text.contains(if lost {
                    "Encrypted · unknown"
                } else {
                    "Encrypted · unlocked"
                }),
                "{text}"
            );
            assert!(app.dialog == Dialog::Encrypted);
            assert!(text.contains(&format!("{expected} · /cipher")), "{text}");
            if lost {
                assert!(!text.contains("UNLOCKED"), "{text}");
                assert!(text.contains("Verify & lock"), "{text}");
            }
        }
    }
    #[test]
    fn encrypted_footer_fits_and_opens_lock_controls_without_an_extra_header() {
        for remote in [false, true] {
            let (mut app, ctx) = active(true);
            if remote {
                let mut workspace = super::super::tests::remote_workspace();
                workspace.root = "/plain".into();
                app.vaults.active.as_mut().unwrap().remote = workspace.remote.clone();
                app.workspace.set_fixture(Some(workspace));
            }
            // A long path must yield room to the encryption and host indicators.
            app.workspace.as_mut().unwrap().root =
                format!("/plain/{}", "long-project-folder/".repeat(20));
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join("footer.json");
            ui_probe::install_at(&ctx, path.clone());
            for (lost, locking) in [(false, false), (false, true), (true, true)] {
                app.vaults.lost = lost;
                app.vaults.locking = locking;
                // Keep the remote lease visible even if recovery restores local CWD.
                if lost {
                    app.workspace.as_mut().unwrap().remote = None;
                }
                let status = app.vaults.status().unwrap();
                assert!(status.details.contains(if remote {
                    "SSH · researcher@test-host"
                } else {
                    "LOCAL"
                }));
                assert_eq!(status.uncertain, lost);
                if lost {
                    assert!(!status.details.contains("UNLOCKED"));
                    assert_eq!(status.compact_label, "Unknown");
                }
                for (width, scale) in [(1380., 1.), (850., 1.), (480., 1.), (480., 1.5)] {
                    ctx.set_zoom_factor(scale);
                    for theme in ["studio", "phosphor", "sumie-dark", "atelier-light"] {
                        app.select_theme(theme, &ctx);
                        for _ in 0..2 {
                            let _ = ctx.run(
                                egui::RawInput {
                                    screen_rect: Some(egui::Rect::from_min_size(
                                        egui::Pos2::ZERO,
                                        egui::vec2(width, 900.),
                                    )),
                                    ..Default::default()
                                },
                                |ctx| {
                                    app.titlebar(ctx);
                                    let top = ctx.available_rect().top();
                                    app.statusbar(ctx);
                                    assert_eq!(
                                        ctx.available_rect().top(),
                                        top,
                                        "Encrypted status consumed an extra header"
                                    );
                                },
                            );
                        }
                        let state: serde_json::Value =
                            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                        let buttons = state["buttons"].as_array().unwrap();
                        let controls: Vec<_> = [
                            "status-connection",
                            "status-project",
                            "status-encryption",
                            "status-access",
                            "appearance-menu",
                        ]
                        .into_iter()
                        .map(|name| {
                            let control = buttons
                                .iter()
                                .find(|b| b["name"] == name)
                                .unwrap_or_else(|| panic!("Missing {name}: {state}"));
                            let [x1, y1, x2, y2]: [f32; 4] =
                                serde_json::from_value(control["rect"].clone()).unwrap();
                            egui::Rect::from_min_max(egui::pos2(x1, y1), egui::pos2(x2, y2))
                        })
                        .collect();
                        let bounds = ctx.content_rect();
                        let footer = egui::Rect::from_min_max(
                            egui::pos2(bounds.left(), bounds.bottom() - 27.),
                            bounds.max,
                        );
                        for (i, control) in controls.iter().enumerate() {
                            assert!(
                                footer.contains_rect(*control),
                                "Footer escapes at {width}/{scale}/{theme}: {state}"
                            );
                            assert!(
                                controls[i + 1..]
                                    .iter()
                                    .all(|other| !other.intersects(*control)),
                                "Overlapping footer at {width}/{scale}/{theme}: {state}"
                            );
                        }
                    }
                }
            }
            app.vaults.locking = false;
            // Activate the real footer control; it must retain access to recovery/lock UI.
            ctx.set_zoom_factor(1.);
            let frame = |app: &mut EditorApp, events| {
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1100., 900.),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ctx| app.statusbar(ctx),
                )
            };
            for _ in 0..3 {
                let _ = frame(&mut app, vec![]);
            }
            let state: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let button = state["buttons"]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b["name"] == "status-encryption")
                .unwrap();
            let [x1, y1, x2, y2]: [f32; 4] =
                serde_json::from_value(button["rect"].clone()).unwrap();
            assert_eq!(button["enabled"], true, "{state}");
            let point = egui::pos2((x1 + x2) / 2., (y1 + y2) / 2.);
            let _ = frame(&mut app, vec![egui::Event::PointerMoved(point)]);
            for pressed in [true, false] {
                let _ = frame(
                    &mut app,
                    vec![
                        egui::Event::PointerMoved(point),
                        egui::Event::PointerButton {
                            pos: point,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Default::default(),
                        },
                    ],
                );
            }
            assert!(app.dialog == Dialog::Encrypted);
            app.encrypted_open_dialog();
            assert!(app.dialog == Dialog::Folder && app.project_picker.encrypted);
            assert_eq!(app.project_picker.path, "/cipher");
            assert_eq!(app.project_picker.remote, remote);
        }
    }
    #[test]
    fn lost_leases_cannot_reactivate_through_folder_open_or_a_late_preparation() {
        for prepared in [false, true] {
            let project = tempfile::tempdir().unwrap();
            let root = project.path().to_string_lossy().into_owned();
            let (mut app, ctx) = active(true);
            app.vaults
                .active
                .as_mut()
                .unwrap()
                .info
                .as_mut()
                .unwrap()
                .mountpoint = root.clone();
            app.workspace.activate(
                root.clone(),
                None,
                sandbox::Plan {
                    root: root.clone(),
                    ..Default::default()
                },
                Default::default(),
            );
            let action = if prepared {
                let response = files::local(&Request::Prepare {
                    path: root.clone(),
                    sandbox: Default::default(),
                })
                .unwrap();
                let id = app.workspace.begin_preparation();
                assert!(app.workspace.finish_preparation(id));
                app.workspace.hold_prepared(
                    id,
                    workspace::Prepared {
                        policy: workspace::PreparationPolicy::Given,
                        response,
                        remote: false,
                        options: Default::default(),
                        open_file: None,
                        keep_buffers: true,
                        approved_documents: app.documents.versions(),
                    },
                );
                Action::PreparedProject { id }
            } else {
                Action::Project {
                    path: root.clone(),
                    remote: false,
                    options: Default::default(),
                }
            };
            app.vaults.lost = true;
            app.workspace.suspend_project();
            app.guarded(action, &ctx);
            assert!(
                !app.workspace.preparing(),
                "An unknown lease must not admit project preparation"
            );
            assert!(
                !app.workspace.as_ref().unwrap().ready,
                "A late plaintext preparation must not restore encrypted access"
            );
            assert!(app.vaults.lost);
            assert!(app.pending.is_none());
            assert!(app.notice.as_ref().unwrap().0.contains("Unlock"));
            // An explicit unlock is allowed to stage a newly verified lease.
            let (mut unlocked, _) = active(true);
            let mut lease = unlocked.vaults.active.take().unwrap();
            lease.info.as_mut().unwrap().mountpoint = root.clone();
            app.vaults.staged = Some(lease);
            assert_eq!(
                app.vaults.admission(Transition::Project(&root, None)),
                Barrier::None
            );
        }
    }
    #[test]
    fn project_release_retires_every_lease_once_and_waits_for_captured_work() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        let client = || {
            let reply = serde_json::json!({"kind":"closed", "info":{"cipherdir":"/cipher","mountpoint":"/plain"}, "locked":true,"message":"Locked"});
            let mut client = fixture_client(format!(
                "import sys\nfor line in sys.stdin:\n print({},flush=True)\n break\n",
                serde_json::to_string(&reply.to_string()).unwrap()
            ));
            client.info = Some(vault::Info {
                cipherdir: "/cipher".into(),
                mountpoint: "/plain".into(),
            });
            client
        };
        app.vaults.active = Some(client());
        app.vaults.pending = Some(client());
        app.vaults.staged = Some(client());
        let work = app.vaults.work();
        app.vaults.release_project();
        app.vaults.release_project();
        assert!(
            app.vaults.active.is_none()
                && app.vaults.pending.is_none()
                && app.vaults.staged.is_none()
        );
        assert_eq!(app.vaults.closing.len(), 3);
        app.poll_vaults(&ctx);
        assert!(app.vaults.closing.iter().all(|(_, sent)| !sent));
        drop(work);
        let until = Instant::now() + Duration::from_secs(5);
        while !app.vaults.closing.is_empty() {
            assert!(
                Instant::now() < until,
                "Lease releases were not acknowledged"
            );
            app.poll_vaults(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.vaults.cleanup_pending());
    }
    #[test]
    fn staged_lease_survives_nonmodal_input_wait_and_releases_after_cancellation() {
        let project = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.new_file();
        app.documents[0].acknowledge_save("source.txt".into(), "".into(), "revision".into());
        let input = |events| egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000., 700.),
            )),
            ..Default::default()
        };
        for _ in 0..2 {
            let _ = ctx.run(input(vec![]), |ctx| {
                app.route_input(ctx);
                app.editor(ctx);
            });
        }
        app.vaults.staged = Some(fixture_client(
            "import sys\nfor line in sys.stdin: pass\n".into(),
        ));
        let mut request = Some(Action::Project {
            path: project.path().to_string_lossy().into(),
            remote: false,
            options: Default::default(),
        });
        let _ = ctx.run(
            input(vec![egui::Event::Text("pending edit".into())]),
            |ctx| {
                app.route_input(ctx);
                if let Some(action) = request.take() {
                    app.guarded(action, ctx);
                    assert!(app.pending.as_ref().is_some());
                    assert!(!app.pending.modal());
                    app.poll_vaults(ctx);
                    assert!(
                        app.vaults.staged.is_some(),
                        "Input admission still owns the staged lease"
                    );
                    assert!(app.vaults.closing.is_empty());
                }
                app.editor(ctx);
                app.handle_close_request(ctx);
            },
        );
        assert_eq!(app.documents[0].text, "pending edit");
        assert!(app.pending.modal());
        assert!(app.vaults.staged.is_some());
        app.cancel_guarded_action();
        app.poll_vaults(&ctx);
        assert!(app.vaults.staged.is_none());
        assert_eq!(app.vaults.closing.len(), 1);
    }
    #[test]
    fn failed_unlock_preserves_cleanup_refusal_and_keeps_exit_guarded() {
        for locked in [true, false] {
            let ctx = egui::Context::default();
            let cc = eframe::CreationContext::_new_kittest(ctx.clone());
            let mut app = EditorApp::new(&cc, Startup::default());
            let error =
                serde_json::json!({"kind":"error", "message":"No verified encrypted mount"});
            let closed = serde_json::json!({"kind":"closed", "info":{"cipherdir":"/cipher","mountpoint":"/plain"}, "locked":locked, "message":"Cannot verify other mount namespaces; project remains unlocked"});
            let code = format!(
                "print({}, flush=True)\nprint({}, flush=True)\n",
                serde_json::to_string(&error.to_string()).unwrap(),
                serde_json::to_string(&closed.to_string()).unwrap(),
            );
            let client = fixture_client(code);
            let until = Instant::now() + Duration::from_secs(5);
            // Put both replies in the same poll, as on a fast CI helper.
            while !client.session.is_finished() {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
            app.vaults.pending = Some(client);
            app.poll_vaults(&ctx);
            assert!(app.vaults.message.contains("No verified encrypted mount"));
            assert_eq!(
                app.vaults
                    .message
                    .contains("Cannot verify other mount namespaces"),
                !locked
            );
            assert_eq!(app.vaults.needs_lock, !locked);
            crate::app::lifecycle::tests::native_close(&mut app, &ctx);
            assert_eq!(app.exit.closing(), locked);
        }
    }
    #[test]
    fn native_window_close_waits_for_verified_lock_even_with_clean_buffers() {
        for locked in [false, true] {
            let (mut app, ctx) = active(locked);
            let work = app.vaults.work();
            crate::app::lifecycle::tests::native_close(&mut app, &ctx);
            assert!(app.vaults.locking);
            assert!(!app.exit.closing());
            app.poll_vaults(&ctx);
            assert!(!app.vaults.lock_sent);
            drop(work);
            let until = Instant::now() + Duration::from_secs(5);
            while app.vaults.locking {
                assert!(Instant::now() < until);
                app.poll_vaults(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(app.exit.closing(), locked);
            assert_eq!(app.vaults.active.is_none(), locked);
        }
    }
    #[test]
    fn locking_waits_for_operations_and_failed_lock_preserves_buffers_and_prevents_exit() {
        let (mut app, ctx) = active(false);
        app.documents[0].fixture_content().text = "keep text".into();
        let work = app.vaults.work();
        app.lock_encrypted(AfterLock::Quit, &ctx);
        app.poll_vaults(&ctx);
        assert!(app.vaults.locking && !app.vaults.lock_sent);
        assert!(!app.exit.closing());
        drop(work);
        let until = Instant::now() + Duration::from_secs(5);
        while app.vaults.locking {
            assert!(Instant::now() < until);
            app.poll_vaults(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.vaults.active.is_some());
        assert!(!app.exit.closing());
        assert_eq!(app.documents[0].text, "keep text");
        assert!(app.vaults.message.contains("UNLOCKED"));
    }
    #[test]
    fn a_shared_view_can_exit_and_a_lost_connection_cannot_claim_to_lock() {
        let (mut app, ctx) = active_reply(
            false,
            "Another RODE window still has this encrypted project open.",
        );
        app.lock_encrypted(AfterLock::Quit, &ctx);
        let until = Instant::now() + Duration::from_secs(5);
        while !app.exit.closing() {
            assert!(Instant::now() < until);
            app.poll_vaults(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.vaults.active.is_none());
        assert!(app.status.contains("another RODE window"));
        let (mut app, ctx) = active(true);
        app.vaults.lost = true;
        app.lock_encrypted(AfterLock::Quit, &ctx);
        assert!(!app.exit.closing() && app.vaults.locking);
        assert!(app.dialog == Dialog::Encrypted);
        assert!(!app.vaults.lock_sent);
        assert!(!app.documents.is_empty());
    }
    #[test]
    fn unexpected_host_cleanup_preserves_dirty_buffers() {
        let (mut app, ctx) = active(true);
        app.documents[0].fixture_content().text = "do not discard on network loss".into();
        app.documents[0].set_dirty_fixture(true);
        app.vaults
            .active
            .as_ref()
            .unwrap()
            .session
            .send(&serde_json::json!({"action":"release"}))
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while !app.vaults.lost {
            assert!(Instant::now() < until);
            app.poll_vaults(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.documents[0].text, "do not discard on network loss");
        assert!(app.documents[0].dirty());
        assert!(app.vaults.active.is_some());
        assert!(!app.exit.closing());
        assert!(app.vaults.released);
        app.guarded(Action::Quit, &ctx);
        assert!(matches!(app.pending.as_ref(), Some(Action::Quit)));
        app.cancel_guarded_action(); // Explicitly discard through the existing guard.
        app.perform_fixture(Action::Quit, &ctx);
        assert!(app.exit.closing());
    }
    #[test]
    fn ssh_loss_restores_local_cwd_without_adopting_late_encrypted_lease_events() {
        let (mut app, ctx) = active(true);
        let mut workspace = crate::app::tests::remote_workspace();
        workspace.root = "/plain".into();
        workspace.remote.as_mut().unwrap().profile.root = "/plain".into();
        app.vaults.active.as_mut().unwrap().remote = workspace.remote.clone();
        app.workspace.set_fixture(Some(workspace));
        app.documents[0].fixture_content().path = Some("/plain/main.rs".into());
        app.documents[0].fixture_content().text = "unsaved encrypted source".into();
        app.documents[0].set_dirty_fixture(true);
        app.detach_ssh(documents::Retention::Keep, &ctx);
        assert!(app.workspace.is_none());
        assert!(app.vaults.active.is_some());
        assert!(app.vaults.lost);
        assert!(app.documents[0].path.is_none());
        assert_eq!(app.documents[0].text, "unsaved encrypted source");
        app.encrypted_dialog();
        assert!(app.dialog == Dialog::Encrypted);
        app.encrypted_open_dialog();
        assert!(app.project_picker.remote);
        app.lock_encrypted(AfterLock::Quit, &ctx);
        assert!(!app.exit.closing() && !app.vaults.locking);
        app.restore_local_workspace(&ctx);
        let until = Instant::now() + Duration::from_secs(5);
        while app.workspace.preparing() {
            assert!(Instant::now() < until);
            app.poll(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.project_ready());
        let cwd = app.workspace.as_ref().unwrap().root.clone();
        assert!(app.workspace.as_ref().unwrap().remote.is_none());
        assert!(app.vaults.recovery_required());
        assert_eq!(
            app.vaults.admission(Transition::Connection),
            Barrier::MustLock
        );
        app.new_file();
        app.documents[1].fixture_content().text = "local draft".into();
        app.vaults
            .active
            .as_ref()
            .unwrap()
            .session
            .send(&serde_json::json!({"action":"release"}))
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while !app.vaults.active.as_ref().unwrap().session.is_finished() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        app.poll_vaults(&ctx);
        assert!(
            app.project_ready(),
            "The old lease cannot suspend the local CWD"
        );
        assert_eq!(app.workspace.as_ref().unwrap().root, cwd);
        assert_eq!(app.documents[0].text, "unsaved encrypted source");
        assert_eq!(app.documents[1].text, "local draft");
        assert!(app.documents[0].is_recovery());
        assert!(app.vaults.recovery_required());
    }
    #[test]
    fn cancelled_unlock_cleanup_waits_for_file_operations_and_exit_waits_for_cleanup() {
        let (mut app, ctx) = active(true);
        let client = app.vaults.active.take().unwrap();
        let work = app.vaults.work();
        app.vaults.release(client);
        app.poll_vaults(&ctx);
        assert_eq!(app.vaults.closing.len(), 1);
        assert!(!app.vaults.closing[0].1);
        app.perform_fixture(Action::Quit, &ctx);
        assert!(!app.exit.closing());
        drop(work);
        let until = Instant::now() + Duration::from_secs(5);
        while app.vaults.cleanup_pending() {
            assert!(Instant::now() < until);
            app.poll_vaults(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        app.perform_fixture(Action::Quit, &ctx);
        assert!(app.exit.closing());
    }
    #[test]
    fn lock_and_exit_keep_unsaved_change_protection() {
        let (mut app, ctx) = active(true);
        app.documents[0].fixture_content().text = "unsaved".into();
        app.documents[0].set_dirty_fixture(true);
        app.guarded(Action::LockEncrypted, &ctx);
        assert!(matches!(app.pending.as_ref(), Some(Action::LockEncrypted)));
        assert!(!app.vaults.locking);
        app.cancel_guarded_action();
        app.guarded(Action::Quit, &ctx);
        assert!(matches!(app.pending.as_ref(), Some(Action::Quit)));
        assert!(!app.exit.closing() && !app.vaults.locking);
    }
    #[test]
    fn successful_lock_clears_plaintext_tabs_and_dialog_cancel_clears_passwords() {
        let (mut app, ctx) = active(true);
        app.vaults.password = "secret".into();
        app.vaults.confirmation = "secret".into();
        app.cancel_encrypted_dialog();
        assert!(app.vaults.password.is_empty() && app.vaults.confirmation.is_empty());
        app.lock_encrypted(AfterLock::Project, &ctx);
        let until = Instant::now() + Duration::from_secs(5);
        while app.vaults.active.is_some() {
            assert!(Instant::now() < until);
            app.poll_vaults(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.documents.is_empty());
        assert!(app.workspace.is_none());
        assert_eq!(app.status, "Encrypted project locked");
    }
}
