//! Mount lease ownership, admission barriers and recovery identity.
use super::*;

impl State {
    /// All opening surfaces share admission; a denied new request must not
    /// replace the backing identity still needed for mount recovery.
    pub(super) fn opening_error(&self, lock_only: bool) -> Option<&'static str> {
        if self.pending.is_some() || self.staged.is_some() {
            Some("Finish the other encrypted-project operation before opening another one.")
        } else if !self.closing.is_empty() || (self.needs_lock && !lock_only) {
            Some(
                "Finish locking the previous encrypted mount before opening another project. Use Lock existing mount.",
            )
        } else if self.active.is_some() && !self.connection.lost() {
            Some("Lock the current encrypted project before opening another one.")
        } else {
            None
        }
    }
    /// Keep lock controls reachable without exposing lease lifecycle mutations
    /// to the chrome. A disconnected lease must never imply a verified unlock.
    pub(in crate::app) fn status(&self) -> Option<Status> {
        let client = self.active.as_ref()?;
        let info = client.info.as_ref()?;
        let (label, compact_label) = if self.connection.lost() {
            ("Encrypted · unknown", "Unknown")
        } else if self.phase.active() {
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
            uncertain: self.connection.lost(),
        })
    }
    /// Every encrypted-project surface must distinguish an acknowledged mount
    /// from a disconnected lease whose current state cannot be verified.
    pub(super) fn lock_status(&self) -> &'static str {
        if self.connection.lost() {
            "LOCK STATE UNKNOWN"
        } else {
            "UNLOCKED"
        }
    }
    /// Present locking state without exposing mutation of the lease lifecycle.
    pub(in crate::app) fn locking(&self) -> bool {
        self.phase.active()
    }
    /// Retire every project lease exactly once; captured work still delays release.
    pub(in crate::app) fn release_project(&mut self) {
        for client in [self.active.take(), self.staged.take(), self.pending.take()]
            .into_iter()
            .flatten()
        {
            self.release(client);
        }
    }
    /// Set synthetic pending-cleanup state for lifecycle admission tests.
    #[cfg(test)]
    pub(in crate::app) fn set_cleanup_required_fixture(&mut self, required: bool) {
        self.needs_lock = required;
    }
    /// Set synthetic locking state for lifecycle admission tests.
    #[cfg(test)]
    pub(in crate::app) fn set_locking_fixture(&mut self, locking: bool) {
        self.phase = if locking {
            LockPhase::DrainingWork(AfterLock::Project)
        } else {
            LockPhase::Idle
        };
    }
    #[cfg(test)]
    /// Inspect whether host unmount has been requested in lifecycle regressions.
    pub(in crate::app) fn lock_sent_fixture(&self) -> bool {
        self.phase.awaiting_unmount()
    }
    /// Project the next quit action from active, lost and cleanup lease state. Unacknowledged
    /// cleanup cannot be reported as a closed mount.
    pub(in crate::app) fn quit_policy(&self) -> QuitPolicy {
        if self.pending.is_some() || self.staged.is_some() || self.cleanup_pending() {
            QuitPolicy::RecoveryRequired
        } else if self.active.is_some() && self.connection.released() {
            QuitPolicy::ClearLostProject
        } else if self.active.is_some() {
            QuitPolicy::Lock
        } else {
            QuitPolicy::Close
        }
    }
    /// Whether an active encrypted lease is retained, including a disconnected recovery lease.
    pub(in crate::app) fn has_active(&self) -> bool {
        self.active.is_some()
    }
    /// Bookmark only a verified mount, using its captured recipe rather than
    /// mutable form drafts or its temporary decrypted path.
    pub(in crate::app) fn bookmark_settings(
        &self,
        root: &str,
        remote: Option<&Remote>,
    ) -> Option<vault::Settings> {
        if self.connection.lost() || self.phase.active() {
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
    /// Whether an active lease was lost with its connection and requires explicit unlock recovery.
    pub(in crate::app) fn recovery_required(&self) -> bool {
        self.connection.lost() && self.active.is_some()
    }
    /// Recover mount management from retained storage identity without reopening
    /// decrypted files or accepting a different host from the project picker.
    pub(super) fn recovery_lock_request(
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
        let mut settings = client.settings.clone();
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
    pub(in crate::app) fn retain_for_disconnect(&mut self) -> RetainedLease {
        RetainedLease(self.active.take())
    }
    /// Restore a retained lease as lost-connection recovery state without granting access through
    /// its old binding.
    pub(in crate::app) fn disconnected(&mut self, retained: RetainedLease) {
        if let Some(client) = retained.0 {
            self.active = Some(client);
            self.connection.lose();
        }
    }
    /// Whether a verified, non-lost lease matches both the requested root and authenticated remote
    /// context.
    pub(in crate::app) fn can_restore_bindings(&self, root: &str, remote: &Remote) -> bool {
        !self.connection.lost()
            && self
                .active
                .as_ref()
                .is_some_and(|client| client.matches(root, Some(remote)))
    }
    /// Adopt a verified staged lease as the active project authority and clear lost/released
    /// recovery markers.
    pub(in crate::app) fn activate_project(&mut self, client: RetainedLease) {
        self.active = client.0;
        self.connection = Connection::Verified;
    }
    /// Evaluate lease barriers without moving resources. Recovery reconnect may preserve lost
    /// state, but project switches must honor lock and cleanup requirements.
    pub(in crate::app) fn admission(&self, transition: Transition<'_>) -> Barrier {
        if self.phase.active() {
            return Barrier::Locking;
        }
        if matches!(transition, Transition::RecoveryConnection) {
            return if self.active.is_some() && !self.connection.lost() {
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
            && self.connection.lost()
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
    pub(in crate::app) fn work(&self) -> Work {
        self.work.fetch_add(1, Ordering::AcqRel);
        Work(self.work.clone())
    }
    /// Retain an unfinished mount client for asynchronous release rather than forgetting its lease.
    pub(in crate::app) fn release(&mut self, client: Client) {
        if client.finished {
            return;
        }
        self.closing.push((client, false));
    }
    /// Report required lock/release work that normal exit must not abandon.
    pub(in crate::app) fn cleanup_pending(&self) -> bool {
        self.needs_lock || !self.closing.is_empty()
    }
    /// Transfer a staged or active lease only when its root and host match the project being prepared.
    pub(in crate::app) fn take_project(
        &mut self,
        root: &str,
        remote: Option<&Remote>,
    ) -> RetainedLease {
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
