//! File-result admission precedes all pending-marker cleanup and buffer mutation.
use super::*;

impl EditorApp {
    /// Apply an admitted file-job reply using its operation identity and captured document
    /// versions.
    /// The inbox has already checked workspace generation; opening a buffer is deferred to the
    /// editor coordinator.
    pub(super) fn file_completed(
        &mut self,
        job: Job,
        result: Result<Response, String>,
        ctx: &egui::Context,
    ) {
        match &job {
            Job::Open(path) if !self.documents.open_current(path) => {
                self.documents.finish_open(path);
                return;
            }
            Job::List(_, epoch) if *epoch != self.explorer_state.epoch => return,
            Job::Prepare { token, .. } | Job::StandaloneFile { token, .. }
                if !self.workspace.finish_preparation(*token) =>
            {
                return;
            }
            Job::Reload { id, version }
                if !self
                    .documents
                    .iter()
                    .any(|doc| doc.id == *id && doc.version() == *version) =>
            {
                return;
            }
            Job::Browse { token, path, .. }
                if self.dialog != Dialog::Folder || !self.project_picker.matches(*token, path) =>
            {
                return;
            }
            Job::BrowseFiles { token, path, .. }
                if !file_browser::is_file_dialog(&self.dialog)
                    || !self.file_browser.matches(*token, path) =>
            {
                return;
            }
            Job::BrowseFiles { .. } => self.file_browser.loading = false,
            Job::AgentAttachment { .. }
            | Job::AgentImage { .. }
            | Job::AgentVisualization { .. }
            | Job::ExportImage(_) => {}
            Job::Prepare { .. } | Job::StandaloneFile { .. } => {}
            Job::Browse { .. } => self.project_picker.loading = false,
            Job::List(path, _) => {
                self.explorer_state.loading.remove(path);
            }
            Job::Explorer(_) => self.explorer_state.busy = false,
            Job::Open(path) if result.is_err() => {
                self.documents.finish_open(path);
            }
            Job::Open(_) => {}
            Job::Save { id, .. } | Job::SaveBinary { id, .. } => {
                self.documents.finish_save(*id);
            }
            Job::Reload { id, version } => {
                if let Some(doc) = self
                    .documents
                    .iter_mut()
                    .find(|doc| doc.id == *id && doc.version() == *version)
                {
                    if let Some(image) = doc.image_mut() {
                        image.loading = false;
                    }
                    if let Some(pdf) = doc.pdf_mut() {
                        pdf.reload_failed();
                    }
                    if let Some(view) = doc.spreadsheet_mut() {
                        view.loading = false;
                    }
                }
            }
        }
        if matches!(
            &job,
            Job::List(..)
                | Job::Explorer(_)
                | Job::Open(_)
                | Job::Save { .. }
                | Job::SaveBinary { .. }
                | Job::ExportImage(_)
        ) {
            self.file_browser.invalidate_rows();
        }
        if let Ok(response) = result.as_ref()
            && let Some(Err(error)) = &response.notebook
        {
            self.notify(format!("Notebook: {error} JSON source is available."), true);
        }
        if let Job::Explorer(change) = job {
            self.finish_explorer(change, result, ctx);
            return;
        }
        match result {
            Err(error) => {
                if matches!(&job, Job::Save { .. } | Job::SaveBinary { .. }) {
                    self.abort_lifecycle(error, ctx);
                } else if matches!(&job, Job::ExportImage(_)) {
                    let error = if error.starts_with("Save conflict:") {
                        "Image not saved: the destination already exists. Choose a new filename."
                            .into()
                    } else {
                        error
                    };
                    self.abort_lifecycle(error, ctx);
                } else if let Job::AgentVisualization { token, path, .. } = job {
                    self.agents
                        .visualizations
                        .complete(token, &path, Err(error));
                } else if let Job::AgentImage { token, path } = job {
                    self.agents.images.complete(token, &path, Err(error), ctx);
                } else if let Job::AgentAttachment { token, .. } = job {
                    self.agents.files.finish(token, Err(error));
                } else if matches!(job, Job::Browse { .. }) {
                    self.project_picker.error = Some(error);
                } else if matches!(job, Job::BrowseFiles { .. }) {
                    self.file_browser.error = Some(error);
                    self.file_browser
                        .location
                        .clone_from(&self.file_browser.directory);
                } else {
                    self.notify(error, true);
                }
            }
            Ok(response) => match job {
                Job::AgentVisualization {
                    token,
                    path,
                    network,
                } => {
                    if self.agents.visualizations.pending(token, &path) {
                        let directory = PathBuf::from(&response.path)
                            .parent()
                            .map(|path| path.to_string_lossy().into_owned());
                        let result = self
                            .html_renderer(
                                response.text,
                                &response.path,
                                directory.as_deref(),
                                true,
                                network,
                                ctx,
                            )
                            .map_err(|error| format!("{error:#}"));
                        self.agents.visualizations.complete(token, &path, result);
                    }
                }
                Job::AgentImage { token, path } => {
                    self.agents.images.complete(
                        token,
                        &path,
                        response.preview.ok_or_else(|| "Image data missing".into()),
                        ctx,
                    );
                }
                Job::AgentAttachment { token, .. } => {
                    self.agents.files.finish(
                        token,
                        response
                            .attachment
                            .ok_or_else(|| "Missing attachment contents".into()),
                    );
                    self.agents.focus = true;
                }
                Job::Reload { id, version } => {
                    if let Some(doc) = self
                        .documents
                        .iter_mut()
                        .find(|d| d.id == id && d.version() == version && !d.dirty())
                    {
                        doc.reload(response, &self.markdown_images, &self.notebook_shutdowns);
                    }
                }
                Job::StandaloneFile { path, .. } => {
                    self.open_file_in(path, egui::ViewportId::ROOT, ctx)
                }
                Job::Prepare {
                    token,
                    remote,
                    options,
                    keep_buffers,
                    documents_at_start,
                    open_file,
                    policy,
                    ..
                } => {
                    if matches!(
                        policy,
                        workspace::PreparationPolicy::LocalFallback
                            | workspace::PreparationPolicy::RemoteFallback
                    ) {
                        if keep_buffers
                            && (remote == (policy == workspace::PreparationPolicy::RemoteFallback))
                        {
                            self.commit_fallback(response, remote, ctx);
                        }
                        return;
                    }
                    self.workspace.hold_prepared(
                        token,
                        workspace::Prepared {
                            response,
                            remote,
                            options,
                            open_file,
                            keep_buffers,
                            approved_documents: documents_at_start,
                            policy,
                        },
                    );
                    self.guarded(Action::PreparedProject { id: token }, ctx);
                }
                Job::BrowseFiles { .. } => self.file_browser.loaded(response),
                Job::Browse { options, .. } => {
                    let saved = self.saved_sandbox_for(&response.path, self.project_picker.remote);
                    self.project_picker.loaded(response, &options, saved);
                }
                Job::Explorer(_) => unreachable!("Explorer results are handled above"),
                Job::List(path, _) => {
                    if self.workspace.canonicalize_root(&path, &response.path) {
                        self.explorer_state.expanded.insert(response.path.clone());
                    }
                    self.explorer_state.loaded(path, response);
                }
                Job::Open(path) => {
                    self.submit_editor_operation(
                        editor_operations::Operation::Opened {
                            path,
                            response: Box::new(response),
                        },
                        ctx,
                    );
                }
                Job::ExportImage(_) => {
                    self.notify(format!("Saved image {}", response.path), false);
                    if let Some(root) = self.workspace.as_ref().map(|w| w.root.clone()) {
                        self.list(root, ctx);
                    }
                }
                Job::SaveBinary { id, bytes, .. } => {
                    if let Some(doc) = self.documents.iter_mut().find(|d| d.id == id) {
                        doc.acknowledge_binary_save(response.path, bytes, response.revision);
                        self.status = format!("Saved {}", doc.name());
                    }
                }
                Job::Save { id, text } => {
                    if let Some(doc) = self.documents.iter_mut().find(|d| d.id == id) {
                        doc.saved(response, text);
                        self.status = format!("Saved {}", doc.name());
                    }
                    if self
                        .documents
                        .owner(id)
                        .and_then(|owner| self.documents.selected_in(owner))
                        == Some(id)
                    {
                        self.reveal_tab(id);
                    }
                    if let Some(root) = self.workspace.as_ref().map(|w| w.root.clone()) {
                        self.list(root, ctx);
                    }
                }
            },
        }
    }
}
