//! Project settings with persistent category navigation and scoped draft actions.
//!
//! Switching categories retains edits and scroll positions. Saving or discarding a
//! category touches only its own fields; sandbox changes retain validation/probing.
use super::*;

#[cfg(test)]
mod visibility_tests {
    use super::*;
    use crate::extensions::Feature;

    #[test]
    fn hidden_categories_fall_back_to_sandbox_without_discarding_drafts() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.workbench.settings_section = SettingsSection::Latex;
        app.workbench.draft.latex.program = "keep-this-draft".into();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        ui_probe::install_at(&ctx, path.clone());
        for enabled in [false, true] {
            for feature in [
                Feature::Languages,
                Feature::Monitor,
                Feature::Latex,
                Feature::Marp,
            ] {
                app.set_extension(feature.id(), enabled);
            }
            for _ in 0..3 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1380., 1000.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| app.settings_ui(ui, ctx));
                    },
                );
            }
            let snapshot: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let buttons = snapshot["buttons"].as_array().unwrap();
            for category in ["Code tools", "LaTeX", "Presentations"] {
                assert_eq!(
                    buttons
                        .iter()
                        .any(|button| button["name"] == format!("settings-category-{category}")),
                    enabled
                );
            }
            assert!(
                buttons
                    .iter()
                    .any(|button| button["name"] == "settings-category-Sandbox")
            );
            assert_eq!(app.workbench.settings_section, SettingsSection::Sandbox);
            assert_eq!(app.workbench.draft.latex.program, "keep-this-draft");
        }
    }
}

/// Transient navigation within the project settings tab, independent of saved preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(in crate::app) enum SettingsSection {
    #[default]
    CodeTools,
    Environment,
    Sandbox,
    Latex,
    Presentations,
}

/// Draft and navigation retained only when reapplying policy to the same project and host.
pub(in crate::app) struct SettingsDraft(Preferences, SettingsSection, Option<environment::Draft>);

impl SettingsSection {
    pub(super) const ALL: [Self; 5] = [
        Self::CodeTools,
        Self::Environment,
        Self::Sandbox,
        Self::Latex,
        Self::Presentations,
    ];

    fn visible(self, app: &EditorApp) -> bool {
        use crate::extensions::Feature;
        match self {
            Self::CodeTools => app.code_tools_enabled(),
            Self::Sandbox | Self::Environment => true,
            Self::Latex => app.feature(Feature::Latex),
            Self::Presentations => app.feature(Feature::Marp),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::CodeTools => "Code tools",
            Self::Environment => "Environment",
            Self::Sandbox => "Sandbox",
            Self::Latex => "LaTeX",
            Self::Presentations => "Presentations",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::CodeTools => "Automatic checks, formatting and the Ruff executable.",
            Self::Environment => {
                "Runtime paths, project variables and Python environments for new processes."
            }
            Self::Sandbox => "Project isolation, network access and shared paths.",
            Self::Latex => "PDF build commands, source paths and LaTeX tools.",
            Self::Presentations => "Marp rendering, browser selection and slide assets.",
        }
    }

    fn changed(self, saved: &Preferences, draft: &Preferences) -> bool {
        match self {
            Self::CodeTools => {
                saved.ruff != draft.ruff
                    || saved.format_on_save != draft.format_on_save
                    || saved.check_on_save != draft.check_on_save
                    || saved.live_checks != draft.live_checks
            }
            Self::Environment => saved.environment != draft.environment,
            Self::Sandbox => saved.sandbox != draft.sandbox,
            Self::Latex => saved.latex != draft.latex,
            Self::Presentations => saved.marp != draft.marp,
        }
    }

    /// Copy only the selected category, preserving every unrelated applied value or draft.
    fn copy(self, source: &Preferences, target: &mut Preferences) {
        match self {
            Self::CodeTools => {
                target.ruff = source.ruff.clone();
                target.format_on_save = source.format_on_save;
                target.check_on_save = source.check_on_save;
                target.live_checks = source.live_checks;
            }
            Self::Environment => target.environment = source.environment.clone(),
            Self::Sandbox => target.sandbox = source.sandbox.clone(),
            Self::Latex => target.latex = source.latex.clone(),
            Self::Presentations => target.marp = source.marp.clone(),
        }
    }
}

