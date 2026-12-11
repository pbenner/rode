//! Captured model-server profiles and the bounded compute relay protocol.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// Installed inference engine; old profiles without this field remain Colibri.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    /// Colibri's prepared model format and native Messages endpoint.
    #[default]
    Colibri,
    /// vLLM's model loader and native Messages endpoint.
    Vllm,
    /// Ollama's installed model tags and native Messages endpoint.
    Ollama,
}
impl Backend {
    /// Display name shared by setup, diagnostics and the native launch worker.
    pub fn label(self) -> &'static str {
        match self {
            Self::Colibri => "Colibri",
            Self::Vllm => "vLLM",
            Self::Ollama => "Ollama",
        }
    }
    /// Default installed launcher, resolved on the execution host.
    pub fn executable(self) -> &'static str {
        match self {
            Self::Colibri => "coli",
            Self::Vllm => "vllm",
            Self::Ollama => "ollama",
        }
    }
}

/// A saved request policy, independent of model-specific reasoning effort levels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Thinking {
    /// Leave client requests and the engine's defaults unchanged.
    #[default]
    Default,
    /// Ask a model with reasoning support to think before answering.
    On,
    /// Request a direct answer, where the model supports disabling reasoning.
    Off,
}
impl Thinking {
    /// Visible profile choice; these are requests, not claims about model capabilities.
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Server default",
            Self::On => "On",
            Self::Off => "Off",
        }
    }
}

/// Typed vLLM options. Endpoint, authentication and process ownership stay managed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Vllm {
    /// Tensor-parallel ranks within the selected compute node.
    pub tensor_parallel: u16,
    /// Per-GPU memory budget, in percent.
    pub memory_percent: u8,
    /// Model-specific tool parser, required for coding-agent tool calls.
    pub tool_parser: String,
    /// Optional model-specific reasoning parser.
    pub reasoning_parser: String,
    /// vLLM precision selector; normally `auto`.
    pub dtype: String,
}
impl Default for Vllm {
    fn default() -> Self {
        Self {
            tensor_parallel: 1,
            memory_percent: 90,
            tool_parser: String::new(),
            reasoning_parser: String::new(),
            dtype: "auto".into(),
        }
    }
}

/// Where the creating desktop saved a model preset. This is editing metadata,
/// never execution authority: the runtime still uses its captured project policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileScope {
    /// Settings saved with the original project.
    #[default]
    Project,
    /// Settings shared by projects on the same host/account.
    Host,
}
impl ProfileScope {
    /// User-facing preset destination.
    pub fn label(self) -> &'static str {
        match self {
            Self::Project => "This project",
            Self::Host => "This host",
        }
    }
}

