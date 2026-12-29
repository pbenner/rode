//! Supply native Claude output styles inside the captured host sandbox.
//! The adapter receives a temporary, styles-only plugin through its documented
//! SDK options. No project files or user settings are created or rewritten.
use anyhow::{Context, Result, ensure};
use rode_agent_core::Personality;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufReader, Write},
    process::{Command, Stdio},
    sync::{Arc, Mutex, mpsc},
};

/// Internal process marker, resolved before the configured Claude adapter.
pub const MARKER: &str = "@rode/claude-output-styles";
/// Early helper entry point, launched inside the existing project policy.
pub const FLAG: &str = "--claude-output-styles";

fn plugin() -> Result<crate::temporary::Directory> {
    let directory = crate::temporary::Directory::new(crate::temporary::Kind::AgentStyles)?;
    let root = directory.path();
    fs::create_dir(root.join(".claude-plugin"))?;
    fs::create_dir(root.join("output-styles"))?;
    fs::write(
        root.join(".claude-plugin/plugin.json"),
        serde_json::to_vec(&json!({"name":"rode-tones","version":env!("CARGO_PKG_VERSION")}))?,
    )?;
    for style in Personality::ALL {
        if let Some(text) = style.claude_style_document() {
            fs::write(
                root.join("output-styles")
                    .join(format!("{}.md", style.id())),
                text,
            )?;
        }
    }
    Ok(directory)
}

fn configure(
    message: &mut Value,
    directory: &mut Option<crate::temporary::Directory>,
) -> Result<()> {
    if !matches!(
        message["method"].as_str(),
        Some("session/new" | "session/load" | "session/resume" | "session/fork")
    ) {
        return Ok(());
    }
    let style = message
        .pointer("/params/_meta/claudeCode/options/settings/outputStyle")
        .and_then(Value::as_str);
    if !style.is_some_and(|name| {
        Personality::ALL
            .iter()
            .any(|style| style.claude_style() == Some(name))
    }) {
        return Ok(());
    }
    let options = &mut message["params"]["_meta"]["claudeCode"]["options"];
    if directory.is_none() {
        *directory =
            Some(plugin().context("Cannot prepare Claude reply styles within this sandbox")?);
    }
    if options.get("plugins").is_none() {
        options["plugins"] = json!([]);
    }
    let plugins = options["plugins"]
        .as_array_mut()
        .context("Claude plugins must be an array")?;
    ensure!(plugins.len() < 128, "Too many Claude plugins");
    plugins.push(json!({"type":"local","path":directory.as_ref().unwrap().path()}));
    Ok(())
}

/// Supervise one adapter while supplying plugin paths to its session requests.
/// Stdout/stderr remain direct child pipes; only bounded RODE input is amended.
pub fn launch(args: &[String]) -> Result<()> {
    let (program, arguments) = args
        .split_first()
        .context("Missing Claude adapter executable")?;
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::piped())
        .spawn()
        .context("Cannot start Claude adapter")?;
    let mut input = child.stdin.take().context("Missing Claude adapter stdin")?;
    let directory = Arc::new(Mutex::new(None));
    let resources = directory.clone();
    let (sent, received) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let result = (|| -> Result<()> {
            let mut reader = BufReader::new(std::io::stdin().lock());
            while let Some(bytes) = rode_agent_core::io::read_line(
                &mut reader,
                rode_agent_core::LINE_LIMIT,
                "Claude input",
            )? {
                let mut message: Value = serde_json::from_slice(&bytes)?;
                configure(&mut message, &mut resources.lock().unwrap())?;
                serde_json::to_writer(&mut input, &message)?;
                input.write_all(b"\n")?;
                input.flush()?;
            }
            Ok(())
        })();
        // Publish failures before EOF can make the adapter exit successfully.
        let _ = sent.send(result);
        drop(input);
    });
    let status = child.wait()?;
    // Drop the lease after the adapter exits even if our input reader is still
    // waiting. Killed wrappers are reclaimed by the existing cache sweeper.
    drop(directory.lock().unwrap().take());
    if let Ok(result) = received.try_recv() {
        result?;
    }
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_rode_styles_add_a_temporary_styles_only_plugin() {
        let mut directory = None;
        let mut default =
            json!({"method":"session/new","params":{"cwd":"/project","mcpServers":[]}});
        let original = default.clone();
        configure(&mut default, &mut directory).unwrap();
        assert_eq!(default, original);
        assert!(directory.is_none());
        for method in ["session/new", "session/load"] {
            let mut message = json!({"method":method,"params":{"_meta":{"claudeCode":{"options":{
                "settings":{"outputStyle":"rode-tones:Panne","disableAutoMode":"disable"},
                "plugins":[{"type":"local","path":"/existing-plugin"}]
            }}}}});
            configure(&mut message, &mut directory).unwrap();
            let root = directory.as_ref().unwrap().path().to_owned();
            let options = &message["params"]["_meta"]["claudeCode"]["options"];
            assert_eq!(options["settings"]["disableAutoMode"], "disable");
            assert_eq!(options["plugins"][0]["path"], "/existing-plugin");
            assert_eq!(
                options["plugins"][1]["path"],
                root.to_string_lossy().as_ref()
            );
            let text = fs::read_to_string(root.join("output-styles/panne.md")).unwrap();
            assert!(text.contains("keep-coding-instructions: true"));
            assert!(text.contains("name=\"panne\""));
            assert_eq!(fs::read_dir(root.join("output-styles")).unwrap().count(), 2);
            assert!(!root.join("settings.json").exists());
            assert!(!root.join("hooks").exists());
        }
        let root = directory.as_ref().unwrap().path().to_owned();
        drop(directory);
        assert!(!root.exists());
    }
}
