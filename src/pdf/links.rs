//! Bounded PDF annotations and URL hit areas in the same coordinates as text.
use super::{PageText, TextCell, positioned::TEXT_LIMIT};
use anyhow::{Result, ensure};
use hayro::{
    hayro_interpret::util::TransformExt,
    hayro_syntax::{
        Pdf,
        object::{Array, Dict, Name, Object, String as PdfString},
        page::Page,
    },
    kurbo::Rect,
};
use serde::{Deserialize, Serialize};

const LINK_LIMIT: usize = 10_000;

/// A reader action; document-provided launch actions and scripts are excluded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkTarget {
    /// Open an explicit web or email URL through the desktop.
    Url(String),
    /// Navigate to a one-based page in this document.
    Page(usize),
}
impl LinkTarget {
    /// Destination shown on hover and in the copy-link context menu.
    pub fn label(&self) -> String {
        match self {
            Self::Url(url) => url.clone(),
            Self::Page(page) => format!("Page {page}"),
        }
    }
}

/// A clickable area normalized to the rotated, cropped page.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PageLink {
    /// Left, top, right, bottom in displayed page coordinates.
    pub rect: [f32; 4],
    /// Explicit reader action.
    pub target: LinkTarget,
}

pub(super) fn validate(links: &[PageLink]) -> Result<()> {
    ensure!(
        links.len() <= LINK_LIMIT,
        "Document has too many page links."
    );
    let mut bytes = 0;
    for link in links {
        let [x0, y0, x1, y1] = link.rect;
        ensure!(
            link.rect
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                && x0 < x1
                && y0 < y1,
            "Invalid document link geometry."
        );
        match &link.target {
            LinkTarget::Url(url) => {
                ensure!(
                    crate::document_links::external(url) == Some(url.as_str()),
                    "Invalid document link target."
                );
                bytes += url.len();
            }
            LinkTarget::Page(page) => ensure!(
                (1..=super::MAX_PAGES).contains(page),
                "Invalid document link page."
            ),
        }
    }
    ensure!(
        bytes <= TEXT_LIMIT,
        "Document page links exceed their limit."
    );
    Ok(())
}

fn string(value: PdfString<'_>) -> Option<String> {
    let bytes = value.as_bytes();
    if let Some(bytes) = bytes.strip_prefix(&[0xfe, 0xff]) {
        if bytes.len() % 2 != 0 {
            return None;
        }
        String::from_utf16(
            &bytes
                .chunks_exact(2)
                .map(|p| u16::from_be_bytes([p[0], p[1]]))
                .collect::<Vec<_>>(),
        )
        .ok()
    } else {
        std::str::from_utf8(bytes).ok().map(str::to_owned)
    }
}

fn named<'a>(document: &'a Pdf, name: &[u8]) -> Option<Object<'a>> {
    let catalog: Dict<'_> = document.xref().get(document.xref().root_id())?;
    if let Some(value) = catalog
        .get::<Dict<'_>>(b"Dests")
        .and_then(|d| d.get::<Object<'_>>(name))
    {
        return Some(value);
    }
    let root = catalog
        .get::<Dict<'_>>(b"Names")?
        .get::<Dict<'_>>(b"Dests")?;
    let mut pending = vec![(root, 0)];
    // A name tree may be cyclic or malformed. Never follow it without bounds.
    for _ in 0..1024 {
        let (node, depth) = pending.pop()?;
        if let Some(values) = node.get::<Array<'_>>(b"Names") {
            let mut values = values.iter::<Object<'_>>();
            for _ in 0..LINK_LIMIT {
                let Some(key) = values.next() else {
                    break;
                };
                let value = values.next()?;
                if key.into_string().is_some_and(|key| key.as_bytes() == name) {
                    return Some(value);
                }
            }
        }
        if depth < 16
            && let Some(kids) = node.get::<Array<'_>>(b"Kids")
        {
            pending.extend(
                kids.iter::<Dict<'_>>()
                    .take(1024_usize.saturating_sub(pending.len()))
                    .map(|node| (node, depth + 1)),
            );
        }
    }
    None
}

