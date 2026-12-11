//! Explicit discovery and reattachment of host-owned computation.
mod ending;
use super::*;
use crate::sessions as service;
use rode_runtime_core::service::{Info, Kind};
#[derive(Default)]
/// Cached host runtime list, one discovery request and independent confirmed termination work.
pub(in crate::app) struct State {
    items: Vec<Info>,
    pending: Option<mpsc::Receiver<Result<rode_session::Response, String>>>,
    last: Option<Instant>,
    error: String,
    confirm: Option<ending::Request>,
    endings: Option<ending::Queue>,
    attaching: Option<Info>,
    document: Option<(String, String)>,
    debugger: bool,
}
impl State {
    /// Report confirmed runtime mutations that must survive context reset and delay normal exit.
    pub(in crate::app) fn shutdown_pending(&self) -> bool {
        self.endings.as_ref().is_some_and(ending::Queue::busy)
    }
    /// Approved mutations retain their original host context across a project switch.
    pub(super) fn reset_context(&mut self) {
        *self = Self {
            endings: self.endings.take(),
            ..Self::default()
        };
    }
}
impl EditorApp {
    pub(in crate::app) fn model_discovery_due(&self) -> bool {
        self.project_services.pending.is_none()
            && self
                .project_services
                .last
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
    }
    pub(in crate::app) fn background_model_servers(&self) -> Vec<Info> {
        self.project_services
            .items
            .iter()
            .filter(|i| i.kind == Kind::Inference)
            .cloned()
            .collect()
    }
    /// Discover detached debuggers for the current policy, attaching directly only when unambiguous.
    pub(in crate::app) fn find_debugger_runtime(&mut self, ctx: &egui::Context) {
        self.project_services.debugger = true;
        self.refresh_background_runtimes(ctx);
    }
    /// Discover detached kernels for the notebook's captured path and selected execution mode.
    pub(in crate::app) fn find_notebook_runtime(
        &mut self,
        path: String,
        policy: String,
        ctx: &egui::Context,
    ) {
        self.project_services.document = Some((path, policy));
        self.refresh_background_runtimes(ctx);
    }
    /// Queue read-only metadata discovery without creating a notebook kernel or debugger.
    pub(in crate::app) fn refresh_background_runtimes(&mut self, ctx: &egui::Context) {
        if self.project_services.pending.is_some() {
            return;
        }
        let plan = self.session_plan();
        let remote = self.session_remote();
        let (tx, rx) = mpsc::channel();
        self.project_services.pending = Some(rx);
        self.project_services.last = Some(Instant::now());
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let request = rode_session::Request::Runtimes;
            let result = crate::runtime::request(&plan, remote.as_ref(), request)
                .map(|r| r.response)
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
            wake.request_repaint();
        });
    }
    /// Drain discovery and independent shutdown acknowledgements; only matching runtime
    /// identities attach, and failed termination cancels a waiting application exit.
    pub(super) fn poll_runtimes(&mut self, ctx: &egui::Context) {
        if let Some(endings) = &mut self.project_services.endings {
            let result = endings.poll();
            if !matches!(result, Ok(false)) {
                self.project_services.last = None;
            }
            if endings.busy() {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            if let Err(error) = result {
                self.abort_lifecycle(error, ctx);
            }
        }
        if let Some(result) = self
            .project_services
            .pending
            .as_ref()
            .and_then(|r| r.try_recv().ok())
        {
            self.project_services.pending = None;
            match result {
                Ok(rode_session::Response::Runtimes(items)) => {
                    self.project_services.items = items;
                    self.project_services.error.clear();
                    if std::mem::take(&mut self.project_services.debugger) {
                        let policy = service::fingerprint(&self.session_plan());
                        let found: Vec<_> = self
                            .project_services
                            .items
                            .iter()
                            .filter(|i| {
                                i.kind == Kind::Debugger && i.policy == policy && !i.attached
                            })
                            .cloned()
                            .collect();
                        if found.len() == 1 {
                            if let Err(error) =
                                self.attach_debugger_runtime(found.into_iter().next().unwrap(), ctx)
                            {
                                self.project_services.error = error.to_string();
                            }
                        } else {
                            self.set_dialog(Dialog::Sessions);
                            if found.is_empty() {
                                self.project_services.error =
                                    "No detached debugger matches this project policy".into();
                            }
                        }
                    }
                    if let Some((path, policy)) = self.project_services.document.take() {
                        let plan = self.session_plan();
                        let found: Vec<_> = self
                            .project_services
                            .items
                            .iter()
                            .filter(|i| {
                                i.kind == Kind::Notebook
                                    && i.document == path
                                    && i.root == plan.root
                                    && i.policy == policy
                                    && !i.attached
                            })
                            .cloned()
                            .collect();
                        if found.len() == 1 {
                            self.project_services.attaching = found.into_iter().next();
                        } else {
                            self.set_dialog(Dialog::Sessions);
                            if found.is_empty() {
                                self.project_services.error =
                                    "No detached kernel matches this notebook and execution mode"
                                        .into();
                            }
                        }
                    }
                }
                Ok(rode_session::Response::Ok) => {
                    self.project_services.last = None;
                }
                Err(error) | Ok(rode_session::Response::Error(error)) => {
                    self.project_services.error = error
                }
                _ => self.project_services.error = "Unexpected runtime discovery reply".into(),
            }
        }
        if self.dialog == Dialog::Sessions
            && self
                .project_services
                .last
                .is_none_or(|t| t.elapsed() > Duration::from_secs(3))
        {
            self.refresh_background_runtimes(ctx);
        }
        if let Some(info) = self.project_services.attaching.clone() {
            if let Some(index) = self.documents.iter().position(|doc| {
                doc.path.as_deref() == Some(info.document.as_str()) && doc.notebook().is_some()
            }) {
                self.project_services.attaching = None;
                match self.attach_notebook_runtime(index, info, ctx) {
                    Ok(()) => self.dialog = Dialog::None,
                    Err(error) => self.project_services.error = error.to_string(),
                }
            } else if !self.documents.is_opening(&info.document) {
                self.project_services.attaching = None;
                self.project_services.error =
                    "Notebook could not be opened; retained kernel state was left untouched".into();
            }
        }
    }
    /// Render cached retained runtimes and capture explicit attachment/confirmed-end requests.
    pub(in crate::app) fn runtimes_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.themes.active().palette;
        ui.label("Persistent runtimes retain variables, queued cells, outputs, debugger state and model servers on this host. Attach from the original project and execution policy. End stops the runtime and discards its retained state.");
        if ui
            .add_enabled(
                self.project_services.pending.is_none(),
                crate::keyboard::Button::new("Refresh runtimes"),
            )
            .clicked()
        {
            self.refresh_background_runtimes(ctx);
        }
        if !self.project_services.error.is_empty() {
            ui.colored_label(
                self.themes.active().palette.error,
                &self.project_services.error,
            );
        }
        if let Some(endings) = &self.project_services.endings
            && !endings.error.is_empty()
        {
            ui.colored_label(self.themes.active().palette.error, &endings.error);
        }
        if let Some(request) = &self.project_services.confirm {
            let info = request.info.clone();
            ui.colored_label(self.themes.active().palette.error,format!("End '{}' and discard its retained state? Its kernel, debuggee or model server will stop. Its Slurm allocation is released separately.",info.name));
            ui.horizontal(|ui| {
                if crate::keyboard::button(ui, "Cancel end").clicked() {
                    self.project_services.confirm = None;
                }
                if crate::keyboard::button(ui, "Confirm end runtime").clicked() {
                    let request = self.project_services.confirm.as_ref().unwrap().clone();
                    let wake = ctx.clone();
                    let endings = self
                        .project_services
                        .endings
                        .get_or_insert_with(|| ending::Queue::new(move || wake.request_repaint()));
                    // Keep the concrete confirmation available if the bounded
                    // queue cannot accept this approved mutation yet.
                    if let Err(error) = endings.push(request) {
                        endings.error = error.to_string();
                    } else {
                        self.project_services.confirm = None;
                    }
                }
            });
        }
        let plan = self.session_plan();
        let policy = service::fingerprint(&plan);
        for info in self.project_services.items.clone() {
            layout::card(ui, palette, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&info.name);
                    ui.small(if info.persistent { "PERSISTENT" } else { "UNTIL VIEW CLOSES" });
                    ui.label(&info.status);
                    let current = match info.kind {
                        Kind::Inference => self.owns_model_server(&info.id),
                        Kind::Notebook => self.documents.iter().any(|d| {
                            d.notebook().and_then(|v| v.native_id()) == Some(info.id.as_str())
                        }),
                        Kind::Debugger => self.debugger.client.as_ref().and_then(|c| c.native_id())
                            == Some(info.id.as_str()),
                    };
                    let compatible = if info.kind == Kind::Notebook {
                        execution::matching_plan(&plan, &info.root, &info.policy).is_some()
                    } else {
                        info.root == plan.root && info.policy == policy
                    };
                    let ending = self.project_services.endings.as_ref().is_some_and(|q| q.contains(&info.id));
                    if ui.add_enabled(
                        !ending && compatible && (!info.attached || current),
                        crate::keyboard::Button::new(if current { "Show" } else { "Attach runtime" }),
                    ).on_disabled_hover_text("Open the original project and policy; detach the controlling view in another window first").clicked() {
                        self.show_background_runtime(info.clone(), current, ctx);
                    }
                    if ui.add_enabled(compatible && !ending, crate::keyboard::Button::new(if ending { "Ending…" } else { "End runtime" })).clicked() {
                        self.project_services.confirm = Some(ending::Request { info: info.clone(), plan: plan.clone(), remote: self.session_remote() });
                    }
                });
                ui.small(format!("{} · {} · {}", info.mode, info.root, info.document));
            });
        }
    }
    fn show_background_runtime(&mut self, info: Info, current: bool, ctx: &egui::Context) {
        if info.kind == Kind::Inference {
            if !current && let Err(error) = self.attach_model_server(info, ctx) {
                self.project_services.error = error.to_string();
                return;
            }
            self.dialog = Dialog::None;
            self.reveal_panel(Panel::Models, ctx);
            return;
        }
        if info.kind == Kind::Notebook {
            self.open_file(info.document.clone(), ctx);
            if let Some(index) = self
                .documents
                .iter()
                .position(|d| d.path.as_deref() == Some(&info.document) && d.notebook().is_some())
            {
                if current {
                    self.focus_document(self.documents[index].id, ctx);
                } else if let Err(error) = self.attach_notebook_runtime(index, info, ctx) {
                    self.project_services.error = error.to_string();
                    return;
                }
                self.dialog = Dialog::None;
            } else {
                self.project_services.attaching = Some(info);
            }
        } else if current {
            self.dialog = Dialog::None;
            self.reveal_panel(Panel::Debug, ctx);
        } else {
            match self.attach_debugger_runtime(info, ctx) {
                Ok(()) => self.dialog = Dialog::None,
                Err(error) => self.project_services.error = error.to_string(),
            }
        }
    }
}
