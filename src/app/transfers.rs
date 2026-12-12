//! Two independent directory browsers and one serialized transfer queue. Browsing
//! never changes workspace selection. Every job captures host, policy and vault
//! work ownership; late listing/results cannot populate a different connection.
use super::*;
mod browser;
mod clipboard;
mod drag;
mod operations;
mod queue;
mod sharing;
pub(super) use sharing::Sharing;
#[cfg(test)]
mod tests;
mod ui;
use crate::transfers::{
    Endpoint,
    copy::{self, Action as ConflictAction, Decision, Job, Progress},
};
use rode_host_protocol::transfer::Request as TransferRequest;
use std::sync::atomic::AtomicUsize;
use std::{collections::VecDeque, sync::Mutex};

/// Pane position is independent of the endpoint currently displayed there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Side {
    Left,
    Right,
}
impl Side {
    const ALL: [Self; 2] = [Self::Left, Self::Right];
    fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
    fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Right => 1,
        }
    }
}
impl std::fmt::Display for Side {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Keep existing native widget/probe identities independent of this model change.
        self.index().fmt(formatter)
    }
}

/// Only a Side can select per-pane state.
#[derive(Default)]
struct Sides<T>([T; 2]);
impl<T> Sides<T> {
    fn iter(&self) -> impl Iterator<Item = &T> {
        self.0.iter()
    }
    fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.0.iter_mut()
    }
}
impl<T> std::ops::Index<Side> for Sides<T> {
    type Output = T;
    fn index(&self, side: Side) -> &T {
        &self.0[side.index()]
    }
}
impl<T> std::ops::IndexMut<Side> for Sides<T> {
    fn index_mut(&mut self, side: Side) -> &mut T {
        &mut self.0[side.index()]
    }
}

struct Pending(Arc<AtomicUsize>);
struct Listing(Arc<AtomicBool>);
impl Drop for Listing {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
impl Pending {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(count.clone())
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Default)]
struct Pane {
    location: Location,
    browser: file_browser::State,
    query: String,
    selected: HashSet<String>,
    list: navigation::List,
    /// Presentation stays with this pane across browsing and connection changes.
    view: file_browser::View,
    hidden: bool,
    reveal: Option<String>,
    new_folder: String,
    creating: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Location {
    #[default]
    Local,
    Ssh,
}
impl Location {
    fn other(self) -> Self {
        match self {
            Self::Local => Self::Ssh,
            Self::Ssh => Self::Local,
        }
    }
}
impl Pane {
    fn ready(&self) -> bool {
        !self.browser.loading
            && self.browser.error.is_none()
            && !self.browser.directory.is_empty()
            && self.browser.directory == self.browser.location
    }
}
/// Captured source authority plus a destination validated against its current listing.
struct Intent {
    from: Endpoint,
    target: Side,
    paths: Vec<String>,
    directory: String,
    mode: copy::Mode,
}

struct Task {
    job: Job,
    label: String,
    _work: vaults::Work,
}
struct Running {
    id: u64,
    generation: u64,
    job: Job,
    label: String,
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<Progress>>,
}
enum Event {
    Listed {
        generation: u64,
        side: Side,
        token: u64,
        path: String,
        result: Result<Box<files::Response>, String>,
    },
    Finished {
        id: u64,
        result: Result<(), String>,
    },
    Mutated {
        id: u64,
        completed: Vec<operations::Completed>,
    },
}
struct Finished {
    job: Job,
    label: String,
    result: String,
    failed: bool,
}
/// Transient browser/queue state. Only explicit user actions launch workers.
pub(super) struct State {
    panes: Sides<Pane>,
    generation: u64,
    next: u64,
    send: mpsc::Sender<Event>,
    receive: mpsc::Receiver<Event>,
    listings: Sides<Arc<AtomicBool>>,
    listing_active: Sides<Arc<AtomicBool>>,
    queue: VecDeque<Task>,
    running: Option<Running>,
    history: VecDeque<Finished>,
    protected: Arc<Mutex<copy::Protection>>,
    error: Option<String>,
    rename: String,
    remaining: bool,
    pending: Arc<AtomicUsize>,
    refresh: Option<String>,
    file_form: Option<operations::Form>,
    file_operation: Option<operations::Running>,
    clipboard: Option<clipboard::Files>,
}
impl Default for State {
    fn default() -> Self {
        let (send, receive) = mpsc::channel();
        Self {
            panes: Sides([
                Pane::default(),
                Pane {
                    location: Location::Ssh,
                    ..Default::default()
                },
            ]),
            generation: 0,
            next: 0,
            send,
            receive,
            listings: Default::default(),
            listing_active: Default::default(),
            queue: VecDeque::new(),
            running: None,
            history: VecDeque::new(),
            protected: Arc::default(),
            error: None,
            rename: String::new(),
            remaining: false,
            pending: Arc::default(),
            refresh: None,
            file_form: None,
            file_operation: None,
            clipboard: None,
        }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.reset();
    }
}
impl State {
    /// Apply the same bounded queue admission to new copies and explicit retries.
    fn enqueue(&mut self, task: Task) -> bool {
        let paths = &task.job.paths;
        let path_bytes = paths.iter().map(String::len).sum::<usize>()
            + self
                .queue
                .iter()
                .flat_map(|task| &task.job.paths)
                .map(String::len)
                .sum::<usize>();
        if self.queue.len() >= 32 || paths.len() > 10_000 || path_bytes > 16 * 1024 * 1024 {
            self.error =
                Some("The transfer queue is full. Wait for queued transfers to finish.".into());
            return false;
        }
        self.queue.push_back(task);
        self.error = None;
        true
    }