fn destination(document: &Pdf, value: Object<'_>, depth: usize) -> Option<usize> {
    if depth > 4 {
        return None;
    }
    match value {
        Object::Array(array) => {
            let first = array.iter::<Dict<'_>>().next()?;
            document
                .pages()
                .iter()
                .position(|page| page.raw() == &first)
                .map(|n| n + 1)
        }
        Object::Dict(dict) => destination(document, dict.get::<Object<'_>>(b"D")?, depth + 1),
        Object::Name(name) => destination(document, named(document, name.as_ref())?, depth + 1),
        Object::String(name) => destination(document, named(document, name.as_bytes())?, depth + 1),
        _ => None,
    }
}

pub(super) fn annotations(document: &Pdf, page: &Page<'_>) -> Vec<PageLink> {
    let Some(annotations) = page.raw().get::<Array<'_>>(b"Annots") else {
        return vec![];
    };
    let (width, height) = page.render_dimensions();
    let transform = page.initial_transform(true).to_kurbo();
    let mut links = Vec::new();
    let mut bytes = 0;
    for annotation in annotations.iter::<Dict<'_>>().take(LINK_LIMIT) {
        if annotation
            .get::<Name<'_>>(b"Subtype")
            .is_none_or(|name| name.as_ref() != b"Link")
            || annotation
                .get::<u32>(b"F")
                .is_some_and(|flags| flags & (1 | 2 | 32) != 0)
        {
            continue;
        }
        let Some(rect) = annotation.get::<hayro::hayro_syntax::object::Rect>(b"Rect") else {
            continue;
        };
        let rect = transform
            .transform_rect_bbox(Rect::new(rect.x0, rect.y0, rect.x1, rect.y1))
            .intersect(Rect::new(0., 0., width.into(), height.into()));
        if !rect.is_finite() || rect.area() <= 0. {
            continue;
        }
        let target = if let Some(action) = annotation.get::<Dict<'_>>(b"A") {
            match action
                .get::<Name<'_>>(b"S")
                .as_ref()
                .map(|name| name.as_ref())
            {
                Some(b"URI") => action
                    .get::<PdfString<'_>>(b"URI")
                    .and_then(string)
                    .and_then(|url| {
                        crate::document_links::external(&url)
                            .map(|url| LinkTarget::Url(url.to_owned()))
                    }),
                Some(b"GoTo") => action
                    .get::<Object<'_>>(b"D")
                    .and_then(|v| destination(document, v, 0))
                    .map(LinkTarget::Page),
                _ => None,
            }
        } else {
            annotation
                .get::<Object<'_>>(b"Dest")
                .and_then(|v| destination(document, v, 0))
                .map(LinkTarget::Page)
        };
        let Some(target) = target else {
            continue;
        };
        if let LinkTarget::Url(url) = &target {
            bytes += url.len();
        }
        if bytes > TEXT_LIMIT {
            break;
        }
        links.push(PageLink {
            rect: [
                (rect.x0 / f64::from(width)) as f32,
                (rect.y0 / f64::from(height)) as f32,
                (rect.x1 / f64::from(width)) as f32,
                (rect.y1 / f64::from(height)) as f32,
            ],
            target,
        });
    }
    links
}

/// Resolve explicit URL text into per-line areas; never bridge unrelated lines.
pub(super) fn detect_urls(page: &mut PageText) {
    for (range, url) in crate::document_links::in_text(&page.text) {
        if !text_link(
            &page.cells,
            &mut page.links,
            range,
            LinkTarget::Url(url.to_owned()),
        ) {
            break;
        }
    }
}

