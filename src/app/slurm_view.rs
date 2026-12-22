//! Host-scoped Slurm allocation owners, scheduler state and shared target selection.
//! Allocator attachments are progress/lifetime leases, never interactive terminal tabs.
use super::sessions::{Confirm, Job};
mod allocations;
mod form;
pub(super) mod overview;
mod readiness;
pub(super) mod resources;
#[cfg(test)]
mod tests;
use super::*;
use crate::{project, sessions as service, slurm};
use anyhow::Context as _;

const ALLOCATION_LIFETIME_HELP: &str = "Keep this allocation when no RODE window or workload is using it. Running terminals, kernels, debuggers and model servers keep it active regardless of this setting.";

#[derive(Default)]
pub(super) struct State {
    pub snapshot: Option<slurm::Snapshot>,
    pub error: String,
    pub busy: bool,
    pub last: Option<Instant>,
    pub draft: slurm::Allocation,
    pub form_error: String,
    pub keep: bool,
    cancelling: bool,
    cleanups: Vec<Arc<AtomicBool>>,
    host: String,
    owners: Vec<Owner>,
    readiness: readiness::Readiness,
    pub(super) overview: overview::State,
}
struct Owner {
    info: rode_session::Info,
    view: Terminal,
}

/// Reservations have a stable scheduler identity independent of editable session names.
pub(super) fn is_owner(info: &rode_session::Info) -> bool {
    info.execution_target.is_none()
        && info.allocation.as_deref() == Some(slurm::owner_name(&info.id).as_str())
}

impl State {
    /// Retire host-scoped leases and discovery only when the connection changes.
    pub(super) fn select_host(&mut self, host: String) -> bool {
        if self.host == host {
            return false;
        }
        self.release_views(None);
        self.reset_cache();
        self.readiness = Default::default();
        self.host = host;
        true
    }
    /// Detect failure of the specific reservation being prepared for a consumer.
    pub(super) fn allocation_ended(&self, name: &str) -> bool {
        self.owners
            .iter()
            .any(|owner| owner.info.allocation.as_deref() == Some(name) && !owner.view.is_alive())
    }
    /// Retain asynchronous attachment shutdown acknowledgements across host changes.
    fn release_views(&mut self, root: Option<&str>) {
        self.owners.retain(|owner| {
            if root.is_some_and(|root| owner.info.root != root) {
                return true;
            }
            if owner.view.is_alive() {
                self.cleanups.push(owner.view.alive.clone());
            }
            if let Some(name) = &owner.info.allocation {
                self.readiness.forget(name);
            }
            false
        });
    }

    pub(super) fn lifetime_pending(&self) -> bool {
        self.cancelling
            || self
                .cleanups
                .iter()
                .any(|alive| alive.load(Ordering::Acquire))
    }

    /// An encrypted project's allocator can retain its working directory even
    /// with no compute step. Persistent owners need an explicit release first.
    pub(super) fn close_for_lock(&mut self, root: &str) -> Result<(), String> {
        if self.owners.iter().any(|owner| {
            owner.info.root == root && owner.view.is_alive() && owner.view.persistent()
        }) {
            return Err("Release this project's persistent allocations in Slurm before locking the encrypted project.".into());
        }
        self.release_views(Some(root));
        Ok(())
    }

    pub(super) fn leave(&mut self) {
        self.release_views(None);
    }

    pub(super) fn complete(&mut self, result: Result<project::Response, String>) -> bool {
        self.busy = false;
        self.cancelling = false;
        match result {
            Ok(project::Response::Slurm(snapshot)) => {
                self.readiness.observe(&snapshot, Instant::now());
                self.snapshot = Some(snapshot);
                self.error.clear();
            }
            Ok(project::Response::Command(output)) if output.success() => {
                self.error.clear();
                return true;
            }
            Ok(project::Response::Command(output)) => self.error = output.stderr + &output.stdout,
            Ok(_) => self.error = "Unexpected scheduler response".into(),
            Err(error) => self.error = error,
        }
        false
    }

