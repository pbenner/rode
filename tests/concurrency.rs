//! Local Rust helpers and the headless host helper coordinate on the same file inodes.
#[path = "support/gate.rs"]
mod gate;
use rode::sandbox::PlanExt as _;
#[path = "support/native.rs"]
mod native_peer;

use rode::{
    files::{self, Request},
    persistence,
};
use std::{
    fs,
    io::Write,
    process::{Child, Command, Stdio},
    sync::Arc,
};

fn writer(request: &Request, headless: bool) -> Child {
    let mut command = if headless {
        native_peer::command()
    } else {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rode"));
        command.arg("--file-helper");
        command
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(request).unwrap())
        .unwrap();
    child
}

#[test]
fn simultaneous_existing_file_saves_have_one_winner_across_native_helpers() {
    use std::os::fd::AsRawFd;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("quoted ' 🦀.txt");
    fs::write(&path, "original").unwrap();
    let locked = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    assert_eq!(unsafe { libc::flock(locked.as_raw_fd(), libc::LOCK_EX) }, 0);
    let mut children: Vec<_> = (0..8)
        .map(|i| {
            writer(
                &Request::Write {
                    path: path.to_string_lossy().into(),
                    text: format!("writer-{i}"),
                    expected: Some(files::digest(b"original")),
                },
                i % 2 == 0,
            )
        })
        .collect();
    // The helpers retry nonblocking locks, so /proc/locks has no waiter to
    // observe. A descriptor for this inode acknowledges that a writer reached
    // the protected file; do not hold its finite lock deadline for a fixed sleep.
    use std::{
        os::unix::fs::MetadataExt,
        time::{Duration, Instant},
    };
    let inode = locked.metadata().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let arrived = children.iter().any(|child| {
            fs::read_dir(format!("/proc/{}/fd", child.id())).is_ok_and(|entries| {
                entries.filter_map(Result::ok).any(|entry| {
                    fs::metadata(entry.path())
                        .is_ok_and(|file| file.dev() == inode.dev() && file.ino() == inode.ino())
                })
            })
        });
        if arrived {
            break;
        }
        for child in &mut children {
            assert!(
                child.try_wait().unwrap().is_none(),
                "A writer exited while the inode was locked"
            );
        }
        assert!(
            Instant::now() < deadline,
            "No writer reached the locked inode"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "original",
        "A writer bypassed the existing-file lock"
    );
    drop(locked);
    let mut winners = vec![];
    for (i, child) in children.into_iter().enumerate() {
        let out = child.wait_with_output().unwrap();
        if out.status.success() {
            winners.push(i);
        } else {
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("conflict"),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
    assert_eq!(winners.len(), 1);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("writer-{}", winners[0])
    );
}

#[test]
fn simultaneous_save_as_never_replaces_a_file_another_process_just_created() {
    let root = tempfile::tempdir().unwrap();
    for round in 0..3 {
        let path = root.path().join(format!("new-{round}"));
        let children: Vec<_> = (0..8)
            .map(|i| {
                writer(
                    &Request::Write {
                        path: path.to_string_lossy().into(),
                        text: format!("writer-{i}\n{}", "x".repeat(256 * 1024)),
                        expected: None,
                    },
                    i % 2 == 0,
                )
            })
            .collect();
        let mut winners = vec![];
        for (i, child) in children.into_iter().enumerate() {
            let out = child.wait_with_output().unwrap();
            if out.status.success() {
                winners.push(i);
            } else {
                assert!(String::from_utf8_lossy(&out.stderr).contains("conflict"));
            }
        }
        assert_eq!(winners.len(), 1);
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .starts_with(&format!("writer-{}\n", winners[0]))
        );
    }
}