    /// Normal window exit waits for cancelled stream and listing workers to release their stages.
    pub fn pending(&self) -> bool {
        self.pending.load(Ordering::Acquire) > 0
    }
    /// Cancel without waiting on network/filesystem I/O on the GUI thread. Keep
    /// the running slot until completion so rapid switches never spawn copies concurrently.
    pub fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.queue.clear();
        self.history.clear();
        self.refresh = None;
        self.error = None;
        self.rename.clear();
        self.remaining = false;
        self.file_form = None;
        self.clipboard = None;
        if let Some(operation) = &self.file_operation {
            operation.cancel.store(true, Ordering::Release);
        }
        if let Some(running) = &self.running {
            running.cancel.store(true, Ordering::Release);
        }
        for side in Side::ALL {
            let pane = &mut self.panes[side];
            self.listings[side].store(true, Ordering::Release);
            self.listings[side] = Arc::default();
            pane.browser.loading = false;
            pane.selected.clear();
        }
        for pane in self
            .panes
            .iter_mut()
            .filter(|pane| pane.location == Location::Ssh)
        {
            let token = pane.browser.token.wrapping_add(1);
            *pane = Pane {
                location: pane.location,
                view: pane.view,
                ..Default::default()
            };
            pane.browser.token = token;
        }
    }
}

/// Transfer panes and shared-folder pickers use the same captured endpoint and
/// canonical directory response. Creating a folder never replaces an entry.
fn list_directory(
    endpoint: Endpoint,
    path: &str,
    create: Option<String>,
    cancel: Arc<AtomicBool>,
) -> anyhow::Result<files::Response> {
    let mut client = endpoint.open(cancel)?;
    if let Some(path) = create {
        client.request(TransferRequest::Directory { path })?;
    }
    let reply = client.request(TransferRequest::List { path: path.into() })?;
    let entries = reply
        .entries
        .into_iter()
        .map(|entry| Entry {
            path: std::path::Path::new(&reply.path)
                .join(&entry.name)
                .to_string_lossy()
                .into(),
            name: entry.name,
            dir: entry.directory,
        })
        .collect();
    Ok(files::Response {
        path: reply.path,
        entries,
        ..Default::default()
    })
}

impl EditorApp {
    /// Capture the current project's real host and root, including decrypted mounts.
    /// A shortcut must not replace transfer authority while file work is in flight.
    fn transfer_project_folder(&self) -> Option<(Location, String)> {
        if self.vaults.locking()
            || self.host_tools.preparing
            || self.transfers.pending()
            || self.transfers.running.is_some()
            || !self.transfers.queue.is_empty()
            || self.transfers.file_operation.is_some()
        {
            return None;
        }
        let workspace = self.workspace.as_ref().filter(|workspace| {
            workspace.ready && workspace.connected && !workspace.root.is_empty()
        })?;
        Some((
            if workspace.remote.is_some() {
                Location::Ssh
            } else {
                Location::Local
            },
            workspace.root.clone(),
        ))
    }

