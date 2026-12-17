//! Shared private input snapshots and process limits for desktop document decoders.
use anyhow::{Result, ensure};
use std::os::fd::{AsRawFd, FromRawFd};
use std::{io::Write, path::Path, process::Command};

/// Linux passes a sealed anonymous memory file, avoiding plaintext temporary
/// filesystem snapshots. The descriptor is released once the child acknowledges parsing it.
pub(crate) enum Snapshot {
    #[cfg(target_os = "linux")]
    Memory(std::fs::File),
    #[cfg(not(target_os = "linux"))]
    Private(tempfile::NamedTempFile),
}
impl Snapshot {
    pub(crate) fn new(bytes: &[u8]) -> Result<Self> {
        #[cfg(target_os = "linux")]
        {
            // SAFETY: the name is NUL terminated; a successful descriptor is
            // immediately transferred to its sole File owner.
            let fd = unsafe {
                libc::memfd_create(
                    c"rode-document".as_ptr(),
                    libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
                )
            };
            ensure!(
                fd >= 0,
                "Cannot create document memory snapshot: {}",
                std::io::Error::last_os_error()
            );
            let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
            file.write_all(bytes)?;
            // SAFETY: File owns a valid memfd, and this command accepts an
            // integer mask. Sealing makes the byte snapshot immutable.
            let sealed = unsafe {
                libc::fcntl(
                    file.as_raw_fd(),
                    libc::F_ADD_SEALS,
                    libc::F_SEAL_WRITE
                        | libc::F_SEAL_GROW
                        | libc::F_SEAL_SHRINK
                        | libc::F_SEAL_SEAL,
                )
            };
            ensure!(
                sealed == 0,
                "Cannot seal document memory snapshot: {}",
                std::io::Error::last_os_error()
            );
            Ok(Self::Memory(file))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let mut file = tempfile::Builder::new()
                .prefix("rode-document-")
                .tempfile()?;
            file.write_all(bytes)?;
            file.flush()?;
            Ok(Self::Private(file))
        }
    }
    pub(crate) fn path(&self) -> std::path::PathBuf {
        match self {
            #[cfg(target_os = "linux")]
            Self::Memory(file) => {
                format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd()).into()
            }
            #[cfg(not(target_os = "linux"))]
            Self::Private(file) => file.path().to_path_buf(),
        }
    }
}
pub(crate) fn desktop_executable() -> Result<std::path::PathBuf> {
    let executable = std::env::current_exe()?;
    // Cargo and the CI bundle place test executables in deps/ or tests/.
    // Their sibling editor implements the same private renderer entry point.
    if executable
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|n| n == "deps" || n == "tests")
    {
        return Ok(std::env::var_os("RODE_TEST_BINARY")
            .map(Into::into)
            .unwrap_or_else(|| executable.parent().unwrap().parent().unwrap().join("rode")));
    }
    rode_host_core::command::current_executable()
}

pub(crate) fn limit_process(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // Bound the decoder's address space in addition to pixels and pipe output.
    unsafe {
        command.pre_exec(|| {
            let limit = libc::rlimit {
                rlim_cur: 1024 * 1024 * 1024,
                rlim_max: 1024 * 1024 * 1024,
            };
            if libc::setrlimit(libc::RLIMIT_AS, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}
