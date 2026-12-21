//! Read-only host inventory. Dropping this cache retires in-flight discovery when
//! the project/connection changes; listing never creates or attaches to services.
use super::*;
use crate::sessions::{self as service, Operation};
use std::sync::mpsc::{self, TryRecvError};

#[cfg(test)]
mod tests;

const REFRESH_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Chat,
    Terminal,
    Slurm,
    Notebook,
    Debugger,
    Model,
}
impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Chat => "Chat",
            Self::Terminal => "Terminal",
            Self::Slurm => "Slurm",
            Self::Notebook => "Notebook",
            Self::Debugger => "Debugger",
            Self::Model => "Model server",
        }
    }
}

struct Entry {
    id: String,
    kind: Kind,
    name: String,
    root: String,
    status: String,
    views: usize,
    created: u64,
}

/// Keep an entire cell's footprint while aligning its text within the column.
/// add_sized centers short labels, even inside a left-aligned parent column.
fn row_label(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    text: RichText,
    align: egui::Align,
) -> egui::Response {
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::top_down(align).with_main_align(egui::Align::Center),
        |ui| {
            ui.set_min_size(size);
            ui.add(egui::Label::new(text).truncate())
        },
    )
    .inner
}

impl Entry {
    fn show(&self, ui: &mut egui::Ui, palette: theme::Palette) {
        ui.push_id((&self.id, self.kind), |ui| {
            let row = theme::card_frame(palette)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    let gap = ui.spacing().item_spacing.x;
                    let kind_width = 80_f32.min(ui.available_width() * 0.22);
                    let remaining = (ui.available_width() - kind_width - 2. * gap).max(0.);
                    let status_width = (remaining * 0.28).clamp(72., 160.).min(remaining * 0.45);
                    let name_width = remaining - status_width;
                    let line_height = ui
                        .text_style_height(&egui::TextStyle::Body)
                        .max(ui.fonts_mut(|fonts| palette.tag("").font_height(fonts, ui.style())));
                    ui.spacing_mut().item_spacing.y = 2.;
                    ui.horizontal_top(|ui| {
                        let kind = row_label(
                            ui,
                            egui::vec2(kind_width, line_height),
                            palette.tag(self.kind.label()),
                            egui::Align::Min,
                        )
                        .on_hover_text(self.kind.label());
                        ui_probe::button(ui, &format!("welcome-service-kind:{}", self.id), &kind);
                        ui.allocate_ui_with_layout(
                            egui::vec2(name_width, 0.),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(name_width);
                                let name = row_label(
                                    ui,
                                    egui::vec2(name_width, line_height),
                                    RichText::new(&self.name).strong(),
                                    egui::Align::Min,
                                )
                                .on_hover_text(&self.name);
                                ui_probe::button(
                                    ui,
                                    &format!("welcome-service:{}", self.id),
                                    &name,
                                );
                                let project = row_label(
                                    ui,
                                    egui::vec2(name_width, line_height),
                                    palette.tag(&self.root),
                                    egui::Align::Min,
                                )
                                .on_hover_text(&self.root);
                                ui_probe::button(
                                    ui,
                                    &format!("welcome-service-project:{}", self.id),
                                    &project,
                                );
                            },
                        );
                        ui.allocate_ui_with_layout(
                            egui::vec2(status_width, 0.),
                            egui::Layout::top_down(egui::Align::Max),
                            |ui| {
                                ui.set_width(status_width);
                                let status = row_label(
                                    ui,
                                    egui::vec2(status_width, line_height),
                                    palette.tag(&self.status),
                                    egui::Align::Max,
                                )
                                .on_hover_text(&self.status);
                                ui_probe::button(
                                    ui,
                                    &format!("welcome-service-status:{}", self.id),
                                    &status,
                                );
                                let views = if self.views == 0 {
                                    "No attached views".into()
                                } else {
                                    format!("{} attached", self.views)
                                };
                                row_label(
                                    ui,
                                    egui::vec2(status_width, line_height),
                                    palette.tag(&views),
                                    egui::Align::Max,
                                )
                                .on_hover_text(&views);
                            },
                        );
                    });
                });
            ui_probe::button(
                ui,
                &format!("welcome-service-row:{}", self.id),
                &row.response,
            );
        });
    }
}

