//! Host-side gocryptfs mounts. Passwords travel over stdin, never arguments,
//! preferences or files. The decrypted tree is the ordinary project root.
//!
//! # Design decisions
//!
//! Filesystem encryption through installed gocryptfs lets ordinary editor I/O,
//! build tools and agents use the same decrypted project paths; RODE implements
//! mount ownership rather than its own cryptography or encrypted buffer format.
//! This requires working host FUSE/tools, and encryption protects stored files,
//! not arbitrary plaintext tool caches or a running process's memory.
//!
//! Locking requires verified normal unmount after jobs and other leases stop.
//! Lazy unmount could hide the desktop path while a sandbox or persistent shell
//! still holds decrypted data, making a "locked" label misleading. Shared leases,
//! mount identity and namespace checks trade a more involved close lifecycle for
//! a truthful lock result; unknown or busy state remains visibly unlocked.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
static CANCELLED: AtomicBool = AtomicBool::new(false);
/// Keep the underlying empty mountpoint browsable by its owner but not writable,
/// even while FUSE covers the visible path. Folder pickers can reuse it after
/// unmounting without allowing late saves to leave plaintext in its place.
struct CoveredDirectory(File);
impl Drop for CoveredDirectory {
    fn drop(&mut self) {
        let _ = self.0.set_permissions(fs::Permissions::from_mode(0o500));
    }
}

/// Persisted encrypted-storage paths and installed tool settings; never includes a password.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Encrypted backing directory on the selected host.
    pub cipherdir: String,
    /// Optional decrypted mount folder on the same host. Blank uses private
    /// temporary storage, or reuses this vault's already verified active mount.
    pub mountpoint: String,
    /// Installed gocryptfs executable on that host.
    pub program: String,
    /// Optional installed normal-unmount executable override.
    pub unmount_program: String,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            cipherdir: String::new(),
            mountpoint: String::new(),
            program: "gocryptfs".into(),
            unmount_program: String::new(),
        }
    }
}
impl Settings {
    /// Validate bounded paths/tool names without creating or mounting storage.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.cipherdir.trim().is_empty() && !self.program.trim().is_empty(),
            "Choose an encrypted folder and gocryptfs executable."
        );
        ensure!(
            [
                &self.cipherdir,
                &self.mountpoint,
                &self.program,
                &self.unmount_program
            ]
            .into_iter()
            .all(|s| s.len() <= 4096 && !s.contains('\0')),
            "Invalid encrypted-project path or executable."
        );
        ensure!(
            self.mountpoint.is_empty() || crate::files::expand_home(&self.mountpoint).is_absolute(),
            "The decrypted mount folder must be an absolute or ~/ path."
        );
        Ok(())
    }
}
// Intentionally no Debug: this request contains a password.
/// Secret-bearing unlock/create request sent over stdin. Intentionally has no `Debug`
/// implementation and must never enter logs or preferences.
#[derive(Serialize, Deserialize)]
pub struct Open {
    /// Nonsecret encrypted-storage/tool configuration.
    pub settings: Settings,
    /// Transient password passed only to the owned helper's stdin.
    pub password: String,
    /// Explicit permission to initialize empty encrypted storage.
    pub create: bool,
    /// Request locking an existing mount without opening a project lease.
    #[serde(default)]
    pub lock_only: bool,
}
/// Verified host-side encrypted-storage and decrypted-mount identity.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Info {
    /// Canonical encrypted backing path.
    pub cipherdir: String,
    /// Verified decrypted FUSE mount path used as the project root.
    pub mountpoint: String,
}
/// Host lease-coordinator replies; absence of a verified lock is never described as locked.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    /// Encrypted mount verified and the caller's lease acquired.
    Opened {
        /// Canonical backing/mount identity.
        info: Info,
    },
    /// Lease close/release result, possibly still held open by another window or jobs.
    Closed {
        /// Canonical backing/mount identity.
        info: Info,
        /// Whether normal unmount was verified successful.
        locked: bool,
        /// Explanation for shared, busy, unknown or completed close state.
        message: String,
    },
    /// Unlock/create/lock failure with no secret included.
    Error {
        /// User-visible sanitized failure explanation.
        message: String,
    },
}

/// Resolve the shared host coordination root, honoring an explicit
/// `RODE_VAULT_DIR` override. Every window on one host must use the same root.
/// The default is `~/.cache/rode/tmp/vaults-<host-hash>`, beneath the existing
/// validated private temporary root. Host identity separates cluster nodes with
/// shared homes. A missing home/hostname or unsafe directory fails closed.
/// Explicit overrides are validated when used, without repairing unsafe paths.
pub fn runtime_directory() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("RODE_VAULT_DIR") {
        return Ok(path.into());
    }
    let hostname = crate::host_identity::hostname()
        .context("Cannot determine the host for encrypted-project storage")?;
    default_runtime_directory(&crate::private_tmp::home()?, &hostname)
}