    pub fn reset_cache(&mut self) {
        self.snapshot = None;
        self.error.clear();
        self.busy = false;
        self.cancelling = false;
        self.last = None;
        self.overview.reset();
    }
    /// Keep polling this window's submitted reservations until their first ready state.
    pub(super) fn waiting_for_allocations(&self) -> bool {
        self.readiness.waiting()
    }
    pub(super) fn watch_allocation(&mut self, info: &rode_session::Info) {
        if self
            .owners
            .iter()
            .any(|owner| owner.info.id == info.id && owner.view.is_alive())
            && let Some(name) = &info.allocation
        {
            self.readiness.watch(name.clone(), Instant::now());
        }
    }
    /// Submit a scheduler read or confirmed cancellation with captured executable choices.
    pub(super) fn refresh_slurm(
        &mut self,
        cancel: Option<String>,
        root: String,
        queue: String,
        cancel_program: String,
        work: execution::Work,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.cancelling = cancel.is_some();
        self.last = Some(Instant::now());
        let job = if cancel.is_some() {
            Job::Release
        } else {
            Job::Slurm
        };
        let request = Request::Tool {
            request: project::Request::Slurm {
                root,
                queue,
                cancel_program,
                cancel,
            },
        };
        std::thread::spawn(move || {
            let result = work
                .target
                .request(&request)
                .and_then(|response| response.tool.context("Missing Slurm response"))
                .map_err(|error| format!("{error:#}"));
            work.send(WorkspaceEvent::Session { job, result });
        });
    }
}

/// One picker and scheduler snapshot for terminals, notebooks and the debugger.
/// Pending/array jobs remain visible but cannot accidentally start host work.
pub(super) fn target_picker(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash,
    selected: &mut Option<slurm::Target>,
    snapshot: Option<&slurm::Snapshot>,
    programs: (&str, &str),
    probe: &str,
) -> bool {
    let before = selected.clone();
    let response = crate::keyboard::ComboBox::new(id, "Execution target")
        .width(ui.available_width().clamp(1., 260.))
        .truncate()
        .selected_text(
            selected
                .as_ref()
                .map(|target| format!("Slurm {}", target.id))
                .unwrap_or_else(|| "Project host".into()),
        )
        .show_ui(ui, |ui| {
            target_choices(ui, selected, snapshot, programs, probe);
        })
        .response;
    ui_probe::button(ui, probe, &response);
    ui_probe::value(
        ui,
        &format!("{probe}-value"),
        &response,
        selected.as_ref().map(|t| t.id.as_str()).unwrap_or("host"),
    );
    *selected != before
}

/// Shared target rows for inline creation menus and notebook/debugger selectors.
/// They edit a selection only; launching remains the caller's explicit action.
pub(super) fn target_choices(
    ui: &mut egui::Ui,
    selected: &mut Option<slurm::Target>,
    snapshot: Option<&slurm::Snapshot>,
    programs: (&str, &str),
    probe: &str,
) -> bool {
    let host = crate::keyboard::selectable_value(ui, selected, None, "Project host");
    ui_probe::button(ui, &format!("{probe}:host"), &host);
    let mut chosen = host.clicked();
    if let Some(snapshot) = snapshot {
        for job in &snapshot.jobs {
            let runnable = job.state == "RUNNING" && job.id.bytes().all(|b| b.is_ascii_digit());
            let target = slurm::Target {
                id: job.id.clone(),
                name: job.name.clone(),
                queue: programs.0.into(),
                runner: programs.1.into(),
            };
            let row = ui
                .add_enabled_ui(runnable, |ui| {
                    crate::keyboard::selectable_value(
                        ui,
                        selected,
                        Some(target),
                        format!(
                            "{} · {} · {} · {} left",
                            job.id, job.state, job.nodes, job.remaining
                        ),
                    )
                })
                .inner;
            ui_probe::button(ui, &format!("{probe}:{}", job.id), &row);
            chosen |= row.clicked();
        }
    }
    chosen
}

