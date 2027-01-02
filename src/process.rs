//! Core bounded JSON-line process transport shared by agents and notebook kernels.
//! Launches always retain the project host, sandbox and scoped process cleanup.
//!
//! # Design decisions
//!
//! A shared stdio transport gives agents, kernels and coordinators the same
//! bounds and cleanup behavior without requiring a service port or a runtime
//! embedded in the GUI. JSON lines are easy to implement on both hosts; binary
//! payloads use explicit encoding, accepting some overhead for a simple bounded
//! protocol. The protocol client above this layer decides message meaning.
//!
//! Input and event queues are bounded so a slow or verbose child cannot grow
//! memory without limit or block the UI in a pipe write. Backpressure is visible
//! to callers; retrying clients retain their unsent buffers. Separate sessions
//! detach background tools from the launcher's controlling terminal and provide
//! process groups for scoped stop/drop, preserving the SSH authentication master
//! and independent terminal shells. Coordinators handle their own child lifetimes.
//!
//! [`ProcessGroup`] shares cancellation and signal ownership with host agents and
//! runtimes. Executable aliases remain in this adapter, published before spawn,
//! so native file tools retain the desktop launcher's executable protections.
use crate::{files, project, sandbox, ssh};
use anyhow::{Context, Result, bail, ensure};
use rode_runtime_core::process::ProcessGroup;
use serde_json::Value;
use std::{
    io::{BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, OnceLock,
        atomic::Ordering,
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

/// Give noninteractive workers an owned group without inheriting the launcher's
/// controlling terminal. A new process group alone still permits `/dev/tty`
/// access across the sandbox boundary. Interactive PTYs establish their own
/// session through portable-pty instead of calling this helper.
pub(crate) use rode_host_core::command::new_session;

/// Launch description for one supervised project-host JSON-line subprocess. Argument vectors
/// are literal; executable validation does not grant sandbox access.
#[derive(Clone)]
pub struct Launch {
    /// Executable and literal arguments, or Python source when `python_program` is set.
    pub argv: Vec<String>,
    /// Prepared project root and actual sandbox command prefix.
    pub plan: sandbox::Plan,
    /// Authenticated SSH transport, or `None` for local execution.
    pub remote: Option<ssh::Remote>,
    /// Selected project-host Python executable for Python programs.
    pub python: String,
    /// Whether to execute `argv[0]` as Python source rather than an executable.
    pub python_program: bool,
    /// Maximum inbound protocol line size in bytes.
    pub line_limit: usize,
    /// Whether the process is the native debugger coordinator rather than an ordinary agent.
    pub native_debug: bool,
}
impl Launch {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.argv.is_empty() && !self.argv[0].is_empty() && self.argv.len() <= 64,
            "Choose an installed process executable."
        );
        ensure!(
            self.argv
                .iter()
                .all(|a| a.len() <= 64 * 1024 && !a.contains('\0'))
                && self.argv.iter().map(String::len).sum::<usize>() <= 128 * 1024,
            "Invalid process arguments."
        );
        ensure!(
            (8192..=rode_agent_core::OUTPUT_LINE_LIMIT).contains(&self.line_limit),
            "Invalid process line limit."
        );
        Ok(())
    }
}
type RemoteLaunch = rode_host_core::supervisor::Spec;

pub use rode_agent_core::Event;