#[derive(Default)]
struct Snapshot {
    entries: Vec<Entry>,
    errors: Vec<String>,
}
impl Snapshot {
    fn add(&mut self, operation: &Operation, result: anyhow::Result<service::Reply>) {
        let response = match result {
            Ok(reply) => reply.response,
            Err(error) => {
                self.errors
                    .push(format!("{}: {error:#}", category(operation)));
                return;
            }
        };
        use rode_session::Response;
        match (operation, response) {
            (Operation::List, Response::Sessions(items)) => {
                for info in items.into_iter().filter(|info| info.alive) {
                    let owner = slurm_view::is_owner(&info);
                    self.entries.push(Entry {
                        id: info.id,
                        kind: if owner { Kind::Slurm } else { Kind::Terminal },
                        name: info.name,
                        root: info.root,
                        // A live salloc owner can still be queued. Do not claim
                        // that the scheduler has granted its resources yet.
                        status: if owner {
                            "Managed allocation"
                        } else {
                            "Running"
                        }
                        .into(),
                        views: info.clients,
                        created: info.created,
                    });
                }
            }
            (Operation::Agents { .. }, Response::Agents(items)) => {
                for info in items
                    .into_iter()
                    .filter(|info| info.alive && !info.history_browser)
                {
                    self.entries.push(Entry {
                        id: info.id,
                        kind: Kind::Chat,
                        name: info.name,
                        root: info.root,
                        status: status(info.status, info.busy),
                        views: usize::from(info.attached),
                        created: info.created,
                    });
                }
            }
            (Operation::Runtimes { .. }, Response::Runtimes(items)) => {
                for info in items.into_iter().filter(|info| info.alive) {
                    self.entries.push(Entry {
                        id: info.id,
                        kind: match info.kind {
                            rode_runtime_core::service::Kind::Notebook => Kind::Notebook,
                            rode_runtime_core::service::Kind::Debugger => Kind::Debugger,
                            rode_runtime_core::service::Kind::Inference => Kind::Model,
                        },
                        name: info.name,
                        root: info.root,
                        status: status(info.status, info.busy),
                        views: usize::from(info.attached),
                        created: info.created,
                    });
                }
            }
            (_, Response::Error(error)) => self
                .errors
                .push(format!("{}: {error}", category(operation))),
            _ => self.errors.push(format!(
                "{}: Unexpected discovery response",
                category(operation)
            )),
        }
    }
    fn sort(&mut self) {
        self.entries.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| b.created.cmp(&a.created))
                .then_with(|| a.id.cmp(&b.id))
        });
    }
}

fn status(value: String, busy: bool) -> String {
    if value.trim().is_empty() {
        if busy { "Working" } else { "Ready" }.into()
    } else {
        value
    }
}
fn category(operation: &Operation) -> &'static str {
    match operation {
        Operation::List => "Terminals and Slurm",
        Operation::Agents { .. } => "Chats",
        _ => "Kernels, debuggers and model servers",
    }
}

#[derive(Default)]
pub(in crate::app) struct State {
    snapshot: Option<Snapshot>,
    pending: Option<mpsc::Receiver<(Instant, Snapshot)>>,
    last: Option<Instant>,
}
impl State {
    fn poll(&mut self) {
        let Some(pending) = &self.pending else { return };
        match pending.try_recv() {
            Ok((checked_at, snapshot)) => {
                self.snapshot = Some(snapshot);
                self.pending = None;
                // A completion can wait here while Welcome is hidden. Retain
                // its capture time so returning to the page refreshes old data.
                self.last = Some(checked_at);
            }
            Err(TryRecvError::Disconnected) => {
                self.snapshot = Some(Snapshot {
                    errors: vec![
                        "Service discovery stopped before completing. Refresh to retry.".into(),
                    ],
                    ..Default::default()
                });
                self.pending = None;
                self.last = Some(Instant::now());
            }
            Err(TryRecvError::Empty) => {}
        }
    }
    fn due(&self, now: Instant) -> bool {
        self.pending.is_none()
            && self
                .last
                .is_none_or(|last| now.saturating_duration_since(last) >= REFRESH_INTERVAL)
    }
    fn refresh(&mut self, plan: sandbox::Plan, remote: Option<Remote>, ctx: &egui::Context) {
        if self.pending.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.last = Some(Instant::now());
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let mut snapshot = Snapshot::default();
            for operation in [
                Operation::List,
                Operation::Agents {
                    mise: false,
                    request: Box::new(rode_session::Request::Agents),
                },
                Operation::Runtimes {
                    mise: false,
                    request: Box::new(rode_session::Request::Runtimes),
                },
            ] {
                snapshot.add(
                    &operation,
                    service::on_host(&plan, remote.as_ref(), operation.clone()),
                );
            }
            snapshot.sort();
            let _ = tx.send((Instant::now(), snapshot));
            wake.request_repaint();
        });
    }
}