    /// Only the first opening chooses a default; later project switches keep browsed folders.
    pub(super) fn initialize_project_transfer_pane(&mut self) {
        self.transfer_to_project(Side::Left);
    }

    fn transfer_to_project(&mut self, side: Side) {
        let Some((location, path)) = self.transfer_project_folder() else {
            return;
        };
        if location == Location::Ssh
            && self
                .transfer_host_endpoint()
                .is_none_or(|endpoint| !self.transfer_endpoint_on_project_host(&endpoint))
        {
            // Reuse the explicit project access path; never turn a remote root
            // into a local path or silently widen its filesystem permissions.
            self.bind_project_transfers();
        }
        self.reset_transfer_pane(side, location);
        let browser = &mut self.transfers.panes[side].browser;
        browser.location = path;
        browser.needs_load = true;
    }

    fn transfer_endpoint(&self, side: Side) -> Option<Endpoint> {
        if self.transfers.panes[side].location == Location::Local {
            return Some(Endpoint::local());
        }
        self.transfer_host_endpoint()
    }
    fn transfer_location(&mut self, side: Side, location: Location) {
        if self.transfers.panes[side].location == location {
            return;
        }
        self.reset_transfer_pane(side, location);
    }
    fn reset_transfer_pane(&mut self, side: Side, location: Location) {
        self.transfers.listings[side].store(true, Ordering::Release);
        let pane = &mut self.transfers.panes[side];
        let token = pane.browser.token.wrapping_add(1);
        *pane = Pane {
            location,
            view: pane.view,
            ..Default::default()
        };
        pane.browser.token = token;
    }
    fn transfer_list(
        &mut self,
        side: Side,
        path: String,
        create: Option<String>,
        ctx: &egui::Context,
    ) {
        let Some(endpoint) = self.transfer_endpoint(side) else {
            return;
        };
        if self.transfers.panes[side].browser.loading {
            return;
        }
        if self.transfers.listing_active[side].swap(true, Ordering::AcqRel) {
            self.transfers.panes[side].browser.needs_load = true;
            return;
        }
        let listing = Listing(self.transfers.listing_active[side].clone());
        let state = &mut self.transfers;
        state.listings[side].store(true, Ordering::Release);
        let cancel = Arc::new(AtomicBool::new(false));
        state.listings[side] = cancel.clone();
        let token = state.panes[side].browser.begin(&path);
        let generation = state.generation;
        let send = state.send.clone();
        let ctx = ctx.clone();
        let pending = Pending::new(&state.pending);
        let work = self.vaults.work();
        std::thread::spawn(move || {
            let _work = work;
            let pending = pending;
            let result =
                list_directory(endpoint, &path, create, cancel).map_err(|e| format!("{e:#}"));
            drop(pending);
            drop(listing);
            let _ = send.send(Event::Listed {
                generation,
                side,
                token,
                path,
                result: result.map(Box::new),
            });
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        });
    }
    /// Buttons, clipboard actions and drops enter the same bounded queue, with
    /// destination authority derived from a ready listing rather than a payload.
    fn queue_files(&mut self, intent: Intent, ctx: &egui::Context) -> bool {
        let Intent {
            from,
            target: target_side,
            paths,
            directory,
            mode,
        } = intent;
        if paths.is_empty()
            || !self.panel_enabled(Panel::Transfers)
            || self.transfers.file_operation.is_some()
        {
            return false;
        }
        let target = &self.transfers.panes[target_side];
        if !target.ready() {
            self.transfers.error =
                Some("Finish browsing both folders before starting a transfer.".into());
            return false;
        }
        if target.browser.directory != directory
            && !target
                .browser
                .entries
                .iter()
                .any(|entry| entry.dir && entry.path == directory)
        {
            self.transfers.error =
                Some("The destination folder changed. Refresh and try again.".into());
            return false;
        }
        let mut paths = paths;
        paths.sort();
        paths.dedup();
        let mut roots: Vec<String> = Vec::new();
        let mut ancestors = HashSet::<&str>::new();
        for path in &paths {
            if !std::path::Path::new(path)
                .ancestors()
                .skip(1)
                .any(|parent| {
                    parent
                        .to_str()
                        .is_some_and(|parent| ancestors.contains(parent))
                })
            {
                ancestors.insert(path);
                roots.push(path.clone());
            }
        }
        let paths = roots;
        if directory.is_empty() {
            self.transfers.error = Some("Choose a destination folder first.".into());
            return false;
        }
        let Some(to) = self.transfer_endpoint(target_side) else {
            return false;
        };
        let label = format!("{} · {} selected", mode.label(), paths.len());
        let job = Job {
            mode,
            from,
            to,
            paths,
            directory,
            protected: self.transfers.protected.clone(),
        };
        let queued = self.transfers.enqueue(Task {
            job,
            label,
            _work: self.vaults.work(),
        });
        if queued {
            self.transfer_tick(ctx);
        }
        queued
    }
    /// Refresh dirty-destination guards and drain replies even when the tab is hidden or disabled.
    pub(super) fn transfer_tick(&mut self, ctx: &egui::Context) {
        if self.dialog != Dialog::TransferFiles {
            self.transfers.file_form = None;
        }
        let mut mutations = Vec::new();
        let mut moved = Vec::new();
        if self.transfers.running.is_some() || !self.transfers.queue.is_empty() {
            let paths = self
                .documents
                .iter()
                .filter(|doc| doc.dirty())
                .filter_map(|doc| doc.path.clone())
                .collect();
            *self.transfers.protected.lock().unwrap() = copy::Protection::new(
                self.workspace.as_ref().and_then(|w| w.remote.as_ref()),
                paths,
            );
        }
        let state = &mut self.transfers;
        while let Ok(event) = state.receive.try_recv() {
            match event {
                Event::Listed {
                    generation,
                    side,
                    token,
                    path,
                    result,
                } if generation == state.generation && token == state.panes[side].browser.token => {
                    let pane = &mut state.panes[side];
                    pane.browser.loading = false;
                    if pane.browser.matches(token, &path) {
                        match result {
                            Ok(reply) => {
                                pane.browser.loaded(*reply);
                                pane.selected.clear();
                                if let Some(path) = pane.reveal.take().filter(|path| {
                                    &pane.browser.directory == path
                                        || pane
                                            .browser
                                            .entries
                                            .iter()
                                            .any(|entry| &entry.path == path)
                                }) {
                                    pane.selected.insert(path);
                                }
                                pane.list = Default::default();
                            }
                            Err(error) => pane.browser.error = Some(error),
                        }
                    }
                }
                Event::Finished { id, result }
                    if state
                        .running
                        .as_ref()
                        .is_some_and(|running| running.id == id) =>
                {
                    let mut running = state.running.take().unwrap();
                    // Reset keeps this slot until cleanup finishes. Its result
                    // belongs to the previous connection and must not restore
                    // history or conflict state in the new workspace.
                    if running.generation != state.generation {
                        continue;
                    }
                    let progress = running.progress.lock().unwrap();
                    let changes = std::mem::take(&mut *progress.changes.lock().unwrap());
                    if running.job.mode == copy::Mode::Move {
                        running
                            .job
                            .paths
                            .retain(|path| !changes.iter().any(|change| &change.source == path));
                    }
                    moved.push((running.job.from.clone(), changes));
                    let cancelled = running.cancel.load(Ordering::Acquire);
                    let failed = result.is_err() && !cancelled;
                    let message = match result {
                        Ok(()) => format!(
                            "{} files {} · {} skipped · {}",
                            if running.job.mode == copy::Mode::Move {
                                progress.moved
                            } else {
                                progress.files
                            },
                            if running.job.mode == copy::Mode::Move {
                                "moved"
                            } else {
                                "copied"
                            },
                            progress.skipped,
                            layout::bytes(progress.bytes)
                        ),
                        Err(_) if cancelled => {
                            format!("Cancelled · {} files completed", progress.files)
                        }
                        Err(error) => error,
                    };
                    let refresh = running
                        .job
                        .to
                        .remote()
                        .map(|_| running.job.directory.clone());
                    state.history.push_front(Finished {
                        job: running.job,
                        label: running.label,
                        result: message,
                        failed,
                    });
                    state.history.truncate(12);
                    state.refresh = refresh;
                    for pane in state.panes.iter_mut() {
                        pane.browser.needs_load = true;
                    }
                    state.rename.clear();
                    state.remaining = false;
                }
                Event::Mutated { id, completed }
                    if state
                        .file_operation
                        .as_ref()
                        .is_some_and(|operation| operation.id == id) =>
                {
                    let operation = state.file_operation.take().unwrap();
                    mutations.push((operation, completed));
                }
                _ => {}
            }
        }
        if state.running.is_none()
            && state.file_operation.is_none()
            && let Some(task) = state.queue.pop_front()
        {
            state.next = state.next.wrapping_add(1);
            let id = state.next;
            let cancel = Arc::new(AtomicBool::new(false));
            let progress = Arc::new(Mutex::new(Progress::default()));
            let worker_cancel = cancel.clone();
            let worker_progress = progress.clone();
            let job = task.job.clone();
            let send = state.send.clone();
            let ctx = ctx.clone();
            state.running = Some(Running {
                id,
                generation: state.generation,
                job: task.job,
                label: task.label,
                cancel,
                progress,
            });
            let pending = Pending::new(&state.pending);
            std::thread::spawn(move || {
                let _work = task._work;
                let result =
                    copy::run(job, worker_cancel, worker_progress).map_err(|e| format!("{e:#}"));
                drop(pending);
                let _ = send.send(Event::Finished { id, result });
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            });
        }
        if state.running.is_some() || state.file_operation.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if let Some(directory) = state.refresh.take() {
            let root = self
                .workspace
                .as_ref()
                .map(|workspace| workspace.root.clone());
            let mut paths = vec![directory];
            if let Some(root) = root {
                paths.push(root);
            }
            paths.sort();
            paths.dedup();
            for path in paths {
                if self.explorer_state.directories.contains_key(&path)
                    && !self.explorer_state.loading.contains(&path)
                {
                    self.list(path, ctx);
                }
            }
        }
        for (operation, completed) in mutations {
            self.finish_transfer_files(operation, completed, ctx);
        }
        for (endpoint, changes) in moved {
            if !changes.is_empty() && self.transfer_endpoint_on_project_host(&endpoint) {
                self.finish_file_changes(
                    changes.into_iter().map(|change| {
                        let entry = Entry {
                            name: ssh::display_name(&change.source).into(),
                            path: change.source.clone(),
                            dir: change.directory,
                        };
                        let mutation = match change.destination {
                            Some(destination) => files::Mutation::Rename {
                                path: change.source,
                                destination,
                            },
                            None => files::Mutation::Remove {
                                path: change.source,
                            },
                        };
                        let path = match &mutation {
                            files::Mutation::Rename { destination, .. } => destination.clone(),
                            files::Mutation::Remove { path } => path.clone(),
                            _ => unreachable!(),
                        };
                        (
                            explorer::Change::from_mutation(entry, &mutation),
                            Ok(files::Response {
                                path,
                                ..Default::default()
                            }),
                        )
                    }),
                    ctx,
                );
            }
        }
    }
    /// Explorer entry points reuse this view and leave the project/chat/terminal roots intact.
    pub(super) fn open_transfers(
        &mut self,
        download: Option<Entry>,
        upload_to: Option<String>,
        ctx: &egui::Context,
    ) {
        if !self.panel_enabled(Panel::Transfers) {
            return;
        }
        if download.is_some() || upload_to.is_some() {
            self.bind_project_transfers();
            self.transfer_location(Side::Left, Location::Local);
            let location = if self.transfer_host_endpoint().is_some() {
                Location::Ssh
            } else {
                Location::Local
            };
            self.transfer_location(Side::Right, location);
        }
        self.reveal_panel(Panel::Transfers, ctx);
        if let Some(directory) = upload_to {
            self.transfers.panes[Side::Right].browser.needs_load = true;
            self.transfers.panes[Side::Right].browser.location = directory;
        }
        if let Some(entry) = download {
            let directory = if entry.dir {
                entry.path.clone()
            } else {
                std::path::Path::new(&entry.path)
                    .parent()
                    .unwrap_or(std::path::Path::new("/"))
                    .to_string_lossy()
                    .into_owned()
            };
            self.transfers.panes[Side::Right].browser.location = directory;
            self.transfers.panes[Side::Right].browser.needs_load = true;
            self.transfers.panes[Side::Right].reveal = Some(entry.path);
            self.transfers.error = None;
        }
    }
}
