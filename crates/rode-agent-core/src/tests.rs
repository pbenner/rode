//! Provider settings remain independent; constructing a command never starts one.
use super::*;
use serde_json::json;

#[test]
fn local_providers_select_managed_servers_without_cloud_fallback() {
    let mut config = Config {
        provider: Provider::ClaudeLocal,
        ..Default::default()
    };
    assert!(
        config
            .argv()
            .unwrap_err()
            .to_string()
            .contains("Select a ready model server")
    );
    config.model_server = "s-model".into();
    assert_eq!(config.argv().unwrap(), [AUTO_CLAUDE]);
    assert!(config.managed_claude());
    config.provider = Provider::Local;
    config.local_url = "invalid unused URL".into();
    let argv = config.argv().unwrap();
    assert!(argv.iter().any(|a| a.contains("http://127.0.0.1:0/v1")));
    assert!(argv.iter().any(|a| a.contains("RODE_MODEL_API_KEY")));
    assert!(!argv.iter().any(|a| a.contains("invalid unused URL")));
    config.local_model = "manual-model".into();
    assert_eq!(
        config.model(),
        "",
        "Turn overrides must not replace the managed model"
    );
    config.model_server.clear();
    assert_eq!(config.model(), "manual-model");
    assert!(
        config.argv().is_err(),
        "Manual endpoints must still validate"
    );
    let mut old = Config {
        provider: Provider::Claude,
        model_server: "s-saved".into(),
        ..Default::default()
    };
    old.migrate_provider();
    assert_eq!(old.provider, Provider::ClaudeLocal);
    assert_eq!(old.model_server, "s-saved");
}

#[test]
fn defaults_discover_both_agents_and_explicit_claude_overrides_stay_literal() {
    let defaults: Config = serde_json::from_str("{}").unwrap();
    assert_eq!(defaults.provider, Provider::Codex);
    assert_eq!(defaults.codex, "auto");
    assert_eq!(defaults.claude_program, "auto");
    assert!(defaults.model_server.is_empty());
    let mut config = Config {
        provider: Provider::Claude,
        codex: "/missing-codex".into(),
        acp_program: "/different-acp-agent".into(),
        ..defaults
    };
    for value in ["", "auto", CLAUDE_ACP] {
        config.claude_program = value.into();
        assert_eq!(config.argv().unwrap(), [AUTO_CLAUDE]);
    }
    config.claude_program = "/tools/Claude adapter".into();
    config.claude_arguments = vec!["literal ; $(not a shell)".into()];
    assert_eq!(
        config.argv().unwrap(),
        ["/tools/Claude adapter", "literal ; $(not a shell)"]
    );
    let restored: Config = serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
    assert_eq!(restored, config);
    assert!(restored.provider.is_acp());
}

#[test]
fn claude_and_custom_acp_agents_keep_their_arguments_and_controls_separate() {
    let mut config = Config {
        provider: Provider::Claude,
        acp_program: "other-agent".into(),
        acp_arguments: vec!["--other".into()],
        acp_options: BTreeMap::from([("model".into(), json!("other-model"))]),
        ..Default::default()
    };
    *config.acp_arguments_mut() = vec!["--claude".into()];
    config
        .acp_options_mut()
        .insert("model".into(), json!("claude-model"));
    assert_eq!(config.argv().unwrap(), [AUTO_CLAUDE, "--claude"]);
    assert_eq!(config.acp_options()["model"], "claude-model");
    let before = config.clone();
    config
        .acp_options_mut()
        .insert("effort".into(), json!("high"));
    assert!(
        config.same_process(&before),
        "Advertised settings apply to the existing session"
    );
    config.model_server = "s-managed-model".into();
    assert!(
        !config.same_process(&before),
        "Changing inference endpoints requires a new process"
    );
    config.model_server.clear();
    config.provider = Provider::Acp;
    assert_eq!(config.argv().unwrap(), ["other-agent", "--other"]);
    assert_eq!(config.acp_options()["model"], "other-model");
    assert!(!config.same_process(&before));
}

#[test]
fn claude_never_accepts_codex_file_only_policy_or_invalid_launch_arguments() {
    let mut config = Config {
        provider: Provider::Claude,
        access: Access::FilesOnly,
        ..Default::default()
    };
    assert!(
        config
            .argv()
            .unwrap_err()
            .to_string()
            .contains("requires Codex")
    );
    config.access = Access::Project;
    config.claude_arguments.push("bad\0argument".into());
    assert!(config.argv().is_err());
    config.claude_arguments.clear();
    config
        .claude_options
        .insert("mode".into(), json!({"untrusted":"object"}));
    assert!(config.argv().is_err());
}
