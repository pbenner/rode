//! Application-level coordination for project-owned services.
//! Domain controllers retain their jobs and cleanup acknowledgements; this
//! module orders polling, scheduler discovery, context reset and pending exits.
use super::*;
mod runtimes;
pub(super) use runtimes::State;

impl EditorApp {
    /// Capture the active project sandbox plan, or the default plan rooted at the current
    /// directory.
    /// Individual workloads apply their explicit execution-mode choice separately.
    pub(in crate::app) fn session_plan(&self) -> sandbox::Plan {
        self.workspace
            .as_ref()
            .map(|workspace| workspace.plan.clone())
            .unwrap_or_else(|| sandbox::Plan {
                root: std::env::current_dir()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into(),
                ..Default::default()
            })
    }
    /// Capture the selected project host for a host-owned service.
    pub(super) fn session_remote(&self) -> Option<Remote> {
        self.workspace
            .as_ref()
            .and_then(|workspace| workspace.remote.clone())
    }
    /// Retire project discovery while preserving acknowledged runtime-shutdown ownership.
    pub(super) fn reset_project_services(&mut self) {
        self.sessions.reset_context();
        self.project_services.reset_context();
        self.welcome_services = Default::default();
        self.slurm.reset_cache();
        self.models.reset_draft();
    }
    /// Drain runtime completions, advance waiting exits and refresh visible session/scheduler caches.
    pub(super) fn project_services_tick(&mut self, ctx: &egui::Context) {
        let host = self
            .session_remote()
            .map(|remote| serde_json::to_string(&remote.profile).unwrap_or_default())
            .unwrap_or_else(|| "LOCAL".into());
        if self.slurm.select_host(host) {
            self.models.leave();
        }
        self.slurm_tick(ctx);
        self.model_servers_tick(ctx);
        self.poll_runtimes(ctx);
        self.sessions.poll_cleanup();
        if self.advance_exit(ctx) {
            return;
        }
        for terminal in self.terminal.iter().chain(self.ssh_master.iter()) {
            terminal.set_visible(self.terminal_any_visible());
        }
        let manager = self.dialog == Dialog::Sessions;
        let allocation_visible = self.terminal_any_visible()
            && self
                .sessions
                .active
                .as_ref()
                .and_then(|m| m.native.as_ref())
                .is_some_and(|info| info.allocation.is_some())
            && self.terminal.as_ref().is_some_and(Terminal::is_alive);
        if manager
            && self
                .sessions
                .last
                .is_none_or(|time| time.elapsed() >= Duration::from_secs(2))
        {
            self.refresh_sessions(ctx);
        }
        let notebook_allocation = self
            .documents
            .iter()
            .any(|doc| doc.notebook().is_some_and(|v| v.uses_slurm()));
        let scheduler_needed = self.panel_visible(Panel::Slurm)
            || self.panel_visible(Panel::Debug)
            || self.model_scheduler_needed()
            || self.slurm.waiting_for_allocations();
        if (scheduler_needed
            || allocation_visible
            || notebook_allocation
            || matches!(self.dialog, Dialog::Slurm | Dialog::SlurmModel))
            && self
                .slurm
                .last
                .is_none_or(|time| time.elapsed() >= Duration::from_secs(5))
        {
            self.refresh_slurm(None, ctx);
        }
        if manager
            || scheduler_needed
            || allocation_visible
            || notebook_allocation
            || matches!(self.dialog, Dialog::Slurm | Dialog::SlurmModel)
        {
            ctx.request_repaint_after(Duration::from_secs(2));
        }
    }
}
