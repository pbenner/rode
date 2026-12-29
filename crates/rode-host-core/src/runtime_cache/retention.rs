//! Bounded retention for deployed host runtimes. Stable per-artifact locks are
//! shared by launch owners and exclusive during deployment or reclamation.
use super::pins::{Kind, valid_sha256, validate_version};
use anyhow::{Context, Result, ensure};
use cap_std::fs::{Dir, MetadataExt, OpenOptions, OpenOptionsExt};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{File, FileTimes},
    io::{Read, Seek, SeekFrom},
    os::{fd::AsRawFd, unix::fs::MetadataExt as _},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const UNUSED: Duration = Duration::from_secs(30 * 24 * 60 * 60);
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    host: String,
    files: BTreeSet<String>,
}
/// A retained runtime may be restarted by its host job after its view closes.
pub struct Lease {
    _file: File,
}
impl Drop for Lease {
    fn drop(&mut self) {
        // A long-running job was still using this image up to completion.
        let _ = self
            ._file
            .set_times(FileTimes::new().set_modified(SystemTime::now()));
    }
}

fn artifact(path: &Path) -> Option<(&Path, &Path, &str)> {
    if !path.is_absolute() {
        return None;
    }
    let directory = path.parent()?;
    let key = directory.file_name()?.to_str()?;
    if !valid_sha256(key)
        || !matches!(
            path.file_name()?.to_str()?,
            "codex" | "codex-exec-server" | "codex-code-mode-host" | "claude-agent-acp" | "claude"
        )
    {
        return None;
    }
    let architecture = directory.parent()?;
    let version = architecture.parent()?;
    validate_version(version.file_name()?.to_str()?).ok()?;
    let base = version.parent()?;
    Some((base, architecture, key))
}
fn lock_at(directory: &Dir, key: &str, suffix: &str, create: bool) -> std::io::Result<File> {
    let file = directory
        .open_with(
            format!("{key}.{suffix}"),
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(create)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC),
        )?
        .into_std();
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Unsafe runtime lease",
        ));
    }
    Ok(file)
}
fn shared(file: &File) -> Result<()> {
    let until = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::WouldBlock {
            return Err(error.into());
        }
        ensure!(
            std::time::Instant::now() < until,
            "Runtime cache is busy; retry the operation"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
/// Retain a deployed cache executable, leaving configured/system programs alone.
pub fn retain(path: &Path) -> Result<Option<Lease>> {
    let Some((base, architecture, key)) = artifact(path) else {
        return Ok(None);
    };
    if !architecture.join(key).try_exists()? {
        return Ok(None);
    }
    let root = Dir::open_ambient_dir(base, cap_std::ambient_authority())?;
    let version = architecture.parent().context("Missing runtime version")?;
    let version_dir =
        super::super::temporary::checked(&root, version.file_name().context("Missing version")?)?;
    let architecture_dir = super::super::temporary::checked(
        &version_dir,
        architecture.file_name().context("Missing architecture")?,
    )?;
    let file = match lock_at(&architecture_dir, key, "lease", false) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Create a lease for an older deployment under its stable installer
            // lock. Reclamation takes locks in this same order.
            let deployment = match lock_at(&architecture_dir, key, "lock", false) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            shared(&deployment)?;
            let file = lock_at(&architecture_dir, key, "lease", true)?;
            shared(&file)?;
            drop(deployment);
            file
        }
        Err(error) => return Err(error.into()),
    };
    shared(&file)?;
    crate::temporary::checked(&architecture_dir, key.as_ref())
        .context("Runtime was reclaimed; prepare it again")?;
    file.set_times(FileTimes::new().set_modified(SystemTime::now()))?;
    Ok(Some(Lease { _file: file }))
}
/// Hold every deployed runtime referenced by a captured launch command.
pub fn retain_all<'a>(arguments: impl IntoIterator<Item = &'a str>) -> Result<Vec<Lease>> {
    let mut leases = Vec::new();
    for path in arguments
        .into_iter()
        .map(Path::new)
        .collect::<BTreeSet<_>>()
    {
        if let Some(lease) = retain(path)? {
            leases.push(lease);
        }
    }
    Ok(leases)
}
/// Prepare a verified runtime's lifetime record under the held deployment lock.
/// Keep the returned exclusive lease until the runtime directory is published.
pub(super) fn publication(folder: &Path, key: &str, files: BTreeSet<String>) -> Result<Lease> {
    let directory = Dir::open_ambient_dir(folder, cap_std::ambient_authority())?;
    let mut file = lock_at(&directory, key, "lease", true)?;
    crate::locking::lock(&file)?;
    write_record(&mut file, files)?;
    Ok(Lease { _file: file })
}
fn write_record(file: &mut File, files: BTreeSet<String>) -> Result<()> {
    let record = Record {
        version: 1,
        host: crate::host_identity::hostname().context("Cannot identify runtime host")?,
        files,
    };
    file.set_len(0)?;
    file.seek(SeekFrom::Start(0))?;
    serde_json::to_writer(&mut *file, &record)?;
    file.set_times(FileTimes::new().set_modified(SystemTime::now()))?;
    Ok(())
}
fn files(directory: &Dir) -> Result<BTreeSet<String>> {
    let mut files = BTreeSet::new();
    for entry in directory.entries()?.take(42) {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Unknown runtime filename"))?;
        ensure!(
            files.len() < 41 && entry.file_type()?.is_file(),
            "Unknown runtime contents"
        );
        let meta = directory.symlink_metadata(&name)?;
        ensure!(
            meta.uid() == unsafe { libc::geteuid() } && meta.nlink() == 1,
            "Unsafe runtime contents"
        );
        files.insert(name);
    }
    Ok(files)
}
fn legacy_files(files: &BTreeSet<String>) -> bool {
    files
        .iter()
        .any(|name| matches!(name.as_str(), "codex" | "claude-agent-acp"))
        && files.iter().all(|name| {
            matches!(
                name.as_str(),
                "codex"
                    | "codex-exec-server"
                    | "codex-code-mode-host"
                    | "claude-agent-acp"
                    | "claude"
            ) || name.starts_with("LICENSE")
                || name.starts_with("NOTICE")
        })
}
/// Reclaim entries unused for 30 days, keeping the two most recently used per
/// architecture. Running jobs, unknown contents and shared filesystems are kept.
pub fn prune(base: &Path) -> Result<usize> {
    prune_at(base, SystemTime::now())
}
fn prune_at(base: &Path, now: SystemTime) -> Result<usize> {
    ensure!(base.is_absolute(), "Runtime cache path must be absolute");
    let root = Dir::open_ambient_dir(base, cap_std::ambient_authority())?;
    let meta = root.dir_metadata()?;
    ensure!(
        meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
        "Unsafe runtime cache root"
    );
    if !crate::temporary::local_filesystem(&root) {
        return Ok(0);
    }
    let host = crate::host_identity::hostname().context("Cannot identify runtime host")?;
    struct Candidate {
        used: SystemTime,
        key: String,
        architecture: Dir,
    }
    let mut candidates = std::collections::BTreeMap::<String, Vec<Candidate>>::new();
    let mut count = 0;
    'versions: for version in root.entries()?.take(4096) {
        let version = version?;
        let Some(name) = version.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if validate_version(&name).is_err() {
            continue;
        }
        let Ok(version_dir) = crate::temporary::checked(&root, name.as_ref()) else {
            continue;
        };
        for architecture in version_dir.entries()?.take(16) {
            let architecture = architecture?;
            let Some(arch) = architecture.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(arch_dir) = crate::temporary::checked(&version_dir, arch.as_ref()) else {
                continue;
            };
            let folder = base.join(&name).join(&arch);
            let _ = crate::temporary::cleanup(&folder);
            reclaim_old_staging(&arch_dir, &folder, now);
            for entry in arch_dir.entries()?.take(4096) {
                let entry = entry?;
                let Some(key) = entry
                    .file_name()
                    .to_str()
                    .map(str::to_owned)
                    .filter(|key| valid_sha256(key))
                else {
                    continue;
                };
                let Ok(directory) = crate::temporary::checked(&arch_dir, key.as_ref()) else {
                    continue;
                };
                if count == 256 {
                    break 'versions;
                }
                count += 1;
                let used = lock_at(&arch_dir, &key, "lease", false)
                    .or_else(|error| {
                        if error.kind() == std::io::ErrorKind::NotFound {
                            lock_at(&arch_dir, &key, "lock", false)
                        } else {
                            Err(error)
                        }
                    })
                    .and_then(|file| file.metadata()?.modified())
                    .unwrap_or(directory.dir_metadata()?.modified()?.into_std());
                candidates.entry(arch.clone()).or_default().push(Candidate {
                    used,
                    key,
                    architecture: arch_dir.try_clone()?,
                });
            }
        }
    }
    let mut removed = 0;
    let mut legacy_allowed = None;
    for candidates in candidates.values_mut() {
        candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.used));
        for Candidate {
            used,
            key,
            architecture,
        } in candidates.iter().skip(2)
        {
            if now.duration_since(*used).unwrap_or_default() < UNUSED {
                continue;
            }
            let result = (|| -> Result<bool> {
                let mut deployment = lock_at(architecture, key, "lock", true)?;
                if unsafe { libc::flock(deployment.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }
                    != 0
                {
                    return Ok(false);
                }
                let mut lifetime = match lock_at(architecture, key, "lease", false) {
                    Ok(file) => {
                        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }
                            != 0
                        {
                            return Ok(false);
                        }
                        Some(file)
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => return Err(error.into()),
                };
                let lock = lifetime.as_mut().unwrap_or(&mut deployment);
                // A launch may have touched this entry while the initial scan ran.
                if now
                    .duration_since(lock.metadata()?.modified()?)
                    .unwrap_or_default()
                    < UNUSED
                {
                    return Ok(false);
                }
                let directory = crate::temporary::checked(architecture, key.as_ref())?;
                let actual = files(&directory)?;
                if lock.metadata()?.len() == 0 {
                    if !*legacy_allowed.get_or_insert_with(crate::temporary::no_host_service)
                        || !legacy_files(&actual)
                    {
                        return Ok(false);
                    }
                } else {
                    let mut data = Vec::new();
                    (&mut *lock).take(16 * 1024 + 1).read_to_end(&mut data)?;
                    ensure!(data.len() <= 16 * 1024, "Invalid runtime retention record");
                    let info: Record = serde_json::from_slice(&data)?;
                    if info.version != 1 || info.host != host || info.files != actual {
                        return Ok(false);
                    }
                }
                // Runtimes contain verified flat files only. Never descend into
                // unknown directories, follow symlinks or unlink stable locks.
                for name in actual {
                    directory.remove_file(name)?;
                }
                architecture.remove_dir(key)?;
                Ok(true)
            })();
            if matches!(result, Ok(true)) {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

fn reclaim_old_staging(architecture: &Dir, folder: &Path, now: SystemTime) {
    let mut allowed = None;
    let Ok(entries) = architecture.entries() else {
        return;
    };
    for entry in entries.take(256).flatten() {
        let name = entry.file_name();
        if !name
            .to_str()
            .and_then(|name| name.strip_prefix(".incoming-"))
            .is_some_and(|suffix| {
                suffix.len() == 6 && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
            })
        {
            continue;
        }
        let result = (|| -> Result<()> {
            let directory = crate::temporary::checked(architecture, &name)?;
            if now
                .duration_since(directory.dir_metadata()?.modified()?.into_std())
                .unwrap_or_default()
                < UNUSED
                || !*allowed.get_or_insert_with(crate::temporary::no_legacy_consumers)
            {
                return Ok(());
            }
            // Older upload staging had one private, flat runtime child. Refuse
            // any other layout instead of treating arbitrary .incoming-* as ours.
            let contents = directory
                .entries()?
                .take(2)
                .collect::<std::io::Result<Vec<_>>>()?;
            ensure!(
                contents.len() == 1 && contents[0].file_name() == "runtime",
                "Unknown upload staging"
            );
            let payload = crate::temporary::checked(&directory, std::ffi::OsStr::new("runtime"))?;
            let actual = files(&payload)?;
            ensure!(
                actual.is_empty() || legacy_files(&actual),
                "Unknown staged runtime files"
            );
            crate::temporary::remove_tree(&directory, &folder.join(&name))?;
            architecture.remove_dir(name)?;
            Ok(())
        })();
        let _ = result;
    }
}

/// Default execution-host caches; user installation/authentication data is separate.
pub(crate) fn sweep_defaults(home: &Path) {
    for kind in [Kind::Codex, Kind::Claude] {
        let path = std::env::var_os(kind.cache_env())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".cache/rode").join(kind.id()));
        let _ = prune(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    };
    fn private_root() -> tempfile::TempDir {
        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }
    fn fixture(base: &Path, version: u8, age: Duration) -> PathBuf {
        let folder = base.join(format!("1.0.{version}/x86_64"));
        let key = format!("{version:x}").repeat(64);
        let runtime = folder.join(&key);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&runtime)
            .unwrap();
        fs::write(runtime.join("codex"), "image").unwrap();
        let mut lock = crate::locking::open_private(
            &folder.join(format!("{key}.lease")),
            crate::locking::PrivateFile::Lock,
        )
        .unwrap();
        write_record(&mut lock, BTreeSet::from(["codex".into()])).unwrap();
        drop(
            crate::locking::open_private(
                &folder.join(format!("{key}.lock")),
                crate::locking::PrivateFile::Lock,
            )
            .unwrap(),
        );
        lock.set_times(FileTimes::new().set_modified(SystemTime::now() - age))
            .unwrap();
        runtime.join("codex")
    }
    fn local(root: &Path) -> bool {
        crate::temporary::local_filesystem(
            &Dir::open_ambient_dir(root, cap_std::ambient_authority()).unwrap(),
        )
    }
    #[test]
    fn retention_preserves_recent_and_live_images_and_reclaims_unused_versions() {
        if std::env::var("RODE_RETENTION_ISOLATED_TEST").as_deref() != Ok("1") {
            // Concurrent tests can fork while a lease is held. Their children
            // inherit its flock until exec, so immediate reclamation assertions
            // must run without unrelated process launches in the same process.
            let thread = std::thread::current();
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    thread.name().unwrap(),
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env("RODE_RETENTION_ISOLATED_TEST", "1");
            crate::command::run_bounded(command, vec![], Duration::from_secs(10)).unwrap();
            return;
        }
        let base = private_root();
        let old = fixture(base.path(), 1, UNUSED * 3);
        let active = fixture(base.path(), 2, UNUSED * 2);
        let newest = fixture(base.path(), 3, UNUSED / 2);
        let latest = fixture(base.path(), 4, Duration::ZERO);
        let lease = retain(&active).unwrap().unwrap();
        // Force old metadata while the lease is held, proving that exclusion
        // comes from the live owner rather than only the inactivity timestamp.
        let (_, arch, key) = artifact(&active).unwrap();
        crate::locking::open_private(
            &arch.join(format!("{key}.lease")),
            crate::locking::PrivateFile::Existing,
        )
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() - UNUSED * 2))
        .unwrap();
        let count = prune(base.path()).unwrap();
        assert_eq!(count, usize::from(local(base.path())));
        assert_eq!(old.exists(), !local(base.path()));
        assert!(active.exists() && newest.exists() && latest.exists());
        drop(lease);
        assert_eq!(
            prune(base.path()).unwrap(),
            0,
            "Completion must refresh inactivity"
        );
        crate::locking::open_private(
            &arch.join(format!("{key}.lease")),
            crate::locking::PrivateFile::Existing,
        )
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() - UNUSED * 2))
        .unwrap();
        assert_eq!(prune(base.path()).unwrap(), usize::from(local(base.path())));
        assert_eq!(active.exists(), !local(base.path()));
    }
    #[test]
    fn foreign_markers_unknown_files_and_symlinks_are_left_untouched() {
        let base = private_root();
        let unknown = fixture(base.path(), 1, UNUSED * 3);
        let linked = fixture(base.path(), 2, UNUSED * 3);
        let foreign = fixture(base.path(), 3, UNUSED * 3);
        fixture(base.path(), 4, Duration::ZERO);
        fixture(base.path(), 5, Duration::ZERO);
        fs::write(unknown.parent().unwrap().join("user-data"), "keep").unwrap();
        let outside = base.path().join("outside");
        fs::write(&outside, "keep").unwrap();
        fs::remove_file(&linked).unwrap();
        symlink(&outside, &linked).unwrap();
        let (_, arch, key) = artifact(&foreign).unwrap();
        let mut lock = crate::locking::open_private(
            &arch.join(format!("{key}.lease")),
            crate::locking::PrivateFile::Existing,
        )
        .unwrap();
        lock.set_len(0).unwrap();
        serde_json::to_writer(
            &mut lock,
            &Record {
                version: 1,
                host: "other-host.invalid".into(),
                files: BTreeSet::from(["codex".into()]),
            },
        )
        .unwrap();
        lock.set_times(FileTimes::new().set_modified(SystemTime::now() - UNUSED * 3))
            .unwrap();
        assert_eq!(prune(base.path()).unwrap(), 0);
        assert!(unknown.exists() && linked.exists() && foreign.exists());
        assert_eq!(fs::read_to_string(outside).unwrap(), "keep");
    }
    #[test]
    fn touching_a_reused_runtime_keeps_it_and_unmanaged_programs_are_unchanged() {
        let base = private_root();
        let reused = fixture(base.path(), 1, UNUSED * 3);
        fixture(base.path(), 2, Duration::ZERO);
        fixture(base.path(), 3, Duration::ZERO);
        drop(retain(&reused).unwrap());
        assert_eq!(prune(base.path()).unwrap(), 0);
        assert!(reused.exists());
        assert!(retain(Path::new("/usr/bin/codex")).unwrap().is_none());
        assert!(
            retain(
                &base
                    .path()
                    .join("1.0.0/x86_64")
                    .join("a".repeat(64))
                    .join("codex")
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn nonprivate_cache_roots_are_rejected_without_removing_runtimes() {
        let base = private_root();
        let old = fixture(base.path(), 1, UNUSED * 3);
        fixture(base.path(), 2, Duration::ZERO);
        fixture(base.path(), 3, Duration::ZERO);
        for mode in [0o750, 0o755, 0o777] {
            fs::set_permissions(base.path(), fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(
                prune(base.path()).unwrap_err().to_string(),
                "Unsafe runtime cache root"
            );
            assert!(old.exists());
        }
    }
}
