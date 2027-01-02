//! Nonrecursive directory notifications inside the captured filesystem policy.
//! The stdio owner supplies bounded subscriptions; EOF closes every watch.
use crate::files::{self, Entry};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufRead, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::MetadataExt, net::UnixStream},
    },
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

mod native;
#[cfg(test)]
mod tests;

/// Built-in process marker, resolved using the selected host's installed helper.
pub const MARKER: &str = "@rode/directory-watch";
/// Helper entry point, run within the prepared filesystem policy.
pub const FLAG: &str = "--directory-watch";
/// Bound both kernel watches and each subscription's filesystem work.
pub const MAX_DIRECTORIES: usize = 256;
/// Bounded JSON subscription/notification line.
pub const LINE_LIMIT: usize = 2 * 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_secs(3);
const FULL_POLL_INTERVAL: Duration = Duration::from_secs(30);
const DEBOUNCE: Duration = Duration::from_millis(80);

/// Cached listing against which registration checks for missed changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Directory {
    /// Absolute directory on the selected host.
    pub path: String,
    /// Digest of the Explorer's cached entry paths, names and directory kinds.
    pub revision: String,
}
/// Replace the watch set; descendants are never watched implicitly.
#[derive(Serialize, Deserialize)]
pub struct Subscription {
    /// Window-local subscription identity, echoed by every reply.
    pub id: u64,
    /// Only cached, expanded directories need notifications.
    pub directories: Vec<Directory>,
}
/// Bounded events, containing only paths already supplied by the owner.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Registration completed before the initial cached-listing check.
    Ready {
        /// Subscription identity.
        id: u64,
        /// Whether at least one path needs the metadata fallback.
        polling: bool,
    },
    /// The ordinary file channel should reload these directories.
    Changed {
        /// Subscription identity.
        id: u64,
        /// Watched paths whose cached entry bindings changed.
        paths: Vec<String>,
    },
}

/// Stable digest of the cached entry bindings, independent of enumeration order.
pub fn revision(entries: &[Entry]) -> String {
    let mut names: Vec<_> = entries
        .iter()
        .map(|entry| (&entry.name, &entry.path, entry.dir))
        .collect();
    names.sort_unstable();
    let mut digest = Sha256::new();
    for (name, path, dir) in names {
        for value in [name, path] {
            digest.update((value.len() as u64).to_be_bytes());
            digest.update(value.as_bytes());
        }
        digest.update([u8::from(dir)]);
    }
    format!("{:x}", digest.finalize())
}

/// Build the same scoped coordinator arguments on the remote supervisor.
/// File watching does not need a project environment provider.
pub fn scoped_arguments(root: String, prefix: Vec<String>) -> Result<Vec<String>> {
    let backend = if prefix.get(1).is_some_and(|arg| arg == "--landlock-launch") {
        crate::sandbox::Backend::Landlock
    } else {
        crate::sandbox::Backend::Bwrap
    };
    let plan = crate::sandbox::Plan {
        root,
        active: !prefix.is_empty(),
        prefix,
        backend,
        native_helper: Some(std::env::current_exe()?.to_string_lossy().into()),
        ..Default::default()
    };
    let (command, _lease) = plan.coordinator_command(FLAG)?;
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|arg| {
            arg.to_str()
                .map(str::to_owned)
                .context("Invalid watcher command path")
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp(u64, u64, i64, i64, i64, i64);
fn stamp(path: &str) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp(
        meta.dev(),
        meta.ino(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    ))
}
struct Watched {
    expected: String,
    reported: Option<String>,
    stamp: Option<Stamp>,
    checked: Instant,
    polling: bool,
    _directory: Option<File>,
}
struct Monitor {
    native: native::Notifications,
    paths: BTreeMap<String, Watched>,
    notifications: bool,
}
impl Monitor {
    fn new(notifications: bool) -> Self {
        Self {
            native: native::Notifications::new(notifications),
            paths: BTreeMap::new(),
            notifications,
        }
    }
    fn configure(&mut self, subscription: &Subscription) -> Result<()> {
        ensure!(
            subscription.directories.len() <= MAX_DIRECTORIES,
            "Too many watched directories"
        );
        let mut paths = BTreeMap::new();
        let mut native = native::Notifications::new(self.notifications);
        for directory in &subscription.directories {
            ensure!(
                Path::new(&directory.path).is_absolute()
                    && directory.path.len() <= 4096
                    && directory.revision.len() == 64
                    && directory
                        .revision
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit()),
                "Invalid directory subscription"
            );
            let file = File::open(&directory.path)
                .ok()
                .filter(|file| file.metadata().is_ok_and(|meta| meta.is_dir()));
            // Opening for reading enforces the project policy before inotify sees
            // a descriptor path. A symlink swap cannot register an ungranted inode.
            let polling = file
                .as_ref()
                .is_none_or(|file| !native.add(&directory.path, file))
                // Inotify follows the captured inode. Replacing a symlink (or
                // one of its ancestors) need not notify that inode at all.
                || Path::new(&directory.path).canonicalize()
                    .is_ok_and(|resolved| resolved != Path::new(&directory.path));
            paths.insert(
                directory.path.clone(),
                Watched {
                    expected: directory.revision.clone(),
                    reported: None,
                    stamp: None,
                    checked: Instant::now(),
                    polling,
                    _directory: file,
                },
            );
        }
        self.native = native;
        self.paths = paths;
        Ok(())
    }
    fn polling(&self) -> bool {
        self.paths.values().any(|entry| entry.polling)
    }
    fn check(&mut self, paths: impl IntoIterator<Item = String>) -> Vec<String> {
        let mut changed = Vec::new();
        for path in paths {
            let Some(entry) = self.paths.get_mut(&path) else {
                continue;
            };
            entry.stamp = stamp(&path);
            entry.checked = Instant::now();
            let current = files::dispatch(&files::Request::List { path: path.clone() })
                .map(|response| revision(&response.entries))
                .unwrap_or_else(|_| "unavailable".into());
            if current == entry.expected {
                entry.reported = None;
            } else if entry.reported.as_ref() != Some(&current) {
                entry.reported = Some(current);
                changed.push(path);
            }
        }
        changed
    }
    fn poll_changes(&mut self) -> Vec<String> {
        let paths = self
            .paths
            .iter()
            .filter(|(path, entry)| {
                entry.polling
                    && (stamp(path) != entry.stamp || entry.checked.elapsed() >= FULL_POLL_INTERVAL)
            })
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>();
        self.check(paths)
    }
    fn notified(&mut self) -> Result<BTreeSet<String>> {
        let (paths, invalid) = self.native.read()?;
        for path in invalid {
            if let Some(entry) = self.paths.get_mut(&path) {
                entry.polling = true;
            }
        }
        Ok(paths)
    }
}

