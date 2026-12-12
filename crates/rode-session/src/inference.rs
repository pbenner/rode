//! Host-side model relay. The runtime store owns its transport and lifetime.
mod worker;
use anyhow::{Context, Result, ensure};
use rode_runtime_core::{
    inference::{self, Command, Event, Profile},
    process::{self, Session},
};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

/// Private endpoint resolved only when creating an agent under the same policy.
#[derive(Clone)]
pub(super) struct Endpoint {
    pub url: String,
    pub key: String,
    pub profile: Profile,
}
impl Endpoint {
    /// Resolve provider aliases and token limits on the host. Capabilities never
    /// become part of the desktop's saved agent configuration.
    pub fn configure(
        &self,
        config: &mut rode_agent_core::Config,
        env: &mut BTreeMap<String, String>,
    ) {
        if config.provider == rode_agent_core::Provider::Local {
            env.insert("RODE_MODEL_API_KEY".into(), self.key.clone());
            env.insert("RODE_MODEL_BASE_URL".into(), format!("{}/v1", self.url));
            env.insert("RODE_MODEL_ID".into(), self.profile.model_id.clone());
            env.insert(
                "RODE_MODEL_CONTEXT".into(),
                self.profile.context.to_string(),
            );
            return;
        }
        // Empty values also override any provider credentials inherited by the daemon.
        for name in [
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_USE_FOUNDRY",
            "CLAUDE_CODE_USE_ANTHROPIC_AWS",
        ] {
            env.insert(name.into(), String::new());
        }
        let model = &self.profile.model_id;
        env.insert("ANTHROPIC_BASE_URL".into(), self.url.clone());
        env.insert("ANTHROPIC_API_KEY".into(), self.key.clone());
        if matches!(
            self.profile.backend,
            inference::Backend::Vllm | inference::Backend::Ollama
        ) {
            env.insert("ANTHROPIC_AUTH_TOKEN".into(), self.key.clone());
        }
        env.insert("ANTHROPIC_MODEL".into(), model.clone());
        env.insert("ANTHROPIC_CUSTOM_MODEL_OPTION".into(), model.clone());
        for family in ["OPUS", "SONNET", "HAIKU", "FABLE"] {
            env.insert(format!("ANTHROPIC_DEFAULT_{family}_MODEL"), model.clone());
        }
        env.insert(
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS".into(),
            self.profile.context.to_string(),
        );
        env.insert(
            "CLAUDE_CODE_MAX_OUTPUT_TOKENS".into(),
            self.profile.output.to_string(),
        );
        // Claude's 25K-token Read/MCP defaults can refill a 32K model immediately
        // after compaction. Size one result for the selected window, leaving room
        // for instructions, conversation and the reply. Tools can page/search
        // larger sources; neither source files nor saved conversations are clipped.
        let tokens = (self.profile.context / 8).max(1);
        for (name, limit) in [
            ("CLAUDE_CODE_FILE_READ_MAX_OUTPUT_TOKENS", tokens.min(25000)),
            ("MAX_MCP_OUTPUT_TOKENS", tokens.min(25000)),
            // Bash measures characters and enforces a 4K-character minimum.
            ("BASH_MAX_OUTPUT_LENGTH", (tokens * 4).clamp(4000, 30000)),
        ] {
            let inherited = std::env::var(name).ok();
            let limit = env
                .get(name)
                .map(String::as_str)
                .or(inherited.as_deref())
                .and_then(|value| value.trim().parse::<u32>().ok())
                .filter(|value| *value > 0)
                .map_or(limit, |value| value.min(limit));
            env.insert(name.into(), limit.to_string());
        }
        config
            .claude_options
            .insert("model".into(), serde_json::Value::String(model.clone()));
    }
}
/// Native agents retain the model while their controllers are alive, independently of UI views.
pub(super) struct Lease(Arc<AtomicUsize>);
impl Lease {
    pub fn new(count: Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(count)
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Connection {
    socket: TcpStream,
    outgoing: VecDeque<Vec<u8>>,
    offset: usize,
    bytes: usize,
    ended: bool,
}
/// A bounded nonblocking relay. Slow clients backpressure the framed transport;
/// they cannot block lifecycle commands, allocate an unbounded queue or choose a destination.
pub(super) struct Client {
    session: Session,
    listener: TcpListener,
    sockets: HashMap<u64, Connection>,
    next: u64,
    queued: VecDeque<Vec<u8>>,
    pending: Option<(u64, Vec<u8>)>,
    pub endpoint: Endpoint,
    pub ready: bool,
    pub finished: bool,
    pub logs: String,
    pub error: String,
}
impl Client {
    pub fn new(session: Session, profile: Profile) -> Result<Self> {
        profile.validate()?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let mut random = [0; 32];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
        let key = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        session.send(&serde_json::to_value(Command::Start {
            profile: Box::new(profile.clone()),
            key: key.clone(),
        })?)?;
        Ok(Self {
            endpoint: Endpoint {
                url: format!("http://127.0.0.1:{}", listener.local_addr()?.port()),
                key,
                profile,
            },
            session,
            listener,
            sockets: HashMap::new(),
            next: 0,
            queued: VecDeque::new(),
            pending: None,
            ready: false,
            finished: false,
            logs: String::new(),
            error: String::new(),
        })
    }
    fn queue(&mut self, command: Command) -> Result<()> {
        self.queued
            .push_back(process::encode_request(&serde_json::to_value(command)?)?);
        Ok(())
    }
    fn log(&mut self, text: &str) {
        self.logs.push_str(text);
        if self.logs.len() > 32768 {
            let mut start = self.logs.len() - 32768;
            while !self.logs.is_char_boundary(start) {
                start += 1;
            }
            self.logs.drain(..start);
        }
    }
    /// Poll transport, network and diagnostics without blocking a native runtime worker.
    pub fn poll(&mut self) -> Result<bool> {
        let mut changed = false;
        for _ in 0..4 {
            if !self.ready
                || self.sockets.len() >= inference::CONNECTIONS
                || self.queued.len() >= 32
            {
                break;
            }
            match self.listener.accept() {
                Ok((socket, _)) => {
                    socket.set_nonblocking(true)?;
                    self.next = self
                        .next
                        .checked_add(1)
                        .context("Model connection IDs exhausted")?;
                    self.sockets.insert(
                        self.next,
                        Connection {
                            socket,
                            outgoing: VecDeque::new(),
                            offset: 0,
                            bytes: 0,
                            ended: false,
                        },
                    );
                    self.queue(Command::Open { id: self.next })?;
                    changed = true;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        let mut commands = vec![];
        let mut closed = vec![];
        for (&id, connection) in &mut self.sockets {
            if !connection.ended && self.queued.len() + commands.len() < 32 {
                let mut bytes = [0; inference::CHUNK];
                match connection.socket.read(&mut bytes) {
                    Ok(0) => {
                        closed.push(id);
                        continue;
                    }
                    Ok(n) => {
                        commands.push(Command::Data {
                            id,
                            bytes: bytes[..n].to_vec(),
                        });
                        changed = true;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => {
                        closed.push(id);
                        continue;
                    }
                }
            }
            if let Some(front) = connection.outgoing.front() {
                match connection.socket.write(&front[connection.offset..]) {
                    Ok(0) => closed.push(id),
                    Ok(n) => {
                        changed = true;
                        connection.offset += n;
                        connection.bytes -= n;
                        if connection.offset == front.len() {
                            connection.outgoing.pop_front();
                            connection.offset = 0;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => closed.push(id),
                }
            }
            if connection.ended && connection.outgoing.is_empty() {
                closed.push(id);
            }
        }
        for id in closed {
            if let Some(connection) = self.sockets.remove(&id) {
                let _ = connection.socket.shutdown(Shutdown::Both);
                commands.push(Command::Close { id });
            }
        }
        for command in commands {
            self.queue(command)?;
        }
        while let Some(bytes) = self.queued.front_mut() {
            if !self.session.writer().try_send_buffer(bytes)? {
                break;
            }
            self.queued.pop_front();
        }
        if let Some((id, bytes)) = self.pending.take()
            && let Some(connection) = self.sockets.get_mut(&id)
        {
            if connection.bytes + bytes.len() > 256 * 1024 {
                self.pending = Some((id, bytes));
                return Ok(changed);
            }
            connection.bytes += bytes.len();
            connection.outgoing.push_back(bytes);
        }
        for _ in 0..64 {
            let Some(event) = self.session.poll() else {
                break;
            };
            changed = true;
            match event {
                process::Event::Message(value) => match serde_json::from_value::<Event>(value)? {
                    Event::Ready => self.ready = true,
                    Event::Log { text } => self.log(&text),
                    Event::Error { message } => {
                        self.error = message;
                        self.finished = true;
                    }
                    Event::Close { id } => {
                        if let Some(connection) = self.sockets.get_mut(&id) {
                            connection.ended = true;
                        }
                    }
                    Event::Data { id, bytes } => {
                        ensure!(
                            bytes.len() <= inference::CHUNK,
                            "Model response packet is too large"
                        );
                        if let Some(connection) = self.sockets.get_mut(&id) {
                            if connection.bytes + bytes.len() > 256 * 1024 {
                                self.pending = Some((id, bytes));
                                break;
                            }
                            connection.bytes += bytes.len();
                            connection.outgoing.push_back(bytes);
                        }
                    }
                },
                process::Event::Stderr(text) => self.log(&text),
                process::Event::Error(message) => {
                    self.error = message;
                    self.finished = true;
                }
                process::Event::Exited(code) => {
                    if self.error.is_empty() {
                        self.error = format!("Model worker ended ({code:?})\n{}", self.logs);
                    }
                    self.finished = true;
                }
                process::Event::Started => {}
            }
        }
        Ok(changed)
    }
    pub fn stop(&mut self) {
        self.ready = false;
        for connection in self.sockets.drain().map(|(_, c)| c) {
            let _ = connection.socket.shutdown(Shutdown::Both);
        }
        self.session.stop();
    }
    pub fn stopping(&self) -> bool {
        !self.session.is_finished()
    }
}
/// Native helper entry point, used locally and through the verified Slurm launcher.
pub(crate) fn worker() -> Result<()> {
    worker::run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_codex_resolves_credentials_privately_without_overwriting_manual_preferences() {
        let endpoint = Endpoint {
            url: "http://127.0.0.1:1234".into(),
            key: "private-capability".into(),
            profile: Profile {
                model_id: "selected-model".into(),
                context: 32768,
                ..Default::default()
            },
        };
        let mut config = rode_agent_core::Config {
            provider: rode_agent_core::Provider::Local,
            model_server: "s-model".into(),
            local_url: "http://manual.invalid/v1".into(),
            local_model: "manual-model".into(),
            ..Default::default()
        };
        let before = config.clone();
        let mut env = BTreeMap::new();
        endpoint.configure(&mut config, &mut env);
        assert_eq!(config, before);
        assert_eq!(env["RODE_MODEL_BASE_URL"], "http://127.0.0.1:1234/v1");
        assert_eq!(env["RODE_MODEL_API_KEY"], "private-capability");
        assert_eq!(env["RODE_MODEL_ID"], "selected-model");
        assert_eq!(env["RODE_MODEL_CONTEXT"], "32768");
        assert!(!env.contains_key("ANTHROPIC_API_KEY"));
        assert!(
            !config
                .argv()
                .unwrap()
                .join(" ")
                .contains("private-capability")
        );
    }

    #[test]
    fn managed_agents_size_tool_results_for_the_selected_context() {
        for backend in [
            inference::Backend::Colibri,
            inference::Backend::Vllm,
            inference::Backend::Ollama,
        ] {
            for (context, tokens, characters) in [
                (32768, 4096, 16384),
                (65536, 8192, 30000),
                (262144, 25000, 30000),
            ] {
                let endpoint = Endpoint {
                    url: "http://127.0.0.1:1234".into(),
                    key: "private-capability".into(),
                    profile: Profile {
                        backend,
                        context,
                        ..Default::default()
                    },
                };
                let mut config = rode_agent_core::Config {
                    provider: rode_agent_core::Provider::Claude,
                    model_server: "s-model".into(),
                    ..Default::default()
                };
                let mut env = BTreeMap::from([
                    (
                        "CLAUDE_CODE_FILE_READ_MAX_OUTPUT_TOKENS".into(),
                        "25000".into(),
                    ),
                    ("MAX_MCP_OUTPUT_TOKENS".into(), "25000".into()),
                    ("BASH_MAX_OUTPUT_LENGTH".into(), "30000".into()),
                ]);
                endpoint.configure(&mut config, &mut env);
                assert_eq!(env["CLAUDE_CODE_MAX_CONTEXT_TOKENS"], context.to_string());
                assert_eq!(env["CLAUDE_CODE_MAX_OUTPUT_TOKENS"], "4096");
                assert_eq!(
                    env["CLAUDE_CODE_FILE_READ_MAX_OUTPUT_TOKENS"],
                    tokens.to_string()
                );
                assert_eq!(env["MAX_MCP_OUTPUT_TOKENS"], tokens.to_string());
                assert_eq!(env["BASH_MAX_OUTPUT_LENGTH"], characters.to_string());
                assert!(!env.contains_key("DISABLE_AUTO_COMPACT"));
            }
        }
    }

    #[test]
    fn managed_agents_preserve_stricter_tool_output_preferences() {
        let endpoint = Endpoint {
            url: "http://127.0.0.1:1234".into(),
            key: "private-capability".into(),
            profile: Profile::default(),
        };
        for values in [("1024", "512", "4000"), (" 1024 ", "512\n", "\t4000 ")] {
            let limits = BTreeMap::from([
                (
                    "CLAUDE_CODE_FILE_READ_MAX_OUTPUT_TOKENS".into(),
                    values.0.into(),
                ),
                ("MAX_MCP_OUTPUT_TOKENS".into(), values.1.into()),
                ("BASH_MAX_OUTPUT_LENGTH".into(), values.2.into()),
            ]);
            let mut env = limits.clone();
            endpoint.configure(&mut rode_agent_core::Config::default(), &mut env);
            for (name, value) in limits {
                assert_eq!(env[&name], value.trim());
            }
        }
    }
}
