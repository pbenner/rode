//! Model profiles and disposable views of host-owned inference runtimes.
use super::*;
mod form;
#[cfg(test)]
mod tests;
use crate::slurm;
use rode_runtime_core::{
    inference::Profile,
    service::{Info, Spec, Start},
};

#[derive(Default)]
pub(super) struct State {
    open: bool,
    draft: Profile,
    target: Option<slurm::Target>,
    keep: bool,
    owners: Vec<Owner>,
    error: String,
    confirm: Option<String>,
    folder: Option<Folder>,
    dismissing: HashSet<String>,
    cleanups: Vec<Arc<AtomicBool>>,
    allocation: Option<Allocation>,
}
/// A new allocation is selected only from its exact owner name once the
/// scheduler acknowledges it. Failed/queued requests never become host launches.
enum Allocation {
    Submitting,
    Waiting(String),
    Failed,
}
struct Owner {
    name: String,
    root: String,
    id: String,
    client: crate::runtime::Client,
}
#[derive(Default)]
struct Folder {
    browser: file_browser::State,
    list: navigation::List,
    pending: Option<mpsc::Receiver<Result<crate::files::Response, String>>>,
    requested: Option<(u64, String)>,
    selected: Option<String>,
}
impl State {
    fn release(&mut self, root: Option<&str>) {
        self.owners.retain(|owner| {
            if root.is_some_and(|root| root != owner.root) {
                return true;
            }
            self.cleanups.push(owner.client.cleanup());
            false
        });
        self.dismissing
            .retain(|id| self.owners.iter().any(|o| &o.id == id));
        self.folder = None;
        self.open = false;
        self.target = None;
        self.allocation = None;
    }
    fn persistent_for(&self, root: &str) -> bool {
        self.owners.iter().any(|o| {
            o.root == root
                && o.client.persistent()
                && o.client.info.as_ref().is_none_or(|i| i.alive)
        })
    }
    pub(super) fn reset_draft(&mut self) {
        self.open = false;
        self.folder = None;
        self.target = None;
        self.allocation = None;
        self.error.clear();
    }
    pub(super) fn leave(&mut self) {
        self.release(None);
    }
    pub(super) fn lifetime_pending(&self) -> bool {
        self.cleanups
            .iter()
            .any(|alive| alive.load(Ordering::Acquire))
            || self
                .owners
                .iter()
                .any(|owner| owner.client.pending() || owner.client.is_stopping())
    }
    pub(super) fn close_for_lock(&mut self, root: &str) -> Result<(), String> {
        if self.persistent_for(root) {
            return Err("Stop this project's persistent servers in Model servers before locking the encrypted project.".into());
        }
        self.release(Some(root));
        Ok(())
    }
    pub(super) fn allocation_submitted(&mut self) {
        self.allocation = Some(Allocation::Submitting);
    }
    pub(super) fn allocation_created(&mut self, info: Option<&rode_session::Info>) {
        if matches!(self.allocation, Some(Allocation::Submitting)) {
            self.allocation = Some(
                if let Some(info) = info.filter(|i| slurm_view::is_owner(i)) {
                    Allocation::Waiting(slurm::owner_name(&info.id))
                } else {
                    self.error = "Allocation creation failed. Choose an execution target or create another allocation.".into();
                    Allocation::Failed
                },
            );
        }
    }
}
impl EditorApp {
    pub(in crate::app) fn open_model_server(&mut self, target: Option<slurm::Target>) {
        self.models.draft = self
            .workbench
            .model_profiles()
            .first()
            .cloned()
            .unwrap_or_default();
        self.models.target = target;
        self.models.open = true;
        self.models.keep = false;
        self.models.folder = None;
        self.models.error.clear();
        self.models.allocation = None;
    }
    pub(in crate::app) fn model_servers_tick(&mut self, ctx: &egui::Context) {
        self.models
            .cleanups
            .retain(|alive| alive.load(Ordering::Acquire));
        if self.models.lifetime_pending() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        if let Some(Allocation::Waiting(name)) = &self.models.allocation {
            if let Some(job) = self
                .slurm
                .snapshot
                .as_ref()
                .and_then(|s| s.jobs.iter().find(|job| &job.name == name))
            {
                self.models.target = Some(slurm::Target {
                    id: job.id.clone(),
                    name: job.name.clone(),
                    queue: self.slurm_programs().0,
                    runner: self.workbench.slurm_allocation().runner.clone(),
                });
                if job.state == "RUNNING" && job.id.bytes().all(|b| b.is_ascii_digit()) {
                    self.models.allocation = None;
                }
            } else if self.slurm.allocation_ended(name) {
                self.models.error = "The allocation ended before becoming ready. Check its scheduler log in Slurm, then choose a target or create another allocation.".into();
                self.models.allocation = Some(Allocation::Failed);
            }
        }
        for owner in &mut self.models.owners {
            owner.client.poll();
            if owner.client.pending() || owner.client.is_stopping() {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
        let previous = self.models.owners.len();
        let dismissing = &mut self.models.dismissing;
        self.models.owners.retain(|owner| {
            if !dismissing.contains(&owner.id) || owner.client.is_stopping() {
                return true;
            }
            dismissing.remove(&owner.id);
            // An unsuccessful cleanup remains visible and can be retried.
            !owner.client.ended()
        });
        if self.models.owners.len() != previous {
            self.refresh_background_runtimes(ctx);
        }
        let visible = self.panel_visible(Panel::Models)
            || (self.panel_visible(Panel::Agent) && self.agents.model_server_settings_open());
        if visible {
            if self.sessions_model_refresh_due() {
                self.refresh_background_runtimes(ctx);
            }
            ctx.request_repaint_after(Duration::from_secs(2));
        }
    }
    /// Only scheduler-backed selections need queue polling. Local inference does
    /// not require Slurm to be installed or queried when this panel opens.
    pub(in crate::app) fn model_scheduler_needed(&self) -> bool {
        matches!(
            self.models.allocation,
            Some(Allocation::Submitting | Allocation::Waiting(_))
        ) || (self.panel_visible(Panel::Models) && self.models.open && self.models.target.is_some())
    }
    pub(in crate::app) fn owns_model_server(&self, id: &str) -> bool {
        self.models
            .owners
            .iter()
            .any(|o| o.id == id && !o.client.offline() && !o.client.ended())
    }
    pub(in crate::app) fn model_server_infos(&self) -> Vec<Info> {
        let mut items = self.background_model_servers();
        for owner in &self.models.owners {
            if let Some(info) = &owner.client.info {
                // Discovery is authoritative when a log attachment has failed.
                // Its last snapshot cannot establish readiness or ownership.
                if owner.client.offline() && items.iter().any(|i| i.id == info.id) {
                    continue;
                }
                items.retain(|i| i.id != info.id);
                let mut info = info.clone();
                // End removes the host record, so no final snapshot is
                // guaranteed. A cached Ready snapshot must not re-enable it.
                if owner.client.is_stopping() || owner.client.ended() {
                    info.alive = false;
                    info.busy = false;
                    info.status = if owner.client.is_stopping() {
                        "Stopping…"
                    } else {
                        "Stopped"
                    }
                    .into();
                } else if owner.client.offline() && info.alive {
                    info.busy = true;
                    info.status = "Connection lost".into();
                }
                items.push(info);
            }
        }
        items
    }
    pub(in crate::app) fn attach_model_server(
        &mut self,
        info: Info,
        ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        let previous = self.models.owners.iter().position(|o| o.id == info.id);
        if let Some(index) = previous {
            let client = &self.models.owners[index].client;
            if !client.offline() && !client.ended() {
                return Ok(());
            }
        }
        let wake = ctx.clone();
        let client = crate::runtime::Client::attach(
            self.session_plan(),
            self.session_remote(),
            info.clone(),
            Arc::new(move || wake.request_repaint()),
        )?;
        let owner = Owner {
            name: info.name.clone(),
            root: info.root,
            id: info.id,
            client,
        };
        if let Some(index) = previous {
            self.models.owners[index] = owner;
        } else {
            self.models.owners.push(owner);
        }
        Ok(())
    }
    fn start_model_server(&mut self, ctx: &egui::Context) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.models.allocation.is_none(),
            "Wait for the allocation or choose an execution target."
        );
        let profile = self.models.draft.clone();
        profile.validate()?;
        let plan = self.session_plan();
        let policy = crate::sessions::fingerprint(&plan);
        let target = self.models.target.clone();
        if self.model_server_infos().iter().any(|i| {
            i.alive
                && i.policy == policy
                && i.configuration == profile.model_id
                && i.target == target.as_ref().map(|t| serde_json::to_value(t).unwrap())
        }) {
            anyhow::bail!(
                "A server with this model ID and execution target already exists. Select it in Agent settings or stop it first."
            );
        }
        self.workbench.save_model_profile(profile.clone())?;
        let python = self.agent_python();
        let argv = if let Some(target) = &target {
            target.inference_argv(&plan, &python)?
        } else {
            vec![
                plan.native_helper
                    .clone()
                    .unwrap_or(std::env::current_exe()?.to_string_lossy().into()),
                "--inference-worker".into(),
            ]
        };
        let id = rode_session::new_id()?;
        let spec = Spec {
            sources: Default::default(),
            id: id.clone(),
            name: profile.name.clone(),
            root: plan.root.clone(),
            policy,
            mode: plan.label().into(),
            document: String::new(),
            argv,
            prefix: vec![],
            env: Default::default(),
            python,
            python_program: false,
            persistent: self.models.keep,
            target: target.as_ref().map(serde_json::to_value).transpose()?,
            start: Start::Inference { profile },
        };
        let name = spec.name.clone();
        let wake = ctx.clone();
        let client = crate::runtime::Client::start(
            plan.clone(),
            self.session_remote(),
            spec,
            Arc::new(move || wake.request_repaint()),
        )?;
        self.models.owners.push(Owner {
            name,
            root: plan.root,
            id,
            client,
        });
        self.models.open = false;
        Ok(())
    }
    pub(in crate::app) fn model_servers_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        layout::heading(
            ui,
            "Model servers",
            "Run inference on the project host or a Slurm allocation, then select the server in Chat.",
            palette,
        );
        let host = self
            .session_remote()
            .map(|r| format!("SSH · {}", r.profile.endpoint()))
            .unwrap_or_else(|| "Local host".into());
        ui.label(palette.tag(host));
        ui.horizontal_wrapped(|ui| {
            let start = ui.add_enabled(
                self.terminal_creation_ready(),
                crate::keyboard::Button::new(
                    RichText::new("Start model server…")
                        .color(palette.background)
                        .strong(),
                )
                .fill(palette.accent),
            );
            ui_probe::button(ui, "model-server-new", &start);
            if start.clicked() {
                self.open_model_server(None);
            }
            if crate::keyboard::button(ui, "Refresh").clicked() {
                self.refresh_background_runtimes(ctx);
            }
        });
        egui::ScrollArea::vertical().id_salt("model-servers").auto_shrink([false, false]).show(ui, |ui| {
            if !self.models.open && self.models.owners.is_empty() && self.model_server_infos().is_empty() {
                ui.label("No model servers. Start one on this host's CPU/GPU, or choose a Slurm allocation.");
            }
            self.model_server_contents_ui(ui, ctx);
        });
    }
    fn model_server_contents_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        for owner in self
            .models
            .owners
            .iter()
            .filter(|o| o.client.info.is_none())
        {
            ui.strong(&owner.name);
            if let Some(error) = &owner.client.error {
                ui.colored_label(palette.error, error);
            } else {
                ui.label("Starting model server…");
            }
        }
        if !self.models.error.is_empty() {
            ui.colored_label(palette.error, &self.models.error);
        }
        if self.models.open {
            self.model_server_form(ui, ctx);
        }
        for info in self.model_server_infos().into_iter() {
            ui.push_id(("model-server", &info.id), |ui| {
            layout::card(ui, palette, |ui| {
                let mut reveal_confirm = false;
                let mut attach = false;
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&info.name);
                    let label = ui.label(palette.tag(&info.status));
                    ui_probe::button(ui, &format!("model-server-status:{}", info.status), &label);
                    ui.label(&info.configuration);
                });
                ui.horizontal_wrapped(|ui| {
                    let destination = info.target
                        .as_ref()
                        .and_then(|t| t["id"].as_str())
                        .map(|id| format!("Slurm allocation {id}"))
                        .unwrap_or_else(|| "Project host".into());
                    let label = ui.strong(&destination);
                    ui_probe::value(ui, &format!("model-server-target:{}", info.id), &label, &destination);
                    if info.target.is_none() {
                        label.on_hover_text("Runs directly on the project host. To use an allocation, select it under Run on before starting the server.");
                    }
                    ui.label(palette.tag(&info.mode));
                });
                if let Some(profile) = self.models.owners.iter()
                    .find(|owner| owner.id == info.id)
                    .and_then(|owner| owner.client.state.as_ref())
                    .and_then(|state| state.inference.as_ref())
                    .and_then(|view| view.profile.as_ref())
                    .filter(|profile| profile.backend == rode_runtime_core::inference::Backend::Colibri)
                {
                    let label = ui.label(format!("Thinking request: {}", profile.colibri_thinking.label()));
                    ui_probe::value(ui, &format!("model-server-thinking:{}", info.id), &label, profile.colibri_thinking.label());
                }
                ui.add(egui::Label::new(RichText::new(&info.root).color(palette.muted)).truncate())
                    .on_hover_text(&info.root);
                ui.horizontal_wrapped(|ui| {
                    if let Some(owner) = self.models.owners.iter_mut().find(|o| o.id == info.id) {
                        let stop = ui.add_enabled(
                            info.alive && !owner.client.is_stopping(),
                            crate::keyboard::Button::outlined("Stop server"),
                        );
                        ui_probe::button(ui, &format!("model-server-stop:{}", info.id), &stop);
                        if stop.clicked() {
                            self.models.confirm = Some(info.id.clone());
                            reveal_confirm = true;
                        }
                        let mut keep = owner.client.persistent();
                        if ui
                            .add_enabled_ui(
                                info.alive
                                    && owner.client.connected()
                                    && !owner.client.is_stopping(),
                                |ui| {
                                    crate::keyboard::checkbox(
                                        ui,
                                        &mut keep,
                                        "Keep after disconnect",
                                    )
                                },
                            )
                            .inner
                            .changed()
                            && let Err(error) = owner.client.set_persistent(keep)
                        {
                            self.models.error = error.to_string();
                        }
                        if owner.client.offline() {
                            let reconnect = ui.add_enabled(
                                !info.attached,
                                crate::keyboard::Button::outlined("Reconnect log"),
                            );
                            ui_probe::button(
                                ui,
                                &format!("model-server-reconnect:{}", info.id),
                                &reconnect,
                            );
                            attach = reconnect.clicked();
                        }
                    } else {
                        let button = ui.add_enabled(
                            !info.attached,
                            crate::keyboard::Button::new("Open server log"),
                        );
                        attach = button.clicked();
                    }
                    if !info.alive {
                        let edit = ui.add(crate::keyboard::Button::outlined("Edit profile…"));
                        ui_probe::button(ui, &format!("model-server-edit:{}", info.id), &edit);
                        if edit.clicked() {
                            self.models.error = self
                                .edit_model_server(&info)
                                .err()
                                .map(|error| error.to_string())
                                .unwrap_or_default();
                        }
                        if let Some(owner) = self.models.owners.iter_mut().find(|o| o.id == info.id)
                        {
                            let dismiss = ui.add_enabled(
                                !owner.client.is_stopping(),
                                crate::keyboard::Button::outlined("Dismiss"),
                            );
                            ui_probe::button(
                                ui,
                                &format!("model-server-dismiss:{}", info.id),
                                &dismiss,
                            );
                            if dismiss.clicked() {
                                owner.client.end();
                                self.models.dismissing.insert(info.id.clone());
                            }
                        }
                    }
                });
                if attach {
                    self.models.error = self
                        .attach_model_server(info.clone(), ctx)
                        .err()
                        .map(|error| error.to_string())
                        .unwrap_or_default();
                }
                if let Some(owner) = self.models.owners.iter().find(|o| o.id == info.id) {
                    if let Some(state) = &owner.client.state {
                        if !state.error.is_empty() {
                            ui.colored_label(palette.error, &state.error);
                        }
                        if let Some(model) = &state.inference {
                            ui.collapsing("Model server log", |ui| {
                                ui.add(
                                    egui::Label::new(egui::RichText::new(&model.logs).monospace())
                                        .wrap(),
                                );
                            });
                        }
                    }
                    if let Some(error) = &owner.client.error
                        && owner.client.state.as_ref().map(|s| &s.error) != Some(error)
                    {
                        ui.colored_label(palette.error, error);
                    }
                }
                if self.models.confirm.as_deref() == Some(&info.id) {
                    ui.label("Stop this model server? Connected agents will lose their model connection. The allocation remains available.");
                    ui.horizontal(|ui| {
                        let button =
                            ui.add(crate::keyboard::Button::outlined("Confirm stop server"));
                        ui_probe::button(ui, "model-server-stop-confirm", &button);
                        if button.clicked() {
                            if let Some(owner) =
                                self.models.owners.iter_mut().find(|o| o.id == info.id)
                            {
                                owner.client.end();
                            }
                            self.models.confirm = None;
                        }
                        if crate::keyboard::button(ui, "Cancel").clicked() {
                            self.models.confirm = None;
                        }
                    });
                }
                if reveal_confirm {
                    ui.scroll_to_cursor(Some(Align::BOTTOM));
                }
            });
            });
        }
    }
}
