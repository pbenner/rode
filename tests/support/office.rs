//! Modify only named package members while retaining the existing Office fixture.
use std::io::{Cursor, Read, Write};

pub fn with_link(
    bytes: &[u8],
    part: &str,
    transform: impl FnOnce(String) -> String,
    relationships: &str,
) -> Vec<u8> {
    let mut source = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut original = String::new();
    source
        .by_name(part)
        .unwrap()
        .read_to_string(&mut original)
        .unwrap();
    let changed = transform(original);
    let (parent, name) = part.rsplit_once('/').unwrap();
    let rels = format!("{parent}/_rels/{name}.rels");
    let mut existing = String::new();
    if let Ok(mut file) = source.by_name(&rels) {
        file.read_to_string(&mut existing).unwrap();
    }
    if existing.is_empty() {
        existing="<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>".into();
    }
    let changed_rels = existing.replace(
        "</Relationships>",
        &format!("{relationships}</Relationships>"),
    );
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for index in 0..source.len() {
        let mut file = source.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        if name == part || name == rels {
            continue;
        }
        output.start_file(name, options).unwrap();
        std::io::copy(&mut file, &mut output).unwrap();
    }
    for (name, text) in [
        (part, changed.as_str()),
        (rels.as_str(), changed_rels.as_str()),
    ] {
        output.start_file(name, options).unwrap();
        output.write_all(text.as_bytes()).unwrap();
    }
    output.finish().unwrap().into_inner()
}
