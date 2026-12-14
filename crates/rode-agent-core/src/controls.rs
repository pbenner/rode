//! Bounded model catalogs and capability-driven agent selectors.
//!
//! # Design decisions
//!
//! Model IDs and ACP options come from the active process, never a hard-coded
//! vendor catalog. Unsupported controls are omitted. Discovery can run without
//! submitting a conversation, and metadata is not persisted as settings.
//! Only explicit user choices are saved. Protocol updates are acknowledged
//! before a queued prompt is sent; they cannot expand the enclosing sandbox.

use crate::Config;
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod catalog;
pub use catalog::Catalog;

/// Maximum selectors/model entries retained from an agent.
pub const CONTROL_LIMIT: usize = 32;
const MODEL_LIMIT: usize = 128;
const MODEL_PAGE_LIMIT: usize = 4;
/// A stable bounded identifier suitable for a saved option or model name.
pub(crate) fn identifier(value: &str, empty: bool) -> bool {
    (empty || !value.is_empty()) && value.len() <= 256 && !value.chars().any(char::is_control)
}
fn text(value: &Value, fallback: &str, limit: usize) -> String {
    value
        .as_str()
        .unwrap_or(fallback)
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
}

/// An advertised model or reasoning option shown in a native selector.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OptionValue {
    /// Literal value sent to the agent.
    pub id: String,
    /// Human-readable option name.
    pub name: String,
    /// Optional explanatory tooltip.
    pub description: String,
}
/// One Codex model with its advertised reasoning capabilities.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Model {
    /// Model identity and presentation metadata.
    pub value: OptionValue,
    /// Advertised reasoning effort choices, including future backend-defined values.
    pub efforts: Vec<OptionValue>,
    /// Whether the backend marks this model as its default.
    pub default: bool,
    /// Image input reported by inputModalities; omitted metadata remains unknown.
    #[serde(default)]
    pub images: Option<bool>,
}
/// Decode one bounded model-list page, excluding hidden/invalid entries.
pub(crate) fn models(result: &Value) -> Vec<Model> {
    result["data"]
        .as_array()
        .into_iter()
        .flatten()
        .take(MODEL_LIMIT)
        .filter_map(|m| {
            let id = m["model"].as_str().or_else(|| m["id"].as_str())?;
            if !identifier(id, false) || m["hidden"] == true {
                return None;
            }
            let efforts = m["supportedReasoningEfforts"]
                .as_array()
                .into_iter()
                .flatten()
                .take(CONTROL_LIMIT)
                .filter_map(|e| {
                    let id = e["reasoningEffort"].as_str()?;
                    identifier(id, false).then(|| OptionValue {
                        id: id.into(),
                        name: id.into(),
                        description: text(&e["description"], "", 1024),
                    })
                })
                .collect();
            Some(Model {
                value: OptionValue {
                    id: id.into(),
                    name: text(&m["displayName"], id, 256),
                    description: text(&m["description"], "", 2048),
                },
                efforts,
                default: m["isDefault"] == true,
                images: m["inputModalities"]
                    .as_array()
                    .map(|modes| modes.iter().any(|mode| mode == "image")),
            })
        })
        .collect()
}

/// Shared paging policy for chat discovery and metadata-only connections.
/// Keep stable model order while bounding entries, requests and cursor cycles.
#[derive(Default)]
pub(crate) struct ModelPages {
    cursors: Vec<String>,
}
impl ModelPages {
    /// Reset seen pagination cursors before beginning a new model-discovery sequence.
    pub(crate) fn clear(&mut self) {
        self.cursors.clear();
    }

    /// Append visible unique models and return the next cursor, if still bounded.
    pub(crate) fn append(&mut self, catalog: &mut Vec<Model>, result: &Value) -> Option<String> {
        for model in models(result) {
            if catalog.len() >= MODEL_LIMIT {
                break;
            }
            if !catalog.iter().any(|entry| entry.value.id == model.value.id) {
                catalog.push(model);
            }
        }
        let cursor = result["nextCursor"]
            .as_str()
            .filter(|cursor| identifier(cursor, false))?;
        if self.cursors.len() >= MODEL_PAGE_LIMIT - 1
            || catalog.len() >= MODEL_LIMIT
            || self.cursors.iter().any(|seen| seen == cursor)
        {
            return None;
        }
        self.cursors.push(cursor.into());
        Some(cursor.into())
    }
}

