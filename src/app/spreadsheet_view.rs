//! Virtual workbook and CSV grid. Navigation and selection stay with the tab;
//! the document owner handles cell edits, file I/O and decoder lifetimes.
use super::*;
use crate::spreadsheet::{self, Loaded, Sheet};
use anyhow::Context as _;
mod grid;
#[cfg(test)]
use grid::copy_selection;
use grid::{Grid, SheetView, copy_to_clipboard, grid};

type Position = (u32, u32);
type Selection = (Position, Position);

struct Search {
    cancel: Arc<AtomicBool>,
    results: mpsc::Receiver<Vec<(u32, u32)>>,
}
impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
fn matching_cells(sheet: &Sheet, needle: &str, cancel: &AtomicBool) -> Vec<(u32, u32)> {
    let needle: Vec<_> = needle.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return vec![];
    }
    let mut prefix = vec![0; needle.len()];
    for index in 1..needle.len() {
        let mut matched = prefix[index - 1];
        while matched > 0 && needle[index] != needle[matched] {
            matched = prefix[matched - 1];
        }
        if needle[index] == needle[matched] {
            matched += 1;
        }
        prefix[index] = matched;
    }
    let contains = |source: &str| {
        let mut matched = 0;
        for (index, ch) in source.chars().flat_map(char::to_lowercase).enumerate() {
            if index.is_multiple_of(1024) && cancel.load(Ordering::Acquire) {
                return false;
            }
            while matched > 0 && ch != needle[matched] {
                matched = prefix[matched - 1];
            }
            if ch == needle[matched] {
                matched += 1;
            }
            if matched == needle.len() {
                return true;
            }
        }
        false
    };
    let mut matches = vec![];
    for (row, cell) in sheet.cells() {
        if cancel.load(Ordering::Acquire) {
            return vec![];
        }
        if contains(&cell.text) || contains(&cell.formula) {
            matches.push((row, cell.column));
        }
    }
    matches
}

pub(super) struct View {
    loaded: Loaded,
    active: usize,
    sheets: HashMap<String, SheetView>,
    query: String,
    search_key: Option<(usize, String)>,
    search: Option<Search>,
    matches: Vec<(u32, u32)>,
    current: usize,
    find_focus: bool,
    address: String,
    address_composing: bool,
    jump: Option<(u32, u32)>,
    zoom: f32,
    pub loading: bool,
}
#[derive(Default)]
pub(super) struct Actions {
    pub reload: bool,
    pub fullscreen: bool,
    pub edit: Option<Position>,
    pub undo: Option<bool>,
}

#[derive(Clone, Copy)]
pub(super) enum Display {
    Workbook { reload_enabled: bool },
    Table,
}

