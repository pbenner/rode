//! R's text table conventions, without evaluating R or rewriting surrounding data.
use super::*;
use std::ops::Range;

struct Field {
    value: String,
    span: Range<usize>,
}
struct Record {
    fields: Vec<Field>,
    span: Range<usize>,
}
struct Reader<'a> {
    source: &'a str,
    at: usize,
    delimiter: Delimiter,
    r_table: bool,
}
impl<'a> Reader<'a> {
    fn new(source: &'a str, delimiter: Delimiter, r_table: bool) -> Self {
        Self {
            source,
            at: 0,
            delimiter,
            r_table,
        }
    }
    fn comment(&self, byte: u8) -> bool {
        self.r_table && byte == b'#'
    }
    fn horizontal(&self, byte: u8) -> bool {
        self.delimiter == Delimiter::Whitespace && matches!(byte, b' ' | b'\t')
    }
    fn end_line(&mut self) {
        let bytes = self.source.as_bytes();
        while self.at < bytes.len() && !matches!(bytes[self.at], b'\r' | b'\n') {
            self.at += 1;
        }
    }
    fn record(&mut self) -> Result<Option<Record>> {
        let bytes = self.source.as_bytes();
        loop {
            if self.at == bytes.len() {
                return Ok(None);
            }
            if matches!(bytes[self.at], b'\r' | b'\n') || self.horizontal(bytes[self.at]) {
                self.at += 1;
                continue;
            }
            // R permits indentation before a whole-line comment, including
            // when a concrete separator was selected.
            let first = bytes[self.at..]
                .iter()
                .position(|b| !matches!(b, b' ' | b'\t'))
                .map_or(bytes.len(), |offset| self.at + offset);
            if first < bytes.len() && self.comment(bytes[first]) {
                self.end_line();
                continue;
            }
            break;
        }
        let start = self.at;
        let mut fields = Vec::new();
        loop {
            let field_start = self.at;
            let mut value = Vec::new();
            let mut quote = None;
            while self.at < bytes.len() {
                let byte = bytes[self.at];
                if let Some(mark) = quote {
                    if self.r_table && self.delimiter == Delimiter::Whitespace && byte == b'\\' {
                        self.at += 1;
                        ensure!(self.at < bytes.len(), "Unfinished R table escape");
                        if bytes[self.at] != mark {
                            value.push(b'\\');
                        }
                        value.push(bytes[self.at]);
                        self.at += 1;
                    } else if byte == mark {
                        if !(self.r_table && self.delimiter == Delimiter::Whitespace)
                            && bytes.get(self.at + 1) == Some(&mark)
                        {
                            value.push(mark);
                            self.at += 2;
                        } else {
                            quote = None;
                            self.at += 1;
                            if self.r_table && self.delimiter == Delimiter::Whitespace {
                                break;
                            }
                        }
                    } else {
                        value.push(byte);
                        self.at += 1;
                    }
                } else if (byte == b'"' || self.r_table && byte == b'\'')
                    && (self.delimiter != Delimiter::Whitespace || self.at == field_start)
                {
                    quote = Some(byte);
                    self.at += 1;
                } else if matches!(byte, b'\r' | b'\n')
                    || self.comment(byte)
                    || self.horizontal(byte)
                    || self.delimiter != Delimiter::Whitespace && byte == self.delimiter.byte()
                {
                    break;
                } else {
                    value.push(byte);
                    self.at += 1;
                }
            }
            ensure!(
                quote.is_none(),
                "Unclosed quote in R table record starting at byte {start}"
            );
            fields.push(Field {
                value: String::from_utf8(value)?,
                span: field_start..self.at,
            });
            ensure!(
                fields.len() <= 16_384,
                "Table exceeds the supported column count"
            );
            if self.delimiter == Delimiter::Whitespace {
                while self.at < bytes.len() && self.horizontal(bytes[self.at]) {
                    self.at += 1;
                }
                if self.at < bytes.len()
                    && !matches!(bytes[self.at], b'\r' | b'\n')
                    && !self.comment(bytes[self.at])
                {
                    continue;
                }
            } else if bytes.get(self.at) == Some(&self.delimiter.byte()) {
                self.at += 1;
                continue;
            }
            if self.at < bytes.len() && self.comment(bytes[self.at]) {
                self.end_line();
            }
            return Ok(Some(Record {
                fields,
                span: start..self.at,
            }));
        }
    }
}

