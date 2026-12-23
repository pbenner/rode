//! Short-lived model discovery using the captured project-host transport.
use super::{Model, ModelPages};
use crate::{Config, Event, Launch, Provider, Session};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Model metadata loaded independently of a conversation, without a model turn.
pub struct Catalog {
    /// Bounded visible models and their supported reasoning efforts.
    pub models: Vec<Model>,
    /// Discovery failure, retained so drawing the menu does not retry indefinitely.
    pub error: Option<String>,
    launch: Launch,
    controller_offline: bool,
    session: Option<Session>,
    deadline: Instant,
    initialized: bool,
    next_id: u64,
    pending: Option<u64>,
    pages: ModelPages,
    loading: Vec<Model>,
    snapshot: bool,
    diagnostics: String,
    home: Option<String>,
}

impl Catalog {
    /// Initialize a metadata-only connection on the selected host and sandbox.
    /// Never creates, resumes or submits a conversation.
    pub fn open(launch: Launch, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::open_inner(launch, None, wake)
    }

    fn open_inner(
        launch: Launch,
        refresh_home: Option<&str>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let controller_offline = launch
            .plan
            .controller_network_disabled(launch.config.network);
        let timeout = if launch.remote { 420 } else { 60 };
        let result = (|| -> Result<_> {
            ensure!(
                launch.config.provider == Provider::Codex,
                "Only Codex advertises this model catalog"
            );
            launch.config.arguments(false)?;
            Session::catalog(launch.clone(), refresh_home, wake)
        })();
        let (session, error) = match result {
            Ok(session) => (Some(session), None),
            Err(error) => (
                None,
                Some(crate::protocol::clip(&format!("{error:#}"), 2048)),
            ),
        };
        Self {
            models: vec![],
            error,
            launch,
            controller_offline,
            session,
            deadline: Instant::now() + Duration::from_secs(timeout),
            initialized: false,
            next_id: 0,
            pending: None,
            pages: ModelPages::default(),
            loading: vec![],
            snapshot: false,
            diagnostics: String::new(),
            home: refresh_home.map(str::to_owned),
        }
    }

    /// Whether discovery belongs to the currently selected provider/executable.
    pub fn matches(&self, config: &Config) -> bool {
        self.launch.config.same_process(config)
    }

    /// Whether a complete catalog is available, including a successful empty list.
    pub fn has_snapshot(&self) -> bool {
        self.snapshot
    }

    /// Reload on the original host and policy without changing any conversation.
    /// Keep the last complete catalog until every new page has arrived.
    pub fn refresh(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        if self.busy() {
            return;
        }
        if self.snapshot && self.home.is_none() {
            self.error = Some("This agent did not report its Codex home directory. Update the Codex executable to refresh its model cache.".into());
            return;
        }
        let home = self.home.clone();
        let models = std::mem::take(&mut self.models);
        let snapshot = self.snapshot;
        *self = Self::open_inner(self.launch.clone(), home.as_deref(), wake);
        self.models = models;
        self.snapshot = snapshot;
    }

    /// Whether a connection or model-list response is still pending.
    pub fn busy(&self) -> bool {
        self.session.is_some()
    }

    /// Process available metadata and release the process after the final page.
    pub fn poll(&mut self) {
        for _ in 0..64 {
            let Some(event) = self.session.as_ref().and_then(Session::poll) else {
                break;
            };
            let result = match event {
                Event::Started => {
                    self.deadline = Instant::now() + Duration::from_secs(60);
                    self.call(
                        "initialize",
                        crate::initialization::parameters(
                            self.launch.config.provider,
                            crate::initialization::Role::Catalog,
                        ),
                    )
                }
                Event::Message(value) => self.receive(value),
                Event::Stderr(message) => {
                    self.diagnostics =
                        crate::protocol::clip(&format!("{}\n{message}", self.diagnostics), 2048);
                    Ok(())
                }
                Event::Error(error) => Err(anyhow::anyhow!(error)),
                Event::Exited(code) => Err(anyhow::anyhow!(
                    "Model discovery exited before completing ({code:?}){}",
                    if self.diagnostics.is_empty() {
                        String::new()
                    } else {
                        format!("\n{}", self.diagnostics.trim())
                    }
                )),
            };
            if let Err(error) = result {
                self.fail(&format!("{error:#}"));
            }
        }
        if self.busy() && Instant::now() >= self.deadline {
            self.fail("Model discovery timed out. Check the agent executable and authentication on this host.");
        }
    }

    fn fail(&mut self, error: &str) {
        self.error = Some(crate::protocol::clip(
            &crate::network::explain_error(
                self.launch.config.provider,
                self.controller_offline,
                error,
                2048,
            ),
            2048,
        ));
        self.session = None;
        self.loading.clear();
    }

    fn call(&mut self, method: &str, params: Value) -> Result<()> {
        let id = self.next_id;
        self.next_id += 1;
        self.session
            .as_ref()
            .unwrap()
            .send(&json!({"id":id,"method":method,"params":params}))?;
        self.pending = Some(id);
        Ok(())
    }

    fn receive(&mut self, value: Value) -> Result<()> {
        if value.get("method").is_some()
            || self.pending.is_none()
            || value["id"].as_u64() != self.pending
        {
            return Ok(());
        }
        self.pending = None;
        if let Some(error) = value.get("error") {
            anyhow::bail!(
                "{}",
                error["message"]
                    .as_str()
                    .unwrap_or("The agent could not provide a model catalog")
            );
        }
        if !self.initialized {
            self.home = value["result"]["codexHome"]
                .as_str()
                .filter(|home| {
                    home.len() <= 4096
                        && !home.contains('\0')
                        && std::path::Path::new(home).is_absolute()
                })
                .map(str::to_owned);
            self.initialized = true;
            self.session
                .as_ref()
                .unwrap()
                .send(&json!({"method":"initialized","params":{}}))?;
            return self.call("model/list", json!({"limit":32,"includeHidden":false}));
        }
        let result = &value["result"];
        ensure!(
            result["data"].is_array(),
            "The agent returned an invalid model catalog"
        );
        if let Some(cursor) = self.pages.append(&mut self.loading, result) {
            self.call(
                "model/list",
                json!({"limit":32,"includeHidden":false,"cursor":cursor}),
            )?;
        } else {
            self.models = std::mem::take(&mut self.loading);
            self.snapshot = true;
            self.session = None;
        }
        Ok(())
    }
}
