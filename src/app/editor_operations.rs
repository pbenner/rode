//! Explicit editor operations admitted after native input, before project transitions.
//!
//! Views retain their widget/replay state. This coordinator owns operations that
//! change a document's presentation or native host; workers never borrow a view.
//! Collection starts before root polling and ends after all native callbacks.
//! Queued operations commit only after ordered source input has been acknowledged.
//! Native source shortcut handoffs keep their own widget acknowledgement boundary.
use super::*;
use std::collections::VecDeque;

const MAX_PENDING: usize = 512;

/// A source location captured by an asynchronous navigation request. Rows and character columns are
/// one-based; the version must still match when selection is applied.
pub(super) struct Position {
    /// One-based logical source row, independent of visual wrapping.
    pub row: usize,
    /// One-based Unicode character column, not a UTF-8 byte or display-cell offset.
    pub column: usize,
    /// Source version that must still match when navigation is applied.
    pub version: u64,
}

/// Initial document content selected at admission time. Notebook and presentation factories create
/// buffers without starting a kernel or renderer.
pub(super) enum Template {
    /// An empty source buffer.
    Source,
    /// A notebook buffer without a running kernel.
    Notebook,
    /// The bundled presentation template without a running renderer.
    Presentation,
}

/// An editor mutation applied at the shared frame boundary. Document IDs retain buffer identity;
/// viewport IDs name presentation owners rather than separate applications.
pub(super) enum Operation {
    /// Reveal an existing document; a position additionally requires its captured version.
    Select {
        /// Stable buffer identity, independent of tab order or owner viewport.
        document: u64,
        position: Option<Position>,
    },
    /// Install an admitted read reply after earlier native edits have completed.
    Opened {
        /// Submitted read key used to release or redirect its pending-open marker.
        path: String,
        response: Box<Response>,
    },
    /// Source parsing changes presentation only after earlier native input is committed.
    NotebookParsed {
        document: u64,
        request: documents::NotebookParse,
        result: Box<Result<crate::notebook::Notebook, String>>,
    },
    /// Transfer the existing buffer to another tab group without copying its state.
    Move {
        document: u64,
        /// Existing editor host, or `None` to allocate a new native editor window.
        destination: Option<egui::ViewportId>,
    },
    /// Allocate an empty editor window without creating project services.
    NewWindow,
    /// Create a buffer in the requested editor, falling back to the root if it has closed.
    Create {
        viewport: egui::ViewportId,
        template: Template,
    },
    /// Return a closing child window's tabs and pending reads to the root editor.
    Return(egui::ViewportId),
}

impl Operation {
    fn workspace_bound(&self) -> bool {
        !matches!(self, Self::NewWindow | Self::Return(_))
    }
}

/// UI-thread owner of the bounded FIFO and input-collection barrier. Entries capture the workspace
/// generation; creating or returning a window remains valid across project replacement.
#[derive(Default)]
pub(super) struct Coordinator {
    /// True until every native viewport has published its frame input.
    collecting: bool,
    /// At most 512 generation/operation pairs; repeated returns for one viewport coalesce.
    pending: VecDeque<(u64, Operation)>,
}
impl Coordinator {
    /// Whether native callbacks are still publishing this frame’s input. Ownership transitions must
    /// wait until collection ends.
    pub(super) fn collecting(&self) -> bool {
        self.collecting
    }
    fn push(&mut self, generation: u64, operation: Operation) -> Result<(), Operation> {
        if let Operation::Return(viewport) = &operation
            && self
                .pending
                .iter()
                .any(|(_, op)| matches!(op, Operation::Return(id) if id == viewport))
        {
            return Ok(());
        }
        if self.pending.len() >= MAX_PENDING {
            return Err(operation);
        }
        self.pending.push_back((generation, operation));
        Ok(())
    }
}

impl EditorApp {
    /// Native editor commands name their host; tool and root menus use the last editor focus.
    pub(super) fn command_editor(&self, ctx: &egui::Context) -> egui::ViewportId {
        let viewport = ctx.viewport_id();
        if viewport != egui::ViewportId::ROOT && self.editors.contains(viewport) {
            viewport
        } else {
            self.focused_editor()
        }
    }

