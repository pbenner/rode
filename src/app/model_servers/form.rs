//! Model profiles and host/processor selection, with the shared Slurm allocation form.
use super::*;
use crate::app::slurm_view::target_choices;
use rode_runtime_core::inference::{Backend, Thinking};

fn field(
    ui: &mut egui::Ui,
    compact: bool,
    label: &str,
    name: &str,
    value: &mut String,
    hint: &str,
) {
    layout::field_label(ui, label, compact);
    let response = ui.add(crate::keyboard::named(
        label,
        crate::text_edit::TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(ui.available_width().max(1.))
            .char_limit(4096),
    ));
    ui_probe::button(ui, name, &response);
    ui_probe::value(ui, &format!("{name}-value"), &response, value);
    ui.end_row();
}

impl EditorApp {
    pub(super) fn edit_model_server(&mut self, info: &Info) -> anyhow::Result<()> {
        anyhow::ensure!(
            info.root == self.root()
                && info.policy == crate::sessions::fingerprint(&self.session_plan()),
            "Open this model server's original project and sandbox policy before editing its profile"
        );
        let profile = self
            .models
            .owners
            .iter()
            .find(|owner| owner.id == info.id)
            .and_then(|owner| owner.client.state.as_ref())
            .and_then(|state| state.inference.as_ref())
            .and_then(|view| view.profile.clone())
            .or_else(|| {
                self.workbench
                    .model_profiles()
                    .iter()
                    .find(|p| p.name == info.name && p.model_id == info.configuration)
                    .cloned()
            })
            .ok_or_else(|| anyhow::anyhow!(
                "Open this server's log to recover its launch settings before editing, or start a new server."
            ))?;
        let target = info
            .target
            .as_ref()
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()?;
        self.open_model_server(target);
        self.models.draft = profile;
        self.models.keep = info.persistent;
        Ok(())
    }
    fn load_model_folder(&mut self, path: String, ctx: &egui::Context) {
        let Some(folder) = &mut self.models.folder else {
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
        let Some(folder) = &mut self.models.folder else {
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
            ui.strong(if self.models.draft.backend == Backend::Ollama {
                "Choose Ollama model store"
            } else {
                "Choose prepared model folder"
            });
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
            let path = folder
                .selected
                .clone()
                .unwrap_or_else(|| folder.browser.directory.clone());
            if self.models.draft.backend == Backend::Ollama {
                self.models.draft.ollama_models = path;
            } else {
                self.models.draft.model = path;
            }
            self.models.folder = None;
        } else if cancel {
            self.models.folder = None;
        } else if let Some(path) = path {
            self.load_model_folder(path, ctx);
        }
    }
    fn model_target_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label("Run on");
        let mut selected = self.models.target.clone();
        let mut create = false;
        let mut chosen = false;
        let programs = (
            self.slurm_programs().0,
            self.workbench.slurm_allocation().runner.clone(),
        );
        let response = crate::keyboard::ComboBox::new("model-target", "Run on")
            .width(ui.available_width().clamp(1., 360.))
            .selected_text(match (&self.models.allocation, &selected) {
                (Some(Allocation::Failed), _) => "Allocation unavailable".into(),
                (_, Some(target)) => format!("Slurm {}", target.id),
                (Some(_), None) => "New Slurm allocation…".into(),
                (None, None) => "Project host".into(),
            })
            .show_ui(ui, |ui| {
                chosen = target_choices(
                    ui,
                    &mut selected,
                    self.slurm.snapshot.as_ref(),
                    (&programs.0, &programs.1),
                    "model-target",
                );
                ui.separator();
                let new = crate::keyboard::button(ui, "Create new allocation…");
                ui_probe::button(ui, "model-new-allocation", &new);
                if new.clicked() {
                    create = true;
                    ui.close();
                }
                if !self.slurm.error.is_empty() {
                    ui.add(egui::Label::new(&self.slurm.error).wrap());
                }
            });
        ui_probe::button(ui, "model-target", &response.response);
        ui_probe::value(
            ui,
            "model-target-value",
            &response.response,
            selected.as_ref().map(|t| t.id.as_str()).unwrap_or("host"),
        );
        if chosen {
            self.models.target = selected;
            self.models.allocation = None;
            self.models.error.clear();
        }
        if response.inner.is_some()
            && self
                .slurm
                .last
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(5))
        {
            self.refresh_slurm(None, ctx);
        }
        if create {
            self.open_slurm(ctx);
            self.set_dialog(Dialog::SlurmModel);
        }
        if matches!(
            self.models.allocation,
            Some(Allocation::Submitting | Allocation::Waiting(_))
        ) {
            let label = ui.label(
                "Waiting for the new allocation. You can also choose another execution target.",
            );
            ui_probe::button(ui, "model-allocation-waiting", &label);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Processor");
            for (gpu, label, name) in [
                (false, "CPU", "model-device-cpu"),
                (true, "GPU", "model-device-gpu"),
            ] {
                let button =
                    crate::keyboard::selectable_value(ui, &mut self.models.draft.gpu, gpu, label);
                ui_probe::button(ui, name, &button);
            }
        });
        if self.models.draft.backend == Backend::Vllm && !self.models.draft.gpu {
            ui.small("CPU mode requires a vLLM CPU build. It does not switch a GPU build to CPU.");
        }
    }
    fn vllm_settings_ui(&mut self, ui: &mut egui::Ui) {
        let response = crate::keyboard::collapsing(ui, "vLLM settings", |ui| {
            let compact = ui.available_width() < 480.;
            let settings = &mut self.models.draft.vllm;
            egui::Grid::new("vllm-settings")
                .num_columns(if compact { 1 } else { 2 })
                .spacing([12., 6.])
                .show(ui, |ui| {
                    layout::field_label(ui, "Parallel ranks", compact);
                    let ranks = ui.add(crate::keyboard::named(
                        "Parallel ranks",
                        egui::DragValue::new(&mut settings.tensor_parallel).range(1..=128),
                    ));
                    ui_probe::button(ui, "model-vllm-tensor-parallel", &ranks);
                    ui.end_row();
                    layout::field_label(ui, "GPU memory (%)", compact);
                    ui.add(crate::keyboard::named(
                        "GPU memory (%)",
                        egui::DragValue::new(&mut settings.memory_percent).range(1..=100),
                    ));
                    ui.end_row();
                    field(
                        ui,
                        compact,
                        "Precision",
                        "model-vllm-dtype",
                        &mut settings.dtype,
                        "auto, bfloat16, float16…",
                    );
                    field(
                        ui,
                        compact,
                        "Reasoning parser",
                        "model-vllm-reasoning-parser",
                        &mut settings.reasoning_parser,
                        "Optional; model-specific",
                    );
                });
            ui.small("Parallel ranks stay on one node. For GPU execution on Slurm, reserve at least that many GPUs in the allocation.");
        });
        ui_probe::button(ui, "model-vllm-settings", &response.header_response);
    }
    pub(super) fn model_server_form(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        layout::card(ui, palette, |ui| {
            ui.strong("Start model server");
            ui.add(egui::Label::new("Install the selected engine on the execution host, then choose a model and where to run it.").wrap());
            let profiles = self.workbench.model_profiles().to_vec();
            let compact = ui.available_width() < 480.;
            egui::Grid::new("model-profile-fields")
                .num_columns(if compact { 1 } else { 2 })
                .spacing([12., 6.])
                .show(ui, |ui| {
                    if !profiles.is_empty() {
                        layout::field_label(ui, "Saved profile", compact);
                        let selected = profiles
                            .iter()
                            .find(|profile| **profile == self.models.draft)
                            .map(|profile| profile.name.as_str())
                            .unwrap_or("Custom settings");
                        ui.horizontal_wrapped(|ui| {
                            let width = (ui.available_width()
                                - layout::button_width(ui, "Delete profile")
                                - ui.spacing().item_spacing.x)
                                .clamp(120., 360.)
                                .min(ui.available_width().max(1.));
                            let selector =
                                crate::keyboard::ComboBox::new("model-profile", "Saved profile")
                                .width(width)
                                .truncate()
                                .selected_text(selected)
                                .show_ui(ui, |ui| {
                                    for profile in &profiles {
                                        let choice = crate::keyboard::selectable_label(
                                            ui,
                                            *profile == self.models.draft,
                                            &profile.name,
                                        );
                                        ui_probe::button(
                                            ui,
                                            &format!("model-profile-choice:{}", profile.name),
                                            &choice,
                                        );
                                        if choice.clicked() {
                                            self.models.draft = profile.clone();
                                            self.models.folder = None;
                                        }
                                    }
                                });
                            ui_probe::button(ui, "model-profile", &selector.response);
                            let saved = profiles.iter().find(|profile| **profile == self.models.draft);
                            let delete = ui.add_enabled(
                                saved.is_some(),
                                crate::keyboard::Button::outlined("Delete profile"),
                            )
                            .on_hover_text("Remove this saved profile. Current settings and running servers are kept.")
                            .on_disabled_hover_text("Select a saved profile to delete it.");
                            ui_probe::button(ui, "model-profile-delete", &delete);
                            if delete.clicked()
                                && let Some(profile) = saved
                            {
                                self.workbench.delete_model_profile(&profile.name);
                            }
                        });
                        ui.end_row();
                    }
                    layout::field_label(ui, "Engine", compact);
                    let mut backend = self.models.draft.backend;
                    let engine = crate::keyboard::ComboBox::new("model-backend", "Engine")
                        .width(ui.available_width().clamp(1., 360.))
                        .selected_text(backend.label())
                        .show_ui(ui, |ui| {
                            for (value, probe) in [
                                (Backend::Colibri, "model-backend-colibri"),
                                (Backend::Vllm, "model-backend-vllm"),
                                (Backend::Ollama, "model-backend-ollama"),
                            ] {
                                let option = crate::keyboard::selectable_value(
                                    ui,
                                    &mut backend,
                                    value,
                                    value.label(),
                                );
                                ui_probe::button(ui, probe, &option);
                            }
                        });
                    ui_probe::button(ui, "model-backend", &engine.response);
                    ui_probe::value(ui, "model-backend-value", &engine.response, backend.label());
                    if backend != self.models.draft.backend {
                        self.models.draft.select_backend(backend);
                        self.models.folder = None;
                    }
                    ui.end_row();
                    let vllm = backend == Backend::Vllm;
                    let ollama = backend == Backend::Ollama;
                    let executable_label = format!("{} executable", backend.label());
                    let model_label = match backend {
                        Backend::Colibri => "Model folder",
                        Backend::Vllm => "Model location",
                        Backend::Ollama => "Installed model",
                    };
                    for (label, name, value) in [
                        (
                            "Profile name",
                            "model-profile-name",
                            &mut self.models.draft.name,
                        ),
                        (
                            executable_label.as_str(),
                            "model-program",
                            &mut self.models.draft.executable,
                        ),
                        (model_label, "model-folder", &mut self.models.draft.model),
                        ("Model ID", "model-id", &mut self.models.draft.model_id),
                    ] {
                        let hint = if ollama && name == "model-folder" {
                            "e.g. qwen3-coder:latest"
                        } else {
                            ""
                        };
                        field(ui, compact, label, name, value, hint);
                    }
                    if ollama {
                        field(
                            ui,
                            compact,
                            "Model store",
                            "model-ollama-store",
                            &mut self.models.draft.ollama_models,
                            "Optional; inherited OLLAMA_MODELS or Ollama default",
                        );
                    }
                    if vllm {
                        field(
                            ui,
                            compact,
                            "Tool-call parser",
                            "model-vllm-tool-parser",
                            &mut self.models.draft.vllm.tool_parser,
                            "e.g. hermes, openai, qwen3_coder",
                        );
                    }
                });
            let vllm = self.models.draft.backend == Backend::Vllm;
            let ollama = self.models.draft.backend == Backend::Ollama;
            ui.horizontal_wrapped(|ui| {
                if vllm {
                    let link = ui.hyperlink_to(
                        "Choose the parser for your model",
                        "https://docs.vllm.ai/en/latest/features/tool_calling/",
                    );
                    crate::keyboard::target(ui, "vLLM tool-call parser documentation", &link);
                }
                if crate::keyboard::button(
                    ui,
                    if ollama {
                        "Browse model store…"
                    } else {
                        "Browse model folders…"
                    },
                )
                .clicked()
                {
                    let value = if ollama {
                        &self.models.draft.ollama_models
                    } else {
                        &self.models.draft.model
                    };
                    let path = if value.is_empty() {
                        self.root()
                    } else {
                        value.clone()
                    };
                    self.models.folder = Some(Folder::default());
                    self.load_model_folder(path, ctx);
                }
            });
            self.model_folder_ui(ui, ctx);
            if ollama {
                ui.small("Use a model already pulled into this store. RODE starts its own local-only instance and leaves existing Ollama services and model tags unchanged.");
            }
            self.model_target_ui(ui, ctx);
            if self.models.draft.backend == Backend::Colibri {
                let row = ui.horizontal_wrapped(|ui| {
                    ui.label("Thinking");
                    let thinking = &mut self.models.draft.colibri_thinking;
                    for (value, probe) in [
                        (Thinking::Default, "model-thinking-default"),
                        (Thinking::On, "model-thinking-on"),
                        (Thinking::Off, "model-thinking-off"),
                    ] {
                        let choice =
                            crate::keyboard::selectable_value(ui, thinking, value, value.label());
                        ui_probe::button(ui, probe, &choice);
                    }
                });
                ui_probe::value(
                    ui,
                    "model-thinking-value",
                    &row.response,
                    self.models.draft.colibri_thinking.label(),
                );
                ui.small("On asks the model to reason before answering. Model support varies; thinking-only models may keep reasoning when Off is requested.");
                ui.small("Server default may leave reasoning off, including with Qwen3. Claude effort levels such as xhigh do not enable Colibri thinking; choose On to request it.");
                ui.small("Thinking and the final answer share Output tokens.");
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Context tokens");
                ui.add(egui::DragValue::new(&mut self.models.draft.context).range(256..=262144));
                ui.label("Output tokens");
                ui.add(egui::DragValue::new(&mut self.models.draft.output).range(1..=262144));
            });
            if vllm {
                self.vllm_settings_ui(ui);
            }
            crate::keyboard::checkbox(ui, &mut self.models.keep, "Keep server after disconnect");
            ui.small("Uses the project sandbox policy. The engine, model files/cache and GPU drivers must be accessible on the execution host. For Slurm, keep the allocation alive too.");
            ui.horizontal_wrapped(|ui| {
                let destination = self
                    .models
                    .target
                    .as_ref()
                    .map(|target| format!("Slurm {}", target.id))
                    .unwrap_or_else(|| "project host".into());
                let start = ui.add_enabled(
                    self.terminal_creation_ready() && self.models.allocation.is_none(),
                    crate::keyboard::Button::new(
                        RichText::new(format!("Start on {destination}"))
                            .color(palette.background)
                            .strong(),
                    )
                    .fill(palette.accent),
                );
                ui_probe::button(ui, "model-server-start", &start);
                ui_probe::value(ui, "model-server-start-destination", &start, &destination);
                if start.clicked() {
                    self.models.error = self
                        .start_model_server(ctx)
                        .err()
                        .map(|e| format!("{e:#}"))
                        .unwrap_or_default();
                }
                let save = crate::keyboard::button(ui, "Save profile");
                ui_probe::button(ui, "model-profile-save", &save);
                if save.clicked() {
                    self.models.error = self
                        .workbench
                        .save_model_profile(self.models.draft.clone())
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_default();
                }
                let close = crate::keyboard::button(ui, "Close");
                ui_probe::button(ui, "model-server-form-close", &close);
                if close.clicked() {
                    self.models.open = false;
                    self.models.folder = None;
                }
            });
        });
    }
}
