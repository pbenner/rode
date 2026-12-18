//! Mutually exclusive document representations. Source previews are adjuncts
//! of text; they cannot coexist with a binary, image, paged or notebook editor.
use super::*;

/// A parse result identifies one request, not just reusable source contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct NotebookParse {
    sequence: u64,
    version: u64,
}

/// Source buffers remain authoritative while their derived previews are displayed.
#[derive(Default)]
pub(in crate::app) struct SourceViews {
    pub markdown: Option<markdown::Preview>,
    pub html: Option<html_view::View>,
    pub csv: Option<csv_view::View>,
    pub marp: Option<marp_view::View>,
}

/// One primary representation per tab. Large native viewers are boxed so an
/// ordinary source tab does not reserve space for every supported document kind.
pub(super) enum Representation {
    Source(Box<SourceViews>),
    Binary(Box<binary_view::HexView>),
    Image(Box<image_view::ImageView>),
    Paged(Box<pdf_view::PdfView>),
    Spreadsheet(Box<spreadsheet_view::View>),
    /// The empty slot exists only while the UI temporarily borrows the boxed
    /// notebook together with document metadata. Its primary kind stays stable.
    Notebook(Option<Box<notebook_view::View>>),
}

impl Default for Representation {
    fn default() -> Self {
        Self::Source(Box::default())
    }
}