#[test]
fn editing_the_preferences_file_and_changing_a_setting_cooperate() {
    use eframe::Storage;
    use std::os::fd::AsRawFd;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app.ron");
    let original = "{\"color_theme\":\"phosphor\"}";
    fs::write(&path, original).unwrap();
    let locked = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    unsafe { libc::flock(locked.as_raw_fd(), libc::LOCK_EX) };
    let editor = writer(
        &Request::Write {
            path: path.to_string_lossy().into(),
            text: "{\"color_theme\":\"phosphor\",\"manual\":\"keep\"}".into(),
            expected: Some(files::digest(original.as_bytes())),
        },
        true,
    );
    let mut prefs = persistence::Preferences::open(path.clone(), Arc::new(|| {}));
    prefs.set_string("color_theme", "carbon".into());
    prefs.flush();
    drop(locked);
    let out = editor.wait_with_output().unwrap();
    drop(prefs);
    let values: std::collections::BTreeMap<String, String> =
        ron::de::from_bytes(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(values["color_theme"], "carbon");
    if out.status.success() {
        assert_eq!(values["manual"], "keep");
    } else {
        assert!(String::from_utf8_lossy(&out.stderr).contains("conflict"));
    }
}

#[test]
fn parallel_sandboxed_helpers_do_not_collide_even_with_identical_namespace_pids() {
    let root = tempfile::tempdir().unwrap();
    let plan = native_peer::prepare(
        root.path().to_str().unwrap(),
        &rode::sandbox::Options {
            enabled: true,
            ..Default::default()
        },
    )
    .unwrap();
    if !plan.active {
        eprintln!("Sandbox unavailable: {}", plan.reason);
        return;
    }
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..8)
            .map(|index| {
                let barrier = &barrier;
                let plan = &plan;
                let root = root.path();
                scope.spawn(move || {
                    let path = root.join(format!("file-{index}.txt"));
                    let text = format!("file-{index}\n{}", "x".repeat(2 * 1024 * 1024));
                    barrier.wait();
                    plan.local_request_with_helper(
                        &Request::Write {
                            path: path.to_string_lossy().into(),
                            text: text.clone(),
                            expected: None,
                        },
                        std::path::Path::new(env!("CARGO_BIN_EXE_rode")),
                    )
                    .unwrap();
                    assert_eq!(fs::read_to_string(path).unwrap(), text);
                })
            })
            .collect();
        for job in jobs {
            job.join().unwrap();
        }
    });
    assert_eq!(
        fs::read_dir(root.path()).unwrap().count(),
        8,
        "Temporary files leaked into the project"
    );
}

#[test]
fn release_gates_support_quoted_and_nonprinting_unicode_paths() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("quoted ' \u{e000}");
    fs::create_dir(&root).unwrap();
    let (mut release, gate) = gate::python(&root, "release");
    release.write_all(b"!").unwrap();
    let mut command = Command::new("/usr/bin/python3");
    command.args(["-c", &format!("{gate}\nprint('released')")]);
    let output = rode::project::run(command, vec![], std::time::Duration::from_secs(5))
        .unwrap()
        .checked()
        .unwrap();
    assert_eq!(output, "released\n");
}

#[test]
fn concurrent_environment_creation_reserves_the_folder_once() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let program = root.path().join("gated-python");
    let ready = root.path().join("python-ready");
    let (mut release, gate) = gate::python(root.path(), "python-release");
    fs::write(
        &program,
        format!("#!/usr/bin/python3\nimport os, sys\nfrom pathlib import Path\nPath({}).write_text('ready')\n{gate}\nos.execv('/usr/bin/python3', ['/usr/bin/python3', *sys.argv[1:]])\n", serde_json::to_string(ready.to_str().unwrap()).unwrap()),
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let request = Request::Tool {
        request: rode::project::Request::CreateEnvironment {
            root: root.path().to_string_lossy().into(),
            path: ".venv".into(),
            python: program.to_string_lossy().into(),
            with_pip: false,
        },
    };
    let mut first = writer(&request, false);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !ready.exists() {
        assert!(
            first.try_wait().unwrap().is_none(),
            "Environment creator exited before readiness"
        );
        assert!(
            std::time::Instant::now() < until,
            "Environment creator never reached its gate"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        first.try_wait().unwrap().is_none(),
        "Creator finished before its release"
    );
    let mut second = writer(&request, true);
    while second.try_wait().unwrap().is_none() {
        assert!(
            std::time::Instant::now() < until,
            "Competing creation waited on the first creator instead of rejecting its reservation"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let second = second.wait_with_output().unwrap();
    assert!(
        !second.status.success(),
        "Competing creation ignored the held reservation"
    );
    release.write_all(b"!").unwrap();
    let outputs = [first.wait_with_output().unwrap(), second];
    assert_eq!(outputs.iter().filter(|o| o.status.success()).count(), 1);
    for output in &outputs {
        if !output.status.success() {
            assert!(String::from_utf8_lossy(&output.stderr).contains("already exist"));
        }
    }
    assert!(root.path().join(".venv/pyvenv.cfg").exists());
}