fn detect(source: &str, r_table: bool) -> Delimiter {
    let mut best = (0, 0, 0);
    let mut selected = Delimiter::Whitespace;
    for delimiter in [
        Delimiter::Whitespace,
        Delimiter::Comma,
        Delimiter::Semicolon,
        Delimiter::Tab,
        Delimiter::Pipe,
    ] {
        let mut reader = Reader::new(source, delimiter, r_table);
        let mut widths = Vec::new();
        for _ in 0..32 {
            match reader.record() {
                Ok(Some(row)) => widths.push(row.fields.len()),
                _ => break,
            }
        }
        let score = delimiter_score(&widths);
        if score > best {
            best = score;
            selected = delimiter;
        }
    }
    selected
}

pub(super) fn parse(source: &str, options: Options) -> Result<Workbook> {
    let delimiter = if options.delimiter == Delimiter::Auto {
        detect(source, options.r_table)
    } else {
        options.delimiter
    };
    let mut reader = Reader::new(source, delimiter, options.r_table);
    if source.starts_with('\u{feff}') {
        reader.at = 3;
    }
    let mut rows = Vec::new();
    let mut records = Vec::new();
    let mut count = 0;
    let mut columns = 0;
    let mut first_width = 0;
    let mut data_width = None;
    let mut uniform = true;
    while let Some(record) = reader.record()? {
        let index = records.len();
        count += record.fields.len();
        ensure!(
            count <= MAX_CELLS && index < 1_048_576,
            "Table exceeds the supported preview dimensions"
        );
        let width = record.fields.len();
        if index == 0 {
            first_width = width;
        } else if let Some(previous) = data_width {
            uniform &= previous == width;
        } else {
            data_width = Some(width);
        }
        columns = columns.max(width as u32);
        records.push((record.span.start as u32, record.span.end as u32));
        let cells = record
            .fields
            .into_iter()
            .enumerate()
            .filter(|(_, field)| !field.value.is_empty())
            .map(|(column, field)| {
                text_cell(column as u32, field.value, options.header && index == 0)
            })
            .collect::<Vec<_>>();
        if !cells.is_empty() {
            rows.push(Row {
                index: index as u32,
                cells,
            });
        }
    }
    let row_names =
        options.r_table && options.header && uniform && data_width == Some(first_width + 1);
    if row_names && let Some(row) = rows.first_mut().filter(|row| row.index == 0) {
        for cell in &mut row.cells {
            cell.column += 1;
        }
    }
    Ok(Workbook {
        sheets: vec![Sheet {
            name: "Data".into(),
            rows: records.len() as u32,
            columns,
            data: rows,
            error: None,
        }],
        delimited: Some(Source {
            delimiter: delimiter.byte(),
            records,
            r_table: options.r_table,
            row_names,
        }),
    })
}

fn encode(value: &str, original: &str, delimiter: Delimiter, r_table: bool) -> Result<String> {
    ensure!(
        value.len() <= MAX_TEXT,
        "Edited value exceeds the table preview allowance"
    );
    let quote = original
        .as_bytes()
        .first()
        .copied()
        .filter(|c| *c == b'"' || r_table && *c == b'\'');
    // Keep the original quoting when possible, checking the result through
    // the reader before accepting it. R preserves literal backslashes; some
    // whitespace values (e.g. a spaced string ending in one backslash) have no
    // faithful representation under its default quote/escape rules.
    let candidates = [quote, None, Some(b'"'), r_table.then_some(b'\'')];
    for (index, candidate) in candidates.iter().copied().enumerate() {
        if candidates[..index].contains(&candidate) {
            continue;
        }
        let encoded = if let Some(mark) = candidate {
            let mark = char::from(mark);
            let escape = if r_table && delimiter == Delimiter::Whitespace {
                format!("\\{mark}")
            } else {
                format!("{mark}{mark}")
            };
            format!("{mark}{}{mark}", value.replace(mark, &escape))
        } else {
            value.to_owned()
        };
        let mut reader = Reader::new(&encoded, delimiter, r_table);
        if let Ok(Some(record)) = reader.record()
            && record.fields.len() == 1
            && record.fields[0].value == value
            && matches!(reader.record(), Ok(None))
        {
            return Ok(encoded);
        }
    }
    anyhow::bail!(
        "This value cannot be represented with the selected R quoting rules. Edit the source to choose a different table format."
    )
}

