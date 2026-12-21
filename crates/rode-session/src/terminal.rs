//! PTY process ownership, terminal registry operations and acknowledged reaping.
use crate::server::Server;
use crate::*;
use std::sync::{Condvar, MutexGuard};
mod attachment;
mod client;
pub use client::attach;
pub(crate) use client::attach_stream;
const MAX_SESSIONS: usize = 32;
const MAX_CLIENTS: usize = 8;
const MAX_PENDING_FRAMES: usize = 128;
const MAX_PENDING_BYTES: usize = MAX_PENDING_FRAMES * 8192;

#[derive(Clone)]
struct Output {
    kind: u8,
    bytes: Arc<[u8]>,
}
struct Viewer {
    pending: VecDeque<Output>,
    pending_bytes: usize,
    /// Last lifetime flag handed to the writer; current policy belongs to State.
    reported_persistence: bool,
    rows: u16,
    cols: u16,
    close: UnixStream,
}
struct State {
    info: Info,
    parser: vt100::Parser,
    viewers: HashMap<u64, Viewer>,
    /// Initial attachment grace, cleared when a view or allocation consumer claims it.
    startup_deadline: Option<Instant>,
    output_stopped: bool,
}
pub(crate) struct Session {
    _helpers: Vec<rode_host_core::temporary::Directory>,
    _runtime_images: Vec<rode_host_core::runtime_cache::retention::Lease>,
    state: Mutex<State>,
    output_changed: Condvar,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    input: Mutex<Option<mpsc::SyncSender<Vec<u8>>>>,
    stopped: Arc<AtomicBool>,
    killer: Mutex<Box<dyn portable_pty::ChildKiller + Send + Sync>>,
    pid: Mutex<Option<u32>>,
    stop: Mutex<UnixStream>,
}
impl Session {
    pub(crate) fn info(&self) -> Info {
        let state = self.state.lock().unwrap();
        let mut info = state.info.clone();
        info.clients = state.viewers.len();
        info
    }
    fn check(&self, policy: &str) -> Result<()> {
        ensure!(
            self.state.lock().unwrap().info.policy == policy,
            "Session belongs to a different project/sandbox policy. Open its original project and policy before attaching or changing it."
        );
        Ok(())
    }
    /// Apply PTY backpressure before changing the parser or publishing another
    /// event. Waiting releases the state lock, keeping List, End and detach
    /// responsive. A resize can add one bounded screen beyond the byte budget.
    fn output_state(&self) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap();
        while !state.output_stopped
            && state.viewers.values().any(|viewer| {
                viewer.pending.len() >= MAX_PENDING_FRAMES
                    || viewer.pending_bytes >= MAX_PENDING_BYTES
            })
        {
            state = self.output_changed.wait(state).unwrap();
        }
        state
    }
    fn broadcast(&self, state: &mut State, kind: u8, data: &[u8]) {
        if !state.viewers.is_empty() {
            let output = Output {
                kind,
                bytes: Arc::from(data),
            };
            for viewer in state.viewers.values_mut() {
                viewer.pending_bytes += data.len();
                viewer.pending.push_back(output.clone());
            }
            self.output_changed.notify_all();
        }
    }
    fn next_output(&self, viewer: u64) -> Option<Output> {
        let mut state = self.state.lock().unwrap();
        loop {
            let persistent = state.info.persistent;
            let pending = state.viewers.get_mut(&viewer)?;
            if pending.reported_persistence != persistent {
                pending.reported_persistence = persistent;
                return Some(Output {
                    kind: b'P',
                    bytes: Arc::from([u8::from(persistent)]),
                });
            }
            if let Some(output) = pending.pending.pop_front() {
                pending.pending_bytes -= output.bytes.len();
                self.output_changed.notify_all();
                return Some(output);
            }
            if !state.info.alive {
                return None;
            }
            state = self.output_changed.wait(state).unwrap();
        }
    }
    fn remove_viewer(&self, viewer: u64) {
        if let Some(viewer) = self.state.lock().unwrap().viewers.remove(&viewer) {
            let _ = viewer.close.shutdown(std::net::Shutdown::Both);
        }
        self.output_changed.notify_all();
    }
    /// Policy changes must not wait behind terminal output. Each writer reports
    /// the latest flag without filling its bounded byte queue with notifications.
    fn set_persistence(&self, persistent: bool) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        ensure!(
            !self.stopped.load(Ordering::Acquire),
            "Terminal session has ended"
        );
        state.info.persistent = persistent;
        self.output_changed.notify_all();
        Ok(())
    }
    fn close_pty(&self) {
        self.stopped.store(true, Ordering::Release);
        let _ = self.stop.lock().unwrap().write_all(&[1]);
        self.input.lock().unwrap().take();
        self.master.lock().unwrap().take();
    }
    /// Stop once, retaining the PTY until the supervisor observes process exit.
    /// Allocation owners in private PID namespaces stop their workload before
    /// the namespace monitor; other sessions receive the usual hangup. Closing
    /// the PTY early can interrupt salloc while it releases its reservation.
    /// The caller retains the state lock through signalling, excluding the reaper.
    fn request_stop(self: &Arc<Self>, state: &mut State) {
        if state.info.alive {
            // Explicit stop cancels a blocked producer. Natural shell exit
            // still drains its tail through the ordinary output queue.
            state.output_stopped = true;
            self.output_changed.notify_all();
        }
        if state.info.alive && !self.stopped.swap(true, Ordering::AcqRel) {
            #[cfg(target_os = "linux")]
            if state.info.allocation.is_some()
                && state.info.execution_target.is_none()
                && self
                    .pid
                    .lock()
                    .unwrap()
                    .is_some_and(terminal_stop::allocation)
            {
                // Keep Bubblewrap's monitor/init alive while salloc releases
                // its allocation. A stuck workload still has a bounded exit.
                let session = self.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(3));
                    let _state = session.state.lock().unwrap();
                    if session.pid.lock().unwrap().is_some() {
                        let _ = session.killer.lock().unwrap().kill();
                    }
                });
                return;
            }
            let _ = self.killer.lock().unwrap().kill();
        }
    }
    fn resize(&self) {
        let mut state = self.output_state();
        if state.viewers.is_empty() || state.output_stopped {
            return;
        }
        let rows = state
            .viewers
            .values()
            .map(|v| v.rows)
            .min()
            .unwrap()
            .clamp(2, 200);
        let cols = state
            .viewers
            .values()
            .map(|v| v.cols)
            .min()
            .unwrap()
            .clamp(10, 400);
        if state.parser.screen().size() != (rows, cols) {
            state.parser.screen_mut().set_size(rows, cols);
            let mut size = rows.to_be_bytes().to_vec();
            size.extend(cols.to_be_bytes());
            self.broadcast(&mut state, b'S', &size);
            let snapshot = state.parser.screen().state_formatted();
            self.broadcast(&mut state, b'O', &snapshot);
            if let Some(master) = self.master.lock().unwrap().as_ref() {
                let _ = master.resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                });
            }
        }
    }
}
impl Server {
    pub(crate) fn end_unattached(&self, id: &str, startup_timeout: bool) {
        let sessions = self.sessions.lock().unwrap();
        let Some(session) = sessions.get(id).cloned() else {
            return;
        };
        {
            let mut state = session.state.lock().unwrap();
            if state.info.persistent || !state.viewers.is_empty() {
                return;
            }
            // Creation of terminals and runtimes holds this same registry lock,
            // so a consumer cannot start between this check and owner shutdown.
            // Consumer policy/root may differ: the allocation belongs to the
            // host and is shared across projects and sandbox modes.
            if let Some(name) = &state.info.allocation
                && state.info.execution_target.is_none()
                && (sessions.iter().any(|(consumer_id, consumer)| {
                    if consumer_id == id {
                        return false;
                    }
                    let info = consumer.info();
                    info.alive
                        && info
                            .execution_target
                            .as_ref()
                            .is_some_and(|target| target.name == *name)
                }) || self.runtimes.uses_allocation(name))
            {
                state.startup_deadline = None;
                return;
            }
            if startup_timeout
                && state
                    .startup_deadline
                    .is_some_and(|deadline| Instant::now() < deadline)
            {
                return;
            }
            // Prevent racing Attach and repeated hangups. Keep the record and
            // daemon alive until the supervisor has reaped the allocator.
            session.request_stop(&mut state);
        }
    }
    fn find(&self, id: &str, policy: &str) -> Result<Arc<Session>> {
        ensure!(valid_id(id), "Invalid session ID");
        let session = self
            .sessions
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .context("Terminal session no longer exists")?;
        session.check(policy)?;
        Ok(session)
    }
    pub(crate) fn create(self: &Arc<Self>, request: Request) -> Result<Info> {
        let Request::Create {
            id,
            name,
            root,
            policy,
            mode,
            argv,
            initial_input,
            mut env,
            persistent,
            allocation,
            execution_target,
        } = request
        else {
            unreachable!()
        };
        rode_host_core::private_tmp::apply(&mut env)?;
        ensure!(
            !self.stop.load(Ordering::Acquire),
            "Session service is stopping"
        );
        ensure!(
            valid_id(&id) && valid_name(&name),
            "Invalid terminal ID/name"
        );
        ensure!(
            allocation
                .as_ref()
                .is_none_or(|name| !name.trim().is_empty()
                    && name.len() <= 1024
                    && !name.chars().any(char::is_control)),
            "Invalid scheduler allocation name"
        );
        if let Some(target) = &execution_target {
            ensure!(
                !target.id.is_empty()
                    && target.id.len() <= 20
                    && target.id.bytes().all(|b| b.is_ascii_digit())
                    && allocation.as_deref() == Some(target.name.as_str()),
                "Invalid terminal execution target"
            );
        } else if let Some(name) = &allocation {
            ensure!(
                *name == rode_host_core::slurm::owner_name(&id),
                "Allocation owner name must match its session ID"
            );
        }
        ensure!(
            Path::new(&root).is_absolute() && root.len() <= 4096,
            "Invalid terminal root"
        );
        ensure!(
            policy.len() == 64 && policy.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid policy fingerprint"
        );
        ensure!(
            !argv.is_empty()
                && argv.len() <= 256
                && argv.iter().map(String::len).sum::<usize>() <= 64 * 1024,
            "Invalid terminal command size"
        );
        ensure!(
            env.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>() <= 64 * 1024,
            "Terminal environment exceeds 64 KiB"
        );
        ensure!(
            initial_input.len() <= 64 * 1024,
            "Terminal startup input exceeds 64 KiB"
        );
        let mut sessions = self.sessions.lock().unwrap();
        ensure!(
            !self.stop.load(Ordering::Acquire),
            "Session service is stopping"
        );
        // Choose automatic names under the singleton lock so simultaneous
        // windows and reattachments cannot create indistinguishable tabs.
        let mut name = name;
        if let Some(prefix) = ["Terminal", "Slurm"].into_iter().find(|prefix| {
            name.strip_prefix(&format!("{prefix} "))
                .and_then(|n| n.parse::<u64>().ok())
                .is_some()
        }) {
            let mut number = 1u64;
            while sessions
                .values()
                .any(|session| session.info().name == format!("{prefix} {number}"))
            {
                number += 1;
            }
            name = format!("{prefix} {number}");
        }
        if let Some(existing) = sessions.get(&id) {
            existing.check(&policy)?;
            let info = existing.info();
            ensure!(
                info.root == root,
                "Session ID belongs to a different project"
            );
            return Ok(info);
        }
        ensure!(
            sessions.len() < MAX_SESSIONS,
            "Terminal limit reached (32 live sessions). End an unused terminal first."
        );
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let helpers = rode_host_core::temporary::retain_helpers(argv.iter().map(String::as_str))?;
        let runtime_images =
            rode_host_core::runtime_cache::retention::retain_all(argv.iter().map(String::as_str))?;
        let server = self.clone();
        // The spawning thread must stay alive while bwrap runs: its
        // --die-with-parent signal follows the parent thread on Linux.
        std::thread::spawn(move || {
            let setup = (|| -> Result<_> {
                let pair = portable_pty::native_pty_system().openpty(PtySize {
                    rows: 24,
                    cols: 100,
                    pixel_width: 0,
                    pixel_height: 0,
                })?;
                let mut command = CommandBuilder::new(&argv[0]);
                command.args(&argv[1..]);
                command.cwd(&root);
                // Each caller supplies a complete environment snapshot. Never
                // leak the first window's environment into later sessions.
                command.env_clear();
                for (k, v) in env {
                    command.env(k, v);
                }
                command.env("TERM", "xterm-256color");
                command.env("COLORTERM", "truecolor");
                let arguments = rode_host_core::command::compact_pty(&mut command)?;
                let child = pair.slave.spawn_command(command)?;
                drop(pair.slave);
                let fd = pair
                    .master
                    .as_raw_fd()
                    .context("Native terminal has no file descriptor")?;
                let fd = unsafe { libc::dup(fd) };
                ensure!(fd >= 0, "Cannot duplicate terminal descriptor");
                let reader = unsafe { File::from_raw_fd(fd) };
                let write_fd = unsafe { libc::dup(pair.master.as_raw_fd().unwrap()) };
                ensure!(write_fd >= 0, "Cannot duplicate terminal input");
                let mut input_file = unsafe { File::from_raw_fd(write_fd) };
                let flags = unsafe { libc::fcntl(write_fd, libc::F_GETFL) };
                ensure!(
                    unsafe { libc::fcntl(write_fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
                    "Cannot configure terminal input"
                );
                let (input, input_rx) = mpsc::sync_channel::<Vec<u8>>(128);
                let stopped = Arc::new(AtomicBool::new(false));
                let stop_input = stopped.clone();
                std::thread::spawn(move || {
                    while let Ok(bytes) = input_rx.recv() {
                        let mut offset = 0;
                        while offset < bytes.len() && !stop_input.load(Ordering::Acquire) {
                            match input_file.write(&bytes[offset..]) {
                                Ok(0) => return,
                                Ok(n) => offset += n,
                                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                                    let mut fd = libc::pollfd {
                                        fd: write_fd,
                                        events: libc::POLLOUT,
                                        revents: 0,
                                    };
                                    unsafe {
                                        libc::poll(&mut fd, 1, 100);
                                    }
                                }
                                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                                Err(_) => return,
                            }
                        }
                    }
                });
                if !initial_input.is_empty() {
                    // Queued before publishing the session, so this runs after
                    // login startup and before any attached client's commands.
                    input.try_send(initial_input.into_bytes())?;
                }
                let (stop, stop_read) = UnixStream::pair()?;
                let info = Info {
                    id,
                    name,
                    root,
                    policy,
                    mode,
                    alive: true,
                    clients: 0,
                    created: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
                    exit_code: None,
                    persistent,
                    allocation,
                    execution_target,
                };
                let session = Arc::new(Session {
                    _helpers: helpers,
                    _runtime_images: runtime_images,
                    state: Mutex::new(State {
                        info,
                        parser: vt100::Parser::new(24, 100, 1000),
                        viewers: HashMap::new(),
                        startup_deadline: Some(Instant::now() + Duration::from_secs(30)),
                        output_stopped: false,
                    }),
                    output_changed: Condvar::new(),
                    master: Mutex::new(Some(pair.master)),
                    input: Mutex::new(Some(input)),
                    stopped,
                    killer: Mutex::new(child.clone_killer()),
                    pid: Mutex::new(child.process_id()),
                    stop: Mutex::new(stop),
                });
                Ok((session, reader, stop_read, child, arguments))
            })();
            match setup {
                Err(error) => {
                    let _ = ready_tx.send(Err(format!("{error:#}")));
                }
                Ok((session, reader, stop_read, mut child, arguments)) => {
                    let read_session = session.clone();
                    let (drained_tx, drained_rx) = mpsc::sync_channel(1);
                    std::thread::spawn(move || {
                        terminal_output::read(reader, stop_read, |data| {
                            let mut state = read_session.output_state();
                            if !state.output_stopped {
                                state.parser.process(data);
                                read_session.broadcast(&mut state, b'O', data);
                            }
                        });
                        let _ = drained_tx.send(());
                    });
                    let _ = ready_tx.send(Ok(session.clone()));
                    // Observe exit without reaping, then revoke signal ownership
                    // under the same state lock used by stop requests. A delayed
                    // End must never signal a PID already reused by another job.
                    let observed = child
                        .process_id()
                        .map_or(Ok(()), rode_runtime_core::process::wait::wait_for_exit_pid);
                    let status = {
                        let _state = session.state.lock().unwrap();
                        session.stopped.store(true, Ordering::Release);
                        session.pid.lock().unwrap().take();
                        observed.and_then(|()| child.wait())
                    };
                    drop(arguments);
                    // Let the reader drain queued bytes before publishing exit.
                    // It bounds idle/live descendants itself, so descheduling the
                    // reader cannot make a supervisor timer discard the tail.
                    let _ = session.stop.lock().unwrap().write_all(b"D");
                    let _ = drained_rx.recv();
                    session.close_pty();
                    let mut sessions = server.sessions.lock().unwrap();
                    let mut state = session.state.lock().unwrap();
                    state.info.alive = false;
                    state.info.exit_code = status.ok().map(|s| s.exit_code());
                    session.broadcast(&mut state, b'X', b"\r\n[terminal session ended]\r\n");
                    *server.last_exit.lock().unwrap() = Instant::now();
                    // Attached views own their final output. The daemon only
                    // retains live sessions, releasing this slot even while
                    // another persistent shell keeps the service running.
                    if sessions
                        .get(&state.info.id)
                        .is_some_and(|current| Arc::ptr_eq(current, &session))
                    {
                        sessions.remove(&state.info.id);
                    }
                }
            }
        });
        let session = ready_rx
            .recv_timeout(Duration::from_secs(10))
            .context("Terminal startup timed out")?
            .map_err(anyhow::Error::msg)?;
        let info = session.info();
        sessions.insert(info.id.clone(), session);
        Ok(info)
    }
}
fn snapshot(state: &mut State) -> Vec<u8> {
    let screen = state.parser.screen_mut();
    screen.set_scrollback(usize::MAX);
    let mut remaining = screen.scrollback();
    let rows = screen.size().0 as usize;
    let mut history = VecDeque::new();
    let mut bytes = 0;
    while remaining > 0 {
        screen.set_scrollback(remaining);
        for row in screen
            .rows_formatted(0, screen.size().1)
            .take(remaining.min(rows))
        {
            let mut row = row;
            row.extend(b"\r\n");
            bytes += row.len();
            history.push_back(row);
            while bytes > 512 * 1024 {
                if let Some(old) = history.pop_front() {
                    bytes -= old.len();
                } else {
                    break;
                }
            }
        }
        remaining = remaining.saturating_sub(rows);
    }
    screen.set_scrollback(0);
    let mut data = b"\x1b[0m\x1b[2J\x1b[H".to_vec();
    for row in history {
        data.extend(row);
    }
    data.extend(screen.state_formatted());
    data
}

impl Server {
    pub(crate) fn rename(&self, id: &str, policy: &str, name: String) -> Result<Info> {
        ensure!(
            valid_name(&name),
            "Terminal name must contain 1–64 printable characters"
        );
        let session = self.find(id, policy)?;
        session.state.lock().unwrap().info.name = name;
        Ok(session.info())
    }
    pub(crate) fn set_persistence(&self, id: &str, policy: &str, persistent: bool) -> Result<Info> {
        let session = self.find(id, policy)?;
        session.set_persistence(persistent)?;
        let info = session.info();
        self.end_unattached(id, false);
        Ok(info)
    }
    pub(crate) fn end_terminal(&self, id: &str, policy: &str) -> Result<()> {
        let session = {
            let sessions = self.sessions.lock().unwrap();
            let Some(session) = sessions.get(id).cloned() else {
                return Ok(());
            };
            session.check(policy)?;
            session
        };
        let mut state = session.state.lock().unwrap();
        session.request_stop(&mut state);
        Ok(())
    }
}