fn default_runtime_directory(home: &Path, hostname: &str) -> Result<PathBuf> {
    Ok(crate::private_tmp::root(home)?.join(format!(
        "vaults-{}",
        crate::files::digest(hostname.as_bytes())
    )))
}

fn private_directory(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute(),
        "Encrypted-project runtime directory must be absolute."
    );
    if !path.exists() {
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
        "Encrypted-project runtime must be an owner-only directory without symlinks."
    );
    Ok(())
}
use std::os::unix::fs::DirBuilderExt;
/// Host filesystem ownership separate from project execution. The shared lease and open
/// directory descriptor prevent normal lock while this view still uses decrypted storage.
struct Mount {
    settings: Settings,
    info: Info,
    runtime: PathBuf,
    name: String,
    lease: Option<File>,
    directory: Option<File>,
    attempted: bool,
    // Private observation source so unit tests can exercise unmounts without
    // kernel mounts. Production always uses /proc; no environment override.
    proc: PathBuf,
}
fn decode_mount(value: &str) -> String {
    let mut result = Vec::new();
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1..i + 4]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            result
                .push((bytes[i + 1] - b'0') * 64 + (bytes[i + 2] - b'0') * 8 + bytes[i + 3] - b'0');
            i += 4;
        } else {
            result.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&result).into()
}
fn mount_table(path: impl AsRef<Path>) -> Result<String> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 8 * 1024 * 1024,
        "Mount information exceeds the verification limit."
    );
    Ok(String::from_utf8(bytes)?)
}
/// One bounded procfs mount record. Paths remain escaped until a consumer
/// needs them; unrelated mounts need no string allocations during lock scans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MountEntry<'a> {
    id: &'a str,
    parent: &'a str,
    device: &'a str,
    root: &'a str,
    point: &'a str,
    shared: Option<&'a str>,
    master: Option<&'a str>,
    kind: &'a str,
    source: &'a str,
}

fn mount_entries(text: &str) -> impl Iterator<Item = MountEntry<'_>> {
    text.lines().filter_map(|line| {
        let (left, right) = line.split_once(" - ")?;
        let mut fields = left.split_whitespace();
        let id = fields.next()?;
        let parent = fields.next()?;
        let device = fields.next()?;
        let root = fields.next()?;
        let point = fields.next()?;
        fields.next()?;
        let mut shared = None;
        let mut master = None;
        for field in fields {
            if let Some(group) = field.strip_prefix("shared:") {
                shared = Some(group);
            }
            if let Some(group) = field.strip_prefix("master:") {
                master = Some(group);
            }
        }
        let mut tail = right.split_whitespace();
        Some(MountEntry {
            id,
            parent,
            device,
            root,
            point,
            shared,
            master,
            kind: tail.next()?,
            source: tail.next()?,
        })
    })
}

fn mount_entry<'a>(text: &'a str, point: &str) -> Option<MountEntry<'a>> {
    mount_entries(text).find(|entry| decode_mount(entry.point) == point)
}
/// A disconnected FUSE root may reject stat/open. Its verified mount-table
/// identity must remain manageable without reading the decrypted filesystem.
fn prepare_mountpoint(point: &Path, name: &str, table: &str) -> Result<()> {
    if let Some(entry) = mount_entry(table, &point.to_string_lossy()) {
        ensure!(
            entry.kind == "fuse.gocryptfs" && decode_mount(entry.source) == name,
            "Refusing to manage an unrelated filesystem at the encrypted-project mountpoint."
        );
        return Ok(());
    }
    if !point.exists() {
        private_directory(point)?;
    }
    let meta = fs::symlink_metadata(point)?;
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink() && meta.uid() == unsafe { libc::geteuid() },
        "The decrypted mount folder must be a directory owned by this user, without symlinks."
    );
    // Refuse existing data before changing permissions. Older RODE versions
    // left mode-000 folders; open() checks those again under the covered guard.
    if meta.mode() & 0o777 != 0 {
        ensure!(
            fs::read_dir(point)?.next().is_none(),
            "The decrypted mount folder must be empty."
        );
    }
    Ok(())
}

