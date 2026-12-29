//! Revisioned Unicode text operations for persistent collaboration providers.
//!
//! The JSON-RPC `open`, `close`, `edit` and `cursor` messages follow Teamtype's
//! documented editor protocol. RODE providers use bounded JSON lines on stdio;
//! an adapter may translate framing for the collaboration engine it controls.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// Maximum individual source snapshot, in UTF-8 bytes.
pub const TEXT_LIMIT: usize = 1024 * 1024;
/// Maximum edits in one atomic delta.
pub const EDIT_LIMIT: usize = 128;
/// Maximum encoded provider message.
pub const MESSAGE_LIMIT: usize = 8 * 1024 * 1024;
/// Zero-based line and Unicode scalar column; neither bytes nor UTF-16 units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    /// Zero-based line.
    pub line: usize,
    /// Zero-based Unicode scalar column.
    pub character: usize,
}
/// Positions refer to the unmodified source snapshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Range {
    /// Inclusive start.
    pub start: Position,
    /// Exclusive end.
    pub end: Position,
}
/// One replacement in an atomic non-overlapping delta.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    /// Original source range.
    pub range: Range,
    /// New UTF-8 text.
    pub replacement: String,
}
/// A daemon notification is applicable only to its captured editor revision.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Change {
    /// Absolute file URI on the captured project host.
    pub uri: String,
    /// Last editor revision observed by the provider.
    pub revision: u64,
    /// Atomic source replacements.
    pub delta: Vec<Edit>,
}
/// Remote participant selections, retained independently of the visible tab.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Cursor {
    /// Provider-owned peer identity.
    pub userid: String,
    /// Optional display name.
    pub name: Option<String>,
    /// Absolute file URI.
    pub uri: String,
    /// Active ends are the range ends; reversed selections are allowed.
    pub ranges: Vec<Range>,
}

/// Translate an exact Unicode position, rejecting out-of-range locations.
pub fn offset(text: &str, position: Position) -> Result<usize> {
    let mut start = 0;
    for _ in 0..position.line {
        start += text[start..]
            .find('\n')
            .ok_or_else(|| anyhow::anyhow!("Collaboration line is out of range"))?
            + 1;
    }
    let line = text[start..].split('\n').next().unwrap_or_default();
    let column = line
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(line.len()))
        .nth(position.character)
        .ok_or_else(|| anyhow::anyhow!("Collaboration column is out of range"))?;
    Ok(start + column)
}
/// Translate a byte boundary into a protocol position.
pub fn position(text: &str, byte: usize) -> Position {
    let prefix = &text[..byte];
    Position {
        line: prefix.bytes().filter(|b| *b == b'\n').count(),
        character: prefix
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .chars()
            .count(),
    }
}
/// Compute one minimal contiguous replacement without splitting a Unicode scalar.
pub fn difference(before: &str, after: &str) -> Vec<Edit> {
    if before == after {
        return Vec::new();
    }
    let prefix: usize = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let suffix: usize = before[prefix..]
        .chars()
        .rev()
        .zip(after[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    vec![Edit {
        range: Range {
            start: position(before, prefix),
            end: position(before, before.len() - suffix),
        },
        replacement: after[prefix..after.len() - suffix].into(),
    }]
}
/// Validate every range and budget before publishing any source mutation.
pub fn apply(text: &str, delta: &[Edit]) -> Result<String> {
    ensure!(
        text.len() <= TEXT_LIMIT && delta.len() <= EDIT_LIMIT,
        "Collaboration source or delta exceeds its limit"
    );
    let mut edits = Vec::with_capacity(delta.len());
    let mut added = 0usize;
    for edit in delta {
        let start = offset(text, edit.range.start)?;
        let end = offset(text, edit.range.end)?;
        ensure!(start <= end, "Collaboration edit range is reversed");
        added = added
            .checked_add(edit.replacement.len())
            .ok_or_else(|| anyhow::anyhow!("Collaboration delta is too large"))?;
        ensure!(
            added <= TEXT_LIMIT,
            "Collaboration replacements exceed their limit"
        );
        edits.push((start, end, &edit.replacement));
    }
    edits.sort_by_key(|(start, end, _)| (*start, *end));
    ensure!(
        edits.windows(2).all(|pair| pair[0].1 <= pair[1].0),
        "Collaboration ranges overlap"
    );
    let removed: usize = edits.iter().map(|(start, end, _)| end - start).sum();
    ensure!(
        text.len() - removed + added <= TEXT_LIMIT,
        "Collaborative text exceeds 1 MiB"
    );
    let mut result = String::with_capacity(text.len() - removed + added);
    let mut previous = 0;
    for (start, end, replacement) in edits {
        result.push_str(&text[previous..start]);
        result.push_str(replacement);
        previous = end;
    }
    result.push_str(&text[previous..]);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_edits_and_diff_roundtrip() {
        for (before, after) in [
            ("a😀b\nλ", "a🦀b\nλ!"),
            ("", "hello"),
            ("hello", ""),
            ("same", "same"),
            ("x\r\ny", "x\r\nαy"),
        ] {
            assert_eq!(apply(before, &difference(before, after)).unwrap(), after);
        }
        assert_eq!(
            offset(
                "😀λ\nz",
                Position {
                    line: 0,
                    character: 2
                }
            )
            .unwrap(),
            6
        );
        assert!(
            offset(
                "a\nb",
                Position {
                    line: 0,
                    character: 2
                }
            )
            .is_err()
        );
    }
    #[test]
    fn invalid_atomic_edits_never_produce_a_partial_document() {
        let valid = difference("abcd", "abXd").remove(0);
        assert!(apply("abcd", &[valid.clone(), valid]).is_err());
        let mut bad = difference("a", "b").remove(0);
        bad.range.end.character = 2;
        assert!(apply("a", &[bad]).is_err());
        assert!(apply("a", &difference("a", &"x".repeat(TEXT_LIMIT + 1))).is_err());
    }
}