impl Document {
    /// Repeated clicks for the same source share the outstanding parse. Source edits,
    /// context changes and representation replacement cancel its authority.
    pub(in crate::app) fn begin_notebook_parse(&mut self) -> Option<(NotebookParse, String)> {
        if self.notebook_parse.is_some() {
            return None;
        }
        self.notebook_parse_sequence = self.notebook_parse_sequence.wrapping_add(1);
        let request = NotebookParse {
            sequence: self.notebook_parse_sequence,
            version: self.version(),
        };
        self.notebook_parse = Some(request);
        Some((request, self.text.clone()))
    }
    /// Consume exactly one reply; a late or duplicate result cannot stop a newer kernel.
    pub(in crate::app) fn finish_notebook_parse(&mut self, request: NotebookParse) -> bool {
        if self.notebook_parse != Some(request) {
            return false;
        }
        self.notebook_parse = None;
        request.version == self.version() && self.notebook().is_none_or(|view| view.source_mode())
    }
    pub(in crate::app) fn cancel_notebook_parse(&mut self) {
        self.notebook_parse = None;
    }
    fn refresh(&self) -> Option<Refresh> {
        let path = self.path.clone()?;
        Some(match &self.view {
            Representation::Source(_) => Refresh::Read(Box::new(Request::Read { path })),
            Representation::Notebook(_) => Refresh::Read(Box::new(Request::ReadAuto { path })),
            Representation::Binary(_) => Refresh::Read(Box::new(Request::ReadHex { path })),
            Representation::Image(_) => Refresh::Image,
            Representation::Paged(_) => Refresh::Paged,
            Representation::Spreadsheet(_) => Refresh::Read(Box::new(Request::ReadBinary { path })),
        })
    }
    #[cfg(test)]
    pub(in crate::app) fn set_binary_fixture(&mut self, view: binary_view::HexView) {
        self.view = Representation::Binary(Box::new(view));
    }
    #[cfg(test)]
    pub(in crate::app) fn set_pdf_fixture(&mut self, view: pdf_view::PdfView) {
        self.view = Representation::Paged(Box::new(view));
    }
    #[cfg(test)]
    pub(in crate::app) fn set_image_fixture(&mut self, view: image_view::ImageView) {
        self.view = Representation::Image(Box::new(view));
    }
    pub(in crate::app) fn source_views_mut(&mut self) -> Option<&mut SourceViews> {
        match &mut self.view {
            Representation::Source(views) => Some(views),
            _ => None,
        }
    }
    /// Whether the current document presentation uses the shared fullscreen reader.
    pub(in crate::app) fn fullscreen_reader(&self) -> bool {
        self.pdf().is_some()
            || self.spreadsheet().is_some()
            || self.html().is_some_and(|view| view.showing)
            || self.csv().is_some_and(|view| view.showing)
    }
    pub(in crate::app) fn html(&self) -> Option<&html_view::View> {
        match &self.view {
            Representation::Source(views) => views.html.as_ref(),
            _ => None,
        }
    }
    pub(in crate::app) fn html_mut(&mut self) -> Option<&mut html_view::View> {
        self.source_views_mut()?.html.as_mut()
    }
    pub(in crate::app) fn csv(&self) -> Option<&csv_view::View> {
        match &self.view {
            Representation::Source(views) => views.csv.as_ref(),
            _ => None,
        }
    }
    pub(in crate::app) fn csv_mut(&mut self) -> Option<&mut csv_view::View> {
        self.source_views_mut()?.csv.as_mut()
    }
    pub(in crate::app) fn markdown(&self) -> Option<&markdown::Preview> {
        match &self.view {
            Representation::Source(views) => views.markdown.as_ref(),
            _ => None,
        }
    }
    pub(in crate::app) fn markdown_mut(&mut self) -> Option<&mut markdown::Preview> {
        self.source_views_mut()?.markdown.as_mut()
    }
    pub(in crate::app) fn marp(&self) -> Option<&marp_view::View> {
        match &self.view {
            Representation::Source(views) => views.marp.as_ref(),
            _ => None,
        }
    }
    pub(in crate::app) fn marp_mut(&mut self) -> Option<&mut marp_view::View> {
        self.source_views_mut()?.marp.as_mut()
    }
    pub(in crate::app) fn hex(&self) -> Option<&binary_view::HexView> {
        match &self.view {
            Representation::Binary(view) => Some(view),
            _ => None,
        }
    }
    /// Byte mutations still pass through `edit_binary` to publish dirty/version facts.
    pub(super) fn hex_mut(&mut self) -> Option<&mut binary_view::HexView> {
        match &mut self.view {
            Representation::Binary(view) => Some(view),
            _ => None,
        }
    }
    pub(in crate::app) fn image(&self) -> Option<&image_view::ImageView> {
        match &self.view {
            Representation::Image(view) => Some(view),
            _ => None,
        }
    }
    pub(in crate::app) fn image_mut(&mut self) -> Option<&mut image_view::ImageView> {
        match &mut self.view {
            Representation::Image(view) => Some(view),
            _ => None,
        }
    }
    /// Route shared image zoom to the visible image, paged reader or slide preview.
    pub(in crate::app) fn preview_image_mut(&mut self) -> Option<&mut image_view::ImageView> {
        match &mut self.view {
            Representation::Image(view) => Some(view),
            Representation::Paged(view) => Some(&mut view.image),
            Representation::Source(views) => views
                .marp
                .as_mut()
                .filter(|view| view.showing)
                .and_then(|view| view.pdf.as_mut())
                .map(|pdf| &mut pdf.image),
            _ => None,
        }
    }
    pub(in crate::app) fn pdf(&self) -> Option<&pdf_view::PdfView> {
        match &self.view {
            Representation::Paged(view) => Some(view),
            _ => None,
        }
    }
    pub(in crate::app) fn pdf_mut(&mut self) -> Option<&mut pdf_view::PdfView> {
        match &mut self.view {
            Representation::Paged(view) => Some(view),
            _ => None,
        }
    }
    pub(in crate::app) fn spreadsheet(&self) -> Option<&spreadsheet_view::View> {
        match &self.view {
            Representation::Spreadsheet(view) => Some(view),
            _ => None,
        }
    }
    pub(in crate::app) fn spreadsheet_mut(&mut self) -> Option<&mut spreadsheet_view::View> {
        match &mut self.view {
            Representation::Spreadsheet(view) => Some(view),
            _ => None,
        }
    }
    pub(in crate::app) fn notebook(&self) -> Option<&notebook_view::View> {
        match &self.view {
            Representation::Notebook(view) => view.as_deref(),
            _ => None,
        }
    }
    pub(in crate::app) fn notebook_mut(&mut self) -> Option<&mut notebook_view::View> {
        match &mut self.view {
            Representation::Notebook(view) => view.as_deref_mut(),
            _ => None,
        }
    }
    /// Parsed content is replaceable; an existing notebook's execution/lifetime owner is not.
    pub(in crate::app) fn install_notebook(
        &mut self,
        book: crate::notebook::Notebook,
        images: &Arc<markdown::Images>,
        shutdowns: &notebook_view::Shutdowns,
        reason: notebook_view::Replacement,
    ) {
        self.cancel_notebook_parse();
        if let Some(view) = self.notebook_mut() {
            view.replace(book, reason);
        } else {
            assert!(!matches!(self.view, Representation::Notebook(None)));
            self.view = Representation::Notebook(Some(Box::new(notebook_view::View::new(
                book,
                images.clone(),
                shutdowns.clone(),
            ))));
        }
    }
    /// Restore the same temporarily borrowed owner, never replace a live notebook.
    pub(in crate::app) fn restore_notebook(&mut self, view: Box<notebook_view::View>) {
        assert!(matches!(self.view, Representation::Notebook(None)));
        self.view = Representation::Notebook(Some(view));
    }
    #[cfg(test)]
    pub(in crate::app) fn set_notebook_fixture(&mut self, view: notebook_view::View) {
        self.view = Representation::Notebook(Some(Box::new(view)));
    }
    /// Temporarily separate a structured editor from its source/save metadata
    /// while it synchronizes edits. The caller restores it before returning.
    pub(in crate::app) fn take_notebook(&mut self) -> Option<Box<notebook_view::View>> {
        match &mut self.view {
            Representation::Notebook(view) => view.take(),
            _ => None,
        }
    }

