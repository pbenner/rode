//! Conversation-owned HTML views. Only visible references request host reads;
//! request identities and project changes prevent stale readers from surviving.
use super::*;

const RETAINED: usize = 4;
const IN_FLIGHT: usize = 2;
pub(super) const DEFAULT_HEIGHT: f32 = 340.;
const MIN_HEIGHT: f32 = 180.;
// Match the browser's maximum logical viewport dimension.
const MAX_HEIGHT: f32 = 16384.;
const GRIP_HEIGHT: f32 = 10.;

enum Content {
    Empty,
    Pending(u64),
    Ready(Box<html_view::View>),
    Error(String),
}
struct Entry {
    content: Content,
    network: bool,
    seen: u64,
    visible: u64,
    height: f32,
    drag_start: Option<f32>,
}

#[derive(Default)]
pub(in crate::app) struct State {
    root: String,
    message: String,
    entries: HashMap<(String, usize, String), Entry>,
    frame: u64,
    serial: u64,
    active: bool,
    pub enabled: bool,
    pub network_allowed: bool,
    pub open: Option<String>,
}

impl State {
    pub fn clear(&mut self) {
        self.entries.clear();
        self.message.clear();
        self.open = None;
    }
    pub fn begin(
        &mut self,
        root: &str,
        messages: &std::collections::VecDeque<agent::protocol::Message>,
        active: bool,
    ) {
        if self.root != root || !self.enabled {
            self.clear();
            self.root = root.into();
        }
        self.frame += 1;
        self.active = active;
        let ids: std::collections::HashSet<_> =
            messages.iter().map(|message| message.id.as_str()).collect();
        self.entries
            .retain(|(id, _, _), _| ids.contains(id.as_str()));
    }
    pub fn message(&mut self, id: &str) {
        self.message = id.into();
    }
    /// Only a rendered message can retire its old references. Hiding the chat
    /// or opening History pauses previews while preserving their page state.
    pub fn finish_message(&mut self) {
        self.entries
            .retain(|(id, _, _), entry| id != &self.message || entry.seen == self.frame);
    }
    pub fn target(&self, path: &str) -> Result<String, String> {
        if path.is_empty()
            || path.chars().any(char::is_control)
            || path.contains("://")
            || path.starts_with("//")
        {
            return Err("Visualization must reference an HTML file on the project host.".into());
        }
        if !crate::html::is_path(path) {
            return Err("Visualization must reference an HTML file.".into());
        }
        Ok(PathBuf::from(&self.root)
            .join(path)
            .to_string_lossy()
            .into())
    }
    /// Return the slot's preferred height, independent of browser reloads or eviction.
    pub fn reserve(&mut self, path: &str, position: usize) -> f32 {
        let entry = self
            .entries
            .entry((self.message.clone(), position, path.into()))
            .or_insert(Entry {
                content: Content::Empty,
                network: false,
                seen: self.frame,
                visible: 0,
                height: DEFAULT_HEIGHT,
                drag_start: None,
            });
        entry.seen = self.frame;
        entry.height
    }
    pub fn pause(&self) {
        for entry in self.entries.values() {
            if let Content::Ready(view) = &entry.content {
                view.visible(false);
            }
        }
    }
    pub fn requests(&mut self) -> Vec<(u64, String, bool)> {
        for entry in self.entries.values() {
            if let Content::Ready(view) = &entry.content {
                view.visible(self.active && entry.visible == self.frame);
            }
        }
        let mut warm: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| matches!(entry.content, Content::Ready(_)))
            .map(|(key, entry)| (entry.visible, key.clone()))
            .collect();
        warm.sort();
        let evict = warm.len().saturating_sub(RETAINED);
        for (_, key) in warm
            .into_iter()
            .filter(|(visible, _)| *visible != self.frame)
            .take(evict)
        {
            self.entries.get_mut(&key).unwrap().content = Content::Empty;
        }
        let pending = self
            .entries
            .values()
            .filter(|entry| matches!(entry.content, Content::Pending(_)))
            .count();
        let mut requests = vec![];
        if self.enabled && self.active {
            for ((_, _, path), entry) in &mut self.entries {
                if requests.len() + pending >= IN_FLIGHT {
                    break;
                }
                if entry.visible == self.frame && matches!(entry.content, Content::Empty) {
                    self.serial += 1;
                    entry.content = Content::Pending(self.serial);
                    requests.push((self.serial, path.clone(), entry.network));
                }
            }
        }
        requests
    }
    pub fn pending(&self, token: u64, path: &str) -> bool {
        self.entries.iter().any(|((_, _, target), entry)| {
            target == path && matches!(entry.content, Content::Pending(active) if active == token)
        })
    }
    pub fn complete(
        &mut self,
        token: u64,
        path: &str,
        result: Result<crate::html::Renderer, String>,
    ) {
        if let Some((_, entry)) = self.entries.iter_mut().find(|((_, _, target), entry)| {
            target == path && matches!(entry.content, Content::Pending(active) if active == token)
        }) {
            entry.content = match result {
                Ok(renderer) => {
                    let view = html_view::View::embedded(renderer);
                    view.visible(self.active && entry.visible == self.frame);
                    Content::Ready(Box::new(view))
                }
                Err(error) => Content::Error(error),
            };
        }
    }
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        path: &str,
        position: usize,
        palette: theme::Palette,
    ) {
        let key = (self.message.clone(), position, path.into());
        let Some(entry) = self.entries.get_mut(&key) else {
            return;
        };
        entry.visible = self.frame;
        let title = PathBuf::from(path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut ready = false;
        let pending = matches!(entry.content, Content::Pending(_));
        let frame = layout::settings_frame(palette).show(ui, |ui| {
            ui.set_min_height(ui.available_height());
            if !self.active { ui.disable(); }
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::Label::new(palette.tag(format!("Visualization · {title}"))).truncate()).on_hover_text(path);
                let open = keyboard::small_button(ui, "Open").on_hover_text("Open in the HTML viewer");
                ui_probe::value(ui, "agent-visualization-open", &open, path);
                if open.clicked() { self.open = Some(path.into()); }
                let reload = ui.add_enabled(!pending, crate::keyboard::Button::new("Reload").small());
                ui_probe::value(ui, "agent-visualization-reload", &reload, path);
                if reload.clicked() { entry.content = Content::Empty; }
                let network = ui.add_enabled(self.network_allowed && !pending, egui::Checkbox::new(&mut entry.network, "Web resources"))
                    .on_hover_text("Allow external scripts, stylesheets and local web services. Off by default.");
                ui_probe::value(ui, "agent-visualization-network", &network, path);
                if network.changed() { entry.content = Content::Empty; }
            });
            let bounds = ui.available_rect_before_wrap();
            let grip = egui::Rect::from_min_max(egui::pos2(bounds.left(), bounds.bottom() - GRIP_HEIGHT), bounds.max);
            let content = egui::Rect::from_min_max(bounds.min, egui::pos2(bounds.right(), (grip.top() - 2.).max(bounds.top())));
            let mut body = ui.new_child(egui::UiBuilder::new().max_rect(content).id_salt("visualization-content"));
            body.set_clip_rect(body.clip_rect().intersect(content));
            {
                let ui = &mut body;
                if !self.enabled {
                    ui.label("Enable HTML previews in Extensions to view this visualization.");
                } else {
                    match &mut entry.content {
                        Content::Ready(view) => {
                            view.visible(self.active && ui.is_enabled());
                            view.resource_problems_ui(ui);
                            view.canvas(ui, ui.id().value(), false, true);
                            ready = view.ready();
                        }
                        Content::Error(error) => { ui.colored_label(palette.error, error.as_str()); }
                        _ => { ui.label("Loading visualization…"); }
                    }
                }
            }
            let resized = layout::resize::Handle {
                rect: grip,
                id: ui.id().with("visualization-height"),
                label: "Resize visualization height",
                edge: layout::resize::Edge::Bottom,
                size: entry.height,
                default: DEFAULT_HEIGHT,
                range: MIN_HEIGHT..=MAX_HEIGHT,
                enabled: self.active && ui.is_enabled(),
            }.show(ui, &mut entry.drag_start);
            ui_probe::value(ui, "agent-visualization-resize", &resized.response, path);
            if resized.response.is_pointer_button_down_on() || resized.response.dragged() {
                ui_probe::value(ui, "agent-visualization-resize-active", &resized.response, path);
            }
            if resized.response.changed() { entry.height = resized.size; }
        });
        ui_probe::value(ui, "agent-visualization", &frame.response, path);
        ui_probe::value(
            ui,
            "agent-visualization-height",
            &frame.response,
            &format!("{path}\n{}", entry.height),
        );
        if ready {
            ui_probe::value(ui, "agent-visualization-ready", &frame.response, path);
        }
        if matches!(entry.content, Content::Error(_)) {
            ui_probe::value(ui, "agent-visualization-error", &frame.response, path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updated_replies_retire_removed_references_but_history_keeps_existing_views() {
        let messages = [agent::protocol::Message {
            id: "reply".into(),
            role: Role::Assistant,
            title: "Assistant".into(),
            text: String::new(),
            tool_state: None,
        }]
        .into_iter()
        .collect();
        let mut state = State {
            enabled: true,
            active: true,
            ..Default::default()
        };
        state.begin("/project", &messages, true);
        state.message("reply");
        for (path, position) in [("old.html", 10), ("keep.html", 100)] {
            state.reserve(path, position);
            state
                .entries
                .get_mut(&("reply".into(), position, path.into()))
                .unwrap()
                .visible = state.frame;
        }
        state.finish_message();
        let requests = state.requests();
        let old = requests
            .iter()
            .find(|(_, path, _)| path == "old.html")
            .unwrap()
            .0;
        let keep = requests
            .iter()
            .find(|(_, path, _)| path == "keep.html")
            .unwrap()
            .0;
        state.begin("/project", &messages, true);
        state.message("reply");
        state.reserve("keep.html", 100);
        state.finish_message();
        assert!(!state.pending(old, "old.html"));
        state.complete(old, "old.html", Err("Late obsolete read".into()));
        assert_eq!(state.entries.len(), 1);
        assert!(state.pending(keep, "keep.html"));
        // Opening History does not render message bodies and must not retire them.
        state.begin("/project", &messages, true);
        state.requests();
        assert!(state.pending(keep, "keep.html"));
        state.begin("/project", &Default::default(), true);
        assert!(state.entries.is_empty());
    }

    #[test]
    fn clicking_reload_cannot_replace_an_in_flight_read() {
        let ctx = egui::Context::default();
        let mut state = State {
            enabled: true,
            active: true,
            frame: 1,
            ..Default::default()
        };
        state.message("reply");
        state.reserve("plot.html", 0);
        state
            .entries
            .get_mut(&("reply".into(), 0, "plot.html".into()))
            .unwrap()
            .visible = state.frame;
        let token = state.requests()[0].0;
        let frame = |state: &mut State, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640., 400.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        state.show(ui, "plot.html", 0, theme::Palette::default())
                    });
                },
            )
        };
        let output = frame(&mut state, vec![]);
        let target = layout::tests::text_bounds(&output, "Reload").center();
        frame(&mut state, vec![egui::Event::PointerMoved(target)]);
        for pressed in [true, false] {
            frame(
                &mut state,
                vec![egui::Event::PointerButton {
                    pos: target,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        assert!(state.pending(token, "plot.html"));
        assert!(state.requests().is_empty());
    }

    #[test]
    fn repeated_references_have_independent_views_and_request_ownership() {
        let mut state = State {
            enabled: true,
            active: true,
            frame: 1,
            ..Default::default()
        };
        state.message("reply");
        for position in [10, 100] {
            state.reserve("plot.html", position);
            state
                .entries
                .get_mut(&("reply".into(), position, "plot.html".into()))
                .unwrap()
                .visible = state.frame;
        }
        state.active = false;
        assert!(
            state.requests().is_empty(),
            "Suspended previews must not start host reads"
        );
        state.active = true;
        let requests = state.requests();
        assert_eq!(requests.len(), 2);
        assert_ne!(requests[0].0, requests[1].0);
        state.complete(
            requests[0].0,
            "plot.html",
            Err("First preview unavailable".into()),
        );
        assert!(!state.pending(requests[0].0, "plot.html"));
        assert!(state.pending(requests[1].0, "plot.html"));
    }

    #[test]
    fn paths_are_literal_host_paths_and_reads_remain_visible_bounded_and_generation_owned() {
        let mut state = State {
            enabled: true,
            active: true,
            root: "/remote/project".into(),
            frame: 1,
            ..Default::default()
        };
        assert_eq!(
            state.target(".visualizations/plot #1%.html").unwrap(),
            "/remote/project/.visualizations/plot #1%.html"
        );
        assert_eq!(
            state.target("/other/plot.html").unwrap(),
            "/other/plot.html"
        );
        for path in [
            "https://example.com/plot.html",
            "file:///tmp/plot.html",
            "//host/plot.html",
            "",
            "bad\0.html",
            "plot.png",
        ] {
            assert!(state.target(path).is_err(), "{path}");
        }
        state.message("first");
        for path in ["one.html", "two.html", "three.html", "offscreen.html"] {
            state.reserve(path, 0);
            if path != "offscreen.html" {
                state
                    .entries
                    .get_mut(&("first".into(), 0, path.into()))
                    .unwrap()
                    .visible = state.frame;
            }
        }
        let requests = state.requests();
        assert_eq!(requests.len(), IN_FLIGHT);
        assert!(requests.iter().all(|(_, path, _)| path != "offscreen.html"));
        assert!(state.requests().is_empty());
        let (old, path, _) = &requests[0];
        state.clear();
        state.message("replacement");
        state.reserve(path, 0);
        state
            .entries
            .get_mut(&("replacement".into(), 0, path.clone()))
            .unwrap()
            .visible = state.frame;
        let (new, _, _) = state.requests().pop().unwrap();
        assert!(new > *old);
        state.complete(*old, path, Err("stale result".into()));
        assert!(state.pending(new, path));
        state.complete(new, path, Err("Sandbox denied visualization read".into()));
        assert!(!state.pending(new, path));
        assert!(state.requests().is_empty());
    }
}
