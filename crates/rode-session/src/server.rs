//! Service startup, authenticated admission and the shared creation/idle boundary.
#[cfg(target_os = "linux")]
use crate::runtime_directory::control_address;
use crate::terminal::Session;
use crate::*;
mod auth;
mod dispatch;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use auth::verify_control_namespace;

const MAX_PENDING_CONTROL: usize = 32;
const IDLE_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct Server {
    #[cfg(target_os = "linux")]
    control_auth: control_auth::Token,
    pub(crate) runtimes: runtimes::Store,
    tunnels: tunnels::Store,
    agents: agents::Store,
    pub(crate) sessions: Mutex<HashMap<String, Arc<Session>>>,
    pub(crate) last_exit: Mutex<Instant>,
    pub(crate) stop: AtomicBool,
    pub(crate) next_viewer: AtomicU64,
}
impl Server {
    fn stop_if_idle(&self, idle_since: &mut Option<Instant>) {
        // Use the same lock as Create's stop check and insertion. A terminal
        // starting concurrently must either keep this service alive or retry
        // against the next service, never be accepted while it is exiting.
        let sessions = self.sessions.lock().unwrap();
        if !sessions.is_empty() || self.agents.live() || self.runtimes.live() || self.tunnels.live()
        {
            *idle_since = None;
            return;
        }
        let since = idle_since.get_or_insert_with(Instant::now);
        *since = (*since).max(*self.last_exit.lock().unwrap());
        if since.elapsed() >= IDLE_TIMEOUT {
            self.stop.store(true, Ordering::Release);
        }
    }
}
fn handle(
    server: &Arc<Server>,
    stream: UnixStream,
    admission: tokio::sync::OwnedSemaphorePermit,
) -> Result<()> {
    dispatch::handle(server, auth::authenticate(server, stream, admission)?)
}

/// Run the headless owner-only Unix-socket server until stopped or idle with no live shells.
/// The service owns PTYs independently of GUI clients.
/// Call in a dedicated helper before spawning other threads: startup briefly
/// changes the file-creation mask, restoring it before accepting work.
pub fn serve() -> Result<()> {
    let (dir, directory) = private_directory()?;
    let runtime = runtime_path(&dir, &directory);
    let socket = runtime.join("socket");
    let lock = rode_host_core::locking::open_private(
        &runtime.join("lock"),
        rode_host_core::locking::PrivateFile::Lock,
    )
    .with_context(|| {
        format!(
            "Cannot open private session lock {}",
            dir.join("lock").display()
        )
    })?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Ok(());
    }
    if socket.exists() {
        let meta = fs::symlink_metadata(&socket)?;
        ensure!(
            !meta.file_type().is_symlink() && meta.uid() == unsafe { libc::geteuid() },
            "Unsafe terminal socket"
        );
        fs::remove_file(&socket)?;
    }
    #[cfg(target_os = "linux")]
    let control_auth = control_auth::Token::publish(&runtime)?;
    // Publish discovery only after the authenticated endpoint is listening. A
    // filesystem socket alone would be reachable through Landlock's pathname
    // Unix-socket limitation, even without a grant for the runtime directory.
    #[cfg(target_os = "linux")]
    let listener = UnixListener::bind_addr(&control_address(&directory.metadata()?)?)?;
    let discovery = private_listener(&socket)?;
    #[cfg(not(target_os = "linux"))]
    let listener = discovery.try_clone()?;
    crate::service_log::install(&runtime)?;
    let server = Arc::new(Server {
        #[cfg(target_os = "linux")]
        control_auth,
        agents: agents::Store::default(),
        runtimes: runtimes::Store::default(),
        tunnels: tunnels::Store::default(),
        sessions: Mutex::new(HashMap::new()),
        last_exit: Mutex::new(Instant::now()),
        stop: AtomicBool::new(false),
        next_viewer: AtomicU64::new(1),
    });
    let mut idle_since = Some(Instant::now());
    let pending_control = Arc::new(tokio::sync::Semaphore::new(MAX_PENDING_CONTROL));
    while !server.stop.load(Ordering::Acquire) {
        let ids: Vec<_> = server.sessions.lock().unwrap().keys().cloned().collect();
        for id in ids {
            server.end_unattached(&id, true);
        }
        server.stop_if_idle(&mut idle_since);
        if server.stop.load(Ordering::Acquire) {
            break;
        }
        let mut fds = [
            libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: if cfg!(target_os = "linux") {
                    discovery.as_raw_fd()
                } else {
                    -1
                },
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 1000) } <= 0 {
            continue;
        }
        if fds[1].revents & libc::POLLIN != 0 {
            let (mut stream, _) = discovery.accept()?;
            let _ = stream.set_write_timeout(Some(Duration::from_millis(100)));
            let _ = send_json(&mut stream, &Response::Error("Terminal control must originate outside the project sandbox using an updated RODE helper".into()));
        }
        if fds[0].revents & libc::POLLIN == 0 {
            continue;
        }
        let (stream, _) = listener.accept()?;
        let Ok(admission) = pending_control.clone().try_acquire_owned() else {
            continue;
        };
        let server = server.clone();
        // Failed worker creation drops the socket and permit. It must not panic
        // the daemon and terminate retained work during resource pressure.
        let _ = std::thread::Builder::new()
            .name("rode-control".into())
            .spawn(move || {
                let result = stream
                    .try_clone()
                    .map_err(anyhow::Error::from)
                    .and_then(|peer| handle(&server, peer, admission));
                if let Err(error) = result {
                    let mut stream = stream;
                    let _ = send_json(&mut stream, &Response::Error(format!("{error:#}")));
                }
            });
    }
    fs::remove_file(&socket)?;
    drop(lock);
    Ok(())
}