/// Discover by the storage identity rather than its old default path. All
/// windows still share one coordination lock, including callers using defaults
/// to recover a custom mount after a crash. Never move a live filesystem.
fn mountpoint(
    settings: &Settings,
    runtime: &Path,
    cipher: &Path,
    name: &str,
    table: &str,
) -> Result<PathBuf> {
    let requested = if settings.mountpoint.is_empty() {
        None
    } else {
        let path = crate::files::expand_home(&settings.mountpoint);
        ensure!(
            !path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir)),
            "The decrypted mount folder cannot contain '..'."
        );
        let leaf = path
            .file_name()
            .context("Choose a separate, empty mount folder")?;
        let parent = path
            .parent()
            .context("Choose a mount folder with an existing parent")?
            .canonicalize()
            .context("Cannot open the mount folder's parent")?;
        Some(parent.join(leaf))
    };
    let mut existing = None;
    let storage_name = format!(
        "rode-gocryptfs-{}",
        crate::files::digest(cipher.to_string_lossy().as_bytes())
    );
    for entry in mount_entries(table).filter(|entry| entry.kind == "fuse.gocryptfs") {
        let source = decode_mount(entry.source);
        // A matching backing store is not enough to share leases: another
        // runtime root (or an older coordinator) has different lock files.
        if source == storage_name || source.starts_with(&format!("{storage_name}-")) {
            ensure!(
                source == name,
                "This encrypted storage is unlocked by another RODE coordinator. Lock it using the original window before reopening."
            );
        }
        if source != name {
            continue;
        }
        let point = PathBuf::from(decode_mount(entry.point));
        ensure!(
            existing.as_ref().is_none_or(|old| *old == point),
            "This encrypted storage has multiple mount locations; lock them before reopening."
        );
        existing = Some(point);
    }
    let point = if let Some(existing) = existing {
        ensure!(
            requested
                .as_ref()
                .is_none_or(|requested| *requested == existing),
            "This encrypted project is already unlocked at {}. Lock it before choosing another mount folder.",
            existing.display()
        );
        existing
    } else {
        requested.unwrap_or_else(|| runtime.join("plain"))
    };
    ensure!(
        !point.starts_with(cipher) && !cipher.starts_with(&point),
        "Encrypted storage and its mount folder must be separate, without containing each other."
    );
    Ok(point)
}
impl Mount {
    fn new(settings: Settings, create: bool) -> Result<Self> {
        settings.validate()?;
        let cipher = crate::files::expand_home(&settings.cipherdir);
        if create && !cipher.exists() {
            // Only create the selected directory; never recursively modify parents.
            fs::DirBuilder::new().mode(0o700).create(&cipher)?;
        }
        let cipher = cipher
            .canonicalize()
            .context("Cannot open the encrypted folder")?;
        ensure!(cipher.is_dir(), "Encrypted storage must be a directory.");
        let digest = crate::files::digest(cipher.to_string_lossy().as_bytes());
        let base = runtime_directory()?;
        private_directory(&base)?;
        let base = base.canonicalize()?;
        let runtime = base.join(&digest);
        private_directory(&runtime)?;
        let name = format!(
            "rode-gocryptfs-{digest}-{}",
            crate::files::digest(runtime.to_string_lossy().as_bytes())
        );
        let mut mount = Self {
            settings,
            info: Info {
                cipherdir: cipher.to_string_lossy().into(),
                mountpoint: String::new(),
            },
            name,
            runtime,
            lease: None,
            directory: None,
            attempted: false,
            proc: "/proc".into(),
        };
        let _operation = mount.operation()?;
        mount.prepare()?;
        Ok(mount)
    }
    fn prepare(&mut self) -> Result<()> {
        let table = mount_table(self.proc.join("self/mountinfo"))?;
        let point = mountpoint(
            &self.settings,
            &self.runtime,
            Path::new(&self.info.cipherdir),
            &self.name,
            &table,
        )?;
        prepare_mountpoint(&point, &self.name, &table)?;
        self.info.mountpoint = point.to_string_lossy().into();
        Ok(())
    }
    fn lock_file(&self, name: &str) -> Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(self.runtime.join(name))?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file()
                && meta.uid() == unsafe { libc::geteuid() }
                && meta.mode() & 0o077 == 0
                && meta.nlink() == 1,
            "Unsafe encrypted-project coordination file."
        );
        Ok(file)
    }
    fn operation(&self) -> Result<File> {
        let lock = self.lock_file("operation.lock")?;
        crate::persistence::lock(&lock)?;
        Ok(lock)
    }
    fn mounted(&self) -> Result<Option<String>> {
        let table = mount_table(self.proc.join("self/mountinfo"))
            .context("Encrypted projects require Linux mount information")?;
        match mount_entry(&table, &self.info.mountpoint) {
            Some(entry) => {
                ensure!(
                    entry.kind == "fuse.gocryptfs" && decode_mount(entry.source) == self.name,
                    "Refusing to manage an unrelated filesystem at the encrypted-project mountpoint."
                );
                Ok(Some(entry.device.to_owned()))
            }
            None => Ok(None),
        }
    }
    fn acquire(&mut self) -> Result<()> {
        let lease = self.views(
            libc::LOCK_SH,
            "Encrypted project is being locked by another window.",
        )?;
        self.directory = Some(crate::locking::open_directory(Path::new(
            &self.info.mountpoint,
        ))?);
        self.lease = Some(lease);
        Ok(())
    }
    fn views(&self, mode: libc::c_int, busy: &str) -> Result<File> {
        let lease = self.lock_file("views.lock")?;
        // CLOEXEC does not close a descriptor between another thread's fork
        // and exec. Allow those inherited references to drain before treating
        // contention as a live view or refusing to restore our own lease.
        let until = Instant::now() + Duration::from_secs(1);
        loop {
            if unsafe { libc::flock(lease.as_raw_fd(), mode | libc::LOCK_NB) } == 0 {
                return Ok(lease);
            }
            let error = std::io::Error::last_os_error();
            if !matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
            ) {
                return Err(error).context("Cannot coordinate encrypted-project views");
            }
            ensure!(Instant::now() < until, "{busy}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn open(&mut self, password: &str, create: bool) -> Result<()> {
        let _operation = self.operation()?;
        // A second window may have unlocked this storage since construction.
        self.prepare()?;
        if self.mounted()?.is_some() {
            ensure!(
                !create,
                "This encrypted project is already initialized and unlocked."
            );
            return self.acquire();
        }
        fs::set_permissions(&self.info.mountpoint, fs::Permissions::from_mode(0o700))?;
        // Protect the underlying inode, rather than the mounted FUSE root.
        // When unmounted it remains browsable, but refuses plaintext writes.
        let _covered = CoveredDirectory(crate::locking::open_directory(Path::new(
            &self.info.mountpoint,
        ))?);
        ensure!(
            fs::read_dir(&self.info.mountpoint)?.next().is_none(),
            "The decrypted mountpoint must be empty."
        );
        ensure!(
            !password.is_empty()
                && password.len() <= 1000
                && !password.contains(['\n', '\r', '\0']),
            "Enter a password of 1–1000 bytes without line breaks."
        );
        let config = Path::new(&self.info.cipherdir).join("gocryptfs.conf");
        if create {
            ensure!(
                fs::read_dir(&self.info.cipherdir)?.next().is_none(),
                "New encrypted storage must be empty. Existing files are never converted or removed."
            );
            self.tool(&["-init", "-q", "--", &self.info.cipherdir], password)?;
        }
        ensure!(
            config.is_file(),
            "No gocryptfs.conf found. Select existing encrypted storage or enable creation for an empty folder."
        );
        self.attempted = true;
        self.tool(
            &[
                "-q",
                "-fsname",
                &self.name,
                "--",
                &self.info.cipherdir,
                &self.info.mountpoint,
            ],
            password,
        )?;
        ensure!(
            self.mounted()?.is_some(),
            "gocryptfs exited without creating a verified encrypted mount. FUSE must be available on the project host."
        );
        self.acquire()
    }
    fn tool(&self, args: &[&str], password: &str) -> Result<()> {
        let mut command = Command::new(crate::files::expand_home(&self.settings.program));
        command.args(args).current_dir("/");
        let result = crate::command::run_controlled_limited(
            command,
            password.as_bytes().to_vec(),
            Duration::from_secs(60),
            &CANCELLED,
            false,
            64 * 1024,
            Duration::ZERO,
        )?;
        ensure!(
            result.success(),
            "gocryptfs failed ({}): {}",
            result.code,
            result.stderr.replace(password, "[redacted]")
        );
        Ok(())
    }
    fn release(&mut self, retain_on_failure: bool, close_shared: bool) -> Result<bool> {
        let _operation = self.operation()?;
        if !self.attempted && self.lease.is_none() && self.directory.is_none() {
            // Lock-only recovery must find mounts created while it was waiting.
            self.prepare()?;
        }
        self.directory = None;
        self.lease = None;
        let result = self.unmount_locked();
        let shared = result.as_ref().err().is_some_and(|error| {
            error
                .to_string()
                .starts_with("Another RODE window still has this encrypted project open.")
        });
        if result.is_err()
            && retain_on_failure
            && !(close_shared && shared)
            && self.mounted()?.is_some()
        {
            self.acquire()?;
        }
        result
    }
    fn unmount_locked(&self) -> Result<bool> {
        let _lease = self.views(
            libc::LOCK_EX,
            "Another RODE window still has this encrypted project open.",
        )?;
        let foreign = foreign_reference_in(&self.proc, &self.name, &self.info.mountpoint)?;
        ensure!(
            foreign.is_none(),
            "The decrypted filesystem is still mounted by another process or sandbox. {}",
            foreign.unwrap_or_default()
        );
        if self.mounted()?.is_none() {
            return Ok(true);
        }

        let program = if self.settings.unmount_program.trim().is_empty() {
            crate::sandbox::find_program("fusermount3").or_else(|| crate::sandbox::find_program("fusermount")).context("Install FUSE's fusermount3/fusermount on the project host to lock this project")?
        } else {
            crate::files::expand_home(&self.settings.unmount_program)
        };
        let mut command = Command::new(program);
        command
            .args(["-u", "--", &self.info.mountpoint])
            .current_dir("/");
        let output = crate::project::run(command, vec![], Duration::from_secs(10))?;
        ensure!(
            output.success(),
            "Project remains unlocked (it may be busy): {}",
            output.stderr
        );
        ensure!(
            self.mounted()?.is_none(),
            "Encrypted filesystem is still mounted."
        );
        let foreign = foreign_reference_in(&self.proc, &self.name, &self.info.mountpoint)?;
        ensure!(
            foreign.is_none(),
            "A process still holds the decrypted filesystem after normal unmount. {}",
            foreign.unwrap_or_default()
        );
        Ok(true)
    }
}
/// Normal unmount propagates from the containing shared mount. A peer/slave
/// copy at the corresponding location is not an independent bind. Require
/// both parent and child propagation relationships and the same filesystem
/// locations; a shared child alone does not prove its removal will propagate.
fn propagated_copy(
    host: &MountEntry<'_>,
    parent: &MountEntry<'_>,
    candidate: &MountEntry<'_>,
    table: &[MountEntry<'_>],
) -> bool {
    let receives = |from: Option<&str>, to: &MountEntry<'_>| {
        from.is_some_and(|group| to.shared == Some(group) || to.master == Some(group))
    };
    if host.device != candidate.device
        || host.root != candidate.root
        || !receives(host.shared, candidate)
    {
        return false;
    }
    let Some(other_parent) = table.iter().find(|entry| entry.id == candidate.parent) else {
        return false;
    };
    if parent.device != other_parent.device || !receives(parent.shared, other_parent) {
        return false;
    }
    let location = |entry: &MountEntry<'_>, parent: &MountEntry<'_>| {
        let point = PathBuf::from(decode_mount(entry.point));
        point
            .strip_prefix(decode_mount(parent.point))
            .ok()
            .map(|relative| PathBuf::from(decode_mount(parent.root)).join(relative))
    };
    match (location(host, parent), location(candidate, other_parent)) {
        (Some(own), Some(other)) => own == other,
        _ => false,
    }
}

