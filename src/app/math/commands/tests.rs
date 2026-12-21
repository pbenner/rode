use super::*;
use latex_rust::{Dim, MathFont, MathStyle};

fn layout(source: &str, display: bool, font: &MathFont) -> latex_rust::MathBox {
    let ast = parse(source, display).unwrap_or_else(|e| panic!("{source}: {e}"));
    latex_rust::layout(
        &ast,
        font,
        if display {
            MathStyle::Display
        } else {
            MathStyle::Text
        },
    )
    .unwrap_or_else(|e| panic!("{source}: {e}"))
}

#[test]
fn modular_commands_accept_tex_arguments_and_use_inline_spacing() {
    let font = MathFont::stix_two_math().unwrap();
    for (source, difference) in [
        (r"x\pmod n", 10),
        (r"x\pod{n_{i+1}}", 10),
        (r"x\mod\alpha", 6),
    ] {
        let display = layout(source, true, &font);
        let inline = layout(source, false, &font);
        assert_eq!(
            &display.width - &inline.width,
            Dim::ratio(difference, 18),
            "{source}"
        );
    }
    for source in [
        r"x\bmod 1",
        r"x\pmod{n_{i+1}}",
        r"x\mod λ",
        r"x\pod\alpha",
        "x\\pmod % comment containing }\n{n}",
        r"x\pmod{\{n\}}",
        r"x\pmod{a\bmod n}",
    ] {
        for display in [false, true] {
            let tree = layout(source, display, &font);
            assert!(!tree.width.is_zero(), "{source}");
        }
    }
}

#[test]
fn spacing_delimiter_and_text_aliases_render_in_both_math_styles() {
    let font = MathFont::stix_two_math().unwrap();
    for source in [
        r"\left\lbrace x\right\rbrace",
        r"\left\lbrack x\right\rbrack",
        r"x\enspace y",
        r"x\enskip y",
        r"x\thinspace y",
        r"x\medspace y",
        r"x\thickspace y",
        r"x\negthinspace y",
        r"x\negmedspace y",
        r"x\negthickspace y",
        r"\textnormal{a value}",
    ] {
        for display in [false, true] {
            assert!(!layout(source, display, &font).width.is_zero(), "{source}");
        }
    }
}

#[test]
fn literal_arguments_comments_escapes_and_longer_control_words_are_preserved() {
    for source in [
        r"\text{literal \bmod and \thinspace}",
        r"\operatorname{mod\bmod}x",
        r"x\label{tag\pmod}",
        r"\ref{tag\pmod}",
        r"\\bmod",
        r"\bmodulus x",
        r"\thinspaces x",
        "x% \\pmod{ignored}\ny",
        r"\text{nested {\bmod} and escaped \{ braces \}}",
    ] {
        assert_eq!(expand(source, true).unwrap(), source);
    }
    let source = r"\textnormal{literal \bmod}+a\bmod n";
    let expanded = expand(source, true).unwrap();
    assert!(expanded.starts_with(r"\text{literal \bmod}+a"));
    assert!(expanded.ends_with(r"\mathrm{mod}\hspace{5mu} n"));
    assert!(latex_rust::parse(&expand(r"\bmodulus x", true).unwrap()).is_err());
    assert!(latex_rust::parse(&expand(r"a\bmod n+\unknown", true).unwrap()).is_err());
}

#[test]
fn missing_unclosed_and_deeply_nested_arguments_fail_without_partial_expansion() {
    for source in [
        r"\pmod",
        r"\pod{n",
        r"\mod}",
        r"\pmod$$",
        r"\pmod% nothing else",
    ] {
        assert!(expand(source, true).is_err(), "{source}");
    }
    let nested = format!("{}x{}", r"\pmod{".repeat(40), "}".repeat(40));
    assert!(expand(&nested, true).is_err());
}