impl EditorApp {
    /// Scheduler queries and releases are host management, independent of workload policy.
    pub(super) fn refresh_slurm(&mut self, cancel: Option<String>, ctx: &egui::Context) {
        if self.slurm.busy {
            return;
        }
        let root = self.session_plan().root;
        let (queue, cancel_program) = self.slurm_programs();
        let work = self.capture_work(execution::Scope::Host, ctx);
        self.slurm
            .refresh_slurm(cancel, root, queue, cancel_program, work);
    }

    /// Discovery only observes other windows' allocation owners. Opening a log
    /// explicitly attaches a lease; merely listing jobs cannot keep them alive.
    fn allocation_owner_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, name: &str) {
        let mut change = None;
        let mut attach = None;
        let owners: Vec<_> = self
            .sessions
            .available
            .iter()
            .filter(|info| is_owner(info) && info.allocation.as_deref() == Some(name))
            .cloned()
            .collect();
        for info in owners {
            let owner = self
                .slurm
                .owners
                .iter()
                .find(|owner| owner.info.id == info.id && owner.view.is_alive());
            ui.horizontal_wrapped(|ui| {
                let mut keep = owner.map_or(info.persistent, |owner| owner.view.persistent());
                let response = ui
                    .add_enabled_ui(!self.session_busy() && owner.is_some_and(|owner| owner.view.attached()), |ui| {
                        crate::keyboard::checkbox(ui, &mut keep, "Keep after disconnect")
                    })
                    .inner;
                response.clone().on_hover_text(ALLOCATION_LIFETIME_HELP).on_disabled_hover_text("Open the scheduler log and wait for its connection before changing this allocation's lifetime.");
                ui_probe::button(ui, &format!("slurm-keep:{}", info.id), &response);
                if response.changed() {
                    change = Some((info.id.clone(), info.policy.clone(), keep));
                }
                if owner.is_none() {
                    let open = ui.add(crate::keyboard::Button::outlined("Open scheduler log"));
                    ui_probe::button(ui, &format!("slurm-owner-attach:{}", info.id), &open);
                    if open.clicked() { attach = Some(info.clone()); }
                }
            });
            if let Some(owner) = owner {
                ui.collapsing("Scheduler log", |ui| {
                    ui.monospace(owner.view.contents());
                });
            }
        }
        if let Some((id, policy, persistent)) = change {
            self.sessions.persistence_pending = true;
            self.session_request(
                service::Operation::SetPersistence {
                    id,
                    policy,
                    persistent,
                },
                Job::Persistence,
                ctx,
            );
        }
        if let Some(info) = attach
            && let Some(backend) = self.sessions.backend.clone()
        {
            self.attach_allocation_owner(info, &backend, ctx);
        }
    }

    /// Resolve the active shell's placement; unavailable scheduler state remains
    /// explicitly Slurm and cannot silently turn a new shell into host work.
    pub(super) fn current_terminal_target(&self) -> Option<slurm::Target> {
        self.sessions
            .active
            .as_ref()?
            .native
            .as_ref()?
            .execution_target
            .clone()
    }

    pub(super) fn attach_allocation_owner(
        &mut self,
        info: rode_session::Info,
        backend: &service::Reply,
        ctx: &egui::Context,
    ) {
        if let Some(owner) = self
            .slurm
            .owners
            .iter_mut()
            .find(|owner| owner.info.id == info.id && owner.view.is_alive())
        {
            owner.info = info;
            return;
        }
        match Terminal::native_session(ctx, self.session_remote().as_ref(), backend, &info) {
            Ok(view) => {
                self.slurm.owners.retain(|owner| owner.info.id != info.id);
                self.slurm.owners.push(Owner { info, view });
            }
            Err(error) => {
                self.slurm.error = format!("Cannot attach allocation progress: {error:#}")
            }
        }
    }

    /// The allocation lease belongs to this host connection, not to a panel or
    /// project folder. Switching projects keeps it; changing hosts releases it
    /// according to its acknowledged Keep-after-disconnect setting.
    pub(super) fn slurm_tick(&mut self, ctx: &egui::Context) {
        self.slurm
            .cleanups
            .retain(|alive| alive.load(Ordering::Acquire));
        if !self.slurm.cleanups.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let visible = self.panel_visible(Panel::Slurm);
        for owner in &self.slurm.owners {
            owner.view.set_visible(visible);
        }
        if self
            .workspace
            .as_ref()
            .is_some_and(|w| !w.connected || !w.ready)
        {
            return;
        }
        if visible {
            self.slurm_overview_tick(ctx);
        }
        for owner in &mut self.slurm.owners {
            if owner.info.alive && !owner.view.is_alive() {
                owner.info.alive = false;
                self.slurm.last = None;
            }
            if !owner.view.is_alive()
                && let Some(name) = &owner.info.allocation
            {
                self.slurm.readiness.forget(name);
            }
        }
        // A ready allocation must not erase an error the user has not dismissed.
        if !self.notice.as_ref().is_some_and(|(_, error, _)| *error) {
            let ready = self.slurm.readiness.take_ready();
            if !ready.is_empty() {
                self.notify(ready.join("\n"), false);
            }
        }
        // Keep recent failed/ended progress visible instead of erasing scheduler
        // diagnostics when salloc exits before its job reaches the queue.
        while self
            .slurm
            .owners
            .iter()
            .filter(|owner| !owner.view.is_alive())
            .count()
            > 8
        {
            if let Some(at) = self
                .slurm
                .owners
                .iter()
                .position(|owner| !owner.view.is_alive())
            {
                self.slurm.owners.remove(at);
            }
        }
        if visible
            && self
                .sessions
                .last
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(2))
        {
            self.refresh_sessions(ctx);
        }
    }

    pub(super) fn slurm_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        layout::header(
            ui,
            "Slurm",
            "Reserve resources once, then use them for terminals, notebooks, debugging or model inference.",
            palette,
            |ui| {
                let new = ui.add_enabled(
                    self.terminal_creation_ready(),
                    crate::keyboard::Button::new(
                        RichText::new("New allocation")
                            .color(palette.background)
                            .strong(),
                    )
                    .fill(palette.accent),
                );
                ui_probe::button(ui, "slurm-new", &new);
                if new.clicked() {
                    self.open_slurm(ctx);
                }
                if crate::keyboard::button(ui, "Refresh").clicked() {
                    self.refresh_slurm(None, ctx);
                    self.refresh_sessions(ctx);
                    self.refresh_slurm_overview(ctx);
                }
                if self.slurm.busy || self.sessions.starting {
                    ui.spinner();
                }
            },
        );
        let host = self
            .session_remote()
            .map(|r| format!("SSH · {}", r.profile.endpoint()))
            .unwrap_or_else(|| "Local host".into());
        self.session_confirmation(ui, ctx);
        egui::ScrollArea::vertical().id_salt("slurm-allocations").auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(palette.tag(host));
                ui.collapsing("Scheduler commands", |ui| self.slurm_settings_ui(ui));
            });
            self.slurm_overview_ui(ui);
            let heading = ui.strong("Your allocations");
            ui_probe::button(ui, "slurm-own-allocations", &heading);
            self.slurm_allocations_ui(ui, ctx);
            if self.slurm.snapshot.as_ref().is_some_and(|snapshot| snapshot.jobs.is_empty()) && !self.sessions.available.iter().any(is_owner) && self.slurm.owners.is_empty() {
                ui.label("No allocations on this host. Create one, then select it as an execution target.");
            }
        });
    }
}
