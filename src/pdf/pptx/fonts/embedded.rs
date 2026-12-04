//! Presentation-local font relationships and bounded, in-memory EOT/SFNT decoding.
//!
//! PresentationML supplies the family/style mapping; font-header names and style
//! flags do not replace it. Only internal font relationships on the presentation
//! part are followed. See ISO/IEC 29500 §19.2.1.9 and the EOT submission:
//! <https://www.w3.org/submissions/EOT/>
use super::*;
use betteroffice_pptx::{PptxPackage, TargetMode};
use quick_xml::{NsReader, events::Event, name::ResolveResult};

const PRESENTATION_NS: [&[u8]; 2] = [
    b"http://schemas.openxmlformats.org/presentationml/2006/main",
    b"http://purl.oclc.org/ooxml/presentationml/main",
];
const RELATIONSHIP_NS: [&[u8]; 2] = [
    b"http://schemas.openxmlformats.org/officeDocument/2006/relationships",
    b"http://purl.oclc.org/ooxml/officeDocument/relationships",
];
const FONT_RELATIONSHIPS: [&str; 2] = [
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/font",
    "http://purl.oclc.org/ooxml/officeDocument/relationships/font",
];
const STYLES: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];

#[derive(Default)]
struct Entry {
    family: String,
    relationships: [Option<String>; 4],
}

#[derive(Default)]
pub(super) struct Registered {
    pub faces: HashSet<(String, bool, bool)>,
    pub warnings: Vec<String>,
    pub limited: bool,
}

fn matches_ns(namespace: &ResolveResult<'_>, allowed: &[&[u8]]) -> bool {
    matches!(namespace, ResolveResult::Bound(ns) if allowed.contains(&ns.as_ref()))
}

/// The package parser has already bounded/validated the XML. Read only direct
/// children of the embedded-font list, respecting namespaces and style slots.
fn entries(package: &PptxPackage) -> Result<(Vec<Entry>, bool)> {
    let Some(xml) = package.part_bytes(&package.presentation.part_path) else {
        return Ok((Vec::new(), false));
    };
    let mut reader = NsReader::from_reader(xml);
    let mut version = quick_xml::XmlVersion::Implicit1_0;
    let mut depth = 0;
    let mut root = false;
    let mut list = false;
    let mut current = None;
    let mut entries: Vec<Entry> = Vec::new();
    let mut limited = false;
    loop {
        let (namespace, event) = reader.read_resolved_event()?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(element) | Event::Empty(element) => {
                depth += 1;
                let name = element.local_name();
                let native = matches_ns(&namespace, &PRESENTATION_NS);
                if depth == 1 {
                    root = native && name.as_ref() == b"presentation";
                } else if depth == 2 {
                    list = root && native && name.as_ref() == b"embeddedFontLst";
                } else if depth == 3 {
                    current = None;
                    if list && native && name.as_ref() == b"embeddedFont" {
                        if entries.len() < MAX_FAMILIES {
                            current = Some(entries.len());
                            entries.push(Entry::default());
                        } else {
                            limited = true;
                        }
                    }
                } else if depth == 4
                    && native
                    && let Some(index) = current
                {
                    let entry = &mut entries[index];
                    let slot = match name.as_ref() {
                        b"regular" => Some(0),
                        b"bold" => Some(1),
                        b"italic" => Some(2),
                        b"boldItalic" => Some(3),
                        _ => None,
                    };
                    for attribute in element.attributes() {
                        let attribute = attribute?;
                        if name.as_ref() == b"font" && attribute.key.as_ref() == b"typeface" {
                            let family = attribute
                                .decoded_and_normalized_value(version, reader.decoder())?;
                            if family.chars().count() <= 128 {
                                entry.family = family.trim().to_owned();
                            } else {
                                limited = true;
                            }
                        } else if let Some(slot) = slot {
                            let (namespace, local) =
                                reader.resolver().resolve_attribute(attribute.key);
                            if local.as_ref() == b"id" && matches_ns(&namespace, &RELATIONSHIP_NS) {
                                let id = attribute
                                    .decoded_and_normalized_value(version, reader.decoder())?;
                                if id.len() <= 1024 {
                                    entry.relationships[slot]
                                        .get_or_insert_with(|| id.into_owned());
                                } else {
                                    limited = true;
                                }
                            }
                        }
                    }
                }
                if empty {
                    depth -= 1;
                }
            }
            Event::End(_) => {
                if depth == 3 {
                    current = None;
                }
                if depth == 2 {
                    list = false;
                }
                depth -= 1;
            }
            Event::Decl(declaration) => version = declaration.xml_version()?,
            Event::Eof => break,
            _ => {}
        }
    }
    Ok((entries, limited))
}

