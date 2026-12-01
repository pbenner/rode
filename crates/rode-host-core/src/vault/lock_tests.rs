//! Exercise the real lease/unmount implementation without gocryptfs, FUSE or
//! privileges. Only procfs observations and the unmount executable are fixtures.
use super::*;

#[test]
fn an_existing_mount_can_be_managed_without_reading_its_disconnected_fuse_root() {
    let root = tempfile::tempdir().unwrap();
    let point = root.path().join("unavailable-fuse-root");
    let table = format!(
        "10 1 0:42 / {} rw - fuse.gocryptfs rode-gocryptfs-fixture rw\n",
        point.to_string_lossy().replace(' ', "\\040")
    );
    prepare_mountpoint(&point, "rode-gocryptfs-fixture", &table).unwrap();
    assert!(
        !point.exists(),
        "A verified mount must not be recreated or statted"
    );
    assert!(prepare_mountpoint(&point, "rode-gocryptfs-other", &table).is_err());
    // Without a verified mount, normal creation and symlink protection still apply.
    prepare_mountpoint(&point, "rode-gocryptfs-fixture", "").unwrap();
    assert!(point.is_dir());
    fs::remove_dir(&point).unwrap();
    std::os::unix::fs::symlink(root.path(), &point).unwrap();
    assert!(prepare_mountpoint(&point, "rode-gocryptfs-fixture", "").is_err());
}

#[test]
fn custom_mounts_are_discovered_by_storage_identity_and_cannot_move_while_unlocked() {
    let root = tempfile::tempdir().unwrap();
    let cipher = root.path().join("cipher");
    let runtime = root.path().join("runtime");
    let custom = root.path().join("my project");
    let mut settings = Settings::default();
    assert_eq!(
        mountpoint(&settings, &runtime, &cipher, "vault", "").unwrap(),
        runtime.join("plain")
    );
    settings.mountpoint = custom.to_string_lossy().into();
    assert_eq!(
        mountpoint(&settings, &runtime, &cipher, "vault", "").unwrap(),
        custom
    );
    let table = format!(
        "10 1 0:42 / {} rw - fuse.gocryptfs vault rw\n",
        custom.to_string_lossy().replace(' ', "\\040")
    );
    // Neither reuse nor recovery may stat a disconnected FUSE root.
    assert!(!custom.exists());
    assert_eq!(
        mountpoint(&settings, &runtime, &cipher, "vault", &table).unwrap(),
        custom
    );
    settings.mountpoint.clear();
    assert_eq!(
        mountpoint(&settings, &runtime, &cipher, "vault", &table).unwrap(),
        custom
    );
    settings.mountpoint = root.path().join("elsewhere").to_string_lossy().into();
    assert!(
        mountpoint(&settings, &runtime, &cipher, "vault", &table)
            .unwrap_err()
            .to_string()
            .contains("already unlocked")
    );
    settings.mountpoint.clear();
    assert!(
        mountpoint(
            &settings,
            &runtime,
            &cipher,
            "vault",
            &format!("{table}11 1 0:42 / /other rw - fuse.gocryptfs vault rw\n")
        )
        .is_err()
    );
    for path in [&cipher, root.path(), &root.path().join("../escape")] {
        settings.mountpoint = path.to_string_lossy().into();
        assert!(mountpoint(&settings, &runtime, &cipher, "vault", "").is_err());
    }
    settings.mountpoint = "relative".into();
    settings.cipherdir = cipher.to_string_lossy().into();
    assert!(settings.validate().is_err());
    settings.mountpoint = "~/decrypted".into();
    assert!(settings.validate().is_ok());
    settings.mountpoint.clear();
    let old_name = format!(
        "rode-gocryptfs-{}",
        crate::files::digest(cipher.to_string_lossy().as_bytes())
    );
    for source in [
        old_name.clone(),
        format!("{old_name}-other-coordination-root"),
    ] {
        let table = format!("10 1 0:42 / /old-custom rw - fuse.gocryptfs {source} rw\n");
        assert!(
            mountpoint(&settings, &runtime, &cipher, "current-coordinator", &table)
                .unwrap_err()
                .to_string()
                .contains("original window")
        );
    }
}