#[cfg(test)]
fn foreign_mount_in(proc: &Path, name: &str, point: &str) -> Result<bool> {
    Ok(foreign_reference_in(proc, name, point)?.is_some())
}

/// Inspect mount tables without ptrace-protected namespace symlinks. Before
/// unmount, allow only the host mount and verified propagation copies. After
/// unmount there is no host to exempt, so every remaining copy blocks locking.
fn foreign_reference_in(proc: &Path, name: &str, point: &str) -> Result<Option<String>> {
    let own = mount_table(proc.join("self/mountinfo"))?;
    let entries: Vec<_> = mount_entries(&own).collect();
    let host = entries.iter().find(|entry| {
        entry.kind == "fuse.gocryptfs" && entry.source == name && decode_mount(entry.point) == point
    });
    let parent = host.and_then(|host| entries.iter().find(|entry| entry.id == host.parent));
    let references = |table: &str| {
        let table: Vec<_> = mount_entries(table).collect();
        table
            .iter()
            .find(|entry| {
                entry.kind == "fuse.gocryptfs"
                    && entry.source == name
                    && !host.is_some_and(|host| entry.id == host.id)
                    && !host
                        .zip(parent)
                        .is_some_and(|(host, parent)| propagated_copy(host, parent, entry, &table))
            })
            .map(|entry| format!("Mount {} at {}", entry.id, decode_mount(entry.point)))
    };
    if let Some(reference) = references(&own) {
        return Ok(Some(format!(
            "{reference} is still present in the host namespace."
        )));
    }
    for (index, entry) in fs::read_dir(proc)?.enumerate() {
        ensure!(
            index < 65536,
            "Too many processes to verify encrypted-project lock state safely."
        );
        let entry = entry?;
        if !entry
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let path = entry.path();
        let Some(table) = process_mount_table(&path).with_context(|| {
            format!(
                "Cannot verify other mount namespaces; project remains unlocked: {}",
                path.display()
            )
        })?
        else {
            continue;
        };
        if let Some(reference) = references(&table) {
            let comm = fs::read_to_string(path.join("comm")).unwrap_or_default();
            return Ok(Some(format!(
                "{reference} is held by PID {} ({}). Stop that project work and retry.",
                entry.file_name().to_string_lossy(),
                comm.trim()
            )));
        }
    }
    Ok(None)
}

