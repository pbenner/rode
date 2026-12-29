//! Reclaim explicitly owned disposable directories without touching user scratch.
//! Shared leases survive desktop loss when a host session still needs a helper.
//! Cleanup never descends into unknown directories, vaults or recovery storage.
use anyhow::{Context, Result, ensure};
use cap_std::fs::{Dir, DirBuilder, DirBuilderExt, MetadataExt, OpenOptions, OpenOptionsExt};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Read,
    os::{fd::AsRawFd, unix::fs::MetadataExt as _},
    path::{Path, PathBuf},
    sync::{
        Mutex, Once, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

const LOCK: &str = ".lease";
static SERIAL: AtomicU64 = AtomicU64::new(0);
static CLEANUP: Once = Once::new();
static ROOTS: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();

/// Disposable layouts with explicit lifetime and deletion rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// An executable image retained across replacement of the installed binary.
    Helper,
    /// A private eframe snapshot, separate from preferences and recovery drafts.
    State,
    /// Short-path SSH connection sockets and authentication handoff files.
    Connection,
    /// Marp output and browser scratch, respecting encrypted source storage.
    Preview,
    /// An isolated HTML renderer's disposable browser profile.
    Browser,
    /// A temporary bare Git repository used to prepare agent undo.
    Undo,
    /// An incomplete, unpublished runtime installation.
    RuntimeStage,
    /// Compiled-in Claude output styles supplied to one supervised adapter.
    AgentStyles,
}
impl Kind {
    fn prefix(self) -> &'static str {
        match self {
            Self::Helper => "rode-helper-",
            Self::State => "rode-state-",
            Self::Connection => "r-",
            Self::Preview => ".rode-marp-",
            Self::Browser => "rode-html-",
            Self::Undo => "rode-undo-",
            Self::RuntimeStage => ".incoming-",
            Self::AgentStyles => "rode-agent-styles-",
        }
    }
    fn payload(self, name: &str) -> bool {
        name == LOCK
            || match self {
                Self::Helper => name == "rode",
                Self::State => {
                    name == "app.ron"
                        || (name.starts_with(".rode-config-") && name.ends_with(".tmp"))
                }
                Self::Connection => {
                    matches!(
                        name,
                        "ssh" | "profile.json" | "askpass" | "control.capability"
                    ) || name.strip_prefix(".tmp").is_some_and(|suffix| {
                        suffix.len() == 6 && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
                    })
                }
                Self::Preview
                | Self::Browser
                | Self::Undo
                | Self::RuntimeStage
                | Self::AgentStyles => false,
            }
    }
    fn tree(self) -> bool {
        matches!(
            self,
            Self::Preview | Self::Browser | Self::Undo | Self::RuntimeStage | Self::AgentStyles
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    version: u32,
    kind: Kind,
    host: String,
}

/// An owner-only temporary directory and a shared, non-inheritable lifetime lease.
#[derive(Debug)]
pub struct Directory {
    path: PathBuf,
    parent: Dir,
    directory: Dir,
    lease: File,
    kind: Kind,
}
impl Directory {
    /// Allocate a disposable directory and schedule one bounded background sweep.
    pub fn new(kind: Kind) -> Result<Self> {
        Self::new_in(&std::env::temp_dir(), kind)
    }
    /// Allocate in the caller's validated temporary/encrypted storage context.
    pub fn new_in(root: &Path, kind: Kind) -> Result<Self> {
        let value = Self::at(root, kind)?;
        let actual_root = value
            .path
            .parent()
            .context("Missing temporary root")?
            .to_owned();
        if ROOTS
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .insert(actual_root.clone())
        {
            let _ = std::thread::Builder::new()
                .name("scratch-cleanup".into())
                .spawn(move || {
                    let _ = cleanup(&actual_root);
                });
        }
        CLEANUP.call_once(|| {
            let temporary = std::env::temp_dir();
            let cache = crate::private_tmp::home()
                .ok()
                .map(|home| home.join(".cache/rode"));
            let _ = std::thread::Builder::new()
                .name("temporary-cleanup".into())
                .spawn(move || {
                    let mut roots = BTreeSet::from([temporary]);
                    if let Some(cache) = cache {
                        roots.insert(cache.clone());
                        let temporary = cache.join("tmp");
                        if let Ok(entries) = fs::read_dir(&temporary) {
                            for entry in entries.take(4096).flatten() {
                                let name = entry.file_name();
                                if name.to_str().is_some_and(|s| {
                                    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
                                }) && roots.len() < 259
                                    && entry.file_type().is_ok_and(|kind| kind.is_dir())
                                {
                                    roots.insert(entry.path());
                                }
                            }
                        }
                        roots.insert(temporary);
                    }
                    for root in roots {
                        let _ = cleanup(&root);
                    }
                    if let Ok(home) = crate::private_tmp::home() {
                        crate::runtime_cache::retention::sweep_defaults(&home);
                    }
                });
        });
        Ok(value)
    }
    fn at(root: &Path, kind: Kind) -> Result<Self> {
        let root = root.canonicalize()?;
        let parent = Dir::open_ambient_dir(&root, cap_std::ambient_authority())?;
        let name = if kind == Kind::Connection {
            // Unix socket paths have a strict length limit. Preserve the compact
            // connection prefix rather than adding PID/timestamps to this name.
            let path = tempfile::Builder::new()
                .prefix("r-")
                .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .tempdir_in(&root)?
                .keep();
            path.file_name()
                .context("Missing connection directory")?
                .to_owned()
        } else {
            let name = format!(
                "{}{}-{}-{}",
                kind.prefix(),
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_nanos(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            );
            parent.create_dir_with(&name, DirBuilder::new().mode(0o700))?;
            name.into()
        };
        let directory = parent.open_dir(&name)?;
        let lease = lock_file(&directory, true)?;
        ensure!(
            try_lock(&lease, libc::LOCK_SH)?,
            "Cannot lease new temporary directory"
        );
        let value = Self {
            path: root.join(name),
            parent,
            directory,
            lease,
            kind,
        };
        serde_json::to_writer(
            &value.lease,
            &Marker {
                version: 1,
                kind,
                host: crate::host_identity::hostname()
                    .context("Cannot identify temporary storage host")?,
            },
        )?;
        Ok(value)
    }
    /// Captured filesystem path. The guard keeps its entry alive while in use.
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Remove an explicitly closed owner's directory if no independent lease remains.
    pub fn cleanup(&self) {
        if try_lock(&self.lease, libc::LOCK_EX).unwrap_or(false) {
            let _ = remove(&self.parent, &self.path, &self.directory, self.kind);
        }
    }
    /// Keep a distinct shared lease in renderer descendants after exec. The
    /// parent's guard cannot upgrade this independently opened lease on Drop.
    pub fn retain_in(&self, command: &mut std::process::Command) -> Result<()> {
        use std::os::unix::process::CommandExt;
        let lease = lock_file(&self.directory, false)?;
        ensure!(
            try_lock(&lease, libc::LOCK_SH)?,
            "Temporary storage is being reclaimed"
        );
        unsafe {
            command.pre_exec(move || {
                let fd = lease.as_raw_fd();
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(())
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        self.cleanup();
    }
}

fn lock_file(directory: &Dir, create: bool) -> Result<File> {
    let file = directory
        .open_with(
            LOCK,
            OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(create)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC),
        )?
        .into_std();
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.mode() & 0o077 == 0,
        "Unsafe temporary directory lease"
    );
    Ok(file)
}
fn try_lock(file: &File, mode: libc::c_int) -> Result<bool> {
    if unsafe { libc::flock(file.as_raw_fd(), mode | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    if error.kind() == std::io::ErrorKind::WouldBlock {
        Ok(false)
    } else {
        Err(error.into())
    }
}
fn marker(file: &File) -> Result<Marker> {
    let mut bytes = Vec::new();
    file.take(1025).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 1024,
        "Temporary directory lease is too large"
    );
    Ok(serde_json::from_slice(&bytes)?)
}
fn named(name: &str) -> Option<(Kind, u32)> {
    if name.strip_prefix("r-").is_some_and(|suffix| {
        suffix.len() == 6 && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
    }) {
        return Some((Kind::Connection, 0));
    }
    if name
        .strip_prefix(".rode-marp-s-")
        .is_some_and(|suffix| suffix.len() == 32 && suffix.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Some((Kind::Preview, 0));
    }
    let (kind, suffix) = [
        Kind::Helper,
        Kind::State,
        Kind::Preview,
        Kind::Browser,
        Kind::Undo,
        Kind::RuntimeStage,
        Kind::AgentStyles,
    ]
    .into_iter()
    .find_map(|kind| {
        name.strip_prefix(kind.prefix())
            .map(|suffix| (kind, suffix))
    })?;
    let fields = suffix.split('-').collect::<Vec<_>>();
    if fields.len() != 3
        || fields
            .iter()
            .any(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let pid = fields[0].parse().ok()?;
    (pid > 0 && fields[1].parse::<u128>().ok()? > 0 && fields[2].parse::<u64>().is_ok())
        .then_some((kind, pid))
}
pub(crate) fn checked(parent: &Dir, name: &std::ffi::OsStr) -> Result<Dir> {
    let meta = parent.symlink_metadata(name)?;
    ensure!(
        meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
        "Unsafe temporary directory"
    );
    let directory = parent.open_dir(name)?;
    let opened = directory.dir_metadata()?;
    ensure!(
        meta.dev() == opened.dev() && meta.ino() == opened.ino(),
        "Temporary directory changed"
    );
    Ok(directory)
}
fn remove(parent: &Dir, path: &Path, directory: &Dir, kind: Kind) -> Result<()> {
    let name = path
        .file_name()
        .context("Missing temporary directory name")?;
    let current = checked(parent, name)?;
    let a = current.dir_metadata()?;
    let b = directory.dir_metadata()?;
    ensure!(
        a.dev() == b.dev() && a.ino() == b.ino(),
        "Temporary directory was replaced"
    );
    if kind == Kind::Connection {
        use std::os::unix::net::UnixStream;
        match UnixStream::connect(path.join("ssh")) {
            Ok(_) => anyhow::bail!("Connection master is still listening"),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    if kind.tree() {
        remove_tree(directory, path)?;
        parent.remove_dir(name)?;
        return Ok(());
    }
    let mut files = Vec::new();
    for entry in directory.entries()?.take(33) {
        let entry = entry?;
        let name = entry.file_name();
        ensure!(
            files.len() < 32
                && name.to_str().is_some_and(|s| kind.payload(s))
                && (entry.file_type()?.is_file()
                    || (kind == Kind::Connection && name == "ssh" && {
                        directory.symlink_metadata(&name)?.mode() & libc::S_IFMT == libc::S_IFSOCK
                    })
                    || (kind == Kind::Connection
                        && name == "askpass"
                        && entry.file_type()?.is_symlink())),
            "Unknown temporary directory contents"
        );
        files.push(name);
    }
    // Keep the lock until the payload has gone; never traverse nested directories.
    files.sort_by_key(|name| name == LOCK);
    for name in files {
        directory.remove_file(name)?;
    }
    parent.remove_dir(name)?;
    Ok(())
}

/// Remove an owned tree only after a bounded, mount-aware preflight. Symlinks
/// are unlinked as entries; capability-relative operations never follow them.
pub(crate) fn remove_tree(directory: &Dir, path: &Path) -> Result<()> {
    ensure!(
        !crate::vault::contains_mount(path)?,
        "Temporary storage contains a mount"
    );
    let device = directory.dir_metadata()?.dev();
    let mut pending = vec![(PathBuf::new(), 0usize)];
    let mut entries = Vec::new();
    while let Some((relative, depth)) = pending.pop() {
        ensure!(depth < 32, "Temporary tree is too deep");
        let current = if relative.as_os_str().is_empty() {
            directory.try_clone()?
        } else {
            directory.open_dir(&relative)?
        };
        for entry in current.entries()? {
            let entry = entry?;
            ensure!(
                entries.len() < 20_000,
                "Temporary tree is too large for automatic cleanup"
            );
            let name = relative.join(entry.file_name());
            let meta = directory.symlink_metadata(&name)?;
            ensure!(
                meta.uid() == unsafe { libc::geteuid() } && meta.dev() == device,
                "Foreign temporary entry"
            );
            if meta.is_dir() {
                pending.push((name.clone(), depth + 1));
            }
            entries.push((name, meta.is_dir()));
        }
    }
    // Files before their parent directories, with the lifetime marker last.
    entries.sort_by_key(|(name, _)| {
        (
            std::cmp::Reverse(name.components().count()),
            name == Path::new(LOCK),
        )
    });
    for (name, is_dir) in entries {
        if is_dir {
            directory.remove_dir(name)?;
        } else {
            directory.remove_file(name)?;
        }
    }
    Ok(())
}

/// Keep managed helper directories referenced by a persistent host job alive.
/// Unmanaged/older helper paths are not claimed or modified.
pub fn retain_helpers<'a>(arguments: impl IntoIterator<Item = &'a str>) -> Result<Vec<Directory>> {
    let paths = arguments
        .into_iter()
        .map(Path::new)
        .filter(|path| path.file_name().is_some_and(|name| name == "rode"))
        .filter_map(Path::parent)
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .and_then(named)
                .is_some_and(|(kind, _)| kind == Kind::Helper)
        })
        .map(Path::to_owned)
        .collect::<BTreeSet<_>>();
    let mut leases = Vec::new();
    for path in paths {
        let parent = Dir::open_ambient_dir(
            path.parent().context("Missing helper parent")?,
            cap_std::ambient_authority(),
        )?;
        let directory = checked(&parent, path.file_name().context("Missing helper name")?)?;
        let lease = match lock_file(&directory, false) {
            Ok(file) => file,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        ensure!(
            try_lock(&lease, libc::LOCK_SH)?,
            "Helper is being reclaimed; reopen the project"
        );
        let info = marker(&lease)?;
        ensure!(
            info.version == 1 && info.kind == Kind::Helper,
            "Unsupported helper lease"
        );
        let current = checked(&parent, path.file_name().context("Missing helper name")?)?;
        let a = current.dir_metadata()?;
        let b = directory.dir_metadata()?;
        ensure!(
            a.dev() == b.dev()
                && a.ino() == b.ino()
                && current.symlink_metadata(LOCK)?.ino() == lease.metadata()?.ino(),
            "Helper was reclaimed; reopen the project"
        );
        leases.push(Directory {
            path,
            parent,
            directory,
            lease,
            kind: Kind::Helper,
        });
    }
    Ok(leases)
}

/// Summary of a conservative, nonblocking temporary-directory sweep.
#[derive(Debug, Default, Serialize)]
pub struct Cleanup {
    /// Abandoned directories removed, including their recognized payload files.
    pub removed: usize,
    /// Live, unfamiliar or unverifiable directories left untouched.
    pub retained: usize,
}

/// Reclaim marked entries for this host and dead-owner legacy entries on local
/// filesystems. Legacy helpers are retained whenever a host service may need them.
pub fn cleanup(root: &Path) -> Result<Cleanup> {
    let parent = Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
    let meta = parent.dir_metadata()?;
    let private = meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0;
    ensure!(
        private || (root == Path::new("/dev/shm") && meta.mode() & libc::S_ISVTX != 0),
        "Unsafe cleanup root"
    );
    let host = crate::host_identity::hostname().context("Cannot identify cleanup host")?;
    let mut legacy_helpers = None;
    let mut legacy_consumers = None;
    let legacy = private && local_filesystem(&parent);
    let mut result = Cleanup::default();
    for entry in parent.entries()?.take(4096) {
        let entry = entry?;
        let name = entry.file_name();
        let Some((kind, pid)) = name.to_str().and_then(named) else {
            continue;
        };
        let reclaim = (|| -> Result<bool> {
            let directory = checked(&parent, &name)?;
            let lease = lock_file(&directory, false);
            match lease {
                Ok(lease) => {
                    if !try_lock(&lease, libc::LOCK_EX)? {
                        return Ok(false);
                    }
                    let info = marker(&lease)?;
                    if info.version != 1 || info.kind != kind || info.host != host {
                        return Ok(false);
                    }
                    remove(&parent, &root.join(&name), &directory, kind)?;
                }
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                {
                    if !legacy
                        || (kind == Kind::Helper
                            && !*legacy_helpers.get_or_insert_with(no_host_service))
                        || if pid == 0 {
                            directory
                                .dir_metadata()?
                                .modified()?
                                .into_std()
                                .elapsed()
                                .unwrap_or_default()
                                < std::time::Duration::from_secs(24 * 60 * 60)
                                || !*legacy_consumers.get_or_insert_with(no_legacy_consumers)
                        } else {
                            !dead(pid)
                        }
                    {
                        return Ok(false);
                    }
                    remove(&parent, &root.join(&name), &directory, kind)?;
                }
                Err(error) => return Err(error),
            }
            Ok(true)
        })();
        if matches!(reclaim, Ok(true)) {
            result.removed += 1;
        } else {
            result.retained += 1;
        }
    }
    Ok(result)
}
fn dead(pid: u32) -> bool {
    pid <= i32::MAX as u32
        && unsafe { libc::kill(pid as i32, 0) } != 0
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}
pub(crate) fn no_host_service() -> bool {
    no_process(false)
}
pub(crate) fn no_legacy_consumers() -> bool {
    no_process(true)
}
fn no_process(desktop: bool) -> bool {
    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };
    for (index, entry) in entries.enumerate() {
        if index == 32768 {
            return false;
        }
        let Ok(entry) = entry else {
            return false;
        };
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return false,
        };
        if meta.uid() != unsafe { libc::geteuid() } {
            continue;
        }
        let args = match File::open(entry.path().join("cmdline")).and_then(|file| {
            let mut args = Vec::new();
            file.take(8193).read_to_end(&mut args)?;
            Ok(args)
        }) {
            Ok(args) => args,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return false,
        };
        if args.len() > 8192
            || service_command(&args)
            || args
                .windows(b"/rode-helper-".len())
                .any(|part| part == b"/rode-helper-")
            || (desktop
                && pid != std::process::id()
                && (args.windows(b"/rode".len()).any(|part| part == b"/rode")
                    || args
                        .windows(b"/.rode-marp-".len())
                        .any(|part| part == b"/.rode-marp-")))
        {
            return false;
        }
    }
    true
}
fn service_command(args: &[u8]) -> bool {
    let mut args = args.split(|b| *b == 0).skip(1);
    match args.next() {
        Some(b"serve") => true,
        Some(b"--session-service") => args.next() == Some(b"serve".as_slice()),
        _ => false,
    }
}
pub(crate) fn local_filesystem(directory: &Dir) -> bool {
    #[cfg(target_os = "linux")]
    {
        let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
        if unsafe { libc::fstatfs(directory.as_raw_fd(), info.as_mut_ptr()) } != 0 {
            return false;
        }
        // Ext*, tmpfs, btrfs, XFS, overlayfs and F2FS. Shared/unknown filesystems
        // need the host marker and lease rather than a legacy local PID guess.
        matches!(
            unsafe { info.assume_init() }.f_type as u64,
            0xef53 | 0x0102_1994 | 0x9123_683e | 0x5846_5342 | 0x794c_7630 | 0xf2f5_2010
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = directory;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        os::unix::fs::{PermissionsExt, symlink},
        process::{Command, Stdio},
    };

    fn private_root() -> tempfile::TempDir {
        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }

    fn abandoned(root: &Path, kind: Kind) -> PathBuf {
        let owner = Directory::at(root, kind).unwrap();
        let path = owner.path().to_owned();
        // An unknown file prevents Drop from removing the entry. Closing the
        // guard releases its lease, just as process loss would.
        fs::write(path.join("hold"), "").unwrap();
        drop(owner);
        fs::remove_file(path.join("hold")).unwrap();
        path
    }

    fn reclaimed(root: &Path, path: &Path) {
        // Forked children can retain a close-on-exec lease until their exec
        // completes. Poll ownership release rather than adding an input delay.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while path.exists() {
            let result = cleanup(root).unwrap();
            if !path.exists() {
                return;
            }
            assert!(
                std::time::Instant::now() < until,
                "Temporary storage was not reclaimed: {result:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn legacy_service_detection_covers_both_native_entry_points() {
        assert!(service_command(b"/bin/rode-sessiond\0serve\0"));
        assert!(service_command(b"/bin/rode\0--session-service\0serve\0"));
        assert!(!service_command(b"/bin/rode\0--session-service\0request\0"));
        assert!(!service_command(b"/bin/rode\0project\0"));
    }

    #[test]
    fn connection_leases_and_live_sockets_protect_the_master() {
        use std::os::unix::net::UnixListener;
        let root = private_root();
        let connection = Directory::at(root.path(), Kind::Connection).unwrap();
        let path = connection.path().to_owned();
        assert!(path.file_name().unwrap().len() <= 8);
        let listener = UnixListener::bind(path.join("ssh")).unwrap();
        fs::write(path.join("profile.json"), "{}").unwrap();
        let image = root.path().join("keep-image");
        fs::write(&image, "image").unwrap();
        symlink(&image, path.join("askpass")).unwrap();
        fs::write(path.join("control.capability"), "sealed memory reference").unwrap();
        assert_eq!(cleanup(root.path()).unwrap().retained, 1);
        drop(connection);
        assert!(path.exists());
        drop(listener);
        reclaimed(root.path(), &path);
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(image).unwrap(), "image");
    }

    #[test]
    fn owned_trees_reclaim_nested_scratch_without_following_symlinks() {
        let root = private_root();
        let outside = private_root();
        fs::write(outside.path().join("keep"), "important").unwrap();
        for kind in [
            Kind::Preview,
            Kind::Browser,
            Kind::Undo,
            Kind::RuntimeStage,
            Kind::AgentStyles,
        ] {
            let scratch = Directory::at(root.path(), kind).unwrap();
            let path = scratch.path().to_owned();
            fs::create_dir(path.join("nested")).unwrap();
            fs::write(path.join("nested/output"), "scratch").unwrap();
            symlink(outside.path(), path.join("outside")).unwrap();
            drop(scratch);
            reclaimed(root.path(), &path);
            assert!(!path.exists());
        }
        assert_eq!(
            fs::read_to_string(outside.path().join("keep")).unwrap(),
            "important"
        );
        assert!(crate::vault::contains_mount(Path::new("/proc")).unwrap());
    }

    #[test]
    fn renderer_children_keep_their_own_lease_after_the_owner_leaves() {
        use std::io::Read;
        let root = private_root();
        let scratch = Directory::at(root.path(), Kind::Preview).unwrap();
        let path = scratch.path().to_owned();
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "printf ready; read answer"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        scratch.retain_in(&mut command).unwrap();
        let mut child = command.spawn().unwrap();
        drop(command);
        let mut ready = [0; 5];
        child
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut ready)
            .unwrap();
        assert_eq!(&ready, b"ready");
        drop(scratch);
        assert_eq!(cleanup(root.path()).unwrap().retained, 1);
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"finished\n")
            .unwrap();
        assert!(child.wait().unwrap().success());
        reclaimed(root.path(), &path);
        assert!(!path.exists());
    }

    #[test]
    fn helper_lease_preserves_the_image_until_the_last_owner_leaves() {
        let root = private_root();
        let helper = Directory::at(root.path(), Kind::Helper).unwrap();
        let path = helper.path().join("rode");
        fs::write(&path, "image").unwrap();
        let leases = retain_helpers([path.to_str().unwrap(), path.to_str().unwrap()]).unwrap();
        assert_eq!(leases.len(), 1);
        drop(helper);
        assert!(path.exists());
        assert_eq!(cleanup(root.path()).unwrap().retained, 1);
        drop(leases);
        reclaimed(root.path(), path.parent().unwrap());
        assert!(!path.parent().unwrap().exists());
    }

    #[test]
    fn a_crashed_owner_is_reclaimed_without_disturbing_a_live_window() {
        use std::os::unix::{ffi::OsStrExt, net::UnixDatagram};

        const CHILD_ROOT: &str = "RODE_TEMPORARY_CRASH_FIXTURE";
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let state = Directory::at(Path::new(&root), Kind::State).unwrap();
            fs::write(state.path().join("app.ron"), "snapshot").unwrap();
            UnixDatagram::unbound()
                .unwrap()
                .send_to(
                    state.path().as_os_str().as_bytes(),
                    Path::new(&root).join("ready"),
                )
                .unwrap();
            let _ = std::io::stdin().read(&mut [0]);
            return;
        }
        struct Owner(std::process::Child);
        impl Drop for Owner {
            fn drop(&mut self) {
                // Failed assertions must not leave the crash fixture running.
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let root = private_root();
        let live = Directory::at(root.path(), Kind::State).unwrap();
        // Libtest prefixes serial test output with its own progress text. Use
        // a separate bounded acknowledgement instead of parsing harness output.
        let ready = UnixDatagram::bind(root.path().join("ready")).unwrap();
        ready
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut child = Owner(Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "temporary::tests::a_crashed_owner_is_reclaimed_without_disturbing_a_live_window",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ROOT, root.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap());
        let mut message = [0; 4096];
        let size = ready
            .recv(&mut message)
            .expect("Child did not acknowledge its snapshot within 10 seconds");
        let path = PathBuf::from(std::ffi::OsStr::from_bytes(&message[..size]));
        assert_eq!(
            fs::read_to_string(path.join("app.ron")).unwrap(),
            "snapshot"
        );
        assert_eq!(cleanup(root.path()).unwrap().retained, 2);
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        let result = cleanup(root.path()).unwrap();
        assert_eq!((result.removed, result.retained), (1, 1));
        assert!(!path.exists());
        assert!(live.path().exists());
        let live_path = live.path().to_owned();
        drop(live);
        reclaimed(root.path(), &live_path);
        assert!(!live_path.exists());
    }

    #[test]
    fn unknown_contents_foreign_hosts_and_symlinks_are_never_reclaimed() {
        let root = private_root();
        let outside = private_root();
        fs::write(outside.path().join("app.ron"), "important").unwrap();
        let foreign = abandoned(root.path(), Kind::State);
        fs::write(
            foreign.join(LOCK),
            serde_json::to_vec(&Marker {
                version: 1,
                kind: Kind::State,
                host: "different-host.invalid".into(),
            })
            .unwrap(),
        )
        .unwrap();
        let unknown = abandoned(root.path(), Kind::State);
        fs::write(unknown.join("unsaved-work"), "keep").unwrap();
        let linked = abandoned(root.path(), Kind::State);
        symlink(outside.path().join("app.ron"), linked.join("app.ron")).unwrap();
        let nested = abandoned(root.path(), Kind::State);
        fs::create_dir(nested.join("app.ron")).unwrap();
        symlink(
            outside.path(),
            root.path().join("rode-state-2147483647-1-0"),
        )
        .unwrap();
        let malformed = root.path().join("rode-state-not-a-managed-name");
        fs::create_dir(&malformed).unwrap();
        let result = cleanup(root.path()).unwrap();
        assert_eq!((result.removed, result.retained), (0, 5));
        assert_eq!(
            fs::read_to_string(outside.path().join("app.ron")).unwrap(),
            "important"
        );
        assert!(malformed.exists());
    }

    #[test]
    fn legacy_snapshots_require_dead_owners_and_private_directories() {
        let root = private_root();
        let name = |pid| format!("rode-state-{pid}-1-0");
        assert!(dead(i32::MAX as u32));
        let stale = root.path().join(name(i32::MAX as u32));
        let live = root.path().join(name(std::process::id()));
        let unsafe_path = root.path().join("rode-state-2147483647-2-0");
        for path in [&stale, &live, &unsafe_path] {
            fs::create_dir(path).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(path.join("app.ron"), "snapshot").unwrap();
        }
        fs::set_permissions(&unsafe_path, fs::Permissions::from_mode(0o755)).unwrap();
        let result = cleanup(root.path()).unwrap();
        assert_eq!(
            result.removed,
            usize::from(local_filesystem(
                &Dir::open_ambient_dir(root.path(), cap_std::ambient_authority()).unwrap()
            ))
        );
        assert!(live.exists());
        assert!(unsafe_path.exists());
    }

    #[test]
    fn replaced_paths_and_invalid_leases_do_not_delete_other_data() {
        let root = private_root();
        let owner = Directory::at(root.path(), Kind::State).unwrap();
        let path = owner.path().to_owned();
        let moved = root.path().join("moved");
        fs::rename(&path, &moved).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("app.ron"), "replacement").unwrap();
        drop(owner);
        assert_eq!(
            fs::read_to_string(path.join("app.ron")).unwrap(),
            "replacement"
        );
        assert!(moved.exists());
        let invalid = abandoned(root.path(), Kind::Helper);
        fs::write(invalid.join(LOCK), "broken").unwrap();
        assert!(retain_helpers([invalid.join("rode").to_str().unwrap()]).is_err());
        assert_eq!(cleanup(root.path()).unwrap().removed, 0);
        assert!(invalid.exists());
    }
}