#[test]
fn mount_folders_refuse_existing_data_and_unrelated_filesystems_without_chmod() {
    let root = tempfile::tempdir().unwrap();
    let point = root.path().join("nonempty");
    fs::create_dir(&point).unwrap();
    fs::set_permissions(&point, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(point.join("keep.txt"), "preserve this data").unwrap();
    assert!(prepare_mountpoint(&point, "vault", "").is_err());
    assert_eq!(fs::metadata(&point).unwrap().mode() & 0o777, 0o755);
    assert_eq!(
        fs::read_to_string(point.join("keep.txt")).unwrap(),
        "preserve this data"
    );
    let table = format!(
        "10 1 0:42 / {} rw - fuse.gocryptfs other rw\n",
        point.display()
    );
    assert!(prepare_mountpoint(&point, "vault", &table).is_err());
    let file = root.path().join("file");
    fs::write(&file, "keep").unwrap();
    assert!(prepare_mountpoint(&file, "vault", "").is_err());
}

#[test]
fn custom_folder_stays_browsable_and_reusable_after_failed_mounts() {
    let root = tempfile::tempdir().unwrap();
    let cipher = root.path().join("cipher");
    fs::create_dir(&cipher).unwrap();
    fs::write(cipher.join("gocryptfs.conf"), "fixture").unwrap();
    let point = root.path().join("custom");
    fs::create_dir(&point).unwrap();
    // Older versions left the unmounted folder completely inaccessible.
    fs::set_permissions(&point, fs::Permissions::from_mode(0o000)).unwrap();
    let tool = root.path().join("gocryptfs");
    let args = root.path().join("arguments");
    fs::write(&tool, format!("#!/usr/bin/python3\nimport json,sys\nfrom pathlib import Path\nPath({}).write_text(json.dumps(sys.argv[1:]))\n", serde_json::to_string(&args).unwrap())).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    let mut mount = Mount::new(
        Settings {
            cipherdir: cipher.to_string_lossy().into(),
            mountpoint: point.to_string_lossy().into(),
            program: tool.to_string_lossy().into(),
            ..Default::default()
        },
        false,
    )
    .unwrap();
    assert_eq!(mount.info.mountpoint, point.to_string_lossy());
    for _ in 0..2 {
        assert!(
            mount
                .open("test-secret", false)
                .unwrap_err()
                .to_string()
                .contains("without creating a verified")
        );
        let arguments: Vec<String> = serde_json::from_slice(&fs::read(&args).unwrap()).unwrap();
        assert_eq!(arguments.last().unwrap(), &point.to_string_lossy());
        assert_browsable_mount_folder(&point);
    }
    fs::remove_dir(&point).unwrap();
    fs::remove_file(mount.runtime.join("operation.lock")).unwrap();
    fs::remove_dir(&mount.runtime).unwrap();
}

fn assert_browsable_mount_folder(point: &Path) {
    assert_eq!(fs::metadata(point).unwrap().mode() & 0o777, 0o500);
    // Exercise the same canonicalization and directory listing as the picker.
    let response = crate::files::dispatch(&crate::files::Request::List {
        path: point.to_string_lossy().into(),
    })
    .unwrap();
    assert!(response.entries.is_empty());
    assert_eq!(
        fs::write(point.join("never-plaintext"), "secret")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
}

struct Fixture {
    root: tempfile::TempDir,
    mount: Mount,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let runtime = root.path().join("runtime");
        let point = runtime.join("plain with spaces");
        let proc = root.path().join("proc");
        fs::create_dir_all(&point).unwrap();
        fs::create_dir_all(proc.join("self")).unwrap();
        let tool = root.path().join("unmount");
        // The tool must see the coordinator's directory handle already closed.
        // Inspect its parent rather than its own CLOEXEC-filtered descriptors.
        fs::write(
            &tool,
            format!(
                r#"#!/usr/bin/python3
import json
import os
import pathlib
import sys

root = pathlib.Path({})
point = str(root / 'runtime' / 'plain with spaces')
assert sys.argv[1:] == ['-u', '--', point], sys.argv
for fd in pathlib.Path('/proc/' + str(os.getppid()) + '/fd').iterdir():
    try:
        target = os.readlink(fd)
    except FileNotFoundError:
        continue
    assert target != point, 'Coordinator still holds the decrypted directory'
(root / 'called').write_text(json.dumps(sys.argv[1:]))
outcome = (root / 'outcome').read_text()
if outcome == 'busy':
    print('Device or resource busy', file=sys.stderr)
    sys.exit(1)
if outcome in ('unmount', 'unmount-propagated'):
    (root / 'proc' / 'self' / 'mountinfo').write_text('')
if outcome == 'unmount-propagated':
    (root / 'proc' / '123' / 'mountinfo').write_text('')
"#,
                serde_json::to_string(&root.path()).unwrap(),
            ),
        )
        .unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
        let mut fixture = Self {
            mount: Mount {
                settings: Settings {
                    cipherdir: "/unused-cipher".into(),
                    // No encryption executable is ever needed by these tests.
                    program: "/nonexistent-gocryptfs".into(),
                    unmount_program: tool.to_string_lossy().into_owned(),
                    ..Default::default()
                },
                info: Info {
                    cipherdir: "/unused-cipher".into(),
                    mountpoint: point.to_string_lossy().into_owned(),
                },
                runtime,
                name: "rode-gocryptfs-fixture".into(),
                lease: None,
                directory: None,
                attempted: false,
                proc,
            },
            root,
        };
        fs::write(
            fixture.mount.proc.join("self/mountinfo"),
            format!(
                "10 9 0:42 / {} rw - fuse.gocryptfs {} rw\n",
                fixture.mount.info.mountpoint.replace(' ', "\\040"),
                fixture.mount.name,
            ),
        )
        .unwrap();
        fixture.outcome("unmount");
        fixture.mount.acquire().unwrap();
        fixture
    }

    fn outcome(&self, outcome: &str) {
        fs::write(self.root.path().join("outcome"), outcome).unwrap();
    }

    fn assert_retained(&self) {
        assert!(self.mount.directory.is_some());
        let lease = self.mount.lock_file("views.lock").unwrap();
        assert_ne!(
            unsafe { libc::flock(lease.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0,
            "A refused lock must retain the view lease"
        );
    }
}

#[test]
fn normal_unmount_releases_handles_and_verifies_the_mount_disappeared() {
    let mut fixture = Fixture::new();
    // The guard protects the underlying inode before normal unmount exposes it.
    let point = PathBuf::from(&fixture.mount.info.mountpoint);
    drop(CoveredDirectory(
        crate::locking::open_directory(&point).unwrap(),
    ));
    assert!(fixture.mount.release(true, false).unwrap());
    assert!(fixture.root.path().join("called").is_file());
    assert!(fixture.mount.mounted().unwrap().is_none());
    assert!(fixture.mount.directory.is_none() && fixture.mount.lease.is_none());
    assert_browsable_mount_folder(&point);
    prepare_mountpoint(&point, &fixture.mount.name, "").unwrap();
}

#[test]
fn a_transient_inherited_view_descriptor_does_not_refuse_locking() {
    let mut fixture = Fixture::new();
    // dup retains the same flock description as fork, without forking Rust's
    // threaded test runner. Exec would release this CLOEXEC reference shortly.
    let inherited = fixture.mount.lease.as_ref().unwrap().try_clone().unwrap();
    let child = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        drop(inherited);
    });
    let result = fixture.mount.release(true, false);
    child.join().unwrap();
    assert!(result.unwrap());
}

#[test]
fn reacquiring_a_view_waits_for_transient_exclusive_descriptors() {
    let mut fixture = Fixture::new();
    fixture.mount.directory = None;
    fixture.mount.lease = None;
    let exclusive = fixture.mount.views(libc::LOCK_EX, "busy").unwrap();
    let child = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        drop(exclusive);
    });
    let result = fixture.mount.acquire();
    child.join().unwrap();
    result.unwrap();
    fixture.assert_retained();
}

