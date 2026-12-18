//! Included Quarto project-host provider. Codecs are pure source transforms;
//! publishing commands return literal argv for RODE's supervised terminals.
pub mod notebook;
use anyhow::{Context, Result, ensure};
use rode_extension_api::{
    manifest::Manifest,
    tool::{Reply, Request},
};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};
pub const ID: &str = "pbenner.quarto";

pub fn manifest(program: &Path) -> Result<Manifest> {
    let mut manifest: Manifest = serde_json::from_str(include_str!("../manifest.json"))?;
    let rode_extension_api::manifest::Contribution::ProjectTool { tool, .. } =
        &mut manifest.contributions[0]
    else {
        anyhow::bail!("Quarto manifest must declare its project tool");
    };
    tool.program = program
        .to_str()
        .context("Quarto provider path must be UTF-8")?
        .into();
    manifest.validate()?;
    Ok(manifest)
}
fn quarto(request: &Request) -> Result<String> {
    let program = request
        .settings
        .get("quarto")
        .map(|v| {
            v.as_str()
                .context("quarto must be an executable path or a PATH name")
        })
        .transpose()?
        .unwrap_or("quarto");
    ensure!(
        !program.is_empty()
            && !program.contains(['\0', '\r', '\n'])
            && (!program.contains('/') || Path::new(program).is_absolute()),
        "Set quarto to an absolute executable path or a PATH name"
    );
    Ok(program.into())
}
fn source(request: &Request) -> Result<PathBuf> {
    let path = PathBuf::from(
        request
            .path
            .as_deref()
            .context("Open and save a .qmd or .ipynb document first")?,
    );
    ensure!(
        path.is_absolute()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("qmd") || s.eq_ignore_ascii_case("ipynb")),
        "Open a .qmd or .ipynb document first"
    );
    let captured = request.document.as_ref().context(
        "Quarto publishing requires saved-file context from RODE; remove or refresh any older installed Quarto manifest, then save the document before rendering",
    )?;
    ensure!(
        !captured.modified,
        "Save the document before rendering or previewing it"
    );
    let revision = captured
        .revision
        .as_deref()
        .context("Save the document before rendering")?;
    let mut file = std::fs::File::open(&path).context("Cannot open the saved document")?;
    let mut digest = Sha256::new();
    let mut block = [0; 64 * 1024];
    loop {
        let count = file
            .read(&mut block)
            .context("Cannot read the saved document")?;
        if count == 0 {
            break;
        }
        digest.update(&block[..count]);
    }
    ensure!(
        format!("{:x}", digest.finalize()) == revision,
        "The document changed on disk; reload and save it before rendering or previewing it"
    );
    Ok(path)
}
/// A request never writes source files or starts detached background processes.
pub fn handle(request: Request) -> Result<Reply> {
    ensure!(
        request.api == 1 && request.extension == ID,
        "Unsupported extension request"
    );
    let mut reply = Reply {
        api: 1,
        ..Default::default()
    };
    match request.operation.as_str() {
        "notebook.decode" => reply.text = Some(notebook::decode(&request.text)?),
        "notebook.encode" => reply.text = Some(notebook::encode(&request.text)?),
        "quarto.check" => {
            let program = quarto(&request)?;
            let output = Command::new(program).arg("--version").output().context("Quarto is not installed on this project host. Install Quarto from https://quarto.org/docs/get-started/ or configure its absolute path in this extension's settings")?;
            ensure!(
                output.status.success(),
                "Quarto version check failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            reply.output = format!(
                "Quarto {}\nRendering and previews run on the project host. Native cells use its Jupyter kernels.",
                String::from_utf8_lossy(&output.stdout).trim()
            );
        }
        operation => {
            let project = matches!(
                operation,
                "quarto.render-project" | "quarto.preview-project"
            );
            let preview = matches!(operation, "quarto.preview" | "quarto.preview-project");
            ensure!(
                project
                    || preview
                    || matches!(
                        operation,
                        "quarto.render"
                            | "quarto.render-html"
                            | "quarto.render-pdf"
                            | "quarto.render-docx"
                            | "quarto.render-slides"
                    ),
                "Unknown Quarto operation"
            );
            let program = quarto(&request)?;
            let target = if project {
                PathBuf::from(&request.root)
            } else {
                source(&request)?
            };
            reply.terminal = vec![
                program,
                if preview { "preview" } else { "render" }.into(),
                target
                    .to_str()
                    .context("Quarto requires a UTF-8 path")?
                    .into(),
            ];
            if preview {
                let port = request
                    .settings
                    .get("preview_port")
                    .map(|v| v.as_u64().context("preview_port must be an integer"))
                    .transpose()?
                    .unwrap_or(4200);
                ensure!(
                    (1024..=65535).contains(&port),
                    "preview_port must be between 1024 and 65535"
                );
                reply.terminal.extend([
                    "--no-browser".into(),
                    "--host".into(),
                    "127.0.0.1".into(),
                    "--port".into(),
                    port.to_string(),
                ]);
            } else if let Some(format) = match operation {
                "quarto.render-html" => Some("html"),
                "quarto.render-pdf" => Some("pdf"),
                "quarto.render-docx" => Some("docx"),
                "quarto.render-slides" => Some("revealjs"),
                _ => None,
            } {
                reply.terminal.extend(["--to".into(), format.into()]);
            }
            // Fail visibly before starting a terminal when the dependency is absent.
            let status = Command::new(&reply.terminal[0]).arg("--version").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().context("Quarto is not installed on this project host. Install it from https://quarto.org/docs/get-started/ or set the extension's quarto executable path")?;
            ensure!(
                status.success(),
                "Quarto could not start; run Quarto: Check installation"
            );
        }
    }
    reply.validate(&request.operation)?;
    Ok(reply)
}
