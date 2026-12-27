//! Short-lived account/model or skill discovery using the captured project-host transport.
use super::{Model, ModelPages};
use crate::account::Status;
use crate::{Config, Event, Launch, Provider, Session};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
enum Call {
    Initialize,
    Account,
    AuthStatus,
    Models,
    Skills,
}

/// Backend metadata loaded independently of a conversation or model turn.
pub struct Catalog {
    /// Bounded visible models and their supported reasoning efforts.
    pub models: Vec<Model>,
    /// Discovery failure, retained so drawing the menu does not retry indefinitely.
    pub error: Option<String>,
    /// Separately requested skills, using this same captured host transport.
    pub skills: crate::skills::List,
    skills_only: bool,
    launch: Launch,
    controller_offline: bool,
    session: Option<Session>,
    deadline: Instant,
    next_id: u64,
    pending: Option<(u64, Call)>,
    pages: ModelPages,
    loading: Vec<Model>,
    snapshot: bool,
    diagnostics: String,
    home: Option<String>,
    account: Status,
}

impl Catalog {
    /// Initialize a metadata-only connection on the selected host and sandbox.
    /// Never creates, resumes or submits a conversation.
    pub fn open(launch: Launch, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::open_inner(launch, None, false, wake)
    }

    /// Discover Codex skills without requiring login, models or a conversation.
    pub fn open_skills(launch: Launch, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::open_inner(launch, None, true, wake)
    }

    fn open_inner(
        launch: Launch,
        refresh_home: Option<&str>,
        skills_only: bool,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let controller_offline = launch
            .plan
            .controller_network_disabled(launch.config.network);
        let timeout = if launch.remote { 420 } else { 60 };
        let result = (|| -> Result<_> {
            ensure!(
                skills_only || !launch.config.provider.is_local(),
                "Model-server connections do not use cloud account discovery"
            );
            ensure!(
                !skills_only || !launch.config.provider.is_acp(),
                "This agent advertises commands through its conversation"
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
            skills: Default::default(),
            skills_only,
            launch,
            controller_offline,
            session,
            deadline: Instant::now() + Duration::from_secs(timeout),
            next_id: 0,
            pending: None,
            pages: ModelPages::default(),
            loading: vec![],
            snapshot: false,
            diagnostics: String::new(),
            home: refresh_home.map(str::to_owned),
            account: Status::Unknown,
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

    /// Account status reported by this backend, without inspecting credentials.
    pub fn account_status(&self) -> Status {
        self.account
    }

    /// Apply a new observation from this same backend's live connection.
    pub fn observe_account(&mut self, status: Status) {
        self.account = status;
    }

    /// Reload on the original host and policy without changing any conversation.
    /// Keep the last complete catalog until every new page has arrived.
    pub fn refresh(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.reload(!self.skills_only, wake);
    }

    /// Recheck account metadata without expiring Codex's model cache.
    pub fn check_account(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.reload(false, wake);
    }

    fn reload(&mut self, expire_models: bool, wake: Arc<dyn Fn() + Send + Sync>) {
        if self.busy() {
            return;
        }
        if expire_models
            && self.launch.config.provider == Provider::Codex
            && self.snapshot
            && self.home.is_none()
        {
            self.error = Some("This agent did not report its Codex home directory. Update the Codex executable to refresh its model cache.".into());
            return;
        }
        let home = self.home.clone();
        let models = std::mem::take(&mut self.models);
        let skills = std::mem::take(&mut self.skills);
        let snapshot = self.snapshot;
        let account = self.account;
        *self = Self::open_inner(
            self.launch.clone(),
            if expire_models { home.as_deref() } else { None },
            self.skills_only,
            wake,
        );
        self.home = home;
        self.models = models;
        self.skills = skills;
        self.snapshot = snapshot;
        self.account = account;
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
                        Call::Initialize,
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
                    "Agent metadata discovery exited before completing ({code:?}){}",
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
            self.fail("Agent metadata discovery timed out. Check the agent executable and authentication on this host.");
        }
    }

    fn fail(&mut self, error: &str) {
        if self.launch.config.provider.is_acp() {
            self.account = Status::Unknown;
        }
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

    fn call(&mut self, method: &str, params: Value, call: Call) -> Result<()> {
        let id = self.next_id;
        self.next_id += 1;
        self.session
            .as_ref()
            .unwrap()
            .send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        self.pending = Some((id, call));
        Ok(())
    }

    fn request_models(&mut self) -> Result<()> {
        self.call(
            "model/list",
            json!({"limit":32,"includeHidden":false}),
            Call::Models,
        )
    }

    fn receive(&mut self, value: Value) -> Result<()> {
        if value.get("method").is_some()
            || self.pending.is_none()
            || value["id"].as_u64() != self.pending.map(|(id, _)| id)
        {
            return Ok(());
        }
        let (_, call) = self.pending.take().unwrap();
        if let Some(error) = value.get("error") {
            if matches!(call, Call::Skills) && error["code"] == -32601 {
                self.skills = crate::skills::List {
                    loaded: true,
                    unsupported: true,
                    ..Default::default()
                };
                self.session = None;
                return Ok(());
            }
            // Older compatible peers may not expose account metadata. They
            // can still advertise their models without a conversation.
            if matches!(call, Call::Account) && error["code"] == -32601 {
                self.account = Status::Unknown;
                return self.request_models();
            }
            if matches!(call, Call::AuthStatus) && error["code"] == -32601 {
                self.account = Status::Unknown;
                self.session = None;
                return Ok(());
            }
            anyhow::bail!(
                "{}",
                error["message"]
                    .as_str()
                    .unwrap_or("The agent could not provide metadata")
            );
        }
        if matches!(call, Call::Initialize) {
            if self.launch.config.provider.is_acp() {
                let result = &value["result"];
                ensure!(
                    result["protocolVersion"] == 1,
                    "Agent does not support ACP v1."
                );
                if crate::account::acp_supported(result) {
                    return self.call("auth/status", json!({}), Call::AuthStatus);
                }
                self.account = Status::Unknown;
                self.session = None;
                return Ok(());
            }
            self.home = value["result"]["codexHome"]
                .as_str()
                .filter(|home| {
                    home.len() <= 4096
                        && !home.contains('\0')
                        && std::path::Path::new(home).is_absolute()
                })
                .map(str::to_owned);
            self.session
                .as_ref()
                .unwrap()
                .send(&json!({"method":"initialized","params":{}}))?;
            if self.skills_only {
                return self.call(
                    "skills/list",
                    json!({"cwds":[self.launch.plan.root],"forceReload":true}),
                    Call::Skills,
                );
            }
            return self.call("account/read", json!({"refreshToken":false}), Call::Account);
        }
        if matches!(call, Call::Account) {
            let result = &value["result"];
            self.account = Status::codex(result);
            ensure!(
                self.account != Status::Required,
                "Codex is not signed in on this host. Open Chat settings to sign in, then refresh models."
            );
            return self.request_models();
        }
        if matches!(call, Call::AuthStatus) {
            self.account = Status::acp(&value["result"]);
            self.session = None;
            return Ok(());
        }
        if matches!(call, Call::Skills) {
            self.skills = crate::skills::List::codex(&value["result"], &self.launch.plan.root)?;
            self.session = None;
            return Ok(());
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
                Call::Models,
            )?;
        } else {
            self.models = std::mem::take(&mut self.loading);
            self.snapshot = true;
            self.session = None;
        }
        Ok(())
    }
}