fn process_mount_table(process: &Path) -> Result<Option<String>> {
    // An unknown owner cannot be treated as another user's process. Only a
    // vanished task may be skipped before its ownership has been established.
    let metadata = match process.metadata() {
        Ok(metadata) => metadata,
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    if metadata.uid() != unsafe { libc::geteuid() } {
        return Ok(None);
    }
    match mount_table(process.join("mountinfo")) {
        Ok(table) => Ok(Some(table)),
        // proc's mounts_open_common returns EINVAL when the task has exited or
        // no longer has a mount namespace, before its PID directory disappears.
        // Permission failures and malformed/oversized tables must still block.
        Err(error)
            if error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                matches!(
                    e.raw_os_error(),
                    Some(libc::ENOENT | libc::ESRCH | libc::EINVAL)
                )
            }) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}
fn emit(reply: &Reply) -> Result<()> {
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, reply)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}
fn release(mount: &mut Mount, retain_on_failure: bool, close_shared: bool) -> Reply {
    let result = mount.release(retain_on_failure, close_shared);
    Reply::Closed {
        info: mount.info.clone(),
        locked: result.is_ok(),
        message: result.err().map(|e| format!("{e:#}")).unwrap_or_default(),
    }
}
/// Serve the host-level stdin lease protocol. Serializes mount changes, verifies FUSE identity
/// and refuses busy normal unmounts; it runs outside project isolation solely for filesystem
/// management.
pub fn coordinator() -> Result<()> {
    // Termination must close the lease and try a normal unmount, never force it.
    extern "C" fn terminate(_: libc::c_int) {
        CANCELLED.store(true, Ordering::Release);
        unsafe {
            libc::close(libc::STDIN_FILENO);
        }
    }
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = terminate as *const () as usize;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
        libc::sigaction(libc::SIGHUP, &action, std::ptr::null_mut());
    }
    let mut reader = std::io::BufReader::new(std::io::stdin());
    let mut line = String::new();
    reader.by_ref().take(32 * 1024).read_line(&mut line)?;
    let request: Open = serde_json::from_str(&line).context("Invalid encrypted-project request")?;
    let mut mount = Mount::new(request.settings, request.create)?;
    if request.lock_only {
        ensure!(
            Path::new(&mount.info.cipherdir)
                .join("gocryptfs.conf")
                .is_file(),
            "No gocryptfs.conf found in the selected encrypted folder."
        );
        emit(&release(&mut mount, false, false))?;
        return Ok(());
    }
    let result = mount.open(&request.password, request.create);
    drop(request.password);
    line.clear();
    if let Err(error) = result {
        emit(&Reply::Error {
            message: format!("{error:#}"),
        })?;
        if mount.attempted || mount.lease.is_some() || mount.directory.is_some() {
            let _ = emit(&release(&mut mount, false, false));
        }
        return Ok(());
    }
    if emit(&Reply::Opened {
        info: mount.info.clone(),
    })
    .is_err()
    {
        let _ = mount.release(false, false);
        return Ok(());
    }
    loop {
        let mut control = String::new();
        let _ = reader.by_ref().take(4096).read_line(&mut control);
        let action = serde_json::from_str::<serde_json::Value>(&control)
            .ok()
            .and_then(|v| v["action"].as_str().map(str::to_owned))
            .unwrap_or_default();
        let lock_requested = action == "lock" || action == "close";
        let close_shared = action == "close";
        let reply = release(
            &mut mount,
            lock_requested && !CANCELLED.load(Ordering::Acquire),
            close_shared,
        );
        let locked = matches!(reply, Reply::Closed { locked: true, .. });
        let shared_closed = close_shared
            && matches!(&reply, Reply::Closed { locked: false, message, .. } if message.starts_with("Another RODE window still has this encrypted project open."));
        let _ = emit(&reply);
        if !lock_requested || locked || shared_closed || CANCELLED.load(Ordering::Acquire) {
            break;
        }
    }
    Ok(())
}

