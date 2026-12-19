use super::*;
use std::{fs, os::unix::fs::PermissionsExt};

fn launch(root: &Path, provider: Provider, program: &Path) -> Launch {
    let program = program.to_string_lossy().into_owned();
    Launch {
        config: super::super::Config {
            provider,
            codex: program.clone(),
            claude_program: program,
            ..Default::default()
        },
        plan: crate::sandbox::Plan {
            root: root.to_string_lossy().into_owned(),
            ..Default::default()
        },
        remote: None,
        python: "off".into(),
    }
}

fn wait(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "Timed out waiting for login fixture"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn browser_login_preserves_complete_oauth_urls_across_terminal_wrapping() {
    let url = format!(
        "https://auth.openai.com/oauth/authorize?response_type=code&client_id=fixture&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&scope=openid%20profile&code_challenge={}&state=fixture-state",
        "a".repeat(128)
    );
    for columns in [30, 80, 160] {
        let mut parser = vt100::Parser::new(30, columns, 0);
        parser.process(format!("Starting local login server on http://localhost:1455.\r\nOpen this URL to authenticate:\r\n{url}\r\n").as_bytes());
        assert_eq!(
            login_url(&parser.screen().contents(), Provider::Codex).as_deref(),
            Some(url.as_str())
        );
    }
    let device = "https://auth.openai.com/codex/device";
    assert_eq!(
        login_url(
            &format!("Open `{device}` and enter the code"),
            Provider::Codex
        )
        .as_deref(),
        Some(device)
    );
    let claude = "https://claude.ai/oauth/authorize?client_id=fixture&state=keep-all";
    assert_eq!(login_url(claude, Provider::Claude).as_deref(), Some(claude));
    for invalid in [
        "https://openai.com",
        "https://auth.openai.com/",
        "http://auth.openai.com/authorize",
        "https://auth.openai.com.attacker.test/authorize",
        "https://localhost:1455/auth/callback",
    ] {
        assert!(login_url(invalid, Provider::Codex).is_none(), "{invalid}");
    }
    assert!(login_url(claude, Provider::Codex).is_none());

    let retried = format!("{url}\r\nThe login expired.\r\n{url}&retry=latest\r\n");
    assert_eq!(
        login_url(&retried, Provider::Codex),
        Some(format!("{url}&retry=latest"))
    );
}

#[test]
fn api_keys_use_private_rpc_without_terminal_echo_and_redact_rejections() {
    let ctx = egui::Context::default();
    let long_secret = format!("sk-rode-{}-end", "private".repeat(500));
    for (rejected, transport_error, secret) in [
        (false, false, "sk-rode-fixture-secret-only"),
        (true, false, "sk-rode-fixture-secret-only"),
        (true, true, "sk-rode-fixture-\"quoted\""),
        (true, true, long_secret.as_str()),
    ] {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("fake-codex");
        fs::write(&program, r##"#!/usr/bin/env python3
import hashlib, json, pathlib, sys
pathlib.Path('argv.json').write_text(json.dumps(sys.argv[1:]))
for line in sys.stdin:
    message = json.loads(line)
    if 'method' not in message:
        assert message['id'] == 1 and message['error']['code'] == -32601
        pathlib.Path('tool-denied').write_text('denied')
        continue
    method = message['method']
    if method == 'initialize':
        print(json.dumps({'id': 1, 'method': 'item/commandExecution/requestApproval', 'params': {}}), flush=True)
        print(json.dumps({'id': message['id'], 'result': {}}), flush=True)
    elif method == 'account/login/start':
        assert message['params']['type'] == 'apiKey'
        key = message['params']['apiKey']
        pathlib.Path('received.json').write_text(json.dumps({'digest': hashlib.sha256(key.encode()).hexdigest()}))
        if pathlib.Path('transport-error').exists():
            print(json.dumps(key), file=sys.stderr, flush=True)
            sys.exit(1)
        reply = {'id': message['id'], 'result': {'type': 'apiKey'}}
        if pathlib.Path('reject').exists():
            reply = {'id': message['id'], 'error': {'message': 'Rejected: ' + key}}
        print(json.dumps(reply), flush=True)
"##).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        if rejected {
            fs::write(root.path().join("reject"), "").unwrap();
        }
        if transport_error {
            fs::write(root.path().join("transport-error"), "").unwrap();
        }
        let original = launch(root.path(), Provider::Codex, &program);
        let mut job = Job::api_key(original.clone(), Zeroizing::new(secret.into()), &ctx).unwrap();
        wait(|| {
            job.poll();
            job.complete || !job.error.is_empty()
        });
        assert_eq!(job.complete, !rejected, "{}", job.error);
        assert!(job.session.is_none(), "API keys must never enter a PTY");
        assert!(!job.error.contains(secret));
        assert!(!job.error.contains(&serde_json::to_string(secret).unwrap()));
        assert!(
            !job.error.contains("private"),
            "Stderr chunks exposed a key fragment"
        );
        if rejected && !transport_error {
            assert!(job.error.contains("[redacted]"));
        }
        let recorded = fs::read_to_string(root.path().join("received.json")).unwrap();
        use sha2::Digest;
        assert!(recorded.contains(&format!("{:x}", sha2::Sha256::digest(secret))));
        let argv = fs::read_to_string(root.path().join("argv.json")).unwrap();
        assert!(!argv.contains(secret));
        assert!(argv.contains("app-server"));
        assert!(root.path().join("tool-denied").exists());
        wait(|| job.done.load(Ordering::Acquire));
        assert!(original.plan.prefix.is_empty());
    }
}

#[test]
fn cancelled_api_key_login_stops_its_owned_process() {
    let root = tempfile::tempdir().unwrap();
    let program = root.path().join("waiting-codex");
    fs::write(
        &program,
        r##"#!/usr/bin/env python3
import json, os, pathlib, sys
for line in sys.stdin:
    message = json.loads(line)
    if message['method'] == 'initialize':
        print(json.dumps({'id': message['id'], 'result': {}}), flush=True)
    elif message['method'] == 'account/login/start':
        pathlib.Path('waiting.tmp').write_text(str(os.getpid()))
        pathlib.Path('waiting.tmp').replace('waiting')
"##,
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let ctx = egui::Context::default();
    let mut job = Job::api_key(
        launch(root.path(), Provider::Codex, &program),
        Zeroizing::new("sk-cancel-fixture".into()),
        &ctx,
    )
    .unwrap();
    wait(|| {
        job.poll();
        assert!(job.error.is_empty(), "{}", job.error);
        root.path().join("waiting").exists()
    });
    let pid: i32 = fs::read_to_string(root.path().join("waiting"))
        .unwrap()
        .parse()
        .unwrap();
    let done = job.done.clone();
    drop(job);
    wait(|| done.load(Ordering::Acquire));
    assert!(
        unsafe { libc::kill(pid, 0) } != 0,
        "Cleanup was acknowledged before the login process exited"
    );
}

#[test]
fn login_arguments_are_literal_and_never_execute_substitutions() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join("unexpected");
    let argument = format!("a 'quoted' $(touch {}) `false` ; $HOME", marker.display());
    let command =
        login_command(&["/usr/bin/printf".into(), "%s".into(), argument.clone()]).unwrap();
    let output = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), argument);
    assert!(!marker.exists());
    assert!(login_command(&["bad\ncommand".into()]).is_err());
    assert!(login_command(&[]).is_err());
    assert!(login_command(&["provider".into(), "x".repeat(4096)]).is_err());
    assert!(
        login_command(&["~/my tools/codex".into(), "login".into()])
            .unwrap()
            .starts_with("exec \"$HOME\"/")
    );
}