    /// Enter the collection phase before polling workers or rendering any native viewport. Pair
    /// with `finish_editor_frame` after every viewport has published input.
    pub(super) fn begin_editor_frame(&mut self) {
        self.editor_operations.collecting = true;
    }

    /// One commit phase follows every root, tool and editor input callback.
    pub(super) fn finish_editor_frame(&mut self, ctx: &egui::Context) {
        self.editor_operations.collecting = false;
        self.apply_editor_operations(ctx);
        self.advance_guarded_action(ctx);
    }

    /// Queue while native input is being collected or replayed; otherwise execute immediately.
    /// Saturation reports an error and releases the rejected read or parse intent.
    pub(super) fn submit_editor_operation(&mut self, operation: Operation, ctx: &egui::Context) {
        if self.editor_operations.collecting() || self.editor_input_pending(ctx) {
            if let Err(operation) = self
                .editor_operations
                .push(self.workers.generation(), operation)
            {
                match operation {
                    Operation::Opened { path, .. } => {
                        self.documents.finish_open(&path);
                    }
                    Operation::NotebookParsed {
                        document, request, ..
                    } => {
                        if let Some(doc) = self.documents.by_id_mut(document) {
                            doc.finish_notebook_parse(request);
                        }
                    }
                    _ => {}
                }
                self.notify(
                    "Wait for queued editor operations before submitting another action.",
                    true,
                );
            }
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        } else {
            self.execute_editor_operation(operation, ctx);
        }
    }

    /// Drain admitted operations only after every editor input queue is empty. Discard
    /// project-bound entries from older generations before advancing guarded transitions.
    pub(super) fn apply_editor_operations(&mut self, ctx: &egui::Context) {
        if self.editor_operations.collecting() {
            return;
        }
        if self.editor_input_pending(ctx) {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            return;
        }
        while let Some((generation, operation)) = self.editor_operations.pending.pop_front() {
            if operation.workspace_bound() && generation != self.workers.generation() {
                continue;
            }
            self.execute_editor_operation(operation, ctx);
        }
    }