pub(super) fn replace(
    index: &Source,
    source: &str,
    row: u32,
    column: u32,
    value: &str,
) -> Result<Replacement> {
    let &(start, end) = index
        .records
        .get(row as usize)
        .context("Table row no longer exists")?;
    let raw = source
        .get(start as usize..end as usize)
        .context("Table source changed; reopen the cell editor")?;
    let record = Reader::new(raw, index.delimiter(), index.r_table)
        .record()?
        .context("Table record no longer exists")?;
    let column = (column - u32::from(index.row_names && row == 0)) as usize;
    let (range, text) = if let Some(field) = record.fields.get(column) {
        (
            field.span.clone(),
            encode(
                value,
                &raw[field.span.clone()],
                index.delimiter(),
                index.r_table,
            )?,
        )
    } else {
        let at = record.fields.last().context("Empty table record")?.span.end;
        let mut text = String::new();
        for missing in record.fields.len()..=column {
            text.push(char::from(index.delimiter));
            if missing == column {
                text.push_str(&encode(value, "", index.delimiter(), index.r_table)?);
            } else if index.delimiter() == Delimiter::Whitespace {
                text.push_str("\"\"");
            }
        }
        (at..at, text)
    };
    ensure!(
        source.len() - range.len() + text.len() <= MAX_TEXT,
        "Edited table exceeds the preview's 64 MiB allowance"
    );
    Ok(Replacement {
        range: start as usize + range.start..start as usize + range.end,
        text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Options {
        Options::for_path("data.table")
    }
    fn edit(source: &str, row: u32, column: u32, value: &str, options: Options) -> String {
        let book = parse(source, options).unwrap();
        let change = book
            .delimited
            .unwrap()
            .replace(source, row, column, value)
            .unwrap();
        let mut edited = source.to_owned();
        edited.replace_range(change.range, &change.text);
        edited
    }

    #[test]
    fn r_whitespace_comments_quotes_row_names_and_literal_values() {
        let source = "\u{feff}# saved by write.table\r\n  \"amount\" \"note\"\r\n\"row α\"\t00123   \"a \\\"quote\\\" # kept\" # trailing\r\n\"row 2\"  NA   'two\nlines'\r\n";
        let book = parse(source, options()).unwrap();
        let sheet = &book.sheets[0];
        assert_eq!((sheet.rows, sheet.columns), (3, 3));
        assert!(sheet.cell(0, 0).is_none());
        assert_eq!(sheet.cell(0, 1).unwrap().text, "amount");
        assert_eq!(sheet.cell(1, 0).unwrap().text, "row α");
        assert_eq!(sheet.cell(1, 1).unwrap().text, "00123");
        assert_eq!(sheet.cell(1, 2).unwrap().text, "a \"quote\" # kept");
        assert_eq!(sheet.cell(2, 1).unwrap().text, "NA");
        assert_eq!(sheet.cell(2, 2).unwrap().text, "two\nlines");
        let index = book.delimited.unwrap();
        assert!(!index.editable(0, 0));
        assert!(index.replace(source, 0, 0, "row name").is_err());
        assert_eq!(
            edit(source, 0, 1, "quantity", options()),
            source.replacen("amount", "quantity", 1)
        );
        assert_eq!(
            edit(source, 1, 1, "42", options()),
            source.replacen("00123", "42", 1)
        );
        let replacement = "new \"value\" # hash \\ backslash\nnext";
        let changed = edit(source, 1, 2, replacement, options());
        let decoded = parse(&changed, options()).unwrap();
        assert_eq!(decoded.sheets[0].cell(1, 2).unwrap().text, replacement);
        assert_eq!(
            changed,
            source.replacen(
                "\"a \\\"quote\\\" # kept\"",
                "\"new \\\"value\\\" # hash \\ backslash\nnext\"",
                1
            )
        );
    }

    #[test]
    fn r_delimited_tables_and_manual_controls_keep_their_interpretation() {
        let source = "# comment\n\"\",\"value\",\"note\"\n\"row\",1,\"a \"\"quote\"\"\"\n";
        let opts = Options {
            delimiter: Delimiter::Comma,
            ..options()
        };
        let book = parse(source, opts).unwrap();
        assert!(!book.delimited.as_ref().unwrap().row_names);
        assert_eq!(book.sheets[0].cell(0, 1).unwrap().text, "value");
        assert_eq!(book.sheets[0].cell(1, 2).unwrap().text, "a \"quote\"");
        let changed = edit(source, 1, 2, "new,\"text\"", opts);
        assert_eq!(
            changed,
            source.replacen("\"a \"\"quote\"\"\"", "\"new,\"\"text\"\"\"", 1)
        );
        let book = parse(
            "x y\na 1 2\nb 3 4\n",
            Options {
                header: false,
                ..options()
            },
        )
        .unwrap();
        assert_eq!(book.sheets[0].cell(0, 0).unwrap().text, "x");
        assert!(book.delimited.as_ref().unwrap().editable(0, 0));
        assert!(!book.sheets[0].cell(0, 0).unwrap().bold);
        let book = parse(
            "name note\nfirst #literal\n",
            Options {
                r_table: false,
                ..options()
            },
        )
        .unwrap();
        assert_eq!(book.sheets[0].cell(1, 1).unwrap().text, "#literal");
        for separator in [" ", "  ", "\t", ",", ";", "|"] {
            let source = format!("a{separator}b\n1{separator}2\n");
            let book = parse(
                &source,
                Options {
                    delimiter: Delimiter::Auto,
                    ..options()
                },
            )
            .unwrap();
            assert_eq!(book.sheets[0].cell(1, 1).unwrap().text, "2");
        }
    }

    #[test]
    fn ragged_rows_empty_fields_quote_styles_and_errors_are_bounded() {
        let opts = options();
        assert_eq!(
            edit("a b c\n1 # note\n", 1, 2, "added", opts),
            "a b c\n1 \"\" added # note\n"
        );
        assert_eq!(
            edit("a b\n1 'two words'\n", 1, 1, "it's empty", opts),
            "a b\n1 'it\\'s empty'\n"
        );
        assert_eq!(edit("a b\n1 2", 1, 1, "", opts), "a b\n1 \"\"");
        let book = parse(
            "a,b,c\n1,,3\n",
            Options {
                delimiter: Delimiter::Comma,
                ..opts
            },
        )
        .unwrap();
        assert!(book.sheets[0].cell(1, 1).is_none());
        assert_eq!(book.sheets[0].cell(1, 2).unwrap().text, "3");
        assert_eq!(
            parse("# only comments\n\n", opts).unwrap().sheets[0].rows,
            0
        );
        assert!(parse("a b\n1 \"unfinished\n", opts).is_err());
        assert!(parse(&"x ".repeat(16_385), opts).is_err());
    }

    #[test]
    fn r_literal_backslashes_and_quote_boundaries_match_read_table() {
        // Expected character values checked against GNU R read.table with its
        // default allowEscapes=FALSE. Backslashes only unquote the matching mark.
        let cases = [
            (r#"1 "C:\tmp\new""#, vec!["1", r"C:\tmp\new"]),
            (r#"1 "two\\slashes""#, vec!["1", r"two\\slashes"]),
            (r#"1 O'Brien"#, vec!["1", "O'Brien"]),
            (r#"1 "a\q""#, vec!["1", r"a\q"]),
            (r#"1 "a\'""#, vec!["1", r"a\'"]),
            (r#"1 "a""b""#, vec!["1", "a", "b"]),
        ];
        for (source, expected) in cases {
            let book = parse(
                source,
                Options {
                    header: false,
                    ..options()
                },
            )
            .unwrap();
            assert_eq!(book.sheets[0].columns as usize, expected.len(), "{source}");
            for (column, expected) in expected.iter().enumerate() {
                assert_eq!(
                    &book.sheets[0].cell(0, column as u32).unwrap().text,
                    expected,
                    "{source}"
                );
            }
        }
        let source = "a b\n1 \"old value\"\n";
        for value in [
            r"C:\tmp\new",
            r"two\\slashes",
            r#"space \" quote"#,
            "two words\\\\",
        ] {
            let changed = edit(source, 1, 1, value, options());
            assert_eq!(
                parse(&changed, options()).unwrap().sheets[0]
                    .cell(1, 1)
                    .unwrap()
                    .text,
                value
            );
        }
        assert_eq!(
            edit(source, 1, 1, r"C:\tmp\new", options()),
            "a b\n1 \"C:\\tmp\\new\"\n"
        );
        let book = parse(source, options()).unwrap();
        assert!(
            book.delimited
                .unwrap()
                .replace(source, 1, 1, "two words\\")
                .is_err()
        );
    }
}
