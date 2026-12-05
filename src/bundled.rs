//! Pinned native agent runtime discovery and on-demand SSH deployment.
//!
//! # Design decisions
//!
//! Managed Codex and Claude runtimes use native upstream executables without
//! Node.js, npm or VS Code requirements. Protected manifests select a pinned
//! version independently of editor updates. Explicit per-user preparation or a
//! trusted installed bundle is the trust boundary;
//! manifest checksums detect damaged assets, not a malicious package publisher.
//! Pins and notices are build inputs. Only the explicit user-runtime installer
//! downloads executables; discovery, startup and chat never fetch updates.
//! Discovery, hashing and transfer run in the existing process worker. Remote copies
//! are immutable, versioned and published atomically under an owned cache lock.
//! Only the verified tool directory is mounted read-only into an active sandbox;
//! project grants, credentials, model servers and inference remain independent.

#[cfg(test)]
use crate::project;
use crate::{files, sandbox, ssh};
use anyhow::{Context, Result, bail, ensure};
use rode_host_core::runtime_cache::pins::{Notice, Target, valid_sha256, validate_version};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub(crate) use rode_host_core::runtime_cache::pins::Kind;
const PIN: &str = include_str!("../packaging/codex.json");
const CLAUDE_PIN: &str = include_str!("../packaging/claude.json");
pub(crate) mod install;

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    runtime: Kind,
    version: String,
    targets: BTreeMap<String, Target>,
    notices: Vec<Notice>,
}

struct Release {
    raw: String,
    manifest: Manifest,
}

struct Bundle {
    directory: PathBuf,
    release: Arc<Release>,
}

impl Release {
    fn parse(raw: String) -> Result<Self> {
        ensure!(
            raw.len() <= 32 * 1024,
            "runtime manifest exceeds its size limit"
        );
        let manifest: Manifest = serde_json::from_str(&raw)?;
        validate_version(&manifest.version)?;
        ensure!(
            !manifest.targets.is_empty() && manifest.targets.len() <= 16,
            "Invalid runtime target count"
        );
        for (architecture, target) in &manifest.targets {
            ensure!(
                !architecture.is_empty()
                    && architecture.len() <= 32
                    && architecture
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
                "Invalid runtime architecture"
            );
            target.validate(manifest.runtime)?;
        }

        ensure!(
            !manifest.notices.is_empty() && manifest.notices.len() <= 32,
            "Invalid runtime notice count"
        );
        let mut names = BTreeSet::new();
        for notice in &manifest.notices {
            ensure!(
                notice.file.len() <= 128
                    && Path::new(&notice.file).file_name().and_then(|n| n.to_str())
                        == Some(notice.file.as_str())
                    && !matches!(
                        notice.file.as_str(),
                        "codex"
                            | "claude-agent-acp"
                            | "claude"
                            | "codex-code-mode-host"
                            | "codex-exec-server"
                            | "manifest.json"
                            | "."
                            | ".."
                    )
                    && names.insert(&notice.file)
                    && valid_sha256(&notice.sha256),
                "Invalid runtime notice pin"
            );
        }
        Ok(Self { raw, manifest })
    }
}

fn embedded(runtime: Kind) -> &'static Arc<Release> {
    static CODEX: OnceLock<Arc<Release>> = OnceLock::new();
    static CLAUDE: OnceLock<Arc<Release>> = OnceLock::new();
    let (value, pin) = match runtime {
        Kind::Codex => (&CODEX, PIN),
        Kind::Claude => (&CLAUDE, CLAUDE_PIN),
    };
    value.get_or_init(|| Arc::new(Release::parse(pin.into()).expect("embedded runtime manifest")))
}

fn protected(metadata: &fs::Metadata) -> bool {
    metadata.permissions().mode() & 0o022 == 0
        && (metadata.uid() == 0 || metadata.uid() == unsafe { libc::geteuid() })
}