    fn execute_editor_operation(&mut self, operation: Operation, ctx: &egui::Context) {
        match operation {
            Operation::NotebookParsed {
                document,
                request,
                result,
            } => {
                self.notebook_parsed(document, request, *result, ctx);
            }
            Operation::Select { document, position } => {
                if let Some(position) = position {
                    let Some(doc) = self
                        .documents
                        .by_id_mut(document)
                        .filter(|doc| doc.version() == position.version)
                    else {
                        return;
                    };
                    let offset = doc
                        .text
                        .split_inclusive('\n')
                        .take(position.row.saturating_sub(1))
                        .map(|line| line.chars().count())
                        .sum::<usize>()
                        + position.column.saturating_sub(1);
                    doc.selection = Some((offset, offset));
                }
                if self.documents.select(document) {
                    self.reveal_tab(document);
                    if let Some(viewport) = self.documents.owner(document) {
                        self.focus_editor_in(viewport, ctx);
                    }
                }
            }
            Operation::Opened { path, response } => {
                let Some(opening) = self.documents.finish_open(&path) else {
                    return;
                };
                let viewport = opening.viewport;
                let viewport = if self.editors.contains(viewport) {
                    viewport
                } else {
                    egui::ViewportId::ROOT
                };
                let id = self.documents.open_in(
                    viewport,
                    *response,
                    opening.mode,
                    &self.markdown_images,
                    &self.notebook_shutdowns,
                );
                if self.documents.by_id(id).is_some_and(|doc| {
                    crate::languages::detect(doc.path.as_deref())
                        .is_some_and(|language| language.id == "python")
                }) {
                    self.refresh_environment(false, ctx);
                }
                self.status = "File loaded".into();
                // A late read may populate a buffer without replacing a global
                // area. Canonical aliases can resolve to an existing root-owned
                // document even when the read originally targeted another window.
                if self.navigation.accepts_editor_focus()
                    && self.documents.owner(id).is_some_and(|owner| {
                        owner != egui::ViewportId::ROOT
                            || self.presentation.area == areas::Area::Projects
                    })
                {
                    self.execute_editor_operation(
                        Operation::Select {
                            document: id,
                            position: None,
                        },
                        ctx,
                    );
                }
            }
            Operation::Move {
                document,
                destination,
            } => self.transfer_editor_tab(document, destination, ctx),
            Operation::NewWindow => {
                let viewport = self.allocate_editor_window();
                self.focus_editor_in(viewport, ctx);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Operation::Create { viewport, template } => {
                let viewport = if self.editors.contains(viewport) {
                    viewport
                } else {
                    egui::ViewportId::ROOT
                };
                let document = match template {
                    Template::Source => Some(self.documents.new_file_in(viewport)),
                    Template::Notebook => self.new_notebook_in(viewport),
                    Template::Presentation => self.new_marp_in(viewport),
                };
                if let Some(document) = document {
                    self.execute_editor_operation(
                        Operation::Select {
                            document,
                            position: None,
                        },
                        ctx,
                    );
                }
            }
            Operation::Return(viewport) => {
                if viewport != egui::ViewportId::ROOT && self.editors.contains(viewport) {
                    self.reattach_editor(viewport, ctx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_replacement_waits_for_edits_and_rejects_superseded_queued_replies() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        let root = egui::ViewportId::ROOT;
        let first = app.documents.open_in(
            root,
            Response {
                path: "first.txt".into(),
                text: "original".into(),
                ..Default::default()
            },
            documents::OpenMode::Preview,
            &app.markdown_images,
            &app.notebook_shutdowns,
        );
        let queue = |app: &mut EditorApp, path: &str| {
            assert!(
                app.documents
                    .begin_open_in(path.into(), root, documents::OpenMode::Preview)
            );
            app.submit_editor_operation(
                Operation::Opened {
                    path: path.into(),
                    response: Box::new(Response {
                        path: path.into(),
                        ..Default::default()
                    }),
                },
                &ctx,
            );
        };
        app.begin_editor_frame();
        queue(&mut app, "second.txt");
        app.documents
            .by_id_mut(first)
            .unwrap()
            .set_source("same-frame edit".into());
        app.finish_editor_frame(&ctx);
        assert_eq!(app.documents.by_id(first).unwrap().text, "same-frame edit");
        assert_eq!(app.documents.len(), 2);
        app.begin_editor_frame();
        queue(&mut app, "stale.txt");
        queue(&mut app, "latest.txt");
        app.finish_editor_frame(&ctx);
        assert_eq!(app.documents.len(), 2);
        assert_eq!(
            app.documents.active().unwrap().path.as_deref(),
            Some("latest.txt")
        );
        assert!(
            app.documents
                .iter()
                .all(|doc| doc.path.as_deref() != Some("stale.txt"))
        );
        assert!(app.documents.by_id(first).unwrap().dirty());
        app.begin_editor_frame();
        queue(&mut app, "superseded-by-tab-click.txt");
        app.focus_document(first, &ctx);
        app.finish_editor_frame(&ctx);
        assert_eq!(app.documents.len(), 2);
        assert_eq!(app.documents.selected_id(), Some(first));
    }

    #[test]
    fn rejecting_a_parse_completion_releases_only_its_request() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.new_notebook();
        app.toggle_notebook_source(&ctx);
        let document = app.documents[0].id;
        let (request, text) = app.documents[0].begin_notebook_parse().unwrap();
        app.begin_editor_frame();
        for _ in 0..MAX_PENDING {
            app.submit_editor_operation(
                Operation::Select {
                    document,
                    position: None,
                },
                &ctx,
            );
        }
        app.submit_editor_operation(
            Operation::NotebookParsed {
                document,
                request,
                result: Box::new(Ok(crate::notebook::Notebook::parse(&text).unwrap())),
            },
            &ctx,
        );
        let (current, _) = app.documents[0]
            .begin_notebook_parse()
            .expect("Queue rejection left parsing blocked");
        assert_ne!(request, current);
        // Even a second rejected duplicate cannot consume a newly requested parse.
        app.submit_editor_operation(
            Operation::NotebookParsed {
                document,
                request,
                result: Box::new(Err("Old result".into())),
            },
            &ctx,
        );
        assert!(app.documents[0].begin_notebook_parse().is_none());
        app.finish_editor_frame(&ctx);
        assert!(app.documents[0].notebook().unwrap().source_mode());
    }
}