impl View {
    pub fn cell_value(&self, cell: Position) -> Option<String> {
        let sheet = &self.loaded.book.sheets[self.active];
        (cell.0 < sheet.rows
            && cell.1 < sheet.columns
            && self
                .loaded
                .book
                .delimited
                .as_ref()
                .is_none_or(|source| source.editable(cell.0, cell.1)))
        .then(|| {
            sheet
                .cell(cell.0, cell.1)
                .map(|cell| cell.text.clone())
                .unwrap_or_default()
        })
    }
    pub fn cell_replacement(
        &self,
        source: &str,
        cell: Position,
        value: &str,
    ) -> anyhow::Result<spreadsheet::delimited::Replacement> {
        self.loaded
            .book
            .delimited
            .as_ref()
            .context("This workbook has no editable text-table source")?
            .replace(source, cell.0, cell.1, value)
    }
    pub fn delimiter(&self) -> Option<spreadsheet::delimited::Delimiter> {
        self.loaded
            .book
            .delimited
            .as_ref()
            .map(|source| source.delimiter())
    }
    pub fn new(loaded: Loaded) -> Self {
        Self {
            loaded,
            active: 0,
            sheets: HashMap::new(),
            query: String::new(),
            search_key: None,
            search: None,
            matches: vec![],
            current: 0,
            find_focus: false,
            address: "A1".into(),
            address_composing: false,
            jump: None,
            zoom: 100.,
            loading: false,
        }
    }
    pub fn replace(&mut self, loaded: Loaded) {
        let name = &self.loaded.book.sheets[self.active].name;
        self.active = loaded
            .book
            .sheets
            .iter()
            .position(|sheet| sheet.name == *name)
            .unwrap_or(0);
        self.loaded = loaded;
        self.invalidate();
        self.sheets.retain(|name, _| {
            self.loaded
                .book
                .sheets
                .iter()
                .any(|sheet| &sheet.name == name)
        });
        for sheet in &self.loaded.book.sheets {
            if let Some(view) = self.sheets.get_mut(&sheet.name) {
                view.selected = view.selected.filter(|(a, b)| {
                    a.0 < sheet.rows
                        && b.0 < sheet.rows
                        && a.1 < sheet.columns
                        && b.1 < sheet.columns
                });
            }
        }
    }
    pub fn invalidate(&mut self) {
        self.loading = false;
        self.search_key = None;
        self.search = None;
        self.matches.clear();
        self.current = 0;
        self.jump = None;
    }
    pub fn find(&mut self) {
        self.find_focus = true;
    }
    fn select(&mut self, cell: (u32, u32)) {
        let name = self.loaded.book.sheets[self.active].name.clone();
        self.sheets.entry(name).or_default().selected = Some((cell, cell));
        self.address = spreadsheet::address(cell.0, cell.1);
        self.jump = Some(cell);
    }
    fn search(&mut self, ctx: &egui::Context) {
        let key = (self.active, self.query.clone());
        if self.search_key.as_ref() == Some(&key) {
            if let Some(matches) = self
                .search
                .as_ref()
                .and_then(|search| search.results.try_recv().ok())
            {
                self.matches = matches;
                self.search = None;
                if let Some(cell) = self.matches.first().copied() {
                    self.select(cell);
                }
            }
            return;
        }
        self.matches.clear();
        self.current = 0;
        self.search = None;
        if !self.query.is_empty() {
            let loaded = self.loaded.clone();
            let sheet = self.active;
            let needle = self.query.clone();
            let context = ctx.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            let cancelled = cancel.clone();
            let (send, results) = mpsc::channel();
            std::thread::spawn(move || {
                let matches = matching_cells(&loaded.book.sheets[sheet], &needle, &cancelled);
                if !cancelled.load(Ordering::Acquire) && send.send(matches).is_ok() {
                    context.request_repaint();
                }
            });
            self.search = Some(Search { cancel, results });
        }
        self.search_key = Some(key);
    }
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        id: u64,
        palette: theme::Palette,
        focus: bool,
        fullscreen: bool,
        display: Display,
    ) -> Actions {
        let mut actions = Actions::default();
        let book = self.loaded.book.clone();
        let sheet = &book.sheets[self.active];
        let selected_cell = self
            .sheets
            .get(&sheet.name)
            .and_then(|state| state.selected.map(|(_, cell)| cell))
            .filter(|cell| {
                book.delimited
                    .as_ref()
                    .is_none_or(|source| source.editable(cell.0, cell.1))
            });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(if matches!(display, Display::Table) {
                    "Table"
                } else {
                    "Spreadsheet"
                })
                .strong(),
            );
            let kind = ui
                .label(palette.tag(if matches!(display, Display::Table) {
                    "Editable"
                } else {
                    "Read-only"
                }))
                .on_hover_text(if matches!(display, Display::Table) {
                    "Double-click a cell, or select it and press F2, to edit its value."
                } else {
                    "Workbook previews do not modify the source file."
                });
            ui_probe::button(ui, "spreadsheet-preview", &kind);
            ui.label(palette.tag(format!("{} rows · {} columns", sheet.rows, sheet.columns)));
            if matches!(display, Display::Table) {
                let edit = ui.add_enabled(
                    selected_cell.is_some(),
                    crate::keyboard::Button::new("Edit cell…"),
                );
                ui_probe::button(ui, "csv-edit-cell", &edit);
                if edit.clicked() {
                    crate::keyboard::consume_activation(&edit);
                    actions.edit = selected_cell;
                }
            }
            if let Display::Workbook { reload_enabled } = display {
                let reload = ui.add_enabled(
                    reload_enabled && !self.loading,
                    crate::keyboard::Button::new("Reload"),
                );
                ui_probe::button(ui, "spreadsheet-reload", &reload);
                actions.reload = reload.clicked();
            }
            if self.loading {
                ui.spinner();
            }
            let fullscreen = crate::keyboard::button(
                ui,
                if fullscreen {
                    "Exit fullscreen"
                } else {
                    "Fullscreen"
                },
            );
            ui_probe::button(ui, "spreadsheet-fullscreen-toggle", &fullscreen);
            actions.fullscreen = fullscreen.clicked();
            let zoom = ui.add(crate::keyboard::named(
                "Spreadsheet zoom",
                egui::DragValue::new(&mut self.zoom)
                    .range(50.0..=200.0)
                    .suffix("%"),
            ));
            ui_probe::button(ui, "spreadsheet-zoom", &zoom);
        });
        ui.horizontal_wrapped(|ui| {
            let address_id = egui::Id::new(("spreadsheet-address", id));
            let submit =
                crate::keyboard::text_submit(ui, address_id, false, &mut self.address_composing);
            let address = ui.add(crate::keyboard::named(
                "Go to cell",
                crate::text_edit::TextEdit::singleline(&mut self.address)
                    .id(address_id)
                    .desired_width(80.)
                    .char_limit(16),
            ));
            ui_probe::button(ui, "spreadsheet-address", &address);
            let go = crate::keyboard::button(ui, "Go");
            ui_probe::button(ui, "spreadsheet-go", &go);
            if (go.clicked() || submit)
                && let Some(cell) = spreadsheet::parse_address(&self.address)
                    .filter(|&(row, col)| row < sheet.rows && col < sheet.columns)
            {
                self.select(cell);
            }
            let find = ui.add(crate::keyboard::named(
                "Find in sheet",
                crate::text_edit::TextEdit::singleline(&mut self.query)
                    .desired_width(180.)
                    .hint_text("Find in sheet…")
                    .char_limit(1024),
            ));
            ui_probe::button(ui, "spreadsheet-find", &find);
            if self.find_focus {
                find.request_focus();
                self.find_focus = false;
            }
            self.search(ui.ctx());
            for (name, delta) in [("Previous", -1isize), ("Next", 1)] {
                let button =
                    ui.add_enabled(!self.matches.is_empty(), crate::keyboard::Button::new(name));
                ui_probe::button(
                    ui,
                    &format!("spreadsheet-find-{}", name.to_lowercase()),
                    &button,
                );
                if button.clicked() {
                    self.current = (self.current as isize + delta)
                        .rem_euclid(self.matches.len() as isize)
                        as usize;
                    self.select(self.matches[self.current]);
                }
            }
            if !self.query.is_empty() {
                let count = ui.label(format!(
                    "{} / {}",
                    if self.matches.is_empty() {
                        0
                    } else {
                        self.current + 1
                    },
                    self.matches.len()
                ));
                ui_probe::button(
                    ui,
                    &format!("spreadsheet-matches:{}", self.matches.len()),
                    &count,
                );
            }
        });
        let state = self.sheets.entry(sheet.name.clone()).or_default();
        let selected = state
            .selected
            .map(|(_, end)| end)
            .and_then(|(row, col)| sheet.cell(row, col));
        let value = selected
            .map(|cell| {
                if cell.formula.is_empty() {
                    cell.text.chars().take(32768).collect::<String>()
                } else {
                    format!("={}", cell.formula.chars().take(32768).collect::<String>())
                }
            })
            .unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(if matches!(display, Display::Table) {
                    "Value"
                } else {
                    "fx"
                })
                .monospace()
                .color(palette.muted),
            );
            let width = (ui.available_width() - 140.).max(40.);
            let field = ui.add(
                crate::text_edit::TextEdit::singleline(&mut value.as_str()).desired_width(width),
            );
            ui_probe::button(ui, "spreadsheet-formula", &field);
            ui_probe::value(ui, "spreadsheet-formula-value", &field, &value);
            let copy = ui.add_enabled(
                state.selected.is_some(),
                crate::keyboard::Button::new("Copy selection"),
            );
            ui_probe::button(ui, "spreadsheet-copy", &copy);
            if copy.clicked() {
                copy_to_clipboard(ui, sheet, state);
            }
        });
        if !state.feedback.is_empty() {
            ui.colored_label(palette.error, &state.feedback);
        }
        let grid_height = (ui.available_height()
            - if matches!(display, Display::Table) {
                8.
            } else {
                44.
            })
        .max(30.);
        if let Some(error) = &sheet.error {
            ui.colored_label(palette.error, error);
        } else if sheet.rows == 0 {
            ui.label("This worksheet is empty.");
        } else {
            grid(
                ui,
                sheet,
                state,
                Grid {
                    id,
                    zoom: self.zoom / 100.,
                    height: grid_height,
                    jump: self.jump.take(),
                    focus,
                    palette,
                    source: if matches!(display, Display::Table) {
                        book.delimited.as_ref()
                    } else {
                        None
                    },
                },
                &mut actions,
            );
        }
        if !ui
            .ctx()
            .memory(|memory| memory.has_focus(egui::Id::new(("spreadsheet-address", id))))
            && let Some((_, cell)) = state.selected
        {
            self.address = spreadsheet::address(cell.0, cell.1);
        }
        if matches!(display, Display::Workbook { .. }) {
            ui.separator();
            egui::ScrollArea::horizontal()
                .id_salt((id, "sheet-tabs"))
                .max_height(32.)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (index, sheet) in book.sheets.iter().enumerate() {
                            let button = ui.add(
                                crate::keyboard::Button::new(&sheet.name)
                                    .selected(self.active == index),
                            );
                            ui_probe::value(ui, "spreadsheet-sheet", &button, &sheet.name);
                            if button.clicked() {
                                self.active = index;
                                self.search_key = None;
                                self.address = "A1".into();
                            }
                        }
                    });
                });
        }
        actions
    }
}

