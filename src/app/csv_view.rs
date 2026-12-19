//! A text table is a disposable interpretation of a source buffer. Decoder jobs
//! belong to this view, so replacement or cancellation cannot publish stale data.
use super::*;
use crate::spreadsheet::{
    self,
    delimited::{Delimiter, Options},
};

struct Decode {
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<anyhow::Result<spreadsheet::Loaded>>,
}
struct CellEdit {
    cell: (u32, u32),
    version: u64,
    options: Options,
    text: String,
    error: String,
    composing: bool,
}
impl Drop for Decode {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
pub(super) struct View {
    pub showing: bool,
    options: Options,
    key: Option<(u64, Options)>,
    job: Option<Decode>,
    grid: Option<Box<spreadsheet_view::View>>,
    error: Option<String>,
    find_focus: bool,
    edit: Option<CellEdit>,
}
impl View {
    fn new(path: &str) -> Self {
        Self {
            showing: true,
            options: Options::for_path(path),
            key: None,
            job: None,
            grid: None,
            error: None,
            find_focus: false,
            edit: None,
        }
    }
    pub fn stop(&mut self) {
        self.showing = false;
        self.job = None;
        self.key = None;
        self.find_focus = false;
        self.edit = None;
        if let Some(grid) = &mut self.grid {
            grid.invalidate();
        }
    }
    pub fn find(&mut self) {
        if let Some(grid) = &mut self.grid {
            grid.find();
        } else {
            self.find_focus = true;
        }
    }
    fn start(
        &mut self,
        version: u64,
        source: String,
        budget: Arc<crate::images::Budget>,
        ctx: &egui::Context,
    ) {
        self.job = None;
        self.error = None;
        let options = self.options;
        self.key = Some((version, options));
        let (send, result) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let loaded = spreadsheet::load_csv(&source, options, &budget, &cancelled);
            if !cancelled.load(Ordering::Acquire) && send.send(loaded).is_ok() {
                wake.request_repaint();
            }
        });
        self.job = Some(Decode { cancel, result });
    }
    fn poll(&mut self) {
        let Some(result) = self
            .job
            .as_ref()
            .and_then(|job| match job.result.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!(
                    "Table decoder stopped before returning a table"
                ))),
                Err(mpsc::TryRecvError::Empty) => None,
            })
        else {
            return;
        };
        self.job = None;
        match result {
            Ok(loaded) => {
                if let Some(grid) = &mut self.grid {
                    grid.replace(loaded);
                } else {
                    self.grid = Some(Box::new(spreadsheet_view::View::new(loaded)));
                }
                if self.find_focus {
                    self.grid.as_mut().unwrap().find();
                    self.find_focus = false;
                }
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }
}