    /// Whether source keyboard actions target the visible editor, rather than
    /// a preview or structured notebook. All input routes share this decision.
    pub(in crate::app) fn source_visible(&self) -> bool {
        match &self.view {
            Representation::Source(views) => {
                !views.markdown.as_ref().is_some_and(|view| view.showing)
                    && !views.marp.as_ref().is_some_and(|view| view.showing)
                    && !views.html.as_ref().is_some_and(|view| view.showing)
                    && !views.csv.as_ref().is_some_and(|view| view.showing)
            }
            Representation::Notebook(view) => view.as_ref().is_some_and(|view| view.source_mode()),
            _ => false,
        }
    }

    /// Rendered previews share close/zoom keyboard routing. Binary and notebook
    /// editors retain their own structured input handling.
    pub(in crate::app) fn rendered_preview(&self) -> bool {
        match &self.view {
            Representation::Source(_) => !self.source_visible(),
            Representation::Image(_)
            | Representation::Paged(_)
            | Representation::Spreadsheet(_) => true,
            Representation::Binary(_) | Representation::Notebook(_) => false,
        }
    }

    /// Rendered documents and binary workbooks have no editable source representation.
    pub(in crate::app) fn read_only(&self) -> bool {
        matches!(
            self.view,
            Representation::Image(_) | Representation::Paged(_) | Representation::Spreadsheet(_)
        )
    }

    /// Extension ownership follows the representation, independently of filename
    /// changes or the editor/preview mode currently selected inside that view.
    pub(in crate::app) fn feature(&self) -> Option<crate::extensions::Feature> {
        use crate::extensions::Feature;
        match &self.view {
            Representation::Source(views) => views
                .html
                .as_ref()
                .filter(|v| v.showing)
                .map(|_| Feature::Html)
                .or_else(|| {
                    views
                        .csv
                        .as_ref()
                        .filter(|v| v.showing)
                        .map(|_| Feature::Spreadsheets)
                }),
            Representation::Binary(_) => Some(Feature::Binary),
            Representation::Image(_) => Some(Feature::Images),
            Representation::Paged(_) => self.paged_feature(),
            Representation::Spreadsheet(_) => Some(Feature::Spreadsheets),
            Representation::Notebook(_) => Some(Feature::Notebooks),
        }
    }
}

impl Documents {
    /// Capture refresh intents once per clean, bound, enabled document. Disabled
    /// viewers retain their state rather than being reclassified by a text read.
    pub(in crate::app) fn refreshes(
        &self,
        enabled: impl Fn(crate::extensions::Feature) -> bool,
    ) -> Vec<(u64, u64, Refresh)> {
        self.items
            .iter()
            .filter(|doc| !doc.dirty() && !doc.saving && !doc.preview_loading())
            .filter(|doc| doc.feature().is_none_or(&enabled))
            .filter_map(|doc| Some((doc.id, doc.version(), doc.refresh()?)))
            .collect()
    }
}
