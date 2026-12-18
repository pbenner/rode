//! Lossless Quarto source decomposition. CommonMark identifies real top-level
//! fences; untouched blocks retain their exact bytes, including CRLF and options.
//! Execution outputs remain in RODE RAM, never in the .qmd source document.
use anyhow::{Context, Result, ensure};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
fn digest(source: &str) -> String {
    format!("{:x}", Sha256::digest(source.as_bytes()))
}

fn text(value: &Value) -> Result<String> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Array(lines) => lines
            .iter()
            .map(|s| s.as_str().context("Invalid cell source"))
            .collect::<Result<Vec<_>>>()
            .map(|v| v.concat()),
        _ => anyhow::bail!("Missing cell source"),
    }
}
fn front_matter(source: &str) -> usize {
    let mut at = 0;
    for (i, line) in source.split_inclusive('\n').enumerate() {
        at += line.len();
        if i == 0
            && line
                .trim_end_matches(['\r', '\n'])
                .trim_start_matches('\u{feff}')
                != "---"
        {
            return 0;
        }
        if i > 0 && matches!(line.trim_end_matches(['\r', '\n']), "---" | "...") {
            return at;
        }
    }
    0
}
fn language(info: &str) -> Option<&str> {
    let inner = info.strip_prefix('{')?.strip_suffix('}')?.trim();
    let name = inner.split([',', ' ', '\t']).next()?;
    (!name.is_empty() && !name.starts_with(['=', '.', '#'])).then_some(name)
}
fn kernel_language(lang: &str) -> Option<(&'static str, &'static str)> {
    match lang {
        "python" => Some(("python", "python3")),
        "r" | "R" => Some(("r", "ir")),
        "julia" => Some(("julia", "julia")),
        _ => None,
    }
}
fn cell(
    kind: &str,
    body: &str,
    original: &str,
    before: &str,
    after: &str,
    lang: &str,
    index: usize,
) -> Value {
    let mut c = json!({"id":format!("quarto-{index}"),"cell_type":kind,"source":body,"metadata":{"quarto_source":{"original":original,"source_digest":digest(body),"kind":kind,"before":before,"after":after,"language":lang}}});
    if kind == "code" {
        c["outputs"] = json!([]);
        c["execution_count"] = Value::Null;
    }
    c
}
/// Decode without starting Quarto, a kernel or any document-provided code.
pub fn decode(source: &str) -> Result<String> {
    let header = front_matter(source);
    let mut chunks = Vec::new();
    let mut depth = 0;
    for (event, range) in Parser::new_ext(&source[header..], Options::all()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                if depth == 0
                    && let Some(lang) = language(&info)
                {
                    let fence_start = range.start + header;
                    let line_start = source[..fence_start].rfind('\n').map_or(0, |at| at + 1);
                    let start = if source[line_start..fence_start].chars().all(|c| c == ' ') {
                        line_start
                    } else {
                        fence_start
                    };
                    chunks.push((start..range.end + header, lang.to_owned()));
                }
                depth += 1;
            }
            Event::Start(_) => depth += 1,
            Event::End(_) => depth -= 1,
            _ => {}
        }
    }
    let config: serde_yaml_ng::Value = if header > 0 {
        let yaml = source[..header].lines().skip(1).collect::<Vec<_>>();
        serde_yaml_ng::from_str(&yaml[..yaml.len() - 1].join("\n"))
            .context("Invalid Quarto YAML front matter")?
    } else {
        serde_yaml_ng::Value::Null
    };
    let configured = config["jupyter"]
        .as_str()
        .or_else(|| config["jupyter"]["kernelspec"]["name"].as_str());
    let primary = match configured {
        Some("python3" | "python") => ("python", "python3"),
        Some("ir") => ("r", "ir"),
        Some(name) if name.starts_with("julia") => ("julia", "julia"),
        _ => chunks
            .iter()
            .find_map(|(_, l)| kernel_language(l))
            .unwrap_or(("python", "python3")),
    };
    let kernel = configured.unwrap_or(primary.1);
    let mut cells = Vec::new();
    if header > 0 {
        cells.push(cell(
            "raw",
            &source[..header],
            &source[..header],
            "",
            "",
            "yaml",
            0,
        ));
    }
    let mut previous = header;
    for (range, lang) in chunks {
        let block = &source[range.clone()];
        let Some(first) = block.find('\n') else {
            continue;
        };
        let trimmed = block.trim_end_matches(['\r', '\n']);
        let Some(last) = trimmed.rfind('\n') else {
            continue;
        };
        let close = trimmed[last + 1..].trim();
        let fence = block.trim_start().chars().next().unwrap();
        if close.len() < 3 || !close.chars().all(|c| c == fence) {
            continue;
        }
        let gap = &source[previous..range.start];
        let prefix = if !gap.is_empty() && gap.trim().is_empty() {
            gap
        } else {
            ""
        };
        if !gap.trim().is_empty() {
            cells.push(cell("markdown", gap, gap, "", "", "", cells.len()));
        }
        let mut body_end = last.max(first + 1);
        if body_end > first + 1 && block.as_bytes()[body_end - 1] == b'\r' {
            body_end -= 1;
        }
        // A non-primary engine remains visible/editable but is never submitted to
        // the wrong Jupyter kernel. Quarto render still executes its own engines.
        let kind = if kernel_language(&lang).is_some_and(|(l, _)| l == primary.0) {
            "code"
        } else {
            "raw"
        };
        let before = format!("{prefix}{}", &block[..first + 1]);
        let original = format!("{prefix}{block}");
        let after = if body_end == first + 1 {
            format!(
                "{}{}",
                if before.ends_with("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                },
                &block[body_end..]
            )
        } else {
            block[body_end..].into()
        };
        let indent = block.chars().take_while(|c| *c == ' ').count();
        let indentation = " ".repeat(indent);
        let body = block[first + 1..body_end]
            .split_inclusive('\n')
            .map(|line| line.strip_prefix(&indentation).unwrap_or(line))
            .collect::<String>();
        let mut c = cell(kind, &body, &original, &before, &after, &lang, cells.len());
        c["metadata"]["quarto_source"]["indent"] = indentation.into();
        cells.push(c);
        previous = range.end;
    }
    if previous < source.len() {
        let s = &source[previous..];
        if s.trim().is_empty()
            && let Some(last) = cells.last_mut()
        {
            for key in ["original", "after"] {
                let value = last["metadata"]["quarto_source"][key]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
                    + s;
                last["metadata"]["quarto_source"][key] = value.into();
            }
        } else {
            cells.push(cell("markdown", s, s, "", "", "", cells.len()));
        }
    }
    if cells.is_empty() {
        cells.push(cell("markdown", source, source, "", "", "", 0));
    }
    Ok(serde_json::to_string(
        &json!({"nbformat":4,"nbformat_minor":5,"metadata":{"kernelspec":{"name":kernel,"display_name":primary.0,"language":primary.0},"language_info":{"name":primary.0}},"cells":cells}),
    )?)
}
fn longest_fence(source: &str, marker: char) -> usize {
    source
        .lines()
        .map(|l| l.trim_start().chars().take_while(|c| *c == marker).count())
        .max()
        .unwrap_or(0)
}
/// Reassemble sources, preserving exact untouched chunks and safe fences after edits.
pub fn encode(notebook: &str) -> Result<String> {
    let book: Value = serde_json::from_str(notebook)?;
    ensure!(book["nbformat"] == 4, "Expected nbformat 4");
    let mut result = String::new();
    let default_language = book["metadata"]["language_info"]["name"]
        .as_str()
        .unwrap_or("python");
    for cell in book["cells"].as_array().context("Missing cells")? {
        let source = text(&cell["source"])?;
        let kind = cell["cell_type"].as_str().context("Missing cell type")?;
        let saved = &cell["metadata"]["quarto_source"];
        let unchanged = saved["source_digest"].as_str() == Some(&digest(&source))
            && saved["kind"].as_str() == Some(kind);
        let fenced_raw = kind == "raw" && saved["before"].as_str().is_some_and(|s| !s.is_empty());
        let piece = if unchanged {
            saved["original"]
                .as_str()
                .context("Missing original Quarto block")?
                .into()
        } else if kind == "code" || fenced_raw {
            let indent = saved["indent"].as_str().unwrap_or_default();
            let source = source
                .split_inclusive('\n')
                .map(|line| format!("{indent}{line}"))
                .collect::<String>();
            let before = saved["before"].as_str().unwrap_or("");
            let marker = if before.trim_start().starts_with('~') {
                '~'
            } else {
                '`'
            };
            let needed = (longest_fence(&source, marker) + 1).max(3);
            let old = before
                .trim_start()
                .chars()
                .take_while(|c| *c == marker)
                .count();
            if old >= 3 && saved["kind"].as_str() == Some(kind) {
                let old_fence = marker.to_string().repeat(old);
                let fence = marker.to_string().repeat(needed.max(old));
                let before = before.replacen(&old_fence, &fence, 1);
                let after = saved["after"]
                    .as_str()
                    .unwrap_or("\n```\n")
                    .replacen(&old_fence, &fence, 1);
                format!("{before}{source}{after}")
            } else {
                let lang = saved["language"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(default_language);
                let fence = marker.to_string().repeat(needed.max(old));
                format!("{fence}{{{lang}}}\n{source}\n{fence}\n")
            }
        } else {
            source
        };
        if !result.is_empty() && !result.ends_with('\n') && !piece.starts_with(['\r', '\n']) {
            result.push('\n');
        }
        result.push_str(&piece);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_preserves_yaml_options_nested_and_literal_fences_and_line_endings() {
        for source in [
            "",
            "hello",
            "---\r\ntitle: 日本語\r\njupyter: python3\r\n---\r\n\r\n# Intro\r\n\r\n```{python}\r\n#| label: fig-one\r\nprint(42)\r\n```\r\n\r\ntext\r\n",
            "````markdown\n```{python}\nx\n```\n````\n",
            "> ```{python}\n> x\n> ```\n",
            "```{python}\nunterminated",
            "```{python}\n```\n",
            "---\njupyter: python3\n---\n\n```{python}\n#| eval: false\nx=1\n```\n\n",
        ] {
            assert_eq!(encode(&decode(source).unwrap()).unwrap(), source);
        }
    }
    #[test]
    fn edits_preserve_attributes_and_widen_fences_without_running_other_engines() {
        let source = "---\ntitle: Demo\n---\n\n```{python my-label, echo=FALSE}\n#| warning: false\nprint(1)\n```\n\n```{r}\n1+1\n```\n";
        let mut book: Value = serde_json::from_str(&decode(source).unwrap()).unwrap();
        assert_eq!(book["cells"][1]["cell_type"], "code");
        assert_eq!(book["cells"][2]["cell_type"], "raw");
        book["cells"][1]["source"] = "print('```')\n```".into();
        let edited = encode(&book.to_string()).unwrap();
        assert!(edited.contains("````{python my-label, echo=FALSE}\n"));
        assert!(edited.ends_with("```{r}\n1+1\n```\n"));
        assert_eq!(encode(&decode(&edited).unwrap()).unwrap(), edited);
    }

    #[test]
    fn edits_and_added_cells_keep_unchanged_fences_separate() {
        let source = "# Heading\n\n```{python}\nx = 42\n```";
        let mut book: Value = serde_json::from_str(&decode(source).unwrap()).unwrap();
        book["cells"][0]["source"] = "# Edited".into();
        book["cells"].as_array_mut().unwrap().push(json!({
            "cell_type":"markdown", "source":"Tail", "metadata":{}
        }));
        let edited = encode(&book.to_string()).unwrap();
        assert_eq!(edited, "# Edited\n```{python}\nx = 42\n```\nTail");
        let reopened: Value = serde_json::from_str(&decode(&edited).unwrap()).unwrap();
        assert_eq!(reopened["cells"][1]["cell_type"], "code");
        assert_eq!(reopened["cells"][1]["source"], "x = 42");
        assert_eq!(encode(&reopened.to_string()).unwrap(), edited);
    }

    #[test]
    fn yaml_tags_and_non_json_metadata_round_trip_without_evaluation() {
        let source = "---\njupyter: python3\ndate: !expr Sys.Date()\nparams:\n  1: one\n---\n\n```{python}\nprint(42)\n```\n";
        let book: Value = serde_json::from_str(&decode(source).unwrap()).unwrap();
        assert_eq!(book["metadata"]["kernelspec"]["name"], "python3");
        assert_eq!(book["cells"][0]["cell_type"], "raw");
        assert_eq!(encode(&book.to_string()).unwrap(), source);
    }
}
