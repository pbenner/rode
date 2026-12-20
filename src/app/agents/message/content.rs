//! Protect rich-output spans from Markdown processing, leaving code examples literal.
use pulldown_cmark::{Event, Options, Parser, Tag};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

/// One recognized TeX expression and whether it uses display layout.
pub(super) struct Formula {
    /// TeX source with its delimiters and normalized Markdown container prefixes.
    pub source: String,
    /// Whether the expression uses block/display layout instead of inline layout.
    pub display: bool,
}

/// Markdown rewritten with artwork slots and their byte-offset identities.
/// Recorded guards distinguish inserted separators from literal source text.
pub(super) struct Prepared {
    /// Rewritten Markdown containing synthetic code slots for recognized artwork.
    pub text: String,
    /// Slot start byte offset in `text` mapped to its index in `formulas`.
    pub offsets: HashMap<usize, usize>,
    /// Byte offsets of inserted separators that the renderer may remove.
    pub guards: HashSet<usize>,
    /// Original expressions in slot order.
    pub formulas: Vec<Formula>,
    /// Generated HTML references, keyed by their synthetic code-slot offset.
    pub visualizations: HashMap<usize, Visualization>,
}

pub(super) struct Visualization {
    pub position: usize,
    pub source: String,
    pub path: String,
}

enum Kind {
    Formula(bool),
    Visualization(String),
}

const VISUALIZE: &str = "\u{e200}visualize\u{e202}";

/// Replace recognized math and visualizations with slots, preserving code/link regions.
/// Offsets and guards address UTF-8 bytes in the returned Markdown, not source character indices.
pub(super) fn prepare(source: &str, options: Options) -> Prepared {
    if !source.contains(['\\', '$']) && !source.contains(VISUALIZE) {
        return Prepared {
            text: source.into(),
            offsets: HashMap::new(),
            guards: HashSet::new(),
            formulas: vec![],
            visualizations: HashMap::new(),
        };
    }
    let mut protected = vec![];
    let mut spans = vec![];
    let mut maths = HashMap::new();
    let mut quotes = vec![];
    for (event, range) in Parser::new_ext(source, options | Options::ENABLE_MATH).into_offset_iter()
    {
        match event {
            Event::InlineMath(math) => {
                maths.insert(range.start, format!("${math}$"));
                spans.push((range.clone(), Kind::Formula(false)));
            }
            Event::DisplayMath(math) => {
                maths.insert(range.start, format!("$${math}$$"));
                spans.push((range.clone(), Kind::Formula(true)));
            }
            Event::Start(Tag::BlockQuote(_)) => quotes.push(range),
            Event::Code(_)
            | Event::Html(_)
            | Event::InlineHtml(_)
            | Event::Start(Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. }) => {
                protected.push(range)
            }
            _ => {}
        }
    }
    protected.sort_by_key(|range| range.start);
    let bytes = source.as_bytes();
    let mut i = 0;
    let mut next = 0;
    let mut openings = [None, None];
    while i < bytes.len() {
        while next < protected.len() && protected[next].end <= i {
            next += 1;
        }
        if let Some(range) = protected.get(next)
            && range.contains(&i)
        {
            i = range.end;
            openings = [None, None];
            continue;
        }
        if bytes[i] != b'\\' {
            i += 1;
            continue;
        }
        match bytes.get(i + 1) {
            Some(b'(') => {
                openings[0].get_or_insert(i);
            }
            Some(b'[') => {
                openings[1].get_or_insert(i);
            }
            Some(close @ (b')' | b']')) => {
                let kind = usize::from(*close == b']');
                if let Some(start) = openings[kind].take() {
                    spans.push((start..i + 2, Kind::Formula(kind == 1)));
                }
            }
            _ => {}
        }
        i += 2;
    }
    // Parse the JSON before looking for the closing token: a quoted path may
    // itself contain delimiter characters. Incomplete streamed tokens stay text.
    #[derive(serde::Deserialize)]
    struct Reference {
        path: String,
    }
    for (start, _) in source.match_indices(VISUALIZE) {
        let payload = start + VISUALIZE.len();
        let mut json =
            serde_json::Deserializer::from_str(&source[payload..]).into_iter::<Reference>();
        if let Some(Ok(reference)) = json.next() {
            let end = payload + json.byte_offset();
            let tail = &source[end..];
            let whitespace = tail.len() - tail.trim_start().len();
            if tail[whitespace..].starts_with('\u{e201}') {
                spans.push((
                    start..end + whitespace + '\u{e201}'.len_utf8(),
                    Kind::Visualization(reference.path),
                ));
            }
        }
    }
    spans.sort_by_key(|(range, _)| range.start);
    let mut text = String::with_capacity(source.len());
    let mut formulas = vec![];
    let mut visualizations = HashMap::new();
    let mut offsets = HashMap::new();
    let mut guards = HashSet::new();
    let mut cursor = 0;
    let mut protected = protected.iter().peekable();
    for (Range { start, end }, kind) in spans {
        while protected.peek().is_some_and(|range| range.end <= start) {
            protected.next();
        }
        if start < cursor || protected.peek().is_some_and(|range| range.contains(&start)) {
            continue;
        }
        text.push_str(&source[cursor..start]);
        // Keep adjacent formulas/code spans from merging their backtick delimiters.
        // The event renderer removes only these recorded synthetic characters.
        guards.insert(text.len());
        text.push('\u{200b}');
        // Identify generated code slots by parser offsets, never by their content.
        // Literal agent text cannot spoof a slot, even if it contains the same marker.
        let offset = text.len();
        text.push_str("`\u{e000}`");
        guards.insert(text.len());
        text.push('\u{200b}');
        match kind {
            Kind::Visualization(path) => {
                visualizations.insert(
                    offset,
                    Visualization {
                        position: start,
                        source: source[start..end].into(),
                        path,
                    },
                );
            }
            Kind::Formula(display) => {
                offsets.insert(offset, formulas.len());
                formulas.push(Formula {
                    // Dollar math events already remove Markdown container prefixes.
                    // Apply the same treatment to bracket math before passing it to TeX.
                    source: maths.remove(&start).unwrap_or_else(|| {
                        let depth = quotes.iter().filter(|range| range.contains(&start)).count();
                        strip_quote_prefixes(&source[start..end], depth)
                    }),
                    display,
                });
            }
        }
        cursor = end;
    }
    text.push_str(&source[cursor..]);
    Prepared {
        text,
        offsets,
        guards,
        formulas,
        visualizations,
    }
}

