//! Standard math shorthands missing from the native parser's command catalog.
//! Expand only known control words, leaving text, metadata and unknown commands
//! intact. The original source remains the cache key and clipboard content.

const MAX_EXPANDED: usize = 64 * 1024;

pub(super) fn parse(source: &str, display: bool) -> Result<latex_rust::MathNode, String> {
    // Prefer native handling, including any commands supported by a later
    // dependency update. Only unsupported input needs a compatibility pass.
    let error = match latex_rust::parse(source) {
        Ok(ast) => return Ok(ast),
        Err(error) => error,
    };
    let expanded = expand(source, display)?;
    if expanded == source {
        return Err(error.to_string());
    }
    latex_rust::parse(&expanded).map_err(|error| error.to_string())
}

fn expand(source: &str, display: bool) -> Result<String, String> {
    let mut output = String::with_capacity(source.len());
    rewrite(source, display, 0, &mut output)?;
    Ok(output)
}

fn rewrite(source: &str, display: bool, depth: usize, output: &mut String) -> Result<(), String> {
    if depth > latex_rust::DEFAULT_MAX_NESTING_DEPTH {
        return Err("Math shorthand nesting exceeds the rendering limit".into());
    }
    let mut at = 0;
    while at < source.len() {
        if source.as_bytes()[at] == b'%' {
            let end = comment_end(source, at);
            output.push_str(&source[at..end]);
            at = end;
        } else if source.as_bytes()[at] != b'\\' {
            let ch = source[at..].chars().next().unwrap();
            output.push(ch);
            at += ch.len_utf8();
        } else {
            let start = at;
            at = command_end(source, at);
            let name = &source[start + 1..at];
            if let Some(alias) = alias(name) {
                output.push_str(alias);
            } else if matches!(name, "mod" | "pmod" | "pod") {
                let argument = argument(source, &mut at)?;
                // AMSmath uses 18mu in displays, 12mu for inline \mod and
                // 8mu for inline \pmod/\pod; the space after "mod" is 6mu.
                // https://www.latex-project.org/help/documentation/amsldoc.pdf
                output.push_str(if display {
                    r"\hspace{18mu}"
                } else if name == "mod" {
                    r"\hspace{12mu}"
                } else {
                    r"\hspace{8mu}"
                });
                if name != "mod" {
                    output.push('(');
                }
                if name != "pod" {
                    output.push_str(r"\mathrm{mod}\hspace{6mu}");
                }
                rewrite(argument, display, depth + 1, output)?;
                if name != "mod" {
                    output.push(')');
                }
            } else {
                output.push_str(&source[start..at]);
            }
            // These arguments are text, names, dimensions or color data, not
            // math. Never reinterpret a command spelling embedded inside them.
            for _ in 0..literal_arguments(name) {
                let start = at;
                argument(source, &mut at)?;
                output.push_str(&source[start..at]);
            }
        }
        if output.len() > MAX_EXPANDED {
            return Err("Expanded math exceeds the rendering limit".into());
        }
    }
    Ok(())
}

fn alias(name: &str) -> Option<&'static str> {
    Some(match name {
        "bmod" => r"\hspace{5mu}\mathrm{mod}\hspace{5mu}",
        "lbrace" => r"\{",
        "rbrace" => r"\}",
        "lbrack" => "[",
        "rbrack" => "]",
        "enspace" | "enskip" => r"\hspace{9mu}",
        "thinspace" => r"\,",
        "medspace" => r"\:",
        "thickspace" => r"\;",
        "negthinspace" => r"\!",
        "negmedspace" => r"\hspace{-4mu}",
        "negthickspace" => r"\hspace{-5mu}",
        "textnormal" => r"\text",
        _ => return None,
    })
}

fn literal_arguments(name: &str) -> usize {
    match name {
        "text" | "textnormal" | "mbox" | "operatorname" | "label" | "ref" | "begin" | "end"
        | "hspace" | "color" | "textcolor" | "colorbox" => 1,
        "fcolorbox" | "rule" => 2,
        "definecolor" => 3,
        _ => 0,
    }
}

fn command_end(source: &str, start: usize) -> usize {
    let mut at = start + 1;
    let Some(ch) = source[at..].chars().next() else {
        return at;
    };
    if ch.is_ascii_alphabetic() {
        while source
            .as_bytes()
            .get(at)
            .is_some_and(u8::is_ascii_alphabetic)
        {
            at += 1;
        }
        at
    } else {
        at + ch.len_utf8()
    }
}

fn comment_end(source: &str, at: usize) -> usize {
    source[at..]
        .find('\n')
        .map_or(source.len(), |end| at + end + 1)
}

/// Consume one TeX argument: a balanced group, a control sequence or one Unicode
/// character. Comments and escaped braces cannot end a group prematurely.
fn argument<'a>(source: &'a str, at: &mut usize) -> Result<&'a str, String> {
    loop {
        while let Some(ch) = source[*at..].chars().next().filter(|ch| ch.is_whitespace()) {
            *at += ch.len_utf8();
        }
        if source.as_bytes().get(*at) == Some(&b'%') {
            *at = comment_end(source, *at);
        } else {
            break;
        }
    }
    let start = *at;
    match source.as_bytes().get(start) {
        None | Some(b'}' | b'$') => return Err("Math shorthand is missing its argument".into()),
        Some(b'{') => {
            let mut nesting = 1;
            *at += 1;
            while *at < source.len() {
                match source.as_bytes()[*at] {
                    b'\\' => *at = command_end(source, *at),
                    b'%' => *at = comment_end(source, *at),
                    b'{' => {
                        nesting += 1;
                        *at += 1;
                    }
                    b'}' => {
                        nesting -= 1;
                        *at += 1;
                        if nesting == 0 {
                            return Ok(&source[start..*at]);
                        }
                    }
                    _ => *at += source[*at..].chars().next().unwrap().len_utf8(),
                }
            }
            return Err("Math shorthand has an unclosed argument".into());
        }
        Some(b'\\') => *at = command_end(source, start),
        _ => *at += source[*at..].chars().next().unwrap().len_utf8(),
    }
    Ok(&source[start..*at])
}

#[cfg(test)]
mod tests;
