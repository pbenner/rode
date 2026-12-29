//! Native workbook and CSV snapshots. Parsing runs in a bounded desktop helper;
//! project hosts transfer original bytes and never need Office software.
use anyhow::{Context, Result, ensure};
use calamine::{Data, Reader};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Cursor, path::Path, sync::Arc};

pub mod delimited;
mod worker;
pub use worker::{coordinator, coordinator_csv, load, load_csv};

const MAX_CELLS: usize = 1_000_000;
const MAX_TEXT: usize = 64 * 1024 * 1024;

/// Recognize supported workbook containers without reading the filesystem.
pub fn is_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "xlsx" | "xlsm" | "xls" | "xlsb" | "ods"
            )
        })
}

/// Parsed workbook snapshot shared by the document and its disposable view.
#[derive(Clone, Debug)]
pub struct Loaded {
    /// Immutable worksheet data.
    pub book: Arc<Workbook>,
    _lease: Arc<crate::images::Lease>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
/// Parsed sheets in their original workbook order.
pub struct Workbook {
    /// Named worksheets, including empty sheets and per-sheet errors.
    pub sheets: Vec<Sheet>,
    /// Text-table source coordinates for targeted edits; absent for binary workbooks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delimited: Option<delimited::Source>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
/// Sparse cell data with absolute Excel row and column coordinates.
pub struct Sheet {
    /// Original worksheet name.
    pub name: String,
    /// Extent through the last populated row.
    pub rows: u32,
    /// Extent through the last populated column.
    pub columns: u32,
    /// Nonempty rows sorted by absolute row number.
    pub data: Vec<Row>,
    /// A worksheet-specific decoding failure; other sheets remain usable.
    pub error: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
/// One populated worksheet row.
pub struct Row {
    /// Zero-based absolute row index.
    pub index: u32,
    /// Populated cells sorted by absolute column number.
    pub cells: Vec<Cell>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
/// Cached value, formula and supported static cell formatting.
pub struct Cell {
    /// Zero-based absolute column index.
    pub column: u32,
    /// Display value from the saved workbook, without recalculating formulas.
    pub text: String,
    /// Saved formula without its leading equals sign, or an empty string.
    pub formula: String,
    /// Whether the value should align to the right of its cell.
    pub numeric: bool,
    /// Bold face requested by the workbook style.
    pub bold: bool,
    /// Italic face requested by the workbook style.
    pub italic: bool,
    /// Optional resolved text color as RGB.
    pub foreground: Option<[u8; 3]>,
    /// Optional resolved solid fill as RGB.
    pub background: Option<[u8; 3]>,
    /// Original number format for inspection.
    pub number_format: Option<String>,
    /// External hyperlink destination retained separately from its displayed label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}
impl Cell {
    /// Workbook hyperlinks take precedence over a cell displaying a plain URL.
    pub(crate) fn external_link(&self) -> Option<&str> {
        crate::document_links::external(self.link.as_deref().unwrap_or(&self.text))
    }
}
impl Sheet {
    /// Look up a cell by absolute zero-based coordinates.
    pub fn cell(&self, row: u32, column: u32) -> Option<&Cell> {
        let row = &self.data[self.data.binary_search_by_key(&row, |row| row.index).ok()?];
        Some(
            &row.cells[row
                .cells
                .binary_search_by_key(&column, |cell| cell.column)
                .ok()?],
        )
    }
    /// Iterate populated cells in worksheet order.
    pub fn cells(&self) -> impl Iterator<Item = (u32, &Cell)> {
        self.data
            .iter()
            .flat_map(|row| row.cells.iter().map(move |cell| (row.index, cell)))
    }
}

/// One-based Excel address used by grid headers, navigation and diagnostics.
pub fn address(row: u32, column: u32) -> String {
    let mut name = Vec::new();
    let mut column = column + 1;
    while column > 0 {
        column -= 1;
        name.push(b'A' + (column % 26) as u8);
        column /= 26;
    }
    name.reverse();
    format!("{}{}", String::from_utf8(name).unwrap(), row + 1)
}
/// Parse a valid Excel address into zero-based coordinates.
pub fn parse_address(text: &str) -> Option<(u32, u32)> {
    let text = text.trim().to_ascii_uppercase();
    let split = text.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = text.split_at(split);
    if letters.is_empty() || digits.is_empty() {
        return None;
    }
    let mut column = 0u32;
    for ch in letters.bytes() {
        if !ch.is_ascii_uppercase() {
            return None;
        }
        column = column
            .checked_mul(26)?
            .checked_add(u32::from(ch - b'A') + 1)?;
    }
    let row: u32 = digits.parse().ok()?;
    (row > 0 && row <= 1_048_576 && column <= 16_384)
        .then_some((row.checked_sub(1)?, column.checked_sub(1)?))
}

fn text(data: &Data) -> String {
    match data {
        Data::DateTime(value) if value.is_duration() => value
            .as_duration()
            .map(|value| {
                format!(
                    "{}:{:02}:{:02}",
                    value.num_hours(),
                    value.num_minutes().rem_euclid(60),
                    value.num_seconds().rem_euclid(60)
                )
            })
            .unwrap_or_else(|| data.to_string()),
        Data::DateTime(value) => value
            .as_datetime()
            .map(|value| {
                if value.time().to_string() == "00:00:00" {
                    value.date().to_string()
                } else {
                    value.to_string()
                }
            })
            .unwrap_or_else(|| data.to_string()),
        Data::Bool(value) => if *value { "TRUE" } else { "FALSE" }.into(),
        _ => data.to_string(),
    }
}

/// Expand hyperlink ranges only over populated cells, accounting for repeated
/// target strings before allocating them into the worksheet snapshot.
fn cell_links(
    positions: &BTreeMap<(u32, u32), Option<&Data>>,
    hyperlinks: Vec<calamine::Hyperlink>,
    allowance: usize,
) -> Result<BTreeMap<(u32, u32), String>> {
    let mut links = BTreeMap::new();
    let mut work = 0;
    let mut bytes = 0;
    for hyperlink in hyperlinks {
        let Some(url) = hyperlink
            .target
            .as_deref()
            .and_then(crate::document_links::external)
        else {
            continue;
        };
        for (&(row, column), _) in
            positions.range((hyperlink.range.start.0, 0)..=(hyperlink.range.end.0, u32::MAX))
        {
            work += 1;
            ensure!(
                work <= MAX_CELLS * 4,
                "Worksheet hyperlink ranges exceed the preview allowance"
            );
            if hyperlink.contains(row, column) {
                let old = links.get(&(row, column)).map_or(0, String::len);
                bytes = bytes - old + url.len();
                ensure!(
                    bytes <= allowance,
                    "Workbook text exceeds the 64 MiB preview allowance"
                );
                links.insert((row, column), url.to_owned());
            }
        }
    }
    Ok(links)
}

fn parse(bytes: Vec<u8>) -> Result<Workbook> {
    let mut source = calamine::open_workbook_auto_from_rs(Cursor::new(Arc::<[u8]>::from(bytes)))
        .context("Cannot open workbook: invalid, encrypted or unsupported spreadsheet")?;
    let names = source.sheet_names();
    ensure!(
        !names.is_empty() && names.len() <= 1000,
        "Workbook must contain 1–1,000 worksheets"
    );
    let mut sheets = Vec::new();
    let mut count = 0;
    let mut text_bytes = 0;
    for name in names {
        let hyperlinks = match &mut source {
            calamine::Sheets::Xlsx(book) => book
                .hyperlinks_by_sheet_name(&name)
                .context("Cannot read worksheet hyperlinks")?,
            _ => vec![],
        };
        ensure!(
            hyperlinks.len() <= 10_000,
            "Worksheet has too many hyperlinks"
        );
        let values = match source.worksheet_range(&name) {
            Ok(values) => values,
            Err(error) => {
                sheets.push(Sheet {
                    name,
                    rows: 0,
                    columns: 0,
                    data: vec![],
                    error: Some(error.to_string()),
                });
                continue;
            }
        };
        ensure!(
            values.width().saturating_mul(values.height()) <= MAX_CELLS * 2,
            "Worksheet '{name}' is too large for a preview"
        );
        let formulas = source
            .worksheet_formula(&name)
            .context("Cannot read worksheet formulas")?;
        ensure!(
            formulas.width().saturating_mul(formulas.height()) <= MAX_CELLS * 2,
            "Worksheet '{name}' has too many formula positions"
        );
        let styles = source.worksheet_style(&name).unwrap_or_default();
        let mut positions = BTreeMap::new();
        let (start_row, start_column) = values.start().unwrap_or_default();
        for (row, column, value) in values.used_cells() {
            positions.insert(
                (start_row + row as u32, start_column + column as u32),
                Some(value),
            );
        }
        let (start_row, start_column) = formulas.start().unwrap_or_default();
        for (row, column, _) in formulas.used_cells() {
            positions
                .entry((start_row + row as u32, start_column + column as u32))
                .or_insert(None);
        }
        count += positions.len();
        ensure!(
            count <= MAX_CELLS,
            "Workbook exceeds one million populated cells"
        );
        let mut links = cell_links(&positions, hyperlinks, MAX_TEXT - text_bytes)?;
        let mut rows: BTreeMap<u32, Vec<Cell>> = BTreeMap::new();
        let mut last = (0, 0);
        for ((row, column), value) in positions {
            ensure!(
                row < 1_048_576 && column < 16_384,
                "Worksheet cell is outside Excel's supported grid"
            );
            last.0 = last.0.max(row + 1);
            last.1 = last.1.max(column + 1);
            let formula = formulas
                .get_value((row, column))
                .map(|formula| {
                    formula
                        .strip_prefix("of:=")
                        .or_else(|| formula.strip_prefix("="))
                        .unwrap_or(formula)
                        .to_owned()
                })
                .unwrap_or_default();
            let mut text = value.map(text).unwrap_or_else(|| "No cached result".into());
            let style = styles.get((row, column));
            if let Some(format) = style.and_then(|style| style.number_format.as_ref()) {
                let numeric = match value {
                    Some(Data::Float(value)) => Some(*value),
                    Some(Data::Int(value)) if value.unsigned_abs() <= 9_007_199_254_740_992 => {
                        Some(*value as f64)
                    }
                    _ => None,
                };
                if let Some(value) = numeric
                    && let Ok(formatted) = ssfmt::format_default(value, &format.format_code)
                {
                    text = formatted;
                }
            }
            let font = style.and_then(|style| style.font.as_ref());
            let cell = Cell {
                column,
                text,
                formula,
                numeric: value.is_some_and(|value| {
                    matches!(value, Data::Int(_) | Data::Float(_) | Data::DateTime(_))
                }),
                bold: font.is_some_and(|font| font.weight == calamine::FontWeight::Bold),
                italic: font.is_some_and(|font| font.style == calamine::FontStyle::Italic),
                foreground: font
                    .and_then(|font| font.color)
                    .map(|color| [color.red, color.green, color.blue]),
                background: style
                    .and_then(|style| style.fill.as_ref())
                    .filter(|fill| fill.pattern == calamine::FillPattern::Solid)
                    .and_then(|fill| fill.get_color())
                    .map(|color| [color.red, color.green, color.blue]),
                number_format: style
                    .and_then(|style| style.number_format.as_ref())
                    .map(|format| format.format_code.clone()),
                link: links.remove(&(row, column)),
            };
            text_bytes += cell.text.len()
                + cell.formula.len()
                + cell.number_format.as_ref().map_or(0, String::len)
                + cell.link.as_ref().map_or(0, String::len);
            ensure!(
                text_bytes <= MAX_TEXT,
                "Workbook text exceeds the 64 MiB preview allowance"
            );
            rows.entry(row).or_default().push(cell);
        }
        sheets.push(Sheet {
            name,
            rows: last.0,
            columns: last.1,
            data: rows
                .into_iter()
                .map(|(index, cells)| Row { index, cells })
                .collect(),
            error: None,
        });
    }
    Ok(Workbook {
        sheets,
        delimited: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hyperlink_ranges_account_for_repeated_targets_before_allocating_them() {
        let positions = [((0, 0), None), ((0, 1), None), ((1, 1), None)].into();
        let url = "https://example.com/guide";
        let link = calamine::Hyperlink {
            range: calamine::Dimensions::new((0, 0), (1, 1)),
            target: Some(url.into()),
            location: None,
            displayed_text: None,
            tooltip: None,
        };
        let links =
            cell_links(&positions, vec![link.clone(), link.clone()], url.len() * 3).unwrap();
        assert_eq!(links.len(), 3);
        assert!(links.values().all(|target| target == url));
        assert!(
            cell_links(&positions, vec![link], url.len() * 2)
                .unwrap_err()
                .to_string()
                .contains("preview allowance")
        );
    }

    #[test]
    fn workbook_values_styles_formulas_and_sparse_coordinates_are_preserved() {
        let book = parse(include_bytes!("../tests/fixtures/workbook.xlsx").to_vec()).unwrap();
        assert_eq!(
            book.sheets
                .iter()
                .map(|sheet| sheet.name.as_str())
                .collect::<Vec<_>>(),
            ["Budget λ", "Details", "Empty", "Offset", "Large"]
        );
        let sheet = &book.sheets[0];
        assert_eq!((sheet.rows, sheet.columns), (4, 4));
        assert_eq!(sheet.cell(1, 0).unwrap().text, "Research λ");
        assert_eq!(sheet.cell(1, 1).unwrap().text, "€1,234.50");
        assert_eq!(sheet.cell(1, 2).unwrap().text, "12.50%");
        assert_eq!(sheet.cell(1, 3).unwrap().text, "2024-01-01");
        assert_eq!(sheet.cell(3, 1).unwrap().formula, "SUM(B2:B3)");
        assert_eq!(sheet.cell(3, 1).unwrap().text, "€3,000.00");
        let header = sheet.cell(0, 0).unwrap();
        assert!(header.bold);
        assert_eq!(header.foreground, Some([255, 255, 255]));
        assert_eq!(header.background, Some([36, 87, 160]));
        assert_eq!(sheet.cell(1, 0).unwrap().background, None);
        assert_eq!((book.sheets[2].rows, book.sheets[2].columns), (0, 0));
        assert_eq!(book.sheets[3].cell(2, 1).unwrap().text, "Offset result");
        assert!(book.sheets[3].cell(0, 0).is_none());
        let large = &book.sheets[4];
        assert_eq!(large.rows, 10_000);
        assert_eq!(large.data.len(), 2);
        assert_eq!(large.cell(9_999, 2).unwrap().text, "42");
    }

    #[test]
    fn addresses_and_extensions_reject_invalid_or_out_of_range_input() {
        for (row, col) in [(0, 0), (2, 1), (9, 25), (99, 26), (1_048_575, 16_383)] {
            assert_eq!(parse_address(&address(row, col)), Some((row, col)));
        }
        for value in ["A0", "A1048577", "XFE1", "1A", "A1B", "AAAAA1", ""] {
            assert!(parse_address(value).is_none(), "{value}");
        }
        for path in [
            "report.XLSX",
            "report.xlsm",
            "report.xls",
            "report.xlsb",
            "report.ods",
        ] {
            assert!(is_path(path));
        }
        assert!(!is_path("notes.csv"));
        assert!(parse(b"broken workbook".to_vec()).is_err());
    }
}
