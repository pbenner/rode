//! Native notebook content and execution ownership with disposable render caches.
//!
//! Cell identities, source revisions and immutable output values own results and
//! render caches. Structured edits serialize through ordinary protected source saves; kernel
//! cleanup follows project/interpreter/tab lifecycle and never affects persistent project
//! terminals.
use crate::sandbox::PlanExt as _;
pub(super) mod export;
mod find;
mod output_image;
mod outputs;
mod session;
use session::Execution;
mod settings;
mod shutdowns;
mod source;
mod toolbar;
mod ui;
mod widgets;
use super::*;
use crate::notebook::{
    self, Cell, Notebook,
    kernel::{self, Kernel, Run},
};
use export::image_bundle;
use serde_json::{Value, json};
pub(super) use shutdowns::Shutdowns;

/// Decoded output-image state; a ready texture retains its shared decoded-memory lease.
enum Picture {
    Pending,
    Ready(output_image::Image),
    Error(String),
}
/// A decode belongs to one immutable MIME value, not every later cell revision.
struct CachedPicture {
    identity: output_image::Identity,
    picture: Picture,
}
#[derive(Clone)]
/// Captured cell/output or Markdown request identity used to reject stale image decodes.
enum Target {
    RichText {
        token: u64,
        uri: String,
    },
    Widget {
        id: String,
        generation: u64,
    },
    Output {
        uid: u64,
        generation: u64,
        index: usize,
    },
    Markdown {
        uid: u64,
        token: u64,
        uri: String,
    },
}
/// Worker result addressed to a stable cell/output identity instead of its current position.
struct PictureResult {
    target: Target,
    result: Result<crate::images::Decoded, String>,
}
/// Captured image input and cancellation handle for off-thread decoding or host retrieval.
struct PictureJob {
    target: Target,
    encoded: Option<(String, String)>,
    path: String,
    cancel: Arc<AtomicBool>,
}
const ESTIMATED_CELL_HEIGHT: f32 = 150.;

/// Per-cell rendering measurements and optional Markdown preview, keyed by stable cell UID.
struct CellUi {
    /// Rendering page size, independent of the number of retained output records.
    output_limit: usize,
    height: f32,
    previewing: bool,
    preview: Option<markdown::Preview>,
    /// Source-versioned image sizes outlive disposable Markdown previews.
    markdown_images: Option<(u64, Vec<Option<egui::Vec2>>)>,
    /// Image presentation outlives texture eviction but follows output identity.
    image_views: HashMap<usize, output_image::Presentation>,
}
impl Default for CellUi {
    fn default() -> Self {
        Self {
            output_limit: 64,
            height: ESTIMATED_CELL_HEIGHT,
            previewing: true,
            preview: None,
            markdown_images: None,
            image_views: HashMap::new(),
        }
    }
}

/// Stable notebook owner. Replacing parsed content never replaces execution settings,
/// attachment lifetime or the observer for window-owned cleanup.
pub(super) struct View {
    // Release the attachment before dropping cell/output buffers.
    session: session::Session,
    pub book: Notebook,
    render: Presentation,
    images: Arc<markdown::Images>,
}

/// JSON editing explicitly stops computation; a host reload follows the existing
/// attachment policy and leaves acknowledged persistent computation on the host.
pub(in crate::app) enum Replacement {
    Parsed,
    Reloaded,
}

