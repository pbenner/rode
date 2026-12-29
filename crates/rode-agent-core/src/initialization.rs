//! Initialization payloads shared by conversation and read-only metadata clients.
//! Role-specific feature negotiation stays explicit; this module starts no
//! transport and grants no executable or filesystem tools.
use crate::{Config, Provider};
use serde_json::{Value, json};

/// Connection purpose, retaining the existing protocol capability differences.
#[derive(Clone, Copy)]
pub(crate) enum Role {
    Conversation,
    History,
    Catalog,
    PromptHistory,
}

/// Build the initialize parameters without changing a caller's handshake state.
pub(crate) fn parameters(provider: Provider, role: Role) -> Value {
    let title = match role {
        Role::PromptHistory => "RODE prompt history",
        _ => "RODE",
    };
    let client = json!({"name":"rode", "title":title, "version":env!("CARGO_PKG_VERSION")});
    if provider.is_acp() {
        json!({"protocolVersion":1,"clientInfo":client,
            "clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},
                "terminal":false,"session":{"configOptions":{"boolean":true}}}})
    } else {
        let mut params = json!({"clientInfo":client});
        // A history connection can become the live conversation after resume,
        // so it negotiates the same experimental conversation capabilities.
        if matches!(
            role,
            Role::Conversation | Role::History | Role::PromptHistory
        ) {
            params["capabilities"] = json!({"experimentalApi":true});
        }
        params
    }
}

/// Share session-scoped Claude settings across new chats, reconnects and history
/// restores. No user settings file or permission rules are rewritten.
pub(crate) fn acp_session(config: &Config, root: &str, resume: Option<&str>) -> Value {
    let mut params = json!({"cwd":root,"mcpServers":[]});
    if let Some(id) = resume {
        params["sessionId"] = id.into();
    }
    if config.managed_claude() {
        params["configOptions"] = json!([{"configId":"mode","value":"default"}]);
        params["_meta"] = json!({"claudeCode":{"options":{"settings":{
            "disableAutoMode":"disable", "useAutoModeDuringPlan":false
        }}}});
    }
    if config.provider.is_claude()
        && let Some(style) = config.personality.claude_style()
    {
        if params.get("_meta").is_none() {
            params["_meta"] = json!({"claudeCode":{"options":{}}});
        }
        let options = &mut params["_meta"]["claudeCode"]["options"];
        if options.get("settings").is_none() {
            options["settings"] = json!({});
        }
        options["settings"]["outputStyle"] = style.into();
        // keep-coding-instructions applies to Claude's full coding preset.
        options["env"] = json!({"CLAUDE_CODE_SIMPLE_SYSTEM_PROMPT":"0"});
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_claude_session_settings_apply_to_new_chats_and_restores_only() {
        for provider in [Provider::Claude, Provider::ClaudeLocal, Provider::Acp] {
            for managed in [false, true] {
                for resume in [None, Some("saved-session")] {
                    let config = Config {
                        provider,
                        model_server: if managed {
                            "s-model".into()
                        } else {
                            String::new()
                        },
                        ..Default::default()
                    };
                    let params = acp_session(&config, "/project", resume);
                    assert_eq!(params["cwd"], "/project");
                    assert_eq!(params["mcpServers"], json!([]));
                    assert_eq!(params["sessionId"].as_str(), resume);
                    if managed && provider.is_claude() {
                        assert_eq!(
                            params["configOptions"],
                            json!([{"configId":"mode","value":"default"}])
                        );
                        assert_eq!(
                            params["_meta"]["claudeCode"]["options"]["settings"],
                            json!({"disableAutoMode":"disable", "useAutoModeDuringPlan":false})
                        );
                    } else {
                        assert!(params.get("_meta").is_none());
                        assert!(params.get("configOptions").is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn claude_tones_use_native_styles_and_preserve_managed_model_settings() {
        for provider in [Provider::Claude, Provider::ClaudeLocal, Provider::Acp] {
            for personality in crate::Personality::ALL {
                for resume in [None, Some("saved-session")] {
                    let config = Config {
                        provider,
                        personality,
                        model_server: "s-model".into(),
                        ..Default::default()
                    };
                    let params = acp_session(&config, "/project", resume);
                    let options = &params["_meta"]["claudeCode"]["options"];
                    if provider.is_claude() {
                        assert_eq!(options["settings"]["disableAutoMode"], "disable");
                        assert_eq!(options["settings"]["useAutoModeDuringPlan"], false);
                        assert_eq!(
                            options["settings"]["outputStyle"].as_str(),
                            personality.claude_style()
                        );
                        assert_eq!(
                            options["env"]["CLAUDE_CODE_SIMPLE_SYSTEM_PROMPT"].as_str(),
                            personality.claude_style().map(|_| "0")
                        );
                    } else {
                        assert!(params.get("_meta").is_none());
                    }
                    assert!(params.get("systemPrompt").is_none());
                }
            }
        }
    }
}