impl EditorApp {
    pub(super) fn toggle_csv(&mut self, ctx: &egui::Context) {
        if !self.feature(crate::extensions::Feature::Spreadsheets) {
            self.notify("Enable Spreadsheet previews in Extensions.", false);
            return;
        }
        let Some(doc) = self.documents.active_mut() else {
            return;
        };
        let path = doc.display_path().unwrap_or_default().to_owned();
        let Some(views) = doc.source_views_mut() else {
            return;
        };
        let showing = views.csv.as_ref().is_none_or(|view| !view.showing);
        let view = views.csv.get_or_insert_with(|| View::new(&path));
        view.showing = showing;
        if !view.showing {
            view.stop();
            self.focus_editor(ctx);
        }
    }
    pub(super) fn csv_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> bool {
        if !self.feature(crate::extensions::Feature::Spreadsheets) {
            return false;
        }
        let Some(doc) = self.documents.active() else {
            return false;
        };
        let path = doc.display_path().unwrap_or_default().to_owned();
        if !spreadsheet::delimited::is_path(&path) || doc.is_preview() {
            return false;
        }
        let views = self
            .documents
            .active_mut()
            .unwrap()
            .source_views_mut()
            .unwrap();
        let view = views.csv.get_or_insert_with(|| View::new(&path));
        let mut edit = false;
        ui.horizontal_wrapped(|ui| {
            let response = keyboard::selectable_label(ui, !view.showing, "Edit");
            ui_probe::button(ui, "csv-edit", &response);
            if response.clicked() {
                keyboard::consume_activation(&response);
                view.stop();
                edit = true;
            }
            let response = keyboard::selectable_label(ui, view.showing, "Preview");
            ui_probe::button(ui, "csv-show", &response);
            if response.clicked() {
                keyboard::consume_activation(&response);
                view.showing = true;
            }
            if view.showing {
                ui.label("Separator");
                let menu = egui::ComboBox::from_id_salt("csv-delimiter")
                    .selected_text(view.options.delimiter.label())
                    .width(100.)
                    .show_ui(ui, |ui| {
                        for delimiter in Delimiter::ALL {
                            let response = ui.selectable_value(
                                &mut view.options.delimiter,
                                delimiter,
                                delimiter.label(),
                            );
                            ui_probe::button(
                                ui,
                                &format!("csv-delimiter:{}", delimiter.label()),
                                &response,
                            );
                        }
                    });
                ui_probe::button(ui, "csv-delimiter", &menu.response);
                let header = keyboard::checkbox(ui, &mut view.options.header, "Header row");
                ui_probe::button(ui, "csv-header", &header);
                if Options::for_path(&path).r_table || view.options.r_table || view.options.delimiter == Delimiter::Whitespace {
                    let syntax = keyboard::checkbox(ui, &mut view.options.r_table, "R syntax")
                        .on_hover_text("Read R quotes, backslash escapes and # comments; align an omitted row-name heading.");
                    ui_probe::button(ui, "table-r-syntax", &syntax);
                }
                let refresh = keyboard::button(ui, "Refresh").on_hover_text(
                    "Rebuild the table from the current text, including unsaved edits.",
                );
                ui_probe::button(ui, "csv-refresh", &refresh);
                if refresh.clicked() {
                    view.key = None;
                }
            }
        });
        if edit {
            self.focus_editor(ctx);
        }
        if !self.documents.active().unwrap().csv().unwrap().showing {
            return false;
        }
        let doc = self.documents.active().unwrap();
        let version = doc.version();
        let view = doc.csv().unwrap();
        if view.key != Some((version, view.options)) {
            let source = doc.text.clone();
            self.documents
                .active_mut()
                .unwrap()
                .csv_mut()
                .unwrap()
                .start(version, source, self.image_budget.clone(), ctx);
        }
        self.documents
            .active_mut()
            .unwrap()
            .csv_mut()
            .unwrap()
            .poll();
        let view = self.documents.active().unwrap().csv().unwrap();
        let focus = view.job.is_none()
            && view.error.is_none()
            && view.grid.is_some()
            && self.take_editor_focus(ui, ctx).is_some();
        let fullscreen = self.editor.pdf_fullscreen.is_some();
        let doc = self.documents.active_mut().unwrap();
        let id = doc.id;
        let view = doc.csv_mut().unwrap();
        if view.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Loading table…");
            });
            ui_probe::button(ui, "csv-loading", &ui.response());
        } else if let Some(error) = &view.error {
            let message = ui.colored_label(self.themes.active().palette.error, error);
            ui_probe::button(ui, "csv-error", &message);
            ui.label("Use Edit to inspect or change the source.");
        } else if let Some(grid) = &mut view.grid {
            ui_probe::button(ui, "csv-ready", &ui.response());
            let actions = grid.show(
                ui,
                id,
                self.themes.active().palette,
                focus,
                fullscreen,
                spreadsheet_view::Display::Table,
            );
            if actions.fullscreen {
                self.toggle_pdf_fullscreen_in(ctx.viewport_id(), ctx);
            }
            if let Some(redo) = actions.undo {
                self.documents.by_id_mut(id).unwrap().source_undo(ctx, redo);
                self.focus_editor(ctx);
            }
            if let Some(cell) = actions.edit {
                self.edit_csv_cell(id, cell);
            }
        }
        true
    }

    fn edit_csv_cell(&mut self, id: u64, cell: (u32, u32)) {
        let Some(doc) = self.documents.by_id_mut(id) else {
            return;
        };
        let version = doc.version();
        let Some(view) = doc.csv_mut() else {
            return;
        };
        if view.key != Some((version, view.options)) || view.job.is_some() {
            return;
        }
        let Some(text) = view.grid.as_ref().and_then(|grid| grid.cell_value(cell)) else {
            return;
        };
        view.edit = Some(CellEdit {
            cell,
            version,
            options: view.options,
            text,
            error: String::new(),
            composing: false,
        });
        self.set_dialog(Dialog::CsvCell(id));
    }

    pub(super) fn cancel_csv_cell(&mut self, id: u64, ctx: &egui::Context) {
        if let Some(view) = self.documents.by_id_mut(id).and_then(|doc| doc.csv_mut()) {
            view.edit = None;
        }
        self.dialog = Dialog::None;
        self.focus_editor(ctx);
    }

    pub(super) fn csv_cell_dialog(&mut self, id: u64, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(doc) = self.documents.by_id_mut(id) else {
            self.dialog = Dialog::None;
            return;
        };
        let version = doc.version();
        let Some(view) = doc.csv_mut() else {
            self.dialog = Dialog::None;
            return;
        };
        let Some(edit) = &mut view.edit else {
            self.dialog = Dialog::None;
            return;
        };
        let current = edit.version == version
            && view.key == Some((version, edit.options))
            && view.options == edit.options;
        ui.heading(format!(
            "Edit cell {}",
            spreadsheet::address(edit.cell.0, edit.cell.1)
        ));
        let widget = egui::Id::new(("csv-cell-value", id));
        let submit = keyboard::text_shortcuts_allowed(ui, widget, !current, &mut edit.composing)
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::Enter));
        let response = ui.add(
            crate::text_edit::TextEdit::multiline(&mut edit.text)
                .id(widget)
                .desired_width(ui.available_width())
                .desired_rows(6),
        );
        ui_probe::button(ui, "csv-cell-value", &response);
        ui_probe::value(ui, "csv-cell-value-text", &response, &edit.text);
        if self.dialog_focus {
            response.request_focus();
            self.dialog_focus = false;
        }
        ui.weak("Ctrl+Enter applies the value. Escape cancels. Changes stay unsaved until Save.");
        if !current {
            ui.colored_label(
                self.themes.active().palette.error,
                "The source changed while this cell was open. Cancel and reopen it.",
            );
        }
        if !edit.error.is_empty() {
            let error = ui.colored_label(self.themes.active().palette.error, &edit.error);
            ui_probe::button(ui, "csv-cell-error", &error);
        }
        let mut apply = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            let button = ui.add_enabled(current, keyboard::Button::new("Apply"));
            ui_probe::button(ui, "csv-cell-apply", &button);
            apply = button.clicked() || submit && current;
            let button = keyboard::button(ui, "Cancel");
            ui_probe::button(ui, "csv-cell-cancel", &button);
            cancel = button.clicked();
        });
        if cancel {
            self.cancel_csv_cell(id, ctx);
        } else if apply {
            self.apply_csv_cell(id, ctx);
        }
    }

    fn apply_csv_cell(&mut self, id: u64, ctx: &egui::Context) {
        let Some(doc) = self.documents.by_id(id) else {
            return;
        };
        let Some(view) = doc.csv() else {
            return;
        };
        let Some(edit) = &view.edit else {
            return;
        };
        if edit.version != doc.version()
            || view.key != Some((edit.version, edit.options))
            || view.options != edit.options
        {
            return;
        }
        let Some(grid) = &view.grid else {
            return;
        };
        let delimiter = grid.delimiter();
        let result = if grid.cell_value(edit.cell).as_deref() == Some(&edit.text) {
            Ok(None)
        } else {
            grid.cell_replacement(&doc.text, edit.cell, &edit.text)
                .map(Some)
        };
        match result {
            Ok(replacement) => {
                if let Some(replacement) = replacement {
                    let doc = self.documents.by_id_mut(id).unwrap();
                    if let Some(delimiter) = delimiter
                        && doc.csv().unwrap().options.delimiter == Delimiter::Auto
                    {
                        doc.csv_mut().unwrap().options.delimiter = delimiter;
                    }
                    doc.replace_range_undo(ctx, replacement.range, &replacement.text);
                }
                self.cancel_csv_cell(id, ctx);
            }
            Err(error) => {
                self.documents
                    .by_id_mut(id)
                    .unwrap()
                    .csv_mut()
                    .unwrap()
                    .edit
                    .as_mut()
                    .unwrap()
                    .error = format!("{error:#}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_and_save_as_retire_old_source_previews_without_losing_newer_edits() {
        for save_as in [false, true] {
            let images = Arc::new(markdown::Images::default());
            let mut documents = documents::Documents::default();
            let original = "name,value\nfirst,00123\n";
            let id = documents.open(
                files::Response {
                    path: "/project/slides.md".into(),
                    text: original.into(),
                    ..Default::default()
                },
                &images,
                &notebook_view::Shutdowns::default(),
            );
            let doc = documents.by_id_mut(id).unwrap();
            doc.edit_source(|source| source.replace_range(0..4, "code"));
            let text = doc.text.clone();
            let views = doc.source_views_mut().unwrap();
            let mut markdown = markdown::Preview::new(images.clone());
            markdown.showing = true;
            views.markdown = Some(markdown);
            let mut marp = marp_view::View::default();
            marp.showing = true;
            views.marp = Some(marp);
            if save_as {
                doc.acknowledge_save("/project/data.csv".into(), original.into(), "saved".into());
            } else {
                doc.renamed("/project/data.csv".into());
            }
            assert!(doc.markdown().is_none());
            assert!(doc.marp().is_none());
            assert!(doc.source_visible());
            assert!(doc.dirty());
            assert_eq!(doc.text, text);
            doc.source_views_mut().unwrap().csv = Some(View::new("data.csv"));
            if save_as {
                doc.acknowledge_save("/project/data.txt".into(), original.into(), "saved".into());
            } else {
                doc.renamed("/project/data.txt".into());
            }
            assert!(doc.csv().is_none());
            assert!(doc.source_visible());
            assert!(doc.dirty());
            assert_eq!(doc.text, text);
        }
    }

    #[test]
    fn cell_edits_share_source_undo_history_and_restore_saved_state() {
        let images = Arc::new(markdown::Images::default());
        let mut documents = documents::Documents::default();
        let original = "name,value\nα,00123\n";
        let id = documents.open(
            files::Response {
                path: "/project/data.csv".into(),
                text: original.into(),
                ..Default::default()
            },
            &images,
            &notebook_view::Shutdowns::default(),
        );
        let doc = documents.by_id_mut(id).unwrap();
        let ctx = egui::Context::default();
        let start = original.find("00123").unwrap();
        doc.replace_range_undo(&ctx, start..start + 5, "42");
        assert_eq!(&*doc.text, "name,value\nα,42\n");
        assert!(doc.dirty());
        doc.replace_range_undo(&ctx, start..start + 2, "43");
        assert_eq!(&*doc.text, "name,value\nα,43\n");
        doc.source_undo(&ctx, false);
        assert_eq!(&*doc.text, "name,value\nα,42\n");
        doc.source_undo(&ctx, false);
        assert_eq!(&*doc.text, original);
        assert!(!doc.dirty());
        doc.source_undo(&ctx, true);
        assert_eq!(&*doc.text, "name,value\nα,42\n");
        doc.source_undo(&ctx, true);
        assert_eq!(&*doc.text, "name,value\nα,43\n");
        doc.replace_range_undo(&ctx, start..start + 2, "44");
        doc.source_undo(&ctx, true);
        assert_eq!(&*doc.text, "name,value\nα,44\n");
    }

    #[test]
    fn csv_owns_derived_work_while_the_editable_document_keeps_its_source() {
        let images = Arc::new(markdown::Images::default());
        let mut documents = documents::Documents::default();
        let id = documents.open(
            files::Response {
                path: "/project/data.csv".into(),
                text: "name,value\nfirst,00123\n".into(),
                ..Default::default()
            },
            &images,
            &notebook_view::Shutdowns::default(),
        );
        let doc = documents.by_id_mut(id).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let (send, result) = mpsc::sync_channel(1);
        let mut view = View::new("data.csv");
        view.find_focus = true;
        view.job = Some(Decode {
            cancel: cancel.clone(),
            result,
        });
        doc.source_views_mut().unwrap().csv = Some(view);
        assert!(!doc.read_only());
        assert!(!doc.source_visible());
        assert!(doc.fullscreen_reader());
        doc.edit_source(|source| source.replace_range(0..4, "code"));
        let text = doc.text.clone();
        assert!(doc.dirty());
        documents.disable_feature(crate::extensions::Feature::Spreadsheets.id());
        assert!(cancel.load(Ordering::Acquire));
        assert!(send.send(Err(anyhow::anyhow!("late result"))).is_err());
        let doc = documents.by_id_mut(id).unwrap();
        assert!(!doc.csv().unwrap().find_focus);
        assert_eq!(doc.text, text);
        assert!(doc.source_visible());
        assert!(!doc.read_only());
        assert!(doc.dirty());
        doc.csv_mut().unwrap().showing = true;
        doc.renamed("/project/data.txt".into());
        assert!(doc.csv().is_none());
        assert!(doc.source_visible());
        assert_eq!(doc.text, text);
    }
}