/// One supported ACP select/boolean capability, including current backend state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Control {
    /// Agent-defined option identifier.
    pub id: String,
    /// Human-readable selector label.
    pub name: String,
    /// Semantic grouping: model, mode, thought_level, model_config or agent-defined.
    pub category: String,
    /// Explanatory tooltip supplied by the agent.
    pub description: String,
    /// Actual backend value; staged user choices are kept separately.
    pub current: Value,
    /// Allowed string values; empty for a boolean control.
    pub options: Vec<OptionValue>,
    /// Whether the control is boolean rather than a string selector.
    pub boolean: bool,
}
impl Control {
    /// Whether an advertised choice is usable with the selected inference connection.
    /// Managed model servers do not provide the classifier required by Claude Auto mode.
    pub fn supports(&self, config: &Config, value: &Value) -> bool {
        self.accepts(value) && !(config.managed_claude() && self.id == "mode" && value == "auto")
    }

    /// Staged choice, retaining saved cloud settings while substituting manual
    /// approval for an inherited or saved Auto choice on a managed model server.
    pub fn requested_value(&self, config: &Config) -> Option<Value> {
        let saved = config.acp_options().get(&self.id);
        if config.managed_claude() && self.id == "mode" && saved.unwrap_or(&self.current) == "auto"
        {
            Some(Value::String("default".into()))
        } else {
            saved.cloned()
        }
    }

    /// Validate an explicit user selection against this session's current capabilities.
    pub fn accepts(&self, value: &Value) -> bool {
        if self.boolean {
            value.is_boolean()
        } else {
            value
                .as_str()
                .is_some_and(|v| self.options.iter().any(|o| o.id == v))
        }
    }
}

