//! Graceful allocator shutdown inside an owned PID namespace. Killing the
//! Bubblewrap monitor first destroys that namespace before salloc can release
//! the reservation. Stop the workload's leaves, allowing waiting allocators and
//! wrappers to finish normally; the session owner retains a bounded fallback.
use std::{
    fs::{self, File},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::fs::MetadataExt,
    },
};

const MAX_PROCESSES: usize = 128;

fn read(path: String) -> io::Result<String> {
    let mut value = String::new();
    File::open(path)?.take(8193).read_to_string(&mut value)?;
    if value.len() > 8192 {
        return Err(io::Error::other(
            "Allocator process metadata exceeds its limit",
        ));
    }
    Ok(value)
}

fn children(pid: u32) -> io::Result<Vec<u32>> {
    let value = read(format!("/proc/{pid}/task/{pid}/children"))?;
    let children = value
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()
        .map_err(io::Error::other)?;
    if children.len() > MAX_PROCESSES {
        return Err(io::Error::other("Too many allocator children"));
    }
    Ok(children)
}

fn pin(pid: u32) -> io::Result<OwnedFd> {
    // Pin signals to this process rather than a potentially reused numeric PID.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

fn signal(fd: &OwnedFd, signal: i32) -> io::Result<()> {
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            signal,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn namespace(pid: u32, owner: &OwnedFd) -> io::Result<File> {
    let namespace = File::open(format!("/proc/{pid}/ns/pid"))?;
    // A pidfd survives exit but does not reserve the numeric PID. Validate it
    // after the /proc lookup, so a reaped init cannot admit a replacement's
    // namespace. Signal zero checks identity/permission without delivering one.
    signal(owner, 0)?;
    Ok(namespace)
}

fn parent(pid: u32) -> io::Result<(u32, u32)> {
    let status = read(format!("/proc/{pid}/status"))?;
    let field = |key| status.lines().find_map(|line| line.strip_prefix(key));
    let parent = field("PPid:").and_then(|v| v.trim().parse().ok());
    let local = field("NSpid:").and_then(|v| v.split_whitespace().last()?.parse().ok());
    parent
        .zip(local)
        .ok_or_else(|| io::Error::other("Missing allocator process identity"))
}

/// Called while the session's spawning worker still owns the unreaped leader.
/// Return false if this is not an inspectable private PID namespace. All signals
/// use pidfds and stay inside its pinned namespace, never the caller's namespace.
pub(super) fn allocation(leader: u32) -> bool {
    let Ok((_namespace, leaves)) = leaves(leader) else {
        return false;
    };
    if leaves.is_empty() {
        return false;
    }
    let mut signalled = false;
    for fd in leaves {
        let result = signal(&fd, libc::SIGTERM);
        signalled |=
            result.is_ok() || result.is_err_and(|error| error.raw_os_error() == Some(libc::ESRCH));
    }
    signalled
}

fn leaves(leader: u32) -> io::Result<(File, Vec<OwnedFd>)> {
    let outer = fs::metadata(format!("/proc/{leader}/ns/pid"))?;
    for init in children(leader)? {
        let init_handle = pin(init)?;
        if parent(init)? != (leader, 1) {
            continue;
        }
        // Retaining the namespace descriptor prevents its identity being reused
        // while walking or signalling descendants, even if init exits meanwhile.
        let namespace_file = namespace(init, &init_handle)?;
        let namespace = namespace_file.metadata()?;
        if (namespace.dev(), namespace.ino()) == (outer.dev(), outer.ino()) {
            continue;
        }
        let mut pending = vec![(init, children(init)?)];
        let mut leaves = Vec::new();
        let mut visited = 0;
        while let Some((owner, children)) = pending.pop() {
            for child in children {
                visited += 1;
                if visited > MAX_PROCESSES {
                    return Err(io::Error::other("Allocator process tree exceeds its limit"));
                }
                let fd = pin(child)?;
                let identity = fs::metadata(format!("/proc/{child}/ns/pid"))?;
                if parent(child)?.0 != owner
                    || (identity.dev(), identity.ino()) != (namespace.dev(), namespace.ino())
                {
                    return Err(io::Error::other("Allocator process identity changed"));
                }
                let descendants = self::children(child)?;
                if descendants.is_empty() {
                    leaves.push(fd);
                } else {
                    pending.push((child, descendants));
                }
            }
        }
        return Ok((namespace_file, leaves));
    }
    Err(io::Error::other("No owned allocator PID namespace"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaped_owner_cannot_validate_a_replacement_process_namespace() {
        let current = std::process::id();
        let owner = pin(current).unwrap();
        assert!(namespace(current, &owner).is_ok());

        let mut child = std::process::Command::new("/bin/true").spawn().unwrap();
        let retired = pin(child.id()).unwrap();
        child.wait().unwrap();
        // Model /proc resolving a replacement after init was reaped. There is
        // no need to force kernel PID reuse: the live replacement is ourselves.
        assert_eq!(
            namespace(current, &retired).unwrap_err().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
}
