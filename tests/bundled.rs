//! Native runtime selection and streamed, atomic SSH-cache publication without a
//! model, user credentials, Node.js, VS Code or a real SSH account.
use rode::{
    agent::{Config, Provider},
    files, project,
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::Path,
    process::Command,
    time::Duration,
};

fn private_fixture() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn private_directories(path: &Path) {
    // Set every new ancestor's mode without changing the process-wide umask.
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .unwrap();
}

fn call(root: &Path, spec: &Value, input: Vec<u8>) -> project::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rode-sessiond"));
    command
        .arg("--runtime-cache")
        .env("RODE_CODEX_CACHE", root)
        .env("RODE_CLAUDE_CACHE", root);
    let mut bytes = serde_json::to_vec(spec).unwrap();
    bytes.push(b'\n');
    bytes.extend(input);
    project::run(command, bytes, Duration::from_secs(10)).unwrap()
}
fn fixture() -> (tempfile::TempDir, Vec<u8>, Value) {
    let root = private_fixture();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let bytes = fs::read("/usr/bin/true").unwrap();
    let target = json!({"size":bytes.len(),"sha256":files::digest(&bytes)});
    let spec = json!({"version":"0-fixture","action":"install",
        "targets":{"x86_64":target,"aarch64":target},
        "notices":[{"file":"LICENSE","sha256":files::digest(b"fixture license\n")}],
        "notice_data":{"LICENSE":"fixture license\n"}});
    (root, bytes, spec)
}

#[test]
fn claude_cache_deploys_the_adapter_and_cli_without_reusing_codex_or_accepting_foreign_helpers() {
    let (root, bytes, mut spec) = fixture();
    let old: Value =
        serde_json::from_str(&call(root.path(), &spec, bytes.clone()).checked().unwrap()).unwrap();
    spec["runtime"] = "claude".into();
    for arch in ["x86_64", "aarch64"] {
        spec["targets"][arch]["helpers"] =
            json!({"claude": {"size":bytes.len(), "sha256":files::digest(&bytes)}});
    }
    let payload = [bytes.as_slice(), bytes.as_slice()].concat();
    let installed: Value =
        serde_json::from_str(&call(root.path(), &spec, payload.clone()).checked().unwrap())
            .unwrap();
    assert_eq!(installed["runtime"], "claude");
    let executable = Path::new(installed["executable"].as_str().unwrap());
    assert!(executable.ends_with("claude-agent-acp"));
    assert_ne!(installed["executable"], old["executable"]);
    assert_eq!(
        fs::read(executable.with_file_name("claude")).unwrap(),
        bytes
    );
    spec["action"] = "probe".into();
    let ready: Value =
        serde_json::from_str(&call(root.path(), &spec, vec![]).checked().unwrap()).unwrap();
    assert_eq!(ready["cached"], true);
    for arch in ["x86_64", "aarch64"] {
        spec["targets"][arch]["helpers"]["codex-code-mode-host"] =
            json!({"size":bytes.len(), "sha256":files::digest(&bytes)});
    }
    assert!(!call(root.path(), &spec, vec![]).success());
    assert!(executable.is_file());
}

