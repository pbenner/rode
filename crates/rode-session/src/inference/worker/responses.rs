//! Stateless Responses compatibility for managed Chat Completions engines.
//! No tools execute here. Calls return to Codex under its captured host policy.
//! Keep history in the caller, reject unsupported inputs, and bound retained SSE data.
mod request;
mod stream;
#[cfg(test)]
mod tests;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};

const LIMIT: usize = 32 * 1024 * 1024;
const MAX_TOOLS: usize = 256;

#[derive(Clone, Debug)]
struct Tool {
    wire: String,
    name: String,
    namespace: Option<String>,
    custom: bool,
}

pub(super) struct Request {
    pub body: Value,
    tools: Vec<Tool>,
}

pub(super) fn translate(body: Value, profile: &super::inference::Profile) -> Result<Request> {
    request::translate(body, profile)
}

/// Flush every event. A closed consumer cancels forwarding on the next write;
/// dropping the upstream response closes that generation's HTTP connection.
pub(super) fn forward(
    input: impl Read,
    output: &mut impl Write,
    request: Request,
    model: &str,
) -> Result<()> {
    let mut events = stream::Events::new(output, model, request.tools)?;
    let mut reader = BufReader::new(input);
    let mut data = String::new();
    loop {
        let mut line = Vec::new();
        let n = reader
            .by_ref()
            .take((LIMIT + 1) as u64)
            .read_until(b'\n', &mut line)?;
        ensure!(line.len() <= LIMIT, "Model stream event exceeds 32 MiB");
        if n == 0 {
            anyhow::bail!("Model stream ended before [DONE]");
        }
        let line = std::str::from_utf8(&line)?.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if data.trim() == "[DONE]" {
                return events.finish();
            }
            if !data.is_empty() {
                events.chunk(serde_json::from_str(&data)?)?;
                data.clear();
            }
        } else if let Some(value) = line.strip_prefix("data:") {
            ensure!(
                data.len() + value.len() < LIMIT,
                "Model stream event exceeds 32 MiB"
            );
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(value.trim_start());
        }
    }
}
