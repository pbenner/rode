//! Provider setup shared by the deterministic protocol and native-agent suites.

use rode_agent_core::{Config, Provider};
use std::path::Path;

/// Keep this exhaustive: adding a provider must also decide how its fixture
/// supplies inference. Local Codex retains coverage of manual endpoints here;
/// its managed-server path is exercised by the runtime integration suite.
pub fn requires_managed_model(provider: Provider) -> bool {
    match provider {
        Provider::Codex | Provider::Local | Provider::Claude | Provider::Acp => false,
        Provider::ClaudeLocal => true,
    }
}

/// Direct stdio tests never perform inference. Native controllers must replace
/// the placeholder with a real fixture runtime before submitting this config.
/// Leave the model empty so history tests still cover browsing without one.
pub fn config(provider: Provider, program: &Path) -> Config {
    let executable = program.to_string_lossy().into_owned();
    Config {
        provider,
        codex: executable.clone(),
        acp_program: executable.clone(),
        claude_program: executable,
        model_server: if requires_managed_model(provider) {
            "stdio-fixture-model".into()
        } else {
            String::new()
        },
        ..Default::default()
    }
}
