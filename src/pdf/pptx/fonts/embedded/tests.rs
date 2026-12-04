use super::super::tests::{MONO, deck, pixels, styled_database};
use super::*;
use std::io::{Cursor, Read, Write};

fn repack(bytes: &[u8], mut parts: BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut source = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut target = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..source.len() {
        let mut part = source.by_index(index).unwrap();
        let mut bytes = Vec::new();
        part.read_to_end(&mut bytes).unwrap();
        parts
            .entry(part.name().unwrap().into_owned())
            .or_insert(bytes);
    }
    for (name, bytes) in parts {
        target
            .start_file(
                name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        target.write_all(&bytes).unwrap();
    }
    target.finish().unwrap().into_inner()
}

/// Use nonstandard XML prefixes and normal OPC relationships, not parser internals.
fn embedded_deck(family: &str, bold: bool, italic: bool, faces: &[(&str, &[u8])]) -> Vec<u8> {
    let deck = deck(family, bold, italic);
    let original = deck.save().unwrap();
    let package = deck.package();
    let mut parts = BTreeMap::new();
    let mut declarations = format!(
        "<pf:embeddedFontLst xmlns:pf=\"{}\" xmlns:link=\"{}\"><pf:embeddedFont><pf:font typeface=\"{}\"/>",
        String::from_utf8_lossy(PRESENTATION_NS[0]),
        String::from_utf8_lossy(RELATIONSHIP_NS[0]),
        quick_xml::escape::escape(family)
    );
    let mut relationships = String::new();
    for (index, (style, bytes)) in faces.iter().enumerate() {
        declarations.push_str(&format!("<pf:{style} link:id=\"embedded{index}\"/>"));
        relationships.push_str(&format!("<Relationship Id=\"embedded{index}\" Type=\"{}\" Target=\"fonts/font{index}.fntdata\"/>", FONT_RELATIONSHIPS[0]));
        parts.insert(format!("ppt/fonts/font{index}.fntdata"), bytes.to_vec());
    }
    declarations.push_str("</pf:embeddedFont></pf:embeddedFontLst>");
    for (path, closing, addition) in [
        ("ppt/presentation.xml", "</p:presentation>", declarations),
        (
            "ppt/_rels/presentation.xml.rels",
            "</Relationships>",
            relationships,
        ),
        (
            "[Content_Types].xml",
            "</Types>",
            "<Default Extension=\"fntdata\" ContentType=\"application/x-fontdata\"/>".into(),
        ),
    ] {
        let original = std::str::from_utf8(package.part_bytes(path).unwrap()).unwrap();
        assert!(original.contains(closing), "{path}: {original}");
        parts.insert(
            path.into(),
            original
                .replace(closing, &(addition + closing))
                .into_bytes(),
        );
    }
    repack(&original, parts)
}

fn eot(font: &[u8], xor: bool) -> Vec<u8> {
    // EOT v1: fixed header followed by four empty UTF-16 names and padding.
    let mut result = vec![0; 98];
    result[0..4].copy_from_slice(&((98 + font.len()) as u32).to_le_bytes());
    result[4..8].copy_from_slice(&(font.len() as u32).to_le_bytes());
    result[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    result[12..16].copy_from_slice(&(if xor { 0x1000_0000u32 } else { 0 }).to_le_bytes());
    result[28..32].copy_from_slice(&400u32.to_le_bytes());
    result[32..34].copy_from_slice(&4u16.to_le_bytes()); // Preview & Print.
    result[34..36].copy_from_slice(b"LP");
    result.extend(font.iter().map(|b| if xor { b ^ 0x50 } else { *b }));
    result
}

#[test]
fn embedded_fonts_override_installed_namesakes_and_preserve_the_package() {
    for family in ["RODE Embedded Test", "Inter"] {
        for bytes in [MONO.to_vec(), eot(MONO, false), eot(MONO, true)] {
            let package = embedded_deck(family, false, false, &[("regular", &bytes)]);
            let mut actual = betteroffice_pptx::Presentation::open(&package).unwrap();
            let before = actual.snapshot().unwrap();
            let saved = actual.save().unwrap();
            let families = declared(actual.package()).unwrap();
            let db = styled_database(family, &[(false, false, INTER)]);
            assert!(
                register_from(&mut actual, families, &db)
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(actual.snapshot().unwrap(), before);
            assert_eq!(actual.save().unwrap(), saved);
            let mut expected = deck(family, false, false);
            expected
                .register_font("Inter", false, false, INTER)
                .unwrap();
            expected.register_font(family, false, false, MONO).unwrap();
            assert_eq!(pixels(&actual), pixels(&expected));
            assert!(
                actual
                    .render_slide(0)
                    .unwrap()
                    .font_substitutions
                    .is_empty()
            );
        }
    }
}

#[test]
fn authored_styles_and_partial_embedded_families_use_the_correct_faces() {
    let family = "Embedded Styles";
    for (name, bold, italic, bytes) in [
        ("regular", false, false, MONO),
        ("bold", true, false, INTER),
        ("italic", false, true, MONO),
        ("boldItalic", true, true, INTER),
    ] {
        let encoded = eot(bytes, true); // Header says regular; XML style takes priority.
        let package = embedded_deck(family, bold, italic, &[(name, &encoded)]);
        let mut actual = betteroffice_pptx::Presentation::open(&package).unwrap();
        let families = declared(actual.package()).unwrap();
        assert!(
            register_from(&mut actual, families, &Database::new())
                .unwrap()
                .is_empty()
        );
        let mut expected = deck(family, bold, italic);
        expected
            .register_font("Inter", false, false, INTER)
            .unwrap();
        expected.register_font(family, bold, italic, bytes).unwrap();
        assert_eq!(pixels(&actual), pixels(&expected));
    }
    // A system regular face must not become a fake bold face that masks the
    // embedded regular. An actual installed bold face may fill that missing slot.
    for installed_bold in [false, true] {
        let package = embedded_deck(family, true, false, &[("regular", MONO)]);
        let mut actual = betteroffice_pptx::Presentation::open(&package).unwrap();
        let families = declared(actual.package()).unwrap();
        let mut styles = vec![(false, false, INTER)];
        if installed_bold {
            styles.push((true, false, INTER));
        }
        let db = styled_database(family, &styles);
        assert!(
            register_from(&mut actual, families, &db)
                .unwrap()
                .is_empty()
        );
        let mut expected = deck(family, true, false);
        expected
            .register_font("Inter", false, false, INTER)
            .unwrap();
        expected.register_font(family, false, false, MONO).unwrap();
        if installed_bold {
            expected.register_font(family, true, false, INTER).unwrap();
        }
        assert_eq!(pixels(&actual), pixels(&expected));
    }
    // Rejecting an installed face for a missing style must not consume it before
    // reaching its actual style (e.g. italic-only desktop families).
    for (bold, italic) in [(false, true), (true, true)] {
        let package = embedded_deck(family, bold, italic, &[("regular", MONO)]);
        let mut actual = betteroffice_pptx::Presentation::open(&package).unwrap();
        let families = declared(actual.package()).unwrap();
        let db = styled_database(family, &[(bold, italic, INTER)]);
        assert!(
            register_from(&mut actual, families, &db)
                .unwrap()
                .is_empty()
        );
        let mut expected = deck(family, bold, italic);
        expected
            .register_font("Inter", false, false, INTER)
            .unwrap();
        expected.register_font(family, false, false, MONO).unwrap();
        expected.register_font(family, bold, italic, INTER).unwrap();
        assert_eq!(pixels(&actual), pixels(&expected));
    }
}

#[test]
fn broken_fonts_and_non_font_or_external_relationships_fall_back_with_warnings() {
    let family = "Broken Embedded";
    let base = embedded_deck(family, false, false, &[("regular", MONO)]);
    let parsed = betteroffice_pptx::Presentation::open(&base).unwrap();
    let rels = std::str::from_utf8(
        parsed
            .package()
            .part_bytes("ppt/_rels/presentation.xml.rels")
            .unwrap(),
    )
    .unwrap();
    for (path, replacement) in [
        ("ppt/fonts/font0.fntdata", b"broken font".to_vec()),
        (
            "ppt/_rels/presentation.xml.rels",
            rels.replace("fonts/font0.fntdata", "fonts/missing.fntdata")
                .into_bytes(),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels.replace(
                "fonts/font0.fntdata\"",
                "https://invalid.example/font\" TargetMode=\"External\"",
            )
            .into_bytes(),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels.replace(FONT_RELATIONSHIPS[0], "urn:test/font")
                .into_bytes(),
        ),
    ] {
        let package = repack(&base, BTreeMap::from([(path.into(), replacement)]));
        let mut actual = betteroffice_pptx::Presentation::open(&package).unwrap();
        let families = declared(actual.package()).unwrap();
        let warnings = register_from(&mut actual, families, &Database::new()).unwrap();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("embedded") && w.contains(family)),
            "{warnings:?}"
        );
        assert!(warnings.iter().all(|w| w.chars().count() <= 512));
        let mut expected = deck(family, false, false);
        expected
            .register_font("Inter", false, false, INTER)
            .unwrap();
        assert_eq!(pixels(&actual), pixels(&expected));
    }
}

#[test]
fn decoding_enforces_header_permissions_and_size_limits() {
    assert_eq!(decode(MONO, MONO.len() - 1).unwrap_err(), "font size limit");
    let good = eot(MONO, true);
    assert_eq!(decode(&good, MAX_TOTAL_BYTES).unwrap(), MONO);
    for (offset, value) in [(0, 0), (4, 0xff), (8, 0xff), (34, 0), (32, 2)] {
        let mut bad = good.clone();
        bad[offset] = value;
        assert!(decode(&bad, MAX_TOTAL_BYTES).is_err(), "offset {offset}");
    }
    for length in [0, 4, 32, 81, 98, good.len() - 1] {
        assert!(decode(&good[..length], MAX_TOTAL_BYTES).is_err());
    }
    // Compressed input cannot be accepted merely because its EOT header is valid.
    let mut bad = eot(b"not MTX", false);
    bad[12] = 4;
    assert!(decode(&bad, MAX_TOTAL_BYTES).is_err());
}

#[test]
fn embedded_faces_do_not_leak_between_presentations() {
    let family = "Per Document";
    let package = embedded_deck(family, false, false, &[("regular", MONO)]);
    let mut first = betteroffice_pptx::Presentation::open(&package).unwrap();
    let families = declared(first.package()).unwrap();
    register_from(&mut first, families, &Database::new()).unwrap();
    let mut second = deck(family, false, false);
    let families = declared(second.package()).unwrap();
    let warnings = register_from(&mut second, families, &Database::new()).unwrap();
    assert!(!warnings.is_empty());
    assert_ne!(pixels(&first), pixels(&second));
}

#[test]
fn compressed_eot_renders_like_the_original_truetype_face() {
    let encoded = include_bytes!("../../../../../tests/fixtures/fonts/JetBrainsMono-Regular.eot");
    assert_ne!(
        u32::from_le_bytes(encoded[12..16].try_into().unwrap()) & 4,
        0
    );
    let package = embedded_deck("Compressed Embedded", false, false, &[("regular", encoded)]);
    let mut actual = betteroffice_pptx::Presentation::open(&package).unwrap();
    let families = declared(actual.package()).unwrap();
    let warnings = register_from(&mut actual, families, &Database::new()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut expected = deck("Compressed Embedded", false, false);
    expected
        .register_font("Inter", false, false, INTER)
        .unwrap();
    expected
        .register_font("Compressed Embedded", false, false, MONO)
        .unwrap();
    assert_eq!(pixels(&actual), pixels(&expected));
}

#[test]
fn namespaces_entry_limits_and_shared_byte_budget_are_enforced() {
    let source = embedded_deck(
        "Bounded Embedded",
        false,
        false,
        &[("regular", MONO), ("bold", MONO)],
    );
    let mut deck = betteroffice_pptx::Presentation::open(&source).unwrap();
    let path = deck.package().presentation.part_path.clone();
    let xml = std::str::from_utf8(deck.package().part_bytes(&path).unwrap())
        .unwrap()
        .to_owned();
    let mut package = deck.package().clone();
    let foreign = xml.replace(
        "xmlns:pf=\"http://schemas.openxmlformats.org/presentationml/2006/main\"",
        "xmlns:pf=\"urn:foreign\"",
    );
    package.replace_part(&path, foreign.into_bytes());
    assert!(entries(&package).unwrap().0.is_empty());
    let strict = xml
        .replace(
            "http://schemas.openxmlformats.org/presentationml/2006/main",
            "http://purl.oclc.org/ooxml/presentationml/main",
        )
        .replace(
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        );
    package.replace_part(&path, strict.into_bytes());
    assert_eq!(
        entries(&package).unwrap().0[0].relationships[1].as_deref(),
        Some("embedded1")
    );
    let start = xml.find("<pf:embeddedFont>").unwrap();
    let end = xml.find("</pf:embeddedFont>").unwrap() + "</pf:embeddedFont>".len();
    let oversized = xml.replace(&xml[start..end], &xml[start..end].repeat(MAX_FAMILIES + 1));
    package.replace_part(&path, oversized.into_bytes());
    let (found, limited) = entries(&package).unwrap();
    assert_eq!(found.len(), MAX_FAMILIES);
    assert!(limited);
    let mut total = MAX_TOTAL_BYTES - MONO.len();
    let families = declared(deck.package()).unwrap();
    let registered = register(&mut deck, &families, &mut total).unwrap();
    assert_eq!(registered.faces.len(), 1);
    assert_eq!(total, MAX_TOTAL_BYTES);
    assert!(registered.limited);
    assert!(registered.warnings[0].contains("font size limit"));
}