/// Return false when no more link areas can be admitted to this page.
pub(super) fn text_link(
    cells: &[TextCell],
    links: &mut Vec<PageLink>,
    range: std::ops::Range<usize>,
    target: LinkTarget,
) -> bool {
    if links.len() >= LINK_LIMIT {
        return false;
    }
    let bytes: usize = links
        .iter()
        .map(|link| match &link.target {
            LinkTarget::Url(url) => url.len(),
            _ => 0,
        })
        .sum();
    let cost = match &target {
        LinkTarget::Url(url) => url.len(),
        _ => 0,
    };
    let count = (LINK_LIMIT - links.len())
        .min((TEXT_LIMIT - bytes).checked_div(cost).unwrap_or(LINK_LIMIT));
    if count == 0 {
        return false;
    }
    let first = cells.partition_point(|c| c.range[1] <= range.start);
    let mut areas: Vec<[f32; 4]> = Vec::new();
    for cell in cells[first..].iter().take_while(|c| c.range[0] < range.end) {
        let r = cell.rect;
        if links.iter().any(|link| {
            let center = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
            link.rect[0] <= center[0]
                && center[0] <= link.rect[2]
                && link.rect[1] <= center[1]
                && center[1] <= link.rect[3]
        }) {
            continue;
        }
        if let Some(last) = areas.last_mut()
            && r[1].max(last[1]) < r[3].min(last[3])
            && (r[0] - last[2]).abs() < (r[3] - r[1]) * 2.
        {
            *last = [
                last[0].min(r[0]),
                last[1].min(r[1]),
                last[2].max(r[2]),
                last[3].max(r[3]),
            ];
        } else {
            if areas.len() == count {
                break;
            }
            areas.push(r);
        }
    }
    links.extend(areas.into_iter().map(|rect| PageLink {
        rect,
        target: target.clone(),
    }));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_link_admission_stops_at_area_and_target_memory_limits() {
        let area = [0., 0., 0.1, 0.1];
        let cell = TextCell {
            range: [0, 1],
            rect: [0.5, 0.5, 0.6, 0.6],
            direction: [1., 0.],
        };
        let mut links = vec![
            PageLink {
                rect: area,
                target: LinkTarget::Page(1)
            };
            LINK_LIMIT
        ];
        assert!(!text_link(
            std::slice::from_ref(&cell),
            &mut links,
            0..1,
            LinkTarget::Page(2)
        ));
        assert_eq!(links.len(), LINK_LIMIT);
        let url = format!("https://example.com/{}", "a".repeat(8192 - 20));
        assert_eq!(url.len(), 8192);
        links = vec![
            PageLink {
                rect: area,
                target: LinkTarget::Url(url)
            };
            TEXT_LIMIT / 8192
        ];
        let count = links.len();
        assert!(!text_link(
            &[cell],
            &mut links,
            0..1,
            LinkTarget::Url("https://other.example".into())
        ));
        assert_eq!(links.len(), count);
        validate(&links).unwrap();
    }

    fn fixture(rotation: i32) -> Pdf {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R /Dests << /chapter [4 0 R /Fit] >> /Names << /Dests << /Kids [9 0 R] >> >> >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 500] /CropBox [20 40 380 460] /Rotate {rotation} /Contents 5 0 R /Annots [6 0 R 7 0 R 8 0 R 10 0 R 11 0 R 12 0 R 13 0 R] >>"),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 500] /Contents 5 0 R >>".into(),
            "<< /Length 0 >>\nstream\n\nendstream".into(),
            "<< /Subtype /Link /Rect [60 300 120 320] /A << /S /URI /URI (https://example.com/docs) >> >>".into(),
            "<< /Subtype /Link /Rect [60 260 120 280] /A << /S /GoTo /D /chapter >> >>".into(),
            "<< /Subtype /Link /Rect [60 220 120 240] /A << /S /URI /URI (javascript:alert) >> >>".into(),
            "<< /Names [(tree-chapter) [4 0 R /Fit]] >>".into(),
            "<< /Subtype /Link /Rect [60 180 120 200] /Dest (tree-chapter) >>".into(),
            "<< /Subtype /Link /Rect [60 140 120 160] /A << /S /Launch /F (/bin/sh) >> >>".into(),
            "<< /Subtype /Link /Rect [60 100 120 120] /F 2 /A << /S /URI /URI (https://hidden.example) >> >>".into(),
            "<< /Subtype /Link /Rect [60 60 120 80] /A << /S /URI /URI (mailto:a@example.com) >> >>".into(),
        ];
        let mut bytes = "%PDF-1.4\n".to_owned();
        let mut offsets = vec![];
        for (index, object) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            bytes.push_str(&format!("{} 0 obj\n{object}\nendobj\n", index + 1));
        }
        let xref = bytes.len();
        bytes.push_str(&format!(
            "xref\n0 {}\n0000000000 65535 f \n",
            objects.len() + 1
        ));
        for offset in offsets {
            bytes.push_str(&format!("{offset:010} 00000 n \n"));
        }
        bytes.push_str(&format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF",
            objects.len() + 1
        ));
        Pdf::new(bytes.into_bytes()).unwrap()
    }

    #[test]
    fn annotations_preserve_targets_and_follow_crop_and_all_page_rotations() {
        for rotation in [0, 90, 180, 270] {
            let document = fixture(rotation);
            let text = super::super::positioned::page(&document, 1).unwrap();
            assert_eq!(text.links.len(), 4);
            assert_eq!(
                text.links[0].target,
                LinkTarget::Url("https://example.com/docs".into())
            );
            assert_eq!(text.links[1].target, LinkTarget::Page(2));
            assert_eq!(text.links[2].target, LinkTarget::Page(2));
            assert_eq!(
                text.links[3].target,
                LinkTarget::Url("mailto:a@example.com".into())
            );
            let base = [40. / 360., 140. / 420., 100. / 360., 160. / 420.];
            let expected = match rotation {
                0 => base,
                90 => [1. - base[3], base[0], 1. - base[1], base[2]],
                180 => [1. - base[2], 1. - base[3], 1. - base[0], 1. - base[1]],
                270 => [base[1], 1. - base[2], base[3], 1. - base[0]],
                _ => unreachable!(),
            };
            for (actual, expected) in text.links[0].rect.into_iter().zip(expected) {
                assert!(
                    (actual - expected).abs() < 0.001,
                    "rotation {rotation}: {actual} != {expected}"
                );
            }
            text.validate().unwrap();
        }
    }

    #[test]
    fn explicit_text_urls_keep_native_targets_and_do_not_bridge_lines() {
        let mut page = PageText {
            text: "https://example.com/path".into(),
            ..Default::default()
        };
        for (index, _) in page.text.char_indices() {
            let line = usize::from(index >= 12);
            let x = (index % 12) as f32 * 0.02;
            let y = 0.1 + line as f32 * 0.1;
            page.cells.push(super::super::TextCell {
                range: [index, index + 1],
                rect: [x, y, x + 0.02, y + 0.03],
                direction: [1., 0.],
            });
        }
        detect_urls(&mut page);
        assert_eq!(page.links.len(), 2);
        assert!(page.links[0].rect[3] < page.links[1].rect[1]);
        // An annotated label's real target takes precedence over its visible URL.
        page.links = vec![PageLink {
            rect: [0., 0., 1., 1.],
            target: LinkTarget::Url("https://actual.example".into()),
        }];
        detect_urls(&mut page);
        assert_eq!(page.links.len(), 1);
        assert_eq!(
            page.links[0].target,
            LinkTarget::Url("https://actual.example".into())
        );
        page.validate().unwrap();
        page.links[0].target = LinkTarget::Url("file:///etc/passwd".into());
        assert!(page.validate().is_err());
    }
}