/// Disposable state derived from one parsed notebook. Replacing this also drops
/// the decode receiver, so results from the previous content cannot reach the new view.
struct Presentation {
    find: find::State,
    widgets: widgets::View,
    outputs: outputs::View,
    source_mode: bool,
    settings_open: bool,
    active: u64,
    focus: Option<u64>,
    selection: Option<(u64, usize, usize)>,
    status: String,
    error: String,
    cells: HashMap<u64, CellUi>,
    pictures: HashMap<(u64, usize), CachedPicture>,
    display_ids: HashMap<String, Vec<(u64, u64, usize)>>,
    pending_clear: HashMap<u64, u64>,
    tx: mpsc::Sender<PictureResult>,
    rx: mpsc::Receiver<PictureResult>,
    reveal: bool,
}
impl Presentation {
    fn new(book: &Notebook) -> Self {
        let active = book.cells.first().map(|c| c.uid).unwrap_or(0);
        let (tx, rx) = mpsc::channel();
        Self {
            find: Default::default(),
            widgets: widgets::View::new(&book.data["metadata"]),
            outputs: Default::default(),
            active,
            focus: Some(active),
            selection: None,
            source_mode: false,
            settings_open: false,
            status: "Kernel stopped · Run a cell to start".into(),
            error: String::new(),
            cells: HashMap::new(),
            pictures: HashMap::new(),
            display_ids: HashMap::new(),
            pending_clear: HashMap::new(),
            tx,
            rx,
            reveal: false,
        }
    }
}
impl View {
    /// Report whether the ordinary text editor currently owns the raw notebook JSON.
    pub(in crate::app) fn source_mode(&self) -> bool {
        self.render.source_mode
    }
    /// Create a notebook owner; execution starts only on Run.
    pub fn new(book: Notebook, images: Arc<markdown::Images>, shutdowns: Shutdowns) -> Self {
        let kernel_name = if book.language() == "python" {
            "python3".into()
        } else {
            book.kernel()
        };
        Self {
            render: Presentation::new(&book),
            book,
            session: session::Session::new(kernel_name, shutdowns),
            images,
        }
    }
    /// One replacement boundary for JSON parsing and host reloads. A kernelspec edit
    /// is authoritative; otherwise the selected interpreter/kernel and execution choices survive.
    pub(in crate::app) fn replace(&mut self, book: Notebook, reason: Replacement) {
        match reason {
            Replacement::Parsed => self.session.stop(),
            Replacement::Reloaded => {
                self.session.detach();
            }
        }
        if self.book.kernel() != book.kernel() {
            self.session.kernel_name = book.kernel();
        }
        self.render = Presentation::new(&book);
        self.book = book;
    }
    /// Keep a malformed native notebook editable without replacing its execution owner.
    /// The original source buffer remains authoritative until parsing succeeds again.
    pub(in crate::app) fn reload_failed(&mut self, error: String) {
        self.session.detach();
        self.render = Presentation::new(&self.book);
        self.render.source_mode = true;
        self.render.error = error;
    }
    /// Resolve the stable active cell UID to its current position after insertions or reordering.
    fn active_index(&self) -> Option<usize> {
        self.book
            .cells
            .iter()
            .position(|c| c.uid == self.render.active)
    }
    /// Move keyboard editing to the next cell, revealing it even when virtualized.
    /// Keep the last cell selected and leave notebook content/structure untouched.
    fn focus_next_cell(&mut self) {
        if let Some(at) = self.active_index()
            && let Some(next) = self.book.cells.get(at + 1)
        {
            self.render.active = next.uid;
            self.render.focus = Some(next.uid);
            self.render.selection = None;
            self.render.cells.entry(next.uid).or_default().previewing = false;
            self.render.reveal = true;
        }
    }
    /// Report a selected compute allocation; this does not imply a kernel is running.
    pub(in crate::app) fn uses_slurm(&self) -> bool {
        self.session.execution_target.is_some()
    }
    /// Report an unacknowledged kernel lifetime operation that normal exit must drain.
    pub(in crate::app) fn lifetime_pending(&self) -> bool {
        self.session.lifetime_pending()
    }
    /// Window-owned shutdowns may outlive a closed tab; submitted attachment work may not.
    pub(in crate::app) fn close_pending(&self) -> bool {
        self.session.close_pending()
    }
    pub(in crate::app) fn has_runtime(&self) -> bool {
        self.session.kernel().is_some() || self.session.lifetime_pending()
    }
    pub(in crate::app) fn reconnect_pending(&self) -> bool {
        self.session.reconnect_pending()
    }
    /// Expose the host runtime identity once kernel creation or attachment has established it.
    pub(in crate::app) fn native_id(&self) -> Option<&str> {
        self.session.native_id()
    }
    fn execution(&self, project: &sandbox::Plan) -> Execution {
        self.session.execution(project)
    }
    fn set_execution(&mut self, choice: Execution) {
        self.session.set_execution(choice);
        self.render.display_ids.clear();
        self.render.pending_clear.clear();
        self.render.status = "Execution settings changed · Run a cell to start a new kernel".into();
        self.render.error.clear();
    }
    fn stop(&mut self, reason: &str) {
        self.session.stop();
        self.render.status = reason.into();
        self.render.display_ids.clear();
        self.render.pending_clear.clear();
    }
    fn detach(&mut self, reason: &str) {
        if self.session.detach() {
            self.render.status = reason.into();
        }
        self.render.display_ids.clear();
        self.render.pending_clear.clear();
    }
    /// Typed workspace operations decide lifetime policy; status text is presentation only.
    pub(super) fn leave(&mut self, reason: workspace::LeaveReason) {
        if reason.stops_persistent_work() {
            self.stop(reason.message());
        } else {
            self.detach(reason.message());
        }
        for cell in self.render.cells.values_mut() {
            if let Some(preview) = &mut cell.preview {
                preview.invalidate();
            }
        }
    }
    /// Serialize structured edits into the document and advance its source version only on change.
    /// On a size/serialization failure, restore the last parseable source and stop its kernel.
    fn sync(&mut self, doc: &mut Document) -> bool {
        match self.book.serialize() {
            Ok(text) => {
                doc.set_source(text);
                true
            }
            Err(error) => {
                self.rollback(doc, format!("{error:#}"));
                false
            }
        }
    }
    /// Restore the authoritative buffer through the same ownership boundary as parsing.
    /// Keep the failure visible after resetting presentation and cancel any queued restart.
    fn rollback(&mut self, doc: &Document, error: String) {
        if let Ok(book) = Notebook::parse(&doc.text) {
            self.replace(book, Replacement::Parsed);
            self.render.status = "Notebook edit reverted".into();
        } else {
            self.stop("Notebook change could not be saved to the buffer");
        }
        self.render.error = error;
    }
    /// Forget display-ID update destinations belonging to a removed or reset cell.
    fn drop_displays(&mut self, uid: u64) {
        self.render.display_ids.retain(|_, targets| {
            targets.retain(|(owner, _, _)| *owner != uid);
            !targets.is_empty()
        });
    }
    /// Release cached output textures for one cell after its output identity changes.
    fn invalidate_pictures(&mut self, uid: u64) {
        self.render.pictures.retain(|(owner, _), _| *owner != uid);
        if let Some(state) = self.render.cells.get_mut(&uid) {
            state.image_views.clear();
        }
    }
    /// Appended text and other outputs keep existing plots and their controls.
    /// Only removed/replaced MIME values invalidate a decode or presentation.
    fn prune_pictures(&mut self, uid: u64) {
        let cell = self.book.cells.iter().find(|cell| cell.uid == uid);
        self.render.pictures.retain(|(owner, index), cached| {
            *owner != uid
                || cell
                    .and_then(|cell| cell.outputs().get(*index))
                    .is_some_and(|output| cached.identity.matches(output))
        });
        if let Some(state) = self.render.cells.get_mut(&uid) {
            state.image_views.retain(|index, presentation| {
                cell.and_then(|cell| cell.outputs().get(*index))
                    .is_some_and(|output| presentation.matches(output))
            });
        }
    }
    /// Drain decoded-image replies and accept only destinations whose cell/output tokens still match.
    fn pictures(&mut self, ctx: &egui::Context) {
        while let Ok(PictureResult { target, result }) = self.render.rx.try_recv() {
            match target {
                Target::Widget { id, generation } => {
                    self.render.widgets.complete(ctx, id, generation, result)
                }
                Target::Output {
                    uid,
                    generation,
                    index,
                } => {
                    let output = self
                        .book
                        .cells
                        .iter()
                        .find(|cell| cell.uid == uid)
                        .and_then(|cell| cell.outputs().get(index));
                    let Some(cached) =
                        self.render
                            .pictures
                            .get_mut(&(uid, index))
                            .filter(|cached| {
                                cached.identity.generation == generation
                                    && output.is_some_and(|output| cached.identity.matches(output))
                            })
                    else {
                        continue;
                    };
                    cached.picture = match result {
                        Ok(decoded) => Picture::Ready(output_image::Image::new(
                            ctx,
                            format!("notebook-{uid}-{generation}-{index}"),
                            decoded,
                        )),
                        Err(error) => Picture::Error(error),
                    };
                }
                Target::Markdown { uid, token, uri } => {
                    if let Some(preview) = self
                        .render
                        .cells
                        .get_mut(&uid)
                        .and_then(|c| c.preview.as_mut())
                        .filter(|p| p.token == token)
                    {
                        preview.complete(uri, result, ctx);
                    }
                }
                Target::RichText { token, uri } => {
                    if let Some(preview) = self
                        .render
                        .outputs
                        .preview(token)
                        .or_else(|| self.render.widgets.output_preview(token))
                    {
                        preview.complete(uri, result, ctx);
                    }
                }
            }
        }
    }
}

