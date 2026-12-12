//! Explicit desktop runtime setup. Rendering reads only cached worker state;
//! installation never starts a chat, changes credentials or widens project access.
use crate::{
    bundled::{Kind, install},
    ssh,
};
use eframe::egui;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

struct Probe {
    result: mpsc::Receiver<Result<bool, String>>,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
/// Explicit runtime setup and cached availability probe; cancelled workers remain
/// owned until temporary files and cross-window installation locks are released.
pub(super) struct Runtime {
    job: Option<install::Job>,
    retired: Vec<install::Job>,
    error: String,
    available: Option<bool>,
    checked: Option<Instant>,
    probe_error: String,
    probe: Option<Probe>,
}

impl Runtime {
    /// Retain cancelled workers until their temporary files and shared locks are released.
    pub fn reset(&mut self) {
        self.poll();
        if let Some(job) = self.job.take() {
            job.cancel();
            if matches!(job.state(), install::State::Working { .. }) {
                self.retired.push(job);
            }
        }
        self.error.clear();
        self.probe_error.clear();
        if let Some(probe) = self.probe.take() {
            probe.cancel.store(true, Ordering::Release);
        }
        self.available = None;
        self.checked = None;
    }

    /// Release retired setup jobs only after they leave their working state.
    pub fn poll(&mut self) {
        self.retired
            .retain(|job| matches!(job.state(), install::State::Working { .. }));
    }

    /// Include both current and cancelled-but-retiring installation jobs in the exit guard.
    pub fn pending(&self) -> bool {
        self.installing()
            || self
                .retired
                .iter()
                .any(|job| matches!(job.state(), install::State::Working { .. }))
    }

    /// Signal setup/probe cancellation without waiting on their worker threads.
    pub fn cancel_all(&self) {
        if let Some(probe) = &self.probe {
            probe.cancel.store(true, Ordering::Release);
        }
        for job in self.job.iter().chain(&self.retired) {
            job.cancel();
        }
    }

    /// Prevent starting a conversation/history browser before setup finishes.
    pub fn installing(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|job| matches!(job.state(), install::State::Working { .. }))
    }

    /// Keep setup progress/cancellation reachable after chat notices arrive.
    pub fn started(&self) -> bool {
        self.job.is_some() || !self.error.is_empty()
    }

