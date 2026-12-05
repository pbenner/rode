//! Literal quoting, executable resolution and bounded host-process capture.
//!
//! This runner serves local helpers and remote transport commands. Keep errors
//! tied to the actual executable, preserve binary stdout, and bound stderr
//! independently; only the caller knows whether a missing tool is OpenSSH.
use anyhow::{Result, bail};
use std::{
    io::Read,
    path::PathBuf,
    process::{Command, Output as ProcessOutput},
    sync::atomic::AtomicBool,
    time::Duration,
};
mod arguments;
pub(crate) mod capture;
mod tool;
pub use arguments::{compact_pty, from_argv};
pub(crate) use tool::OUTPUT_LIMIT;
pub use tool::{Output, run, run_controlled, run_controlled_limited, run_controlled_stream};
/// Quote one argument for a POSIX remote shell, including embedded single quotes.
pub fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

/// Run a transient helper in a new session, draining pipes concurrently with the
/// default 64 MiB stdout bound. Stop its owned group before returning on success
/// or error; retained jobs require a separate persistent-service owner.
pub fn run_bounded(command: Command, input: Vec<u8>, timeout: Duration) -> Result<Vec<u8>> {
    run_bounded_limited(command, input, timeout, 64 * 1024 * 1024)
}

/// Run a host command with a caller-specific stdout cap, enforced while reading.
/// Stderr has an independent 64 KiB limit; overflow fails instead of truncating.
/// Binary stdout is preserved, and completion stops the owned process group.
pub fn run_bounded_limited(
    command: Command,
    input: Vec<u8>,
    timeout: Duration,
    output_limit: usize,
) -> Result<Vec<u8>> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = capture_bounded(
        command,
        std::io::Cursor::new(input),
        timeout,
        &AtomicBool::new(false),
        output_limit,
    )?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        if !detail.trim().is_empty() {
            bail!("{}", detail.trim());
        }
        bail!("{program} failed ({})", output.status);
    }
    Ok(output.stdout)
}

/// Capture a transient command's binary stdout, stderr and exit status.
/// Reads input concurrently, honors cancellation and enforces the selected
/// stdout budget plus a separate 64 KiB stderr budget. The owned process group
/// is stopped before reaping on success or error. A nonzero exit is returned in
/// the output so callers can interpret tool-specific diagnostics.
pub fn capture_bounded(
    command: Command,
    input: impl Read + Send + 'static,
    timeout: Duration,
    cancel: &AtomicBool,
    output_limit: usize,
) -> Result<ProcessOutput> {
    capture::run(
        command,
        input,
        timeout,
        cancel,
        false,
        capture::Limits {
            stdout: output_limit as u64,
            stderr: 64 * 1024,
        },
        Duration::ZERO,
    )
}

