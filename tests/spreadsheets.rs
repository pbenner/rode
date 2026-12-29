//! The bundled decoder stays headless, cancellable and independent of Office.
use base64::{Engine, engine::general_purpose::STANDARD};
use rode::{images, spreadsheet};
use std::sync::{Arc, atomic::AtomicBool};
#[path = "support/office.rs"]
mod office;

#[test]
fn workbook_hyperlink_labels_keep_targets_and_reject_file_launches() {
    let relation = r#"<Relationship Id="web" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/guide" TargetMode="External"/><Relationship Id="file" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="file:///etc/passwd" TargetMode="External"/>"#;
    let bytes = office::with_link(
        include_bytes!("fixtures/workbook.xlsx"),
        "xl/worksheets/sheet1.xml",
        |xml| {
            xml.replace("</worksheet>",r#"<hyperlinks xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><hyperlink ref="A1:B1" r:id="web"/><hyperlink ref="A2" r:id="file"/></hyperlinks></worksheet>"#)
        },
        relation,
    );
    let loaded = spreadsheet::load(
        &STANDARD.encode(bytes),
        &Arc::new(images::Budget::default()),
        &AtomicBool::new(false),
    )
    .unwrap();
    let sheet = &loaded.book.sheets[0];
    assert_eq!(sheet.cell(0, 0).unwrap().text, "Project");
    for column in [0, 1] {
        assert_eq!(
            sheet.cell(0, column).unwrap().link.as_deref(),
            Some("https://example.com/guide")
        );
    }
    assert!(sheet.cell(1, 0).unwrap().link.is_none());
}

#[test]
fn csv_uses_the_bounded_decoder_without_interpreting_values_as_formulas() {
    use spreadsheet::delimited::{Delimiter, Options};
    let budget = Arc::new(images::Budget::default());
    let options = Options {
        delimiter: Delimiter::Tab,
        header: false,
        ..Options::default()
    };
    let source = "code\tvalue\n00123\t=SUM(A1:A2)\n";
    let loaded = spreadsheet::load_csv(source, options, &budget, &AtomicBool::new(false)).unwrap();
    let sheet = &loaded.book.sheets[0];
    assert_eq!(sheet.cell(1, 0).unwrap().text, "00123");
    assert_eq!(sheet.cell(1, 1).unwrap().text, "=SUM(A1:A2)");
    assert!(sheet.cell(1, 1).unwrap().formula.is_empty());
    assert!(!sheet.cell(0, 0).unwrap().bold);
    assert!(budget.used() > 0);
    drop(loaded);
    assert_eq!(budget.used(), 0);
    assert!(spreadsheet::load_csv(source, options, &budget, &AtomicBool::new(true)).is_err());
    assert_eq!(budget.used(), 0);
}

#[test]
fn native_workbook_decoder_preserves_original_bytes_and_releases_owned_memory() {
    let bytes = include_bytes!("fixtures/workbook.xlsx");
    let budget = Arc::new(images::Budget::default());
    let loaded =
        spreadsheet::load(&STANDARD.encode(bytes), &budget, &AtomicBool::new(false)).unwrap();
    assert_eq!(loaded.book.sheets.len(), 5);
    assert_eq!(loaded.book.sheets[0].cell(1, 1).unwrap().text, "€1,234.50");
    assert!(budget.used() > 0);
    let retained = loaded.clone();
    drop(loaded);
    assert!(budget.used() > 0);
    drop(retained);
    assert_eq!(budget.used(), 0);
}

#[test]
fn corrupt_and_cancelled_workbooks_report_errors_without_disabling_future_decodes() {
    let budget = Arc::new(images::Budget::default());
    assert!(
        spreadsheet::load(
            &STANDARD.encode(b"not a workbook"),
            &budget,
            &AtomicBool::new(false)
        )
        .is_err()
    );
    let encoded = STANDARD.encode(include_bytes!("fixtures/workbook.xlsx"));
    let error = spreadsheet::load(&encoded, &budget, &AtomicBool::new(true)).unwrap_err();
    assert!(error.to_string().contains("cancelled"));
    assert_eq!(budget.used(), 0);
    assert!(spreadsheet::load(&encoded, &budget, &AtomicBool::new(false)).is_ok());
}

#[test]
fn decoder_exit_reports_a_closed_pipe_instead_of_waiting_for_a_timeout() {
    // Isolate the executable override from concurrently running tests.
    if std::env::var_os("RODE_TEST_WORKBOOK_DECODER_EXIT").is_some() {
        let budget = Arc::new(images::Budget::default());
        let error = spreadsheet::load(
            &STANDARD.encode(include_bytes!("fixtures/workbook.xlsx")),
            &budget,
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("Spreadsheet decoder stopped"),
            "{error}"
        );
        assert_eq!(budget.used(), 0);
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "decoder_exit_reports_a_closed_pipe_instead_of_waiting_for_a_timeout",
            "--nocapture",
        ])
        .env("RODE_TEST_WORKBOOK_DECODER_EXIT", "1")
        .env("RODE_TEST_BINARY", "/bin/false")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn opendocument_cells_and_cached_formulas_use_the_same_native_preview() {
    use std::io::{Cursor, Write};
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("mimetype", options).unwrap();
    zip.write_all(b"application/vnd.oasis.opendocument.spreadsheet")
        .unwrap();
    zip.start_file("META-INF/manifest.xml", options).unwrap();
    zip.write_all(br#"<?xml version="1.0"?><manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#).unwrap();
    zip.start_file("content.xml", options).unwrap();
    zip.write_all(br#"<?xml version="1.0"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:spreadsheet><table:table table:name="Data"><table:table-row><table:table-cell office:value-type="float" office:value="12.5"/><table:table-cell office:value-type="float" office:value="25" table:formula="of:=2*[.A1]"/></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#).unwrap();
    let bytes = zip.finish().unwrap().into_inner();
    let loaded = spreadsheet::load(
        &STANDARD.encode(bytes),
        &Arc::new(images::Budget::default()),
        &AtomicBool::new(false),
    )
    .unwrap();
    let sheet = &loaded.book.sheets[0];
    assert_eq!(sheet.name, "Data");
    assert_eq!(sheet.cell(0, 0).unwrap().text, "12.5");
    assert_eq!(sheet.cell(0, 1).unwrap().text, "25");
    assert_eq!(sheet.cell(0, 1).unwrap().formula, "2*[.A1]");
}