#[test]
fn complete_runtime_transfer_includes_helpers_and_does_not_reuse_a_main_only_cache() {
    let (root, bytes, old) = fixture();
    let cache = root.path().join("cache");
    let previous: Value =
        serde_json::from_str(&call(&cache, &old, bytes.clone()).checked().unwrap()).unwrap();
    let helper = b"#!/bin/sh\necho code-mode-fixture\n";
    let executor = b"#!/bin/sh\necho executor-fixture\n";
    let mut spec = old.clone();
    for arch in ["x86_64", "aarch64"] {
        spec["targets"][arch]["helpers"] = json!({
            "codex-code-mode-host": {"size":helper.len(), "sha256":files::digest(helper)},
            "codex-exec-server": {"size":executor.len(), "sha256":files::digest(executor)}
        });
    }
    let payload = [bytes.as_slice(), helper, executor].concat();
    let complete: Value =
        serde_json::from_str(&call(&cache, &spec, payload.clone()).checked().unwrap()).unwrap();
    assert_ne!(previous["executable"], complete["executable"]);
    let directory = Path::new(complete["executable"].as_str().unwrap())
        .parent()
        .unwrap();
    for (name, expected) in [
        ("codex-code-mode-host", helper.as_slice()),
        ("codex-exec-server", executor.as_slice()),
    ] {
        assert_eq!(fs::read(directory.join(name)).unwrap(), expected);
        assert!(
            fs::metadata(directory.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o111
                != 0
        );
    }
    let mut probe = spec.clone();
    probe["action"] = "probe".into();
    assert_eq!(
        serde_json::from_str::<Value>(&call(&cache, &probe, vec![]).checked().unwrap()).unwrap()["cached"],
        true
    );
    for corrupt in [
        payload[..payload.len() - 1].to_vec(),
        [payload.as_slice(), b"extra"].concat(),
    ] {
        let other = root.path().join("incomplete");
        assert!(!call(&other, &spec, corrupt).success());
        assert!(
            !other
                .join("0-fixture")
                .join(std::env::consts::ARCH)
                .join(directory.file_name().unwrap())
                .exists()
        );
    }
    fs::write(directory.join("codex-code-mode-host"), "changed").unwrap();
    assert!(!call(&cache, &probe, vec![]).success());
    assert!(Path::new(previous["executable"].as_str().unwrap()).is_file());
}

#[test]
fn defaults_and_old_preferences_select_bundled_codex_but_overrides_remain_literal() {
    for provider in [Provider::Codex, Provider::Local] {
        for program in ["auto", "codex", ""] {
            let config = Config {
                provider,
                codex: program.into(),
                local_model: "fixture".into(),
                ..Default::default()
            };
            assert_eq!(config.argv().unwrap()[0], "@rode/codex");
        }
        for program in ["/custom/codex", "./tools/codex", "custom-codex"] {
            let config = Config {
                provider,
                codex: program.into(),
                local_model: "fixture".into(),
                ..Default::default()
            };
            assert_eq!(config.argv().unwrap()[0], program);
        }
    }
}

#[test]
fn streamed_cache_is_atomic_reusable_and_shared_between_concurrent_clients() {
    let (root, bytes, spec) = fixture();
    let cache = root.path().join("cache");
    let barrier = std::sync::Barrier::new(3);
    std::thread::scope(|scope| {
        for _ in 0..3 {
            let (bytes, spec, cache, barrier) = (bytes.clone(), &spec, &cache, &barrier);
            scope.spawn(move || {
                barrier.wait();
                call(cache, spec, bytes).checked().unwrap();
            });
        }
    });
    let first = call(&cache, &spec, bytes.clone()).checked().unwrap();
    let executable = serde_json::from_str::<Value>(&first).unwrap()["executable"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut probe = spec.clone();
    probe["action"] = "probe".into();
    let info: Value =
        serde_json::from_str(&call(&cache, &probe, vec![]).checked().unwrap()).unwrap();
    assert_eq!(info["cached"], true);
    assert_eq!(fs::read(&executable).unwrap(), bytes);
    assert_eq!(
        fs::read_to_string(Path::new(&executable).with_file_name("LICENSE")).unwrap(),
        "fixture license\n"
    );
    std::thread::scope(|scope| {
        for _ in 0..3 {
            let bytes = bytes.clone();
            let spec = &spec;
            let cache = &cache;
            scope.spawn(move || {
                call(cache, spec, bytes).checked().unwrap();
            });
        }
    });
    // Valid bytes cannot conceal an unexpected file in the automatic sandbox grant.
    fs::write(
        Path::new(&executable).with_file_name("unrelated-private-file"),
        "private",
    )
    .unwrap();
    let output = call(&cache, &probe, vec![]);
    assert!(!output.success());
    assert!(output.stderr.contains("Unexpected runtime files"));
}

#[test]
fn cached_uploads_are_fully_verified_without_waiting_for_running_jobs_or_installers() {
    use std::os::fd::AsRawFd;
    let (root, mut bytes, mut spec) = fixture();
    // Exceed pipe capacity so returning before consuming the upload reliably
    // breaks the sender, even when the artifact was already deployed.
    bytes.resize(2 * 1024 * 1024, 0);
    for arch in ["x86_64", "aarch64"] {
        spec["targets"][arch] = json!({"size":bytes.len(),"sha256":files::digest(&bytes)});
    }
    let cache = root.path().join("cache");
    let installed: Value =
        serde_json::from_str(&call(&cache, &spec, bytes.clone()).checked().unwrap()).unwrap();
    let executable = Path::new(installed["executable"].as_str().unwrap());
    let live = rode_host_core::runtime_cache::retention::retain(executable)
        .unwrap()
        .unwrap();
    let directory = executable.parent().unwrap();
    let key = directory.file_name().unwrap().to_str().unwrap();
    let architecture = directory.parent().unwrap();
    let deployment = rode_host_core::locking::open_private(
        &architecture.join(format!("{key}.lock")),
        rode_host_core::locking::PrivateFile::Existing,
    )
    .unwrap();
    assert_eq!(
        unsafe { libc::flock(deployment.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0,
        "A running job must not hold the deployment lock"
    );
    // Cache hits use only the lifetime lease, even with an installer present.
    call(&cache, &spec, bytes.clone()).checked().unwrap();
    for bad in [
        bytes[..bytes.len() - 1].to_vec(),
        [bytes.as_slice(), b"extra"].concat(),
        vec![1; bytes.len()],
    ] {
        assert!(
            !call(&cache, &spec, bad).success(),
            "A cache hit accepted a corrupt upload"
        );
    }
    assert_eq!(fs::read(executable).unwrap(), bytes);
    drop(deployment);
    drop(live);
}

#[test]
fn corrupt_truncated_and_excess_transfers_never_publish_or_replace_a_valid_runtime() {
    let (root, bytes, spec) = fixture();
    let cache = root.path().join("cache");
    call(&cache, &spec, bytes.clone()).checked().unwrap();
    for (index, bad) in [
        bytes[..bytes.len() - 1].to_vec(),
        vec![0; bytes.len()],
        [bytes.as_slice(), b"extra"].concat(),
    ]
    .into_iter()
    .enumerate()
    {
        let mut request = spec.clone();
        request["version"] = format!("0-bad-{index}").into();
        let output = call(&cache, &request, bad);
        assert!(!output.success(), "Invalid transfer was accepted");
        assert!(
            !output.stderr.is_empty(),
            "Invalid transfer must explain the failure"
        );
        let architecture = std::env::consts::ARCH;
        let directory = cache.join(format!("0-bad-{index}")).join(architecture);
        assert!(!directory.join(files::digest(&bytes)).exists());
        assert!(!fs::read_dir(directory).unwrap().any(|p| {
            p.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".incoming-")
        }));
    }
    let mut probe = spec.clone();
    probe["action"] = "probe".into();
    assert_eq!(
        serde_json::from_str::<Value>(&call(&cache, &probe, vec![]).checked().unwrap()).unwrap()["cached"],
        true
    );
}

#[test]
fn runtime_cache_rejects_private_leaves_beneath_writable_ancestors() {
    let (root, bytes, mut spec) = fixture();
    let shared = root.path().join("shared");
    let home = shared.join("private-home");
    fs::create_dir_all(&home).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    let cache = home.join("codex");
    for action in ["probe", "install"] {
        spec["action"] = action.into();
        let output = call(&cache, &spec, bytes.clone());
        assert!(!output.success());
        assert!(output.stderr.contains("writable by another user"));
        assert!(!cache.exists());
    }
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(call(&cache, &spec, bytes).success());
}

#[test]
fn cache_symlinks_and_modified_executables_are_rejected() {
    use std::os::unix::fs::symlink;
    let (root, bytes, spec) = fixture();
    let victim = root.path().join("victim");
    fs::create_dir(&victim).unwrap();
    fs::write(victim.join("keep"), "untouched").unwrap();
    let cache = root.path().join("cache");
    symlink(&victim, &cache).unwrap();
    let output = call(&cache, &spec, bytes.clone());
    assert!(!output.success());
    assert!(
        output
            .stderr
            .contains("Unsafe agent runtime cache directory")
    );
    assert_eq!(
        fs::read_to_string(victim.join("keep")).unwrap(),
        "untouched"
    );
    fs::remove_file(&cache).unwrap();
    let output: Value =
        serde_json::from_str(&call(&cache, &spec, bytes.clone()).checked().unwrap()).unwrap();
    let executable = output["executable"].as_str().unwrap();
    fs::write(executable, vec![0; bytes.len()]).unwrap();
    let mut probe = spec.clone();
    probe["action"] = "probe".into();
    let output = call(&cache, &probe, vec![]);
    assert!(!output.success());
    assert!(output.stderr.contains("SHA-256"));
}

#[test]
fn a_changed_local_bundle_is_never_executed() {
    use std::os::unix::fs::PermissionsExt;
    let root = private_fixture();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let marker = root.path().join("executed");
    let binary = root.path().join("codex");
    fs::write(
        &binary,
        format!(
            "#!/bin/sh\ntouch {}\n",
            rode::ssh::quote(marker.to_str().unwrap())
        ),
    )
    .unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        root.path().join("manifest.json"),
        include_str!("../packaging/codex.json"),
    )
    .unwrap();
    fs::set_permissions(
        root.path().join("manifest.json"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rode"));
    command
        .args(["--codex", "--version"])
        .env("RODE_CODEX_BUNDLE", root.path());
    let output = project::run(command, vec![], Duration::from_secs(5)).unwrap();
    assert!(!output.success());
    assert!(output.stderr.contains("SHA-256"), "{}", output.stderr);
    assert!(!marker.exists());
}

fn write_runtime(directory: &Path, architecture: &str) -> Value {
    private_directories(directory);
    fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
    let bytes = b"#!/bin/sh\nprintf 'optional-runtime-fixture\\n'\n";
    fs::write(directory.join("codex"), bytes).unwrap();
    fs::set_permissions(directory.join("codex"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(directory.join("LICENSE"), "fixture license\n").unwrap();
    let manifest = json!({"version":"9-independent-fixture",
        "targets":{architecture:{"size":bytes.len(),"sha256":files::digest(bytes)}},
        "notices":[{"file":"LICENSE","sha256":files::digest(b"fixture license\n")}]});
    fs::write(directory.join("manifest.json"), manifest.to_string()).unwrap();
    for name in ["manifest.json", "LICENSE"] {
        fs::set_permissions(directory.join(name), fs::Permissions::from_mode(0o644)).unwrap();
    }
    manifest
}

#[test]
fn user_runtime_discovery_rejects_a_writable_ancestor_before_execution() {
    let root = private_fixture();
    let editor = root.path().join("rode");
    fs::copy(env!("CARGO_BIN_EXE_rode"), &editor).unwrap();
    let shared = root.path().join("shared");
    let data = shared.join("private-data");
    let base = data.join("rode/codex");
    let directory = base
        .join("9-independent-fixture")
        .join(std::env::consts::ARCH);
    let manifest = write_runtime(&directory, std::env::consts::ARCH);
    fs::set_permissions(&data, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(base.join("manifest.json"), manifest.to_string()).unwrap();
    fs::set_permissions(
        base.join("manifest.json"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let call = || {
        let mut command = Command::new(&editor);
        command
            .args(["--codex", "--version"])
            .env("XDG_DATA_HOME", &data)
            .env_remove("RODE_CODEX_BUNDLE");
        project::run(command, vec![], Duration::from_secs(5)).unwrap()
    };
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
    let output = call();
    assert!(!output.success());
    assert!(
        output.stderr.contains("writable by another user"),
        "{}",
        output.stderr
    );
    assert!(!output.stdout.contains("optional-runtime-fixture"));
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(call().checked().unwrap().trim(), "optional-runtime-fixture");
}

#[test]
fn runtime_manifest_selects_its_own_pinned_version_without_an_editor_rebuild() {
    let root = private_fixture();
    let bin = root.path().join("usr/bin");
    private_directories(&bin);
    let editor = bin.join("rode");
    fs::copy(env!("CARGO_BIN_EXE_rode"), &editor).unwrap();
    let base = root.path().join("usr/lib/rode/codex");
    let directory = base
        .join("9-independent-fixture")
        .join(std::env::consts::ARCH);
    let manifest = write_runtime(&directory, std::env::consts::ARCH);
    fs::set_permissions(&base, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(base.join("manifest.json"), manifest.to_string()).unwrap();
    fs::set_permissions(
        base.join("manifest.json"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let mut command = Command::new(&editor);
    command
        .args(["--codex", "--version"])
        .env_remove("RODE_CODEX_BUNDLE");
    assert_eq!(
        project::run(command, vec![], Duration::from_secs(5))
            .unwrap()
            .checked()
            .unwrap()
            .trim(),
        "optional-runtime-fixture"
    );
    // A damaged selector never redirects execution to a different payload.
    let mut damaged = manifest;
    damaged["version"] = "../outside".into();
    fs::write(base.join("manifest.json"), damaged.to_string()).unwrap();
    let mut command = Command::new(&editor);
    command
        .args(["--codex", "--version"])
        .env_remove("RODE_CODEX_BUNDLE");
    let output = project::run(command, vec![], Duration::from_secs(5)).unwrap();
    assert!(!output.success());
    assert!(
        output.stderr.contains("Invalid runtime version"),
        "{}",
        output.stderr
    );
}

#[test]
fn cargo_installed_editors_find_user_runtimes_and_reject_damaged_selectors() {
    for data_setting in [Some("absolute"), None, Some(""), Some("relative")] {
        let root = private_fixture();
        // Cargo's install location has no relationship to the source-build cache.
        let bin = root.path().join("cargo install/bin");
        private_directories(&bin);
        let editor = bin.join("rode");
        fs::copy(env!("CARGO_BIN_EXE_rode"), &editor).unwrap();
        let home = root.path().join("home");
        private_directories(&home);
        let data = if data_setting == Some("absolute") {
            root.path().join("custom user data")
        } else {
            home.join(".local/share")
        };
        let base = data.join("rode/codex");
        let directory = base
            .join("9-independent-fixture")
            .join(std::env::consts::ARCH);
        let manifest = write_runtime(&directory, std::env::consts::ARCH);
        fs::set_permissions(&base, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(base.join("manifest.json"), manifest.to_string()).unwrap();
        fs::set_permissions(
            base.join("manifest.json"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        let invoke = || {
            let mut command = Command::new(&editor);
            command
                .args(["--codex", "--version"])
                .env_remove("RODE_CODEX_BUNDLE")
                .env("HOME", &home)
                .env("PATH", "")
                .current_dir(root.path());
            match data_setting {
                Some("absolute") => command.env("XDG_DATA_HOME", &data),
                Some(value) => command.env("XDG_DATA_HOME", value),
                None => command.env_remove("XDG_DATA_HOME"),
            };
            project::run(command, vec![], Duration::from_secs(5)).unwrap()
        };
        assert_eq!(
            invoke().checked().unwrap().trim(),
            "optional-runtime-fixture"
        );
        // Per-user and portable runtimes share the same fail-closed manifest policy.
        fs::set_permissions(
            base.join("manifest.json"),
            fs::Permissions::from_mode(0o666),
        )
        .unwrap();
        let output = invoke();
        assert!(!output.success());
        assert!(
            output.stderr.contains("Unsafe runtime manifest"),
            "{}",
            output.stderr
        );
    }
}

#[test]
fn a_missing_runtime_architecture_preserves_installed_codex_fallback() {
    let root = private_fixture();
    let bundle = root.path().join("bundle");
    write_runtime(&bundle, "unsupported-fixture");
    let installed = root.path().join("bin");
    fs::create_dir(&installed).unwrap();
    fs::write(
        installed.join("codex"),
        "#!/bin/sh\necho installed-fallback\n",
    )
    .unwrap();
    fs::set_permissions(installed.join("codex"), fs::Permissions::from_mode(0o755)).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rode"));
    command
        .args(["--codex", "--version"])
        .env("RODE_CODEX_BUNDLE", &bundle)
        .env("PATH", installed);
    assert_eq!(
        project::run(command, vec![], Duration::from_secs(5))
            .unwrap()
            .checked()
            .unwrap()
            .trim(),
        "installed-fallback"
    );
    let mut command = Command::new(env!("CARGO_BIN_EXE_rode"));
    command
        .args(["--codex", "--version"])
        .env("RODE_CODEX_BUNDLE", &bundle)
        .env("PATH", "")
        .env("HOME", root.path());
    let output = project::run(command, vec![], Duration::from_secs(5)).unwrap();
    assert!(!output.success());
    assert!(output.stderr.contains("Install Codex"), "{}", output.stderr);
}

#[test]
fn host_discovery_needs_no_runtime_pin_and_does_not_modify_the_cache() {
    let root = private_fixture();
    let cache = root.path().join("absent-cache");
    let response: Value = serde_json::from_str(
        &call(&cache, &json!({"action":"host"}), vec![])
            .checked()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(response["architecture"], std::env::consts::ARCH);
    assert_eq!(response["platform"], "linux");
    assert!(!cache.exists());
}
