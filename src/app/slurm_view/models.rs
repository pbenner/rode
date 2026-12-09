//! Model profiles and disposable views of host-owned inference runtimes.
use super::*;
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
    pub fn release(&mut self, root: Option<&str>, cleanups: &mut Vec<Arc<AtomicBool>>) {
        self.owners.retain(|owner| {
            if root.is_some_and(|root| root != owner.root) {
                return true;
            }
            cleanups.push(owner.client.cleanup());
            false
        });
        self.dismissing
            .retain(|id| self.owners.iter().any(|o| &o.id == id));
        self.folder = None;
        self.open = false;
        self.target = None;
    }
    pub fn persistent_for(&self, root: &str) -> bool {
        self.owners.iter().any(|o| {
            o.root == root
                && o.client.persistent()
                && o.client.info.as_ref().is_none_or(|i| i.alive)
        })
    }
}
impl EditorApp {
    pub(in crate::app) fn open_model_server(&mut self, target: Option<slurm::Target>) {
        self.slurm.models.draft = self
            .workbench
            .model_profiles()
            .first()
            .cloned()
            .unwrap_or_default();
        self.slurm.models.target = target;
        self.slurm.models.open = true;
        self.slurm.models.keep = false;
        self.slurm.models.folder = None;
        self.slurm.models.error.clear();
    }
    pub(in crate::app) fn model_servers_tick(&mut self, ctx: &egui::Context) {
        for owner in &mut self.slurm.models.owners {
            owner.client.poll();
            if owner.client.pending() || owner.client.is_stopping() {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
        let previous = self.slurm.models.owners.len();
        let dismissing = &mut self.slurm.models.dismissing;
        self.slurm.models.owners.retain(|owner| {
            if !dismissing.contains(&owner.id) || owner.client.is_stopping() {
                return true;
            }
            dismissing.remove(&owner.id);
            // An unsuccessful cleanup remains visible and can be retried.
            !owner.client.ended()
        });
        if self.slurm.models.owners.len() != previous {
            self.refresh_background_runtimes(ctx);
        }
        let visible = self.panel_visible(Panel::Slurm)
            || (self.panel_visible(Panel::Agent) && self.agents.model_server_settings_open());
        if visible {
            if self.sessions_model_refresh_due() {
                self.refresh_background_runtimes(ctx);
            }
            ctx.request_repaint_after(Duration::from_secs(2));
        }
    }
    pub(in crate::app) fn owns_model_server(&self, id: &str) -> bool {
        self.slurm
            .models
            .owners
            .iter()
            .any(|o| o.id == id && !o.client.offline() && !o.client.ended())
    }
    pub(in crate::app) fn model_server_infos(&self) -> Vec<Info> {
        let mut items = self.background_model_servers();
        for owner in &self.slurm.models.owners {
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
        let previous = self
            .slurm
            .models
            .owners
            .iter()
            .position(|o| o.id == info.id);
        if let Some(index) = previous {
            let client = &self.slurm.models.owners[index].client;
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
            self.slurm.models.owners[index] = owner;
        } else {
            self.slurm.models.owners.push(owner);
        }
        Ok(())
    }
    fn start_model_server(&mut self, ctx: &egui::Context) -> anyhow::Result<()> {
        let profile = self.slurm.models.draft.clone();
        profile.validate()?;
        let plan = self.session_plan();
        let policy = crate::sessions::fingerprint(&plan);
        let target = self.slurm.models.target.clone();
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
            persistent: self.slurm.models.keep,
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
        self.slurm.models.owners.push(Owner {
            name,
            root: plan.root,
            id,
            client,
        });
        self.slurm.models.open = false;
        Ok(())
    }
    fn edit_model_server(&mut self, info: &Info) -> anyhow::Result<()> {
        anyhow::ensure!(
            info.root == self.root()
                && info.policy == crate::sessions::fingerprint(&self.session_plan()),
            "Open this model server's original project and sandbox policy before editing its profile"
        );
        let profile = self
            .workbench
            .model_profiles()
            .iter()
            .find(|p| p.model_id == info.configuration)
            .cloned()
            .unwrap_or_else(|| Profile {
                name: info.name.clone(),
                model_id: info.configuration.clone(),
                ..Default::default()
            });
        let target = info
            .target
            .as_ref()
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()?;
        self.open_model_server(target);
        self.slurm.models.draft = profile;
        self.slurm.models.keep = info.persistent;
        Ok(())
    }
    fn load_model_folder(&mut self, path: String, ctx: &egui::Context) {
        let Some(folder) = &mut self.slurm.models.folder else {
            return;
        };
        if folder.pending.is_some() {
            return;
        }
        let token = folder.browser.begin(&path);
        folder.requested = Some((token, path.clone()));
        folder.selected = None;
        let (send, receive) = mpsc::channel();
        folder.pending = Some(receive);
        let work = self.capture_work(execution::Scope::Host, ctx);
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let result = work
                .target
                .request(&Request::List { path })
                .map_err(|e| format!("{e:#}"));
            let _ = send.send(result);
            wake.request_repaint();
        });
    }
    fn model_folder_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(folder) = &mut self.slurm.models.folder else {
            return;
        };
        let reply = folder.pending.as_ref().and_then(|r| match r.try_recv() {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err("Folder listing worker ended".into()))
            }
            Err(mpsc::TryRecvError::Empty) => None,
        });
        if let Some(result) = reply {
            folder.pending = None;
            folder.browser.loading = false;
            if folder
                .requested
                .take()
                .is_some_and(|(token, path)| folder.browser.matches(token, &path))
            {
                match result {
                    Ok(response) => folder.browser.loaded(response),
                    Err(error) => folder.browser.error = Some(error),
                }
            }
        }
        let mut path = None;
        let mut choose = false;
        let mut cancel = false;
        ui.group(|ui| {
            ui.strong("Choose prepared model folder");
            ui.horizontal(|ui| {
                if crate::keyboard::button(ui, "Up").clicked() {
                    path = Some(file_browser::parent(&folder.browser.directory));
                }
                let location = ui.add(
                    crate::text_edit::TextEdit::singleline(&mut folder.browser.location)
                        .desired_width((ui.available_width() - 50.).max(40.)),
                );
                if crate::keyboard::button(ui, "Go").clicked()
                    || (location.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    path = Some(folder.browser.location.clone());
                }
            });
            if let Some(error) = &folder.browser.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            let entries: Vec<_> = folder
                .browser
                .entries
                .iter()
                .filter(|e| e.dir)
                .cloned()
                .collect();
            if let Some(choice) = file_browser::rows_with_options(
                ui,
                "model-folder-rows",
                &entries,
                true,
                &mut folder.list,
                "",
                (0, false),
                folder.selected.as_deref(),
                !folder.browser.loading,
                file_browser::RowOptions {
                    height: Some(180.),
                    ..Default::default()
                },
            ) {
                match choice {
                    file_browser::Choice::Open(e) => path = Some(e.path),
                    file_browser::Choice::Select(e) => folder.selected = Some(e.path),
                    file_browser::Choice::Parent => {
                        path = Some(file_browser::parent(&folder.browser.directory))
                    }
                }
            }
            ui.horizontal(|ui| {
                let button = ui.add_enabled(
                    !folder.browser.loading && !folder.browser.directory.is_empty(),
                    crate::keyboard::Button::new("Use this folder"),
                );
                ui_probe::button(ui, "model-folder-use", &button);
                choose = button.clicked();
                cancel = crate::keyboard::button(ui, "Cancel folder selection").clicked();
            });
        });
        if choose {
            self.slurm.models.draft.model = folder
                .selected
                .clone()
                .unwrap_or_else(|| folder.browser.directory.clone());
            self.slurm.models.folder = None;
        } else if cancel {
            self.slurm.models.folder = None;
        } else if let Some(path) = path {
            self.load_model_folder(path, ctx);
        }
    }
    pub(in crate::app) fn model_servers_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        for owner in self
            .slurm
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
        if !self.slurm.models.error.is_empty() {
            ui.colored_label(palette.error, &self.slurm.models.error);
        }
        if self.slurm.models.open {
            layout::card(ui, palette, |ui| {
                ui.strong("Start model server");
                ui.add(egui::Label::new("Colibri is optional. To use it, install it on the selected execution host and choose its executable and prepared model folder.").wrap());
                let profiles = self.workbench.model_profiles().to_vec();
                crate::keyboard::ComboBox::new("model-profile", "Saved model profile")
                    .selected_text(&self.slurm.models.draft.name)
                    .show_ui(ui, |ui| {
                        for profile in profiles {
                            if crate::keyboard::selectable_label(
                                ui,
                                profile == self.slurm.models.draft,
                                &profile.name,
                            )
                            .clicked()
                            {
                                self.slurm.models.draft = profile;
                            }
                        }
                    });
                for (label, name, value) in [
                    (
                        "Profile name",
                        "model-profile-name",
                        &mut self.slurm.models.draft.name,
                    ),
                    (
                        "Colibri executable",
                        "model-program",
                        &mut self.slurm.models.draft.executable,
                    ),
                    (
                        "Model folder",
                        "model-folder",
                        &mut self.slurm.models.draft.model,
                    ),
                    (
                        "Model ID",
                        "model-id",
                        &mut self.slurm.models.draft.model_id,
                    ),
                ] {
                    ui.label(label);
                    let field = ui.add(crate::keyboard::named(
                        label,
                        crate::text_edit::TextEdit::singleline(value)
                            .desired_width(f32::INFINITY)
                            .char_limit(4096),
                    ));
                    ui_probe::button(ui, name, &field);
                    ui_probe::value(ui, &format!("{name}-value"), &field, value);
                }
                if crate::keyboard::button(ui, "Browse model folders…").clicked() {
                    let path = if self.slurm.models.draft.model.is_empty() {
                        self.root()
                    } else {
                        self.slurm.models.draft.model.clone()
                    };
                    self.slurm.models.folder = Some(Folder::default());
                    self.load_model_folder(path, ctx);
                }
                self.model_folder_ui(ui, ctx);
                let programs = (
                    self.slurm_programs().0,
                    self.workbench.slurm_allocation().runner.clone(),
                );
                target_picker(
                    ui,
                    "model-target",
                    &mut self.slurm.models.target,
                    self.slurm.snapshot.as_ref(),
                    (&programs.0, &programs.1),
                    "model-target",
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label("Context tokens");
                    ui.add(
                        egui::DragValue::new(&mut self.slurm.models.draft.context)
                            .range(256..=262144),
                    );
                    ui.label("Output tokens");
                    ui.add(
                        egui::DragValue::new(&mut self.slurm.models.draft.output).range(1..=262144),
                    );
                });
                crate::keyboard::checkbox(
                    ui,
                    &mut self.slurm.models.keep,
                    "Keep server after disconnect",
                );
                crate::keyboard::checkbox(ui, &mut self.slurm.models.draft.gpu, "Use GPU");
                ui.small("Uses the project sandbox policy. Model files, Colibri and GPU drivers must be available on the execution host. For Slurm, keep the allocation alive too.");
                ui.horizontal(|ui| {
                    let start = ui.add_enabled(
                        self.terminal_creation_ready(),
                        crate::keyboard::Button::new(
                            RichText::new("Start server")
                                .color(palette.background)
                                .strong(),
                        )
                        .fill(palette.accent),
                    );
                    ui_probe::button(ui, "model-server-start", &start);
                    if start.clicked() {
                        self.slurm.models.error = self
                            .start_model_server(ctx)
                            .err()
                            .map(|e| format!("{e:#}"))
                            .unwrap_or_default();
                    }
                    if crate::keyboard::button(ui, "Save profile").clicked() {
                        self.slurm.models.error = self
                            .workbench
                            .save_model_profile(self.slurm.models.draft.clone())
                            .err()
                            .map(|e| e.to_string())
                            .unwrap_or_default();
                    }
                    let close = crate::keyboard::button(ui, "Close");
                    ui_probe::button(ui, "model-server-form-close", &close);
                    if close.clicked() {
                        self.slurm.models.open = false;
                        self.slurm.models.folder = None;
                    }
                });
            });
        }
        for info in self.model_server_infos().into_iter() {
            layout::card(ui, palette, |ui| {
                let mut attach = false;
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&info.name);
                    let label = ui.label(palette.tag(&info.status));
                    ui_probe::button(ui, &format!("model-server-status:{}", info.status), &label);
                    ui.label(&info.configuration);
                });
                ui.add(
                    egui::Label::new(palette.tag(format!(
                            "{} · {} · {}",
                            info.target
                                .as_ref()
                                .and_then(|t| t["id"].as_str())
                                .map(|id| format!("Slurm {id}"))
                                .unwrap_or_else(|| "Project host".into()),
                            info.mode,
                            info.root
                        )))
                    .truncate(),
                )
                .on_hover_text(&info.root);
                ui.horizontal_wrapped(|ui| {
                    if let Some(owner) = self
                        .slurm
                        .models
                        .owners
                        .iter_mut()
                        .find(|o| o.id == info.id)
                    {
                        let stop = ui.add_enabled(
                            info.alive && !owner.client.is_stopping(),
                            crate::keyboard::Button::outlined("Stop server"),
                        );
                        ui_probe::button(ui, &format!("model-server-stop:{}", info.id), &stop);
                        if stop.clicked() {
                            self.slurm.models.confirm = Some(info.id.clone());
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
                            self.slurm.models.error = error.to_string();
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
                            self.slurm.models.error = self
                                .edit_model_server(&info)
                                .err()
                                .map(|error| error.to_string())
                                .unwrap_or_default();
                        }
                        if let Some(owner) = self
                            .slurm
                            .models
                            .owners
                            .iter_mut()
                            .find(|o| o.id == info.id)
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
                                self.slurm.models.dismissing.insert(info.id.clone());
                            }
                        }
                    }
                });
                if attach {
                    self.slurm.models.error = self
                        .attach_model_server(info.clone(), ctx)
                        .err()
                        .map(|error| error.to_string())
                        .unwrap_or_default();
                }
                if let Some(owner) = self.slurm.models.owners.iter().find(|o| o.id == info.id) {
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
                if self.slurm.models.confirm.as_deref() == Some(&info.id) {
                    ui.label("Stop this model server? Connected agents will lose their model connection. The allocation remains available.");
                    ui.horizontal(|ui| {
                        let button =
                            ui.add(crate::keyboard::Button::outlined("Confirm stop server"));
                        ui_probe::button(ui, "model-server-stop-confirm", &button);
                        if button.clicked() {
                            if let Some(owner) = self
                                .slurm
                                .models
                                .owners
                                .iter_mut()
                                .find(|o| o.id == info.id)
                            {
                                owner.client.end();
                            }
                            self.slurm.models.confirm = None;
                        }
                        if crate::keyboard::button(ui, "Cancel").clicked() {
                            self.slurm.models.confirm = None;
                        }
                    });
                }
            });
        }
    }
}
