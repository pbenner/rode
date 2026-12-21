//! Native core Jupyter widgets. Immutable output snapshots own model state;
//! this disposable view owns only image textures and frontend playback clocks.
use super::*;
use std::{collections::BTreeMap, sync::Weak};

pub(super) const VIEW: &str = "application/vnd.jupyter.widget-view+json";
const STATE: &str = "application/vnd.jupyter.widget-state+json";

pub(super) enum Action {
    Send { id: String, data: Value },
    Link(String),
    Image(output_image::Action, Value),
}
#[derive(Default)]
pub(super) struct View {
    outputs: outputs::View,
    images: HashMap<String, Image>,
    plays: HashMap<String, Playback>,
    visible: HashSet<String>,
    connected: HashSet<String>,
    saved: Arc<Value>,
    edits: HashMap<String, Edit>,
    next: u64,
}
struct Image {
    source: String,
    output: Weak<Value>,
    generation: u64,
    pending: bool,
    cancel: Arc<AtomicBool>,
    picture: Option<output_image::Image>,
    error: Option<String>,
    presentation: output_image::Presentation,
}
impl Drop for Image {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
#[derive(Default)]
struct Playback {
    deadline: Option<f64>,
    awaiting: Option<Value>,
}
#[derive(Default)]
struct Edit {
    value: Value,
    waiting: Option<Value>,
    editing: bool,
    dirty: bool,
}
impl Edit {
    fn sync(&mut self, remote: &Value) {
        if self.waiting.as_ref() == Some(remote) {
            self.waiting = None;
        }
        if !self.editing && !self.dirty && self.waiting.is_none() {
            self.value = remote.clone();
        }
    }
    fn sent(&mut self) {
        self.waiting = Some(self.value.clone());
        self.dirty = false;
    }