impl EditorApp {
    pub(super) fn welcome_services_ui(&mut self, ui: &mut egui::Ui, height: f32) -> egui::Rect {
        let ctx = ui.ctx().clone();
        self.welcome_services.poll();
        if self.welcome_services.due(Instant::now()) {
            self.welcome_services
                .refresh(self.session_plan(), self.session_remote(), &ctx);
        }
        // Poll only while a Welcome surface is visible. Completion wakes the UI;
        // hidden landing pages schedule no additional discovery work.
        ctx.request_repaint_after(REFRESH_INTERVAL);
        let host = self
            .session_remote()
            .map(|remote| format!("SSH · {}", remote.profile.endpoint()))
            .unwrap_or_else(|| "This computer".into());
        let palette = self.themes.active().palette;
        let width = ui.available_width().min(776.);
        let managers = [
            ("Manage chats", Kind::Chat),
            ("Manage terminals", Kind::Terminal),
            ("Slurm", Kind::Slurm),
        ];
        let mut refresh = false;
        let mut action = None;
        let panel = ui.allocate_ui_with_layout(
            egui::vec2(width, height.max(0.)),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(width);
                let top = ui.cursor().top();
                ui.horizontal_top(|ui| {
                    let refresh_width = layout::button_width(ui, "Refresh");
                    let heading_width =
                        (width - refresh_width - ui.spacing().item_spacing.x).max(0.);
                    ui.allocate_ui_with_layout(
                        egui::vec2(heading_width, 0.),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(heading_width);
                            ui.horizontal_wrapped(|ui| {
                                let title = ui.strong("Running services");
                                ui_probe::button(ui, "welcome-services-heading", &title);
                                if let Some(snapshot) = &self.welcome_services.snapshot {
                                    let summary = if snapshot.errors.is_empty() {
                                        "running"
                                    } else {
                                        "found · discovery incomplete"
                                    };
                                    let count = ui.label(
                                        palette
                                            .tag(format!("{} {summary}", snapshot.entries.len())),
                                    );
                                    ui_probe::button(ui, "welcome-services-ready", &count);
                                    ui_probe::button(
                                        ui,
                                        &format!(
                                            "welcome-services-count:{}",
                                            snapshot.entries.len()
                                        ),
                                        &count,
                                    );
                                }
                            });
                            ui.add(egui::Label::new(palette.tag(&host)).truncate())
                                .on_hover_text(&host);
                        },
                    );
                    let button = ui.add_enabled(
                        self.welcome_services.pending.is_none(),
                        crate::keyboard::Button::new("Refresh")
                            .min_size(egui::vec2(refresh_width, theme::control_height(ui))),
                    );
                    ui_probe::button(ui, "welcome-services-refresh", &button);
                    refresh = button.clicked();
                });
                ui.label(palette.tag("Across all projects, including queued Slurm allocations."));
                if let Some(snapshot) = &self.welcome_services.snapshot {
                    // Reserve the actual toolbar rows before sizing the list,
                    // including when larger interface fonts wrap the buttons.
                    let mut rows = 1;
                    let mut row_width = 0.;
                    for (label, _) in managers {
                        let button_width = layout::button_width(ui, label);
                        let gap = if row_width > 0. {
                            ui.spacing().item_spacing.x
                        } else {
                            0.
                        };
                        if row_width > 0. && row_width + gap + button_width > width {
                            rows += 1;
                            row_width = button_width;
                        } else {
                            row_width += gap + button_width;
                        }
                    }
                    let toolbar_height =
                        rows as f32 * (theme::control_height(ui) + ui.spacing().item_spacing.y);
                    let header_height = ui.cursor().top() - top;
                    let list_height = (height - header_height - toolbar_height).clamp(96., 480.);
                    let list = egui::ScrollArea::vertical()
                        .id_salt("welcome-services-list")
                        .max_height(list_height)
                        .min_scrolled_height(0.)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.;
                            if snapshot.entries.is_empty() && snapshot.errors.is_empty() {
                                theme::card_frame(palette).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.strong("No running services");
                                    ui.label(palette.tag(
                                        "Live chats, terminals and allocations will appear here.",
                                    ));
                                });
                            }
                            for entry in &snapshot.entries {
                                entry.show(ui, palette);
                            }
                            for error in &snapshot.errors {
                                ui.colored_label(palette.error, error);
                            }
                        });
                    // Auto-shrink reduces the occupied height, but inner_rect
                    // still reports the maximum viewport for an empty list.
                    let visible = egui::Rect::from_min_size(
                        list.inner_rect.min,
                        egui::vec2(
                            list.inner_rect.width(),
                            list.inner_rect.height().min(list.content_size.y),
                        ),
                    );
                    let region = ui.interact(
                        visible,
                        ui.id().with("service-list-region"),
                        egui::Sense::hover(),
                    );
                    ui_probe::button(ui, "welcome-services-list", &region);
                } else {
                    ui.label(palette.tag("Checking running services…"));
                }
                ui.horizontal_wrapped(|ui| {
                    for (label, kind) in managers {
                        let button = ui.add_enabled(
                            kind != Kind::Chat || self.feature(crate::extensions::Feature::Agents),
                            crate::keyboard::Button::new(label),
                        );
                        ui_probe::button(
                            ui,
                            &format!("welcome-services-{}", kind.label().to_lowercase()),
                            &button,
                        );
                        if button.clicked() {
                            action = Some(kind);
                        }
                    }
                });
            },
        );
        if refresh {
            self.welcome_services
                .refresh(self.session_plan(), self.session_remote(), &ctx);
        }
        match action {
            Some(Kind::Chat) => self.open_background_agents(&ctx),
            Some(Kind::Slurm) => self.reveal_panel(Panel::Slurm, &ctx),
            Some(_) => self.open_sessions(&ctx),
            None => {}
        }
        ui_probe::button(ui, "welcome-services-panel", &panel.response);
        panel.response.rect
    }
}
