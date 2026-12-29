//! Delimited text keeps every value as written; formulas are never evaluated.
use super::*;
mod r_table;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
/// Supported field separators, including quote-aware automatic detection.
pub enum Delimiter {
    /// Detect a consistent separator from the first logical records.
    #[default]
    Auto,
    /// Comma-separated fields.
    Comma,
    /// Semicolon-separated fields, including decimal-comma exports.
    Semicolon,
    /// Tab-separated fields.
    Tab,
    /// Vertical-bar-separated fields.
    Pipe,
    /// One or more spaces or horizontal tabs, with quoted fields kept intact.
    Whitespace,
}
impl Delimiter {
    /// Choices shown by the text-table toolbar.
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::Comma,
        Self::Semicolon,
        Self::Tab,
        Self::Pipe,
        Self::Whitespace,
    ];
    /// Human-readable separator name.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Comma => "Comma",
            Self::Semicolon => "Semicolon",
            Self::Tab => "Tab",
            Self::Pipe => "Pipe",
            Self::Whitespace => "Whitespace",
        }
    }
    fn byte(self) -> u8 {
        match self {
            Self::Auto | Self::Comma => b',',
            Self::Semicolon => b';',
            Self::Tab => b'\t',
            Self::Pipe => b'|',
            Self::Whitespace => b' ',
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
/// Preview interpretation only; changing options never rewrites the source.
pub struct Options {
    /// Field separator, detected independently from data inside quoted fields.
    pub delimiter: Delimiter,
    /// Emphasize the first record without removing it from the table.
    pub header: bool,
    /// R-style quotes, comments and implicit row-name header alignment.
    #[serde(default)]
    pub r_table: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            delimiter: Delimiter::Auto,
            header: true,
            r_table: false,
        }
    }
}

impl Options {
    /// Initial text-table interpretation; manual controls may override it.
    pub fn for_path(path: &str) -> Self {
        match Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("table") => Self {
                delimiter: Delimiter::Whitespace,
                r_table: true,
                ..Self::default()
            },
            Some("tsv") => Self {
                delimiter: Delimiter::Tab,
                ..Self::default()
            },
            _ => Self::default(),
        }
    }
}

/// Recognize source files suitable for a delimited table preview.
pub fn is_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| {
            ["csv", "tsv", "table"]
                .iter()
                .any(|ext| s.eq_ignore_ascii_case(ext))
        })
}

fn reader(bytes: &[u8], delimiter: Delimiter) -> csv::Reader<&[u8]> {
    csv::ReaderBuilder::new()
        .delimiter(delimiter.byte())
        .has_headers(false)
        .flexible(true)
        .from_reader(bytes)
}

