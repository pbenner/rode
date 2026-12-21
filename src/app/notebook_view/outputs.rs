//! Shared text and Markdown presentation for cell outputs and Output widgets.
use super::*;
use std::sync::Weak;

pub(super) struct Context<'a> {
    pub path: &'a str,
    pub images: &'a Arc<markdown::Images>,
    pub font_size: f32,
    pub palette: theme::Palette,
}

struct Entry {
    owner: Weak<Value>,
    source: String,
    version: u64,
    preview: Option<markdown::Preview>,
    dimensions: Vec<Option<egui::Vec2>>,
}

/// Retained outputs own their geometry; only visible previews keep textures.
/// Source changes cancel old asset requests without reloading unchanged text.
#[derive(Default)]
pub(super) struct View {
    entries: HashMap<egui::Id, Entry>,
    visible: HashSet<egui::Id>,
}

impl View {
    pub(super) fn begin(&mut self) {
        self.visible.clear();
    }

    pub(super) fn end(&mut self) {
        self.entries.retain(|id, entry| {
            if entry.owner.strong_count() == 0 {
                return false;
            }
            if !self.visible.contains(id)
                && let Some(preview) = entry.preview.take()
            {
                entry.dimensions = preview.image_dimensions();
            }
            true
        });
    }

    pub(super) fn preview(&mut self, token: u64) -> Option<&mut markdown::Preview> {
        self.entries
            .values_mut()
            .filter_map(|entry| entry.preview.as_mut())
            .find(|preview| preview.token == token)
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        output: &Value,
        owner: &Arc<Value>,
        context: &Context<'_>,
        jobs: &mut Vec<PictureJob>,
    ) -> Option<String> {
        if let Some(source) = markdown_source(output) {
            let id = ui.make_persistent_id("rich-output");
            self.visible.insert(id);
            let entry = self.entries.entry(id).or_insert_with(|| Entry {
                owner: Arc::downgrade(owner),
                source: String::new(),
                version: 0,
                preview: None,
                dimensions: vec![],
            });
            entry.owner = Arc::downgrade(owner);
            if entry.source != source {
                entry.source = source;
                entry.version = entry.version.wrapping_add(1);
                entry.dimensions.clear();
            }
            let preview = entry
                .preview
                .get_or_insert_with(|| markdown::Preview::new_notebook(context.images.clone()));
            for (uri, path) in preview.prepare(entry.version, context.path, &entry.source) {
                jobs.push(PictureJob {
                    target: Target::RichText {
                        token: preview.token,
                        uri,
                    },
                    encoded: None,
                    path,
                    cancel: preview.cancelled(),
                });
            }
            preview.reserve_image_dimensions(&entry.dimensions);
            let response = ui.scope(|ui| preview.inline_ui(ui, context.font_size, context.palette));
            ui_probe::button(ui, "notebook-markdown-output", &response.response);
            ui_probe::value(
                ui,
                "notebook-markdown-output-value",
                &response.response,
                &entry.source,
            );
            response.inner
        } else {
            let color = if output["output_type"] == "error" || output["name"] == "stderr" {
                context.palette.error
            } else {
                context.palette.text
            };
            ui.add(
                egui::Label::new(RichText::new(text(output)).monospace().color(color))
                    .wrap()
                    .selectable(true),
            );
            None
        }
    }
}

fn markdown_source(output: &Value) -> Option<String> {
    if matches!(output["output_type"].as_str(), Some("stream" | "error")) {
        return None;
    }
    text_parts(&output["data"]["text/markdown"]).map(visible_text)
}

// Borrow strings/lines so a 100 MiB retained result never becomes a 100 MiB
// temporary allocation just to render its first few visible kilobytes.
fn text_parts(value: &Value) -> Option<Box<dyn Iterator<Item = &str> + '_>> {
    match value {
        Value::String(text) => Some(Box::new(std::iter::once(text.as_str()))),
        Value::Array(lines) => Some(Box::new(lines.iter().filter_map(Value::as_str))),
        _ => None,
    }
}
fn text(output: &Value) -> String {
    let parts: Box<dyn Iterator<Item = &str> + '_> = match output["output_type"].as_str().unwrap_or("") {
        "stream" => text_parts(&output["text"]).unwrap_or_else(|| Box::new(std::iter::empty())),
        "error" if output["traceback"].as_array().is_some_and(|lines| !lines.is_empty()) => {
            Box::new(output["traceback"].as_array().unwrap().iter().filter_map(Value::as_str)
                .flat_map(|line| [line, "\n"]))
        }
        "error" => Box::new([output["ename"].as_str().unwrap_or("Error"), ": ", output["evalue"].as_str().unwrap_or("")].into_iter()),
        _ => text_parts(&output["data"]["text/plain"])
            .unwrap_or_else(|| Box::new(std::iter::once("[Rich output has no supported text/PNG/JPEG/GIF representation; its data is preserved.]"))),
    };
    visible_text(parts)
}

fn visible_text<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let mut result = String::new();
    let mut raw = parts.flat_map(str::chars);
    let mut clipped = false;
    {
        // Bound both visible text and scanning of invisible escape sequences.
        let mut chars = raw.by_ref().take(64 * 1024).peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                if chars.next() == Some('[') {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
            } else if !c.is_control() || "\n\t\r".contains(c) {
                result.push(c);
            }
            if result.len() >= 64 * 1024 {
                clipped = true;
                break;
            }
        }
    }
    if clipped || raw.next().is_some() {
        result
            .push_str("\n[Output display limited to 64 KiB; full output remains in the notebook.]");
    }
    result
}

#[cfg(test)]
mod tests;