/// The runtime selector is bounded data from a trusted installation,
/// never a URL, executable probe or project-provided configuration file.
fn read_release(directory: &Path) -> Result<Arc<Release>> {
    rode_host_core::paths::trusted_ancestors(directory)
        .context("Unsafe runtime directory ancestors")?;
    let metadata = fs::symlink_metadata(directory)?;
    ensure!(
        metadata.is_dir() && protected(&metadata),
        "Unsafe runtime directory"
    );
    // The shared config reader intentionally follows symlinks. Runtime pins
    // must not: reject the final symlink atomically when opening, then check
    // type/ownership/permissions on that same descriptor. NONBLOCK prevents a
    // substituted FIFO from waiting for a peer before its type is checked.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(directory.join("manifest.json"))
        .context("Cannot safely open runtime manifest")?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && protected(&metadata),
        "Unsafe runtime manifest"
    );
    let mut raw = String::new();
    file.take(32 * 1024 + 1).read_to_string(&mut raw)?;
    Ok(Arc::new(Release::parse(raw)?))
}

fn hash(path: &Path, limit: u64, cancel: &AtomicBool) -> Result<String> {
    let file = crate::persistence::open_regular(path, false)?;
    ensure!(
        file.metadata()?.len() <= limit,
        "Bundled runtime file exceeds its size limit"
    );
    let mut input = file.take(limit + 1);
    let mut digest = Sha256::new();
    let mut total = 0;
    let mut block = [0; 64 * 1024];
    loop {
        ensure!(
            !cancel.load(Ordering::Acquire),
            "runtime preparation cancelled"
        );
        let count = input.read(&mut block)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        ensure!(
            total <= limit,
            "Bundled runtime file grew beyond its size limit"
        );
        digest.update(&block[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn incomplete_pin(release: &Release, target: &Target) -> bool {
    release.manifest.runtime == Kind::Codex
        && release.manifest.version == embedded(release.manifest.runtime).manifest.version
        && embedded(release.manifest.runtime)
            .manifest
            .targets
            .values()
            .any(|pin| {
                pin.sha256 == target.sha256
                    && !pin
                        .helpers
                        .keys()
                        .all(|name| target.helpers.contains_key(name))
            })
}
fn verify(directory: &Path, release: &Release, target: &Target, cancel: &AtomicBool) -> Result<()> {
    ensure!(
        !incomplete_pin(release, target),
        "This Codex runtime is missing required helper executables. Click Install Codex to repair it, then start a new chat"
    );
    verify_files(directory, release, target, cancel, false)
}

/// Explicit repair may fill missing helpers, but must preserve every existing
/// verified executable. Unknown, changed or unsafe files remain a hard error.
fn verify_files(
    directory: &Path,
    release: &Release,
    target: &Target,
    cancel: &AtomicBool,
    repair: bool,
) -> Result<()> {
    rode_host_core::paths::trusted_ancestors(directory)
        .context("Unsafe runtime bundle directory ancestors")?;
    let metadata = fs::symlink_metadata(directory)?;
    ensure!(
        metadata.is_dir() && protected(&metadata),
        "runtime bundle must be a protected directory, not a symlink"
    );
    let expected: BTreeSet<_> = release
        .manifest
        .notices
        .iter()
        .map(|n| n.file.as_str())
        .chain([release.manifest.runtime.program(), "manifest.json"])
        .chain(target.helpers.keys().map(String::as_str))
        .collect();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        ensure!(
            expected.contains(entry.file_name().to_string_lossy().as_ref()),
            "Unexpected file in the runtime bundle"
        );
        let metadata = entry.metadata()?;
        ensure!(
            !entry.file_type()?.is_symlink() && metadata.is_file() && protected(&metadata),
            "runtime bundle contains an unsafe file"
        );
    }
    if repair {
        let previous = read_release(directory)?;
        ensure!(
            previous.manifest.runtime == release.manifest.runtime
                && previous.manifest.version == release.manifest.version
                && previous
                    .manifest
                    .targets
                    .values()
                    .any(|pin| pin.size == target.size && pin.sha256 == target.sha256)
                && previous
                    .manifest
                    .notices
                    .iter()
                    .map(|n| (&n.file, &n.sha256))
                    .collect::<BTreeSet<_>>()
                    == release
                        .manifest
                        .notices
                        .iter()
                        .map(|n| (&n.file, &n.sha256))
                        .collect(),
            "Existing runtime differs from this release; refusing to replace it"
        );
    } else {
        ensure!(
            crate::persistence::read(&directory.join("manifest.json"), release.raw.len())?
                .as_deref()
                == Some(release.raw.as_bytes()),
            "runtime bundle manifest does not match its runtime selector"
        );
    }
    for (name, size, digest) in target.artifacts(release.manifest.runtime) {
        let binary = directory.join(name);
        if repair
            && name != release.manifest.runtime.program()
            && fs::symlink_metadata(&binary)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            continue;
        }
        ensure!(
            binary
                .metadata()
                .with_context(|| format!(
                    "Missing runtime executable {name}. Use the chat panel’s Install action to repair it"
                ))?
                .permissions()
                .mode()
                & 0o111
                != 0,
            "Bundled runtime executable is not executable: {name}"
        );
        ensure!(
            binary.metadata()?.len() == size && hash(&binary, size, cancel)? == digest,
            "Bundled runtime failed its pinned size/SHA-256 check: {name}"
        );
    }
    for notice in &release.manifest.notices {
        ensure!(
            hash(&directory.join(&notice.file), 1024 * 1024, cancel)? == notice.sha256,
            "Bundled runtime notice failed its SHA-256 check: {}",
            notice.file
        );
    }
    Ok(())
}

/// Retain portable/source layouts while allowing Cargo-installed or copied editors
/// to use independently installed runtimes. Ignore relative XDG/HOME values so an
/// arbitrary working directory cannot become an executable-discovery location.
fn user_runtime_root(
    runtime: Kind,
    data_home: Option<&Path>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    data_home
        .filter(|p| p.is_absolute())
        .map(Path::to_path_buf)
        .or_else(|| {
            home.filter(|p| p.is_absolute())
                .map(|p| p.join(".local/share"))
        })
        .map(|data| data.join("rode").join(runtime.id()))
}

fn runtime_roots(
    runtime: Kind,
    bin: &Path,
    data_home: Option<&Path>,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots = vec![
        bin.join(format!("rode-{}", runtime.id())),
        bin.join("../lib/rode").join(runtime.id()),
        bin.join("..").join(runtime.id()),
    ];
    if let Some(root) = user_runtime_root(runtime, data_home, home) {
        roots.push(root);
    }
    roots.push(PathBuf::from("/usr/lib/rode").join(runtime.id()));
    roots
}

fn find(runtime: Kind, architecture: &str, cancel: &AtomicBool) -> Result<Option<Bundle>> {
    if let Some(path) = std::env::var_os(runtime.bundle_env()) {
        let directory = PathBuf::from(path);
        let release = read_release(&directory)?;
        ensure!(
            release.manifest.runtime == runtime,
            "Runtime override contains a different agent"
        );
        let Some(target) = release.manifest.targets.get(architecture) else {
            return Ok(None);
        };
        verify(&directory, &release, target, cancel)?;
        return Ok(Some(Bundle {
            directory: directory.canonicalize()?,
            release,
        }));
    }
    let exe = std::env::current_exe()?;
    let mut bin = exe
        .parent()
        .context("Cannot find RODE's binary directory")?;
    if bin.file_name().is_some_and(|n| n == "deps") {
        bin = bin.parent().context("Missing Cargo profile directory")?;
    }
    let data_home = std::env::var_os("XDG_DATA_HOME");
    let home = std::env::var_os("HOME");
    let mut incomplete = None;
    for base in runtime_roots(
        runtime,
        bin,
        data_home.as_deref().map(Path::new),
        home.as_deref().map(Path::new),
    ) {
        let release = if base.join("manifest.json").try_exists()? {
            read_release(&base)?
        } else {
            embedded(runtime).clone()
        };
        ensure!(
            release.manifest.runtime == runtime,
            "Runtime selector contains a different agent"
        );
        // A missing upstream target affects only this agent. Installed/custom agents
        // and all other editor features remain available on that architecture.
        let Some(target) = release.manifest.targets.get(architecture) else {
            continue;
        };
        let path = base.join(&release.manifest.version).join(architecture);
        if path.try_exists()? {
            // A verified user repair must remain reachable when an older
            // portable/package selector still describes the main-only layout.
            // All other verification failures retain their fail-closed behavior.
            if incomplete_pin(&release, target) {
                incomplete = Some(path);
                continue;
            }
            verify(&path, &release, target, cancel)
                .with_context(|| format!("Cannot use Codex bundle {}", path.display()))?;
            return Ok(Some(Bundle {
                directory: path.canonicalize()?,
                release,
            }));
        }
    }
    if let Some(path) = incomplete {
        bail!(
            "Codex runtime {} is missing required helper executables. Click Install Codex to repair it, then start a new chat",
            path.display()
        );
    }
    Ok(None)
}

fn installed(runtime: Kind) -> Option<PathBuf> {
    sandbox::find_program(runtime.program()).or_else(|| {
        let path = files::expand_home(&format!("~/.local/bin/{}", runtime.program()));
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
            .then_some(path)
    })
}

fn mounted_program(
    runtime: Kind,
    directory: &Path,
    plan: &sandbox::Plan,
) -> Result<(String, Vec<String>)> {
    let mut prefix = plan.prefix.clone();
    if !plan.active {
        return Ok((
            directory.join(runtime.program()).to_string_lossy().into(),
            prefix,
        ));
    }
    ensure!(
        prefix.pop().as_deref() == Some("--"),
        "Invalid sandbox plan"
    );
    let destination = plan.helper_destination(directory, &format!("/rode-{}", runtime.id()));
    prefix.extend([
        "--ro-bind".into(),
        directory.to_string_lossy().into(),
        destination.clone(),
        "--".into(),
    ]);
    Ok((format!("{destination}/{}", runtime.program()), prefix))
}

// The complete verified runtime is streamed under pipe backpressure; no archive
// parser or desktop credentials are sent to the SSH host.
struct RuntimeInput(std::collections::VecDeque<fs::File>);
impl Read for RuntimeInput {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        while let Some(file) = self.0.front_mut() {
            let count = file.read(buffer)?;
            if count != 0 {
                return Ok(count);
            }
            self.0.pop_front();
        }
        Ok(0)
    }
}

pub(crate) fn remote_call(
    remote: &ssh::Remote,
    spec: &serde_json::Value,
    input: impl Read + Send + 'static,
    cancel: &AtomicBool,
) -> Result<serde_json::Value> {
    ensure!(
        remote.connected(),
        "SSH is offline. Reconnect before preparing the agent runtime"
    );
    let data = serde_json::to_string(spec)?;
    ensure!(
        data.len() < 96 * 1024,
        "the agent runtime deployment metadata exceeds its limit"
    );
    let mut command = Command::new(remote.client_program());
    command.args(remote.channel_args(false)).arg(format!(
        "exec {} --runtime-cache",
        ssh::quote(&remote.native.client(remote)?.executable)
    ));
    let mut prelude = data.into_bytes();
    prelude.push(b'\n');
    let output = rode_host_core::command::run_controlled_stream(
        command,
        std::io::Cursor::new(prelude).chain(input),
        Duration::from_secs(180),
        cancel,
        false,
        64 * 1024,
        Duration::ZERO,
    )?
    .checked()?;
    let reply: serde_json::Value =
        serde_json::from_str(&output).context("Invalid runtime deployment reply")?;
    if spec["runtime"] == "claude" {
        ensure!(
            reply["runtime"] == "claude",
            "The SSH host helper needs updating for Claude runtime setup; reconnect with the current RODE version"
        );
    }
    Ok(reply)
}

/// Check runtime availability from a worker without installing or starting an agent.
pub(crate) fn available(
    runtime: Kind,
    executable: &str,
    remote: Option<&ssh::Remote>,
    cancel: &AtomicBool,
) -> Result<bool> {
    if !matches!(executable.trim(), "" | "auto") && executable.trim() != runtime.program() {
        if let Some(remote) = remote {
            let host = remote_call(
                remote,
                &serde_json::json!({"action":"host", "runtime":runtime, "program":executable.trim()}),
                std::io::empty(),
                cancel,
            )?;
            return Ok(host["installed"].is_string());
        }
        let path = files::expand_home(executable.trim());
        return Ok(sandbox::find_program(executable.trim()).is_some()
            || path
                .metadata()
                .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0));
    }
    if let Some(remote) = remote {
        let host = remote_call(
            remote,
            &serde_json::json!({"action":"host", "runtime":runtime}),
            std::io::empty(),
            cancel,
        )?;
        let architecture = host["architecture"]
            .as_str()
            .context("Missing remote architecture")?;
        if host["platform"] != "linux" {
            return Ok(host["installed"].is_string());
        }
        let bundle = find(runtime, architecture, cancel)?;
        let release = bundle
            .as_ref()
            .map(|bundle| &bundle.release)
            .unwrap_or(embedded(runtime));
        if !release.manifest.targets.contains_key(architecture) {
            return Ok(host["installed"].is_string());
        }
        let mut spec: serde_json::Value = serde_json::from_str(&release.raw)?;
        spec["action"] = "probe".into();
        let result = remote_call(remote, &spec, std::io::empty(), cancel)?;
        return Ok(bundle.is_some() || result["cached"] == true || result["installed"].is_string());
    }
    Ok(find(runtime, std::env::consts::ARCH, cancel)?.is_some() || installed(runtime).is_some())
}