fn delimiter_score(widths: &[usize]) -> (usize, usize, usize) {
    let mut counts = BTreeMap::<usize, usize>::new();
    for width in widths {
        if *width > 1 {
            *counts.entry(*width).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .max_by_key(|&(width, count)| (count, width))
        .map_or((0, 0, 0), |(width, count)| {
            (count * 1000 / widths.len().max(1), count, width)
        })
}

fn text_cell(column: u32, text: String, header: bool) -> Cell {
    Cell {
        column,
        numeric: text.parse::<f64>().is_ok(),
        text,
        formula: String::new(),
        bold: header,
        italic: false,
        foreground: None,
        background: None,
        number_format: None,
        link: None,
    }
}

fn detect(bytes: &[u8]) -> Delimiter {
    let mut best = (0, 0, 0);
    let mut selected = Delimiter::Comma;
    for delimiter in [
        Delimiter::Comma,
        Delimiter::Semicolon,
        Delimiter::Tab,
        Delimiter::Pipe,
    ] {
        let widths: Vec<_> = reader(bytes, delimiter)
            .byte_records()
            .take(32)
            .filter_map(Result::ok)
            .map(|row| row.len())
            .collect();
        let score = delimiter_score(&widths);
        if score > best {
            best = score;
            selected = delimiter;
        }
    }
    selected
}

#[derive(Clone, Debug, Serialize, Deserialize)]
/// Byte coordinates captured from the exact source used by the table decoder.
pub struct Source {
    delimiter: u8,
    records: Vec<(u32, u32)>,
    #[serde(default)]
    r_table: bool,
    #[serde(default)]
    row_names: bool,
}

/// One field replacement, ready for the source editor's versioned undo path.
pub struct Replacement {
    /// Original UTF-8 byte range, excluding the field separator and line ending.
    pub range: std::ops::Range<usize>,
    /// Correctly quoted field, including separators for missing ragged cells.
    pub text: String,
}
impl Source {
    /// Concrete separator used to decode this source snapshot.
    pub fn delimiter(&self) -> Delimiter {
        match self.delimiter {
            b';' => Delimiter::Semicolon,
            b'\t' => Delimiter::Tab,
            b'|' => Delimiter::Pipe,
            b' ' => Delimiter::Whitespace,
            _ => Delimiter::Comma,
        }
    }
    /// The blank heading above implicit R row names has no source field.
    pub fn editable(&self, row: u32, column: u32) -> bool {
        (row as usize) < self.records.len()
            && column < 16_384
            && !(self.row_names && row == 0 && column == 0)
    }
    /// Locate one field with the same parser as the reader; leave other bytes intact.
    /// The caller must validate that this index still belongs to the source version.
    pub fn replace(&self, source: &str, row: u32, column: u32, value: &str) -> Result<Replacement> {
        ensure!(
            self.editable(row, column),
            "This cell has no editable table source"
        );
        if self.r_table || self.delimiter == b' ' {
            return r_table::replace(self, source, row, column, value);
        }
        let &(start, end) = self
            .records
            .get(row as usize)
            .context("CSV row no longer exists")?;
        let raw = source
            .get(start as usize..end as usize)
            .context("CSV source changed; reopen the cell editor")?;
        let mut parser = csv_core::ReaderBuilder::new()
            .delimiter(self.delimiter)
            .build();
        let mut output = [0; 4096];
        // The file BOM is handled below. A BOM in a later record is ordinary
        // field data, so disable the row parser's file-start BOM handling.
        parser.read_field(b"\n", &mut output);
        let mut at = if start == 0 && raw.starts_with('\u{feff}') {
            3
        } else {
            0
        };
        while raw
            .as_bytes()
            .get(at)
            .is_some_and(|byte| matches!(byte, b'\r' | b'\n'))
        {
            at += 1;
        }
        let mut first = at;
        let mut field = 0;
        loop {
            let (result, consumed, _) = parser.read_field(&raw.as_bytes()[at..], &mut output);
            at += consumed;
            if let csv_core::ReadFieldResult::Field { record_end } = result {
                let mut last = at;
                if consumed > 0
                    && last > first
                    && (raw.as_bytes()[last - 1] == self.delimiter && !record_end
                        || record_end && matches!(raw.as_bytes()[last - 1], b'\r' | b'\n'))
                {
                    last -= 1;
                    if record_end && last > first && raw.as_bytes()[last - 1] == b'\r' {
                        last -= 1;
                    }
                }
                if field == column || record_end {
                    let range = if field == column {
                        first..last
                    } else {
                        last..last
                    };
                    let quoted = raw.as_bytes().get(first) == Some(&b'"');
                    let mut writer = csv::WriterBuilder::new()
                        .delimiter(self.delimiter)
                        .quote_style(if quoted {
                            csv::QuoteStyle::Always
                        } else {
                            csv::QuoteStyle::Necessary
                        })
                        .from_writer(Vec::new());
                    writer.write_record([value])?;
                    let mut encoded = writer.into_inner()?;
                    ensure!(
                        encoded.pop() == Some(b'\n'),
                        "CSV writer omitted its record terminator"
                    );
                    let mut text = String::new();
                    for _ in field..column {
                        text.push(char::from(self.delimiter));
                    }
                    text.push_str(std::str::from_utf8(&encoded)?);
                    ensure!(
                        source.len() - range.len() + text.len() <= MAX_TEXT,
                        "Edited CSV exceeds the preview's 64 MiB allowance"
                    );
                    return Ok(Replacement {
                        range: start as usize + range.start..start as usize + range.end,
                        text,
                    });
                }
                first = at;
                field += 1;
            } else if result == csv_core::ReadFieldResult::End {
                anyhow::bail!("CSV field no longer exists");
            }
        }
    }
}

pub(super) fn parse(bytes: &[u8], options: Options) -> Result<Workbook> {
    ensure!(
        bytes.len() <= MAX_TEXT,
        "Table source exceeds the 64 MiB preview allowance; edit the source to reduce it"
    );
    if options.r_table || options.delimiter == Delimiter::Whitespace {
        return r_table::parse(
            std::str::from_utf8(bytes).context("Cannot decode table as UTF-8")?,
            options,
        );
    }
    let delimiter = if options.delimiter == Delimiter::Auto {
        detect(bytes)
    } else {
        options.delimiter
    };
    let mut rows = Vec::new();
    let mut count = 0;
    let mut columns = 0;
    let mut row_count = 0;
    let mut records = Vec::new();
    let mut reader = reader(bytes, delimiter);
    let mut record = csv::StringRecord::new();
    while reader
        .read_record(&mut record)
        .context("Cannot decode CSV text")?
    {
        let index = row_count as usize;
        records.push((
            record
                .position()
                .context("CSV record has no source position")?
                .byte() as u32,
            reader.position().byte() as u32,
        ));
        count += record.len();
        ensure!(
            count <= MAX_CELLS,
            "CSV preview exceeds one million fields; the source remains editable"
        );
        ensure!(
            index < 1_048_576 && record.len() <= 16_384,
            "CSV preview exceeds the supported table dimensions"
        );
        row_count = index as u32 + 1;
        columns = columns.max(record.len() as u32);
        let cells = record
            .iter()
            .enumerate()
            .filter(|(_, field)| !field.is_empty())
            .map(|(column, field)| {
                text_cell(
                    column as u32,
                    field.to_owned(),
                    options.header && index == 0,
                )
            })
            .collect::<Vec<_>>();
        if !cells.is_empty() {
            rows.push(Row {
                index: index as u32,
                cells,
            });
        }
    }
    Ok(Workbook {
        delimited: Some(Source {
            delimiter: delimiter.byte(),
            records,
            r_table: false,
            row_names: false,
        }),
        sheets: vec![Sheet {
            name: "Data".into(),
            rows: row_count,
            columns,
            data: rows,
            error: None,
        }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn edited(source: &str, row: u32, column: u32, value: &str) -> String {
        let book = parse(source.as_bytes(), Options::default()).unwrap();
        let replacement = book
            .delimited
            .as_ref()
            .unwrap()
            .replace(source, row, column, value)
            .unwrap();
        let mut result = source.to_owned();
        result.replace_range(replacement.range, &replacement.text);
        result
    }
    #[test]
    fn cell_edits_preserve_unrelated_bytes_bom_line_endings_and_ragged_rows() {
        let source = "\u{feff}\r\nname;amount;note\r\n\"α;β\";00123;\"line one\nline \"\"two\"\"\"\r\nlast\r\n\r\n";
        let changed = edited(source, 1, 1, "new;\"quoted\"\nvalue");
        assert_eq!(
            changed,
            source.replacen("00123", "\"new;\"\"quoted\"\"\nvalue\"", 1)
        );
        assert_eq!(
            edited(source, 0, 0, "title"),
            source.replacen("name", "title", 1)
        );
        assert_eq!(
            edited(source, 2, 2, "added"),
            source.replacen("last\r\n", "last;;added\r\n", 1)
        );
        for source in [
            "a,b\n1,2",
            "a,b\r\n1,2\r\n",
            "a,b\r1,2\r",
            "a,b\n\n1,2\n",
            "\u{feff}a,b\n1,2\n",
        ] {
            assert_eq!(
                edited(source, 1, 1, "new"),
                source.replacen("1,2", "1,new", 1)
            );
        }
        assert_eq!(edited("a,b\n1,\n", 1, 1, "x"), "a,b\n1,x\n");
        assert_eq!(edited("a,b\n1,2\n", 1, 1, ""), "a,b\n1,\"\"\n");
        assert_eq!(edited("a,b\n1,\"2\"\n", 1, 1, "3"), "a,b\n1,\"3\"\n");
        for source in ["a\tb\n1\t2\n", "a|b\n1|2\n"] {
            assert_eq!(edited(source, 1, 1, "new"), source.replacen('2', "new", 1));
        }
        let source = "a,b,c\n\u{feff}\"one,two\",last\n";
        assert_eq!(
            edited(source, 1, 2, "new"),
            source.replacen("last", "new", 1)
        );
    }
    #[test]
    fn quoted_fields_unicode_newlines_empty_cells_and_formula_text_are_preserved() {
        let book = parse("\u{feff}name,value,note\r\n\"α,β\",00123,\"line one\nline \"\"two\"\"\"\r\n,,\r\nlast,=SUM(A1:A2),end".as_bytes(), Options::default()).unwrap();
        let sheet = &book.sheets[0];
        assert_eq!((sheet.rows, sheet.columns), (4, 3));
        assert_eq!(sheet.cell(0, 0).unwrap().text, "name");
        assert!(sheet.cell(0, 0).unwrap().bold);
        assert_eq!(sheet.cell(1, 0).unwrap().text, "α,β");
        assert_eq!(sheet.cell(1, 1).unwrap().text, "00123");
        assert_eq!(sheet.cell(1, 2).unwrap().text, "line one\nline \"two\"");
        assert!(sheet.cell(2, 0).is_none());
        assert_eq!(sheet.cell(3, 1).unwrap().text, "=SUM(A1:A2)");
        assert!(sheet.cell(3, 1).unwrap().formula.is_empty());
    }
    #[test]
    fn detection_handles_separators_quoted_delimiters_and_ragged_rows() {
        for delimiter in [
            Delimiter::Comma,
            Delimiter::Semicolon,
            Delimiter::Tab,
            Delimiter::Pipe,
        ] {
            let source = format!(
                "name{0}amount{0}note\nfirst{0}1,23{0}\"a,b;c|d\"\n",
                char::from(delimiter.byte())
            );
            assert_eq!(detect(source.as_bytes()), delimiter);
        }
        let book = parse(b"a;b\n1;2;3\n4", Options::default()).unwrap();
        assert_eq!((book.sheets[0].rows, book.sheets[0].columns), (3, 3));
        let book = parse(
            b"a;b\n1;2",
            Options {
                delimiter: Delimiter::Comma,
                header: false,
                ..Options::default()
            },
        )
        .unwrap();
        assert_eq!(book.sheets[0].columns, 1);
        assert!(!book.sheets[0].cell(0, 0).unwrap().bold);
        assert_eq!(parse(b"", Options::default()).unwrap().sheets[0].rows, 0);
        assert!(parse(b"a,\xff", Options::default()).is_err());
        assert!(
            parse(
                ",".repeat(16_384).as_bytes(),
                Options {
                    delimiter: Delimiter::Comma,
                    ..Options::default()
                }
            )
            .is_err()
        );
    }
}
