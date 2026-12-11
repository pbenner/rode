//! Model path selection uses the shared native browser on one captured host.
use super::*;
use rode_runtime_core::inference::Backend;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Executable,
    Model,
    OllamaStore,
}
impl Field {
    fn value(self, profile: &Profile) -> &str {
        match self {
            Self::Executable => &profile.executable,
            Self::Model => &profile.model,
            Self::OllamaStore => &profile.ollama_models,
        }
    }
    fn assign(self, profile: &mut Profile, value: String) {
        match self {
            Self::Executable => profile.executable = value,
            Self::Model => profile.model = value,
            Self::OllamaStore => profile.ollama_models = value,
        }
    }
    fn directory(self, backend: Backend) -> bool {
        self == Self::OllamaStore || (self == Self::Model && backend == Backend::Colibri)
    }
    fn start(self, profile: &Profile, root: &str) -> String {
        let value = self.value(profile);
        if !(value.starts_with('/') || value.starts_with('~') || value.starts_with('.')) {
            return root.into();
        }
        if self.directory(profile.backend) {
            value.into()
        } else {
            file_browser::parent(value)
        }
    }
}

pub(super) struct Picker {
    field: Field,
    backend: Backend,
    browser: file_browser::State,
    list: navigation::List,
    pending: Option<mpsc::Receiver<Result<crate::files::Response, String>>>,
    requested: Option<(u64, String)>,
    selected: Option<String>,
}
impl Picker {
    fn selected(&self) -> Option<String> {
        if self.browser.loading || self.browser.error.is_some() || self.browser.directory.is_empty()
        {
            return None;
        }
        let selected = self
            .selected
            .as_ref()
            .and_then(|path| self.browser.entries.iter().find(|e| &e.path == path));
        match self.field {
            Field::Executable => selected.filter(|e| !e.dir).map(|e| e.path.clone()),
            _ if self.field.directory(self.backend) => selected
                .filter(|e| e.dir)
                .map(|e| e.path.clone())
                .or_else(|| Some(self.browser.directory.clone())),
            _ => selected
                .map(|e| e.path.clone())
                .or_else(|| Some(self.browser.directory.clone())),
        }
    }
}

impl EditorApp {
    pub(super) fn open_model_path(&mut self, field: Field, ctx: &egui::Context) {
        let path = field.start(&self.models.draft, &self.root());
        self.models.picker = Some(Picker {
            field,
            backend: self.models.draft.backend,
            browser: Default::default(),
            list: Default::default(),
            pending: None,
            requested: None,
            selected: None,
        });
        self.load_model_path(path, ctx);
    }