impl EditorApp {
    /// Capture unfinished form edits only for a policy refresh on the same project host.
    pub(in crate::app) fn settings_draft_for(
        &self,
        path: &str,
        remote: bool,
    ) -> Option<SettingsDraft> {
        (self.workbench.key == self.project_settings_key(path, remote)).then(|| {
            SettingsDraft(
                self.workbench.draft.clone(),
                self.workbench.settings_section,
                self.workbench.environment.draft_for(&self.workbench.key),
            )
        })
    }

    /// Restore form state after loading the newly applied project policy.
    pub(in crate::app) fn restore_settings_draft(&mut self, draft: SettingsDraft) {
        self.workbench.draft = draft.0;
        self.workbench.settings_section = draft.1;
        if let Some(environment) = draft.2 {
            self.workbench.environment.restore_draft(environment);
        }
    }

    /// Open a specific category without toggling an already visible settings tab closed.
    pub(in crate::app) fn reveal_settings(
        &mut self,
        section: SettingsSection,
        ctx: &egui::Context,
    ) {
        self.select_settings_section(section, ctx);
        self.reveal_panel(Panel::Settings, ctx);
    }

    fn select_settings_section(&mut self, section: SettingsSection, ctx: &egui::Context) {
        self.workbench.settings_section = section;
        if section == SettingsSection::Environment {
            self.refresh_runtimes(ctx);
            self.refresh_environment(false, ctx);
        }
    }