    /// Cache host-specific discovery; hashing bundles and SSH stay off the UI thread.
    pub fn check(
        &mut self,
        ui: &egui::Ui,
        runtime: Kind,
        executable: &str,
        root: &std::path::Path,
        remote: Option<&ssh::Remote>,
    ) -> Option<bool> {
        if let Some(probe) = &self.probe {
            match probe.result.try_recv() {
                Ok(available) => {
                    self.available = Some(available.as_ref().copied().unwrap_or(false));
                    self.probe_error = available.err().unwrap_or_default();
                    self.checked = Some(Instant::now());
                    self.probe = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.available = Some(false);
                    self.checked = Some(Instant::now());
                    self.probe = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self
            .job
            .as_ref()
            .is_some_and(|job| matches!(job.state(), install::State::Finished(Ok(_))))
        {
            self.available = Some(true);
            self.checked = Some(Instant::now());
            self.job = None;
        }
        if self.probe.is_none()
            && !self.installing()
            && self
                .checked
                .is_none_or(|time| time.elapsed() >= Duration::from_secs(30))
        {
            let (tx, rx) = mpsc::channel();
            let cancel = Arc::new(AtomicBool::new(false));
            self.probe = Some(Probe {
                result: rx,
                cancel: cancel.clone(),
            });
            let remote = remote.cloned();
            let executable = executable.trim();
            let executable = if executable.contains('/')
                && !executable.starts_with("~/")
                && !std::path::Path::new(executable).is_absolute()
            {
                root.join(executable).to_string_lossy().into_owned()
            } else {
                executable.to_owned()
            };
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let available =
                    crate::bundled::available(runtime, &executable, remote.as_ref(), &cancel)
                        .map_err(|error| format!("{error:#}"));
                let _ = tx.send(available);
                ctx.request_repaint();
            });
        }
        ui.ctx().request_repaint_after(Duration::from_secs(30));
        self.available
    }

    /// Installation is dispatched after settings edits, so selecting auto cannot cancel it.
    pub fn start(&mut self, runtime: Kind, remote: Option<ssh::Remote>, ctx: &egui::Context) {
        let ctx = ctx.clone();
        match install::Job::start(runtime, remote, Arc::new(move || ctx.request_repaint())) {
            Ok(job) => {
                if let Some(probe) = self.probe.take() {
                    probe.cancel.store(true, Ordering::Release);
                }
                self.job = Some(job);
                self.error.clear();
                self.probe_error.clear();
                self.available = None;
                self.checked = None;
            }
            Err(error) => self.error = error.to_string(),
        }
    }

    /// Centred setup in the conversation area. The containing viewport supplies a
    /// finite height; wrapped text never feeds back into the scroll area's size.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        runtime: Kind,
        remote: Option<&ssh::Remote>,
        enabled: bool,
        available: Option<bool>,
        height: f32,
    ) -> bool {
        let state = self.job.as_ref().map(install::Job::state);
        let working = matches!(state, Some(install::State::Working { .. }));
        if available == Some(true) && !working {
            return false;
        }
        let mut install_requested = false;
        let width = ui.available_width().min(440.);
        let setup = ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(width, 0.), egui::Layout::top_down(egui::Align::Center), |ui| {
            ui.add_space(((height - 240.) / 2.).max(0.));
            ui.heading(if working { format!("Installing {}", runtime.name()) }
                else if available.is_none() && !self.started() { format!("Checking {}", runtime.name()) }
                else { format!("Set up {}", runtime.name()) });
            ui.add_space(8.);
            if available.is_none() && !working && !self.started() {
                ui.label("Looking for an executable on this project host…");
                return;
            }
            ui.add(egui::Label::new(if remote.is_some() {
                "Install for this SSH host. The download stays on this computer until RODE deploys it over your SSH connection."
            } else {
                "No usable executable was found. Install for your user, or choose an existing executable in Agent settings."
            }).wrap());
            ui.add_space(12.);
            let label = format!("Install {}", runtime.name());
            let install = ui.add_enabled(enabled && !working && self.retired.len() < 4,
                crate::keyboard::Button::new(&label).min_size(egui::vec2(180., 36.)))
                .on_hover_text(format!("Install pinned {} {} and use automatic discovery. No root or npm required.\nLocation: {}",
                    runtime.name(), install::version(runtime), install::directory(runtime).map(|p| p.display().to_string()).unwrap_or_else(|| "Set HOME or XDG_DATA_HOME".into())))
                .on_disabled_hover_text("Wait for the current turn or reconnect the project. Explicit runtime bundle overrides must be removed before installing.");
            super::super::ui_probe::button(ui, &label, &install);
            install_requested = install.clicked();
            if working {
                let cancelling = self.job.as_ref().is_some_and(install::Job::cancelling);
                let cancel = ui.add_enabled(!cancelling, crate::keyboard::Button::new(if cancelling {"Cancelling…"} else {"Cancel"}));
                super::super::ui_probe::button(ui, &format!("Cancel {} installation", runtime.name()), &cancel);
                if cancel.clicked() && let Some(job) = &self.job { job.cancel(); }
            } else {
                ui.add_space(6.);
                ui.add(egui::Label::new(egui::RichText::new("Downloads only when clicked. Open Agent settings to sign in after installation.").weak()).wrap());
            }
            ui.add_space(8.);
            match state {
                Some(install::State::Working { label, done, total }) => {
                    if total > 0 {
                        ui.add(egui::ProgressBar::new(done as f32 / total as f32).text(format!(
                            "{label} {:.1} / {:.1} MiB", done as f64 / 1_048_576., total as f64 / 1_048_576.)));
                    } else { ui.add(egui::Label::new(label).wrap()); }
                }
                Some(install::State::Finished(Err(error))) => { ui.add(egui::Label::new(error).wrap().selectable(true)); }
                Some(install::State::Finished(Ok(installed))) => {
                    ui.label(format!("{} ready · {}", runtime.name(), installed.architecture)).on_hover_text(installed.directory.display().to_string());
                }
                _ => {}
            }
            for error in [&self.error, &self.probe_error] {
                if !error.is_empty() { ui.add(egui::Label::new(error).wrap().selectable(true)); }
            }
            });
        });
        super::super::ui_probe::button(ui, "agent-runtime-setup", &setup.response);
        super::super::ui_probe::region(ui, "agent-runtime-viewport", &setup.response, || {
            Some(ui.clip_rect())
        });
        install_requested
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_is_hidden_when_codex_is_available() {
        for available in [false, true] {
            let ctx = egui::Context::default();
            let mut runtime = Runtime::default();
            let mut height = 0.;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    height = ui
                        .scope(|ui| runtime.ui(ui, Kind::Codex, None, true, Some(available), 400.))
                        .response
                        .rect
                        .height();
                });
            });
            assert_eq!(height > 0., !available);
        }
    }

    #[test]
    fn reset_discards_previous_host_probe_results() {
        let mut runtime = Runtime::default();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        runtime.probe = Some(Probe {
            result: rx,
            cancel: cancel.clone(),
        });
        runtime.available = Some(true);
        tx.send(Ok(true)).unwrap();
        runtime.reset();
        assert!(cancel.load(Ordering::Acquire));
        assert!(runtime.probe.is_none());
        assert!(runtime.available.is_none());
    }
}