/// Immutable executable aliases in the sandbox and on its host, published by
/// the launch worker before spawn. Both must stay protected from native edits.
pub(crate) type ExecutablePaths = OnceLock<[PathBuf; 2]>;
/// Owned subprocess transport. Workers handle I/O and wake the UI; dropping requests scoped
/// termination without killing the SSH master or project terminals.
pub struct Session {
    input: SyncSender<Vec<u8>>,
    line_limit: usize,
    events: rode_agent_core::io::EventReceiver,
    control: Arc<ProcessGroup>,
    executable: Arc<ExecutablePaths>,
}
/// Cloneable handle to the bounded, nonblocking process-input queue.
#[derive(Clone)]
pub struct Writer {
    input: SyncSender<Vec<u8>>,
    limit: usize,
}
/// Serialize one UTF-8 JSON message plus newline, rejecting payloads at the 16 MiB process-input bound.
pub(crate) fn encode_request(message: &Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(message)?;
    ensure!(
        bytes.len() < 16 * 1024 * 1024,
        "Process request exceeds 16 MiB."
    );
    bytes.push(b'\n');
    Ok(bytes)
}
impl Writer {
    /// Further restrict outgoing input independently of the incoming reply budget.
    pub(crate) fn with_limit(mut self, limit: usize) -> Self {
        self.limit = self.limit.min(limit);
        self
    }
    /// Queue JSON without blocking; `false` means backpressure and the caller must retry.
    pub fn try_send(&self, message: &Value) -> Result<bool> {
        self.try_send_buffer(&mut encode_request(message)?)
    }
    /// Retain the already encoded buffer when the bounded pipe is full.
    pub(crate) fn try_send_buffer(&self, bytes: &mut Vec<u8>) -> Result<bool> {
        ensure!(
            bytes.len() <= self.limit.min(16 * 1024 * 1024),
            "Process request exceeds its line limit."
        );
        match self.input.try_send(std::mem::take(bytes)) {
            Ok(()) => Ok(true),
            Err(mpsc::TrySendError::Full(buffer)) => {
                *bytes = buffer;
                Ok(false)
            }
            Err(mpsc::TrySendError::Disconnected(_)) => bail!("Process input disconnected."),
        }
    }
    /// Queue JSON, returning an error if the bounded queue is full or disconnected.
    pub fn send(&self, message: &Value) -> Result<()> {
        ensure!(
            self.try_send(message)?,
            "Process input is full; retry when it drains."
        );
        Ok(())
    }
}
impl Session {
    /// Observe the local executable selected by the launch worker. The identity
    /// is published before spawn and stays unset for remote/coordinator launches.
    /// Callers must fail closed while preparation has not resolved the program.
    pub(crate) fn executable(&self) -> Arc<ExecutablePaths> {
        self.executable.clone()
    }
    /// Transfer ownership to a headless notebook/debugger controller.
    pub fn into_runtime(self) -> rode_runtime_core::process::Session {
        rode_runtime_core::process::Session::new(self)
    }
    /// Clone an input-only handle without transferring process ownership.
    pub fn writer(&self) -> Writer {
        Writer {
            input: self.input.clone(),
            limit: self.line_limit,
        }
    }
    /// Validate and supervise a process off-thread. Returns before launch completes; observe
    /// [`Event`] for failures. `wake` runs on worker threads and must not directly mutate GUI
    /// state.
    pub fn start(launch: Launch, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        Self::start_inner(launch, None, None, wake)
    }
    /// Retain filesystem lifetime ownership until supervision has reaped the child.
    /// Requesting stop alone must not release an encrypted mount under open watches.
    pub(crate) fn start_guarded(
        launch: Launch,
        guard: impl Send + 'static,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        Self::start_inner(launch, None, Some(Box::new(guard)), wake)
    }
    /// Renew an attachment from the owning desktop process, independently of UI
    /// repainting. The payload passes through SSH supervisors to the attachment
    /// itself, so an orphaned intermediate process cannot keep its lease alive.
    pub(crate) fn start_with_heartbeat(
        launch: Launch,
        heartbeat: Value,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        let heartbeat = encode_request(&heartbeat)?;
        ensure!(
            heartbeat.len() <= launch.line_limit,
            "Heartbeat exceeds its line limit"
        );
        Self::start_inner(launch, Some(heartbeat), None, wake)
    }
    fn start_inner(
        launch: Launch,
        heartbeat: Option<Vec<u8>>,
        guard: Option<Box<dyn Send>>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        launch.validate()?;
        ensure!(
            !launch.plan.root.is_empty(),
            "The process working folder is empty."
        );
        ensure!(
            !launch.plan.active || !launch.plan.prefix.is_empty(),
            "Active sandbox has no launch plan; reopen the project."
        );
        let line_limit = launch.line_limit;
        let (input, input_rx) = mpsc::sync_channel::<Vec<u8>>(32);
        let (output, events) = rode_agent_core::io::event_channel();
        let control = Arc::new(ProcessGroup::default());
        let run_control = control.clone();
        let executable = Arc::new(ExecutablePaths::default());
        let run_executable = executable.clone();
        std::thread::spawn(move || {
            let result = run_session(
                launch,
                input_rx,
                output.clone(),
                run_control.clone(),
                run_executable,
                heartbeat,
                wake.clone(),
            );
            if let Err(error) = result {
                emit(&output, &wake, Event::Error(format!("{error:#}")));
            }
            drop(guard);
            run_control.finish();
            wake();
        });
        Ok(Self {
            line_limit,
            input,
            events,
            control,
            executable,
        })
    }
    /// Queue one protocol message through the shared writer.
    pub fn send(&self, message: &Value) -> Result<()> {
        self.writer().send(message)
    }
    /// Report completed transport supervision, distinct from a stop merely having been requested.
    pub(crate) fn is_finished(&self) -> bool {
        self.control.is_finished()
    }
    /// Take the next available event without waiting.
    pub fn poll(&self) -> Option<Event> {
        self.events.poll()
    }
    /// Request idempotent SIGTERM followed by timed SIGKILL for the owned process group.
    pub fn stop(&self) {
        self.control.stop();
    }
}
impl rode_runtime_core::process::Sink for Writer {
    fn try_send_buffer(&self, bytes: &mut Vec<u8>) -> Result<bool> {
        self.try_send_buffer(bytes)
    }
}
impl rode_runtime_core::process::Transport for Session {
    fn writer(&self) -> rode_runtime_core::process::Writer {
        rode_runtime_core::process::Writer::new(self.writer())
    }
    fn poll(&self) -> Option<rode_runtime_core::process::Event> {
        use rode_runtime_core::process::Event as Runtime;
        self.poll().map(|event| match event {
            Event::Started => Runtime::Started,
            Event::Message(v) => Runtime::Message(v),
            Event::Stderr(v) => Runtime::Stderr(v),
            Event::Error(v) => Runtime::Error(v),
            Event::Exited(v) => Runtime::Exited(v),
        })
    }
    fn stop(&self) {
        self.stop();
    }
    fn is_finished(&self) -> bool {
        self.is_finished()
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

fn emit(
    output: &rode_agent_core::io::EventSender,
    wake: &Arc<dyn Fn() + Send + Sync>,
    event: Event,
) -> bool {
    // Repaint before sending as well: a full bounded queue needs the consumer
    // to wake before the producer can finish its next send.
    wake();
    let sent = output.send(event);
    wake();
    sent
}

fn run_session(
    launch: Launch,
    input: Receiver<Vec<u8>>,
    output: rode_agent_core::io::EventSender,
    control: Arc<ProcessGroup>,
    executable: Arc<ExecutablePaths>,
    heartbeat_payload: Option<Vec<u8>>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<()> {
    if control.cancelled().load(Ordering::Acquire) {
        return Ok(());
    }
    let mut argv = launch.argv.clone();
    let mut launch = launch;
    let refresh_home = if argv[0] == rode_host_core::agent_catalog::MARKER {
        argv.remove(0);
        ensure!(
            argv.len() >= 2,
            "Missing Codex executable for model refresh"
        );
        Some(argv.remove(0))
    } else {
        None
    };
    let claude_styles = argv[0] == rode_host_core::agent_styles::MARKER;
    if claude_styles {
        argv.remove(0);
        ensure!(!argv.is_empty(), "Missing Claude adapter executable");
    }
    if let Some(runtime) = crate::bundled::Kind::from_marker(&argv[0]) {
        let (program, prefix) = crate::bundled::prepare(
            runtime,
            &launch.plan,
            launch.remote.as_ref(),
            control.cancelled(),
        )?;
        argv[0] = program;
        launch.plan.prefix = prefix;
    }
    let mut helper_binary = None;
    let (mut command, bootstrap) = if let Some(remote) = &launch.remote {
        if let Some(home) = refresh_home {
            argv.insert(0, home);
            argv.insert(0, rode_host_core::agent_catalog::MARKER.into());
        }
        if claude_styles {
            argv.insert(0, rode_host_core::agent_styles::MARKER.into());
        }
        ensure!(
            remote.connected(),
            "SSH is offline. Reconnect before starting an process."
        );
        let mut command = Command::new(remote.client_program());
        command.args(remote.channel_args(false));
        command.arg(format!(
            "exec {} --process",
            ssh::quote(&remote.native.client(remote)?.executable)
        ));
        let mut data = serde_json::to_vec(&RemoteLaunch {
            heartbeat: true,
            native_debug: launch.native_debug,
            environment: launch.plan.environment.clone(),
            root: launch.plan.root.clone(),
            prefix: launch.plan.execution_prefix(&launch.python)?,
            argv,
            python: launch.python.clone(),
            python_program: launch.python_program,
        })?;
        ensure!(
            data.len() < 256 * 1024,
            "Process launch request exceeds 256 KiB."
        );
        data.push(b'\n');
        (command, Some(data))
    } else if launch.native_debug {
        let (command, helper) = launch.plan.coordinator_command("--debug-helper")?;
        helper_binary = helper;
        (command, None)
    } else if argv[0] == rode_host_core::directory_watch::MARKER {
        ensure!(
            argv.len() == 1 && !launch.python_program,
            "Invalid directory watcher launch"
        );
        let (command, helper) = launch
            .plan
            .coordinator_command(rode_host_core::directory_watch::FLAG)?;
        helper_binary = helper;
        (command, None)
    } else {
        let root = files::expand_home(&launch.plan.root)
            .canonicalize()
            .context("Cannot open the process working folder")?;
        let mut argv = argv;
        argv[0] = if launch.python_program {
            project::python_path(&root, &launch.python)
        } else if launch.plan.environment.mise
            && !argv[0].contains('/')
            && !argv[0].starts_with('~')
        {
            PathBuf::from(&argv[0])
        } else {
            resolve_program(&root, &argv[0])
        }
        .to_string_lossy()
        .into();
        let program = PathBuf::from(&argv[0]);
        let host = rode_host_core::command::sandbox_host_path(&program, &launch.plan.prefix);
        let _ = executable.set([program, host]);
        let prefix = launch.plan.execution_prefix(&launch.python)?;
        let mut command = if let Some(home) = refresh_home {
            let (mut command, helper) = launch
                .plan
                .coordinator_command(rode_host_core::agent_catalog::FLAG)?;
            helper_binary = helper;
            command.arg(home).args(&argv);
            command
        } else if claude_styles {
            let (mut command, helper) = launch.plan.coordinator_command_with_python(
                rode_host_core::agent_styles::FLAG,
                &launch.python,
            )?;
            helper_binary = helper;
            command.args(&argv);
            command
        } else if !prefix.is_empty() {
            let mut command = rode_host_core::command::from_argv(&prefix)?;
            command.args(&argv);
            command
        } else {
            let mut command = Command::new(&argv[0]);
            command.args(&argv[1..]);
            command
        };
        let python = project::python_path(&root, &launch.python);
        let mut environment: std::collections::BTreeMap<_, _> = std::env::vars().collect();
        environment.extend(project::environment_variables(&python.to_string_lossy()));
        launch.plan.environment.apply(&mut environment)?;
        command.current_dir(&root).envs(environment);
        (command, None)
    };
    new_session(&mut command);
    command.env("NO_COLOR", "1");
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let until = Instant::now() + Duration::from_secs(1);
    let mut child = loop {
        match command.spawn() {
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(10));
                if control.cancelled().load(Ordering::Acquire) {
                    return Ok(());
                }
            }
            result => break result,
        }
    }
    .context("Cannot start process. Check its executable and sandbox access on the project host")?;
    control.started(child.id());
    let mut stdin = child.stdin.take().context("Process stdin is missing")?;
    let heartbeat = launch.remote.is_some() || heartbeat_payload.is_some();
    std::thread::spawn(move || {
        if let Some(bootstrap) = bootstrap
            && stdin.write_all(&bootstrap).is_err()
        {
            return;
        }
        loop {
            let data = if heartbeat {
                match input.recv_timeout(rode_host_protocol::framing::HEARTBEAT_INTERVAL) {
                    Ok(data) => data,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        heartbeat_payload.clone().unwrap_or_else(|| vec![b'\n'])
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match input.recv() {
                    Ok(data) => data,
                    Err(_) => break,
                }
            };
            if stdin.write_all(&data).and_then(|_| stdin.flush()).is_err() {
                break;
            }
        }
    });
    let stdout = child.stdout.take().context("Process stdout is missing")?;
    let stderr = child.stderr.take().context("Process stderr is missing")?;
    let mut readers = vec![];
    for (reader, rpc) in [
        (Box::new(stdout) as Box<dyn std::io::Read + Send>, true),
        (Box::new(stderr) as Box<dyn std::io::Read + Send>, false),
    ] {
        let output = output.clone();
        let wake = wake.clone();
        let line_limit = launch.line_limit;
        let control = control.clone();
        readers.push(std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            let send = |event| emit(&output, &wake, event);
            let result = if rpc {
                rode_agent_core::io::read_messages(
                    &mut reader,
                    line_limit,
                    "Process stdout JSON-RPC",
                    send,
                )
            } else {
                rode_agent_core::io::read_diagnostics(&mut reader, send)
            };
            if let Err(error) = result {
                emit(&output, &wake, Event::Error(format!("{error:#}")));
                control.stop();
            }
        }));
    }
    emit(&output, &wake, Event::Started);
    let status = control.wait(&mut child)?;
    // Preserve the stream's final messages before publishing process exit.
    for reader in readers {
        let _ = reader.join();
    }
    emit(&output, &wake, Event::Exited(status.code()));
    drop(helper_binary);
    Ok(())
}

