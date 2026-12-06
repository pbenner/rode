//! Host/project environment controls and language-specific task entry points.
use super::*;
use crate::environment::{self, Settings};

#[derive(Default)]
/// Project-keyed environment edit draft and cached runtime probes; separate from
/// the settings already applied to new tools and terminals.
pub(super) struct State {
    key: Option<String>,
    draft: Settings,
    variables: String,
    pub(super) runtimes: Vec<project::Runtime>,
    pub(super) busy: bool,
    pub(super) error: String,
    open_python: bool,
    pub(super) mise: Option<crate::mise::Snapshot>,
    pub(super) mise_busy: bool,
    pub(super) mise_error: String,
}

/// Editable fields retained during a same-project policy refresh. Probe results
/// and in-flight flags belong to the old execution context and are never copied.
pub(super) struct Draft {
    key: String,
    settings: Settings,
    variables: String,
    open_python: bool,
}

impl State {
    pub(super) fn draft_for(&self, key: &str) -> Option<Draft> {
        (self.key.as_deref() == Some(key)).then(|| Draft {
            key: key.into(),
            settings: self.draft.clone(),
            variables: self.variables.clone(),
            open_python: self.open_python,
        })
    }

    pub(super) fn restore_draft(&mut self, draft: Draft) {
        self.key = Some(draft.key);
        self.draft = draft.settings;
        self.variables = draft.variables;
        self.open_python = draft.open_python;
    }

    /// Parse the editable form without publishing it. Blank runtime fields are
    /// placeholders; comments/order in the variable editor do not change values.
    fn settings(&self) -> anyhow::Result<Settings> {
        let mut settings = self.draft.clone();
        settings
            .runtimes
            .retain(|_, value| !value.trim().is_empty());
        settings.variables = Settings::parse_variables(&self.variables)?;
        settings.validate()?;
        Ok(settings)
    }

    fn unapplied(&self, applied: &Settings) -> bool {
        self.settings()
            .map_or(true, |settings| settings != *applied)
    }
}

impl EditorApp {
    /// Copy only applied opt-in settings into future launch plans; running sessions are untouched.
    pub(in crate::app) fn sync_project_environment(&mut self) {
        let mut settings = self.workbench.prefs.environment.clone();
        settings.mise &= self.feature(crate::extensions::Feature::Mise);
        self.workspace.set_environment(if settings.mise {
            settings
        } else {
            Default::default()
        });
    }

    /// Dispatch a Mise action to the selected project host with captured environment settings.
    /// Ignore requests while an action is pending or the extension is disabled.
    pub(in crate::app) fn request_mise(
        &mut self,
        action: crate::mise::Action,
        ctx: &egui::Context,
    ) {
        if self.workbench.environment.mise_busy || !self.feature(crate::extensions::Feature::Mise) {
            return;
        }
        self.workbench.environment.mise_busy = true;
        self.dispatch_tool(
            project::Request::Mise {
                root: self.root(),
                settings: self.workbench.prefs.environment.clone(),
                action,
            },
            ToolJob::Mise {
                action,
                revision: self.extensions.registry.revision,
                settings: self.workbench.prefs.environment.clone(),
            },
            ctx,
        );
    }