fn strip_quote_prefixes(source: &str, depth: usize) -> String {
    if depth == 0 {
        return source.into();
    }
    source
        .split_inclusive('\n')
        .enumerate()
        .map(|(index, mut line)| {
            if index > 0 {
                for _ in 0..depth {
                    let Some(rest) = line.trim_start_matches([' ', '\t']).strip_prefix('>') else {
                        break;
                    };
                    line = rest.strip_prefix(' ').unwrap_or(rest);
                }
            }
            line
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visualizations_preserve_json_paths_and_only_replace_complete_prose_markers() {
        let marker = format!(
            "{VISUALIZE}{}\u{e201}",
            serde_json::json!({"path":".visualizations/springs λ #1%_x.html"})
        );
        let source = format!(
            "Before $x$. {marker} After.\n\n`{marker}`\n\n```text\n{marker}\n```\n\n    {marker}\n"
        );
        let prepared = prepare(&source, Options::empty());
        assert_eq!(prepared.visualizations.len(), 1);
        assert_eq!(prepared.formulas.len(), 1);
        let reference = prepared.visualizations.values().next().unwrap();
        assert_eq!(reference.path, ".visualizations/springs λ #1%_x.html");
        assert_eq!(reference.source, marker);
        for end in marker.char_indices().map(|(i, _)| i) {
            let incomplete = &marker[..end];
            let prepared = prepare(incomplete, Options::empty());
            assert!(prepared.visualizations.is_empty());
            assert_eq!(prepared.text, incomplete);
        }
        for malformed in [
            format!("{VISUALIZE}{{bad}}\u{e201}"),
            format!("{VISUALIZE}{{\"path\":3}}\u{e201}"),
            format!("{VISUALIZE}{{\"path\":\"a.html\"}}trailing\u{e201}"),
        ] {
            let prepared = prepare(&malformed, Options::empty());
            assert!(prepared.visualizations.is_empty());
            assert_eq!(prepared.text, malformed);
        }
    }

    #[test]
    fn recognises_both_delimiter_styles_without_consuming_code_or_links() {
        let source = r"Inline \(v\mapsto Rv\), $x_i$, display \[a=b\] and $$c=d$$.
`\(literal\)` and `$literal$` and [link](https://example.invalid/\(path\)).

```latex
\[code\] $code$
```

    \(indented\)

Escaped \\(literal\\) and \$5.";
        let prepared = prepare(source, Options::empty());
        assert_eq!(
            prepared
                .formulas
                .iter()
                .map(|formula| formula.source.as_str())
                .collect::<Vec<_>>(),
            [r"\(v\mapsto Rv\)", "$x_i$", r"\[a=b\]", "$$c=d$$"]
        );
        assert_eq!(
            prepared
                .formulas
                .iter()
                .map(|formula| formula.display)
                .collect::<Vec<_>>(),
            [false, false, true, true]
        );
        assert!(prepared.text.contains(r"\[code\] $code$"));
        assert!(prepared.text.contains(r"\(indented\)"));
    }

    #[test]
    fn streaming_unicode_and_marker_collisions_preserve_source() {
        for source in [r"α \(x", r"α \[x", "`\u{e000}rode-math-0` and \\(literal)"] {
            assert_eq!(prepare(source, Options::empty()).text, source);
        }
        let source = "`\u{e000}rode-math-0` and \\(x\\)";
        let prepared = prepare(source, Options::empty());
        assert_eq!(prepared.formulas[0].source, r"\(x\)");
        assert_eq!(prepared.offsets.len(), 1);
    }

    #[test]
    fn multiline_math_excludes_markdown_quote_prefixes() {
        for (source, expected) in [
            ("> $$\n> x_i > 0\n> $$", "$$\nx_i > 0\n$$"),
            ("> \\[\n> x_i > 0\n> \\]", "\\[\nx_i > 0\n\\]"),
            ("> > \\[\n> > x_i > 0\n> > \\]", "\\[\nx_i > 0\n\\]"),
        ] {
            let prepared = prepare(source, Options::empty());
            assert_eq!(prepared.formulas.len(), 1);
            assert_eq!(prepared.formulas[0].source, expected);
        }
    }
}
