//! Presentation-only preferences configured through each backend's supported surface.
//!
//! # Design decisions
//! Keep tones separate from tool policies and agent operating modes. Codex stores
//! the selected tone in native conversation developer instructions, merged with
//! its resolved configuration and existing confined-tool guidance. Changes apply
//! when a conversation opens; no per-turn application context competes with it.
//! Claude uses native output styles supplied by a temporary host-side plugin.
//! Other ACP agents use a separate user-text block without optional session
//! systemPrompt support. Default leaves a fresh chat alone and resets earlier
//! RODE tones on restore. The original task remains its own text block; no model
//! request rewrites replies. Tone guidance never changes execution permissions.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// An optional conversational voice; never a tool, access or working-mode policy.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Personality {
    /// Original dry, sardonic wording inspired by Jackson Lamb in Slow Horses.
    JacksonLamb,
    /// Scathing, openly dissatisfied presentation without unsupported verdicts or policy changes.
    Panne,
    /// Preserve the agent's own normal response style, including configured defaults.
    #[default]
    Default,
}

// Pre-release prompts have one current definition per personality.
const NORMAL: &str = include_str!("personality/default.txt");
const LAMB: &str = include_str!("personality/lamb.txt");
const PANNE: &str = include_str!("personality/panne.txt");
const STYLE_OPEN: &str = "<rode_response_style";
const STYLE_CLOSE: &str = "</rode_response_style>";

impl Personality {
    /// Available reply styles, with the ordinary agent default first.
    pub const ALL: [Self; 3] = [Self::Default, Self::JacksonLamb, Self::Panne];

    /// Stable serialized identifier, also used to recognize generated history hints.
    pub fn id(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::JacksonLamb => "jackson_lamb",
            Self::Panne => "panne",
        }
    }

    /// Full selector label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::JacksonLamb => "Jackson Lamb",
            Self::Panne => "Panne",
        }
    }

    /// Short chat-header label with a stable footprint in compact panels.
    pub fn button(self) -> &'static str {
        match self {
            Self::Default => "Tone",
            Self::JacksonLamb => "Lamb",
            Self::Panne => "Panne",
        }
    }

    /// Description of the requested response voice, independent of backend capabilities.
    pub fn description(self) -> &'static str {
        match self {
            Self::Default => "The agent's normal configured response style.",
            Self::JacksonLamb => {
                "Abrasive, world-weary British wit; clipped, competent and darkly funny. No customer-service niceties."
            }
            Self::Panne => {
                "Scathing and openly dissatisfied with your reasoning, decisions and standards. No praise or reassurance; factual, response wording only."
            }
        }
    }

    /// Tone guidance for the conversation, or no hint for an untouched default chat.
    pub(crate) fn hint(self, reset_default: bool) -> Option<&'static str> {
        match self {
            Self::Default if !reset_default => None,
            Self::Default => Some(NORMAL),
            Self::JacksonLamb => Some(LAMB),
            Self::Panne => Some(PANNE),
        }
    }

    /// Native Claude output-style name in RODE's session-local plugin.
    /// Default inherits the user's existing Claude settings without an override.
    pub fn claude_style(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::JacksonLamb => Some("rode-tones:Jackson Lamb"),
            Self::Panne => Some("rode-tones:Panne"),
        }
    }

    /// A native output-style definition that retains Claude's coding instructions.
    /// Only RODE's compiled-in presets are supplied to the temporary plugin.
    pub fn claude_style_document(self) -> Option<String> {
        self.hint(false).map(|hint| {
            format!(
                "---\nname: {}\ndescription: RODE reply tone\nkeep-coding-instructions: true\n---\n{hint}",
                self.label()
            )
        })
    }

    /// Configure Codex's native custom instructions without replacing existing
    /// developer guidance or the confined-tool instructions supplied by RODE.
    pub(crate) fn configure_codex(
        self,
        params: &mut Value,
        config: &Value,
        restoring: bool,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            config.is_object(),
            "Codex returned no configuration; cannot preserve existing custom instructions"
        );
        anyhow::ensure!(
            config
                .get("developer_instructions")
                .is_none_or(|value| value.is_null() || value.is_string()),
            "Codex returned invalid custom instructions"
        );
        let hint = self.hint(restoring);
        if hint.is_none() && params.get("developerInstructions").is_none() {
            return Ok(());
        }
        let instructions = [
            config["developer_instructions"].as_str(),
            params["developerInstructions"].as_str(),
            hint,
        ]
        .into_iter()
        .flatten()
        .filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
        params["developerInstructions"] = instructions.into();
        Ok(())
    }
}

/// Hide generated style suffixes by their envelope, independently of the wording
/// saved by an older build. Leave ordinary XML and quoted blocks within a task alone.
pub(crate) fn visible_text(text: &str) -> &str {
    strip_styles(text, false)
}