enum Action {
    Add(&'static str, usize),
    Delete(usize),
    Move(usize, isize),
    Kind(usize, String),
    Clear(Option<usize>),
    Run(bool),
    RunNext,
    Interrupt,
    Restart,
    Shutdown,
    RetryShutdown,
    Kernel,
    Source,
    Advance(usize),
}

impl EditorApp {
    /// Attach an existing host kernel using its captured project and execution mode.
    /// Retain the host's captured interpreter and detach the previous view according to persistence.
    pub(in crate::app) fn attach_notebook_runtime(
        &mut self,
        index: usize,
        info: rode_runtime_core::service::Info,
        ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        let view = self.documents[index]
            .notebook()
            .ok_or_else(|| anyhow::anyhow!("Open the notebook in Cells view before attaching"))?;
        anyhow::ensure!(
            !view.lifetime_pending(),
            "Wait for the kernel's pending lifetime changes before attaching"
        );
        let workspace = self
            .workspace
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Open the runtime's original project"))?;
        let plan = execution::matching_plan(&workspace.plan, &info.root, &info.policy).ok_or_else(
            || {
                anyhow::anyhow!(
                    "Open the runtime's original project and execution policy before attaching"
                )
            },
        )?;
        // The host keeps its captured interpreter. Track the current selector
        // separately so only a subsequent UI selection change detaches this view.
        let environment = self.terminal_python_selection();
        let repaint = ctx.clone();
        let remote = workspace.remote.clone();
        let view = self.documents[index].notebook_mut().unwrap();
        if view.session.attach(
            plan,
            remote,
            info,
            environment,
            Arc::new(move || repaint.request_repaint()),
        )? {
            view.render.status = "Switching kernel attachment".into();
        }
        view.render.display_ids.clear();
        view.render.pending_clear.clear();
        view.render.error.clear();
        self.focus_document(self.documents[index].id, ctx);
        Ok(())
    }
    /// Test setup adapter creating a notebook immediately in the current view. Production creation
    /// waits for native input through the frame coordinator.
    #[cfg(test)]
    pub(super) fn new_notebook(&mut self) {
        if self.new_notebook_in(self.documents.viewport()).is_some() {
            self.editor_intent();
        }
    }

