//! Captured Colibri profiles and the bounded compute relay protocol.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// A saved launch profile. Model weights and executables must already exist on compute.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    /// Display name, independent of the model's API identity.
    pub name: String,
    /// Installed Colibri launcher (`coli`), never a shell command line.
    pub executable: String,
    /// Model directory prepared for Colibri on a shared filesystem.
    pub model: String,
    /// Exact model ID advertised to clients.
    pub model_id: String,
    /// Context tokens held by the engine and advertised to the agent.
    pub context: u32,
    /// Per-response output ceiling.
    pub output: u32,
    /// Require a GPU-enabled Colibri build; false explicitly runs on the CPU.
    pub gpu: bool,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "Colibri".into(),
            executable: "coli".into(),
            model: String::new(),
            model_id: "colibri".into(),
            context: 32768,
            output: 4096,
            gpu: true,
        }
    }
}
impl Profile {
    /// Reject malformed profiles before reserving a runtime or spawning a scheduler step.
    pub fn validate(&self) -> Result<()> {
        for value in [&self.name, &self.executable, &self.model, &self.model_id] {
            ensure!(
                !value.trim().is_empty()
                    && value.len() <= 4096
                    && !value.chars().any(char::is_control),
                "Choose a name, installed Colibri executable, model folder and model ID"
            );
        }
        ensure!(
            !self.executable.starts_with('-') && !self.model_id.starts_with('-'),
            "Invalid model executable or model ID"
        );
        ensure!(
            (256..=262144).contains(&self.context) && (1..=self.context).contains(&self.output),
            "Context must be 256–262144 tokens; output must fit within context"
        );
        Ok(())
    }
}

/// Maximum bytes in a relay data packet; total connection queues are bounded separately.
pub const CHUNK: usize = 16 * 1024;
/// Maximum concurrent HTTP connections to one model instance.
pub const CONNECTIONS: usize = 16;
/// Bounded, replayable model diagnostics; endpoint capabilities never reach desktop snapshots.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct View {
    /// Recent startup/engine diagnostics.
    pub logs: String,
}

/// Framed commands over the authenticated runtime transport. No arbitrary destination is accepted.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Command {
    /// Start one model, with the private capability transported over stdin rather than argv.
    Start {
        /// Captured model and engine settings.
        profile: Profile,
        /// Owner-private HTTP capability.
        key: String,
    },
    /// Connect to this worker's fixed loopback model endpoint.
    Open {
        /// Unique connection generation.
        id: u64,
    },
    /// Forward one bounded packet of HTTP bytes.
    Data {
        /// Connection generation.
        id: u64,
        /// At most CHUNK request bytes.
        bytes: Vec<u8>,
    },
    /// Close both directions; also cancels a streaming generation.
    Close {
        /// Connection generation to cancel.
        id: u64,
    },
}
/// Worker acknowledgements, streaming response packets and bounded diagnostics.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// The expected model has passed authenticated health and model-ID checks.
    Ready,
    /// Model startup diagnostics, with the private capability redacted.
    Log {
        /// Bounded diagnostic text.
        text: String,
    },
    /// One packet from the fixed model endpoint.
    Data {
        /// Connection generation.
        id: u64,
        /// At most CHUNK response bytes.
        bytes: Vec<u8>,
    },
    /// End of a connection, including failed connects.
    Close {
        /// Connection generation whose response ended.
        id: u64,
    },
    /// Terminal startup or transport error.
    Error {
        /// User-visible terminal failure.
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiles_require_explicit_installed_models_and_consistent_limits() {
        let mut p = Profile::default();
        assert!(p.validate().is_err());
        p.model = "/models/qwen".into();
        assert!(p.validate().is_ok());
        p.output = p.context + 1;
        assert!(p.validate().is_err());
        p.output = 1024;
        p.executable = "coli\nrm".into();
        assert!(p.validate().is_err());
    }
}