/// Decode supported ACP session configuration controls.
pub(crate) fn acp(result: &Value) -> Vec<Control> {
    if let Some(values) = result["configOptions"].as_array().filter(|v| !v.is_empty()) {
        return values
            .iter()
            .take(CONTROL_LIMIT)
            .filter_map(|v| {
                let id = v["id"].as_str()?;
                if !identifier(id, false) {
                    return None;
                }
                let boolean = v["type"] == "boolean";
                if !boolean && v["type"] != "select" {
                    return None;
                }
                let mut options = vec![];
                for value in v["options"].as_array().into_iter().flatten().take(64) {
                    // ACP also supports named groups of select options.
                    let members = value["options"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or(std::slice::from_ref(value));
                    for item in members.iter().take(64) {
                        let Some(id) = item["value"].as_str().filter(|id| identifier(id, false))
                        else {
                            continue;
                        };
                        if options.len() >= 128 {
                            break;
                        }
                        options.push(OptionValue {
                            id: id.into(),
                            name: text(&item["name"], id, 256),
                            description: text(&item["description"], "", 2048),
                        });
                    }
                }
                let control = Control {
                    id: id.into(),
                    name: text(&v["name"], id, 256),
                    category: text(&v["category"], "", 128),
                    description: text(&v["description"], "", 2048),
                    current: v["currentValue"].clone(),
                    options,
                    boolean,
                };
                control.accepts(&control.current).then_some(control)
            })
            .collect();
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn managed_claude_disables_only_auto_and_preserves_saved_provider_choices() {
        let control = acp(&json!({"configOptions":[{
            "id":"mode", "type":"select", "currentValue":"auto",
            "options":(["default","auto","plan","acceptEdits","bypassPermissions"].map(|value| json!({"value":value})))
        }]})).remove(0);
        for provider in crate::Provider::ALL {
            for managed in [false, true] {
                let mut config = Config {
                    provider,
                    model_server: if managed {
                        "s-model".into()
                    } else {
                        String::new()
                    },
                    ..Default::default()
                };
                for saved in [
                    None,
                    Some("auto"),
                    Some("default"),
                    Some("plan"),
                    Some("acceptEdits"),
                    Some("bypassPermissions"),
                ] {
                    config.acp_options_mut().clear();
                    if let Some(value) = saved {
                        config.acp_options_mut().insert("mode".into(), json!(value));
                    }
                    let before = config.clone();
                    let restricted = provider.is_claude() && managed;
                    assert_eq!(control.supports(&config, &json!("auto")), !restricted);
                    let expected = if restricted && saved.is_none_or(|value| value == "auto") {
                        Some(json!("default"))
                    } else {
                        saved.map(|value| json!(value))
                    };
                    assert_eq!(control.requested_value(&config), expected);
                    if saved.is_none() {
                        for current in ["default", "plan", "acceptEdits", "bypassPermissions"] {
                            let mut changed = control.clone();
                            changed.current = json!(current);
                            assert_eq!(
                                changed.requested_value(&config),
                                None,
                                "A session's later mode changes must remain visible and effective"
                            );
                        }
                    }
                    for value in ["default", "plan", "acceptEdits", "bypassPermissions"] {
                        assert!(control.supports(&config, &json!(value)));
                    }
                    assert_eq!(
                        config, before,
                        "Model-specific restrictions must not rewrite provider settings"
                    );
                }
            }
        }
    }

    #[test]
    fn model_pages_preserve_order_and_stop_duplicates_cycles_and_excess_pages() {
        let mut pages = ModelPages::default();
        let mut catalog = vec![];
        for page in 0..MODEL_PAGE_LIMIT {
            let next = pages.append(
                &mut catalog,
                &json!({
                    "data": [{"model":"shared"}, {"model":format!("page-{page}")}],
                    "nextCursor": format!("cursor-{page}")
                }),
            );
            assert_eq!(next.is_some(), page + 1 < MODEL_PAGE_LIMIT);
        }
        assert_eq!(
            catalog
                .iter()
                .map(|model| model.value.id.as_str())
                .collect::<Vec<_>>(),
            ["shared", "page-0", "page-1", "page-2", "page-3"]
        );
        pages.clear();
        assert_eq!(
            pages
                .append(&mut catalog, &json!({"nextCursor":"again"}))
                .as_deref(),
            Some("again")
        );
        assert!(
            pages
                .append(&mut catalog, &json!({"nextCursor":"again"}))
                .is_none()
        );
        pages.clear();
        let data: Vec<_> = (0..200)
            .map(|index| json!({"model":format!("model-{index}")}))
            .collect();
        assert!(
            pages
                .append(&mut catalog, &json!({"data":data,"nextCursor":"too-many"}))
                .is_none()
        );
        assert_eq!(catalog.len(), MODEL_LIMIT);
    }

    #[test]
    fn unknown_types_and_invalid_choices_never_become_controls() {
        let result = json!({"configOptions":[
            {"id":"secret","type":"text","currentValue":"not-a-selector"},
            {"id":"bad","type":"select","currentValue":"unlisted","options":[{"value":"listed","name":"Listed"}]},
            {"id":"model","name":"Model","type":"select","currentValue":"a","options":[{"group":"Models","options":[{"value":"a","name":"A"},{"value":"b","name":"B"}]}]},
            {"id":"automatic","type":"boolean","currentValue":false}
        ]});
        let parsed = acp(&result);
        assert_eq!(parsed.len(), 2);
        assert!(parsed[0].accepts(&json!("b")));
        assert!(!parsed[0].accepts(&json!("unlisted")));
        assert!(!parsed[1].accepts(&json!("true")));
        assert!(parsed[1].accepts(&json!(true)));
    }

    #[test]
    fn catalogs_bound_choices_and_reject_hidden_or_unusable_ids() {
        let catalog = models(&json!({"data":[
            {"model":"hidden","hidden":true},
            {"model":"bad\n"},
            {"model":"ok","displayName":"Model","supportedReasoningEfforts":[{"reasoningEffort":"future-effort"}]}]}));
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].efforts[0].id, "future-effort");
        let values: Vec<_> = (0..100)
            .map(|n| json!({"id":format!("option-{n}"),"type":"boolean","currentValue":false}))
            .collect();
        assert_eq!(acp(&json!({"configOptions":values})).len(), CONTROL_LIMIT);
    }
}