    /// Create an addressed notebook buffer without starting Jupyter or changing rendering context.
    pub(super) fn new_notebook_in(&mut self, viewport: egui::ViewportId) -> Option<u64> {
        if !self.feature(crate::extensions::Feature::Notebooks) {
            self.notify("Enable Jupyter notebooks in View → Extensions.", false);
            return None;
        }
        let id = self.documents.new_file_in(viewport);
        let book = Notebook::default();
        let doc = self.documents.by_id_mut(id).unwrap();
        doc.set_source(book.serialize().expect("small new notebook"));
        doc.install_notebook(
            book,
            &self.markdown_images,
            &self.notebook_shutdowns,
            Replacement::Parsed,
        );
        Some(id)
    }
    /// Window-owned shutdowns and submitted view lifetime edits both block normal exit.
    pub(super) fn notebook_lifetime_pending(&self) -> bool {
        self.notebook_shutdowns.pending()
            || self
                .documents
                .iter()
                .any(|doc| doc.notebook().is_some_and(View::lifetime_pending))
    }
    pub(super) fn notebook_reconnect_pending(&self) -> bool {
        self.notebook_shutdowns.running()
            || self
                .documents
                .iter()
                .any(|doc| doc.notebook().is_some_and(View::reconnect_pending))
    }
    /// Stop execution before raw-JSON editing, or parse a captured source snapshot
    /// on a worker when returning to the structured Cells view.
    pub(super) fn toggle_notebook_source(&mut self, ctx: &egui::Context) {
        if self
            .documents
            .active()
            .is_some_and(|doc| doc.notebook_codec().is_some())
        {
            return;
        }
        let Some(doc) = self.documents.active_mut() else {
            return;
        };
        if let Some(view) = doc.notebook_mut()
            && !view.render.source_mode
        {
            view.stop("Kernel stopped for JSON editing");
            view.render.source_mode = true;
            doc.cancel_notebook_parse();
            self.focus_editor(ctx);
            return;
        }
        if !self.feature(crate::extensions::Feature::Notebooks) {
            return;
        }
        let doc = self.documents.active_mut().unwrap();
        let id = doc.id;
        let Some((request, text)) = doc.begin_notebook_parse() else {
            return;
        };
        let replies = self.workers.workspace(ctx);
        let vault_work = self.vaults.work();
        std::thread::spawn(move || {
            let _vault_work = vault_work;
            let result = Notebook::parse(&text).map_err(|e| format!("{e:#}"));
            let _ = replies.send(WorkspaceEvent::NotebookParsed {
                id,
                request,
                result,
            });
        });
    }
    /// Install only the outstanding parse after native editor input has committed.
    /// Consuming the request also prevents duplicate replies from stopping newer work.
    pub(super) fn notebook_parsed(
        &mut self,
        id: u64,
        request: documents::NotebookParse,
        result: Result<Notebook, String>,
        ctx: &egui::Context,
    ) {
        let enabled = self.feature(crate::extensions::Feature::Notebooks);
        let Some(doc) = self.documents.by_id_mut(id) else {
            return;
        };
        if !doc.finish_notebook_parse(request) || !enabled {
            return;
        }
        match result {
            Ok(book) => {
                doc.install_notebook(
                    book,
                    &self.markdown_images,
                    &self.notebook_shutdowns,
                    Replacement::Parsed,
                );
                self.focus_editor(ctx);
            }
            Err(error) => self.notify(
                format!("Notebook: {error}. JSON source is preserved."),
                true,
            ),
        }
    }
    /// Validate host, source mode and execution target, then lazily start or reuse a kernel
    /// and queue the active cell or all code cells with their captured source versions.
    pub(super) fn run_notebook(&mut self, all: bool, ctx: &egui::Context) {
        self.submit_notebook(all, ctx);
    }
    /// Run/render the selected cell, advancing only after the action is accepted.
    pub(super) fn run_notebook_next(&mut self, ctx: &egui::Context) {
        if self.submit_notebook(false, ctx)
            && let Some(view) = self
                .documents
                .active_mut()
                .and_then(|doc| doc.notebook_mut())
        {
            view.focus_next_cell();
            ctx.request_repaint();
        }
    }
    /// Start a fresh kernel without executing cells. Runs and explicit restarts share
    /// the same interpreter, target, persistence and host validation.
    fn start_notebook_kernel(
        &mut self,
        index: usize,
        python: Option<String>,
        ctx: &egui::Context,
    ) -> bool {
        let environment = self.terminal_python_selection();
        let python = python.unwrap_or_else(|| environment.clone());
        let ready = self.feature(crate::extensions::Feature::Notebooks)
            && !self.workspace.preparing()
            && self
                .workspace
                .as_ref()
                .is_none_or(|w| w.ready && w.connected);
        let doc = &mut self.documents[index];
        let recovery = doc.is_recovery();
        let path = doc.path.clone();
        let Some(view) = doc.notebook_mut() else {
            return false;
        };
        if !ready || recovery || view.render.source_mode || view.session.changing() {
            view.render.error = "Reconnect to a ready project and open the notebook cells before starting its kernel.".into();
            return false;
        }
        if view.session.kernel().is_some() {
            return true;
        }
        let (plan, remote) = self
            .workspace
            .as_ref()
            .map(|w| (w.plan.clone(), w.remote.clone()))
            .unwrap_or_else(|| {
                let root = path
                    .as_ref()
                    .and_then(|p| {
                        PathBuf::from(p)
                            .parent()
                            .map(|p| p.to_string_lossy().into_owned())
                    })
                    .unwrap_or_else(|| {
                        std::env::current_dir()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into()
                    });
                (
                    sandbox::Plan {
                        root,
                        ..Default::default()
                    },
                    None,
                )
            });
        let context = ctx.clone();
        let launch = session::Launch {
            plan,
            remote,
            python,
            environment,
            document: path,
            wake: Arc::new(move || context.request_repaint()),
        };
        if let Err(error) = view.session.start(launch) {
            view.render.error = format!("{error:#}");
            return false;
        }
        view.render.error.clear();
        true
    }
    /// Cancel queued execution and wait for acknowledged shutdown before starting
    /// an empty kernel. Cell sources and outputs remain intact.
    pub(super) fn restart_notebook(&mut self, ctx: &egui::Context) {
        if !self.feature(crate::extensions::Feature::Notebooks) {
            return;
        }
        let Some(view) = self
            .documents
            .active_mut()
            .and_then(|doc| doc.notebook_mut())
        else {
            return;
        };
        if view.render.source_mode || view.lifetime_pending() {
            return;
        }
        if view.session.restart() {
            view.render.display_ids.clear();
            view.render.pending_clear.clear();
            view.render.error.clear();
            view.render.status = "Restarting kernel…".into();
            ctx.request_repaint();
        }
    }
    /// Return whether the selected run/render was admitted by the existing guards.
    fn submit_notebook(&mut self, all: bool, ctx: &egui::Context) -> bool {
        if !self.feature(crate::extensions::Feature::Notebooks) {
            return false;
        }
        if self.workspace.preparing()
            || self
                .workspace
                .as_ref()
                .is_some_and(|w| !w.ready || !w.connected)
        {
            self.notify("Wait for the project host and sandbox to be ready.", false);
            return false;
        }
        let output_budget = self.workbench.notebook_output_budget();
        let Some(doc) = self.documents.active_mut() else {
            return false;
        };
        if doc.is_recovery() {
            self.notify(
                "Reconnect or Save As this disconnected notebook before running it.",
                true,
            );
            return false;
        }
        let document_id = doc.id;
        let Some(view) = doc.notebook_mut() else {
            self.notify("Open a Jupyter notebook first.", false);
            return false;
        };
        if view.source_mode() {
            self.notify(
                "Switch from JSON source back to Cells before running.",
                false,
            );
            return false;
        }
        let index = view.active_index();
        {
            let mut changed = false;
            let mut identities = std::collections::HashSet::new();
            for cell in &mut view.book.cells {
                let id = cell.data["id"].as_str().unwrap_or_default();
                if id.is_empty() || !identities.insert(id.to_owned()) {
                    let mut replacement = format!("rode-{}-{}", document_id, cell.uid);
                    while !identities.insert(replacement.clone()) {
                        replacement.push('x');
                    }
                    cell.data["id"] = json!(replacement);
                    cell.version += 1;
                    changed = true;
                }
            }
            if changed {
                match view.book.serialize() {
                    Ok(text) => {
                        doc.set_source(text);
                    }
                    Err(error) => {
                        view.render.error = error.to_string();
                        return false;
                    }
                }
            }
        }
        let view = doc.notebook_mut().unwrap();
        if !all
            && let Some(index) = index
            && view.book.cells[index].kind() != "code"
        {
            if view.book.cells[index].kind() == "markdown" {
                view.render
                    .cells
                    .entry(view.render.active)
                    .or_default()
                    .previewing = true;
            }
            return true;
        }
        let runs: Vec<_> = view
            .book
            .cells
            .iter()
            .enumerate()
            .filter(|(i, c)| c.kind() == "code" && (all || Some(*i) == index))
            .map(|(_, c)| Run {
                cell: c.data["id"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("uid:{}", c.uid)),
                uid: c.uid,
                version: c.version,
                code: c.source.clone(),
            })
            .collect();
        if runs.is_empty() {
            return false;
        }
        if view.session.kernel().is_some_and(Kernel::busy) {
            view.render.error = "A notebook run is already in progress.".into();
            return false;
        }
        if view.session.changing() {
            view.render.error = "Wait for the kernel's pending changes to finish.".into();
            return false;
        }
        let index = self.documents.active_index();
        if !self.start_notebook_kernel(index, None, ctx) {
            return false;
        }
        let view = self.documents[index].notebook_mut().unwrap();
        match view
            .session
            .kernel_mut()
            .unwrap()
            .run_with_output_budget(runs.clone(), output_budget)
        {
            Ok(()) => {
                view.book.set_output_budget(output_budget);
                for run in runs {
                    view.render.pending_clear.insert(run.uid, run.version);
                }
                view.render.error.clear();
                true
            }
            Err(error) => {
                view.render.error = format!("{error:#}");
                false
            }
        }
    }
    /// Drain kernel events and window-owned shutdowns without blocking. Apply outputs
    /// only to matching cell versions, serialize accepted changes and report cleanup failures.
    pub(super) fn poll_notebooks(&mut self, ctx: &egui::Context) {
        self.poll_notebook_image_copy();
        if let Some(remote) = self
            .workspace
            .as_ref()
            .filter(|w| w.connected)
            .and_then(|w| w.remote.as_ref())
        {
            self.notebook_shutdowns.recover(remote);
        }
        if self.exit_pending() || self.pending.waiting_for_ack() || self.vaults.locking() {
            self.notebook_shutdowns.retry_failed();
        }
        for error in self.notebook_shutdowns.poll() {
            self.abort_lifecycle(error, ctx);
        }
        if self.notebook_shutdowns.running() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let python = self.terminal_python_selection();
        let enabled = self.feature(crate::extensions::Feature::Notebooks);
        let offline = self.workspace.as_ref().is_some_and(|w| !w.connected);
        let mut failure = None;
        let mut restarts = Vec::new();
        for doc in &mut self.documents {
            let Some(mut view) = doc.take_notebook() else {
                continue;
            };
            let previous_error = view.render.error.clone();
            if !enabled
                || offline
                || (view.session.kernel().is_some() && view.session.environment != python)
            {
                view.detach(if offline {
                    "SSH disconnected"
                } else {
                    "Notebook environment changed"
                });
            }
            match view.session.poll_change() {
                Some(session::Change::Waiting) => {
                    ctx.request_repaint_after(Duration::from_millis(100))
                }
                Some(session::Change::Restart(python)) => restarts.push((doc.id, python)),
                Some(session::Change::Failed(error)) => failure = Some(error),
                Some(session::Change::Stopped) | None => {}
            }
            if let Some(kernel) = view.session.kernel_mut() {
                if let Some(path) = &doc.path {
                    kernel.bind_document(path);
                }
                let versions: Vec<_> = view
                    .book
                    .cells
                    .iter()
                    .map(|cell| (cell.uid, cell.version))
                    .collect();
                if kernel.needs_bind(&versions) {
                    kernel.bind(
                        view.book
                            .cells
                            .iter()
                            .map(|cell| Run {
                                uid: cell.uid,
                                version: cell.version,
                                cell: cell.data["id"]
                                    .as_str()
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| format!("uid:{}", cell.uid)),
                                code: cell.source.clone(),
                            })
                            .collect(),
                    );
                }
                kernel.retain_queued(|run| {
                    view.book
                        .cells
                        .iter()
                        .any(|c| c.uid == run.uid && c.version == run.version)
                });
            }
            let events = view
                .session
                .kernel_mut()
                .map(Kernel::poll)
                .unwrap_or_default();
            if let Some(kernel) = view.session.kernel() {
                view.book.set_output_budget(kernel.output_budget);
            }
            let mut changed = false;
            for event in events {
                let result = match event {
                    kernel::Event::Display { display_id, output } => {
                        let targets = view
                            .render
                            .display_ids
                            .get(&display_id)
                            .cloned()
                            .unwrap_or_default();
                        view.book
                            .update_display_outputs(&targets, &output)
                            .map(|uids| {
                                let changed = !uids.is_empty();
                                for uid in uids {
                                    view.prune_pictures(uid);
                                }
                                changed
                            })
                    }
                    kernel::Event::Edits {
                        run,
                        reset,
                        edits,
                        count,
                    } => {
                        use rode_runtime_core::service::OutputEdit;
                        let old_len = view
                            .book
                            .cells
                            .iter()
                            .find(|cell| cell.uid == run.uid)
                            .map_or(0, |cell| cell.outputs().len());
                        let result =
                            view.book
                                .apply_host_edits(run.uid, run.version, reset, &edits, count);
                        if matches!(&result, Ok(true)) {
                            if reset {
                                view.drop_displays(run.uid);
                                view.render.pending_clear.remove(&run.uid);
                            }
                            let mut next = if reset { 0 } else { old_len };
                            for edit in edits {
                                let (index, display) = match edit {
                                    OutputEdit::Append { output } => {
                                        view.render.widgets.connect(&output.value);
                                        let at = next;
                                        next += 1;
                                        (at, output.display)
                                    }
                                    OutputEdit::Replace { index, output } => {
                                        view.render.widgets.connect(&output.value);
                                        for targets in view.render.display_ids.values_mut() {
                                            targets.retain(|(uid, _, old)| {
                                                *uid != run.uid || *old != index
                                            });
                                        }
                                        (index, output.display)
                                    }
                                    OutputEdit::Text { .. } => continue,
                                };
                                if let Some(display) = display {
                                    view.render.display_ids.entry(display).or_default().push((
                                        run.uid,
                                        run.version,
                                        index,
                                    ));
                                }
                            }
                            view.prune_pictures(run.uid);
                        }
                        result
                    }
                    kernel::Event::Ready(info) => {
                        view.render.widgets.ready();
                        if let Some(info) = info.as_object() {
                            if !view.book.data["metadata"]["language_info"].is_object() {
                                view.book.data["metadata"]["language_info"] = json!({});
                            }
                            for (key, value) in info {
                                view.book.data["metadata"]["language_info"][key] = value.clone();
                            }
                            changed = true;
                        }
                        Ok(false)
                    }
                    kernel::Event::Output {
                        run,
                        output,
                        update,
                        display_id,
                    } => {
                        if !view
                            .book
                            .cells
                            .iter()
                            .any(|c| c.uid == run.uid && c.version == run.version)
                        {
                            continue;
                        }
                        if update {
                            let targets = display_id
                                .as_ref()
                                .and_then(|id| view.render.display_ids.get(id))
                                .cloned()
                                .unwrap_or_default();
                            view.book
                                .update_display_outputs(&targets, &output)
                                .map(|uids| {
                                    let changed = !uids.is_empty();
                                    for uid in uids {
                                        view.prune_pictures(uid);
                                    }
                                    changed
                                })
                        } else {
                            view.render.widgets.connect(&output);
                            let mut index = view
                                .book
                                .cells
                                .iter()
                                .find(|c| c.uid == run.uid)
                                .map(|c| c.outputs().len())
                                .unwrap_or(0);
                            let clear =
                                view.render.pending_clear.get(&run.uid) == Some(&run.version);
                            if clear {
                                index = 0;
                            }
                            let result = view.book.apply_output(
                                run.uid,
                                run.version,
                                Some(output),
                                None,
                                clear,
                            );
                            if matches!(&result, Ok(true)) {
                                if clear {
                                    view.render.pending_clear.remove(&run.uid);
                                    view.drop_displays(run.uid);
                                }
                                if let Some(id) = display_id {
                                    view.render.display_ids.entry(id).or_default().push((
                                        run.uid,
                                        run.version,
                                        index,
                                    ));
                                }
                                view.prune_pictures(run.uid);
                            }
                            result
                        }
                    }
                    kernel::Event::Clear(run) => {
                        if !view
                            .book
                            .cells
                            .iter()
                            .any(|c| c.uid == run.uid && c.version == run.version)
                        {
                            continue;
                        }
                        view.drop_displays(run.uid);
                        view.render.pending_clear.remove(&run.uid);
                        view.invalidate_pictures(run.uid);
                        view.book
                            .apply_output(run.uid, run.version, None, None, true)
                    }
                    kernel::Event::Count(run, count) => {
                        let clear = view.render.pending_clear.get(&run.uid) == Some(&run.version);
                        if clear {
                            view.render.pending_clear.remove(&run.uid);
                            view.invalidate_pictures(run.uid);
                            view.drop_displays(run.uid);
                        }
                        view.book
                            .apply_output(run.uid, run.version, None, Some(count), clear)
                    }
                    kernel::Event::Done(run, status) => {
                        view.render.status = if view
                            .book
                            .cells
                            .iter()
                            .any(|c| c.uid == run.uid && c.version == run.version)
                        {
                            format!("Cell finished: {status}")
                        } else {
                            "Cell changed during execution; stale outputs were skipped".into()
                        };
                        Ok(false)
                    }
                    kernel::Event::Error(error) => {
                        view.render.error = error;
                        view.detach("Kernel view ended · Reattach persistent work from Terminals & runtimes");
                        Ok(false)
                    }
                    kernel::Event::Warning(warning) => {
                        view.render.error = warning;
                        Ok(false)
                    }
                };
                match result {
                    Ok(value) => changed |= value,
                    Err(error) => {
                        view.render.error = format!("{error:#}");
                    }
                }
            }
            if changed {
                view.sync(doc);
            }
            if view.session.kernel().is_some_and(Kernel::busy) {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            if !view.render.error.is_empty() && view.render.error != previous_error {
                failure = Some(view.render.error.clone());
            }
            doc.restore_notebook(view);
        }
        for (id, python) in restarts {
            if let Some(index) = self.documents.iter().position(|doc| doc.id == id) {
                self.start_notebook_kernel(index, Some(python), ctx);
            }
        }
        self.report_runtime_failure(failure, ctx);
    }
    fn notebook_picture_jobs(&self, view: &View, jobs: Vec<PictureJob>, ctx: &egui::Context) {
        if jobs.is_empty() {
            return;
        }
        let plan = self.workspace.as_ref().map(|w| w.plan.clone());
        let remote = self.workspace.as_ref().and_then(|w| w.remote.clone());
        let disconnected = self.documents[self.documents.active_index()].is_recovery();
        let budget = self.image_budget.clone();
        let tx = view.render.tx.clone();
        let ctx = ctx.clone();
        let texture_limit = ctx.input(|i| i.max_texture_side);
        let vault_work = self.vaults.work();
        std::thread::spawn(move || {
            let _vault_work = vault_work;
            for job in jobs {
                if job.cancel.load(Ordering::Acquire) {
                    continue;
                }
                let _io = budget.io.lock().unwrap_or_else(|e| e.into_inner());
                let result = (|| -> anyhow::Result<crate::images::Decoded> {
                    let (encoded, path) = if let Some(pair) = job.encoded {
                        pair
                    } else {
                        anyhow::ensure!(
                            !disconnected,
                            "Reconnect or Save As this notebook to load external images."
                        );
                        let request = Request::ReadImage {
                            path: job.path.clone(),
                        };
                        let response = match &remote {
                            Some(r) => r.request_in(&request, plan.as_ref()),
                            None => match &plan {
                                Some(p) => p.local_request(&request),
                                None => files::local(&request),
                            },
                        }?;
                        (
                            response
                                .image
                                .ok_or_else(|| anyhow::anyhow!("No notebook image data"))?,
                            job.path,
                        )
                    };
                    crate::images::decode(&encoded, &path, &budget, texture_limit)
                })()
                .map_err(|e| format!("{e:#}"));
                if !job.cancel.load(Ordering::Acquire) {
                    let _ = tx.send(PictureResult {
                        target: job.target,
                        result,
                    });
                    ctx.request_repaint();
                }
            }
        });
    }
}
#[cfg(test)]
mod pictures_tests;
#[cfg(test)]
mod scroll_tests;
#[cfg(test)]
mod tests;