    fn slider_change(
        &mut self,
        response: &egui::Response,
        value: Value,
        state: &Value,
        live: bool,
    ) -> Option<Value> {
        self.editing = response.dragged() || response.has_focus();
        if !live || state["disabled"] == true {
            self.editing = false;
            self.dirty = false;
            return None;
        }
        if response.changed() {
            self.value = value;
            self.dirty = true;
        }
        if self.dirty && (state["continuous_update"] != false || !response.dragged()) {
            let value = self.value.clone();
            self.sent();
            Some(value)
        } else {
            None
        }
    }
}

impl View {
    pub(super) fn new(metadata: &Value) -> Self {
        Self {
            saved: Arc::new(metadata["widgets"][STATE].clone()),
            ..Default::default()
        }
    }
    pub(super) fn ready(&mut self) {
        self.connected.clear();
        self.plays.clear();
        self.edits.clear();
    }
    pub(super) fn connect(&mut self, output: &Value) {
        if let Some(id) = output["data"][VIEW]["model_id"].as_str() {
            self.connected.insert(id.into());
        }
    }
    pub(super) fn begin(&mut self) {
        self.visible.clear();
        self.outputs.begin();
    }
    pub(super) fn end(&mut self, book: &Notebook) {
        self.outputs.end();
        // Keep image geometry while releasing offscreen textures, just as ordinary
        // notebook images do. A later decode must not collapse the cell on return.
        let mut present = HashSet::new();
        let mut roots = HashSet::new();
        for output in book.cells.iter().flat_map(|cell| cell.outputs()) {
            if let Some(root) = output["data"][VIEW]["model_id"].as_str() {
                roots.insert(root);
                if let Some(models) = output["data"][STATE]["state"].as_object() {
                    present.extend(models.keys().map(String::as_str));
                }
            }
        }
        if !roots.is_empty()
            && let Some(models) = self.saved["state"].as_object()
        {
            present.extend(models.keys().map(String::as_str));
        }
        self.images.retain(|id, image| {
            if !present.contains(id.as_str()) {
                return false;
            }
            if !self.visible.contains(id) && (image.pending || image.picture.is_some()) {
                image.cancel.store(true, Ordering::Release);
                image.cancel = Arc::new(AtomicBool::new(false));
                image.picture = None;
                image.pending = false;
                image.generation = 0;
                image.source.clear();
                image.output = Weak::new();
            }
            true
        });
        self.plays.retain(|id, _| self.visible.contains(id));
        self.edits.retain(|id, _| self.visible.contains(id));
        self.connected.retain(|id| roots.contains(id.as_str()));
    }
    pub(super) fn complete(
        &mut self,
        ctx: &egui::Context,
        id: String,
        generation: u64,
        result: Result<crate::images::Decoded, String>,
    ) {
        let Some(image) = self
            .images
            .get_mut(&id)
            .filter(|image| image.generation == generation)
        else {
            return;
        };
        image.pending = false;
        match result {
            Ok(decoded) => {
                if let Some(picture) = &mut image.picture {
                    picture.replace(decoded);
                } else {
                    image.picture = Some(output_image::Image::new(
                        ctx,
                        format!("widget-{id}"),
                        decoded,
                    ));
                }
                image.error = None;
            }
            Err(error) => image.error = Some(error),
        }
    }
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        output: &Arc<Value>,
        live: bool,
        jobs: &mut Vec<PictureJob>,
        copying: bool,
        context: &outputs::Context<'_>,
    ) -> Vec<Action> {
        let bundle = &output["data"];
        let Some(root) = bundle[VIEW]["model_id"].as_str() else {
            return vec![];
        };
        let saved = self.saved.clone();
        let models = if bundle[STATE]["state"].is_object() {
            &bundle[STATE]["state"]
        } else {
            &saved["state"]
        };
        let live = live && self.connected.contains(root);
        if !models.is_object() {
            ui.weak("Widget state is unavailable. Run this cell to create its controls.");
            return vec![];
        }
        let mut actions = vec![];
        let mut patches = vec![];
        ui.push_id(("widgets", root), |ui| {
            self.node(
                ui,
                root,
                models,
                output,
                live,
                jobs,
                copying,
                context,
                &mut patches,
                &mut actions,
                &mut vec![],
            );
        });
        if !live {
            ui.weak("Saved widget preview · Run the cell to connect its controls.");
        }
        for (id, patch) in patches {
            for (id, state) in linked_patches(models, &id, patch) {
                actions.push(Action::Send {
                    id,
                    data: json!({"method":"update", "state":state, "buffer_paths":[]}),
                });
            }
        }
        actions
    }
    #[allow(clippy::too_many_arguments)]
    fn node(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        models: &Value,
        output: &Arc<Value>,
        live: bool,
        jobs: &mut Vec<PictureJob>,
        copying: bool,
        context: &outputs::Context<'_>,
        patches: &mut Vec<(String, Value)>,
        actions: &mut Vec<Action>,
        ancestors: &mut Vec<String>,
    ) {
        if ancestors.len() >= 32 || ancestors.iter().any(|parent| parent == id) {
            ui.weak("Widget layout contains a cycle or is too deeply nested.");
            return;
        }
        let model = &models[id];
        let state = &model["state"];
        let Some(name) = state["_model_name"]
            .as_str()
            .or_else(|| model["model_name"].as_str())
        else {
            ui.weak("Widget is no longer available. Run its cell again.");
            return;
        };
        let module = state["_model_module"]
            .as_str()
            .or_else(|| model["model_module"].as_str())
            .unwrap_or("");
        if !matches!(
            module,
            "@jupyter-widgets/controls" | "@jupyter-widgets/output" | "@jupyter-widgets/base"
        ) {
            ui.weak(format!(
                "Custom widget {name} ({module}) is not supported by this viewer."
            ));
            return;
        }
        self.visible.insert(id.into());
        ancestors.push(id.into());
        ui.push_id(id, |ui| match name {
            "VBoxModel" | "HBoxModel" | "BoxModel" => {
                let mut children = |ui: &mut egui::Ui| {
                    if let Some(children) = state["children"].as_array() {
                        for child in children.iter().take(1024) {
                            if let Some(child) = reference(child) {
                                self.node(
                                    ui, child, models, output, live, jobs, copying, context,
                                    patches, actions, ancestors,
                                );
                                ui.add_space(4.);
                            }
                        }
                    }
                };
                if name == "HBoxModel" {
                    ui.horizontal_wrapped(children);
                } else {
                    ui.vertical(&mut children);
                }
            }
            "ImageModel" => self.image(ui, id, model, output, jobs, copying, actions),
            "PlayModel" => {
                let playback = self.plays.entry(id.into()).or_default();
                if let Some(patch) = playback.show(ui, id, state, live) {
                    patches.push((id.into(), patch));
                }
            }
            "IntSliderModel"
            | "FloatSliderModel"
            | "IntTextModel"
            | "BoundedIntTextModel"
            | "FloatTextModel"
            | "BoundedFloatTextModel" => {
                let integer = name.contains("Int");
                let edit = self.edits.entry(id.into()).or_default();
                edit.sync(&state["value"]);
                let mut value = edit.value.as_f64().unwrap_or(0.);
                let min = number(
                    state,
                    "min",
                    if name.contains("Slider") { 0. } else { -1e15 },
                );
                let max = number(
                    state,
                    "max",
                    if name.contains("Slider") { 100. } else { 1e15 },
                )
                .max(min);
                let step = number(state, "step", if integer { 1. } else { 0.1 }).max(0.000001);
                let response = ui
                    .add_enabled_ui(live && state["disabled"] != true, |ui| {
                        if name.contains("Slider") {
                            ui.horizontal(|ui| {
                                ui.label(state["description"].as_str().unwrap_or(""));
                                let mut slider = egui::Slider::new(&mut value, min..=max)
                                    .step_by(step)
                                    .trailing_fill(true)
                                    .show_value(false);
                                if integer {
                                    slider = slider.integer();
                                }
                                let mut response = show_slider(ui, slider);
                                if state["readout"] != false {
                                    let readout = ui.add(crate::keyboard::named(
                                        "Widget slider value",
                                        egui::DragValue::new(&mut value)
                                            .range(min..=max)
                                            .speed(step),
                                    ));
                                    response = if readout.has_focus() || readout.lost_focus() {
                                        readout.union(response)
                                    } else {
                                        response.union(readout)
                                    };
                                }
                                response
                            })
                            .inner
                        } else {
                            ui.horizontal(|ui| {
                                ui.label(state["description"].as_str().unwrap_or(""));
                                ui.add(crate::keyboard::named(
                                    "Widget value",
                                    egui::DragValue::new(&mut value)
                                        .range(min..=max)
                                        .speed(step),
                                ))
                            })
                            .inner
                        }
                    })
                    .inner;
                probe(ui, id, &response, &state["value"]);
                let value = if integer {
                    json!(value.round() as i64)
                } else {
                    json!(value)
                };
                if let Some(value) = edit.slider_change(&response, value, state, live) {
                    patches.push((id.into(), json!({"value":value})));
                }
            }
            "CheckboxModel" | "ToggleButtonModel" => {
                let mut value = state["value"] == true;
                let response = ui.add_enabled(
                    live && state["disabled"] != true,
                    egui::Checkbox::new(&mut value, state["description"].as_str().unwrap_or("")),
                );
                probe(ui, id, &response, &state["value"]);
                if response.changed() {
                    patches.push((id.into(), json!({"value":value})));
                }
            }
            "ButtonModel" => {
                let response = ui.add_enabled(
                    live && state["disabled"] != true,
                    crate::keyboard::Button::new(state["description"].as_str().unwrap_or("Button")),
                );
                probe(ui, id, &response, &Value::Null);
                if response.clicked() {
                    actions.push(Action::Send {
                        id: id.into(),
                        data: json!({"method":"custom", "content":{"event":"click"}}),
                    });
                }
            }
            "DropdownModel" | "SelectionSliderModel" => {
                let options = state["_options_labels"].as_array();
                if name == "SelectionSliderModel" || numeric_choices(state) {
                    if let Some(options) = options.filter(|options| !options.is_empty()) {
                        let edit = self.edits.entry(id.into()).or_default();
                        edit.sync(&state["index"]);
                        let mut index = edit.value.as_u64().unwrap_or(0) as usize;
                        let response = ui
                            .add_enabled_ui(live && state["disabled"] != true, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(state["description"].as_str().unwrap_or(""));
                                    let response = show_slider(
                                        ui,
                                        egui::Slider::new(&mut index, 0..=options.len() - 1)
                                            .integer()
                                            .show_value(false)
                                            .trailing_fill(true),
                                    );
                                    if state["readout"] != false {
                                        ui.label(
                                            options
                                                .get(index)
                                                .and_then(Value::as_str)
                                                .unwrap_or(""),
                                        );
                                    }
                                    response
                                })
                                .inner
                            })
                            .inner;
                        probe(ui, id, &response, &state["index"]);
                        if let Some(index) =
                            edit.slider_change(&response, json!(index), state, live)
                        {
                            patches.push((id.into(), json!({"index":index})));
                        }
                    } else {
                        ui.weak("No choices available");
                    }
                    return;
                }
                let mut index = state["index"].as_u64().unwrap_or(0) as usize;
                let old = index;
                ui.add_enabled_ui(live && state["disabled"] != true, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(state["description"].as_str().unwrap_or(""));
                        let selected = options
                            .and_then(|options| options.get(index))
                            .and_then(Value::as_str)
                            .unwrap_or("Choose…");
                        let response = crate::keyboard::ComboBox::new("choice", "Widget choice")
                            .selected_text(selected)
                            .show_ui(ui, |ui| {
                                for (at, option) in options.into_iter().flatten().enumerate() {
                                    crate::keyboard::selectable_value(
                                        ui,
                                        &mut index,
                                        at,
                                        option.as_str().unwrap_or(""),
                                    );
                                }
                            })
                            .response;
                        probe(ui, id, &response, &state["index"]);
                    });
                });
                if index != old {
                    patches.push((id.into(), json!({"index":index})));
                }
            }
            "LabelModel" | "TextModel" | "TextareaModel" => {
                let local = self.edits.entry(id.into()).or_default();
                local.sync(&state["value"]);
                let mut value = local.value.as_str().unwrap_or("").to_owned();
                ui.label(state["description"].as_str().unwrap_or(""));
                if name == "LabelModel" {
                    ui.label(value);
                } else {
                    let edit = if name == "TextareaModel" {
                        egui::TextEdit::multiline(&mut value)
                    } else {
                        egui::TextEdit::singleline(&mut value)
                    };
                    let response = ui.add_enabled(
                        live && state["disabled"] != true,
                        crate::keyboard::named("Widget text", edit),
                    );
                    probe(ui, id, &response, &state["value"]);
                    local.editing = response.has_focus();
                    if response.changed() {
                        local.value = json!(value);
                        local.sent();
                        patches.push((id.into(), json!({"value":local.value})));
                    }
                }
            }
            "OutputModel" => {
                for (index, child) in state["outputs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    if let Some(url) = ui
                        .push_id(("widget-output", index), |ui| {
                            self.outputs.show(ui, child, output, context, jobs)
                        })
                        .inner
                    {
                        actions.push(Action::Link(url));
                    }
                }
            }
            _ => {
                ui.weak(format!("Widget {name} is not supported by this viewer."));
            }
        });
        ancestors.pop();
    }
    pub(super) fn output_preview(&mut self, token: u64) -> Option<&mut markdown::Preview> {
        self.outputs.preview(token)
    }
    #[allow(clippy::too_many_arguments)]
    fn image(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        model: &Value,
        output: &Arc<Value>,
        jobs: &mut Vec<PictureJob>,
        copying: bool,
        actions: &mut Vec<Action>,
    ) {
        let Some((data, path, mime)) = image_data(model) else {
            self.images.remove(id);
            ui.weak("Widget image is empty or uses an unsupported format.");
            return;
        };
        if !self
            .images
            .get(id)
            .is_some_and(|image| image.pending || image.picture.is_some())
            && self
                .images
                .values()
                .filter(|image| image.pending || image.picture.is_some())
                .count()
                >= 16
        {
            ui.weak("Only 16 widget images are previewed at once.");
            return;
        }
        let cached = self.images.entry(id.into()).or_insert_with(|| Image {
            source: String::new(),
            output: Weak::new(),
            generation: 0,
            pending: false,
            picture: None,
            error: None,
            cancel: Arc::new(AtomicBool::new(false)),
            presentation: output_image::Presentation::new(output_image::Identity::new(output, 0)),
        });
        let output = Arc::downgrade(output);
        if !cached.pending && !cached.output.ptr_eq(&output) {
            cached.output = output;
            let source = crate::files::digest(data.as_bytes());
            if cached.source != source {
                self.next += 1;
                cached.generation = self.next;
                cached.source = source;
                cached.pending = true;
                jobs.push(PictureJob {
                    target: Target::Widget {
                        id: id.into(),
                        generation: self.next,
                    },
                    encoded: Some((data.into(), path.into())),
                    path: String::new(),
                    cancel: cached.cancel.clone(),
                });
            }
        }
        let content = match (&mut cached.picture, &cached.error) {
            (Some(picture), _) => output_image::Content::Ready(picture),
            (_, Some(error)) => output_image::Content::Error(error),
            _ => output_image::Content::Pending,
        };
        let uid = egui::Id::new(id).value();
        let result = ui.vertical(|ui| cached.presentation.show(ui, content, 1, uid, 0, copying));
        ui_probe::button(ui, &format!("notebook-widget-image:{id}"), &result.response);
        if cached.picture.is_some() {
            ui_probe::button(
                ui,
                &format!("notebook-widget-image-ready:{id}"),
                &result.response,
            );
        }
        if let Some(action) = result.inner {
            actions.push(Action::Image(action, json!({mime:data})));
        }
    }
}