#[test]
fn account_directories_use_the_project_host_home_and_explicit_overrides() {
    use bundled::Kind::{Claude, Codex};
    let paths =
        |kind, directory| configuration_paths(kind, "/remote/home", directory, "/project").unwrap();
    assert_eq!(
        paths(Codex, None),
        vec![PathBuf::from("/remote/home/.codex")]
    );
    assert_eq!(
        paths(Claude, None),
        vec![
            PathBuf::from("/remote/home/.claude"),
            PathBuf::from("/remote/home/.claude.json")
        ]
    );
    assert_eq!(
        paths(Claude, Some("~/private/../claude")),
        vec![
            PathBuf::from("/remote/home/claude"),
            PathBuf::from("/remote/home/claude/.claude.json")
        ]
    );
    assert_eq!(
        paths(Codex, Some("./account")),
        vec![PathBuf::from("/project/account")]
    );
    assert!(configuration_paths(Codex, "relative", None, "/project").is_err());
}

#[test]
fn sandbox_login_rejects_ephemeral_credentials_and_preserves_policy() {
    let mut launch = launch(
        Path::new("/project"),
        Provider::Codex,
        Path::new("/fixture"),
    );
    launch.plan.active = true;
    launch
        .plan
        .environment
        .variables
        .insert("HOME".into(), "/account".into());
    launch
        .plan
        .environment
        .variables
        .insert("CODEX_HOME".into(), "/account/codex".into());
    launch.plan.prefix = ["bwrap", "--share-net", "--tmpfs", "/account", "--"]
        .map(String::from)
        .to_vec();
    let original = launch.plan.prefix.clone();
    let error = check_storage(bundled::Kind::Codex, &launch, &AtomicBool::new(false))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("Read + write access to /account/codex"),
        "{error}"
    );
    assert_eq!(launch.plan.prefix, original);
    launch.plan.prefix.splice(
        4..4,
        ["--bind", "/persistent", "/account/codex"].map(String::from),
    );
    check_storage(bundled::Kind::Codex, &launch, &AtomicBool::new(false)).unwrap();
    launch.plan.prefix.retain(|arg| arg != "--share-net");
    assert!(
        check_storage(bundled::Kind::Codex, &launch, &AtomicBool::new(false))
            .unwrap_err()
            .to_string()
            .contains("network access")
    );
}

