//! Transient directory subscriptions. Notifications invalidate listings, never editor buffers.
use super::*;
use crate::process;
use rode_host_core::directory_watch::{self, Directory, Event, Subscription};
use std::collections::BTreeSet;

const FALLBACK_INTERVAL: Duration = Duration::from_secs(3);

/// A project owns one supervised watcher, including while its stop is being acknowledged.
pub(super) struct State {
    session: Option<process::Session>,
    stopping: bool,
    failed: bool,
    dirty: bool,
    id: u64,
    directories: Vec<Directory>,
    outgoing: Option<serde_json::Value>,
    changed: BTreeSet<String>,
    ready: bool,
    fallback_at: Instant,
}
impl Default for State {
    fn default() -> Self {
        Self {
            session: None,
            stopping: false,
            failed: false,
            dirty: true,
            id: 0,
            directories: Vec::new(),
            outgoing: None,
            changed: BTreeSet::new(),
            ready: false,
            fallback_at: Instant::now() + FALLBACK_INTERVAL,
        }
    }
}
impl State {
    pub(super) fn invalidate(&mut self) {
        self.dirty = true;
    }
    pub(super) fn ready(&self) -> bool {
        self.ready
    }

    fn stop(&mut self) {
        if let Some(session) = &self.session {
            session.stop();
            self.stopping = true;
        }
        self.ready = false;
        self.dirty = true;
        self.directories.clear();
        self.outgoing = None;
        self.changed.clear();
    }
    fn fail(&mut self, message: &str) {
        if !self.failed {
            eprintln!("Explorer directory notifications unavailable: {message}");
        }
        self.failed = true;
        if let Some(session) = &self.session {
            session.stop();
        }
        self.ready = false;
    }
    fn replace(&mut self, directories: Vec<Directory>) {
        self.dirty = false;
        if self.directories == directories {
            return;
        }
        self.id = self
            .id
            .checked_add(1)
            .expect("Directory subscription identity exhausted");
        self.ready = false;
        self.directories = directories;
        self.changed
            .retain(|path| self.directories.iter().any(|dir| &dir.path == path));
        self.outgoing = Some(
            serde_json::to_value(Subscription {
                id: self.id,
                directories: self.directories.clone(),
            })
            .expect("Directory subscription serializes"),
        );
    }
    fn event(&mut self, event: Event) {
        if self.stopping {
            return;
        }
        match event {
            Event::Ready { id, .. } if id == self.id => self.ready = true,
            Event::Changed { id, paths } if id == self.id => {
                self.changed.extend(
                    paths
                        .into_iter()
                        .filter(|path| self.directories.iter().any(|dir| &dir.path == path)),
                );
            }
            _ => {}
        }
    }
    fn poll(&mut self) {
        while let Some(event) = self.session.as_ref().and_then(process::Session::poll) {
            match event {
                process::Event::Message(value) => match serde_json::from_value(value) {
                    Ok(event) => self.event(event),
                    Err(error) => self.fail(&error.to_string()),
                },
                process::Event::Error(error) if !self.stopping => self.fail(&error),
                process::Event::Exited(code) if !self.stopping => {
                    self.fail(&format!("watcher exited ({code:?})"))
                }
                _ => {}
            }
        }
        if self
            .session
            .as_ref()
            .is_some_and(process::Session::is_finished)
        {
            self.session = None;
            self.stopping = false;
        }
    }
    fn send(&mut self, ctx: &egui::Context) {
        if !self.failed
            && let (Some(session), Some(message)) = (&self.session, &self.outgoing)
        {
            match session.writer().try_send(message) {
                Ok(true) => self.outgoing = None,
                Ok(false) => ctx.request_repaint_after(Duration::from_millis(50)),
                Err(error) => self.fail(&error.to_string()),
            }
        }
    }
}

impl model::State {
    /// Watch only cached directories reachable through visible expanded ancestors.
    /// A collapsed subtree may retain its expansion preference without retaining watches.
    fn watched(&self, root: &str, hidden: bool) -> Vec<Directory> {
        let mut pending = vec![(root, 0)];
        let mut visited = HashSet::new();
        let mut directories = Vec::new();
        while let Some((path, depth)) = pending.pop() {
            if depth > 24 || !visited.insert(path) {
                continue;
            }
            let Some(entries) = self.directories.get(path) else {
                continue;
            };
            directories.push(Directory {
                path: path.into(),
                revision: directory_watch::revision(entries),
            });
            if directories.len() == directory_watch::MAX_DIRECTORIES {
                break;
            }
            pending.extend(
                entries
                    .iter()
                    .rev()
                    .filter(|entry| {
                        entry.dir
                            && (hidden || !entry.name.starts_with('.'))
                            && self.expanded.contains(&entry.path)
                    })
                    .map(|entry| (entry.path.as_str(), depth + 1)),
            );
        }
        directories.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        directories
    }
}

impl EditorApp {
    /// One policy-scoped process follows expanded folders on the selected host.
    /// Stop before a transition drains mount work; a long-lived watcher must not
    /// hold its own project/vault close hostage.
    pub(in crate::app) fn explorer_tick(&mut self, ctx: &egui::Context) {
        let enabled = self.project_ready()
            && !self.workspace.preparing()
            && self.pending.as_ref().is_none()
            && !self.exit.waiting()
            && !self.exit.closing()
            && self.any_explorer_visible();
        if !enabled {
            self.explorer_state.watch.stop();
            self.explorer_state.watch.poll();
            return;
        }
        self.explorer_state.watch.poll();
        if self.explorer_state.watch.stopping {
            return;
        }
        if self.explorer_state.watch.dirty {
            let directories = self.explorer_state.watched(&self.root(), self.show_hidden);
            self.explorer_state.watch.replace(directories);
        }
        if self.explorer_state.watch.session.is_none()
            && !self.explorer_state.watch.failed
            && !self.explorer_state.watch.directories.is_empty()
        {
            let work = self.capture_work(execution::Scope::Project, ctx);
            let mut plan = work
                .target
                .plan()
                .expect("Ready workspace has a plan")
                .clone();
            // Directory notifications do not depend on shell or project environments.
            plan.environment.mise = false;
            let launch = process::Launch {
                argv: vec![directory_watch::MARKER.into()],
                plan,
                remote: work.target.remote().cloned(),
                python: String::new(),
                python_program: false,
                line_limit: directory_watch::LINE_LIMIT,
                native_debug: false,
            };
            let context = ctx.clone();
            match process::Session::start_guarded(
                launch,
                work,
                Arc::new(move || context.request_repaint()),
            ) {
                Ok(session) => self.explorer_state.watch.session = Some(session),
                Err(error) => self.explorer_state.watch.fail(&format!("{error:#}")),
            }
        }
        self.explorer_state.watch.send(ctx);
        let watch = &mut self.explorer_state.watch;
        if watch.failed {
            if Instant::now() >= watch.fallback_at {
                watch.changed.extend(
                    watch
                        .directories
                        .iter()
                        .map(|directory| directory.path.clone()),
                );
                watch.fallback_at = Instant::now() + FALLBACK_INTERVAL;
            }
            ctx.request_repaint_after(watch.fallback_at.saturating_duration_since(Instant::now()));
        }
        if !self.explorer_state.busy {
            let paths = std::mem::take(&mut self.explorer_state.watch.changed);
            for path in paths {
                if self.explorer_state.loading.contains(&path) {
                    self.explorer_state.watch.changed.insert(path);
                } else {
                    self.list(path, ctx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
