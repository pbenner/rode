//! One-shot project-tool contracts, independent of the host implementation.
//! The host supplies execution policy and validates buffer ownership on application.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
/// Project-tool wire protocol version.
pub const API_VERSION: u32 = 1;
/// Maximum UTF-8 source/replacement size.
pub const TEXT_LIMIT: usize = 8 * 1024 * 1024;
/// Normalized source diagnostic. Rows and character columns are one-based; end positions are
/// tool-derived and may equal the start for point diagnostics.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Diagnostic {
    /// Tool/rule identifier.
    pub code: String,
    /// Human-readable issue description.
    pub message: String,
    /// One-based start line.
    pub row: usize,
    /// One-based start character column after tool-specific normalization.
    pub column: usize,
    /// One-based end line.
    pub end_row: usize,
    /// One-based end character column.
    pub end_column: usize,
    /// Severity label, such as `error` or `warning`.
    pub severity: String,
}
/// Captured file identity for a command that does not need the source buffer.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileSnapshot {
    /// Last acknowledged on-disk SHA-256, absent for an unsaved destination.
    pub revision: Option<String>,
    /// Includes pending saves; callers must not assume their bytes are on disk yet.
    pub modified: bool,
}
/// This is a one-shot request over existing project transport, not a plugin daemon.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Invocation {
    /// Required adapter protocol version.
    pub api: u32,
    /// Owning extension identifier.
    pub extension: String,
    /// Project-host executable captured from its validated manifest.
    pub program: String,
    /// Literal executable arguments.
    pub args: Vec<String>,
    /// Requested format/check/command operation.
    pub operation: String,
    /// Optional project-host source path used only as tool context.
    pub path: Option<String>,
    /// Unsaved source snapshot for buffer operations.
    pub text: String,
    /// File-only command context. Absent for existing buffer/codec operations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<FileSnapshot>,
    /// Namespaced extension settings captured with this invocation.
    pub settings: BTreeMap<String, serde_json::Value>,
}
/// Bounded API v1 tool result, validated before UI application.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    /// Reply protocol version, which must match the supported API.
    pub api: u32,
    /// Optional formatted replacement snapshot; the UI must check the original buffer version.
    #[serde(default)]
    pub text: Option<String>,
    /// Bounded normalized diagnostics for the submitted source.
    #[serde(default)]
    pub diagnostics: Vec<Diagnostic>,
    /// Literal argv to run in a project-policy terminal after an explicit command.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminal: Vec<String>,
    /// Bounded human-readable command output.
    #[serde(default)]
    pub output: String,
}
impl Reply {
    /// Validate reply shape, size and operation-specific fields before accepting adapter
    /// output.
    pub fn validate(&self, operation: &str) -> Result<()> {
        ensure!(self.api == API_VERSION, "Unsupported adapter response API.");
        ensure!(
            self.text.as_ref().is_none_or(|s| s.len() <= TEXT_LIMIT)
                && self.output.len() <= 1024 * 1024
                && self.diagnostics.len() <= 4096,
            "Adapter response exceeds limits."
        );
        ensure!(
            matches!(operation, "format" | "notebook.decode" | "notebook.encode")
                || self.text.is_none(),
            "Only format or notebook conversion may return replacement text."
        );
        ensure!(
            self.terminal.is_empty()
                || (!matches!(
                    operation,
                    "format" | "check" | "notebook.decode" | "notebook.encode"
                ) && self.terminal.len() <= 64
                    && self
                        .terminal
                        .iter()
                        .all(|s| !s.chars().any(char::is_control))
                    && !self.terminal[0].is_empty()
                    && self.terminal.iter().map(String::len).sum::<usize>() <= 16 * 1024),
            "Invalid terminal command"
        );
        ensure!(
            self.diagnostics.iter().all(|d| d.row > 0
                && d.column > 0
                && d.end_row >= d.row
                && d.end_column > 0
                && [d.row, d.column, d.end_row, d.end_column]
                    .iter()
                    .all(|&n| n <= TEXT_LIMIT + 1)
                && (d.end_row != d.row || d.end_column >= d.column)
                && d.message.len() <= 8192
                && d.code.len() <= 128
                && ["error", "warning", "info"].contains(&d.severity.as_str())),
            "Invalid adapter diagnostic (positions are 1-based Unicode scalar columns)."
        );
        Ok(())
    }
}

/// Payload delivered to an adapter's stdin. Executable and policy selection stay
/// in the host; providers receive context and return edits instead of writing files.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub api: u32,
    pub extension: String,
    pub operation: String,
    pub root: String,
    pub path: Option<String>,
    pub text: String,
    /// File-only command context. Absent for existing buffer/codec operations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<FileSnapshot>,
    pub settings: BTreeMap<String, serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notebook_transforms_cannot_launch_terminals_and_command_arguments_remain_literal() {
        let mut reply = Reply {
            api: 1,
            text: Some("source".into()),
            ..Default::default()
        };
        for operation in ["notebook.decode", "notebook.encode", "format"] {
            reply.validate(operation).unwrap();
        }
        assert!(reply.validate("check").is_err());
        reply.text = None;
        reply.terminal = vec![
            "quarto".into(),
            "render".into(),
            "/project/a file;$(bad).qmd".into(),
        ];
        reply.validate("quarto.render").unwrap();
        for operation in ["format", "check", "notebook.decode", "notebook.encode"] {
            assert!(reply.validate(operation).is_err());
        }
        for control in ["\n", "\r", "\0", "\x03", "\x1b"] {
            reply.terminal[2] = format!("path{control}bad");
            assert!(reply.validate("quarto.render").is_err());
        }
    }
    #[test]
    fn old_requests_keep_their_shape_and_file_commands_have_explicit_state() {
        let old = serde_json::json!({"api":1,"extension":"test.tool","operation":"format","root":"/project","path":"/project/a.rs","text":"source","settings":{}});
        let mut request: Request = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(&request).unwrap(), old);
        request.text.clear();
        request.document = Some(FileSnapshot {
            revision: Some("a".repeat(64)),
            modified: true,
        });
        let value = serde_json::to_value(request).unwrap();
        assert_eq!(value["text"], "");
        assert_eq!(value["document"]["modified"], true);
        assert_eq!(value["document"]["revision"], "a".repeat(64));
    }
}
