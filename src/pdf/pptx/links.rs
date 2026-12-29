//! Link spans use the renderer's original UTF-16 story offsets, not label matching.
use super::*;
use betteroffice_pptx::{ShapeNode, TargetMode};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(super) struct Span {
    pub range: std::ops::Range<u32>,
    pub target: LinkTarget,
}
pub(super) fn spans(
    deck: &betteroffice_pptx::Presentation,
    page: usize,
) -> BTreeMap<u32, Vec<Span>> {
    fn visit(
        deck: &betteroffice_pptx::Presentation,
        nodes: &[ShapeNode],
        part: &str,
        depth: usize,
        output: &mut BTreeMap<u32, Vec<Span>>,
    ) {
        if depth > 64 {
            return;
        }
        for node in nodes {
            match node {
                ShapeNode::Group(group) => visit(deck, &group.children, part, depth + 1, output),
                ShapeNode::Shape(shape) => {
                    let Some(body) = &shape.text else {
                        continue;
                    };
                    let mut offset = 0u32;
                    let mut spans = Vec::new();
                    for paragraph in &body.paragraphs {
                        for run in &paragraph.runs {
                            let start = offset;
                            offset = offset.saturating_add(run.text.encode_utf16().count() as u32);
                            let target = run
                                .properties
                                .hyperlink_relationship_id
                                .as_ref()
                                .and_then(|id| {
                                    deck.package()
                                        .relationships
                                        .get(part)?
                                        .iter()
                                        .find(|r| r.id == *id)
                                })
                                .and_then(|relationship| match relationship.target_mode {
                                    TargetMode::External if relationship.has_type("/hyperlink") => {
                                        crate::document_links::external(&relationship.target)
                                            .map(|url| LinkTarget::Url(url.to_owned()))
                                    }
                                    TargetMode::Internal => deck
                                        .slides()
                                        .iter()
                                        .position(|slide| {
                                            Some(&slide.part_path)
                                                == relationship.resolved_target.as_ref()
                                        })
                                        .map(|n| LinkTarget::Page(n + 1)),
                                    _ => None,
                                });
                            if let Some(target) = target {
                                spans.push(Span {
                                    range: start..offset,
                                    target,
                                });
                            }
                        }
                        offset = offset.saturating_add(1);
                    }
                    if !spans.is_empty() {
                        output.insert(shape.base.id, spans);
                    }
                }
                _ => {}
            }
        }
    }
    let mut result = BTreeMap::new();
    let slide = &deck.slides()[page - 1];
    visit(deck, &slide.shapes, &slide.part_path, 0, &mut result);
    result
}