    /// Native surface of the optional bundled extension; metadata excludes resolved secrets.
    fn mise_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, tasks: bool) {
        if !self.feature(crate::extensions::Feature::Mise) {
            return;
        }
        let palette = self.themes.active().palette;
        layout::section(ui, "mise", palette, |ui| {
            ui.small("Uses mise installed on this project host, inside the current sandbox. Tool installation and configuration trust are explicit actions.");
            if !tasks {
                let state = &mut self.workbench.environment;
                crate::keyboard::checkbox(
                    ui,
                    &mut state.draft.mise,
                    "Use mise for new project processes",
                );
                ui.label("mise executable (blank: host PATH or ~/.local/bin/mise)");
                ui.add(crate::keyboard::named(
                    "mise executable",
                    layout::text_input(ui, state.draft.runtimes.entry("mise".into()).or_default())
                        .hint_text("mise or /path/to/mise"),
                ));
                ui.small("Apply environment saves this choice. Explicit Rode variables and interpreter paths take precedence. Existing sessions keep their environment.");
            }
            let busy = self.workbench.environment.mise_busy;
            let mut action = None;
            ui.horizontal_wrapped(|ui| {
                for (label, operation) in [
                    ("Refresh mise tools and tasks", crate::mise::Action::Inspect),
                    ("Trust project configuration", crate::mise::Action::Trust),
                    ("Install declared tools", crate::mise::Action::Install),
                ] {
                    let response = ui.add_enabled(!busy, crate::keyboard::Button::new(label));
                    ui_probe::button(ui, label, &response);
                    if response.clicked() {
                        action = Some(operation);
                    }
                }
                if busy {
                    ui.spinner();
                }
            });
            if let Some(action) = action {
                self.request_mise(action, ctx);
            }
            if !self.workbench.environment.mise_error.is_empty() {
                ui.colored_label(
                    self.themes.active().palette.error,
                    &self.workbench.environment.mise_error,
                );
            }
            let snapshot = self.workbench.environment.mise.clone();
            if let Some(snapshot) = snapshot {
                if !snapshot.version.is_empty() {
                    ui.label(&snapshot.version);
                }
                if !snapshot.tools.is_empty() {
                    ui.label(format!("Project tools: {}", snapshot.tools.join(", ")));
                }
                if !snapshot.output.is_empty() {
                    ui.label(&snapshot.output);
                }
                if tasks {
                    for task in snapshot.tasks {
                        ui.horizontal_wrapped(|ui| {
                        let response = crate::keyboard::button(ui, &task.name);
                        ui_probe::button(ui, &format!("mise-task:{}", task.name), &response);
                        if response.clicked() {
                            let program = crate::mise::shell_program(&self.workbench.prefs.environment);
                            let command = format!("MISE_AUTO_INSTALL=0 MISE_EXEC_AUTO_INSTALL=0 MISE_PARANOID=1 {} -C {} run {}", program, crate::ssh::quote(&self.root()), crate::ssh::quote(&task.name));
                            self.send_project_command(command, ctx);
                        }
                        ui.label(&task.description);
                    });
                    }
                }
            }
        });
    }
    /// Reveal the interpreter section in Environment, refreshing discovery when it is already open.
    pub(in crate::app) fn open_python_environment(&mut self, ctx: &egui::Context) {
        self.workbench.environment.open_python = true;
        self.reveal_settings(SettingsSection::Environment, ctx);
        self.refresh_environment(false, ctx);
    }

    /// Queue at most one runtime-version probe using captured applied environment settings.
    pub(in crate::app) fn refresh_runtimes(&mut self, ctx: &egui::Context) {
        if self.workbench.environment.busy || !self.project_ready() {
            return;
        }
        self.workbench.environment.busy = true;
        let settings = self.workbench.prefs.environment.clone();
        self.dispatch_tool(
            project::Request::Runtimes {
                root: self.root(),
                settings: settings.clone(),
            },
            ToolJob::Runtimes { settings },
            ctx,
        );
    }

    /// Environment is presented only within the Settings host, including its detached window.
    pub(in crate::app) fn environment_visible(&self) -> bool {
        self.workbench.settings_section == SettingsSection::Environment
            && self.panel_visible(Panel::Settings)
    }

    /// Keep unsaved environment fields separate from other settings categories.
    pub(in crate::app) fn prepare_environment_draft(&mut self) {
        let key = self.workbench.key.clone();
        let state = &mut self.workbench.environment;
        if state.key.as_ref() != Some(&key) {
            state.key = Some(key);
            state.draft = self.workbench.prefs.environment.clone();
            state.variables = state
                .draft
                .variables
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect::<Vec<_>>()
                .join("\n");
        }
    }

    /// Compare the editable environment with its applied snapshot, including validation errors.
    pub(in crate::app) fn environment_unapplied(&self) -> bool {
        self.workbench
            .environment
            .unapplied(&self.workbench.prefs.environment)
    }

    /// Apply/Discard stays above the scrolling form and preserves unrelated category drafts.
    pub(in crate::app) fn environment_actions_ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
    ) {
        let palette = self.themes.active().palette;
        let unapplied = self.environment_unapplied();
        let mut apply = false;
        let mut discard = false;
        ui.horizontal_wrapped(|ui| {
            let button = crate::keyboard::button(ui, "Apply environment");
            ui_probe::button(ui, "environment-apply", &button);
            ui_probe::button(ui, "settings-save", &button);
            apply = button.clicked();
            let button = ui.add_enabled(unapplied, crate::keyboard::Button::new("Discard changes"));
            ui_probe::button(ui, "settings-discard", &button);
            discard = button.clicked();
            let status = ui.label(RichText::new(if unapplied { "Unapplied environment changes" } else { "Environment applied" })
                .small().color(if unapplied { palette.accent } else { palette.muted }))
                .on_hover_text("Runtime versions describe the applied environment. New terminals and tasks receive applied settings; existing sessions keep their captured environment.");
            ui_probe::button(ui, if unapplied { "environment-unapplied" } else { "environment-applied" }, &status);
        });
        if apply {
            self.apply_environment(ctx);
        } else if discard {
            self.workbench.environment.key = None;
            self.prepare_environment_draft();
            self.workbench.environment.error.clear();
        }
        if !self.workbench.environment.error.is_empty() {
            ui.colored_label(
                self.themes.active().palette.error,
                &self.workbench.environment.error,
            );
        }
    }

    /// Publish only a validated environment snapshot; running processes keep their capture.
    pub(in crate::app) fn apply_environment(&mut self, ctx: &egui::Context) {
        match self.workbench.environment.settings() {
            Ok(settings) => {
                self.workbench.prefs.environment = settings.clone();
                self.workbench.draft.environment = settings;
                self.workbench.save_preferences();
                self.workbench.environment.error.clear();
                self.status =
                    "Project environment saved · applies to new terminals and tasks".into();
                self.sync_project_environment();
                self.refresh_runtimes(ctx);
            }
            Err(error) => self.workbench.environment.error = error.to_string(),
        }
    }

    /// Edit literal project variables/runtime overrides and apply them after validation;
    /// existing terminal processes retain their original environment.
    pub(in crate::app) fn environment_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        self.prepare_environment_draft();
        let state = &mut self.workbench.environment;
        let refresh = layout::section(ui, "Runtimes and toolchains", palette, |ui| {
            ui.small("Leave an override blank to use the host's PATH and existing project toolchain configuration.");
            let compact = ui.available_width() < 520.;
            let executable_width = if compact {
                ui.available_width()
            } else {
                (ui.available_width() * 0.4).clamp(80., 240.)
            };
            let version_width = (ui.available_width() - executable_width - 168.).max(60.);
            let fields_id = ui.make_persistent_id("runtime-executables");
            let mut fields = |ui: &mut egui::Ui| {
                if !compact {
                    ui.strong("Tool");
                    ui.strong("Executable override");
                    ui.strong("Version");
                    ui.end_row();
                }
                for (program, label) in environment::TOOLS {
                    layout::field_label(ui, label, compact);
                    let field = ui.add(crate::keyboard::named(
                        label,
                        layout::text_input(
                            ui,
                            state.draft.runtimes.entry((*program).into()).or_default(),
                        )
                        .id(fields_id.with(program))
                        .desired_width(executable_width)
                        .min_size(egui::vec2(executable_width, layout::control_height(ui)))
                        .char_limit(4096)
                        .hint_text(format!("auto ({program}) or /path/to/{program}")),
                    ));
                    ui_probe::button(ui, &format!("environment-runtime-{program}"), &field);
                    if compact {
                        ui.end_row();
                    }
                    let info = state.runtimes.iter().find(|info| info.name == *program);
                    let status = info
                        .map(|info| {
                            if info.error.is_empty() {
                                info.version.as_str()
                            } else {
                                "Unavailable"
                            }
                        })
                        .unwrap_or("Not checked");
                    let detail = info
                        .map(|info| {
                            format!(
                                "{}\n{}",
                                info.executable,
                                if info.error.is_empty() {
                                    &info.version
                                } else {
                                    &info.error
                                }
                            )
                        })
                        .unwrap_or_default();
                    ui.allocate_ui_with_layout(
                        egui::vec2(
                            if compact {
                                ui.available_width()
                            } else {
                                version_width
                            },
                            20.,
                        ),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.add(egui::Label::new(status).truncate())
                                .on_hover_text(detail);
                        },
                    );
                    ui.end_row();
                }
            };
            if compact {
                // A one-column grid can retain its previous width when the
                // scrollbar appears or the panel shrinks. Stack fields directly
                // so every control follows the currently visible width.
                fields(ui);
            } else {
                egui::Grid::new("runtime-executables")
                    .num_columns(3)
                    .spacing([12., 8.])
                    .striped(true)
                    .show(ui, fields);
            }
            let mut refresh = false;
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !state.busy,
                        crate::keyboard::Button::new("Refresh runtime versions"),
                    )
                    .on_hover_text("Probe applied settings on the project host, inside its sandbox")
                    .clicked()
                {
                    refresh = true;
                }
                if state.busy {
                    ui.spinner();
                }
            });
            refresh
        });
        self.mise_ui(ui, ctx, false);
        layout::section(ui, "Project variables", palette, |ui| {
            let state = &mut self.workbench.environment;
            ui.small(
            "One NAME=value per line. Values are literal and saved in local project preferences.",
        );
            let variables = ui.add(crate::keyboard::named(
                "Project environment variables",
                crate::text_edit::TextEdit::multiline(&mut state.variables)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .char_limit(65536)
                    .hint_text("APP_MODE=development\nDATA_DIR=/scratch/data"),
            ));
            ui_probe::button(ui, "environment-variables", &variables);
        });
        if refresh {
            self.sync_project_environment();
            self.refresh_runtimes(ctx);
        }
        if self.feature(crate::extensions::Feature::Python) {
            layout::card(ui, palette, |ui| {
                let open = std::mem::take(&mut self.workbench.environment.open_python);
                let active_python = self
                    .documents
                    .active()
                    .and_then(|doc| crate::languages::detect(doc.path.as_deref()))
                    .is_some_and(|language| language.id == "python");
                // CollapsingHeader does not wrap its label.
                let title = if ui.available_width() < 520. {
                    "Python environments"
                } else {
                    "Python interpreter and virtual environments"
                };
                let section = crate::keyboard::CollapsingHeader::new(title)
                    .id_salt("environment-python")
                    .default_open(active_python)
                    .open(open.then_some(true))
                    .show(ui, |ui| self.python_ui(ui, ctx));
                if open {
                    ui.scroll_to_rect(section.header_response.rect, Some(Align::TOP));
                }
            });
        }
    }

    /// Render explicit run/build/test entry points for the active project and language.
    pub(in crate::app) fn tasks_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        layout::heading(
            ui,
            "Project tasks",
            "Run, build and test on this host using the saved Environment settings",
            palette,
        );
        self.mise_ui(ui, ctx, true);
        if self.feature(crate::extensions::Feature::Languages) {
            layout::section(ui, "Run and build", palette, |ui| {
                let language = self
                    .documents
                    .active()
                    .and_then(|doc| crate::languages::detect(doc.path.as_deref()));
                ui.horizontal_wrapped(|ui| {
                    let run = ui.add_enabled(
                        language.is_some_and(|l| l.run.is_some()),
                        crate::keyboard::Button::new("Run current file / project"),
                    );
                    ui_probe::button(ui, "task-run-current", &run);
                    if run.clicked() {
                        self.run_active(false, ctx);
                    }
                    if ui
                        .add_enabled(
                            language.is_some_and(|l| l.build.is_some()),
                            crate::keyboard::Button::new("Build project"),
                        )
                        .clicked()
                    {
                        self.run_active(true, ctx);
                    }
                });
                if let Some(language) = language {
                    ui.label(format!("Active language: {}", language.id));
                    let test = match language.id.as_str() {
                        "rust" => Some(("cargo", vec!["test"])),
                        "go" => Some(("go", vec!["test", "./..."])),
                        "javascript" | "typescript" | "jsx" | "tsx" => Some(("npm", vec!["test"])),
                        _ => None,
                    };
                    if let Some((program, arguments)) = test
                        && ui
                            .add(crate::keyboard::Button::new("Run project tests"))
                            .clicked()
                    {
                        if self.documents.iter().any(Document::dirty) {
                            self.notify("Save modified files before running tests.", true);
                        } else {
                            let command =
                                std::iter::once(self.workbench.prefs.environment.program(program))
                                    .chain(arguments.into_iter().map(str::to_owned))
                                    .map(|arg| ssh::quote(&arg))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                            self.send_project_command(
                                format!("cd -- {} && {command}", ssh::quote(&self.root())),
                                ctx,
                            );
                        }
                    }
                } else {
                    layout::empty(
                        ui,
                        "Select a source file",
                        "Open a source file to select its run, build and test commands.",
                        palette,
                    );
                }
            });
        }
        if self.feature(crate::extensions::Feature::Python) {
            let language = self
                .documents
                .active()
                .and_then(|doc| crate::languages::detect(doc.path.as_deref()));
            layout::card(ui, palette, |ui| {
                crate::keyboard::CollapsingHeader::new("Python tasks")
                    .default_open(language.is_some_and(|l| l.id == "python"))
                    .show(ui, |ui| self.python_tasks_ui(ui, ctx));
            });
            ui.add_space(12.);
        }
        if crate::keyboard::button(ui, "Open project terminal").clicked() {
            self.focus_pane(navigation::Pane::Terminal, ctx);
        }
        ui.small("Tasks may create build artifacts or download dependencies according to their tools. Save files first and use an idle terminal.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::layout::tests::{button_frame, text_bounds};

    #[test]
    fn applying_project_policy_retains_unfinished_environment_fields_without_applying_them() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().to_str().unwrap().to_owned();
        let ctx = egui::Context::default();
        let mut app = EditorApp::new(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            Startup::default(),
        );
        app.workspace.set_fixture(Some(Workspace {
            root: root.clone(),
            remote: None,
            connected: true,
            ready: true,
            plan: sandbox::Plan {
                root: root.clone(),
                ..Default::default()
            },
            sandbox_options: Default::default(),
        }));
        app.load_project_tools(&ctx, true);
        app.prepare_environment_draft();
        app.workbench.environment.variables =
            "# keep the comment\nMODE=unfinished\ninvalid assignment".into();
        app.workbench
            .environment
            .draft
            .runtimes
            .insert("node".into(), "/unfinished/node".into());
        app.workbench.environment.open_python = true;
        app.workbench.environment.busy = true;
        app.workbench.environment.mise_busy = true;
        app.workbench.settings_section = SettingsSection::Sandbox;
        app.workbench.draft.latex.program = "unfinished-latex".into();
        let applied = app.workbench.prefs.environment.clone();
        app.new_file();
        app.documents[0].fixture_content().text = "unsaved source".into();
        app.commit_project(
            files::Response {
                path: root.clone(),
                project: Some(sandbox::Plan {
                    root,
                    ..Default::default()
                }),
                ..Default::default()
            },
            false,
            Default::default(),
            true,
            None,
            &ctx,
        );
        app.prepare_environment_draft();
        assert_eq!(
            app.workbench.environment.variables,
            "# keep the comment\nMODE=unfinished\ninvalid assignment"
        );
        assert_eq!(
            app.workbench.environment.draft.runtimes["node"],
            "/unfinished/node"
        );
        assert!(app.workbench.environment.open_python);
        assert!(!app.workbench.environment.busy && !app.workbench.environment.mise_busy);
        assert!(app.environment_unapplied());
        assert_eq!(app.workbench.prefs.environment, applied);
        assert_eq!(app.workbench.draft.latex.program, "unfinished-latex");
        assert_eq!(app.workbench.settings_section, SettingsSection::Sandbox);
        assert_eq!(app.documents[0].text, "unsaved source");
        assert!(app.documents[0].dirty());
    }

    #[test]
    fn environment_settings_keep_drafts_across_categories_and_detachment() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.workbench.key = "fixture-project".into();
        app.workbench.draft.ruff = "unsaved-ruff-path".into();
        app.agents.chat.notice("Keep this conversation");
        app.prepare_environment_draft();
        app.workbench.environment.variables = "MODE=unsaved".into();
        app.execute_command(Command::Environment, &ctx);
        assert_eq!(app.presentation.panel, Some(Panel::Settings));
        assert_eq!(app.workbench.settings_section, SettingsSection::Environment);
        app.reveal_settings(SettingsSection::CodeTools, &ctx);
        app.reveal_settings(SettingsSection::Environment, &ctx);
        assert_eq!(app.workbench.environment.variables, "MODE=unsaved");
        app.detach_tab(ToolTab::Panel(Panel::Settings), &ctx);
        assert_eq!(
            ToolTab::ALL
                .into_iter()
                .filter(|tab| app.tab_detached(*tab))
                .collect::<Vec<_>>(),
            [ToolTab::Panel(Panel::Settings)]
        );
        assert!(app.environment_visible());
        app.apply_environment(&ctx);
        assert_eq!(app.workbench.prefs.environment.variables["MODE"], "unsaved");
        assert_eq!(app.workbench.draft.ruff, "unsaved-ruff-path");
        assert!(app.workbench.prefs.ruff.is_empty());
        app.workbench.environment.variables = "not a valid assignment".into();
        app.apply_environment(&ctx);
        assert!(!app.workbench.environment.error.is_empty());
        assert_eq!(app.workbench.prefs.environment.variables["MODE"], "unsaved");
        let frame = |app: &mut EditorApp, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900., 800.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.settings_ui(ui, ctx));
                },
            )
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let point = button_frame(&output, "Discard changes").0.center();
        for pressed in [true, false] {
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(point),
                    egui::Event::PointerButton {
                        pos: point,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(app.workbench.environment.variables, "MODE=unsaved");
        assert!(app.workbench.environment.error.is_empty());
        assert_eq!(app.workbench.draft.ruff, "unsaved-ruff-path");
        assert_eq!(
            app.agents.chat.messages.back().unwrap().text,
            "Keep this conversation"
        );
    }

    #[test]
    fn environment_runtime_names_and_versions_align_with_their_override_fields() {
        use crate::app::{EditorApp, Startup};
        for theme in crate::theme::Theme::builtins() {
            let ctx = egui::Context::default();
            let cc = eframe::CreationContext::_new_kittest(ctx.clone());
            let mut app = EditorApp::new(
                &cc,
                Startup {
                    theme: Some(theme.id.clone()),
                    ..Default::default()
                },
            );
            for (program, _) in crate::environment::TOOLS {
                app.workbench
                    .prefs
                    .environment
                    .runtimes
                    .insert((*program).into(), format!("/fixture/{program}"));
            }
            let mut output = None;
            for _ in 0..4 {
                output = Some(ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1000., 1600.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| app.environment_ui(ui, ctx));
                    },
                ));
            }
            let output = output.unwrap();
            let versions: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == "Not checked" => {
                        Some(text.pos.y + text.galley.rect.center().y)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(versions.len(), crate::environment::TOOLS.len());
            for ((program, label), version) in crate::environment::TOOLS.iter().zip(versions) {
                let control = button_frame(&output, &format!("/fixture/{program}")).0;
                for centre in [text_bounds(&output, label).center().y, version] {
                    assert!(
                        (centre - control.center().y).abs() <= 1.1,
                        "{}: {label} centre {centre}, field {control:?}",
                        theme.id
                    );
                }
            }
        }
    }

    #[test]
    fn environment_status_compares_effective_values_and_keeps_invalid_edits_unapplied() {
        let mut applied = Settings::default();
        applied.variables.insert("MODE".into(), "saved".into());
        let mut state = State {
            draft: applied.clone(),
            variables: "# A comment\n MODE =saved\n".into(),
            ..Default::default()
        };
        state.draft.runtimes.insert("node".into(), String::new());
        assert!(!state.unapplied(&applied));
        state.variables = "MODE=changed".into();
        assert!(state.unapplied(&applied));
        assert_eq!(applied.variables["MODE"], "saved");
        assert!(!state.unapplied(&state.settings().unwrap()));
        state.variables = "INVALID LINE".into();
        assert!(state.unapplied(&applied));
        assert!(state.settings().is_err());
        state.variables = "MODE=saved".into();
        state.draft.mise = true;
        assert!(state.unapplied(&applied));
    }

    #[test]
    fn generic_environment_survives_disabling_python_and_preserves_preferences() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.set_extension(crate::extensions::Feature::Python.id(), false);
        assert!(app.panel_enabled(Panel::Settings));
        assert!(app.panel_enabled(Panel::Tasks));
        let mut prefs: Preferences = serde_json::from_str(r#"{"python":".venv"}"#).unwrap();
        assert_eq!(prefs.python, ".venv");
        assert_eq!(prefs.environment, Settings::default());
        prefs
            .environment
            .variables
            .insert("MODE".into(), "development".into());
        let restored: Preferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(restored.environment.variables["MODE"], "development");
        assert_eq!(restored.python, ".venv");
    }
}