    /// Keep navigation and explicit draft actions visible while the selected form scrolls.
    pub(in crate::app) fn settings_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Preserve every draft, but move off a category whose owner was disabled.
        if !self.workbench.settings_section.visible(self) {
            self.workbench.settings_section = SettingsSection::Sandbox;
        }
        self.prepare_environment_draft();
        let palette = self.themes.active().palette;
        ui.label(
            RichText::new("Project settings")
                .size(palette.ui.unwrap_or_default().heading_size - 2.)
                .strong()
                .color(palette.heading_color()),
        );
        let root = self.root();
        ui.add(egui::Label::new(RichText::new(&root).small().color(palette.muted)).wrap())
            .on_hover_text(&root);
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            for section in SettingsSection::ALL {
                if !section.visible(self) {
                    continue;
                }
                let changed = if section == SettingsSection::Environment {
                    self.environment_unapplied()
                } else {
                    section.changed(&self.workbench.prefs, &self.workbench.draft)
                };
                let label = if changed {
                    format!("{} •", section.label())
                } else {
                    section.label().into()
                };
                let tab = crate::keyboard::selectable_label(
                    ui,
                    self.workbench.settings_section == section,
                    label,
                )
                .on_hover_text(section.description());
                ui_probe::button(ui, &format!("settings-category-{}", section.label()), &tab);
                if tab.clicked() {
                    self.select_settings_section(section, ctx);
                }
            }
        });
        ui.add_space(8.);
        let section = self.workbench.settings_section;
        let changed = section.changed(&self.workbench.prefs, &self.workbench.draft);
        if section == SettingsSection::Environment {
            self.environment_actions_ui(ui, ctx);
        } else {
            ui.horizontal_wrapped(|ui| {
                let sandbox = section == SettingsSection::Sandbox;
                let enabled = if sandbox {
                    !self.workspace.preparing() && !self.explorer_state.busy
                } else {
                    changed
                };
                let save = ui.add_enabled(
                    enabled,
                    crate::keyboard::Button::new(if sandbox {
                        "Apply sandbox settings"
                    } else {
                        "Save changes"
                    }),
                );
                ui_probe::button(ui, "settings-save", &save);
                if save.clicked() {
                    self.save_settings_section(section, ctx);
                }
                let discard =
                    ui.add_enabled(changed, crate::keyboard::Button::new("Discard changes"));
                ui_probe::button(ui, "settings-discard", &discard);
                if discard.clicked() {
                    section.copy(&self.workbench.prefs, &mut self.workbench.draft);
                }
                layout::subtitle(
                    ui,
                    if changed {
                        "Unsaved changes •"
                    } else {
                        "No unsaved changes"
                    },
                    palette,
                );
            });
        }
        ui.separator();
        // ScrollArea IDs scope scrolling, not the child widgets' edit/undo state.
        ui.push_id(section, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("settings-category", section))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if ui.available_height() >= 350. {
                        layout::subtitle(ui, section.description(), palette);
                        ui.add_space(8.);
                    }
                    match section {
                        SettingsSection::CodeTools => self.code_settings_ui(ui),
                        SettingsSection::Environment => self.environment_ui(ui, ctx),
                        SettingsSection::Sandbox => self.sandbox_settings_ui(ui),
                        SettingsSection::Latex => self.latex_settings_ui(ui),
                        SettingsSection::Presentations => self.marp_settings_ui(ui),
                    }
                });
        });
    }

    /// Validate before applying only this category, retaining its existing lifecycle boundaries.
    fn save_settings_section(&mut self, section: SettingsSection, ctx: &egui::Context) {
        if section == SettingsSection::Environment {
            self.apply_environment(ctx);
            return;
        }
        let validation = match section {
            SettingsSection::Latex => self.workbench.draft.latex.validate(),
            SettingsSection::Presentations => self.workbench.draft.marp.validate(),
            SettingsSection::Sandbox => self.workbench.draft.sandbox.validate(),
            _ => Ok(()),
        };
        if let Err(error) = validation {
            self.notify(error.to_string(), true);
            return;
        }
        if section == SettingsSection::Latex {
            self.leave_debugger();
            self.stop_latex();
        }
        section.copy(&self.workbench.draft, &mut self.workbench.prefs);
        self.workbench.save_preferences();
        match section {
            SettingsSection::Environment => unreachable!("Environment uses its independent draft"),
            SettingsSection::CodeTools => {
                self.workbench.invalidate_tools();
                self.workbench.code_tools.tool_error.clear();
                self.refresh_environment(true, ctx);
            }
            SettingsSection::Latex => self.workbench.invalidate_tools(),
            SettingsSection::Presentations => {
                for doc in &mut self.documents {
                    if let Some(view) = doc.marp_mut() {
                        view.stop_render();
                    }
                }
            }
            SettingsSection::Sandbox => {
                let options = self.workbench.prefs.sandbox.clone();
                self.sandbox_defaults = options.clone();
                let remote = self.workspace.as_ref().is_some_and(|w| w.remote.is_some());
                self.prepare_project(
                    self.root(),
                    options,
                    remote,
                    true,
                    workspace::PreparationPolicy::Given,
                    ctx,
                );
                return;
            }
        }
        self.status = format!("{} settings saved for this project", section.label());
    }

    fn code_settings_ui(&mut self, ui: &mut egui::Ui) {
        let palette = self.themes.active().palette;
        layout::section(ui, "Code tools", palette, |ui| {
            let format = crate::keyboard::checkbox(
                ui,
                &mut self.workbench.draft.format_on_save,
                "Format supported files on save",
            );
            ui_probe::button(ui, "settings-format-on-save", &format);
            crate::keyboard::checkbox(
                ui,
                &mut self.workbench.draft.check_on_save,
                "Check supported files on save",
            );
            crate::keyboard::checkbox(
                ui,
                &mut self.workbench.draft.live_checks,
                "Check supported files after typing pauses",
            );
        });
        layout::section(ui, "Python diagnostics and formatting", palette, |ui| {
            ui.label("Ruff command (blank: uvx ruff)");
            ui.add(crate::keyboard::named(
                "Ruff executable",
                layout::text_input(ui, &mut self.workbench.draft.ruff)
                    .desired_width(f32::INFINITY)
                    .hint_text("uvx ruff, auto, ruff, or /path/to/ruff"),
            ))
            .on_hover_text("Use auto to prefer Ruff from the selected Python environment.");
        });
    }

    fn latex_settings_ui(&mut self, ui: &mut egui::Ui) {
        let palette = self.themes.active().palette;
        layout::section(ui, "Build command", palette, |ui| {
            ui.label("Build preset (or edit the executable and arguments below)");
            crate::keyboard::ComboBox::new("latex-preset", "LaTeX preset")
                .selected_text("Choose a preset…")
                .show_ui(ui, |ui| {
                    for (title, driver, engine) in [
                        ("latexmk · pdfLaTeX", "latexmk", "pdflatex"),
                        ("latexmk · XeLaTeX", "latexmk", "xelatex"),
                        ("latexmk · LuaLaTeX", "latexmk", "lualatex"),
                        ("pdfLaTeX", "pdflatex", "pdflatex"),
                        ("XeLaTeX", "xelatex", "xelatex"),
                        ("LuaLaTeX", "lualatex", "lualatex"),
                    ] {
                        if crate::keyboard::selectable_label(ui, false, title).clicked() {
                            self.workbench.draft.latex.program = driver.into();
                            self.workbench.draft.latex.arguments =
                                crate::latex::preset(driver, engine);
                        }
                    }
                });
            ui.label("Build executable");
            ui.add(crate::keyboard::named(
                "LaTeX compiler",
                layout::text_input(ui, &mut self.workbench.draft.latex.program)
                    .desired_width(f32::INFINITY)
                    .hint_text("latexmk, another compiler, or /path/to/tool"),
            ));
            ui.label("Arguments · one per line · {file}, {dir}, {root}, {outdir}");
            let mut args = self.workbench.draft.latex.arguments.join("\n");
            if ui
                .add(crate::keyboard::editor_named(
                    "LaTeX build arguments",
                    crate::text_edit::TextEdit::multiline(&mut args)
                        .char_limit(32 * 1024)
                        .code_editor()
                        .desired_rows(6)
                        .desired_width(f32::INFINITY),
                ))
                .changed()
            {
                self.workbench.draft.latex.arguments = if args.is_empty() {
                    vec![]
                } else {
                    args.lines().map(str::to_owned).collect()
                };
            }
            ui.small("Arguments are passed directly, without shell splitting or quote removal. Custom TeX tools may use any executable/argument list; no tools or packages are installed by RODE.");
        });
        layout::section(ui, "Files and code tools", palette, |ui| {
            for (label, value, hint) in [
                (
                    "Main file (blank: current source or % !TeX root)",
                    &mut self.workbench.draft.latex.main_file,
                    "main.tex",
                ),
                (
                    "Output directory (relative to project; blank: source directory)",
                    &mut self.workbench.draft.latex.output_directory,
                    "build/latex",
                ),
                (
                    "PDF filename (blank: main source basename.pdf)",
                    &mut self.workbench.draft.latex.pdf_file,
                    "main.pdf",
                ),
                (
                    "Formatter executable (blank: disabled)",
                    &mut self.workbench.draft.latex.formatter,
                    "latexindent",
                ),
                (
                    "Checker executable (blank: disabled)",
                    &mut self.workbench.draft.latex.checker,
                    "chktex",
                ),
            ] {
                ui.label(label);
                ui.add(crate::keyboard::named(
                    label,
                    layout::text_input(ui, value)
                        .desired_width(f32::INFINITY)
                        .hint_text(hint),
                ));
            }
            ui.add(crate::keyboard::named(
                "Build timeout (s)",
                egui::Slider::new(&mut self.workbench.draft.latex.timeout_seconds, 1..=300)
                    .text("Build timeout (s)"),
            ));
        });
    }

    fn marp_settings_ui(&mut self, ui: &mut egui::Ui) {
        let palette = self.themes.active().palette;
        layout::section(ui, "Marp presentations", palette, |ui| {
            ui.label("Marp CLI (blank: installed project node_modules/.bin/marp, then PATH)");
            ui.add(crate::keyboard::named(
                "Marp executable",
                layout::text_input(ui, &mut self.workbench.draft.marp.program)
                    .desired_width(f32::INFINITY)
                    .hint_text("marp or /path/to/marp"),
            ));
            ui.label("Browser executable (blank: Marp auto-detection)");
            crate::keyboard::ComboBox::new("marp-browser-kind", "Presentation browser")
                .selected_text(&self.workbench.draft.marp.browser_kind)
                .show_ui(ui, |ui| {
                    for kind in ["auto", "chrome", "edge", "firefox"] {
                        crate::keyboard::selectable_value(
                            ui,
                            &mut self.workbench.draft.marp.browser_kind,
                            kind.into(),
                            kind,
                        );
                    }
                });
            ui.add(crate::keyboard::named(
                "Browser executable",
                layout::text_input(ui, &mut self.workbench.draft.marp.browser)
                    .desired_width(f32::INFINITY)
                    .hint_text("/usr/bin/firefox or /usr/bin/chromium"),
            ));
        });
        layout::section(ui, "Slide assets", palette, |ui| {
            ui.label("Additional theme CSS (optional project-host path)");
            ui.add(crate::keyboard::named(
                "Slide stylesheet",
                layout::text_input(ui, &mut self.workbench.draft.marp.theme_css)
                    .desired_width(f32::INFINITY)
                    .hint_text("themes/slides.css"),
            ));
            crate::keyboard::checkbox(
                ui,
                &mut self.workbench.draft.marp.allow_local_files,
                "Allow local slide assets within the current host/sandbox access",
            );
            ui.small("Tools must already be installed on the project host. Rendering/export uses its active sandbox; no automatic installation or project JavaScript config loading.");
        });
    }

    fn sandbox_settings_ui(&mut self, ui: &mut egui::Ui) {
        let palette = self.themes.active().palette;
        if let Some(workspace) = self.workspace.as_ref() {
            ui.label(palette.tag(workspace.plan.label()));
            ui.add_space(8.);
        }
        layout::section(ui, "Sandbox access", palette, |ui| {
            ui.label(RichText::new("Changes take effect after applying and probing the new policy. Editor buffers stay open; the project shell restarts.").small().color(palette.muted));
            layout::subtitle(
                ui,
                "Applied rules also become the defaults for projects without a saved policy.",
                palette,
            );
            self.sandbox_presets
                .ui(ui, &mut self.workbench.draft.sandbox, palette);
            sandbox_options_ui(ui, &mut self.workbench.draft.sandbox, palette);
            ui.add_space(8.);
            if self.workspace.preparing() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Probing updated sandbox…");
                });
            }
            if crate::keyboard::button(ui, "Reset sandbox draft to defaults").clicked() {
                let enabled = self.workbench.draft.sandbox.enabled;
                self.workbench.draft.sandbox = sandbox::Options {
                    enabled,
                    ..Default::default()
                };
            }
        });
    }
    /// Queue changed project settings and sandbox defaults in shared preference storage.
    pub(in crate::app) fn persist_project_preferences(
        &mut self,
        storage: Option<&mut (dyn eframe::Storage + 'static)>,
    ) {
        if !self.workbench.preferences_pending {
            return;
        }
        self.workbench.preferences_pending = false;
        if let Some(storage) = storage {
            self.workbench.store(storage);
            if let Ok(value) = serde_json::to_string(&self.sandbox_defaults) {
                storage.set_string("sandbox_defaults", value);
            }
            storage.flush();
        } else {
            self.notify(
                "Project settings applied, but preference storage is unavailable.",
                true,
            );
        }
    }
    /// Select host/project-keyed settings after preparation, retain the actual requested
    /// sandbox options and refresh only tools needed by the visible context.
    /// Implicit CWD startup uses a temporary Normal policy; it must not overwrite
    /// the grants that an explicit reopen will restore.
    pub(in crate::app) fn load_project_tools(
        &mut self,
        ctx: &egui::Context,
        remember_policy: bool,
    ) {
        let Some(w) = self.workspace.as_ref() else {
            return;
        };
        self.workbench.key = self.project_settings_key(&w.root, w.remote.is_some());
        let mut prefs = self
            .workbench
            .preferences
            .get(&self.workbench.key)
            .cloned()
            .unwrap_or_default();
        prefs.sandbox = w.sandbox_options.clone();
        self.workbench.prefs = prefs.clone();
        self.workbench.draft = prefs;
        if remember_policy {
            self.workbench.save_preferences();
        }
        self.sync_project_environment();
        if self.environment_visible() {
            self.refresh_runtimes(ctx);
        }
        if self.environment_visible()
            || self.documents.iter().any(|d| {
                crate::languages::detect(d.path.as_deref()).is_some_and(|l| l.id == "python")
            })
        {
            self.refresh_environment(false, ctx);
        }
        if self.panel_visible(Panel::Git) {
            self.refresh_git(ctx);
        }
    }
    /// Serialize the host transport identity and project path into the settings-map key.
    pub(in crate::app) fn project_settings_key(&self, path: &str, remote: bool) -> String {
        let profile = self
            .workspace
            .as_ref()
            .and_then(|w| w.remote.as_ref())
            .filter(|_| remote)
            .map(|r| &r.profile);
        Self::project_settings_key_for(path, profile)
    }
    /// Stable preference identity for a location, including a host not currently connected.
    pub(in crate::app) fn project_settings_key_for(
        path: &str,
        profile: Option<&Profile>,
    ) -> String {
        let host = profile.map(|p| (&p.host, &p.user, &p.port, &p.config, &p.jump));
        serde_json::to_string(&(host, path)).unwrap_or_default()
    }
    /// Return requested grants saved for exactly this host/project, or None if none were recorded.
    pub(in crate::app) fn saved_sandbox_for(
        &self,
        path: &str,
        remote: bool,
    ) -> Option<sandbox::Options> {
        self.workbench
            .preferences
            .get(&self.project_settings_key(path, remote))
            .map(|p| p.sandbox.clone())
    }
    /// Bookmarks can resolve current preferences before connecting to their saved host.
    pub(in crate::app) fn saved_project_sandbox(
        &self,
        path: &str,
        profile: Option<&Profile>,
    ) -> Option<sandbox::Options> {
        self.workbench
            .preferences
            .get(&Self::project_settings_key_for(path, profile))
            .map(|p| p.sandbox.clone())
    }
    /// Collect saved project policies only for the currently selected local or SSH host identity.
    pub(in crate::app) fn sandbox_policies_for_host(
        &self,
        remote: bool,
    ) -> BTreeMap<String, sandbox::Options> {
        let host: serde_json::Value =
            serde_json::from_str(&self.project_settings_key("", remote)).unwrap_or_default();
        self.workbench
            .preferences
            .iter()
            .filter_map(|(key, prefs)| {
                let key: serde_json::Value = serde_json::from_str(key).ok()?;
                if key[0] == host[0] {
                    Some((key[1].as_str()?.to_owned(), prefs.sandbox.clone()))
                } else {
                    None
                }
            })
            .collect()
    }
    /// Return configured queue/cancel executables, substituting squeue/scancel for blank overrides.
    pub(in crate::app) fn slurm_programs(&self) -> (String, String) {
        (
            if self.workbench.prefs.slurm_queue.trim().is_empty() {
                "squeue".into()
            } else {
                self.workbench.prefs.slurm_queue.clone()
            },
            if self.workbench.prefs.slurm_cancel.trim().is_empty() {
                "scancel".into()
            } else {
                self.workbench.prefs.slurm_cancel.clone()
            },
        )
    }
    pub(in crate::app) fn slurm_info_program(&self) -> String {
        if self.workbench.prefs.slurm_info.trim().is_empty() {
            "sinfo".into()
        } else {
            self.workbench.prefs.slurm_info.clone()
        }
    }
    /// Edit host-side Slurm executable/wrapper paths in the uncommitted project settings draft.
    pub(in crate::app) fn slurm_settings_ui(&mut self, ui: &mut egui::Ui) {
        crate::keyboard::collapsing(ui, "Slurm executable paths / wrappers", |ui| {
            ui.label("Programs on the project host; wrappers may load site modules.");
            ui.label("squeue");
            ui.add(crate::keyboard::named(
                "squeue executable",
                layout::text_input(ui, &mut self.workbench.draft.slurm_queue),
            ));
            ui.label("scancel");
            ui.add(crate::keyboard::named(
                "scancel executable",
                layout::text_input(ui, &mut self.workbench.draft.slurm_cancel),
            ));
            ui.label("sinfo (capacity overview)");
            ui.add(crate::keyboard::named(
                "sinfo executable",
                layout::text_input(ui, &mut self.workbench.draft.slurm_info),
            ));
            if crate::keyboard::button(ui, "Save Slurm settings").clicked() {
                self.workbench.prefs.slurm_queue = self.workbench.draft.slurm_queue.trim().into();
                self.workbench.prefs.slurm_cancel = self.workbench.draft.slurm_cancel.trim().into();
                self.workbench.prefs.slurm_info = self.workbench.draft.slurm_info.trim().into();
                self.slurm.overview.reset();
                self.workbench.save_preferences();
            }
        });
    }
}
