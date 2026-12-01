//! Encrypted-mount identity, lease/locking safeguards and desktop/headless lifecycle parity, using
//! real FUSE only when available.

#[path = "support/capabilities.rs"]
mod capabilities;

use rode::{files, vault};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::{fd::AsRawFd, unix::fs::PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};
struct Peer {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
impl Peer {
    fn new(request: &vault::Open, headless: bool) -> Self {
        Self::configured(request, headless, |_| {})
    }
    fn configured(
        request: &vault::Open,
        headless: bool,
        configure: impl FnOnce(&mut Command),
    ) -> Self {
        let mut command = Command::new(if headless {
            env!("CARGO_BIN_EXE_rode-sessiond")
        } else {
            env!("CARGO_BIN_EXE_rode")
        });
        command.arg("--vault-helper");
        configure(&mut command);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut peer = Self {
            child,
            input,
            output,
        };
        peer.input
            .write_all(&serde_json::to_vec(request).unwrap())
            .unwrap();
        peer.input.write_all(b"\n").unwrap();
        peer.input.flush().unwrap();
        peer
    }
    fn next(&mut self) -> vault::Reply {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        assert!(
            !line.is_empty(),
            "Vault helper exited: {:?}",
            self.child.try_wait()
        );
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"))
    }
    fn action(&mut self, action: &str) -> vault::Reply {
        writeln!(self.input, "{}", serde_json::json!({"action":action})).unwrap();
        self.input.flush().unwrap();
        self.next()
    }
    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        self.stop();
    }
}
fn request(path: &Path, program: &str, create: bool) -> vault::Open {
    vault::Open {
        settings: vault::Settings {
            cipherdir: path.to_string_lossy().into(),
            program: program.into(),
            ..Default::default()
        },
        password: "RODE-password-secret-9410".into(),
        create,
        lock_only: false,
    }
}
fn runtime(path: &Path) -> PathBuf {
    vault::runtime_directory().unwrap().join(files::digest(
        path.canonicalize().unwrap().to_string_lossy().as_bytes(),
    ))
}
fn cleanup_runtime(path: &Path) {
    let runtime = runtime(path);
    cleanup_runtime_at(&runtime);
}
fn cleanup_runtime_at(runtime: &Path) {
    let point = runtime.join("plain");
    // Only remove the test's own empty mountpoint. Never recursively delete a
    // mounted tree or an encrypted backing directory.
    if point.exists() {
        fs::remove_dir(&point).unwrap();
    }
    for file in ["operation.lock", "views.lock"] {
        let _ = fs::remove_file(runtime.join(file));
    }
    fs::remove_dir(runtime).unwrap();
}

