//! Teamtype integration using only its documented CLI and editor protocol.
//! Teamtype is an external dependency, never linked or downloaded by this provider.
use anyhow::{Context, Result, ensure};
use rode_extension_api::{
    manifest::Manifest,
    tool::{Reply, Request},
};
use std::path::Path;
pub mod client;
pub const ID: &str = "pbenner.teamtype";

/// Publish executable metadata without starting Teamtype or accessing a project.
pub fn manifest(program: &Path) -> Result<Manifest> {
    let mut manifest: Manifest = serde_json::from_str(include_str!("../manifest.json"))?;
    for contribution in &mut manifest.contributions {
        match contribution {
            rode_extension_api::manifest::Contribution::ProjectTool { tool, .. }
            | rode_extension_api::manifest::Contribution::Collaboration { tool, .. } => {
                tool.program = program
                    .to_str()
                    .context("Provider path must be UTF-8")?
                    .into();
            }
            _ => {}
        }
    }
    manifest.validate()?;
    Ok(manifest)
}
/// Resolve an explicit host executable; settings never become shell source.
pub fn executable(
    settings: &std::collections::BTreeMap<String, serde_json::Value>,
) -> Result<String> {
    let value = settings
        .get("teamtype")
        .map(|v| {
            v.as_str()
                .context("teamtype must be a PATH name or absolute executable path")
        })
        .transpose()?
        .unwrap_or("teamtype");
    ensure!(
        !value.is_empty()
            && value.len() <= 4096
            && !value.chars().any(char::is_control)
            && (!value.contains('/') || Path::new(value).is_absolute()),
        "Set teamtype to an absolute executable path or a PATH name"
    );
    Ok(value.into())
}
/// Prepare explicit sharing terminals. This one-shot adapter never starts a daemon.
pub fn handle(request: Request) -> Result<Reply> {
    ensure!(
        request.api == 1 && request.extension == ID,
        "Unsupported Teamtype request"
    );
    let executable = executable(&request.settings)?;
    let mut reply = Reply {
        api: 1,
        ..Default::default()
    };
    match request.operation.as_str() {
        "teamtype.share" => {
            reply.terminal = vec![
                executable,
                "share".into(),
                "--directory".into(),
                request.root,
            ]
        }
        "teamtype.join" => {
            let code = request
                .settings
                .get("join_code")
                .and_then(|v| v.as_str())
                .context("Enter a Teamtype join code in Collaboration")?;
            ensure!(
                !code.is_empty()
                    && !code.starts_with('-')
                    && code.len() <= 256
                    && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                "Invalid Teamtype join code"
            );
            reply.terminal = vec![
                executable,
                "join".into(),
                code.into(),
                "--directory".into(),
                request.root,
            ];
        }
        "teamtype.check" => {
            let output = std::process::Command::new(executable).arg("--version").output()
                .context("Teamtype is not installed on this project host. Install Teamtype separately or configure its executable in Extensions → Teamtype → Settings")?;
            ensure!(output.status.success(), "Teamtype version check failed");
            reply.output = String::from_utf8_lossy(&output.stdout).trim().into();
        }
        _ => anyhow::bail!("Unknown Teamtype command"),
    }
    Ok(reply)
}