impl EditorApp {
    fn spreadsheet_reload_allowed(&self) -> bool {
        !self.vaults.locking()
            && !self.workspace.preparing()
            && self
                .workspace
                .as_ref()
                .is_none_or(|workspace| workspace.ready)
    }
    pub(super) fn reload_spreadsheet(&mut self, id: u64, ctx: &egui::Context) {
        if !self.spreadsheet_reload_allowed()
            || !self.feature(crate::extensions::Feature::Spreadsheets)
        {
            return;
        }
        let Some(doc) = self.documents.iter_mut().find(|doc| doc.id == id) else {
            return;
        };
        let Some(path) = doc.path.clone() else {
            return;
        };
        let Some(view) = doc.spreadsheet_mut().filter(|view| !view.loading) else {
            return;
        };
        view.loading = true;
        let version = doc.begin_preview_reload();
        self.dispatch(
            Request::ReadBinary { path },
            Job::Reload { id, version },
            ctx,
        );
    }
    pub(super) fn spreadsheet_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> bool {
        if self
            .documents
            .active()
            .and_then(|doc| doc.spreadsheet())
            .is_none()
        {
            return false;
        }
        let focus = self.take_editor_focus(ui, ctx).is_some();
        let fullscreen = self.editor.pdf_fullscreen.is_some();
        let reload_enabled = self.spreadsheet_reload_allowed()
            && self
                .documents
                .active()
                .is_some_and(|doc| doc.path.is_some());
        let doc = self.documents.active_mut().unwrap();
        let id = doc.id;
        let actions = doc.spreadsheet_mut().unwrap().show(
            ui,
            id,
            self.themes.active().palette,
            focus,
            fullscreen,
            Display::Workbook { reload_enabled },
        );
        if actions.reload {
            self.reload_spreadsheet(id, ctx);
        }
        if actions.fullscreen {
            self.toggle_pdf_fullscreen_in(ctx.viewport_id(), ctx);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};

    fn loaded() -> Loaded {
        spreadsheet::load(
            &STANDARD.encode(include_bytes!("../../tests/fixtures/workbook.xlsx")),
            &Arc::new(crate::images::Budget::default()),
            &AtomicBool::new(false),
        )
        .unwrap()
    }

    #[test]
    fn selection_copy_search_and_reload_keep_sheet_identity() {
        let mut view = View::new(loaded());
        view.select((1, 1));
        assert_eq!(
            copy_selection(
                &view.loaded.book.sheets[0],
                view.sheets["Budget λ"].selected
            )
            .unwrap(),
            "€1,234.50"
        );
        let details = &view.loaded.book.sheets[1];
        assert_eq!(
            copy_selection(details, Some(((1, 0), (1, 0)))).unwrap(),
            "\"A value with\na newline\tand a tab\""
        );
        assert_eq!(
            matching_cells(
                &view.loaded.book.sheets[0],
                "research",
                &AtomicBool::new(false)
            ),
            [(1, 0)]
        );
        view.active = 3;
        view.replace(loaded());
        assert_eq!(view.loaded.book.sheets[view.active].name, "Offset");
        assert!(!view.loading);
        assert!(view.jump.is_none());
    }

    #[test]
    fn disabling_spreadsheets_cancels_search_without_discarding_the_read_only_snapshot() {
        let images = Arc::new(markdown::Images::default());
        let shutdowns = notebook_view::Shutdowns::default();
        let mut documents = documents::Documents::default();
        let id = documents.open(
            files::Response {
                path: "workbook.xlsx".into(),
                spreadsheet: Some(loaded()),
                ..Default::default()
            },
            &images,
            &shutdowns,
        );
        let view = documents.by_id_mut(id).unwrap().spreadsheet_mut().unwrap();
        view.query = "Research".into();
        view.search(&egui::Context::default());
        let cancel = view.search.as_ref().unwrap().cancel.clone();
        let snapshot = view.loaded.book.clone();
        documents.disable_feature(crate::extensions::Feature::Spreadsheets.id());
        assert!(cancel.load(Ordering::Acquire));
        let doc = documents.by_id(id).unwrap();
        assert!(doc.read_only());
        let view = doc.spreadsheet().unwrap();
        assert!(view.search.is_none());
        assert!(Arc::ptr_eq(&snapshot, &view.loaded.book));
    }

    #[test]
    fn virtual_grid_fits_small_windows_and_only_registers_visible_cells() {
        let ctx = egui::Context::default();
        let mut view = View::new(loaded());
        for display in [
            Display::Workbook {
                reload_enabled: true,
            },
            Display::Table,
        ] {
            for width in [1380., 640., 360.] {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 700.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            view.show(ui, 1, theme::Palette::default(), false, false, display);
                            assert!(
                                ui.min_rect().right() <= width + 1.,
                                "Spreadsheet controls overflow {width}px"
                            );
                        });
                    },
                );
            }
        }
        view.active = 4;
        view.jump = Some((9999, 2));
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640., 700.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    view.show(
                        ui,
                        1,
                        theme::Palette::default(),
                        false,
                        false,
                        Display::Workbook {
                            reload_enabled: true,
                        },
                    );
                });
            },
        );
        assert!(view.sheets["Large"].scroll.y > 100_000.);
    }
}
