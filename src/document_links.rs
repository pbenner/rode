//! Link targets shared by native document previews. Documents never launch
//! programs or local files through their URI schemes.

/// A bounded web or email target suitable for an explicit browser action.
pub(crate) fn external(target: &str) -> Option<&str> {
    let target = target.trim();
    if target.len() > 8192 || target.chars().any(char::is_control) {
        return None;
    }
    let url = url::Url::parse(target).ok()?;
    match url.scheme() {
        "http" | "https" if url.host_str().is_some() => Some(target),
        "mailto" if !url.path().is_empty() => Some(target),
        _ => None,
    }
}

/// Explicit URLs in ordinary document text, excluding surrounding punctuation.
pub(crate) fn in_text(text: &str) -> impl Iterator<Item = (std::ops::Range<usize>, &str)> {
    text.split_inclusive(char::is_whitespace)
        .scan(0, |offset, word| {
            let start = *offset;
            *offset += word.len();
            Some((start, word.trim()))
        })
        .filter_map(|(start, word)| {
            let token = word.trim_start_matches(['(', '[', '{', '<', '"', '\'']);
            let start = start + word.len() - token.len();
            let mut token = token.trim_end_matches(['.', ',', ';', '!', '>', '"', '\'']);
            for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
                let excess = token
                    .matches(close)
                    .count()
                    .saturating_sub(token.matches(open).count());
                let trim = token
                    .chars()
                    .rev()
                    .take(excess)
                    .take_while(|ch| *ch == close)
                    .count();
                token = &token[..token.len() - trim];
            }
            external(token).map(|target| (start..start + token.len(), target))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_links_accept_web_and_mail_but_not_executable_or_file_schemes() {
        for target in [
            "https://example.com/a",
            "HTTP://example.com",
            "mailto:a@example.com",
        ] {
            assert!(external(target).is_some());
        }
        for target in [
            "javascript:alert(1)",
            "data:text/html,test",
            "file:///etc/passwd",
            "../file",
            "https://exa\nmple.com",
            "mailto:",
        ] {
            assert!(external(target).is_none(), "{target}");
        }
        let text = "Read (https://example.com/a_(b)), or <mailto:a@example.com>.";
        let links = in_text(text).collect::<Vec<_>>();
        assert_eq!(
            links.iter().map(|(_, url)| *url).collect::<Vec<_>>(),
            ["https://example.com/a_(b)", "mailto:a@example.com"]
        );
        for (range, url) in links {
            assert_eq!(&text[range], url);
        }
        // A long punctuation suffix must not repeatedly scan the entire token.
        let text = format!("α\t(https://example.com{}", ")".repeat(10_000));
        let links = in_text(&text).collect::<Vec<_>>();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].1, "https://example.com");
        assert_eq!(&text[links[0].0.clone()], "https://example.com");
    }
}
