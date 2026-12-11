//! Advance lock phases only after project work and host unmount acknowledge completion.
use super::*;

impl EditorApp {
    /// Begin guarded locking only after owned jobs/views can stop. The captured
    /// continuation runs after verified cleanup; refusal keeps the window recoverable.
    pub(in crate::app) fn lock_encrypted(&mut self, after: AfterLock, ctx: &egui::Context) {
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
        if self.vaults.connection.lost()
            && let Err(error) = self.vaults.recovery_lock_request(self.workspace.as_ref())
        {
            self.vaults.form.message = error.to_string();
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
        self.vaults.phase = LockPhase::ClosingViews(after);
        self.vaults.form.message =
            "Waiting for project operations to finish before locking…".into();
        self.set_dialog(Dialog::Encrypted);
        ctx.request_repaint();
    }
    /// A lost coordinator is replaced with a one-shot lock-only client. Normal
    /// leases retain their existing command protocol and shared-view policy.
    pub(super) fn send_encrypted_lock(
        &mut self,
        start: impl FnOnce(vault::Open, Option<Remote>) -> anyhow::Result<Client>,
    ) -> anyhow::Result<()> {
        if self.vaults.connection.lost() {
            let (request, remote) = self.vaults.recovery_lock_request(self.workspace.as_ref())?;
            if let Some(previous) = &self.vaults.active
                && !previous.session.is_finished()
            {
                // Its own lingering lease must not be mistaken for another
                // window's responsibility when Quit checks shared ownership.
                previous.session.stop();
                self.vaults.form.message =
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
                "action": if self.vaults.phase.after() == AfterLock::Quit { "close" } else { "lock" }
            }))?;
        }
        self.vaults.phase = LockPhase::AwaitingUnmount(self.vaults.phase.after());
        self.vaults.form.message = "Verifying and locking encrypted filesystem…".into();
        Ok(())
    }
    /// Advance unlock/lease/unmount acknowledgements, waiting for tracked work and
    /// controller cleanup before sending lock; failures never publish a locked state.
    pub(in crate::app) fn poll_vaults(&mut self, ctx: &egui::Context) {
        if self.vaults.phase.waiting_for_views() {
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
                Ok(closed) => {
                    if closed {
                        self.vaults.phase = LockPhase::DrainingWork(self.vaults.phase.after());
                    }
                }
                Err(error) => {
                    self.abort_encrypted_lock(&error);
                    self.notify(error, true);
                }
            }
        }
        if self.vaults.phase.waiting_for_work()
            && !self.runtime_work_pending()
            && !self.agent_installation_pending()
            && self.vaults.work.load(Ordering::Acquire) == 0
            && self.vaults.active.is_some()
        {
            let wake = ctx.clone();
            if let Err(error) = self.send_encrypted_lock(|request, remote| {
                Client::start(request, remote, Arc::new(move || wake.request_repaint()))
            }) {
                self.vaults.phase = LockPhase::Idle;
                self.vaults.form.message = error.to_string();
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
                                if self.vaults.phase.awaiting_unmount() {
                                    if self.vaults.connection.lost() {
                                        // Lock-only recovery returns once, including on refusal.
                                        client.finished = true;
                                    }
                                    closed = Some((info, locked, message, true));
                                } else {
                                    self.vaults.connection = if locked || message.starts_with("Another RODE window still has this encrypted project open.") { Connection::Released } else { Connection::Unknown };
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
                            self.vaults.connection.lost() && self.vaults.phase.preparing();
                        self.vaults.connection.lose();
                        if active_project {
                            self.workspace.suspend_project();
                        }
                        if !retiring {
                            errors.push(error);
                        }
                    }
                    crate::process::Event::Exited(_) => {
                        let expected = client.finished
                            || (self.vaults.connection.lost() && self.vaults.phase.preparing());
                        client.finished = true;
                        if closed.is_none() && !expected {
                            self.vaults.connection.lose();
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
                                self.vaults.form.settings.cipherdir = info.cipherdir;
                                self.vaults.form.remote = client.remote.is_some();
                                errors.push(format!("Encrypted project remains unlocked at {}. Stop its jobs and use Lock existing mount: {message}", info.mountpoint));
                        },
                        Ok(vault::Reply::Closed { .. }) => client.info = None,
                        _ => {},
                    },
                    crate::process::Event::Exited(_) => {
                        if let Some(info) = &client.info {
                            self.vaults.needs_lock = true;
                            self.vaults.form.settings.cipherdir = info.cipherdir.clone();
                            self.vaults.form.remote = client.remote.is_some();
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
            self.vaults.form.create = false;
            self.vaults.form.unlock = None;
            let bookmark = self.take_unlocked_bookmark(&info);
            self.vaults.staged = self.vaults.pending.take();
            self.dialog = Dialog::None;
            let keep_buffers = self.workspace.as_ref().is_some_and(|w| {
                PathBuf::from(&w.root).starts_with(&info.mountpoint)
                    && w.remote.is_some() == self.vaults.form.remote
            });
            if keep_buffers {
                self.prepare_project(
                    info.mountpoint.clone(),
                    self.vaults.form.options.clone(),
                    self.vaults.form.remote,
                    true,
                    workspace::PreparationPolicy::Given,
                    ctx,
                );
            } else {
                self.guarded(
                    Action::Project {
                        path: info.mountpoint.clone(),
                        options: self.vaults.form.options.clone(),
                        remote: self.vaults.form.remote,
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
                && self.vaults.phase.after() == AfterLock::Quit
                && !locked
                && message
                    .starts_with("Another RODE window still has this encrypted project open.");
            let after = self.vaults.phase.after();
            self.vaults.phase = LockPhase::Idle;
            self.vaults.form.message = if locked {
                format!("Locked · {}", info.cipherdir)
            } else {
                format!(
                    "Still UNLOCKED at {}. Stop jobs and other views before locking: {message}",
                    info.mountpoint
                )
            };
            if active && (locked || shared_exit) {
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
                errors.push(self.vaults.form.message.clone());
            }
        }
        if !errors.is_empty() {
            self.vaults.phase = LockPhase::Idle;
            self.vaults.form.message = errors.join("\n");
            let mut end = self.vaults.form.message.len().min(16 * 1024);
            while !self.vaults.form.message.is_char_boundary(end) {
                end -= 1;
            }
            self.vaults.form.message.truncate(end);
            if let Some(client) = self.vaults.pending.take() {
                self.vaults.release(client);
            }
            self.notify(self.vaults.form.message.clone(), true);
        }
        if !self.workspace.preparing()
            && self.pending.as_ref().is_none()
            && let Some(client) = self.vaults.staged.take()
        {
            self.vaults.release(client);
        }
        if !self.vaults.phase.active() && self.vaults.work.load(Ordering::Acquire) == 0 {
            self.documents.resume_readers();
        }
        if self.vaults.phase.active() || !self.vaults.closing.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}
