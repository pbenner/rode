//! Browser-backed HTML previews. Chromium runs outside the GUI, uses private
//! pipes and an incognito context, and receives project assets through a captured
//! reader. No browser debugging port or filesystem URL is exposed.
use anyhow::{Context, Result, bail, ensure};
use eframe::egui;
use rode_runtime_core::process::ProcessGroup;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
mod browser;
mod cursor;
mod math;
mod site;
pub(crate) use site::Site;
#[cfg(test)]
mod tests;

/// HTML documents remain editable UTF-8 source buffers.
pub fn is_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "html" | "htm" | "xhtml"))
}
/// A project-host read callback, captured before starting the renderer.
pub(crate) type ReadAsset = Arc<dyn Fn(&str) -> Result<Vec<u8>> + Send + Sync>;
#[derive(Default)]
pub(crate) struct State {
    pub frame: Option<crate::images::Decoded>,
    pub error: Option<String>,
    pub loaded: bool,
    pub cursor: egui::CursorIcon,
    /// Latest hover position is an observation, independent of queued input.
    pub hover: Option<egui::Pos2>,
    pub location: String,
    pub selection: Option<String>,
    pub external: Option<String>,
    pub blocked: usize,
    pub problems: std::collections::VecDeque<String>,
}
impl State {
    fn problem(&mut self, message: String) {
        if self.problems.back() == Some(&message) {
            return;
        }
        if self.problems.len() == 8 {
            self.problems.pop_front();
        }
        self.problems.push_back(message);
    }
}
/// The tab owns cancellation; its worker alone owns and reaps Chromium.
pub(crate) struct Renderer {
    state: Arc<Mutex<State>>,
    input: mpsc::SyncSender<(String, Value)>,
    group: Arc<ProcessGroup>,
    active: Arc<AtomicBool>,
}
impl Drop for Renderer {
    fn drop(&mut self) {
        self.group.stop();
    }
}
impl Renderer {
    pub fn start(
        site: Site,
        read: ReadAsset,
        scripts: bool,
        network: bool,
        budget: Arc<crate::images::Budget>,
        ctx: egui::Context,
    ) -> Self {
        let (input, rx) = mpsc::sync_channel(128);
        let state = Arc::new(Mutex::new(State::default()));
        let group = Arc::new(ProcessGroup::default());
        let active = Arc::new(AtomicBool::new(true));
        let shared = state.clone();
        let process = group.clone();
        let visible = active.clone();
        std::thread::spawn(move || {
            if let Err(error) = browser::run(
                site, read, scripts, network, budget, &ctx, &shared, &process, &visible, rx,
            ) {
                shared.lock().unwrap_or_else(|e| e.into_inner()).error = Some(format!("{error:#}"));
                ctx.request_repaint();
            }
            process.finish();
        });
        Self {
            state,
            input,
            group,
            active,
        }
    }
    pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn hover(&self, point: Option<egui::Pos2>) {
        self.state().hover = point;
    }
    pub fn send(&self, method: &str, params: Value) -> bool {
        self.input.try_send((method.into(), params)).is_ok()
    }
    pub fn visible(&self, visible: bool) {
        if self.active.load(Ordering::Acquire) != visible
            && self.send("rode.visibility", json!({"visible":visible}))
        {
            self.active.store(visible, Ordering::Release);
        }
    }
}
fn executable() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("RODE_HTML_BROWSER") {
        ensure!(!path.is_empty(), "RODE_HTML_BROWSER is empty");
        return Ok(path.into());
    }
    for name in [
        "chromium",
        "chromium-browser",
        "google-chrome",
        "google-chrome-stable",
        "chrome-headless-shell",
    ] {
        if let Some(path) = std::env::var_os("PATH").and_then(|paths| find_executable(&paths, name))
        {
            return Ok(path);
        }
    }
    bail!(
        "HTML preview needs Chromium or Google Chrome. Install one, or set RODE_HTML_BROWSER to its executable. The HTML source remains editable."
    )
}

fn find_executable(paths: &std::ffi::OsStr, name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(paths)
        .map(|p| p.join(name))
        .find(|path| {
            path.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}