/// Backend previews may concatenate text blocks and truncate inside our hint.
/// Clean that known suffix before applying RODE's own metadata length limits.
pub(crate) fn preview_text(text: &str) -> &str {
    strip_styles(text, true)
}

fn strip_styles(mut text: &str, partial: bool) -> &str {
    loop {
        let mut candidate = text.trim_end();
        if partial {
            candidate = candidate
                .strip_suffix(crate::protocol::TRUNCATED_SUFFIX)
                .unwrap_or(candidate);
        }
        let Some(start) = style_start(candidate, partial) else {
            break;
        };
        text = text[..start].trim_end_matches(['\r', '\n']);
    }
    text
}

fn style_start(text: &str, partial: bool) -> Option<usize> {
    let start = text.rfind(STYLE_OPEN).or_else(|| {
        // Even the reserved tag name can be cut off by backend metadata limits.
        let start = text.rfind("<rode_response_")?;
        (partial && STYLE_OPEN.starts_with(&text[start..])).then_some(start)
    })?;
    if text.len() < start + STYLE_OPEN.len() {
        return Some(start);
    }
    let suffix = &text[start + STYLE_OPEN.len()..];
    if !suffix.is_empty() && !suffix.starts_with(char::is_whitespace) {
        return None;
    }
    let Some((attributes, body)) = suffix.split_once('>') else {
        // A backend may cut off metadata before the opening tag is complete.
        return partial.then_some(start);
    };
    if !attributes.split_whitespace().any(|attribute| {
        attribute
            .strip_prefix("name=\"")
            .and_then(|name| name.strip_suffix('"'))
            .is_some_and(|name| Personality::ALL.iter().any(|style| style.id() == name))
    }) {
        return None;
    }
    match body.split_once(STYLE_CLOSE) {
        Some((_, after)) => after.trim().is_empty().then_some(start),
        None => partial.then_some(start),
    }
}