/// Prepare only the selected tool assets. Call exclusively from a process worker.
pub(crate) fn prepare(
    runtime: Kind,
    plan: &sandbox::Plan,
    remote: Option<&ssh::Remote>,
    cancel: &AtomicBool,
) -> Result<(String, Vec<String>)> {
    if let Some(remote) = remote {
        let host = remote_call(
            remote,
            &serde_json::json!({"action":"host", "runtime":runtime}),
            std::io::empty(),
            cancel,
        )?;
        let architecture = host["architecture"]
            .as_str()
            .context("Missing remote architecture")?
            .to_owned();
        if host["platform"] != "linux" {
            if let Some(program) = host["installed"].as_str() {
                return Ok((program.into(), plan.prefix.clone()));
            }
            bail!(
                "This SSH host needs a compatible agent runtime executable configured in Agent settings"
            );
        }
        let bundle = find(runtime, &architecture, cancel)?;
        let release = bundle
            .as_ref()
            .map(|bundle| &bundle.release)
            .unwrap_or(embedded(runtime));
        let Some(target) = release.manifest.targets.get(&architecture) else {
            if let Some(program) = host["installed"].as_str() {
                return Ok((program.into(), plan.prefix.clone()));
            }
            bail!(
                "No agent runtime for {architecture}. Configure a compatible executable on the SSH host or select another agent; editing remains available."
            );
        };
        let mut spec: serde_json::Value = serde_json::from_str(&release.raw)?;
        spec["action"] = "probe".into();
        let result = remote_call(remote, &spec, std::io::empty(), cancel)?;
        let path = result["executable"]
            .as_str()
            .context("Missing remote agent runtime path")?
            .to_owned();
        let suffix = Path::new(&release.manifest.version)
            .join(&architecture)
            .join(target.cache_key(runtime)?)
            .join(runtime.program());
        ensure!(
            Path::new(&path).is_absolute() && Path::new(&path).ends_with(suffix),
            "Invalid remote agent runtime cache path"
        );
        if result["cached"] != true {
            let Some(bundle) = &bundle else {
                if let Some(program) = result["installed"].as_str() {
                    return Ok((program.into(), plan.prefix.clone()));
                }
                bail!(
                    "No agent runtime for {architecture}. Use Install {} in the chat panel or configure an installed executable on the SSH host.",
                    runtime.name()
                );
            };
            spec["action"] = "install".into();
            let mut notices = serde_json::Map::new();
            for notice in &release.manifest.notices {
                notices.insert(
                    notice.file.clone(),
                    fs::read_to_string(bundle.directory.join(&notice.file))?.into(),
                );
            }
            spec["notice_data"] = notices.into();
            remote_call(
                remote,
                &spec,
                RuntimeInput(
                    target
                        .artifacts(runtime)
                        .into_iter()
                        .map(|(name, _, _)| {
                            crate::persistence::open_regular(&bundle.directory.join(name), false)
                        })
                        .collect::<std::io::Result<_>>()?,
                ),
                cancel,
            )?;
        }
        return mounted_program(
            runtime,
            Path::new(&path)
                .parent()
                .context("Invalid remote agent runtime path")?,
            plan,
        );
    }
    if let Some(bundle) = find(runtime, std::env::consts::ARCH, cancel)? {
        return mounted_program(runtime, &bundle.directory, plan);
    }
    if let Some(program) = installed(runtime) {
        return Ok((program.to_string_lossy().into(), plan.prefix.clone()));
    }
    bail!(
        "Agent runtime is unavailable. Use Install {} in the chat panel, or choose a compatible executable or another agent in Agent settings. Editing remains available.",
        runtime.name()
    )
}

