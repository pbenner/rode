//! Disposable local/SSH views of host-owned agent controllers. Preparation,
//! helper deployment and control operations run off the GUI thread. Dropping a
//! view closes only its bridge; the host decides last-view lifetime.
use super::{Config, Launch};
use crate::sessions as service;
use anyhow::{Context, Result, ensure};
use rode_agent_core::service::{Command, Info, Persistence, Spec, State};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

/// Local/SSH service operation using the same verified helper as native terminals.
pub fn request(launch: &Launch, request: rode_session::Request) -> Result<service::Reply> {
    let operation = service::Operation::Agents {
        mise: launch.plan.environment.mise && !launch.config.native_tools(),
        request: Box::new(request),
    };
    service::on_host(&launch.plan, launch.remote.as_ref(), operation)
}
struct Preparing {
    pending: AtomicBool,
    cancelled: AtomicBool,
}
struct QueueRequest {
    id: String,
    operation: rode_agent_core::queue::Action,
    sent: Option<std::time::Instant>,
}
impl QueueRequest {
    fn needs_confirmed_style(&self) -> bool {
        super::response_style::requires_confirmation(&self.operation)
    }
}
/// One controlling attachment. Messages and history restoration create controllers;
/// metadata checks and setting persistence alone create no process.
pub struct Client {
    launch: Launch,
    ready: mpsc::Receiver<Result<(service::Reply, Info), String>>,
    preparing: Arc<Preparing>,
    bridge: Option<crate::process::Session>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Latest acknowledged host state.
    pub state: Option<State>,
    /// Last connection/preparation failure, consumed by its owning UI.
    pub error: Option<String>,
    id: String,
    desired: Persistence,
    persistence_pending: Option<Persistence>,
    queue_requests: VecDeque<QueueRequest>,
    /// Retain the user's request separately from the host's acknowledged setting.
    requested_style: super::Personality,
    /// Reattachments adopt their first saved setting instead of the workspace default.
    adopt_style: bool,
    replace: Option<String>,
    /// A requested explicit End is distinct from detaching a persistent view.
    pub ending: bool,
    closed: bool,
}
impl Client {
    /// Prepare and create a host-owned conversation, or explicit history browser.
    pub fn start(
        launch: Launch,
        text: Option<String>,
        attachments: Vec<rode_agent_core::attachment::Attachment>,
        persistent: impl Into<Persistence>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        let persistent = persistent.into();
        launch.config.arguments(text.is_some())?;
        rode_agent_core::Plan {
            root: launch.plan.root.clone(),
            active: launch.plan.active,
            project_read_only: launch.plan.project_read_only,
            prefix: launch.plan.prefix.clone(),
        }
        .controller_prefix(launch.config.network)?;
        if let Some(text) = &text {
            rode_agent_core::attachment::Policy::new(launch.config.provider)
                .validate(text, &attachments)?;
        }
        let id = rode_session::new_id()?;
        let mut client = Self::pending(launch.clone(), id.clone(), persistent, wake.clone());
        let (tx, rx) = mpsc::channel();
        client.ready = rx;
        let preparing = client.preparing.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<_> {
                let argv = launch.config.arguments(text.is_some())?;
                let mut plan = launch.plan.clone();
                if launch.config.native_tools() {
                    // Project environment providers may evaluate code from editable files.
                    plan.environment.mise = false;
                }
                let executable = if let Some(runtime) = crate::bundled::Kind::from_marker(&argv[0])
                {
                    let (program, prefix) = crate::bundled::prepare(
                        runtime,
                        &plan,
                        launch.remote.as_ref(),
                        &preparing.cancelled,
                    )?;
                    plan.prefix = prefix;
                    program
                } else {
                    argv[0].clone()
                };
                ensure!(
                    !preparing.cancelled.load(Ordering::Acquire),
                    "Agent start cancelled"
                );
                let title = text
                    .as_deref()
                    .and_then(|s| s.lines().find(|l| !l.trim().is_empty()))
                    .unwrap_or("Saved conversations");
                let name: String = title.chars().filter(|c| !c.is_control()).take(60).collect();
                // The controller must not evaluate project-controlled setup
                // with its network exception. Native commands resolve that
                // setup only after entering the original offline boundary;
                // native file helpers continue to disable it entirely.
                let mut tool_plan = plan.clone();
                tool_plan.environment = launch.plan.environment.clone();
                let spec = Spec {
                    id: id.clone(),
                    name,
                    policy: service::fingerprint(&launch.plan),
                    mode: plan.label().into(),
                    config: launch.config.clone(),
                    plan: rode_agent_core::Plan {
                        root: plan.root.clone(),
                        active: plan.active,
                        project_read_only: plan.project_read_only,
                        prefix: plan.execution_prefix(&launch.python)?,
                    },
                    executable,
                    file_tool_plan: Some(serde_json::to_value(&tool_plan)?),
                    env: BTreeMap::new(),
                    python: launch.python.clone(),
                    persistent,
                    text,
                    attachments,
                };
                let reply = request(
                    &launch,
                    rode_session::Request::CreateAgent {
                        spec: Box::new(spec),
                    },
                )?;
                let rode_session::Response::Agent(info) = &reply.response else {
                    anyhow::bail!("Unexpected background-agent creation reply");
                };
                let info = info.clone();
                if preparing.cancelled.load(Ordering::Acquire) {
                    request(
                        &launch,
                        rode_session::Request::EndAgent {
                            id: id.clone(),
                            policy: info.policy.clone(),
                        },
                    )?;
                    anyhow::bail!("Agent start cancelled");
                }
                Ok((reply, info))
            })()
            .map_err(|e| format!("{e:#}"));
            if let Err(mpsc::SendError(Ok((_, info)))) = tx.send(result)
                && (!persistent.enabled() || preparing.cancelled.load(Ordering::Acquire))
            {
                let _ = request(
                    &launch,
                    rode_session::Request::EndAgent {
                        id,
                        policy: info.policy,
                    },
                );
            }
            preparing.pending.store(false, Ordering::Release);
            wake();
        });
        Ok(client)
    }
    fn pending(
        launch: Launch,
        id: String,
        desired: Persistence,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (_, ready) = mpsc::channel();
        Self {
            requested_style: launch.config.personality,
            adopt_style: false,
            replace: None,
            launch,
            ready,
            preparing: Arc::new(Preparing {
                pending: AtomicBool::new(true),
                cancelled: AtomicBool::new(false),
            }),
            bridge: None,
            wake,
            state: None,
            error: None,
            id,
            desired,
            persistence_pending: None,
            queue_requests: VecDeque::new(),
            ending: false,
            closed: false,
        }
    }
    /// Attach an existing controller without submitting a model prompt.
    pub fn attach(launch: Launch, info: Info, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::attach_with(launch, info, wake, None)
    }
    /// Replace only the controlling lease explicitly confirmed by the user.
    pub fn take_over(launch: Launch, info: Info, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let replace = Some(
            info.controller
                .as_ref()
                .map(|c| c.id.clone())
                .unwrap_or_default(),
        );
        Self::attach_with(launch, info, wake, replace)
    }

    fn attach_with(
        launch: Launch,
        info: Info,
        wake: Arc<dyn Fn() + Send + Sync>,
        replace: Option<String>,
    ) -> Self {
        let mut client = Self::pending(
            launch.clone(),
            info.id.clone(),
            info.persistent,
            wake.clone(),
        );
        client.adopt_style = true;
        client.replace = replace;
        let (tx, rx) = mpsc::channel();
        client.ready = rx;
        let preparing = client.preparing.clone();
        std::thread::spawn(move || {
            let result = request(&launch, rode_session::Request::Agents)
                .map(|reply| (reply, info))
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
            preparing.pending.store(false, Ordering::Release);
            wake();
        });
        client
    }
    fn connect(&mut self, reply: service::Reply, info: Info) -> Result<()> {
        ensure!(
            info.policy == service::fingerprint(&self.launch.plan),
            "Open the agent's original project and sandbox policy before attaching"
        );
        let mut argv = vec![reply.executable];
        argv.extend(reply.prefix);
        argv.extend([
            "attach-agent".into(),
            "--heartbeat".into(),
            info.id,
            info.policy,
            serde_json::to_string(&rode_agent_core::service::Attachment {
                owner: crate::desktop::owner(),
                replace: self.replace.clone(),
            })?,
        ]);
        let control = crate::sandbox::Plan {
            root: self.launch.plan.root.clone(),
            ..Default::default()
        };
        // The broker connection remains outside the project namespace, like
        // native terminal attachment. The agent itself retains its fixed policy.
        self.bridge = Some(crate::process::Session::start_with_heartbeat(
            crate::process::Launch {
                argv,
                plan: control,
                remote: self.launch.remote.clone(),
                python: "off".into(),
                python_program: false,
                line_limit: rode_agent_core::LINE_LIMIT,
                native_debug: false,
            },
            serde_json::to_value(Command::Heartbeat)?,
            self.wake.clone(),
        )?);
        if self.ending {
            self.send(Command::End)?;
        }
        Ok(())
    }
    /// Drain bounded service updates; the host owns all protocol deadlines.
    pub fn poll(&mut self) -> Option<State> {
        if self.bridge.is_none() && !self.closed {
            match self.ready.try_recv() {
                Ok(Ok((reply, info))) => {
                    if let Err(error) = self.connect(reply, info) {
                        self.error = Some(format!("{error:#}"));
                        self.closed = true;
                    }
                }
                Ok(Err(error)) => {
                    self.error = Some(error);
                    self.closed = true;
                }
                Err(_) => {}
            }
        }
        let mut update = None;
        for _ in 0..16 {
            let Some(event) = self.bridge.as_ref().and_then(crate::process::Session::poll) else {
                break;
            };
            match event {
                crate::process::Event::Message(value) => {
                    match serde_json::from_value::<rode_agent_core::service::Update>(value)
                        .map_err(anyhow::Error::from)
                        .and_then(|update| update.apply(self.state.as_ref()))
                    {
                        Ok(state) => {
                            self.accept_state(state.clone());
                            update = Some(state);
                        }
                        Err(error) => {
                            self.error = Some(format!("Invalid agent service reply: {error}"))
                        }
                    }
                }
                crate::process::Event::Error(error) | crate::process::Event::Stderr(error) => {
                    self.error = Some(error)
                }
                crate::process::Event::Exited(_) => {
                    self.closed = true;
                    if self.state.as_ref().is_some_and(|s| s.info.alive) {
                        self.error.get_or_insert_with(|| "Agent view disconnected; persistent work may still be running. Use Running to reattach.".into());
                    }
                }
                crate::process::Event::Started => {}
            }
        }
        if !self.closed && self.bridge.is_some() && self.state.is_some() {
            if self.queue_requests.front().is_some_and(|r| {
                r.sent
                    .is_some_and(|sent| sent.elapsed() >= std::time::Duration::from_secs(30))
            }) {
                self.error = Some("Queued prompt changes were not acknowledged. Reattach the agent before closing Rode.".into());
                self.closed = true;
            } else if let Some(request) = self
                .queue_requests
                .front()
                .filter(|r| r.sent.is_none() && self.queue_request_ready(r))
            {
                let result = self.send(Command::Queue {
                    request: request.id.clone(),
                    operation: request.operation.clone(),
                });
                match result {
                    Ok(()) => {
                        self.queue_requests.front_mut().unwrap().sent =
                            Some(std::time::Instant::now())
                    }
                    Err(error) if error.to_string().contains("full") => {}
                    Err(error) => {
                        self.error = Some(error.to_string());
                        self.closed = true;
                    }
                }
            }
        }
        if self.closed {
            if !self.queue_requests.is_empty() {
                self.error.get_or_insert_with(|| "Queued prompt changes were not acknowledged. Reattach the agent to check its saved queue.".into());
            }
            self.bridge = None;
            self.persistence_pending = None;
        }
        update
    }
    /// Queue an explicit controller action without blocking the UI.
    pub fn send(&self, action: Command) -> Result<()> {
        ensure!(
            !self.closed,
            "Agent view is disconnected; reattach from Running"
        );
        if let Command::Submit { config, .. } = &action {
            self.require_response_style(config.personality)?;
        }
        self.bridge
            .as_ref()
            .context("Agent service is still preparing")?
            .send(&serde_json::to_value(action)?)
    }
    /// Save an ordered queue action; retain it until the host acknowledges ownership.
    pub fn queue_action(&mut self, operation: rode_agent_core::queue::Action) -> Result<()> {
        ensure!(
            !self.closed,
            "Reattach the agent before changing its queue."
        );
        if super::response_style::requires_confirmation(&operation) {
            let selected = match &operation {
                rode_agent_core::queue::Action::Dispatch { config, .. } => config.personality,
                _ => self.requested_style,
            };
            self.require_response_style(selected)?;
        }
        ensure!(
            self.queue_requests.len() < 64,
            "Wait for queued changes to be saved."
        );
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let correction = matches!(
            operation,
            rode_agent_core::queue::Action::Configure { .. }
                | rode_agent_core::queue::Action::Pause { paused: true }
        );
        if let rode_agent_core::queue::Action::Configure { config }
        | rode_agent_core::queue::Action::Recover { config, .. } = &operation
        {
            self.requested_style = config.personality;
        }
        let request = QueueRequest {
            id: format!("{}-{nanos}-{serial}", std::process::id()),
            operation,
            sent: None,
        };
        // Settings and safety pauses precede unsent prompts, so confirmation
        // cannot deadlock behind held work. Preserve the order of settings and
        // already-sent requests, and never discard a prompt's payload.
        let index = if correction {
            self.queue_requests
                .iter()
                .position(|r| r.sent.is_none() && r.needs_confirmed_style())
                .unwrap_or(self.queue_requests.len())
        } else {
            self.queue_requests.len()
        };
        self.queue_requests.insert(index, request);
        Ok(())
    }

    fn accept_state(&mut self, state: State) {
        if self.adopt_style {
            self.requested_style = state.chat.config.personality;
            self.adopt_style = false;
        }
        if self
            .queue_requests
            .front()
            .is_some_and(|r| r.id == state.queue.acknowledged)
        {
            self.queue_requests.pop_front();
        }
        self.launch.config = state.chat.config.clone();
        if self.persistence_pending == Some(state.info.persistent) {
            self.persistence_pending = None;
        }
        self.desired = state.info.persistent;
        if !state.info.alive {
            self.closed = true;
        }
        self.state = Some(state);
        // Stop future automatic dispatch, without cancelling an existing turn.
        // Pausing is acknowledged through the same ordered queue as other edits.
        if matches!(
            self.response_style_status(self.requested_style),
            Some(super::response_style::Status::Mismatch { .. })
        ) && self.state.as_ref().is_some_and(|s| {
            !s.queue.paused
                && (!s.queue.items.is_empty()
                    || self.queue_requests.iter().any(|r| {
                        matches!(r.operation, rode_agent_core::queue::Action::Push { .. })
                    }))
        }) && !self.queue_requests.iter().any(|r| {
            matches!(
                r.operation,
                rode_agent_core::queue::Action::Pause { paused: true }
            )
        }) && let Err(error) =
            self.queue_action(rode_agent_core::queue::Action::Pause { paused: true })
        {
            self.error = Some(format!(
                "Cannot pause the agent queue after a tone mismatch: {error}"
            ));
        }
    }

    fn queue_request_ready(&self, request: &QueueRequest) -> bool {
        !request.needs_confirmed_style()
            || self.response_style_status(self.requested_style).is_none()
            // Persist already-accepted prompts only after Pause is acknowledged.
            // This cannot start model work, and avoids losing their payloads or
            // blocking clean exit while a mismatched persistent view is held.
            || (matches!(request.operation, rode_agent_core::queue::Action::Push { .. })
                && self.state.as_ref().is_some_and(|s| s.queue.paused))
    }

    /// Report a pending or rejected tone without rewriting the user's preference.
    pub fn response_style_status(
        &self,
        selected: super::Personality,
    ) -> Option<super::response_style::Status> {
        if self.closed {
            return None;
        }
        let Some(state) = &self.state else {
            return Some(super::response_style::Status::Pending(selected));
        };
        if selected != self.requested_style {
            // A menu edit can render before its deferred Configure is queued.
            // Do not flash a rejection for that unsent, brand-new selection.
            return Some(super::response_style::Status::Pending(selected));
        }
        if self.queue_requests.iter().any(|r| {
            matches!(
                r.operation,
                rode_agent_core::queue::Action::Configure { .. }
                    | rode_agent_core::queue::Action::Recover { .. }
            )
        }) {
            return Some(super::response_style::Status::Pending(selected));
        }
        (state.chat.config.personality != selected).then_some(
            super::response_style::Status::Mismatch {
                selected,
                applied: state.chat.config.personality,
            },
        )
    }

    fn require_response_style(&self, selected: super::Personality) -> Result<()> {
        if let Some(status) = self.response_style_status(selected) {
            anyhow::bail!("{}", status.message());
        }
        Ok(())
    }

    /// Apply settings through the host's correlated queue acknowledgements.
    pub fn configure(&mut self, config: &Config) -> Result<()> {
        self.queue_action(rode_agent_core::queue::Action::Configure {
            config: Box::new(config.clone()),
        })
    }
    /// Queue controls reserve room for automatic Stop/failure pause operations.
    pub fn queue_capacity(&self) -> bool {
        !self.closed && self.queue_requests.len() < 32
    }
    /// Whether the latest queue state is still awaiting host acknowledgement.
    pub fn queue_pending(&self) -> bool {
        !self.queue_requests.is_empty()
    }
    /// Last acknowledged queue, including the final pause after a backend exits.
    /// Mutations still require a live controlling connection.
    pub fn queue_view(&self) -> Option<&rode_agent_core::queue::View> {
        self.state.as_ref().map(|s| &s.queue)
    }
    /// Whether this exact process/host/interpreter can accept a follow-up.
    pub fn matches(&self, launch: &Launch) -> bool {
        !self.closed
            && self.launch.config.same_process(&launch.config)
            && self.launch.python == launch.python
            && service::fingerprint(&self.launch.plan) == service::fingerprint(&launch.plan)
    }
    /// Last acknowledged persistence flag; pending requests do not paint as enabled.
    pub fn persistent(&self) -> bool {
        self.persistence().enabled()
    }
    /// Last acknowledged lifetime mode, or the captured startup choice.
    pub fn persistence(&self) -> Persistence {
        self.state
            .as_ref()
            .map(|s| s.info.persistent)
            .unwrap_or(self.desired)
    }
    /// Change lifetime in place, waiting for an authoritative acknowledgement.
    pub fn set_persistent(&mut self, persistent: bool) -> Result<()> {
        self.set_persistence(persistent.into())
    }
    /// Change the lifetime mode after the host acknowledges the requested policy.
    pub fn set_persistence(&mut self, persistent: Persistence) -> Result<()> {
        self.send(Command::Persistence { persistent })?;
        self.persistence_pending = Some(persistent);
        Ok(())
    }
    /// Preparation/lifetime changes must finish before a clean editor exit.
    pub fn work_pending(&self) -> bool {
        self.preparing.pending.load(Ordering::Acquire)
            || (!self.closed && self.state.is_none())
            || self.persistence_pending.is_some()
            || (!self.closed && !self.queue_requests.is_empty())
            || (self.ending && !self.closed)
    }
    /// Request explicit termination, including an in-flight initial preparation.
    pub fn end(&mut self) {
        self.preparing.cancelled.store(true, Ordering::Release);
        self.ending = true;
        if self.bridge.is_some()
            && let Err(error) = self.send(Command::End)
        {
            self.error = Some(error.to_string());
        }
    }
    /// Cancel optional startup work on a nonpersistent clean exit.
    pub fn cancel_startup_for_exit(&self) {
        if !self.persistent() {
            self.preparing.cancelled.store(true, Ordering::Release);
        }
    }
    /// Whether the controlling connection has ended.
    pub fn closed(&self) -> bool {
        self.closed
    }
    /// Stable native identity for background management and test assertions.
    pub fn id(&self) -> &str {
        &self.id
    }
    /// Current backend settings restored into the UI on reattachment.
    pub fn config(&self) -> Option<&Config> {
        self.state.as_ref().map(|s| &s.chat.config)
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        if !self.persistent() || self.ending {
            self.preparing.cancelled.store(true, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests;