/// Keep editor-controlled rendered artifacts off an ordinary temporary disk
/// when their source is on an encrypted mount. Private sandbox /tmp is tmpfs.
pub fn scratch_parent(root: &Path) -> Result<PathBuf> {
    let temporary = std::env::temp_dir();
    let table = mount_table("/proc/self/mountinfo")?;
    let encrypted = mount_entries(&table)
        .any(|entry| entry.kind == "fuse.gocryptfs" && root.starts_with(decode_mount(entry.point)));
    if !encrypted {
        return Ok(temporary);
    }
    for candidate in [temporary, PathBuf::from("/dev/shm")] {
        if let Ok(path) = std::ffi::CString::new(candidate.as_os_str().as_encoded_bytes()) {
            let mut stats = std::mem::MaybeUninit::<libc::statfs>::uninit();
            // Widen both values because f_type is unsigned on musl and signed on glibc.
            if unsafe { libc::statfs(path.as_ptr(), stats.as_mut_ptr()) } == 0
                && i128::from(unsafe { stats.assume_init() }.f_type)
                    == i128::from(libc::TMPFS_MAGIC)
            {
                return Ok(candidate);
            }
        }
    }
    // No available RAM filesystem: artifacts stay on the encrypted filesystem.
    // A read-only encrypted project then fails visibly instead of spilling data.
    Ok(root.to_owned())
}

