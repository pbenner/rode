//! Backend-advertised skills and ACP commands. Discovery never scans client files
//! or changes the host policy. The UI inserts an invocation into an editable draft.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const LIMIT: usize = 256;

/// One enabled skill or command advertised by the selected backend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Agent-defined name, without its invocation prefix.
    pub name: String,
    /// Display name, when supplied separately by the backend.
    pub label: String,
    /// Literal invocation inserted into the user's draft.
    pub invocation: String,
    /// Short explanation supplied by the backend.
    pub description: String,
    /// Backend-reported scope; empty when ACP does not provide one.
    pub scope: String,
    /// Backend-reported skill source, for disambiguation and inspection only.
    pub path: String,
    /// Optional argument hint for an ACP command.
    pub hint: String,
}

/// Bounded presentation snapshot; an empty advertised list differs from no advertisement.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct List {
    /// Enabled entries in backend order.
    pub entries: Vec<Entry>,
    /// Whether a complete list, including an empty one, has been received.
    pub loaded: bool,
    /// Whether the backend explicitly rejected skill discovery as unsupported.
    pub unsupported: bool,
    /// Discovery or partial-load error, separate from account/model metadata.
    pub error: Option<String>,
}

fn name(value: &Value) -> Option<&str> {
    value.as_str().filter(|name| {
        !name.is_empty()
            && name.len() <= 256
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
    })
}

fn text(value: &Value, fallback: &str, limit: usize) -> String {
    value
        .as_str()
        .unwrap_or(fallback)
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(limit)
        .collect()
}

impl List {
    /// Decode Codex's cwd-scoped catalog without admitting another project's entries.
    pub fn codex(result: &Value, root: &str) -> Result<Self> {
        let data = result["data"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("The agent returned an invalid skills catalog"))?;
        let mut list = Self {
            loaded: true,
            ..Default::default()
        };
        if data.is_empty() {
            return Ok(list);
        }
        let group = data
            .iter()
            .find(|group| {
                group["cwd"]
                    .as_str()
                    .is_some_and(|cwd| std::path::Path::new(cwd) == std::path::Path::new(root))
            })
            .ok_or_else(|| anyhow::anyhow!("The skills catalog belongs to another project"))?;
        ensure!(group["skills"].is_array(), "Invalid skill entries");
        for skill in group["skills"].as_array().unwrap().iter().take(4096) {
            if skill["enabled"] == false {
                continue;
            }
            let Some(name) = name(&skill["name"]) else {
                continue;
            };
            let path = text(&skill["path"], "", 4096);
            if list
                .entries
                .iter()
                .any(|entry| entry.name == name && entry.path == path)
            {
                continue;
            }
            list.entries.push(Entry {
                name: name.into(),
                label: text(&skill["interface"]["displayName"], name, 256),
                invocation: format!("${name}"),
                description: text(&skill["description"], "", 2048),
                scope: text(&skill["scope"], "", 64),
                path,
                hint: String::new(),
            });
            if list.entries.len() == LIMIT {
                break;
            }
        }
        if let Some(error) = group["errors"].as_array().and_then(|errors| errors.first()) {
            list.error = Some(text(
                &error["message"],
                "Some skills could not be loaded by the agent.",
                2048,
            ));
        }
        Ok(list)
    }

    /// Replace the session's command list, preserving a successful empty advertisement.
    pub fn acp(update: &Value) -> Option<Self> {
        let commands = update["availableCommands"].as_array()?;
        let mut list = Self {
            loaded: true,
            ..Default::default()
        };
        for command in commands.iter().take(4096) {
            let Some(name) = name(&command["name"]) else {
                continue;
            };
            if list.entries.iter().any(|entry| entry.name == name) {
                continue;
            }
            list.entries.push(Entry {
                name: name.into(),
                label: name.into(),
                invocation: format!("/{name}"),
                description: text(&command["description"], "", 2048),
                hint: text(&command["input"]["hint"], "", 256),
                scope: String::new(),
                path: String::new(),
            });
            if list.entries.len() == LIMIT {
                break;
            }
        }
        Some(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_catalog_is_scoped_enabled_and_retains_source_identity() {
        let result = json!({"data":[
            {"cwd":"/other","skills":[{"name":"foreign"}]},
            {"cwd":"/project","skills":[
                {"name":"speckit-clarify","description":"Resolve questions","scope":"repo","path":"/project/.agents/skills/speckit-clarify/SKILL.md","enabled":true,"interface":{"displayName":"Clarify"}},
                {"name":"disabled","enabled":false},
                {"name":"bad\nname"},
                {"name":"bad name"},
                {"name":"/not-a-skill"},
                {"name":"speckit-clarify","scope":"user","path":"/home/user/.agents/skills/speckit-clarify/SKILL.md"}
            ],"errors":[{"message":"One inaccessible skill"}]}
        ]});
        let list = List::codex(&result, "/project").unwrap();
        assert!(List::codex(&result, "/project/").is_ok());
        assert!(list.loaded);
        assert_eq!(list.entries.len(), 2);
        assert_eq!(list.entries[0].invocation, "$speckit-clarify");
        assert_eq!(list.entries[0].label, "Clarify");
        assert_ne!(list.entries[0].path, list.entries[1].path);
        assert_eq!(list.error.as_deref(), Some("One inaccessible skill"));
        assert!(List::codex(&result, "/missing").is_err());
        assert!(List::codex(&json!({"data":false}), "/project").is_err());
        assert!(List::codex(&json!({"data":[]}), "/project").unwrap().loaded);
    }

    #[test]
    fn acp_commands_use_slashes_hints_and_replace_the_whole_snapshot() {
        let list = List::acp(&json!({"availableCommands":[
            {"name":"speckit-specify","description":"Describe a feature","input":{"hint":"feature description"}},
            {"name":"speckit-specify"}, {"name":"bad\rname"}
        ]})).unwrap();
        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.entries[0].invocation, "/speckit-specify");
        assert_eq!(list.entries[0].hint, "feature description");
        let empty = List::acp(&json!({"availableCommands":[]})).unwrap();
        assert!(empty.loaded && empty.entries.is_empty());
        assert!(List::acp(&json!({})).is_none());
        let commands: Vec<_> = (0..1000)
            .map(|i| json!({"name":format!("skill-{i}")}))
            .collect();
        assert_eq!(
            List::acp(&json!({"availableCommands":commands}))
                .unwrap()
                .entries
                .len(),
            LIMIT
        );
    }
}