#[test]
fn provider_logins_use_a_separate_native_session_and_clean_up_on_close() {
    let ctx = egui::Context::default();
    // The test runner supplies a private HOME/session-service directory. Each
    // login also has a distinct project and fake CLI: no real account is used.
    for (provider, device, expected) in [
        (Provider::Codex, false, "login\n"),
        (Provider::Codex, true, "login\n--device-auth\n"),
        (Provider::Claude, false, "--cli\nauth\nlogin\n"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("fake provider 'cli'");
        fs::write(&program, "#!/bin/sh\nprintf '%s\\n' \"$@\" > args\nprintf 'LOGIN READY\\n'\nread -r answer\nprintf '%s' \"$answer\" > answer\nprintf 'LOGIN DECLINED\\n'\nexit 1\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let launch = launch(root.path(), provider, &program);
        let original = launch.plan.prefix.clone();
        let mut job = Job::start(launch.clone(), device, &ctx).unwrap();
        wait(|| {
            job.poll();
            assert!(job.error.is_empty(), "{}", job.error);
            job.session
                .as_ref()
                .is_some_and(|session| session.terminal.contents().contains("LOGIN READY"))
        });
        assert_eq!(
            fs::read_to_string(root.path().join("args")).unwrap(),
            expected
        );
        let session = job.session.as_ref().unwrap();
        assert!(!session.terminal.persistent());
        session
            .terminal
            .send(b"test-only response\n".to_vec())
            .unwrap();
        wait(|| !job.session.as_ref().unwrap().terminal.is_alive());
        assert_eq!(
            fs::read_to_string(root.path().join("answer")).unwrap(),
            "test-only response"
        );
        assert!(
            job.session
                .as_ref()
                .unwrap()
                .terminal
                .contents()
                .contains("LOGIN DECLINED")
        );
        let (id, _) = job
            .session
            .as_ref()
            .unwrap()
            ._lease
            .identity
            .clone()
            .unwrap();
        let done = job.done.clone();
        drop(job);
        wait(|| done.load(Ordering::Acquire));
        let reply = sessions::on_host(&launch.plan, None, sessions::Operation::List).unwrap();
        let rode_session::Response::Sessions(infos) = reply.response else {
            panic!("Expected sessions");
        };
        assert!(infos.iter().all(|info| info.id != id || !info.alive));
        assert_eq!(launch.plan.prefix, original);
    }
}

#[test]
fn cancelled_login_ends_only_its_own_native_session() {
    let root = tempfile::tempdir().unwrap();
    let program = root.path().join("waiting-cli");
    fs::write(
        &program,
        "#!/bin/sh\nprintf 'WAITING FOR LOGIN\\n'\nread -r answer\n",
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let launch = launch(root.path(), Provider::Codex, &program);
    let ctx = egui::Context::default();
    let mut first = Job::start(launch.clone(), false, &ctx).unwrap();
    let mut second = Job::start(launch.clone(), false, &ctx).unwrap();
    wait(|| {
        first.poll();
        second.poll();
        assert!(
            first.error.is_empty() && second.error.is_empty(),
            "{} {}",
            first.error,
            second.error
        );
        [&first, &second].iter().all(|job| {
            job.session
                .as_ref()
                .is_some_and(|s| s.terminal.contents().contains("WAITING FOR LOGIN"))
        })
    });
    let done = first.done.clone();
    drop(first);
    wait(|| done.load(Ordering::Acquire));
    assert!(second.session.as_ref().unwrap().terminal.is_alive());
    second
        .session
        .as_ref()
        .unwrap()
        .terminal
        .send(b"finish\n".to_vec())
        .unwrap();
    wait(|| !second.session.as_ref().unwrap().terminal.is_alive());
    let done = second.done.clone();
    drop(second);
    wait(|| done.load(Ordering::Acquire));
}