/// Used by disposable-cache cleanup: never descend into a mounted filesystem.
pub(crate) fn contains_mount(root: &Path) -> Result<bool> {
    let table = mount_table("/proc/self/mountinfo")?;
    Ok(mount_entries(&table).any(|entry| Path::new(&decode_mount(entry.point)).starts_with(root)))
}

#[cfg(test)]
mod lock_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_coordination_reuses_private_temporary_storage_and_separates_hosts() {
        let home = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let first = default_runtime_directory(home.path(), "login.cluster").unwrap();
        let second = default_runtime_directory(home.path(), "compute.cluster").unwrap();
        let temporary = crate::private_tmp::root(home.path()).unwrap();
        assert_eq!(first.parent(), Some(temporary.as_path()));
        assert_ne!(first, second);
        assert_eq!(
            default_runtime_directory(home.path(), "login.cluster").unwrap(),
            first
        );
        private_directory(&first).unwrap();
        for path in [&temporary, &first] {
            assert_eq!(fs::metadata(path).unwrap().mode() & 0o777, 0o700);
        }
    }

    #[test]
    fn default_coordination_rejects_unsafe_temporary_storage_without_fallback() {
        let home = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let temporary = crate::private_tmp::root(home.path()).unwrap();
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(default_runtime_directory(home.path(), "host").is_err());
        assert_eq!(fs::metadata(&temporary).unwrap().mode() & 0o777, 0o755);
        fs::remove_dir(&temporary).unwrap();
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), &temporary).unwrap();
        assert!(default_runtime_directory(home.path(), "host").is_err());
        assert!(fs::read_dir(other.path()).unwrap().next().is_none());
    }

    #[test]
    fn coordination_roots_reject_relative_symlinked_and_shared_directories() {
        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let shared = root.path().join("shared");
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(private_directory(&shared).is_err());
        assert_eq!(fs::metadata(&shared).unwrap().mode() & 0o777, 0o777);
        let alias = root.path().join("alias");
        std::os::unix::fs::symlink(root.path(), &alias).unwrap();
        assert!(private_directory(&alias).is_err());
        assert!(private_directory(Path::new("relative-vault-runtime")).is_err());
        assert!(private_directory(root.path()).is_ok());
    }

    #[test]
    fn fast_tool_exit_is_reaped_and_passwords_are_redacted() {
        let root = tempfile::tempdir().unwrap();
        let mut mount = Mount::new(
            Settings {
                cipherdir: root.path().to_string_lossy().into(),
                program: "/bin/true".into(),
                ..Default::default()
            },
            false,
        )
        .unwrap();
        for _ in 0..16 {
            mount.tool(&[], "test-secret").unwrap();
        }
        mount.settings.program = "/bin/sh".into();
        let error = mount
            .tool(
                &[
                    "-c",
                    "IFS= read -r secret || :; printf '%s' \"$secret\" >&2; exit 7",
                ],
                "test-secret",
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("[redacted]"), "{error}");
        assert!(!error.contains("test-secret"));
        fs::remove_file(mount.runtime.join("views.lock")).ok();
        fs::remove_file(mount.runtime.join("operation.lock")).unwrap();
        fs::remove_dir(&mount.info.mountpoint).unwrap();
        fs::remove_dir(&mount.runtime).unwrap();
    }
    #[test]
    fn mount_identity_and_escaped_paths_are_checked() {
        let text = "10 9 0:42 / /tmp/a\\040b rw - fuse.gocryptfs rode-gocryptfs-test rw\n";
        assert_eq!(
            mount_entry(text, "/tmp/a b"),
            Some(MountEntry {
                id: "10",
                parent: "9",
                root: "/",
                shared: None,
                master: None,
                device: "0:42",
                point: "/tmp/a\\040b",
                kind: "fuse.gocryptfs",
                source: "rode-gocryptfs-test"
            })
        );
        assert!(mount_entry(text, "/tmp/a").is_none());
    }

    #[test]
    fn mount_verification_uses_ids_without_requiring_namespace_symlinks() {
        let proc = tempfile::tempdir().unwrap();
        for pid in ["self", "10", "20"] {
            fs::create_dir(proc.path().join(pid)).unwrap();
        }
        let table = |id, point: &str| {
            format!("{id} 9 0:42 / {point} rw - fuse.gocryptfs rode-gocryptfs-test rw\n")
        };
        let own = table(10, "/private/a\\040b");
        fs::write(proc.path().join("self/mountinfo"), &own).unwrap();
        fs::write(proc.path().join("10/mountinfo"), &own).unwrap();
        // Same mount, but a chroot changes its displayed path.
        fs::write(proc.path().join("20/mountinfo"), table(10, "/")).unwrap();
        let check = || foreign_mount_in(proc.path(), "rode-gocryptfs-test", "/private/a b");
        assert!(!check().unwrap());

        // A namespace copy at the very same path must prevent locking.
        fs::write(
            proc.path().join("20/mountinfo"),
            table(11, "/private/a\\040b"),
        )
        .unwrap();
        assert!(check().unwrap());
        fs::write(
            proc.path().join("20/mountinfo"),
            table(11, "/sandbox/project"),
        )
        .unwrap();
        assert!(check().unwrap());

        // Check same-namespace bind mounts too, before and after host unmount.
        fs::write(
            proc.path().join("self/mountinfo"),
            format!("{own}{}", table(12, "/alias")),
        )
        .unwrap();
        assert!(check().unwrap());
        fs::write(proc.path().join("self/mountinfo"), "").unwrap();
        assert!(check().unwrap());
        fs::write(proc.path().join("10/mountinfo"), "").unwrap();
        fs::write(proc.path().join("20/mountinfo"), "").unwrap();
        assert!(!check().unwrap());

        // Disappearing PIDs are harmless; an unreadable table still blocks.
        fs::remove_file(proc.path().join("20/mountinfo")).unwrap();
        assert!(!check().unwrap());
        fs::create_dir(proc.path().join("20/mountinfo")).unwrap();
        assert!(
            check()
                .unwrap_err()
                .to_string()
                .starts_with("Cannot verify other mount namespaces")
        );
        fs::remove_dir(proc.path().join("20/mountinfo")).unwrap();
        std::os::unix::fs::symlink("30", proc.path().join("30")).unwrap();
        assert!(
            check().is_err(),
            "An unverified process owner must block locking"
        );
    }

    #[test]
    fn non_dumpable_processes_can_be_checked_without_ptrace_access() {
        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut child = Child(Command::new("/usr/bin/python3")
            .args(["-I", "-c", "import ctypes,sys; assert ctypes.CDLL(None).prctl(4,0,0,0,0)==0; print('ready',flush=True); sys.stdin.read()"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn().unwrap());
        let mut ready = String::new();
        std::io::BufReader::new(child.0.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "ready");
        let process = PathBuf::from(format!("/proc/{}", child.0.id()));
        assert!(process_mount_table(&process).unwrap().is_some());

        // Limit the scan to this real process, so unrelated host restrictions
        // cannot substitute for the specific ptrace-denial regression.
        let proc = tempfile::tempdir().unwrap();
        fs::create_dir(proc.path().join("self")).unwrap();
        fs::write(proc.path().join("self/mountinfo"), "").unwrap();
        std::os::unix::fs::symlink(&process, proc.path().join(child.0.id().to_string())).unwrap();
        assert!(!foreign_mount_in(proc.path(), "rode-gocryptfs-absent", "/absent").unwrap());
    }

    #[test]
    fn shared_views_prevent_exclusive_lock_and_release_after_exit() {
        let root = tempfile::tempdir().unwrap();
        let mount = Mount::new(
            Settings {
                cipherdir: root.path().to_string_lossy().into(),
                ..Default::default()
            },
            false,
        )
        .unwrap();
        let first = mount.lock_file("views.lock").unwrap();
        let second = mount.lock_file("views.lock").unwrap();
        assert_eq!(unsafe { libc::flock(first.as_raw_fd(), libc::LOCK_SH) }, 0);
        assert_ne!(
            unsafe { libc::flock(second.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        drop(first);
        // Other tests can fork while this descriptor is open. CLOEXEC releases
        // their inherited reference at exec, not at this thread's close.
        // Keep a deadline so a leaked lease still fails the test.
        crate::locking::lock(&second).unwrap();
        drop(second);
        fs::remove_file(mount.runtime.join("views.lock")).unwrap();
        fs::remove_file(mount.runtime.join("operation.lock")).unwrap();
        fs::remove_dir(&mount.info.mountpoint).unwrap();
        fs::remove_dir(&mount.runtime).unwrap();
    }
}

#[test]
#[ignore = "manual read-only inspection of an explicitly selected live mount"]
fn live_mount_reference_probe() {
    let point = std::env::var("RODE_TEST_VAULT_POINT").expect("Set RODE_TEST_VAULT_POINT");
    let name = std::env::var("RODE_TEST_VAULT_NAME").expect("Set RODE_TEST_VAULT_NAME");
    let table = mount_table("/proc/self/mountinfo").unwrap();
    let mount = mount_entry(&table, &point).expect("The selected live mount must still exist");
    assert_eq!(mount.kind, "fuse.gocryptfs");
    assert_eq!(mount.source, name);
    let reference = foreign_reference_in(Path::new("/proc"), &name, &point).unwrap();
    assert!(reference.is_none(), "{reference:?}");
}
