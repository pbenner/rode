//! Host-owned notebook, debugger and inference controllers with exclusive UI leases.
use super::*;
use rode_runtime_core::{
    debugger, json_size, notebook,
    service::{
        self, Cell, Command as Action, DebugAction, Envelope, Info, Kind, Spec, Start,
        State as View, Update,
    },
};
use serde_json::Value;
use std::sync::Condvar;

const FRAME_LIMIT: usize = super::framing::RUNTIME.limit();
mod notebook_output;
use notebook_output::event as notebook_event;
#[cfg(test)]
use notebook_output::update_displays as update_notebook_displays;
const TERMINAL_EVENT_LIMIT: usize = 128;
#[derive(Default)]
/// Host registry of retained computation; completed persistent state
/// can remain discoverable until an explicit End removes it.
pub(super) struct Store {
    jobs: Arc<Mutex<HashMap<String, Arc<Job>>>>,
}
/// Mutex-protected runtime view, stable-cell outputs, terminal parsers and replay
/// events, published under one revision for the exclusive controlling view.
struct Shared {
    model_endpoint: Option<crate::inference::Endpoint>,
    view: View,
    cells: BTreeMap<String, Cell>,
    output_bytes: usize,
    revision: u64,
    terminals: BTreeMap<u64, (String, vt100::Parser, bool)>,
    events: VecDeque<(u64, debugger::Event)>,
    event_sequence: u64,
    /// Last event copied into the controlling writer's bounded output batch.
    /// Later events must not be evicted while that attachment is still live.
    terminal_read_sequence: u64,
    ever_attached: bool,
    finished: bool,
}
/// Runtime worker ownership with separate stop, discard and completed flags:
/// ending computation and removing retained discoverable state are different operations.
struct Job {
    model_profile: Option<rode_runtime_core::inference::Profile>,
    dependents: Arc<std::sync::atomic::AtomicUsize>,
    shared: Mutex<Shared>,
    changed: Condvar,
    input: mpsc::SyncSender<Envelope>,
    /// Ask the worker to stop its controller, without discarding retained output by itself.
    stop: AtomicBool,
    /// Remove the registry record after cleanup, including completed persistent runtimes.
    discard: AtomicBool,
    /// The controller worker has finished; only then can final registry removal be immediate.
    completed: AtomicBool,
    created: Instant,
}
impl Store {
    /// Resolve a ready model under its original policy and retain it for one agent.
    pub fn inference(
        &self,
        id: &str,
        policy: &str,
        root: &str,
    ) -> Result<(crate::inference::Endpoint, crate::inference::Lease)> {
        let job = self.find(id, policy)?;
        let shared = job.shared.lock().unwrap();
        ensure!(
            shared.view.info.kind == Kind::Inference
                && shared.view.info.root == root
                && shared.view.info.alive
                && !shared.view.info.busy
                && !job.stop.load(Ordering::Acquire),
            "Model server is not ready; open Slurm and inspect its log"
        );
        let endpoint = shared
            .model_endpoint
            .clone()
            .context("Model server is not ready")?;
        Ok((
            endpoint,
            crate::inference::Lease::new(job.dependents.clone()),
        ))
    }
    fn reap_unattached(&self) {
        self.jobs.lock().unwrap().retain(|_, job| {
            let shared = job.shared.lock().unwrap();
            !(job.completed.load(Ordering::Acquire)
                && !shared.view.info.persistent
                && !shared.view.info.attached
                && (shared.ever_attached || job.created.elapsed() > Duration::from_secs(30)))
        });
    }
    /// Report any retained runtime record, including completed persistent inspection/output state.
    pub fn live(&self) -> bool {
        self.reap_unattached();
        !self.jobs.lock().unwrap().is_empty()
    }
    /// Return retained runtime metadata sorted by creation time without starting a controller.
    pub fn list(&self) -> Vec<Info> {
        self.reap_unattached();
        let mut infos: Vec<_> = self
            .jobs
            .lock()
            .unwrap()
            .values()
            .map(|j| j.shared.lock().unwrap().view.info.clone())
            .collect();
        infos.sort_by_key(|i| i.created);
        infos
    }
    /// Resolve a captured ID only under its original sandbox-policy fingerprint; reject absence or mismatch.
    fn find(&self, id: &str, policy: &str) -> Result<Arc<Job>> {
        ensure!(valid_id(id), "Invalid runtime ID");
        let job = self
            .jobs
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .context("Runtime is no longer available; refresh the running list")?;
        ensure!(
            job.shared.lock().unwrap().view.info.policy == policy,
            "Open this runtime's original project and sandbox policy before attaching"
        );
        Ok(job)
    }
    /// Signal termination and discard of retained state; running controller cleanup is
    /// asynchronous, while already completed records can be removed immediately.
    pub fn end(&self, id: &str, policy: &str) -> Result<()> {
        let job = self.find(id, policy)?;
        job.discard.store(true, Ordering::Release);
        job.stop.store(true, Ordering::Release);
        job.changed.notify_all();
        if job.completed.load(Ordering::Acquire) {
            self.jobs.lock().unwrap().remove(id);
        }
        Ok(())
    }
    /// Validate bounded launch metadata and reserve a registry slot before starting its worker.
    /// An existing ID with the same policy returns its current metadata; a different policy
    /// fails. The returned starting record is not proof that subprocess startup succeeded.
    pub fn create(&self, mut spec: Spec) -> Result<Info> {
        rode_host_core::private_tmp::apply(&mut spec.env)?;
        ensure!(
            spec.sources.len() <= 128
                && serde_json::to_vec(&spec.sources)?.len() <= 64 * 1024
                && spec.sources.iter().all(|(path, digest)| path.len() <= 4096
                    && digest.len() == 64
                    && digest.bytes().all(|v| v.is_ascii_hexdigit())),
            "Invalid debugger source digests"
        );
        ensure!(
            spec.python.len() <= 4096
                && !spec.python.contains('\0')
                && spec.target.as_ref().is_none_or(
                    |v| serde_json::to_vec(v).is_ok_and(|bytes| bytes.len() <= 16 * 1024)
                ),
            "Runtime interpreter/target metadata exceeds its limit"
        );
        ensure!(
            valid_id(&spec.id) && valid_name(&spec.name),
            "Invalid runtime ID/name"
        );
        ensure!(
            Path::new(&spec.root).is_absolute()
                && spec.root.len() <= 4096
                && spec.document.len() <= 4096,
            "Invalid runtime project/document path"
        );
        ensure!(
            spec.policy.len() == 64 && spec.policy.bytes().all(|v| v.is_ascii_hexdigit()),
            "Invalid runtime policy fingerprint"
        );
        spec.validate_command()?;
        ensure!(
            spec.env
                .iter()
                .all(|(k, v)| !k.is_empty() && !k.contains(['=', '\0']) && !v.contains('\0'))
                && spec
                    .env
                    .iter()
                    .map(|(k, v)| k.len() + v.len())
                    .sum::<usize>()
                    <= 128 * 1024,
            "Invalid runtime environment"
        );
        let (kind, configuration) = match &spec.start {
            Start::Inference { profile } => {
                profile.validate()?;
                (Kind::Inference, profile.model_id.clone())
            }
            Start::Notebook { name } => {
                ensure!(
                    !name.is_empty()
                        && name.len() <= 128
                        && name
                            .chars()
                            .all(|v| v.is_ascii_alphanumeric() || "._-".contains(v)),
                    "Invalid kernelspec"
                );
                (Kind::Notebook, name.clone())
            }
            Start::Debugger { settings, launch } => {
                settings.validate()?;
                ensure!(
                    settings.config == launch.config,
                    "Debugger launch/settings mismatch"
                );
                (Kind::Debugger, settings.config.backend.label().into())
            }
        };
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(job) = jobs.get(&spec.id) {
            let shared = job.shared.lock().unwrap();
            ensure!(
                shared.view.info.policy == spec.policy
                    && shared.view.info.root == spec.root
                    && shared.view.info.kind == kind
                    && shared.view.info.target == spec.target
                    && job.model_profile.as_ref()
                        == match &spec.start {
                            Start::Inference { profile } => Some(profile),
                            _ => None,
                        },
                "Runtime ID belongs to another configuration or policy"
            );
            return Ok(shared.view.info.clone());
        }
        if let Start::Inference { profile } = &spec.start {
            ensure!(
                !jobs.values().any(|job| {
                    let shared = job.shared.lock().unwrap();
                    job.model_profile
                        .as_ref()
                        .is_some_and(|p| p.model_id == profile.model_id)
                        && shared.view.info.policy == spec.policy
                        && shared.view.info.target == spec.target
                        && shared.view.info.alive
                        && !job.stop.load(Ordering::Acquire)
                }),
                "This model ID already has a server on the selected execution target; select the existing server in Agent settings"
            );
        }
        ensure!(
            jobs.len() < 32,
            "At most 32 retained runtimes; end an old runtime first"
        );
        let info = Info {
            sources: spec.sources.clone(),
            id: spec.id.clone(),
            name: spec.name.clone(),
            kind,
            root: spec.root.clone(),
            policy: spec.policy.clone(),
            mode: spec.mode.clone(),
            document: spec.document.clone(),
            target: spec.target.clone(),
            python: spec.python.clone(),
            configuration,
            alive: true,
            busy: true,
            status: "Starting…".into(),
            attached: false,
            persistent: spec.persistent,
            created: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        };
        let (input, commands) = mpsc::sync_channel(64);
        let model_profile = if let Start::Inference { profile } = &spec.start {
            Some(profile.clone())
        } else {
            None
        };
        let job = Arc::new(Job {
            model_profile: model_profile.clone(),
            dependents: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            shared: Mutex::new(Shared {
                model_endpoint: None,
                view: View {
                    inference: model_profile.map(|profile| rode_runtime_core::inference::View {
                        profile: Some(profile),
                        ..Default::default()
                    }),
                    output_budget: Default::default(),
                    output_retained_bytes: 0,
                    acknowledgement: String::new(),
                    acknowledgements: vec![],
                    info: info.clone(),
                    runs: vec![],
                    language: Value::Null,
                    python: spec.python.clone(),
                    execution: spec
                        .target
                        .as_ref()
                        .and_then(|t| t["id"].as_str())
                        .map(|id| format!("Slurm job {id}"))
                        .unwrap_or_else(|| "Project host".into()),
                    debugger: None,
                    error: String::new(),
                },
                cells: BTreeMap::new(),
                output_bytes: 0,
                revision: 0,
                terminals: BTreeMap::new(),
                events: VecDeque::new(),
                event_sequence: 0,
                terminal_read_sequence: 0,
                ever_attached: false,
                finished: false,
            }),
            changed: Condvar::new(),
            input,
            stop: AtomicBool::new(false),
            discard: AtomicBool::new(false),
            completed: AtomicBool::new(false),
            created: Instant::now(),
        });
        jobs.insert(spec.id.clone(), job.clone());
        let jobs = Arc::downgrade(&self.jobs);
        std::thread::spawn(move || {
            let id = spec.id.clone();
            run(job.clone(), commands, spec);
            job.completed.store(true, Ordering::Release);
            let shared = job.shared.lock().unwrap();
            let remove = job.discard.load(Ordering::Acquire)
                || (!shared.view.info.persistent
                    && !shared.view.info.attached
                    && shared.ever_attached);
            drop(shared);
            if remove && let Some(jobs) = jobs.upgrade() {
                jobs.lock().unwrap().remove(&id);
            }
        });
        Ok(info)
    }
    /// Serve a blocking bidirectional attachment under one exclusive controlling lease.
    /// A second controller is rejected; disconnect releases the lease and applies the
    /// record's persistence policy rather than transferring process ownership to the view.
    pub fn attach(&self, mut stream: UnixStream, id: &str, policy: &str) -> Result<()> {
        let job = self.find(id, policy)?;
        {
            let mut shared = job.shared.lock().unwrap();
            ensure!(
                !shared.view.info.attached,
                "This runtime already has a controlling RODE window; detach it there first"
            );
            shared.view.info.attached = true;
            shared.ever_attached = true;
            shared.revision += 1;
        }
        struct Lease(Arc<Job>, Arc<Mutex<HashMap<String, Arc<Job>>>>, String);
        impl Drop for Lease {
            fn drop(&mut self) {
                let mut s = self.0.shared.lock().unwrap();
                s.view.info.attached = false;
                s.revision += 1;
                let remove = self.0.completed.load(Ordering::Acquire) && !s.view.info.persistent;
                drop(s);
                if remove {
                    self.1.lock().unwrap().remove(&self.2);
                }
                self.0.changed.notify_all();
            }
        }
        let _lease = Lease(job.clone(), self.jobs.clone(), id.into());
        // Authentication deadlines bound startup, not an established view. A
        // slow reader must apply backpressure without expiring its lease and
        // stopping a nonpersistent controller. Peer shutdown releases blocked I/O.
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        let mut writer = stream.try_clone()?;
        let writing = job.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        std::thread::spawn(move || {
            let mut revision = u64::MAX;
            let mut cells = BTreeMap::new();
            let mut sequence = 0;
            let result = (|| -> Result<()> {
                loop {
                    let shared = writing.shared.lock().unwrap();
                    let mut shared = writing
                        .changed
                        .wait_timeout_while(shared, Duration::from_millis(200), |s| {
                            s.revision == revision && !stop.load(Ordering::Acquire)
                        })
                        .unwrap()
                        .0;
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    if revision == shared.revision {
                        continue;
                    }
                    let first = revision == u64::MAX;
                    revision = shared.revision;
                    let mut state = shared.view.clone();
                    state.output_retained_bytes = shared.output_bytes;
                    let updated: Vec<_> = shared
                        .cells
                        .iter()
                        .filter(|(key, cell)| {
                            cells.get(*key).and_then(service::outputs::Cursor::revision)
                                != Some(cell.revision)
                        })
                        .map(|(key, cell)| (key.clone(), cell.clone()))
                        .collect();
                    let mut events = vec![];
                    if first {
                        for (id, (title, parser, alive)) in &shared.terminals {
                            events.push(debugger::Event::Terminal {
                                id: *id,
                                title: title.clone(),
                            });
                            use base64::{Engine, engine::general_purpose::STANDARD};
                            events.push(debugger::Event::Data {
                                id: *id,
                                data: STANDARD.encode(parser.screen().contents_formatted()),
                            });
                            if !alive {
                                events.push(debugger::Event::TerminalExited { id: *id });
                            }
                        }
                    } else {
                        ensure!(
                            shared
                                .events
                                .front()
                                .is_none_or(|(n, _)| *n <= sequence + 1),
                            "Debug terminal replay overflow; reattach to recover its current screen"
                        );
                        events.extend(
                            shared
                                .events
                                .iter()
                                .filter(|(n, _)| *n > sequence)
                                .map(|(_, e)| e.clone()),
                        );
                    }
                    sequence = shared.event_sequence;
                    shared.terminal_read_sequence = sequence;
                    drop(shared);
                    let delivering = state.info.kind == Kind::Notebook
                        && state.info.alive
                        && !state.info.busy
                        && !updated.is_empty();
                    let completion = delivering.then(|| state.clone());
                    if delivering {
                        // An idle snapshot is only complete after its outputs reach
                        // the reader. Keep the initial state frame for attachment metadata,
                        // but do not enable Run/Save completion checks ahead of a large cell.
                        state.info.busy = true;
                        state.info.status = "Receiving output…".into();
                    }
                    send(&mut writer, &Update::State(Box::new(state)))?;
                    for (key, cell) in updated {
                        if let Some(update) = cells
                            .entry(key)
                            .or_insert_with(service::outputs::Cursor::default)
                            .update(&cell)
                        {
                            send(&mut writer, &update)?;
                        }
                    }
                    if let Some(completion) = completion {
                        send(&mut writer, &Update::State(Box::new(completion)))?;
                    }
                    for event in events {
                        send(&mut writer, &Update::Terminal(event))?;
                    }
                }
                Ok(())
            })();
            if let Err(error) = result {
                let _ = send(&mut writer, &Update::Error(error.to_string()));
            }
            let _ = writer.shutdown(std::net::Shutdown::Both);
        });
        while let Ok(action) = receive::<Envelope>(&mut stream) {
            if !valid_id(&action.id) {
                let _ = send(
                    &mut stream,
                    &Update::Error("Invalid runtime command ID".into()),
                );
                break;
            }
            if job.input.try_send(action).is_err() {
                let _ = send(
                    &mut stream,
                    &Update::Error(
                        "Runtime command queue is full; reattach before retrying".into(),
                    ),
                );
                break;
            }
        }
        stopped.store(true, Ordering::Release);
        job.changed.notify_all();
        let _ = stream.shutdown(std::net::Shutdown::Both);
        Ok(())
    }
}
enum Controller {
    Inference(Box<crate::inference::Client>),
    Notebook(Box<notebook::Kernel>),
    Debugger(Box<debugger::protocol::Client>),
}
fn launch(spec: &Spec) -> Result<Controller> {
    let argv: Vec<_> = spec.prefix.iter().chain(&spec.argv).cloned().collect();
    let mut command = rode_host_core::command::from_argv(&argv)?;
    command
        .current_dir(&spec.root)
        .env_clear()
        .envs(&spec.env)
        .env("NO_COLOR", "1");
    rode_host_core::private_tmp::command(&mut command)?;
    let session = rode_runtime_core::process::spawn(command)?;
    match &spec.start {
        Start::Inference { profile } => Ok(Controller::Inference(Box::new(
            crate::inference::Client::new(session, profile.clone())?,
        ))),
        Start::Notebook { name } => Ok(Controller::Notebook(Box::new(
            notebook::Kernel::from_session(
                session,
                spec.python.clone(),
                name.clone(),
                spec.target
                    .as_ref()
                    .and_then(|target| target["id"].as_str())
                    .map(|id| format!("Slurm job {id}"))
                    .unwrap_or_else(|| "Project host".into()),
                Duration::from_secs(60),
            )?,
        ))),
        Start::Debugger { launch, settings } => Ok(Controller::Debugger(Box::new(
            debugger::protocol::Client::from_session(
                session,
                launch.as_ref().clone(),
                settings.as_ref().clone(),
            )?,
        ))),
    }
}
fn run(job: Arc<Job>, input: mpsc::Receiver<Envelope>, spec: Spec) {
    let mut controller = match launch(&spec) {
        Ok(c) => c,
        Err(error) => {
            let mut s = job.shared.lock().unwrap();
            s.view.error = format!("{error:#}");
            s.view.info.alive = false;
            s.view.info.busy = false;
            if s.view.info.kind == Kind::Inference {
                s.view.info.status = "Failed".into();
            }
            s.finished = true;
            s.revision += 1;
            job.changed.notify_all();
            return;
        }
    };
    loop {
        let mut changed = false;
        let shared = job.shared.lock().unwrap();
        if !shared.view.info.persistent
            && !shared.view.info.attached
            && job.dependents.load(Ordering::Acquire) == 0
            && (shared.ever_attached || job.created.elapsed() > Duration::from_secs(30))
        {
            job.stop.store(true, Ordering::Release);
        }
        let stopping = job.stop.load(Ordering::Acquire);
        drop(shared);
        if stopping {
            break;
        }
        for _ in 0..32 {
            let Ok(envelope) = input.try_recv() else {
                break;
            };
            if job
                .shared
                .lock()
                .unwrap()
                .view
                .acknowledgements
                .contains(&envelope.id)
            {
                continue;
            }
            changed = true;
            let result = apply(&mut controller, &job, envelope.command);
            let mut shared = job.shared.lock().unwrap();
            shared.view.acknowledgement = envelope.id;
            let acknowledgement = shared.view.acknowledgement.clone();
            shared.view.acknowledgements.push(acknowledgement);
            if shared.view.acknowledgements.len() > 256 {
                shared.view.acknowledgements.remove(0);
            }
            shared.view.error = result.err().map(|e| format!("{e:#}")).unwrap_or_default();
            shared.revision += 1;
        }
        let mut shared = job.shared.lock().unwrap();
        match &mut controller {
            Controller::Inference(client) => {
                match client.poll() {
                    Ok(updated) => changed |= updated,
                    Err(error) => {
                        client.error = format!("{error:#}");
                        client.finished = true;
                    }
                }
                shared.view.info.busy = !client.ready && !client.finished;
                shared.view.info.status = if client.finished {
                    if client.error.is_empty() {
                        "Stopped"
                    } else {
                        "Failed"
                    }
                } else if client.ready {
                    "Ready"
                } else {
                    "Loading model…"
                }
                .into();
                shared.model_endpoint = if client.ready && !client.finished {
                    Some(client.endpoint.clone())
                } else {
                    None
                };
                shared.view.inference = Some(rode_runtime_core::inference::View {
                    profile: Some(client.endpoint.profile.clone()),
                    logs: client.logs.clone(),
                });
                shared.view.error = client.error.clone();
                shared.finished = client.finished;
            }
            Controller::Notebook(kernel) => {
                for event in kernel.poll() {
                    changed = true;
                    if let Err(error) = notebook_event(&mut shared, event) {
                        shared.view.error = format!("{error:#}");
                        // A retention limit rejects this candidate atomically. The
                        // computation and its variables remain useful; keep its kernel alive.
                    }
                }
                shared.view.info.busy = !shared.finished && kernel.busy();
                shared.view.info.status = kernel.status.clone();
                if changed {
                    shared.view.runs = kernel.executions().map(service::RunRef::from).collect();
                }
                shared.view.python = kernel.python.clone();
                shared.view.execution = kernel.execution.clone();
            }
            Controller::Debugger(client) => {
                // Keep unread events for a slow controlling view instead of
                // overflowing its replay window and disconnecting it. Retain
                // one bounded client batch; once it fills, pipe backpressure
                // reaches the coordinator and PTY without blocking host control.
                if client.terminal_events.is_empty() {
                    changed |= client.poll();
                }
                while terminal_event_room(&shared) {
                    let Some(event) = client.terminal_events.pop_front() else {
                        break;
                    };
                    terminal_event(&mut shared, event);
                    changed = true;
                }
                shared.view.info.busy = client.phase == debugger::protocol::Phase::Starting;
                client.status = client.status.chars().take(4096).collect();
                client.error = client.error.chars().take(8192).collect();
                shared.view.info.status = client.status.chars().take(512).collect();
                if !client.error.is_empty() {
                    shared.view.error = client.error.clone();
                }
                if changed {
                    shared.view.debugger = Some(client.view());
                }
                // A completed adapter may still have a final terminal batch
                // waiting for its reader. Publish it before retiring the worker.
                shared.finished = client.phase == debugger::protocol::Phase::Ended
                    && !client.is_stopping()
                    && client.terminal_events.is_empty();
            }
        }
        shared.view.info.alive = !shared.finished;
        if changed || shared.finished {
            shared.revision += 1;
        }
        let finished = shared.finished;
        drop(shared);
        if changed || finished {
            job.changed.notify_all();
        }
        if finished {
            break;
        }
        // Drain ready work without imposing a fixed delay on every bounded
        // batch. Small PTY reads can otherwise keep a detached program blocked
        // for seconds even though its retained screen has room. An idle worker
        // (including one waiting for a slow view) still sleeps between polls.
        if !changed {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    // Do not acknowledge removal before the supervisor has reaped owned children.
    match &mut controller {
        Controller::Inference(client) => {
            client.stop();
            while client.stopping() {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        Controller::Notebook(kernel) => {
            kernel.stop();
            while !kernel.is_finished() {
                kernel.poll();
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        Controller::Debugger(client) => {
            client.stop();
            while client.is_stopping() {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    let mut shared = job.shared.lock().unwrap();
    if let Controller::Debugger(client) = &controller {
        shared.view.debugger = Some(client.view());
    }
    shared.finished = true;
    shared.view.info.alive = false;
    shared.view.info.busy = false;
    if shared.view.info.kind == Kind::Inference {
        shared.view.info.status = if shared.view.error.is_empty() {
            "Stopped"
        } else {
            "Failed"
        }
        .into();
        shared.model_endpoint = None;
    }
    shared.view.runs.clear();
    shared.revision += 1;
    drop(shared);
    job.changed.notify_all();
}
fn apply(controller: &mut Controller, job: &Job, action: Action) -> Result<()> {
    match action {
        Action::Document { path } => {
            ensure!(
                matches!(controller, Controller::Notebook(_))
                    && path.len() <= 4096
                    && !path.contains('\0')
                    && Path::new(&path).is_absolute(),
                "Invalid notebook document path"
            );
            job.shared.lock().unwrap().view.info.document = path;
            Ok(())
        }
        Action::ClearOutputs { cell } => {
            ensure!(
                matches!(controller, Controller::Notebook(_)),
                "This is not a notebook kernel"
            );
            let mut shared = job.shared.lock().unwrap();
            let mut freed = 0;
            for (id, result) in &mut shared.cells {
                if cell.as_ref().is_none_or(|wanted| wanted == id) {
                    freed += result.output_bytes;
                    result.outputs.clear();
                    result.output_bytes = 0;
                    result.count = None;
                    result.revision += 1;
                    result.epoch = result.revision;
                }
            }
            shared.output_bytes = shared.output_bytes.saturating_sub(freed);
            Ok(())
        }
        Action::Replay { cell } => {
            ensure!(
                matches!(controller, Controller::Notebook(_)),
                "This is not a notebook kernel"
            );
            let mut shared = job.shared.lock().unwrap();
            if let Some(result) = shared.cells.get_mut(&cell) {
                // Invalidating the delivery baseline makes the existing cursor
                // send a reset with all retained records, without cloning them.
                result.revision += 1;
                result.epoch = result.revision;
            }
            Ok(())
        }
        Action::Persistence { persistent } => {
            let mut s = job.shared.lock().unwrap();
            s.view.info.persistent = persistent;
            s.revision += 1;
            Ok(())
        }
        Action::Stop => {
            job.stop.store(true, Ordering::Release);
            Ok(())
        }
        Action::Run {
            runs,
            output_budget,
        } => {
            let Controller::Notebook(kernel) = controller else {
                bail!("This is not a notebook kernel")
            };
            ensure!(
                serde_json::to_vec(&runs)?.len() <= 8 * 1024 * 1024,
                "Notebook queue exceeds 8 MiB encoded size"
            );
            kernel.run_with_output_budget(runs, output_budget)?;
            // A warning belongs to the previously submitted queue. Do not
            // replay it as a new failure after accepting another execution.
            let mut shared = job.shared.lock().unwrap();
            shared.view.error.clear();
            shared.view.output_budget = output_budget;
            Ok(())
        }
        Action::Retain { cells } => {
            let Controller::Notebook(kernel) = controller else {
                bail!("This is not a notebook kernel")
            };
            ensure!(cells.len() <= 1024, "Too many notebook cells");
            kernel.retain_queued(|run| {
                cells
                    .iter()
                    .any(|(id, source)| id == &run.cell && source == &run.code)
            });
            Ok(())
        }
        Action::Interrupt => {
            let Controller::Notebook(kernel) = controller else {
                bail!("This is not a notebook kernel")
            };
            kernel.interrupt()
        }
        Action::Debug { epoch, operation } => {
            let Controller::Debugger(client) = controller else {
                bail!("This is not a debugger")
            };
            if !matches!(
                operation.as_ref(),
                DebugAction::Configure { .. } | DebugAction::Terminal { .. }
            ) {
                ensure!(
                    epoch == client.inspection_epoch(),
                    "Debugger stop changed; review its current state before using an inspection handle"
                );
            }
            match *operation {
                DebugAction::Control { command } => client.control(&command),
                DebugAction::Thread { id } => client.select_thread(id),
                DebugAction::Frame { id } => client.select_frame(id),
                DebugAction::Variables { reference } => {
                    ensure!(
                        client.variables.contains_key(&reference) || client.variables.len() < 32,
                        "Persistent debugger variable budget reached; select the frame again before expanding more references"
                    );
                    client.load_variables(reference)
                }
                DebugAction::Evaluate { expression } => client.evaluate(&expression),
                DebugAction::Configure {
                    settings,
                    paths,
                    watches,
                } => {
                    settings.validate()?;
                    ensure!(
                        settings.config == client.settings.config,
                        "Changing debugger launch settings requires a new session"
                    );
                    ensure!(paths.len() <= 128, "Too many breakpoint sources");
                    client.settings = settings;
                    for path in paths {
                        client.sync_breakpoints(&path)?;
                    }
                    if watches {
                        client.refresh_watches()?;
                    }
                    Ok(())
                }
                DebugAction::Terminal { command } => {
                    ensure!(
                        matches!(
                            command,
                            debugger::Command::Input { .. }
                                | debugger::Command::Resize { .. }
                                | debugger::Command::EndTerminal { .. }
                        ),
                        "Only terminal controls are accepted"
                    );
                    client
                        .writer()
                        .context("Debugger coordinator ended")?
                        .send(&serde_json::to_value(command)?)
                }
            }
        }
    }
}
fn terminal_event_room(shared: &Shared) -> bool {
    !shared.view.info.attached
        || shared.events.len() < TERMINAL_EVENT_LIMIT
        || shared
            .events
            .front()
            .is_some_and(|(sequence, _)| *sequence <= shared.terminal_read_sequence)
}

fn terminal_event(shared: &mut Shared, event: debugger::Event) {
    use base64::{Engine, engine::general_purpose::STANDARD};
    match &event {
        debugger::Event::Terminal { id, title } => {
            if shared.terminals.len() < 4 {
                shared
                    .terminals
                    .insert(*id, (title.clone(), vt100::Parser::new(24, 80, 1000), true));
            }
        }
        debugger::Event::Data { id, data } => {
            if let Some((_, parser, _)) = shared.terminals.get_mut(id)
                && let Ok(bytes) = STANDARD.decode(data)
            {
                parser.process(&bytes);
            }
        }
        debugger::Event::TerminalExited { id } => {
            if let Some((_, _, alive)) = shared.terminals.get_mut(id) {
                *alive = false;
            }
        }
        _ => {}
    }
    shared.event_sequence += 1;
    shared.events.push_back((shared.event_sequence, event));
    while shared.events.len() > TERMINAL_EVENT_LIMIT {
        shared.events.pop_front();
    }
}
/// Encode the runtime envelope with its larger limit through the shared codec.
fn send<T: serde::Serialize>(stream: &mut UnixStream, value: &T) -> Result<()> {
    rode_runtime_core::json_stream::send(value, |packet| {
        super::framing::RUNTIME.send_json(stream, packet)
    })
}
/// Decode one runtime update without allowing the control connection's smaller limit to leak in.
fn receive<T: serde::de::DeserializeOwned>(stream: &mut UnixStream) -> Result<T> {
    let mut incoming = rode_runtime_core::json_stream::Incoming::default();
    loop {
        if let Some(value) =
            incoming.message(super::framing::RUNTIME.recv_json::<Value>(stream)?)?
        {
            return Ok(value);
        }
    }
}

/// Bridge bounded stdio messages through the current service's authenticated
/// local socket; require the original policy.
pub(super) fn bridge(id: &str, policy: &str) -> Result<()> {
    let mut stream = connect_control(&directory()?)?;
    send_json(
        &mut stream,
        &Request::AttachRuntime {
            id: id.into(),
            policy: policy.into(),
        },
    )?;
    // This is now a long-lived duplex stream; bounded queues and peer shutdown
    // govern flow and cancellation after the authenticated handshake.
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    super::attachment::forward_commands::<Envelope>(
        stream.try_clone()?,
        FRAME_LIMIT - 1,
        false,
        send,
    );
    let mut output = std::io::BufWriter::new(rode_host_core::connection::Output::stdout()?);
    loop {
        // The service already packetizes updates. Forward each bounded packet
        // unchanged rather than rebuilding a large payload on the SSH relay.
        let value = super::framing::RUNTIME.recv_json::<Value>(&mut stream)?;
        if value["kind"] == "error" {
            bail!(
                "{}",
                value["data"]
                    .as_str()
                    .unwrap_or("Runtime attachment failed")
            );
        }
        serde_json::to_writer(&mut output, &value)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn attached_runtime_backpressure_does_not_inherit_handshake_deadlines() {
        use std::os::fd::AsRawFd;

        for persistent in [false, true] {
            let store = Arc::new(Store::default());
            let id = new_id().unwrap();
            let policy = "fixture-policy";
            let (input, commands) = mpsc::sync_channel(64);
            let mut cells = display_cells();
            let mut cell = cells.remove("cell-0").unwrap();
            cell.outputs[0] =
                service::Output::new(json!({"text/plain": "payload".repeat(64 * 1024)}), None)
                    .unwrap();
            cell.output_bytes = cell.outputs[0].bytes;
            let expected = cell.outputs[0].value.clone();
            let job = Arc::new(Job {
                model_profile: None,
                dependents: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                shared: Mutex::new(Shared {
                    model_endpoint: None,
                    view: View {
                        inference: None,
                        output_budget: Default::default(),
                        output_retained_bytes: 0,
                        acknowledgement: String::new(),
                        acknowledgements: vec![],
                        info: Info {
                            sources: BTreeMap::new(),
                            id: id.clone(),
                            name: "Slow reader fixture".into(),
                            kind: service::Kind::Notebook,
                            root: "/fixture".into(),
                            policy: policy.into(),
                            mode: "NORMAL MODE".into(),
                            document: "/fixture/notebook.ipynb".into(),
                            target: None,
                            python: "python3".into(),
                            configuration: "python3".into(),
                            alive: true,
                            busy: false,
                            status: "Idle".into(),
                            attached: false,
                            persistent,
                            created: 0,
                        },
                        runs: vec![],
                        language: Value::Null,
                        python: "python3".into(),
                        execution: "Project host".into(),
                        debugger: None,
                        error: String::new(),
                    },
                    output_bytes: cell.output_bytes,
                    cells: BTreeMap::from([("cell-0".into(), cell)]),
                    revision: 0,
                    terminals: BTreeMap::new(),
                    events: VecDeque::new(),
                    event_sequence: 0,
                    terminal_read_sequence: 0,
                    ever_attached: false,
                    finished: false,
                }),
                changed: Condvar::new(),
                input,
                stop: AtomicBool::new(false),
                discard: AtomicBool::new(false),
                completed: AtomicBool::new(false),
                created: Instant::now(),
            });
            store.jobs.lock().unwrap().insert(id.clone(), job);
            let (server, mut peer) = UnixStream::pair().unwrap();
            let buffer: libc::c_int = 4096;
            // SAFETY: server owns the descriptor and buffer is a live c_int of
            // the exact length required by SO_SNDBUF.
            assert_eq!(
                unsafe {
                    libc::setsockopt(
                        server.as_raw_fd(),
                        libc::SOL_SOCKET,
                        libc::SO_SNDBUF,
                        (&buffer as *const libc::c_int).cast(),
                        std::mem::size_of_val(&buffer) as libc::socklen_t,
                    )
                },
                0
            );
            let handshake = Some(Duration::from_millis(40));
            server.set_read_timeout(handshake).unwrap();
            server.set_write_timeout(handshake).unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let (done, finished) = mpsc::channel();
            let attached = store.clone();
            let attaching_id = id.clone();
            let worker = std::thread::spawn(move || {
                done.send(attached.attach(server, &attaching_id, policy))
                    .unwrap();
            });
            let Update::State(receiving) = receive::<Update>(&mut peer).unwrap() else {
                panic!("Expected attachment metadata before the cell")
            };
            assert!(
                receiving.info.busy,
                "Idle must wait until the complete output is delivered"
            );
            assert_eq!(receiving.info.status, "Receiving output…");
            // Read the next frame's header and one payload byte. The remaining
            // cell exceeds SO_SNDBUF, so the writer must wait for this reader.
            let mut header = [0; 5];
            peer.read_exact(&mut header).unwrap();
            assert_eq!(header[4], b'J');
            let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
            assert!(
                (2..=FRAME_LIMIT).contains(&size),
                "Invalid output frame size: {size}"
            );
            let mut payload = vec![0; size - 1];
            peer.read_exact(&mut payload[..1]).unwrap();
            assert!(matches!(
                finished.recv_timeout(Duration::from_millis(250)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            assert!(store.list()[0].attached);
            peer.read_exact(&mut payload[1..]).unwrap();
            let mut incoming = rode_runtime_core::json_stream::Incoming::default();
            let mut complete = incoming
                .message::<Update>(serde_json::from_slice(&payload).unwrap())
                .unwrap();
            while complete.is_none() {
                complete = incoming
                    .message(
                        super::super::framing::RUNTIME
                            .recv_json::<Value>(&mut peer)
                            .unwrap(),
                    )
                    .unwrap();
            }
            let Some(Update::Cell(delivered)) = complete else {
                panic!("Expected the complete retained output cell");
            };
            assert_eq!(delivered.outputs[0].value, expected);
            let Update::State(complete) = receive::<Update>(&mut peer).unwrap() else {
                panic!("Expected completion state after the cell")
            };
            assert!(!complete.info.busy);
            assert_eq!(complete.info.status, "Idle");

            // The command reader must also survive an idle period longer than
            // its handshake deadline, while retaining the same attachment.
            let token = new_id().unwrap();
            send(
                &mut peer,
                &Envelope {
                    id: token.clone(),
                    command: Action::Persistence { persistent },
                },
            )
            .unwrap();
            assert_eq!(
                commands.recv_timeout(Duration::from_secs(5)).unwrap().id,
                token
            );
            peer.shutdown(std::net::Shutdown::Both).unwrap();
            finished
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            worker.join().unwrap();
            assert!(!store.list()[0].attached);
        }
    }

    fn display_cells() -> BTreeMap<String, Cell> {
        (0..20)
            .map(|uid| {
                let id = format!("cell-{uid}");
                (
                    id.clone(),
                    Cell {
                        run: notebook::Run {
                            uid,
                            cell: id,
                            version: 0,
                            code: "display(value, display_id='shared')".into(),
                        },
                        outputs: vec![
                            service::Output::new(
                                json!({"output_type":"display_data", "data":{"text/plain":"seed"}}),
                                Some("shared".into()),
                            )
                            .unwrap(),
                        ],
                        output_bytes: notebook::outputs::retained_bytes(
                            &json!({"output_type":"display_data", "data":{"text/plain":"seed"}}),
                        )
                        .unwrap()
                            + "shared".len(),
                        epoch: 1,
                        count: Some(uid + 1),
                        done: Some("ok".into()),
                        revision: 9,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn oversized_display_fan_out_preserves_every_previous_output_and_revision() {
        let mut cells = display_cells();
        let previous = serde_json::to_vec(&cells).unwrap();
        let output =
            json!({"output_type":"display_data", "data":{"image/png":"x".repeat(4*1024*1024)}});
        let mut used = cells.values().map(|cell| cell.output_bytes).sum();
        let error = update_notebook_displays(
            &mut cells,
            "shared",
            Arc::new(output),
            &mut used,
            64.try_into().unwrap(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("64 MiB"));
        assert_eq!(serde_json::to_vec(&cells).unwrap(), previous);
    }

    #[test]
    fn permitted_display_updates_replace_matching_outputs_across_cells() {
        let mut cells = display_cells();
        cells.get_mut("cell-0").unwrap().outputs[0].display = Some("other".into());
        let output = json!({"output_type":"display_data", "data":{"text/plain":"updated"}});
        let mut used = cells.values().map(|cell| cell.output_bytes).sum();
        update_notebook_displays(
            &mut cells,
            "shared",
            Arc::new(output.clone()),
            &mut used,
            Default::default(),
        )
        .unwrap();
        assert_eq!(
            cells["cell-0"].outputs[0].value["data"]["text/plain"],
            "seed"
        );
        assert_eq!(cells["cell-0"].revision, 9);
        for cell in cells.values().filter(|c| c.run.cell != "cell-0") {
            assert_eq!(cell.outputs[0].value.as_ref(), &output);
            assert_eq!(cell.revision, 10);
            assert_eq!(cell.done.as_deref(), Some("ok"));
        }
        assert!(json_size(&cells).unwrap() <= notebook::outputs::MemoryBudget::default().bytes());
    }
}
