//! A headless, per-user PTY and coding-agent service. GUI clients may disconnect
//! without ending work retained by its lifetime policy. Control uses same-user Unix sockets;
//! A host-owned capability protects control on Landlock ABI 4/5;
//! Linux abstract sockets additionally enforce ABI 6's IPC-domain boundary.
//!
//! Control requests use tagged JSON. Attachments use a separate framed stream
//! for terminal bytes, resize and lifetime updates. A session owns the PTY and
//! spawning thread; views own only attachments. Nonpersistent shells end after
//! their last view closes, while persistent shells survive disconnection.
//! Creation and idle shutdown share synchronization so an empty service cannot
//! race a newly accepted shell. Never unlink the stable service lock file.
//!
//! # Design decisions
//!
//! PTYs belong to a small headless host process because a GUI or SSH attachment
//! cannot own a shell that must survive its own exit. A native service removes
//! the tmux/screen prerequisite and lets multiple editor windows share views.
//! The cost is a separate helper deployment and a protocol/lifetime contract.
//! An owner-only Unix socket keeps this local to the host's user account without
//! adding an application network listener or a system-wide service.
//!
//! Persistence is a property of the session, not a particular window: closing
//! one of several views must not end another view's shell. Explicit termination
//! and last-view cleanup therefore differ. Clients use a single private runtime
//! directory and require the current protocol before dispatching any operation.
//!
//! Agent controllers share this host lifetime but use a single controlling view
//! rather than PTY-style shared input. Their complete protocol/history state
//! comes from `rode-agent-core`, keeping remote helpers independent of the GUI.
//! Pending questions wait without a view; persistence never broadens policy.
//!
//! `protocol` defines the shared wire schema; `framing` owns bounded socket
//! encoding, and `runtime_directory` owns protected host artifacts. This root
//! exposes the shared API. `server` owns authenticated admission and dispatch;
//! `terminal` owns PTY processes and attachments. `control` owns
//! authenticated client connections and the shared service startup/retry rules.
//! Agent/runtime controllers and stdin attachment cleanup live in their
//! corresponding private modules.
#![warn(missing_docs)]
use anyhow::{Context, Result, bail, ensure};
use portable_pty::{CommandBuilder, MasterPty, PtySize};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs::{self, File},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            fs::MetadataExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod agents;
mod attachment;
mod control;
#[cfg(target_os = "linux")]
pub mod control_auth;
mod entry;
mod framing;
mod inference;
mod protocol;
mod runtime_directory;
mod runtimes;
mod terminal_output;
#[cfg(target_os = "linux")]
mod terminal_stop;
pub mod tunnels;

pub use control::{Launcher, connect_control, request};
pub use entry::{cli, helper_main};
mod server;
mod service_log;
mod terminal;
use framing::{frame, read_frame, recv_json, send_json};
pub use protocol::{Info, PROTOCOL, Request, Response};
pub use runtime_directory::directory;
use runtime_directory::{private_directory, private_listener, runtime_path};
pub use server::serve;
pub use terminal::attach;

/// Relaunch this running image, including after a Linux upgrade unlinks it.
/// A parent-qualified proc path also works when a PTY launcher forks first.
pub fn current_executable() -> Result<PathBuf> {
    let path = std::env::current_exe().context("Cannot locate the running executable")?;
    #[cfg(target_os = "linux")]
    {
        let running = PathBuf::from(format!("/proc/{}/exe", std::process::id()));
        let image = fs::metadata(&running)?;
        if !fs::metadata(&path)
            .is_ok_and(|file| file.dev() == image.dev() && file.ino() == image.ino())
        {
            return Ok(running);
        }
    }
    Ok(path)
}

#[cfg(all(test, target_os = "linux"))]
mod control_tests;

fn valid_id(id: &str) -> bool {
    id.len() == 34 && id.starts_with("s-") && id[2..].bytes().all(|b| b.is_ascii_hexdigit())
}
fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 64 && !name.chars().any(char::is_control)
}
/// Generate a random opaque terminal identifier from the host's entropy source.
pub fn new_id() -> Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!(
        "s-{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ))
}

/// Write one bounded native stream frame, including terminal input and resize.
pub fn write_stream(output: &mut impl Write, kind: u8, bytes: &[u8]) -> Result<()> {
    frame(output, kind, bytes)
}

/// Read a bounded native stream frame (input, output, size, or exit).
pub fn read_stream(input: &mut impl Read) -> Result<(u8, Vec<u8>)> {
    read_frame(input)
}

/// Keep native GUI streams framed even if attaching fails before its first page.
pub fn report_error(args: &[String], error: &anyhow::Error) {
    if args.iter().any(|arg| arg == "--framed") {
        if let Ok(output) = rode_host_core::connection::Output::stdout() {
            let _ = frame(
                &mut output.with_timeout(Duration::from_secs(1)),
                b'X',
                format!("\r\n[terminal attach failed: {error:#}]\r\n").as_bytes(),
            );
        }
    } else if let Ok(output) = rode_host_core::connection::Output::stderr() {
        let _ = writeln!(output.with_timeout(Duration::from_secs(1)), "{error:#}");
    }
}

/// Project policy to persistent-service request conversion.
pub mod workspace;

/// Native connection-owned host RPC composition.
pub mod host;