#[test]
fn desktop_and_headless_vaults_use_host_private_temp_and_honor_explicit_overrides() {
    for headless in [false, true] {
        for overridden in [false, true] {
            let fixture = tempfile::tempdir().unwrap();
            let home = fixture.path().join("home with spaces");
            let public_tmp = fixture.path().join("public-tmp");
            let cipher = fixture.path().join("encrypted");
            let custom = fixture.path().join("explicit-vault-root");
            for path in [&home, &public_tmp, &cipher] {
                fs::create_dir(path).unwrap();
                fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            fs::set_permissions(&public_tmp, fs::Permissions::from_mode(0o777)).unwrap();
            fs::write(cipher.join("gocryptfs.conf"), "fixture").unwrap();
            let mut peer = Peer::configured(
                &request(&cipher, "/usr/bin/true", false),
                headless,
                |command| {
                    command.env("HOME", &home).env_remove("RODE_VAULT_DIR");
                    for name in rode_host_core::private_tmp::VARIABLES {
                        command.env(name, &public_tmp);
                    }
                    if overridden {
                        command.env("RODE_VAULT_DIR", &custom);
                    }
                },
            );
            let vault::Reply::Error { message } = peer.next() else {
                panic!("A successful tool without FUSE must not open a project");
            };
            assert!(message.contains("verified encrypted mount"), "{message}");
            let temporary = home.join(".cache/rode/tmp");
            let hostname = rode_host_core::host_identity::hostname().unwrap();
            let default = temporary.join(format!("vaults-{}", files::digest(hostname.as_bytes())));
            let base = if overridden { &custom } else { &default };
            let runtime = base.join(files::digest(
                cipher.canonicalize().unwrap().to_string_lossy().as_bytes(),
            ));
            assert_eq!(
                fs::metadata(&temporary).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(base).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(runtime.join("plain"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o500
            );
            assert!(fs::read_dir(&public_tmp).unwrap().next().is_none());
            if overridden {
                assert!(!default.exists());
            }
            drop(peer);
            cleanup_runtime_at(&runtime);
        }
    }
}

#[test]
fn a_successful_tool_without_a_real_mount_never_opens_plaintext() {
    for headless in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let cipher = root.path().join("storage with 'quotes'");
        fs::create_dir(&cipher).unwrap();
        fs::write(cipher.join("gocryptfs.conf"), "test fixture").unwrap();
        let mut peer = Peer::new(&request(&cipher, "/usr/bin/true", false), headless);
        let vault::Reply::Error { message } = peer.next() else {
            panic!("A non-mount was accepted");
        };
        assert!(message.contains("verified encrypted mount"), "{message}");
        assert!(!message.contains("RODE-password-secret"));
        let point = runtime(&cipher).join("plain");
        assert_eq!(
            fs::metadata(&point).unwrap().permissions().mode() & 0o777,
            0o500
        );
        assert!(
            files::local(&files::Request::List {
                path: point.to_string_lossy().into(),
            })
            .unwrap()
            .entries
            .is_empty()
        );
        assert!(fs::write(point.join("never-plaintext"), "secret").is_err());
        drop(peer);
        cleanup_runtime(&cipher);
    }
}
#[test]
fn initialization_refuses_existing_plaintext_and_invalid_passwords() {
    for headless in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let cipher = root.path().join("plain");
        fs::create_dir(&cipher).unwrap();
        fs::write(cipher.join("important.txt"), "keep source").unwrap();
        let mut peer = Peer::new(&request(&cipher, "/usr/bin/true", true), headless);
        let vault::Reply::Error { message } = peer.next() else {
            panic!()
        };
        assert!(message.contains("must be empty"), "{message}");
        assert_eq!(
            fs::read_to_string(cipher.join("important.txt")).unwrap(),
            "keep source"
        );
        assert!(!cipher.join("gocryptfs.conf").exists());
        drop(peer);
        cleanup_runtime(&cipher);
        let mut invalid = request(root.path(), "/usr/bin/true", false);
        invalid.password = "bad\npassword".into();
        let mut peer = Peer::new(&invalid, headless);
        let vault::Reply::Error { message } = peer.next() else {
            panic!()
        };
        assert!(message.contains("without line breaks"), "{message}");
        drop(peer);
        cleanup_runtime(root.path());
    }
}
#[test]
fn installed_gocryptfs_initializes_and_mounts_when_fuse_is_available() {
    if Command::new("gocryptfs").arg("-version").output().is_err() {
        capabilities::skip(
            "gocryptfs",
            "Installed gocryptfs is needed for the real encryption test",
        );
        return;
    }
    // A device node can exist while the test host forbids opening it. Keep
    // initialization/password coverage in that case without claiming a mount.
    let fuse_access = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/fuse")
        .map(drop);
    for headless in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let cipher = root.path().join("encrypted");
        let custom = root.path().join("decrypted project");
        let mut open = request(&cipher, "gocryptfs", true);
        if headless {
            open.settings.mountpoint = custom.to_string_lossy().into();
        }
        let mut first = Peer::new(&open, headless);
        let reply = first.next();
        let config = fs::read_to_string(cipher.join("gocryptfs.conf")).unwrap();
        assert!(
            serde_json::from_str::<serde_json::Value>(&config).unwrap()["EncryptedKey"].is_string()
        );
        assert!(!config.contains(&open.password));
        if let Err(error) = &fuse_access {
            let vault::Reply::Error { message } = reply else {
                panic!("Expected a FUSE availability error");
            };
            assert!(message.to_lowercase().contains("fuse"), "{message}");
            assert!(!message.contains(&open.password));
            capabilities::skip(
                "fuse",
                &format!("Initialization passed; mounting cannot open /dev/fuse: {error}"),
            );
        } else {
            let vault::Reply::Opened { info } = reply else {
                panic!(
                    "Real gocryptfs did not mount: {}",
                    serde_json::to_string(&reply).unwrap()
                );
            };
            if headless {
                assert_eq!(Path::new(&info.mountpoint), custom);
            }
            let file = Path::new(&info.mountpoint).join("confidential.txt");
            files::local(&files::Request::Write {
                path: file.to_string_lossy().into(),
                text: "RODE encrypted payload 4821".into(),
                expected: None,
            })
            .unwrap();
            assert_eq!(
                fs::read_to_string(&file).unwrap(),
                "RODE encrypted payload 4821"
            );
            assert!(!cipher.join("confidential.txt").exists());
            let mut second_request = request(&cipher, "gocryptfs", false);
            second_request.password.clear();
            let mut second = Peer::new(&second_request, !headless);
            assert!(matches!(second.next(), vault::Reply::Opened { .. }));
            let vault::Reply::Closed {
                locked, message, ..
            } = first.action("lock")
            else {
                panic!()
            };
            assert!(
                !locked && message.contains("Another RODE window"),
                "{message}"
            );
            assert_eq!(
                fs::read_to_string(&file).unwrap(),
                "RODE encrypted payload 4821"
            );
            // Concurrent close releases one shared view. The final view must
            // verify unmount or retain its lease if namespace checks are denied.
            for peer in [&mut first, &mut second] {
                writeln!(peer.input, "{{\"action\":\"close\"}}").unwrap();
                peer.input.flush().unwrap();
            }
            let replies = [first.next(), second.next()];
            let details = serde_json::to_string(&replies).unwrap();
            let (mut shared, mut locked, mut restricted) = (0, 0, 0);
            for reply in &replies {
                match reply {
                    vault::Reply::Closed { locked: true, .. } => locked += 1,
                    vault::Reply::Closed {
                        locked: false,
                        message,
                        ..
                    } if message.starts_with(
                        "Another RODE window still has this encrypted project open.",
                    ) =>
                    {
                        shared += 1
                    }
                    vault::Reply::Closed {
                        locked: false,
                        message,
                        ..
                    } if message.starts_with(
                        "Cannot verify other mount namespaces; project remains unlocked",
                    ) =>
                    {
                        restricted += 1
                    }
                    _ => panic!(
                        "Unexpected concurrent close reply (first headless={headless}): {details}"
                    ),
                }
            }
            assert_eq!(
                shared, 1,
                "Exactly one concurrent close must release a shared lease (first headless={headless}): {details}"
            );
            assert_eq!(
                locked + restricted,
                1,
                "The final close must lock or explicitly refuse unverifiable namespaces (first headless={headless}): {details}"
            );
            if restricted == 1 {
                // FUSE access does not imply permission to inspect every other
                // same-UID process namespace (e.g. on a hardened CI runner).
                // Refusing to claim a lock is the required production behavior.
                assert_eq!(
                    fs::read_to_string(&file).unwrap(),
                    "RODE encrypted payload 4821"
                );
                let lease = fs::File::open(runtime(&cipher).join("views.lock")).unwrap();
                let result =
                    unsafe { libc::flock(lease.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
                let error = std::io::Error::last_os_error();
                assert_eq!(result, -1, "A refused lock lost the final view lease");
                assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
                drop(lease);
                eprintln!("Host namespace verification prevents a verified lock: {details}");
                // Stop only our lease peers, then normally unmount only this
                // fixture. This cleanup is not a verified RODE lock and never
                // uses force/lazy unmount or relaxes the application guard.
                first.stop();
                second.stop();
                let program = rode::sandbox::find_program("fusermount3")
                    .or_else(|| rode::sandbox::find_program("fusermount"))
                    .expect("FUSE fixture cleanup requires fusermount3/fusermount");
                let mut command = Command::new(program);
                command
                    .args(["-u", "--", &info.mountpoint])
                    .current_dir("/");
                rode::project::run(command, vec![], std::time::Duration::from_secs(10))
                    .unwrap()
                    .checked()
                    .unwrap();
            }
            drop(second);

            assert!(fs::read_to_string(&file).is_err());
            assert!(fs::read_dir(&info.mountpoint).unwrap().next().is_none());
            assert!(fs::write(&file, "never-plaintext").is_err());
        }
        drop(first);
        // Password validation is independent of whether the kernel permits FUSE.
        let mut wrong = request(&cipher, "gocryptfs", false);
        wrong
            .settings
            .mountpoint
            .clone_from(&open.settings.mountpoint);
        wrong.password = "incorrect-password".into();
        let mut peer = Peer::new(&wrong, headless);
        let vault::Reply::Error { message } = peer.next() else {
            panic!()
        };
        assert!(
            message.contains("12") || message.to_lowercase().contains("password"),
            "{message}"
        );
        drop(peer);
        if headless {
            fs::remove_dir(&custom).unwrap();
        }
        cleanup_runtime(&cipher);
    }
}