#[test]
fn busy_unmount_retains_the_lease_and_can_be_retried() {
    let mut fixture = Fixture::new();
    fixture.outcome("busy");
    let error = fixture.mount.release(true, false).unwrap_err();
    assert!(
        error.to_string().contains("Device or resource busy"),
        "{error:#}"
    );
    fixture.assert_retained();
    fixture.outcome("unmount");
    assert!(fixture.mount.release(true, false).unwrap());
}

#[test]
fn successful_tool_exit_does_not_count_as_a_verified_unmount() {
    let mut fixture = Fixture::new();
    fixture.outcome("unchanged");
    let error = fixture.mount.release(true, false).unwrap_err();
    assert!(error.to_string().contains("still mounted"), "{error:#}");
    fixture.assert_retained();
}

#[test]
fn another_window_blocks_lock_but_allows_releasing_a_shared_view() {
    for close_shared in [false, true] {
        let mut fixture = Fixture::new();
        let other = fixture.mount.lock_file("views.lock").unwrap();
        assert_eq!(unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_SH) }, 0);
        let error = fixture.mount.release(true, close_shared).unwrap_err();
        assert!(error.to_string().starts_with("Another RODE window"));
        assert!(!fixture.root.path().join("called").exists());
        assert_eq!(fixture.mount.lease.is_none(), close_shared);
        assert_eq!(fixture.mount.directory.is_none(), close_shared);
        drop(other);
        assert!(fixture.mount.release(true, false).unwrap());
    }
}