/// Forward a terminal command to the optional Codex runtime without opening a GUI.
/// Authentication remains owned by Codex and no process starts during editor startup.
pub fn codex(args: &[String]) -> Result<()> {
    let cancel = AtomicBool::new(false);
    let program = find(Kind::Codex, std::env::consts::ARCH, &cancel)?.map(|bundle| bundle.directory.join("codex")).or_else(|| installed(Kind::Codex))
        .context("Codex is unavailable. Use Install Codex in RODE's chat panel or install a compatible Codex executable")?;
    Err(Command::new(program).args(args).exec()).context("Cannot run Codex")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_only_or_partial_pins_cannot_claim_a_complete_current_runtime() {
        let mut value: serde_json::Value = serde_json::from_str(PIN).unwrap();
        let arch = std::env::consts::ARCH;
        value["targets"][arch]
            .as_object_mut()
            .unwrap()
            .remove("helpers");
        let old = Release::parse(value.to_string()).unwrap();
        assert!(incomplete_pin(&old, &old.manifest.targets[arch]));
        assert!(!incomplete_pin(
            embedded(Kind::Codex),
            &embedded(Kind::Codex).manifest.targets[arch]
        ));
        value["targets"][arch]["helpers"] = serde_json::from_str::<serde_json::Value>(PIN).unwrap()
            ["targets"][arch]["helpers"]
            .clone();
        value["targets"][arch]["helpers"]
            .as_object_mut()
            .unwrap()
            .remove("codex-exec-server");
        let partial = Release::parse(value.to_string()).unwrap();
        assert!(incomplete_pin(&partial, &partial.manifest.targets[arch]));
    }

    #[test]
    fn runtime_search_preserves_portable_roots_and_finds_user_and_system_installs() {
        let bin = Path::new("/cargo/bin");
        let home = Some(Path::new("/home/fixture"));
        assert_eq!(
            runtime_roots(Kind::Codex, bin, Some(Path::new("/data")), home),
            [
                "/cargo/bin/rode-codex",
                "/cargo/bin/../lib/rode/codex",
                "/cargo/bin/../codex",
                "/data/rode/codex",
                "/usr/lib/rode/codex",
            ]
            .map(PathBuf::from)
        );
        for data_home in [None, Some(Path::new("")), Some(Path::new("relative"))] {
            assert_eq!(
                runtime_roots(Kind::Codex, bin, data_home, home)[3],
                Path::new("/home/fixture/.local/share/rode/codex")
            );
            assert_eq!(runtime_roots(Kind::Codex, bin, data_home, None).len(), 4);
            assert_eq!(
                runtime_roots(Kind::Codex, bin, data_home, Some(Path::new("relative"))).len(),
                4
            );
        }
    }

    #[test]
    fn installed_manifest_rejects_path_escapes_and_unbounded_pins() {
        let original: serde_json::Value = serde_json::from_str(PIN).unwrap();
        for (key, value) in [
            ("version", serde_json::json!("../outside")),
            (
                "notices",
                serde_json::json!([{"file":"../credentials", "sha256":"a".repeat(64)}]),
            ),
            (
                "notices",
                serde_json::json!([{"file":"manifest.json", "sha256":"a".repeat(64)}]),
            ),
            (
                "targets",
                serde_json::json!({"../host":{"size":1,"sha256":"a".repeat(64)}}),
            ),
            (
                "targets",
                serde_json::json!({"x86_64":{"size":0,"sha256":"a".repeat(64)}}),
            ),
            (
                "targets",
                serde_json::json!({"x86_64":{"size":513 * 1024 * 1024,"sha256":"a".repeat(64)}}),
            ),
            (
                "targets",
                serde_json::json!({"x86_64":{"size":1,"sha256":"bad"}}),
            ),
        ] {
            let mut value_under_test = original.clone();
            value_under_test[key] = value;
            assert!(
                Release::parse(value_under_test.to_string()).is_err(),
                "{key}"
            );
        }
        assert!(Release::parse(format!("{PIN}{}", " ".repeat(32 * 1024))).is_err());
    }

    #[test]
    fn runtime_selector_rejects_writable_or_symlinked_manifests() {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.path().join("manifest.json");
        fs::write(&path, PIN).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_release(root.path()).is_ok());
        let alias = root.path().join("alias");
        std::os::unix::fs::symlink(root.path(), &alias).unwrap();
        assert!(read_release(&alias).is_err());
        for mode in [0o664, 0o646, 0o666] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            assert!(read_release(root.path()).is_err(), "mode {mode:o}");
        }
        fs::remove_file(&path).unwrap();
        let target = root.path().join("other.json");
        fs::write(&target, PIN).unwrap();
        // The target must otherwise be safe: relying on the process umask can
        // mask a missing symlink check by failing the permission check instead.
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(read_release(root.path()).is_err());
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(read_release(root.path()).is_err());
    }

    #[test]
    fn bundled_asset_grant_is_read_only_and_does_not_expose_sibling_data() {
        bundled_asset_grant(sandbox::Backend::Bwrap);
    }

    #[test]
    fn landlock_bundled_asset_grant_uses_the_real_path_and_protects_contents() {
        bundled_asset_grant(sandbox::Backend::Landlock);
    }

    fn bundled_asset_grant(backend: sandbox::Backend) {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let assets = root.path().join("assets");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&assets).unwrap();
        fs::write(root.path().join("private"), "private").unwrap();
        let binary = assets.join("codex");
        let target = if backend == sandbox::Backend::Landlock {
            assets.to_string_lossy().into_owned()
        } else {
            "/rode-codex".into()
        };
        fs::write(&binary, format!("#!/bin/sh\nset -eu\n! cat {} >/dev/null 2>&1\n! touch {}\necho ok > project-output\n", ssh::quote(root.path().join("private").to_str().unwrap()), ssh::quote(&format!("{target}/forbidden")))).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        let plan = sandbox::prepare(
            project.to_str().unwrap(),
            &sandbox::Options {
                enabled: true,
                backend,
                ..Default::default()
            },
        )
        .unwrap();
        if !plan.active {
            eprintln!("Namespace check unavailable: {}", plan.reason);
            return;
        }
        let original = plan.prefix.clone();
        let (executable, prefix) = mounted_program(Kind::Codex, &assets, &plan).unwrap();
        assert_eq!(plan.prefix, original);
        assert_eq!(
            &prefix[..original.len() - 1],
            &original[..original.len() - 1]
        );
        let mut command = Command::new(&prefix[0]);
        command.args(&prefix[1..]).arg(executable);
        project::run(command, vec![], Duration::from_secs(5))
            .unwrap()
            .checked()
            .unwrap();
        assert_eq!(
            fs::read_to_string(project.join("project-output"))
                .unwrap()
                .trim(),
            "ok"
        );
        assert!(!assets.join("forbidden").exists());
    }
}