/// Clean display-only history at both backend replay and live-service reattachment.
/// Assistant output and tool logs may legitimately discuss the style instructions.
pub(crate) fn clean_history(messages: &mut std::collections::VecDeque<crate::protocol::Message>) {
    messages.retain_mut(|message| {
        if message.role != crate::protocol::Role::User {
            return true;
        }
        let task = preview_text(&message.text);
        if task.len() != message.text.len() {
            message.text = task.to_owned();
        }
        !message.text.is_empty()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_configuration_keeps_custom_instructions_and_tool_rules() {
        let config = serde_json::json!({"developer_instructions":"User's existing workflow rules"});
        let original = config.clone();
        let mut params = serde_json::json!({"developerInstructions":"Confined tools must stay offline", "sandbox":"read-only"});
        Personality::Panne
            .configure_codex(&mut params, &config, false)
            .unwrap();
        let instructions = params["developerInstructions"].as_str().unwrap();
        assert!(
            instructions.starts_with(
                "User's existing workflow rules\n\nConfined tools must stay offline\n\n"
            )
        );
        assert!(instructions.ends_with(PANNE));
        assert_eq!(params["sandbox"], "read-only");
        assert!(params.get("personality").is_none());
        assert_eq!(config, original);

        let mut confined = serde_json::json!({"developerInstructions":"Original tool rules"});
        Personality::Default
            .configure_codex(&mut confined, &config, false)
            .unwrap();
        assert_eq!(
            confined["developerInstructions"],
            "User's existing workflow rules\n\nOriginal tool rules"
        );

        let mut untouched = serde_json::json!({"sandbox":"read-only"});
        let original = untouched.clone();
        Personality::Default
            .configure_codex(&mut untouched, &config, false)
            .unwrap();
        assert_eq!(untouched, original);
        Personality::Default
            .configure_codex(&mut untouched, &config, true)
            .unwrap();
        assert!(
            untouched["developerInstructions"]
                .as_str()
                .unwrap()
                .ends_with(NORMAL)
        );
        assert!(
            Personality::Panne
                .configure_codex(&mut untouched, &Value::Null, false)
                .is_err()
        );
    }

    #[test]
    fn default_preferences_load_and_unknown_styles_are_rejected() {
        let config: super::super::Config = serde_json::from_str(r#"{"model":"custom"}"#).unwrap();
        assert_eq!(config.personality, Personality::Default);
        assert!(
            serde_json::from_str::<super::super::Config>(
                r#"{"model":"custom","personality":"future_style"}"#
            )
            .is_err()
        );
    }

    #[test]
    fn registered_styles_roundtrip_without_changing_execution_settings() {
        let original = crate::Config::default();
        for style in Personality::ALL {
            assert_eq!(serde_json::to_value(style).unwrap(), style.id());
            let mut config = original.clone();
            config.personality = style;
            let saved = serde_json::to_string(&config).unwrap();
            let restored: crate::Config = serde_json::from_str(&saved).unwrap();
            assert_eq!(restored.personality, style);
            assert!(original.same_process(&restored));
            assert_eq!(original.argv().unwrap(), restored.argv().unwrap());
            let hint = style.hint(true).unwrap();
            assert!(hint.starts_with(&format!("{STYLE_OPEN} name=\"{}\">", style.id())));
            assert_eq!(
                visible_text(&format!("Original task\n{hint}")),
                "Original task"
            );
        }
    }

    #[test]
    fn replay_hides_generated_style_suffixes_and_preserves_literal_user_text() {
        assert_eq!(visible_text("task"), "task");
        for hint in [NORMAL, LAMB, PANNE] {
            assert_eq!(visible_text(hint), "");
            assert_eq!(visible_text(&format!("task\n\n{hint}\n")), "task");
            let preview = format!("task{hint}");
            assert_eq!(preview_text(&preview[..120]), "task");
            assert_eq!(preview_text(&preview), "task");
        }
        let task = "Explain <rode_response_style>literal user XML</rode_response_style>";
        assert_eq!(preview_text(&format!("{task}{LAMB}")), task);
        let quoted = format!("Explain this text: {LAMB}\nThen explain the closing tag.");
        assert_eq!(visible_text(&quoted), quoted);
        assert_eq!(
            visible_text("<rode_response_style>user's text</rode_response_style>"),
            "<rode_response_style>user's text</rode_response_style>"
        );
    }

    #[test]
    fn current_hints_keep_truncated_history_previews_clean() {
        for hint in [NORMAL, LAMB, PANNE] {
            for (end, _) in hint.char_indices().skip("<rode_response_".len()) {
                assert_eq!(
                    preview_text(&format!("user task\n\n{}", &hint[..end])),
                    "user task"
                );
            }
        }
        for hint in [NORMAL, LAMB, PANNE] {
            assert!(!hint.contains("version="));
            assert!(hint.len() < 2400, "Keep the per-turn reminder compact");
        }
        assert!(Personality::Default.hint(false).is_none());
        assert_eq!(Personality::Default.hint(true), Some(NORMAL));
    }

    #[test]
    fn saved_style_wording_and_attributes_do_not_depend_on_the_current_hint() {
        for attributes in [
            "name=\"jackson_lamb\"",
            "version=\"2\" name=\"jackson_lamb\"",
            "name=\"default\" version=\"1\"",
            "name=\"panne\"",
        ] {
            let hint = format!("{STYLE_OPEN} {attributes}>\nOld instructions.\n{STYLE_CLOSE}");
            assert_eq!(visible_text(&hint), "");
            let task = format!("Actual task\r\n\r\n{hint}\n");
            assert_eq!(visible_text(&task), "Actual task");
            assert_eq!(visible_text(&format!("{task}{LAMB}")), "Actual task");
            for (end, _) in hint.char_indices().skip("<rode_response_".len()) {
                assert_eq!(preview_text(&format!("Task\n{}", &hint[..end])), "Task");
            }
            let quoted = format!("Explain this block:\n{hint}\nKeep this explanation.");
            assert_eq!(visible_text(&quoted), quoted);
            assert_eq!(preview_text(&quoted), quoted);
        }
        for literal in [
            "Keep my whitespace.  \n",
            "<rode_response_styles name=\"jackson_lamb\">literal</rode_response_style>",
            "<rode_response_style name=\"example\">literal</rode_response_style>",
        ] {
            assert_eq!(visible_text(literal), literal);
            assert_eq!(preview_text(literal), literal);
        }
    }

    #[test]
    fn reattached_views_hide_user_style_blocks_without_altering_assistant_or_tool_text() {
        use crate::protocol::{Chat, Message, Role};
        let mut chat = Chat::default();
        let mut view = chat.view();
        for (id, role, text) in [
            ("prompt", Role::User, format!("Do the work.\n{PANNE}")),
            ("hint", Role::User, NORMAL.to_owned()),
            ("assistant", Role::Assistant, LAMB.to_owned()),
            ("tool", Role::Tool, LAMB.to_owned()),
        ] {
            view.messages.push_back(Message {
                id: id.into(),
                role,
                title: id.into(),
                text,
                tool_state: None,
            });
        }
        chat.apply_view(view);
        assert_eq!(chat.messages.len(), 3);
        assert_eq!(chat.messages[0].text, "Do the work.");
        assert_eq!(chat.messages[1].text, LAMB);
        assert_eq!(chat.messages[2].text, LAMB);
    }
}