/// Detach an owned child group from the caller’s controlling terminal.
pub fn new_session(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // The post-fork hook only calls the async-signal-safe setsid syscall and
    // captures errno on failure; it does not allocate or acquire Rust locks.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Apply the child's soft and hard per-file byte limit before execution.
/// The post-fork hook captures only the numeric limit and calls `setrlimit`;
/// output-capture budgets and renderer shutdown grace remain caller decisions.
pub fn limit_file_size(command: &mut Command, bytes: libc::rlim_t) {
    use std::os::unix::process::CommandExt;
    unsafe {
        command.pre_exec(move || {
            let limit = libc::rlimit {
                rlim_cur: bytes,
                rlim_max: bytes,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Pin the running executable across replacement.
pub fn current_executable() -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        Ok(PathBuf::from(format!("/proc/{}/exe", std::process::id())))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(std::env::current_exe()?)
    }
}
/// Generate a random opaque terminal identifier from the host's entropy source.
pub fn new_id() -> Result<String> {
    let mut bytes = [0; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!(
        "s-{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ))
}
/// Resolve an explicit program path while retaining bare names for the child's
/// `PATH` lookup. This does not search for or pin an executable identity.
pub fn program_argument(root: &std::path::Path, program: &str) -> String {
    if program.contains('/') || program.starts_with('~') {
        crate::paths::resolve(root, program)
            .to_string_lossy()
            .into_owned()
    } else {
        program.into()
    }
}

/// Resolve executable identity on the execution host, including `PATH` search
/// and the per-user executable fallback, without invoking a shell.
pub fn resolve_program(root: &std::path::Path, program: &str) -> PathBuf {
    if program.contains('/') || program.starts_with('~') {
        crate::paths::resolve(root, program)
    } else {
        // Relative/empty PATH entries are relative to the child's working
        // directory, not this broker's current directory. Return an absolute
        // identity so native file tools protect the same executable we launch.
        std::env::var_os("PATH")
            .and_then(|paths| {
                use std::os::unix::fs::PermissionsExt;
                std::env::split_paths(&paths)
                    .map(|directory| {
                        let directory = if directory.is_absolute() {
                            directory
                        } else {
                            root.join(directory)
                        };
                        directory.join(program)
                    })
                    .find(|candidate| {
                        candidate.metadata().is_ok_and(|metadata| {
                            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
                        })
                    })
            })
            .or_else(|| {
                let local = crate::files::expand_home("~/.local/bin").join(program);
                local.is_file().then_some(local)
            })
            .unwrap_or_else(|| PathBuf::from(program))
    }
}

/// Translate a sandbox path back to its host path through RODE's captured bind
/// policy, preserving protection for executable and configuration mount aliases.
/// Longest destination wins; arguments after the policy delimiter are not mounts.
pub fn sandbox_host_path(program: &std::path::Path, prefix: &[String]) -> PathBuf {
    let mut result = program.to_owned();
    let mut specificity = 0;
    for (flag, source, destination) in sandbox_options(prefix) {
        if !matches!(flag, "--bind" | "--ro-bind") {
            continue;
        }
        let destination = std::path::Path::new(destination);
        if let Ok(suffix) = program.strip_prefix(destination) {
            let depth = destination.components().count();
            if depth >= specificity {
                result = if suffix.as_os_str().is_empty() {
                    PathBuf::from(source)
                } else {
                    std::path::Path::new(source).join(suffix)
                };
                specificity = depth;
            }
        }
    }
    result
}

/// Last literal environment override in RODE's captured sandbox policy.
/// Option values and the command following `--` never become policy flags.
pub fn sandbox_variable<'a>(prefix: &'a [String], name: &str) -> Option<&'a str> {
    sandbox_options(prefix)
        .filter_map(|(flag, key, value)| (flag == "--setenv" && key == name).then_some(value))
        .last()
}

/// Whether writes to this path reach an explicitly writable host mount. This
/// preflight prevents account setup from saving credentials only in a tmpfs.
/// The sandbox launcher remains responsible for enforcing the actual policy.
pub fn sandbox_persists_writes(path: &std::path::Path, prefix: &[String]) -> bool {
    sandbox_options(prefix)
        .filter(|(flag, _, _)| matches!(*flag, "--bind" | "--ro-bind" | "--tmpfs" | "--rode-deny"))
        .filter_map(|(flag, _, destination)| {
            let destination = std::path::Path::new(destination);
            path.starts_with(destination)
                .then_some((destination.components().count(), flag == "--bind"))
        })
        .max_by_key(|(depth, _)| *depth)
        .is_some_and(|(_, writable)| writable)
}

fn sandbox_options(prefix: &[String]) -> impl Iterator<Item = (&str, &str, &str)> {
    let mut args = prefix.iter().skip(1);
    std::iter::from_fn(move || {
        loop {
            let flag = args.next()?.as_str();
            match flag {
                "--" => return None,
                "--bind" | "--ro-bind" | "--setenv" => {
                    return Some((flag, args.next()?.as_str(), args.next()?.as_str()));
                }
                "--tmpfs" | "--rode-deny" => {
                    return Some((flag, "", args.next()?.as_str()));
                }
                "--proc" | "--dev" | "--dir" | "--chdir" | "--rode-home" => {
                    args.next()?;
                }
                _ => {}
            }
        }
    })
}

/// Set only by a transient helper when its owning input channel closes.
pub static CANCELLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
mod capture_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_storage_must_be_a_persistent_writable_mount() {
        let prefix = [
            "bwrap",
            "--ro-bind",
            "/",
            "/",
            "--tmpfs",
            "/home",
            "--bind",
            "/state",
            "/home/me/.codex",
            "--ro-bind",
            "/readonly",
            "/home/me/.codex/readonly",
            "--tmpfs",
            "/home/me/.codex/temporary",
            "--rode-deny",
            "/home/me/.codex/denied",
            "--setenv",
            "LABEL",
            "--bind",
            "--",
            "--bind",
            "/",
            "/",
        ]
        .map(String::from);
        for path in ["/home/me/.codex", "/home/me/.codex/auth.json"] {
            assert!(
                sandbox_persists_writes(std::path::Path::new(path), &prefix),
                "{path}"
            );
        }
        for path in [
            "/home/me/.claude",
            "/home/me/.codex-other",
            "/etc",
            "/home/me/.codex/readonly/auth",
            "/home/me/.codex/temporary/auth",
            "/home/me/.codex/denied/auth",
        ] {
            assert!(
                !sandbox_persists_writes(std::path::Path::new(path), &prefix),
                "{path}"
            );
        }
        for flag in ["--ro-bind", "--bind"] {
            let prefix = [
                "bwrap", "--bind", "/old", "/state", flag, "/new", "/state", "--",
            ]
            .map(String::from);
            assert_eq!(
                sandbox_persists_writes(std::path::Path::new("/state/auth"), &prefix),
                flag == "--bind"
            );
        }
    }

    #[test]
    fn host_command_failures_identify_the_executable_and_keep_silent_exits_informative() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing-helper");
        let error =
            run_bounded(Command::new(&missing), vec![], Duration::from_secs(5)).unwrap_err();
        assert!(error.to_string().contains(missing.to_str().unwrap()));
        assert!(!error.to_string().contains("OpenSSH"));

        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 7"]);
        let error = run_bounded(command, vec![], Duration::from_secs(5)).unwrap_err();
        assert!(error.to_string().contains("/bin/sh"));
        assert!(error.to_string().contains("7"));

        let mut command = Command::new("/bin/sh");
        command.args(["-c", "printf 'setup failed\\n' >&2; exit 1"]);
        let error = run_bounded(command, vec![], Duration::from_secs(5)).unwrap_err();
        assert_eq!(error.to_string(), "setup failed");
    }

    #[test]
    fn small_ssh_output_limits_preserve_binary_data_and_reject_overflow() {
        let data = vec![0, 255, 10, 42];
        for limit in [data.len(), usize::MAX] {
            let output = run_bounded_limited(
                Command::new("/bin/cat"),
                data.clone(),
                Duration::from_secs(5),
                limit,
            )
            .unwrap();
            assert_eq!(output, data);
        }
        let error = run_bounded_limited(Command::new("/bin/cat"), data, Duration::from_secs(5), 3)
            .unwrap_err();
        assert!(error.to_string().contains("size limit"), "{error:#}");
    }
    #[test]
    fn executable_identity_uses_the_most_specific_host_mount_without_parsing_command_arguments() {
        let prefix = [
            "bwrap",
            "--ro-bind",
            "/bundle",
            "/tools",
            "--ro-bind",
            "/project/active",
            "/tools/agent",
            "--setenv",
            "LABEL",
            "--bind",
            "--setenv",
            "HOME",
            "/first",
            "--setenv",
            "HOME",
            "/captured",
            "--",
            "--bind",
            "/wrong",
            "/tools/agent",
            "--setenv",
            "HOME",
            "/wrong",
        ]
        .map(String::from);
        assert_eq!(
            sandbox_host_path(std::path::Path::new("/tools/agent/codex"), &prefix),
            PathBuf::from("/project/active/codex")
        );
        assert_eq!(
            sandbox_host_path(std::path::Path::new("/tools/helper"), &prefix),
            PathBuf::from("/bundle/helper")
        );
        assert_eq!(
            sandbox_host_path(std::path::Path::new("/tools-other/codex"), &prefix),
            PathBuf::from("/tools-other/codex")
        );
        assert_eq!(
            sandbox_host_path(std::path::Path::new("/tools/agent"), &prefix).as_os_str(),
            std::ffi::OsStr::new("/project/active")
        );
        assert_eq!(sandbox_variable(&prefix, "HOME"), Some("/captured"));
        assert_eq!(sandbox_variable(&prefix, "LABEL"), Some("--bind"));
        assert_eq!(sandbox_variable(&prefix, "CODEX_HOME"), None);
    }
}