pub(super) fn register(
    deck: &mut betteroffice_pptx::Presentation,
    families: &Families,
    total_bytes: &mut usize,
) -> Result<Registered> {
    let (entries, limited) = entries(deck.package())?;
    let mut result = Registered {
        limited,
        ..Default::default()
    };
    let mut failed = BTreeSet::new();
    for entry in entries {
        let key = entry.family.to_lowercase();
        let Some(family) = families.names.get(&key) else {
            continue;
        };
        for (index, id) in entry.relationships.into_iter().enumerate() {
            let Some(id) = id else { continue };
            let (bold, italic) = STYLES[index];
            if result.faces.contains(&(key.clone(), bold, italic)) {
                continue;
            }
            let package = deck.package();
            let bytes = package
                .relationships
                .get(&package.presentation.part_path)
                .and_then(|relationships| relationships.iter().find(|r| r.id == id))
                .filter(|r| {
                    r.target_mode == TargetMode::Internal
                        && FONT_RELATIONSHIPS.contains(&r.relationship_type.as_str())
                })
                .and_then(|r| r.resolved_target.as_deref())
                .and_then(|path| package.part_bytes(path));
            let decoded = bytes
                .ok_or("missing or non-internal font relationship")
                .and_then(|bytes| decode(bytes, MAX_TOTAL_BYTES.saturating_sub(*total_bytes)));
            let error = match decoded {
                Ok(bytes) => match deck.register_font(family, bold, italic, &bytes) {
                    Ok(_) => {
                        *total_bytes += bytes.len();
                        result.faces.insert((key.clone(), bold, italic));
                        continue;
                    }
                    Err(_) => "invalid font tables",
                },
                Err(error) => error,
            };
            result.limited |= error == "font size limit";
            failed.insert(format!(
                "{} ({error})",
                family.chars().take(64).collect::<String>()
            ));
        }
    }
    if !failed.is_empty() {
        let names = failed
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let more = if failed.len() > 3 { ", …" } else { "" };
        result.warnings.push(format!(
            "Some embedded presentation fonts could not be used: {names}{more}. Installed fonts or Inter are used instead."
        ).chars().take(512).collect());
    }
    Ok(result)
}

/// EOT contains either plain or MTX-compressed SFNT data, optionally XORed.
/// Keep decoding inside the existing memory/time-limited renderer process.
/// Both encoded input and decoded output count against the font admission limits.
fn decode(bytes: &[u8], remaining: usize) -> std::result::Result<Vec<u8>, &'static str> {
    use write_fonts::read::TableProvider;
    let limit = MAX_FONT_BYTES.min(remaining);
    if bytes.len() > limit {
        return Err("font size limit");
    }
    let raw = matches!(bytes.get(..4), Some(b"\0\x01\0\0" | b"OTTO" | b"true"));
    let data = if raw {
        bytes.to_vec()
    } else {
        let invalid = "invalid EOT data";
        let number = |at| {
            bytes
                .get(at..at + 4)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        };
        if bytes.len() < 82
            || bytes.get(34..36) != Some(b"LP")
            || !matches!(number(8), Some(0x0001_0000 | 0x0002_0001 | 0x0002_0002))
            || number(0) != Some(bytes.len() as u32)
        {
            return Err(invalid);
        }
        let size = number(4).ok_or(invalid)? as usize;
        if size == 0 || size > bytes.len() - 82 {
            return Err(invalid);
        }
        let permissions = u16::from_le_bytes(bytes[32..34].try_into().unwrap());
        if !preview_allowed(permissions) {
            return Err("font does not permit outline previews");
        }
        // Malformed compressed tables must not unwind through the presentation.
        std::panic::catch_unwind(|| eotrs::decode(bytes))
            .ok()
            .flatten()
            .ok_or("invalid or unsupported EOT compression")?
            .data
    };
    if data.len() > limit {
        return Err("font size limit");
    }
    let font = write_fonts::read::FontRef::new(&data).map_err(|_| "invalid font tables")?;
    if font
        .os2()
        .is_ok_and(|table| !preview_allowed(table.fs_type()))
    {
        return Err("font does not permit outline previews");
    }
    Ok(data)
}

fn preview_allowed(flags: u16) -> bool {
    flags & 0x0200 == 0 && flags & 0x000e != 0x0002
}

#[cfg(test)]
mod tests;