fn show_slider(ui: &mut egui::Ui, slider: egui::Slider<'_>) -> egui::Response {
    let response = ui
        .scope(|ui| {
            // Keep the unfilled track visible even when the containing cell has
            // the same background as an ordinary inactive widget.
            ui.visuals_mut().widgets.inactive.bg_fill = ui
                .visuals()
                .widgets
                .inactive
                .fg_stroke
                .color
                .gamma_multiply(0.25);
            ui.add(crate::keyboard::named("Widget slider", slider))
        })
        .inner;
    if response.drag_started() {
        response.request_focus();
    }
    response
}

fn numeric_choices(state: &Value) -> bool {
    state["index"].as_u64().is_some()
        && state["_options_labels"].as_array().is_some_and(|options| {
            options.len() > 1
                && options.iter().all(|label| {
                    label
                        .as_str()
                        .and_then(|label| label.trim().parse::<f64>().ok())
                        .is_some_and(f64::is_finite)
                })
        })
}

fn probe(ui: &egui::Ui, id: &str, response: &egui::Response, value: &Value) {
    ui_probe::button(ui, &format!("notebook-widget:{id}"), response);
    ui_probe::value(
        ui,
        &format!("notebook-widget-value:{id}"),
        response,
        &value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string()),
    );
}
fn number(state: &Value, key: &str, default: f64) -> f64 {
    state[key]
        .as_f64()
        .filter(|value| value.is_finite())
        .unwrap_or(default)
}
fn reference(value: &Value) -> Option<&str> {
    value.as_str()?.strip_prefix("IPY_MODEL_")
}
fn image_data(model: &Value) -> Option<(&str, &'static str, &'static str)> {
    let (path, mime) = match model["state"]["format"].as_str().unwrap_or("png") {
        "png" => ("widget.png", "image/png"),
        "jpeg" | "jpg" => ("widget.jpg", "image/jpeg"),
        "gif" => ("widget.gif", "image/gif"),
        _ => return None,
    };
    let data = model["buffers"].as_array()?.iter().find(|buffer|
        buffer["encoding"] == "base64" && buffer["path"] == json!(["value"]))?["data"].as_str()?;
    Some((data, path, mime))
}

