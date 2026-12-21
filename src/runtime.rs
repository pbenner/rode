//! Disposable desktop attachments to native host-owned computation.
use crate::{process, sandbox, sessions, ssh};
use anyhow::{Result, ensure};
use rode_runtime_core::service::{self, Command, Envelope, Info, Spec, State, Update};
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

/// Execute a read-only discovery or explicit mutation outside the process sandbox.
pub fn request(
    plan: &sandbox::Plan,
    remote: Option<&ssh::Remote>,
    request: rode_session::Request,
) -> Result<sessions::Reply> {
    let operation = sessions::Operation::Runtimes {
        mise: plan.environment.mise,
        request: Box::new(request),
    };
    sessions::on_host(plan, remote, operation)
}
/// End a discovered runtime and wait for its owned processes to be reaped.
pub fn end(plan: &sandbox::Plan, remote: Option<&ssh::Remote>, info: &Info) -> Result<()> {
    end_on_host(plan, remote, &Identity::from(info))
}
fn end_on_host(
    plan: &sandbox::Plan,
    remote: Option<&ssh::Remote>,
    identity: &Identity,
) -> Result<()> {
    if let Err(error) = request(
        plan,
        remote,
        rode_session::Request::EndRuntime {
            id: identity.id.clone(),
            policy: identity.policy.clone(),
        },
    ) {
        // A completed nonpersistent runtime can disappear when its final view
        // detaches. Confirm authoritative absence before treating End as done.
        if let Ok(reply) = request(plan, remote, rode_session::Request::Runtimes)
            && let rode_session::Response::Runtimes(infos) = reply.response
            && infos.iter().all(|i| i.id != identity.id)
        {
            return Ok(());
        }
        return Err(error);
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let reply = request(plan, remote, rode_session::Request::Runtimes)?;
        if let rode_session::Response::Runtimes(infos) = reply.response
            && infos.iter().all(|i| i.id != identity.id)
        {
            return Ok(());
        }
        ensure!(
            std::time::Instant::now() < until,
            "Runtime shutdown is still pending on the host; inspect Sessions before releasing its allocation"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
#[derive(Clone)]
struct Identity {
    id: String,
    policy: String,
}
impl From<&Info> for Identity {
    fn from(info: &Info) -> Self {
        Self {
            id: info.id.clone(),
            policy: info.policy.clone(),
        }
    }
}
type Prepared = Result<(sessions::Reply, Info), String>;
enum Lifecycle {
    Preparing {
        result: mpsc::Receiver<Prepared>,
        owns_creation: bool,
    },
    Connecting(process::Session),
    Attached(process::Session),
    Offline,
    Ending(mpsc::Receiver<Result<(), String>>),
    Ended,
}
impl Lifecycle {
    fn bridge(&self) -> Option<&process::Session> {
        match self {
            Self::Connecting(bridge) | Self::Attached(bridge) => Some(bridge),
            _ => None,
        }
    }
}
/// One exclusive, bounded attachment. Dropping it preserves only persistent work.
pub struct Client {
    incoming: rode_runtime_core::json_stream::Incoming,
    cleanup: Arc<AtomicBool>,
    identity: Identity,
    lifecycle: Lifecycle,
    plan: sandbox::Plan,
    remote: Option<ssh::Remote>,
    wake: Arc<dyn Fn() + Send + Sync>,
    queued: VecDeque<Envelope>,
    queued_bytes: usize,
    inflight: VecDeque<String>,
    /// Latest acknowledged host identity, configuration and queue state.
    pub state: Option<State>,
    /// Latest host identity, even before initial replay completes.
    pub info: Option<Info>,
    /// Current attachment/preparation failure; does not imply the host job ended.
    pub error: Option<String>,
    /// Keep bounded bridge diagnostics until exit without treating warnings as failures.
    diagnostics: String,
    initial_persistence: bool,
    persistence_change: Option<bool>,
}
impl Client {
    /// Create one host controller asynchronously after an explicit Run/Start.
    pub fn start(
        plan: sandbox::Plan,
        remote: Option<ssh::Remote>,
        mut spec: Spec,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        let persistent = spec.persistent;
        spec.name = spec
            .name
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        spec.policy = sessions::fingerprint(&plan);
        spec.root = plan.root.clone();
        spec.prefix = plan.execution_prefix(&spec.python)?;
        spec.mode = plan.label().into();
        let identity = Identity {
            id: spec.id.clone(),
            policy: spec.policy.clone(),
        };
        let (tx, rx) = mpsc::channel();
        let host = plan.clone();
        let peer = remote.clone();
        let repaint = wake.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<_> {
                let reply = request(
                    &host,
                    peer.as_ref(),
                    rode_session::Request::CreateRuntime {
                        spec: Box::new(spec),
                    },
                )?;
                let rode_session::Response::Runtime(info) = &reply.response else {
                    anyhow::bail!("Unexpected runtime creation reply")
                };
                let info = info.as_ref().clone();
                Ok((reply, info))
            })();
            if let Err(mpsc::SendError(Ok((_, info)))) =
                tx.send(result.map_err(|e| format!("{e:#}")))
                && !persistent
            {
                let _ = end(&host, peer.as_ref(), &info);
            }
            repaint();
        });
        Ok(Self::new(
            plan,
            remote,
            identity,
            persistent,
            Lifecycle::Preparing {
                result: rx,
                owns_creation: true,
            },
            None,
            wake,
        ))
    }
    /// Reattach without starting a process or rerunning cells/programs.
    pub fn attach(
        plan: sandbox::Plan,
        remote: Option<ssh::Remote>,
        info: Info,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        ensure!(
            info.policy == sessions::fingerprint(&plan) && info.root == plan.root,
            "Open the runtime's original project and sandbox policy before attaching"
        );
        let persistent = info.persistent;
        let identity = Identity::from(&info);
        let cached = info.clone();
        let (tx, rx) = mpsc::channel();
        let host = plan.clone();
        let peer = remote.clone();
        let repaint = wake.clone();
        std::thread::spawn(move || {
            let result = request(&host, peer.as_ref(), rode_session::Request::Runtimes)
                .map(|reply| (reply, info))
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
            repaint();
        });
        Ok(Self::new(
            plan,
            remote,
            identity,
            persistent,
            Lifecycle::Preparing {
                result: rx,
                owns_creation: false,
            },
            Some(cached),
            wake,
        ))
    }
    fn new(
        plan: sandbox::Plan,
        remote: Option<ssh::Remote>,
        identity: Identity,
        persistent: bool,
        lifecycle: Lifecycle,
        info: Option<Info>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            incoming: Default::default(),
            cleanup: Arc::new(AtomicBool::new(false)),
            identity,
            lifecycle,
            plan,
            remote,
            wake,
            queued: VecDeque::new(),
            queued_bytes: 0,
            inflight: VecDeque::new(),
            state: None,
            info,
            error: None,
            diagnostics: String::new(),
            initial_persistence: persistent,
            persistence_change: None,
        }
    }
    fn connect(&mut self, reply: sessions::Reply, info: Info) -> Result<()> {
        ensure!(
            info.policy == sessions::fingerprint(&self.plan) && info.root == self.plan.root,
            "Runtime policy changed; reconnect with its original policy"
        );
        let mut argv = vec![reply.executable];
        argv.extend(reply.prefix);
        argv.extend([
            "attach-runtime".into(),
            info.id.clone(),
            info.policy.clone(),
        ]);
        let mut plan = sandbox::Plan::default();
        plan.root = self.plan.root.clone();
        let bridge = process::Session::start(
            process::Launch {
                argv,
                plan,
                remote: self.remote.clone(),
                python: "off".into(),
                python_program: false,
                native_debug: false,
                line_limit: service::ATTACHMENT_LINE_LIMIT,
            },
            self.wake.clone(),
        )?;
        self.lifecycle = Lifecycle::Connecting(bridge);
        self.incoming = Default::default();
        self.diagnostics.clear();
        self.info = Some(info);
        Ok(())
    }
    /// Queue a high-level operation. Source payloads are bounded before any side effect.
    pub fn send(&mut self, command: Command) -> Result<()> {
        ensure!(
            !matches!(self.lifecycle, Lifecycle::Ending(_) | Lifecycle::Ended),
            "Runtime shutdown is pending"
        );
        ensure!(
            !self.offline() && self.error.is_none(),
            "Runtime attachment is offline; reattach before sending more work"
        );
        let command = Envelope {
            id: rode_session::new_id()?,
            command,
        };
        let bytes = serde_json::to_vec(&command)?.len();
        ensure!(
            self.queued.len() < 64 && self.queued_bytes + bytes < 12 * 1024 * 1024,
            "Runtime command queue is full; wait for acknowledgement"
        );
        self.queued_bytes += bytes;
        self.queued.push_back(command);
        Ok(())
    }
    /// Drain state and replay, then retry bounded queued writes.
    pub fn poll(&mut self) -> Vec<Update> {
        let mut updates = vec![];
        match &self.lifecycle {
            Lifecycle::Ending(result) => match result.try_recv() {
                Ok(Ok(())) => self.lifecycle = Lifecycle::Ended,
                Ok(Err(error)) => {
                    self.lifecycle = Lifecycle::Offline;
                    self.error = Some(error);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.lifecycle = Lifecycle::Offline;
                    self.error = Some("Runtime shutdown worker disconnected; inspect Sessions before releasing its allocation".into());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            },
            Lifecycle::Preparing { result, .. } => match result.try_recv() {
                Ok(result) => {
                    if let Err(error) = result.and_then(|(reply, info)| {
                        self.connect(reply, info).map_err(|e| format!("{e:#}"))
                    }) {
                        self.lifecycle = Lifecycle::Offline;
                        self.error = Some(error);
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.lifecycle = Lifecycle::Offline;
                    self.error = Some(
                        "Runtime startup worker disconnected; inspect Sessions before retrying"
                            .into(),
                    );
                }
                Err(mpsc::TryRecvError::Empty) => {}
            },
            _ => {}
        }
        let mut connected = self.connected();
        let mut failed = false;
        if let Some(bridge) = self.lifecycle.bridge() {
            for _ in 0..64 {
                let Some(event) = bridge.poll() else { break };
                match event {
                    process::Event::Message(value) => {
                        match self.incoming.message::<Update>(value) {
                            Ok(None) => {}
                            Ok(Some(Update::State(state))) => {
                                if let Err(error) = self
                                    .incoming
                                    .output_limit(state.output_budget, state.output_retained_bytes)
                                {
                                    failed = true;
                                    self.error = Some(error.to_string());
                                    continue;
                                }
                                connected = true;
                                self.info = Some(state.info.clone());
                                self.inflight
                                    .retain(|id| !state.acknowledgements.contains(id));
                                if self.persistence_change == Some(state.info.persistent) {
                                    self.persistence_change = None;
                                }
                                // Notebook retention/execution warnings are delivered in State
                                // while the kernel remains alive; they are not transport failures.
                                if !state.error.is_empty()
                                    && (state.info.kind != service::Kind::Notebook
                                        || !state.info.alive)
                                {
                                    self.error = Some(state.error.clone());
                                }
                                self.state = Some(*state.clone());
                                updates.push(Update::State(state));
                            }
                            Ok(Some(Update::Error(error))) => {
                                failed = true;
                                self.error = Some(error);
                            }
                            Ok(Some(update)) => updates.push(update),
                            Err(error) => {
                                failed = true;
                                self.error = Some(error.to_string());
                            }
                        }
                    }
                    process::Event::Error(error) => {
                        failed = true;
                        self.error = Some(error);
                    }
                    process::Event::Exited(code) => {
                        failed = true;
                        connected = false;
                        if self.error.is_none()
                            && !matches!(self.lifecycle, Lifecycle::Ending(_) | Lifecycle::Ended)
                        {
                            let mut message = format!(
                                "Runtime view disconnected ({code:?}); persistent work may still be running. Reattach from Terminals & runtimes."
                            );
                            if !self.diagnostics.trim().is_empty() {
                                message.push('\n');
                                message.push_str(self.diagnostics.trim());
                            }
                            self.error = Some(message);
                        }
                    }
                    process::Event::Stderr(error) => {
                        rode_agent_core::io::append_diagnostic(&mut self.diagnostics, &error);
                    }
                    process::Event::Started => {}
                }
            }
            if connected && !failed {
                for _ in 0..32 {
                    let Some(command) = self.queued.front() else {
                        break;
                    };
                    match bridge
                        .writer()
                        .try_send(&serde_json::to_value(command).unwrap())
                    {
                        Ok(true) => {
                            self.queued_bytes -= serde_json::to_vec(command).unwrap().len();
                            let sent = self.queued.pop_front().unwrap();
                            self.inflight.push_back(sent.id);
                        }
                        Ok(false) => break,
                        Err(error) => {
                            failed = true;
                            self.error = Some(error.to_string());
                            break;
                        }
                    }
                }
            }
        }
        if failed {
            self.lifecycle = Lifecycle::Offline;
        } else if connected && matches!(self.lifecycle, Lifecycle::Connecting(_)) {
            let Lifecycle::Connecting(bridge) =
                std::mem::replace(&mut self.lifecycle, Lifecycle::Offline)
            else {
                unreachable!()
            };
            self.lifecycle = Lifecycle::Attached(bridge);
        }
        updates
    }
    /// Acknowledged persistence; enabling it must complete before detachment.
    pub fn persistent(&self) -> bool {
        self.state
            .as_ref()
            .map_or(self.initial_persistence, |s| s.info.persistent)
    }
    /// Whether a requested persistence change is waiting for host acknowledgement.
    pub fn persistence_pending(&self) -> bool {
        self.persistence_change.is_some()
    }
    /// Whether this attachment failed and needs an explicit reattachment.
    pub fn offline(&self) -> bool {
        matches!(self.lifecycle, Lifecycle::Offline)
    }
    /// Whether startup or queued state mutations require acknowledgement.
    pub fn pending(&self) -> bool {
        match self.lifecycle {
            Lifecycle::Preparing { .. } | Lifecycle::Connecting(_) | Lifecycle::Ending(_) => true,
            Lifecycle::Attached(_) => {
                self.persistence_change.is_some()
                    || !self.queued.is_empty()
                    || !self.inflight.is_empty()
            }
            Lifecycle::Offline | Lifecycle::Ended => false,
        }
    }
    /// Whether authoritative state has arrived from the controlling lease.
    pub fn connected(&self) -> bool {
        matches!(self.lifecycle, Lifecycle::Attached(_))
    }
    /// Change last-view lifetime without restarting computation.
    pub fn set_persistent(&mut self, persistent: bool) -> Result<()> {
        ensure!(
            self.connected() && self.persistence_change.is_none(),
            "Wait for the runtime connection/persistence acknowledgement"
        );
        self.send(Command::Persistence { persistent })?;
        self.persistence_change = Some(persistent);
        Ok(())
    }
    /// Refresh only a failed shutdown's authenticated transport, retaining its original
    /// project, policy and runtime identity. Other destinations are never substitutes.
    pub(crate) fn recover_shutdown(&mut self, remote: &ssh::Remote) -> bool {
        if !self.offline() {
            return false;
        }
        let Some(previous) = &self.remote else {
            return false;
        };
        if previous.socket == remote.socket
            || ssh::ConnectionId::for_profile(&previous.profile)
                != ssh::ConnectionId::for_profile(&remote.profile)
        {
            return false;
        }
        self.remote = Some(remote.clone());
        true
    }
    /// Explicit end always stops the host computation; ordinary Drop only detaches.
    pub fn end(&mut self) {
        if matches!(self.lifecycle, Lifecycle::Ending(_) | Lifecycle::Ended) {
            return;
        }
        let previous = std::mem::replace(&mut self.lifecycle, Lifecycle::Ended);
        let preparation = match previous {
            Lifecycle::Preparing { result, .. } => Some(result),
            _ => None, // Disposing a bridge releases its lease before shutdown.
        };
        let plan = self.plan.clone();
        let remote = self.remote.clone();
        let identity = self.identity.clone();
        let wake = self.wake.clone();
        let cleanup = self.cleanup.clone();
        cleanup.store(true, Ordering::Release);
        let (tx, rx) = mpsc::channel();
        self.lifecycle = Lifecycle::Ending(rx);
        self.queued.clear();
        self.queued_bytes = 0;
        self.inflight.clear();
        std::thread::spawn(move || {
            // Own the creation reply even if it has already been published but
            // never polled. End must follow creation, not race ahead of it.
            if let Some(preparation) = preparation {
                let _ = preparation.recv();
            }
            let result = end_on_host(&plan, remote.as_ref(), &identity);
            let _ = tx.send(result.map_err(|e| format!("{e:#}")));
            cleanup.store(false, Ordering::Release);
            wake();
        });
    }
    /// Shared acknowledged host-cleanup flag.
    pub fn cleanup(&self) -> Arc<AtomicBool> {
        self.cleanup.clone()
    }
    /// Whether explicit termination is pending on the host.
    pub fn is_stopping(&self) -> bool {
        matches!(self.lifecycle, Lifecycle::Ending(_))
    }
    /// Whether explicit termination succeeded and the host record is gone.
    pub fn ended(&self) -> bool {
        matches!(self.lifecycle, Lifecycle::Ended)
    }
    /// Clone an input handle for bounded debugger terminal operations.
    pub fn writer(&self) -> Option<process::Writer> {
        self.lifecycle.bridge().map(process::Session::writer)
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        // A creation reply can already be queued after its worker exited. Keep
        // an owner for cleanup rather than relying on a cancellation flag.
        if !self.persistent()
            && matches!(
                self.lifecycle,
                Lifecycle::Preparing {
                    owns_creation: true,
                    ..
                }
            )
        {
            self.end();
        }
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[test]
    fn bridge_warnings_are_nonfatal_during_startup_and_after_attachment() {
        for attached in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let plan = sandbox::Plan {
                root: root.path().to_string_lossy().into(),
                ..Default::default()
            };
            let script = concat!(
                "printf 'startup warning\\n' >&2; ",
                "read -r command; ",
                "printf 'widget command rejected\\n' >&2; ",
                "exit 1",
            );
            let bridge = process::Session::start(
                process::Launch {
                    argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
                    plan: plan.clone(),
                    remote: None,
                    python: "off".into(),
                    python_program: false,
                    native_debug: false,
                    line_limit: service::ATTACHMENT_LINE_LIMIT,
                },
                Arc::new(|| {}),
            )
            .unwrap();
            let lifecycle = if attached {
                Lifecycle::Attached(bridge)
            } else {
                Lifecycle::Connecting(bridge)
            };
            let mut client = Client::new(
                plan,
                None,
                Identity {
                    id: "diagnostic-fixture".into(),
                    policy: "fixture-policy".into(),
                },
                true,
                lifecycle,
                None,
                Arc::new(|| {}),
            );
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !client.diagnostics.contains("startup warning") {
                client.poll();
                assert_eq!(client.connected(), attached, "{:?}", client.error);
                assert!(std::time::Instant::now() < until, "Missing bridge warning");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(
                client.error.is_none(),
                "Warnings must not disable live controls"
            );
            if !attached {
                continue;
            }
            client
                .send(Command::Widget {
                    comm_id: "slider".into(),
                    data: serde_json::json!({"method":"update", "state":{"value":1}}),
                })
                .unwrap();
            while !client.offline() {
                client.poll();
                assert!(std::time::Instant::now() < until, "Bridge did not exit");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let error = client.error.as_ref().unwrap();
            assert!(
                error.contains("Runtime view disconnected (Some(1))"),
                "{error}"
            );
            assert!(
                error.contains("startup warning\nwidget command rejected"),
                "{error}"
            );
        }
    }

    #[test]
    fn shutdown_recovery_reuses_only_the_same_destination_and_keeps_captured_authority() {
        let previous = ssh::Remote::new(ssh::Profile {
            host: "original-host".into(),
            user: "user".into(),
            root: "/project".into(),
            ..Default::default()
        })
        .unwrap();
        let plan = sandbox::Plan {
            root: "/captured/root".into(),
            prefix: vec!["original-sandbox".into()],
            ..Default::default()
        };
        let mut client = Client::new(
            plan.clone(),
            Some(previous.clone()),
            Identity {
                id: "original-id".into(),
                policy: "original-policy".into(),
            },
            true,
            Lifecycle::Offline,
            None,
            Arc::new(|| {}),
        );
        assert!(!client.recover_shutdown(&previous));
        for field in ["host", "user", "port", "root", "identity", "config", "jump"] {
            let mut successor = previous.clone();
            successor.socket = "/new/socket".into();
            let profile = &mut successor.profile;
            match field {
                "host" => profile.host = "other-host".into(),
                "user" => profile.user = "other-user".into(),
                "port" => profile.port = "2222".into(),
                "root" => profile.root = "/other/project".into(),
                "identity" => profile.identity = "/other/key".into(),
                "config" => profile.config = "/other/config".into(),
                "jump" => profile.jump = "other-jump".into(),
                _ => unreachable!(),
            }
            assert!(
                !client.recover_shutdown(&successor),
                "Recovery replaced {field}"
            );
            assert_eq!(client.remote.as_ref().unwrap().socket, previous.socket);
        }
        let mut successor = previous.clone();
        successor.socket = "/new/socket".into();
        successor.profile.backend = ssh::Backend::OpenSsh;
        assert!(client.recover_shutdown(&successor));
        assert_eq!(client.remote.as_ref().unwrap().socket, successor.socket);
        assert_eq!(client.plan.root, plan.root);
        assert_eq!(client.plan.prefix, plan.prefix);
        assert_eq!(client.identity.id, "original-id");
        assert_eq!(client.identity.policy, "original-policy");
        client.lifecycle = Lifecycle::Ended;
        assert!(!client.recover_shutdown(&previous));
    }
}