    fn load_model_path(&mut self, path: String, ctx: &egui::Context) {
        let root = self.root();
        let Some(picker) = &mut self.models.picker else {
            return;
        };
        let path = file_browser::resolve_path(
            if picker.browser.directory.is_empty() {
                &root
            } else {
                &picker.browser.directory
            },
            &path,
        );
        let token = picker.browser.begin(&path);
        picker.requested = Some((token, path.clone()));
        picker.selected = None;
        let (send, receive) = mpsc::channel();
        picker.pending = Some(receive);
        // Discovery may browse host paths; selecting one never grants it to a sandbox.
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

    pub(super) fn model_path_picker_ui(&mut self, ctx: &egui::Context) {
        let host = self.model_profile_host().label();
        let palette = self.themes.active().palette;
        let Some(picker) = &mut self.models.picker else {
            return;
        };
        let reply = picker.pending.as_ref().and_then(|r| match r.try_recv() {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("Path listing worker ended".into())),
            Err(mpsc::TryRecvError::Empty) => None,
        });
        if let Some(result) = reply {
            picker.pending = None;
            picker.browser.loading = false;
            if picker
                .requested
                .take()
                .is_some_and(|(token, path)| picker.browser.matches(token, &path))
            {
                match result {
                    Ok(response) => picker.browser.loaded(response),
                    Err(error) => picker.browser.error = Some(error),
                }
            }
        }
        let mut path = None;
        let mut chosen = None;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("model-path-picker"))
            .frame(layout::settings_frame(palette))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 64.).clamp(200., 620.));
                let top = ui.cursor().top();
                ui.heading(match picker.field {
                    Field::Executable => "Choose model server executable",
                    Field::Model if picker.backend == Backend::Colibri => "Choose model folder",
                    Field::Model => "Choose model file or folder",
                    Field::OllamaStore => "Choose Ollama model store",
                });
                ui.label(host);
                ui.add_enabled_ui(!picker.browser.loading, |ui| {
                    ui.horizontal(|ui| {
                        let up = crate::keyboard::button(ui, "Up");
                        ui_probe::button(ui, "model-path-up", &up);
                        if up.clicked() {
                            path = Some(file_browser::parent(&picker.browser.directory));
                        }
                        let width = (ui.available_width()
                            - layout::button_width(ui, "Go")
                            - ui.spacing().item_spacing.x)
                            .max(1.);
                        let location = ui.add_sized(
                            [width, layout::control_height(ui)],
                            crate::text_edit::TextEdit::singleline(&mut picker.browser.location),
                        );
                        ui_probe::button(ui, "model-path-location", &location);
                        let go = crate::keyboard::button(ui, "Go");
                        ui_probe::button(ui, "model-path-go", &go);
                        if go.clicked()
                            || (location.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            path = Some(picker.browser.location.clone());
                        }
                    });
                });
                if picker.browser.loading {
                    ui.spinner();
                }
                if let Some(error) = &picker.browser.error {
                    ui.colored_label(palette.error, error);
                }
                let directories = picker.field.directory(picker.backend);
                let entries: Vec<_> = picker
                    .browser
                    .entries
                    .iter()
                    .filter(|e| !directories || e.dir)
                    .cloned()
                    .collect();
                let height = (ctx.content_rect().height()
                    - 80.
                    - (ui.cursor().top() - top)
                    - layout::control_height(ui))
                .clamp(40., 320.);
                if let Some(choice) = file_browser::rows_with_options(
                    ui,
                    "model-path-rows",
                    &entries,
                    true,
                    &mut picker.list,
                    "",
                    (0, false),
                    picker.selected.as_deref(),
                    !picker.browser.loading,
                    file_browser::RowOptions {
                        height: Some(height),
                        ..Default::default()
                    },
                ) {
                    match choice {
                        file_browser::Choice::Open(e) if e.dir => path = Some(e.path),
                        file_browser::Choice::Open(e) => {
                            picker.selected = Some(e.path);
                            chosen = picker.selected();
                        }
                        file_browser::Choice::Select(e) => picker.selected = Some(e.path),
                        file_browser::Choice::Parent => {
                            path = Some(file_browser::parent(&picker.browser.directory))
                        }
                    }
                }
                ui.horizontal(|ui| {
                    let selection = picker.selected();
                    let button = ui.add_enabled(
                        selection.is_some(),
                        crate::keyboard::Button::new(match picker.field {
                            Field::Executable => "Use selected file",
                            _ if directories => "Use this folder",
                            _ => "Use selected path",
                        }),
                    );
                    ui_probe::button(ui, "model-path-use", &button);
                    if button.clicked() {
                        chosen = selection;
                    }
                    let button = crate::keyboard::button(ui, "Cancel");
                    ui_probe::button(ui, "model-path-cancel", &button);
                    cancel = button.clicked();
                });
            });
        if let Some(path) = chosen {
            if picker.backend == self.models.draft.backend {
                picker.field.assign(&mut self.models.draft, path);
            }
            self.models.picker = None;
        } else if cancel || modal.should_close() {
            self.models.picker = None;
        } else if let Some(path) = path {
            self.load_model_path(path, ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pickers_distinguish_executables_model_locations_and_installed_tags() {
        let mut profile = Profile {
            model: "vendor/model".into(),
            ..Default::default()
        };
        assert_eq!(Field::Model.start(&profile, "/project"), "/project");
        profile.executable = "/tools/coli".into();
        assert_eq!(Field::Executable.start(&profile, "/project"), "/tools");
        profile.model = "/models/qwen".into();
        assert_eq!(Field::Model.start(&profile, "/project"), "/models/qwen");
        let mut picker = Picker {
            field: Field::Executable,
            backend: Backend::Colibri,
            browser: Default::default(),
            list: Default::default(),
            pending: None,
            requested: None,
            selected: Some("/tools/folder".into()),
        };
        picker.browser.loaded(files::Response {
            path: "/tools".into(),
            entries: vec![Entry {
                path: "/tools/folder".into(),
                name: "folder".into(),
                dir: true,
            }],
            ..Default::default()
        });
        assert!(
            picker.selected().is_none(),
            "A folder cannot be an executable"
        );
        picker.field = Field::Model;
        assert_eq!(picker.selected().as_deref(), Some("/tools/folder"));
        picker.browser.error = Some("Permission denied".into());
        assert!(
            picker.selected().is_none(),
            "Failed listings cannot authorize a stale selection"
        );
        profile.select_backend(Backend::Ollama);
        profile.model = "qwen:latest".into();
        Field::OllamaStore.assign(&mut profile, "/store".into());
        assert_eq!(profile.model, "qwen:latest");
        assert_eq!(profile.ollama_models, "/store");
    }
}