/// Apply frontend jslink/dlink dependencies without recursion or duplicate sends.
fn linked_patches(models: &Value, id: &str, patch: Value) -> BTreeMap<String, Value> {
    let mut result = BTreeMap::<String, Value>::new();
    let mut queue = vec![];
    if let Some(patch) = patch.as_object() {
        queue.extend(
            patch
                .iter()
                .map(|(key, value)| (id.to_owned(), key.clone(), value.clone())),
        );
    }
    while let Some((id, key, value)) = queue.pop() {
        let entry = result.entry(id.clone()).or_insert_with(|| json!({}));
        if entry.get(&key).is_some() {
            continue;
        }
        entry[&key] = value.clone();
        for model in models
            .as_object()
            .into_iter()
            .flat_map(|models| models.values())
        {
            let state = &model["state"];
            let name = state["_model_name"].as_str().unwrap_or("");
            if !matches!(name, "LinkModel" | "DirectionalLinkModel") {
                continue;
            }
            for (from, to) in if name == "LinkModel" {
                vec![("source", "target"), ("target", "source")]
            } else {
                vec![("source", "target")]
            } {
                if reference(&state[from][0]) == Some(&id)
                    && state[from][1] == key
                    && let (Some(target), Some(trait_name)) =
                        (reference(&state[to][0]), state[to][1].as_str())
                    && models.get(target).is_some()
                {
                    queue.push((target.into(), trait_name.into(), value.clone()));
                }
            }
        }
    }
    result
}

