//! Protocol, saved-source admission and dependency failures are tested without
//! a renderer dependency; the optional real CLI test checks published output.
use rode_extension_api::{
    manifest::CommandInput,
    tool::{FileSnapshot, Request},
};
use rode_quarto::{ID, handle, notebook};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};
fn request(operation: &str, text: &str) -> Request {
    Request {
        api: 1,
        extension: ID.into(),
        operation: operation.into(),
        root: String::new(),
        path: None,
        text: text.into(),
        document: None,
        settings: BTreeMap::new(),
    }
}
fn saved_request(operation: &str, path: &Path) -> Request {
    let mut request = request(operation, "");
    request.root = path.parent().unwrap().to_str().unwrap().into();
    request.path = Some(path.to_str().unwrap().into());
    request.document = Some(FileSnapshot {
        revision: Some(format!(
            "{:x}",
            Sha256::digest(std::fs::read(path).unwrap())
        )),
        modified: false,
    });
    request
}

#[test]
fn publishing_uses_saved_files_and_keeps_notebook_outputs_out_of_requests() {
    let manifest = rode_quarto::manifest(Path::new("rode-quarto")).unwrap();
    assert!(
        manifest
            .project_tool()
            .unwrap()
            .commands
            .iter()
            .all(|command| command.input == CommandInput::File)
    );
}

#[test]
fn codec_is_available_without_quarto_and_invalid_input_cannot_replace_source() {
    let mut decode = request("notebook.decode", "# Hello\n\n```{python}\nx = 42\n```\n");
    decode
        .settings
        .insert("quarto".into(), json!("/not-installed/quarto"));
    let reply = handle(decode).unwrap();
    assert!(reply.terminal.is_empty());
    assert_eq!(
        notebook::encode(reply.text.as_deref().unwrap()).unwrap(),
        "# Hello\n\n```{python}\nx = 42\n```\n"
    );
    let mut check = request("quarto.check", "");
    check
        .settings
        .insert("quarto".into(), json!("/not-installed/quarto"));
    assert!(format!("{:#}", handle(check).unwrap_err()).contains("not installed"));
    assert!(handle(request("notebook.encode", "not JSON")).is_err());
    assert!(handle(request("notebook.decode", "---\ntitle: [bad\n---\n")).is_err());
}
#[test]
fn native_cells_preserve_configured_kernel_and_non_primary_chunks_and_safe_edits() {
    let source = "---\ntitle: Example\njupyter: python3\nformat: html\n---\n\n```{r}\n1+1\n```\n\n```{python}\nprint(42)\n```\n";
    let book: serde_json::Value = serde_json::from_str(&notebook::decode(source).unwrap()).unwrap();
    assert_eq!(book["metadata"]["kernelspec"]["name"], "python3");
    assert_eq!(book["cells"][1]["cell_type"], "raw");
    assert_eq!(book["cells"][2]["cell_type"], "code");
    assert_eq!(notebook::encode(&book.to_string()).unwrap(), source);
    let mut empty: serde_json::Value =
        serde_json::from_str(&notebook::decode("```{python}\n```\n").unwrap()).unwrap();
    empty["cells"][0]["source"] = "print(1)".into();
    assert_eq!(
        notebook::encode(&empty.to_string()).unwrap(),
        "```{python}\nprint(1)\n```\n"
    );
}

#[test]
#[cfg(unix)]
fn publishing_plans_keep_literal_paths_and_reject_unsaved_sources_and_invalid_ports() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let program = root.path().join("quarto");
    std::fs::write(&program, "#!/bin/sh\nprintf '%s\\n' 'fixture-version'\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = root.path().join("日本語 report; literal.qmd");
    let source = "# Saved source\n";
    std::fs::write(&path, source).unwrap();
    let mut render = saved_request("quarto.render-html", &path);
    render.settings.insert("quarto".into(), json!(program));
    let plan = handle(render.clone()).unwrap();
    assert_eq!(
        plan.terminal,
        vec![
            program.to_str().unwrap(),
            "render",
            path.to_str().unwrap(),
            "--to",
            "html"
        ]
    );
    render.operation = "quarto.preview".into();
    let plan = handle(render.clone()).unwrap();
    assert_eq!(
        plan.terminal,
        vec![
            program.to_str().unwrap(),
            "preview",
            path.to_str().unwrap(),
            "--no-browser",
            "--host",
            "127.0.0.1",
            "--port",
            "4200"
        ]
    );
    render.settings.insert("preview_port".into(), json!(1));
    assert!(handle(render.clone()).is_err());
    render.settings.remove("preview_port");
    render.document.as_mut().unwrap().modified = true;
    assert!(
        handle(render)
            .unwrap_err()
            .to_string()
            .contains("Save the document")
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
    let mut stale = saved_request("quarto.render-html", &path);
    stale.settings.insert("quarto".into(), json!(program));
    std::fs::write(&path, "# Changed outside RODE\n").unwrap();
    assert!(
        handle(stale)
            .unwrap_err()
            .to_string()
            .contains("changed on disk")
    );
    let mut invalid = saved_request("quarto.render-html", &path);
    invalid.settings.insert("quarto".into(), json!(false));
    assert!(
        handle(invalid)
            .unwrap_err()
            .to_string()
            .contains("quarto must")
    );
}
#[test]
fn real_quarto_publishes_the_same_saved_document_and_unsaved_edits_are_rejected() {
    let Some(program) = std::env::var_os("RODE_TEST_QUARTO") else {
        eprintln!("Set RODE_TEST_QUARTO for real Quarto render coverage");
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("日本語 report; literal.qmd");
    let source = "---\ntitle: Quarto extension integration\n---\n\n# Source fidelity\n\nAn equation: $E=mc^2$.\n";
    std::fs::write(&path, source).unwrap();
    let mut render = saved_request("quarto.render-html", &path);
    render
        .settings
        .insert("quarto".into(), json!(PathBuf::from(program)));
    let plan = handle(render.clone()).unwrap();
    assert_eq!(plan.terminal[2], path.to_str().unwrap());
    let output = Command::new(&plan.terminal[0])
        .args(&plan.terminal[1..])
        .current_dir(root.path())
        .env("XDG_CACHE_HOME", root.path().join("cache"))
        .env("XDG_DATA_HOME", root.path().join("data"))
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let html = std::fs::read_to_string(path.with_extension("html")).unwrap();
    assert!(html.contains("Source fidelity") && html.contains("Quarto extension integration"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), source);
    render.document.as_mut().unwrap().modified = true;
    assert!(
        handle(render)
            .unwrap_err()
            .to_string()
            .contains("Save the document")
    );
}

#[test]
fn indented_fences_execute_without_markup_indentation_and_keep_their_layout_after_editing() {
    let source = "  ```{python}\n  print(42)\n  ```\n";
    let mut book: serde_json::Value =
        serde_json::from_str(&notebook::decode(source).unwrap()).unwrap();
    assert_eq!(book["cells"][0]["source"], "print(42)");
    assert_eq!(notebook::encode(&book.to_string()).unwrap(), source);
    book["cells"][0]["source"] = "print(43)".into();
    assert_eq!(
        notebook::encode(&book.to_string()).unwrap(),
        source.replace("42", "43")
    );
}