fn send(event: &Event) -> Result<()> {
    let mut output = std::io::stdout().lock();
    serde_json::to_writer(&mut output, event)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}
fn changed(id: u64, paths: Vec<String>) -> Result<()> {
    if !paths.is_empty() {
        send(&Event::Changed { id, paths })?;
    }
    Ok(())
}

/// Serve a transient, event-driven watch stream. EOF and scoped process stop
/// terminate it; no daemon, credential store or persistent session is created.
pub fn serve() -> Result<()> {
    crate::supervisor::signals()?;
    let latest = Arc::new(Mutex::new(None));
    let incoming = latest.clone();
    let closed = Arc::new(AtomicBool::new(false));
    let close_input = closed.clone();
    let (mut control, mut wake) = UnixStream::pair()?;
    control.set_nonblocking(true)?;
    wake.set_nonblocking(true)?;
    std::thread::spawn(move || {
        let result = (|| -> Result<()> {
            let mut input = std::io::stdin().lock();
            loop {
                let mut bytes = Vec::new();
                input
                    .by_ref()
                    .take(LINE_LIMIT as u64 + 1)
                    .read_until(b'\n', &mut bytes)?;
                if bytes.is_empty() {
                    break;
                }
                ensure!(
                    bytes.len() <= LINE_LIMIT,
                    "Directory watch input exceeds its limit"
                );
                if bytes.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                let subscription: Subscription = serde_json::from_slice(&bytes)?;
                *incoming.lock().unwrap() = Some(subscription);
                let _ = wake.write(&[1]);
            }
            Ok(())
        })();
        if let Err(error) = result {
            eprintln!("Directory watch stopped: {error:#}");
        }
        close_input.store(true, Ordering::Release);
        let _ = wake.write(&[1]);
    });
    let mut monitor = Monitor::new(true);
    let mut id = 0;
    let mut dirty = BTreeSet::new();
    let mut flush = None;
    let mut poll_at = Instant::now() + POLL_INTERVAL;
    loop {
        if closed.load(Ordering::Acquire) || crate::command::CANCELLED.load(Ordering::Acquire) {
            return Ok(());
        }
        let subscription = latest.lock().unwrap().take();
        if let Some(subscription) = subscription {
            monitor.configure(&subscription)?;
            id = subscription.id;
            dirty.clear();
            flush = None;
            send(&Event::Ready {
                id,
                polling: monitor.polling(),
            })?;
            let paths = monitor.paths.keys().cloned().collect::<Vec<_>>();
            changed(id, monitor.check(paths))?;
            poll_at = Instant::now() + POLL_INTERVAL;
        }
        let now = Instant::now();
        if flush.is_some_and(|deadline| now >= deadline) {
            changed(id, monitor.check(std::mem::take(&mut dirty)))?;
            flush = None;
        }
        if monitor.polling() && now >= poll_at {
            changed(id, monitor.poll_changes())?;
            poll_at = Instant::now() + POLL_INTERVAL;
        }
        let deadline = flush
            .into_iter()
            .chain(monitor.polling().then_some(poll_at))
            .min();
        let timeout = deadline.map_or(-1, |deadline| {
            deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(i32::MAX as u128) as i32
        });
        let mut fds = [
            libc::pollfd {
                fd: control.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: monitor.native.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let result = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if result < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error.into());
        }
        if fds[0].revents != 0 {
            let mut bytes = [0; 128];
            while control.read(&mut bytes).is_ok_and(|n| n > 0) {}
        }
        if fds[1].revents != 0 {
            dirty.extend(monitor.notified()?);
            if !dirty.is_empty() {
                flush.get_or_insert(Instant::now() + DEBOUNCE);
            }
        }
    }
}