impl Playback {
    fn show(&mut self, ui: &mut egui::Ui, id: &str, state: &Value, live: bool) -> Option<Value> {
        let now = ui.input(|input| input.time);
        let interval = number(state, "interval", 100.).clamp(1., 3_600_000.) / 1000.;
        let value = number(state, "value", 0.) as i64;
        let min = number(state, "min", 0.) as i64;
        let max = (number(state, "max", 100.) as i64).max(min);
        let step = (number(state, "step", 1.) as i64).max(1);
        let playing = state["playing"] == true;
        if self.awaiting.as_ref() == Some(&state["value"]) {
            self.awaiting = None;
        }
        let mut change = None;
        ui.add_enabled_ui(live && state["disabled"] != true, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(state["description"].as_str().unwrap_or(""));
                let start = crate::keyboard::button(ui, "Restart");
                ui_probe::button(ui, &format!("notebook-widget-restart:{id}"), &start);
                if start.clicked() {
                    change = Some(json!({"value":min}));
                }
                let play = crate::keyboard::button(ui, if playing { "Pause" } else { "Play" });
                probe(ui, id, &play, &state["value"]);
                ui_probe::button(
                    ui,
                    &format!(
                        "notebook-widget-{}:{id}",
                        if playing { "playing" } else { "paused" }
                    ),
                    &play,
                );
                if play.clicked() {
                    change = Some(if !playing && value >= max {
                        json!({"playing":true, "value":min})
                    } else {
                        json!({"playing":!playing})
                    });
                }
                let step_button = crate::keyboard::button(ui, "Next frame");
                if step_button.clicked() {
                    change =
                        Some(json!({"playing":false, "value":value.saturating_add(step).min(max)}));
                }
                if state["show_repeat"] != false {
                    let mut repeat = state["repeat"] == true;
                    if ui.checkbox(&mut repeat, "Repeat").changed() {
                        change = Some(json!({"repeat":repeat}));
                    }
                }
            });
        });
        if playing && live && state["disabled"] != true {
            let deadline = *self.deadline.get_or_insert(now + interval);
            if now >= deadline && self.awaiting.is_none() {
                change.get_or_insert_with(|| {
                    if value < max {
                        json!({"value":value.saturating_add(step).min(max)})
                    } else if state["repeat"] == true {
                        json!({"value":min})
                    } else {
                        json!({"playing":false})
                    }
                });
            } else if deadline > now {
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f64(deadline - now));
            }
        } else {
            self.deadline = None;
        }
        if let Some(change) = &change {
            self.deadline = Some(now + interval);
            self.awaiting = change.get("value").cloned();
            if playing || change["playing"] == true {
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f64(interval));
            }
        }
        change
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabling_or_disconnecting_a_slider_cancels_its_deferred_gesture() {
        for model in ["IntSliderModel", "SelectionSliderModel"] {
            for (live, disabled) in [(false, false), (true, true)] {
                let ctx = egui::Context::default();
                let images = Arc::new(markdown::Images::default());
                let context = outputs::Context {
                    path: "/project/test.ipynb",
                    images: &images,
                    font_size: 16.,
                    palette: Default::default(),
                };
                let mut view = View::default();
                view.connected.insert("slider".into());
                view.edits.insert(
                    "slider".into(),
                    Edit {
                        value: json!(2),
                        editing: true,
                        dirty: true,
                        ..Default::default()
                    },
                );
                let output = Arc::new(json!({"data":{
                    VIEW: {"model_id":"slider"},
                    STATE: {"state":{"slider":{"state":{
                        "_model_module":"@jupyter-widgets/controls", "_model_name":model,
                        "value":0, "index":0, "min":0,"max":2,"step":1,
                        "_options_labels":["past","present","future"],
                        "continuous_update":false, "disabled":disabled
                    }}}}
                }}));
                let mut actions = vec![];
                let _ = ctx.run(Default::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        actions = view.show(ui, &output, live, &mut vec![], false, &context);
                    });
                });
                assert!(
                    actions.is_empty(),
                    "A disabled or offline control submitted work"
                );
                assert!(!view.edits["slider"].dirty);
                let mut enabled = (*output).clone();
                enabled["data"][STATE]["state"]["slider"]["state"]["disabled"] = json!(false);
                let enabled = Arc::new(enabled);
                let _ = ctx.run(Default::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        actions = view.show(ui, &enabled, true, &mut vec![], false, &context);
                    });
                });
                assert!(actions.is_empty(), "Re-enabling replayed a canceled edit");
            }
        }
    }

    #[test]
    fn numeric_choices_preserve_categorical_empty_and_unselected_dropdowns() {
        for labels in [
            json!(["early", "late"]),
            json!(["0", "NaN"]),
            json!([]),
            json!(["1"]),
        ] {
            assert!(!numeric_choices(
                &json!({"index":0,"_options_labels":labels})
            ));
        }
        assert!(!numeric_choices(
            &json!({"index":null,"_options_labels":["0","1"]})
        ));
        assert!(numeric_choices(
            &json!({"index":0,"_options_labels":["-2e-3","0.25","2.0"]})
        ));
    }

    #[test]
    fn edits_survive_delayed_echoes_and_deferred_slider_updates() {
        let mut edit = Edit::default();
        edit.sync(&json!(0));
        edit.editing = true;
        edit.value = json!(1);
        edit.sent();
        edit.value = json!(2);
        edit.sent();
        edit.sync(&json!(1));
        assert_eq!(edit.value, json!(2), "An older echo replaced newer input");
        edit.sync(&json!(2));
        assert!(edit.waiting.is_none());
        edit.editing = false;
        edit.sync(&json!(3));
        assert_eq!(edit.value, json!(3));
        edit.value = json!(4);
        edit.dirty = true;
        edit.sync(&json!(3));
        assert_eq!(
            edit.value,
            json!(4),
            "A slider release lost its deferred edit"
        );
    }

    #[test]
    fn frontend_links_follow_direction_and_break_cycles_without_duplicate_updates() {
        let models = json!({
            "play":{"state":{}}, "slider":{"state":{}}, "label":{"state":{}},
            "link":{"state":{"_model_name":"LinkModel", "source":["IPY_MODEL_play","value"], "target":["IPY_MODEL_slider","value"]}},
            "directional":{"state":{"_model_name":"DirectionalLinkModel", "source":["IPY_MODEL_slider","value"], "target":["IPY_MODEL_label","value"]}},
            "cycle":{"state":{"_model_name":"LinkModel", "source":["IPY_MODEL_label","value"], "target":["IPY_MODEL_play","value"]}}
        });
        let result = linked_patches(&models, "play", json!({"value":7, "playing":true}));
        assert_eq!(result.len(), 3);
        assert_eq!(result["play"], json!({"value":7, "playing":true}));
        assert_eq!(result["slider"], json!({"value":7}));
        assert_eq!(result["label"], json!({"value":7}));
        let mut directed = models.clone();
        directed.as_object_mut().unwrap().remove("cycle");
        assert_eq!(
            linked_patches(&directed, "label", json!({"value":2})).len(),
            1
        );
        assert_eq!(
            linked_patches(&directed, "slider", json!({"value":2})).len(),
            3
        );
    }

    #[test]
    fn playback_uses_kernel_acknowledgements_and_does_not_run_detached_snapshots() {
        let ctx = egui::Context::default();
        let mut playback = Playback::default();
        let mut state = json!({"min":0,"max":2,"step":1,"value":0,"interval":100,"playing":true,"repeat":false});
        let mut frame = |time: f64, state: &Value, live: bool| {
            let mut action = None;
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        action = playback.show(ui, "play", state, live);
                    });
                },
            );
            action
        };
        assert!(frame(0., &state, true).is_none());
        assert_eq!(frame(0.11, &state, true), Some(json!({"value":1})));
        assert!(
            frame(10., &state, true).is_none(),
            "Unacknowledged values must not accumulate playback requests"
        );
        state["value"] = json!(1);
        assert_eq!(frame(10.01, &state, true), Some(json!({"value":2})));
        state["value"] = json!(2);
        assert_eq!(frame(10.2, &state, true), Some(json!({"playing":false})));
        assert!(frame(20., &state, false).is_none());
    }
}