#[test]
fn sandbox_mount_copies_block_unmount_until_released() {
    let mut fixture = Fixture::new();
    let process = fixture.mount.proc.join("123");
    fs::create_dir(&process).unwrap();
    fs::write(
        process.join("mountinfo"),
        "11 9 0:42 / /sandbox rw - fuse.gocryptfs rode-gocryptfs-fixture rw\n",
    )
    .unwrap();
    let error = fixture.mount.release(true, false).unwrap_err();
    assert!(
        error.to_string().contains("another process or sandbox"),
        "{error:#}"
    );
    assert!(!fixture.root.path().join("called").exists());
    fixture.assert_retained();
    fs::write(process.join("mountinfo"), "").unwrap();
    assert!(fixture.mount.release(true, false).unwrap());
}

fn propagated_fixture() -> Fixture {
    let fixture = Fixture::new();
    let point = fixture.mount.info.mountpoint.replace(' ', "\\040");
    fs::write(fixture.mount.proc.join("self/mountinfo"), format!(
        "1 0 8:2 / / rw shared:1 - ext4 /dev/root rw\n10 1 0:42 / {point} rw shared:1333 - fuse.gocryptfs rode-gocryptfs-fixture rw\n"
    )).unwrap();
    fs::create_dir(fixture.mount.proc.join("123")).unwrap();
    fs::write(fixture.mount.proc.join("123/comm"), "desktop-service\n").unwrap();
    fixture
}

#[test]
fn propagated_desktop_mounts_are_not_independent_project_bind_mounts() {
    let fixture = propagated_fixture();
    let point = fixture.mount.info.mountpoint.replace(' ', "\\040");
    let check = || {
        foreign_mount_in(
            &fixture.mount.proc,
            &fixture.mount.name,
            &fixture.mount.info.mountpoint,
        )
        .unwrap()
    };
    let table = |parent_root: &str,
                 parent_point: &str,
                 parent_tags: &str,
                 child_point: &str,
                 child_tags: &str| {
        fs::write(fixture.mount.proc.join("123/mountinfo"), format!(
            "21 0 8:2 {parent_root} {parent_point} rw {parent_tags} - ext4 /dev/root rw\n22 21 0:42 / {child_point} rw {child_tags} - fuse.gocryptfs rode-gocryptfs-fixture rw\n"
        )).unwrap();
    };
    // Container root, snap hostfs alias, and a desktop sandbox's /tmp subtree.
    table("/", "/", "master:1", &point, "master:1333");
    assert!(!check());
    table(
        "/",
        "/hostfs",
        "master:1",
        &format!("/hostfs{point}"),
        "master:1333",
    );
    assert!(!check());
    // Use the actual temp parent so this works with private TMPDIR roots too.
    let parent = fixture
        .root
        .path()
        .parent()
        .unwrap()
        .to_string_lossy()
        .replace(' ', "\\040");
    table(&parent, &parent, "master:1", &point, "master:1333");
    assert!(!check());
    table("/", "/", "shared:1", &point, "shared:1333");
    assert!(!check());
    // Neither child propagation alone nor a different alias location suffices.
    table("/", "/", "", &point, "master:1333");
    assert!(check());
    table("/", "/", "master:1", &point, "");
    assert!(check());
    table("/", "/", "master:1", "/independent-bind", "master:1333");
    assert!(check());
    table("/", "/", "master:99", &point, "master:1333");
    assert!(check());
}

#[test]
fn normal_unmount_must_remove_propagated_mounts_too() {
    for propagated in [false, true] {
        let mut fixture = propagated_fixture();
        let point = fixture.mount.info.mountpoint.replace(' ', "\\040");
        fs::write(fixture.mount.proc.join("123/mountinfo"), format!(
            "21 0 8:2 / / rw master:1 - ext4 /dev/root rw\n22 21 0:42 / {point} rw master:1333 - fuse.gocryptfs rode-gocryptfs-fixture rw\n"
        )).unwrap();
        if propagated {
            fixture.outcome("unmount-propagated");
        }
        let result = fixture.mount.release(true, false);
        assert!(
            fixture.root.path().join("called").is_file(),
            "Normal unmount was never attempted"
        );
        if propagated {
            assert!(result.unwrap());
        } else {
            let error = result.unwrap_err().to_string();
            assert!(
                error.contains("after normal unmount") && error.contains("PID 123"),
                "{error}"
            );
        }
    }
}