/// A saved launch profile with an installed engine and a captured model location.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    /// Inference engine. Missing fields in older saved profiles use Colibri.
    pub backend: Backend,
    /// Display name, independent of the model's API identity.
    pub name: String,
    /// Installed engine launcher, never a shell command line.
    pub executable: String,
    /// Model folder, vLLM Hub ID, or installed Ollama model tag.
    pub model: String,
    /// Exact model ID advertised to clients.
    pub model_id: String,
    /// Context tokens held by the engine and advertised to the agent.
    pub context: u32,
    /// Per-response output ceiling.
    pub output: u32,
    /// Request GPU inference; CPU vLLM requires a CPU build of that engine.
    pub gpu: bool,
    /// Colibri Messages requests override the client's thinking switch when explicit.
    pub colibri_thinking: Thinking,
    /// vLLM-only launch settings, retained when switching backends in a draft.
    pub vllm: Vllm,
    /// Optional Ollama model-store directory on the execution host.
    /// Empty retains the engine's inherited OLLAMA_MODELS/default location.
    pub ollama_models: String,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            backend: Backend::Colibri,
            name: "Colibri".into(),
            executable: "coli".into(),
            model: String::new(),
            model_id: "colibri".into(),
            context: 32768,
            output: 4096,
            gpu: true,
            colibri_thinking: Thinking::Default,
            vllm: Default::default(),
            ollama_models: String::new(),
        }
    }
}
impl Profile {
    /// Change engines without discarding model paths or user-defined names/launchers.
    pub fn select_backend(&mut self, backend: Backend) {
        if self.backend == backend {
            return;
        }
        if self.name == self.backend.label() {
            self.name = backend.label().into();
        }
        if self.executable == self.backend.executable() {
            self.executable = backend.executable().into();
        }
        if self.model_id == self.backend.label().to_lowercase() {
            self.model_id = backend.label().to_lowercase();
        }
        self.backend = backend;
    }
    /// Reject malformed profiles before reserving a runtime or spawning a scheduler step.
    pub fn validate(&self) -> Result<()> {
        for value in [&self.name, &self.executable, &self.model, &self.model_id] {
            ensure!(
                !value.trim().is_empty()
                    && value.len() <= 4096
                    && !value.chars().any(char::is_control),
                "Choose a name, installed model-server executable, model location and model ID"
            );
        }
        ensure!(
            !self.executable.starts_with('-')
                && !self.model_id.starts_with('-')
                && !self.model.starts_with('-'),
            "Invalid model executable or model ID"
        );
        ensure!(
            (256..=262144).contains(&self.context) && (1..=self.context).contains(&self.output),
            "Context must be 256–262144 tokens; output must fit within context"
        );
        if self.backend == Backend::Vllm {
            ensure!(
                !self.model_id.contains('/'),
                "Choose a simple API model ID without '/' for Claude Code; a Hub model ID belongs in Model location"
            );
            ensure!(
                (1..=128).contains(&self.vllm.tensor_parallel),
                "Tensor parallelism must be 1–128 ranks on one node"
            );
            ensure!(
                (1..=100).contains(&self.vllm.memory_percent),
                "GPU memory budget must be 1–100 percent"
            );
            let token = |value: &str| {
                !value.is_empty()
                    && value.len() <= 128
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                    && !value.starts_with('-')
            };
            ensure!(
                token(&self.vllm.tool_parser),
                "Choose the vLLM tool-call parser required by your model"
            );
            ensure!(
                self.vllm.reasoning_parser.is_empty() || token(&self.vllm.reasoning_parser),
                "Invalid vLLM reasoning parser"
            );
            ensure!(token(&self.vllm.dtype), "Invalid vLLM precision");
        }
        if self.backend == Backend::Ollama {
            ensure!(
                self.model.len() <= 256
                    && self
                        .model
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-/:".contains(&b))
                    && !self.model.starts_with(['/', '.'])
                    && !self.model.contains("..")
                    && !self.model.ends_with(['/', ':'])
                    && !self.model.contains("://"),
                "Choose an installed Ollama model tag, such as qwen3-coder:latest"
            );
            ensure!(
                !self.model_id.contains('/'),
                "Choose a simple API model ID without '/' for Claude Code"
            );
            ensure!(
                self.ollama_models.len() <= 4096
                    && !self.ollama_models.chars().any(char::is_control),
                "Invalid Ollama model-store directory"
            );
        }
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
    /// Captured launch settings for editing a stopped server after its preset was deleted.
    #[serde(default)]
    pub profile: Option<Profile>,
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
        profile: Box<Profile>,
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
    fn old_profiles_remain_colibri_and_engine_changes_preserve_user_values() {
        let old: Profile =
            serde_json::from_str(r#"{"executable":"coli","model":"/models/old"}"#).unwrap();
        assert_eq!(old.backend, Backend::Colibri);
        assert_eq!(old.colibri_thinking, Thinking::Default);
        assert!(old.validate().is_ok());
        let mut profile = old;
        profile.colibri_thinking = Thinking::On;
        profile.select_backend(Backend::Vllm);
        assert_eq!(profile.executable, "vllm");
        assert_eq!(profile.name, "vLLM");
        assert_eq!(profile.model, "/models/old");
        assert!(
            profile.validate().is_err(),
            "A model's parser must be selected explicitly"
        );
        profile.vllm.tool_parser = "hermes".into();
        assert!(profile.validate().is_ok());
        assert_eq!(
            serde_json::from_value::<Profile>(serde_json::to_value(&profile).unwrap()).unwrap(),
            profile
        );
        profile.name = "My model".into();
        profile.executable = "/env/bin/model-wrapper".into();
        profile.model_id = "my-id".into();
        profile.select_backend(Backend::Colibri);
        assert_eq!(profile.name, "My model");
        assert_eq!(profile.executable, "/env/bin/model-wrapper");
        assert_eq!(profile.model_id, "my-id");
        assert_eq!(profile.vllm.tool_parser, "hermes");
        assert_eq!(profile.colibri_thinking, Thinking::On);
    }
    #[test]
    fn vllm_profiles_bound_settings_and_reject_malformed_parser_options() {
        let mut p = Profile {
            backend: Backend::Vllm,
            model: "Qwen/Qwen2.5-Coder-7B-Instruct".into(),
            ..Default::default()
        };
        p.vllm.tool_parser = "hermes".into();
        assert!(p.validate().is_ok());
        p.model_id = "owner/model".into();
        assert!(p.validate().is_err());
        p.model_id = "my-model".into();
        for value in ["", "--host", "hermes --port 1", "hermes\n"] {
            p.vllm.tool_parser = value.into();
            assert!(p.validate().is_err());
        }
        p.vllm.tool_parser = "qwen3_coder".into();
        for n in [0, 129] {
            p.vllm.tensor_parallel = n;
            assert!(p.validate().is_err());
        }
        p.vllm.tensor_parallel = 2;
        for n in [0, 101] {
            p.vllm.memory_percent = n;
            assert!(p.validate().is_err());
        }
        p.vllm.memory_percent = 80;
        p.model = "--config".into();
        assert!(p.validate().is_err());
    }
    #[test]
    fn ollama_profiles_keep_installed_tags_separate_from_api_ids_and_model_stores() {
        let mut p = Profile::default();
        p.select_backend(Backend::Ollama);
        assert_eq!(p.executable, "ollama");
        assert_eq!(p.name, "Ollama");
        assert_eq!(p.model_id, "ollama");
        p.model = "qwen3-coder:latest".into();
        p.ollama_models = "/shared/ollama models".into();
        assert!(p.validate().is_ok());
        let saved = serde_json::to_value(&p).unwrap();
        assert_eq!(serde_json::from_value::<Profile>(saved).unwrap(), p);
        for model in [
            "/models/weights",
            "../model",
            "https://example.org/model",
            "model --help",
            "model:",
        ] {
            p.model = model.into();
            assert!(p.validate().is_err(), "{model}");
        }
        p.model = "team/coder:q4".into();
        assert!(p.validate().is_ok());
        p.model_id = "team/coder".into();
        assert!(p.validate().is_err());
    }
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