/// Resolve path-like programs relative to the captured host root, otherwise search
/// PATH and the host's local bin before leaving the bare command for spawn diagnostics.
pub(crate) use rode_host_core::command::resolve_program;

#[cfg(test)]
mod writer_tests {
    use super::*;

    #[test]
    fn a_scoped_process_releases_its_guard_only_after_transport_cleanup() {
        use std::sync::atomic::AtomicBool;
        struct Guard(Arc<AtomicBool>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let released = Arc::new(AtomicBool::new(false));
        let (wake, notified) = mpsc::channel();
        let session = Session::start_guarded(
            Launch {
                argv: vec!["/bin/cat".into()],
                plan: sandbox::Plan {
                    root: directory.path().to_string_lossy().into(),
                    ..Default::default()
                },
                remote: None,
                python: "off".into(),
                python_program: false,
                native_debug: false,
                line_limit: 8192,
            },
            Guard(released.clone()),
            Arc::new(move || {
                let _ = wake.send(());
            }),
        )
        .unwrap();
        session.send(&serde_json::json!({"ping":true})).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if matches!(session.poll(), Some(Event::Message(_))) {
                break;
            }
            notified
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
        assert!(!released.load(Ordering::Acquire));
        session.stop();
        while !session.is_finished() {
            notified
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
        assert!(released.load(Ordering::Acquire));
    }

    #[test]
    fn larger_replies_do_not_widen_an_agents_outgoing_message_limit() {
        let (input, receiver) = mpsc::sync_channel(1);
        let writer = Writer {
            input,
            limit: rode_agent_core::OUTPUT_LINE_LIMIT,
        }
        .with_limit(rode_agent_core::LINE_LIMIT);
        assert!(
            writer
                .send(&serde_json::json!({"text":"x".repeat(rode_agent_core::LINE_LIMIT)}))
                .is_err()
        );
        assert!(receiver.try_recv().is_err());
        assert!(
            writer
                .send(&serde_json::json!({"text":"small request"}))
                .is_ok()
        );
        assert!(receiver.try_recv().is_ok());
        assert_eq!(
            writer.with_limit(usize::MAX).limit,
            rode_agent_core::LINE_LIMIT
        );
    }

    #[test]
    fn full_pipe_preserves_the_encoded_request_for_retry() {
        let (input, receiver) = mpsc::sync_channel(1);
        let writer = Writer { input, limit: 8192 };
        assert!(writer.try_send(&serde_json::json!({"first":1})).unwrap());
        let mut bytes = encode_request(&serde_json::json!({"next":"λ"})).unwrap();
        let pointer = bytes.as_ptr();
        assert!(!writer.try_send_buffer(&mut bytes).unwrap());
        assert_eq!(bytes.as_ptr(), pointer);
        let _ = receiver.recv().unwrap();
        assert!(writer.try_send_buffer(&mut bytes).unwrap());
        assert!(bytes.is_empty());
        let value: Value = serde_json::from_slice(&receiver.recv().unwrap()).unwrap();
        assert_eq!(value["next"], "λ");
    }
}
