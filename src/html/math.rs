//! Offline TeX fallback. Keep upstream assets unchanged; the browser receives
//! fonts as data URLs, without project-host reads or an external CDN.
use base64::Engine as _;
use std::sync::OnceLock;

pub(super) fn script() -> &'static str {
    static SCRIPT: OnceLock<String> = OnceLock::new();
    SCRIPT.get_or_init(|| {
        let css = stylesheet();
        let mut script =
            String::from("(() => { const module = {exports:{}}; const exports = module.exports;\n");
        script.push_str(include_str!("../../assets/katex/katex.min.js"));
        script.push_str("\nconst katex = module.exports; const require = () => katex;\n");
        script.push_str(include_str!("../../assets/katex/auto-render.min.js"));
        script.push_str("\nconst renderMathInElement = module.exports;\n");
        script.push_str("\nconst css = ");
        script.push_str(&serde_json::to_string(&css).unwrap());
        script.push_str(";\n");
        script.push_str(include_str!("math.js"));
        script.push_str("\n})()");
        script
    })
}

/// Keep the upstream copy handler private. Clipboard conversion must also work
/// with document scripts disabled, without changing the user's selection.
pub(super) fn selection() -> &'static str {
    static SCRIPT: OnceLock<String> = OnceLock::new();
    SCRIPT.get_or_init(|| {
        include_str!("selection.js").replace(
            "/* COPY_TEX */",
            include_str!("../../assets/katex/copy-tex.min.js"),
        )
    })
}

fn stylesheet() -> String {
    macro_rules! fonts {
        ($($name:literal),* $(,)?) => {[$((concat!($name, ".woff2"),
            include_bytes!(concat!("../../assets/katex/fonts/", $name, ".woff2")).as_slice())),*]};
    }
    let mut css = include_str!("../../assets/katex/katex.min.css").to_owned();
    for (name, bytes) in fonts![
        "KaTeX_AMS-Regular",
        "KaTeX_Caligraphic-Bold",
        "KaTeX_Caligraphic-Regular",
        "KaTeX_Fraktur-Bold",
        "KaTeX_Fraktur-Regular",
        "KaTeX_Main-Bold",
        "KaTeX_Main-BoldItalic",
        "KaTeX_Main-Italic",
        "KaTeX_Main-Regular",
        "KaTeX_Math-BoldItalic",
        "KaTeX_Math-Italic",
        "KaTeX_SansSerif-Bold",
        "KaTeX_SansSerif-Italic",
        "KaTeX_SansSerif-Regular",
        "KaTeX_Script-Regular",
        "KaTeX_Size1-Regular",
        "KaTeX_Size2-Regular",
        "KaTeX_Size3-Regular",
        "KaTeX_Size4-Regular",
        "KaTeX_Typewriter-Regular",
    ] {
        css = css.replace(
            &format!("url(fonts/{name})"),
            &format!(
                "url(data:font/woff2;base64,{})",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            ),
        );
        // All supported Chromium versions use WOFF2. Remove unused legacy
        // fallbacks so a font error cannot trigger a project-relative request.
        let stem = name.trim_end_matches(".woff2");
        for (extension, format) in [("woff", "woff"), ("ttf", "truetype")] {
            css = css.replace(
                &format!(",url(fonts/{stem}.{extension}) format(\"{format}\")"),
                "",
            );
        }
    }
    css
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_math_needs_no_font_files_or_network_requests() {
        let css = stylesheet();
        assert!(!css.contains("url(fonts/"));
        assert_eq!(css.matches("data:font/woff2;base64,").count(), 20);
    }

    #[test]
    fn bundled_assets_match_the_reviewed_upstream_snapshot() {
        use sha2::{Digest, Sha256};
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../assets/katex/manifest.json")).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/katex");
        for (path, info) in manifest["files"].as_object().unwrap() {
            let bytes = std::fs::read(root.join(path)).unwrap();
            assert_eq!(
                format!("{:x}", Sha256::digest(bytes)),
                info["sha256"],
                "{path}"
            );
        }
    }
}
