//! History is agent-owned: browsing never sends a prompt, and restore replaces
//! the current process only after a project-validated acknowledgement and replay.

#[path = "support/agent.rs"]
mod agent_peer;
#[path = "support/native.rs"]
mod native_peer;

use rode::{
    agent::{
        Access, Approval, Launch, Provider,
        history::{Browser, Scope},
        protocol::{Chat, Role},
    },
    sandbox,
};
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

fn fixture(provider: Provider, isolated: bool) -> (tempfile::TempDir, Launch) {
    let temp = tempfile::tempdir().unwrap();
    let program = temp.path().join("agent.py");
    fs::write(&program, include_str!("fixtures/agent.py")).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let launch = Launch {
        config: agent_peer::config(provider, &program),
        plan: native_peer::prepare(
            temp.path().to_str().unwrap(),
            &sandbox::Options {
                enabled: isolated,
                ..Default::default()
            },
        )
        .unwrap(),
        remote: None,
        python: "off".into(),
    };
    (temp, launch)
}
#[track_caller]
fn wait(browser: &mut Browser) {
    let until = Instant::now() + Duration::from_secs(10);
    while browser.busy {
        browser.poll();
        assert!(Instant::now() < until, "{}", browser.status);
        std::thread::sleep(Duration::from_millis(5));
    }
}
#[track_caller]
fn wait_chat(chat: &mut Chat) {
    let until = Instant::now() + Duration::from_secs(10);
    while chat.busy {
        chat.poll();
        assert!(Instant::now() < until, "{}", chat.status);
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn log(root: &Path) -> Vec<Value> {
    fs::read_to_string(root.join("agent-rpc.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn options(root: &Path, value: Value) {
    let pending = root.join("history-fixture.tmp");
    fs::write(&pending, value.to_string()).unwrap();
    fs::rename(pending, root.join("history-fixture.json")).unwrap();
}

#[test]
fn fixture_snapshots_remain_complete_while_a_replacement_is_being_written() {
    // Exercise the exact read-after-truncate interleaving without timing sleeps.
    // Extract only the fixture helper, so this check never starts an agent/model.
    let source = r#"
import ast, contextlib, json, os, sys, tempfile, threading
from pathlib import Path
original_open = Path.open
for filename, helper in zip(sys.argv[1:], ['metadata', 'snapshot']):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        fixture = ast.parse(Path(filename).read_text())
        node = next(node for node in fixture.body if isinstance(node, ast.FunctionDef) and node.name == helper)
        namespace = dict(root=root, os=os, threading=threading)
        exec(compile(ast.Module(body=[node], type_ignores=[]), '<fixture-snapshot>', 'exec'), namespace)
        path = root / 'snapshot.json'
        path.write_text('["saved-0"]')
        @contextlib.contextmanager
        def observed_open(target, mode='r', *args, **kwargs):
            with original_open(target, mode, *args, **kwargs) as stream:
                if 'w' in mode:
                    assert json.loads(path.read_text()) == ['saved-0'], 'snapshot was truncated before publication'
                yield stream
        Path.open = observed_open
        try:
            namespace[helper](path.name, '["saved-0", "saved-1"]')
            assert json.loads(path.read_text()) == ['saved-0', 'saved-1']
            assert not list(root.glob('*.tmp'))
            if helper == 'metadata':
                namespace[helper]('agent-rpc.jsonl', '{"method":"thread/list"}\n', append=True)
                namespace[helper]('agent-rpc.jsonl', '{"method":"thread/read"}\n', append=True)
                assert len((root / 'agent-rpc.jsonl').read_text().splitlines()) == 2
        finally:
            Path.open = original_open
"#;
    let output = std::process::Command::new("python3")
        .args(["-c", source])
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/agent.py"
        ))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/persistent_agent.py"
        ))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn deleted(root: &Path) -> Vec<String> {
    fs::read(root.join("history-deleted.json"))
        .ok()
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
        .unwrap_or_default()
}

#[test]
fn all_project_history_uses_backend_metadata_and_preserves_project_boundaries() {
    for provider in [
        Provider::Codex,
        Provider::Local,
        Provider::Claude,
        Provider::Acp,
    ] {
        let (temp, launch) = fixture(provider, false);
        let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
        wait(&mut browser);
        assert_eq!(browser.scope, Scope::Project);
        assert!(!browser.entries.iter().any(|entry| entry.id == "foreign"));
        browser.load_more().unwrap();
        wait(&mut browser);
        let before = log(temp.path()).len();
        browser.set_scope(Scope::AllProjects).unwrap();
        wait(&mut browser);
        assert_eq!(browser.scope, Scope::AllProjects);
        assert!(!browser.can_delete);
        let foreign = browser
            .entries
            .iter()
            .find(|entry| entry.id == "foreign")
            .unwrap();
        assert_eq!(Path::new(&foreign.cwd), temp.path().parent().unwrap());
        assert!(!browser.is_current_project(foreign));
        let calls = log(temp.path());
        let request = calls[before..]
            .iter()
            .find(|call| {
                matches!(
                    call["method"].as_str(),
                    Some("thread/list" | "session/list")
                )
            })
            .unwrap();
        assert!(request["params"].get("cwd").is_none());
        assert!(
            request["params"].get("cursor").is_none(),
            "Scope changes must reset pagination"
        );
        assert!(browser.resume("foreign").is_err());
        assert!(browser.delete(None, vec![]).is_err());
        assert!(browser.delete(Some("saved-1"), vec![]).is_err());
        assert_eq!(
            log(temp.path()).len(),
            calls.len(),
            "Rejected actions must not reach the backend"
        );
        browser.load_more().unwrap();
        wait(&mut browser);
        assert!(browser.entries.iter().any(|entry| entry.id == "saved-2"));
        browser.set_scope(Scope::Project).unwrap();
        wait(&mut browser);
        assert!(browser.can_delete);
        assert!(
            browser
                .entries
                .iter()
                .all(|entry| browser.is_current_project(entry))
        );
        assert!(!browser.entries.iter().any(|entry| entry.id == "saved-2"));
        browser.resume("saved-1").unwrap();
        wait(&mut browser);
        assert!(browser.take_restored().is_some(), "{}", browser.status);
        assert!(!log(temp.path()).iter().any(|call| matches!(
            call["method"].as_str(),
            Some("turn/start" | "session/prompt")
        )));
    }
}

#[test]
fn all_project_metadata_remains_bounded_with_long_project_paths() {
    let (temp, launch) = fixture(Provider::Codex, false);
    options(
        temp.path(),
        serde_json::json!({"count": 300, "cwd": format!("/{}", "\\".repeat(4000))}),
    );
    let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
    wait(&mut browser);
    browser.set_scope(Scope::AllProjects).unwrap();
    wait(&mut browser);
    while browser.more {
        browser.load_more().unwrap();
        wait(&mut browser);
    }
    assert!(browser.entries.len() < 256);
    assert!(
        browser.status.contains("browse limit reached"),
        "{}",
        browser.status
    );
    assert!(
        serde_json::to_vec(&browser.entries).unwrap().len()
            <= 1024 * 1024 + browser.entries.len() + 2
    );
}

#[test]
fn individual_deletion_is_acknowledged_persisted_and_never_requests_inference() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let (temp, launch) = fixture(provider, false);
        let mut browser = Browser::open(launch.clone(), Arc::new(|| {})).unwrap();
        wait(&mut browser);
        assert!(browser.can_delete);
        assert!(browser.delete(Some("foreign"), vec![]).is_err());
        assert!(
            browser
                .delete(Some("saved-1"), vec!["saved-1".into()])
                .is_err()
        );
        browser.delete(Some("saved-1"), vec![]).unwrap();
        wait(&mut browser);
        assert!(browser.status.contains("Deleted 1"), "{}", browser.status);
        assert!(browser.entries.is_empty());
        assert_eq!(deleted(temp.path()), ["saved-1"]);
        let mut refreshed = Browser::open(launch, Arc::new(|| {})).unwrap();
        wait(&mut refreshed);
        assert!(refreshed.entries.is_empty());
        refreshed.load_more().unwrap();
        wait(&mut refreshed);
        assert_eq!(refreshed.entries[0].id, "saved-2");
        assert!(log(temp.path()).iter().all(|r| !matches!(
            r["method"].as_str(),
            Some(
                "thread/start"
                    | "thread/resume"
                    | "turn/start"
                    | "session/new"
                    | "session/load"
                    | "session/prompt"
            )
        )));
    }
}

#[test]
fn individual_codex_deletion_protects_active_descendants_on_unloaded_and_archived_pages() {
    for (count, active, archived) in [
        (3, "saved-1", false),
        (300, "saved-299", false),
        (3, "archived-1", true),
    ] {
        let (temp, launch) = fixture(Provider::Codex, false);
        options(
            temp.path(),
            serde_json::json!({
                "count":count, "archived":archived, "active":[active],
                "parents":{(active):"saved-0"}
            }),
        );
        let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
        wait(&mut browser);
        browser.delete(Some("saved-0"), vec![]).unwrap();
        wait(&mut browser);
        assert!(deleted(temp.path()).is_empty(), "{}", browser.status);
        assert!(
            browser.status.contains("active child"),
            "{}",
            browser.status
        );
        assert!(
            log(temp.path())
                .iter()
                .all(|r| r["method"] != "thread/delete")
        );
    }
}

#[test]
fn delete_all_enumerates_beyond_the_browser_limit_and_keeps_open_active_and_foreign_chats() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let (temp, launch) = fixture(provider, false);
        options(
            temp.path(),
            serde_json::json!({
                "count":300,"archived":true,"active":["saved-43"],"other_provider":["saved-44"]
            }),
        );
        let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
        wait(&mut browser);
        assert_eq!(browser.entries.len(), 32);
        browser.delete(None, vec!["saved-42".into()]).unwrap();
        wait(&mut browser);
        let mut expected: Vec<_> = (0..300)
            .filter(|n| *n != 42 && *n != 43 && (provider.is_acp() || *n != 44))
            .map(|n| format!("saved-{n}"))
            .collect();
        if provider == Provider::Codex {
            expected.push("archived-1".into());
        }
        expected.sort();
        assert_eq!(deleted(temp.path()), expected, "{}", browser.status);
        assert!(browser.status.contains("kept 2"), "{}", browser.status);
        let calls = log(temp.path());
        let first_delete = calls
            .iter()
            .position(|r| {
                matches!(
                    r["method"].as_str(),
                    Some("thread/delete" | "session/delete")
                )
            })
            .unwrap();
        assert!(
            calls
                .iter()
                .skip(first_delete)
                .filter(|r| r["method"] == "thread/list" || r["method"] == "session/list")
                .count()
                == 1,
            "Only the final refresh may list during/after deletion"
        );
        assert!(
            calls
                .iter()
                .all(|r| r["method"] != "turn/start" && r["method"] != "session/prompt")
        );
    }
}

#[test]
fn deletion_revalidates_saved_scope_and_partial_failures_leave_unacknowledged_rows() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let (temp, launch) = fixture(provider, false);
        let mut browser = Browser::open(launch.clone(), Arc::new(|| {})).unwrap();
        wait(&mut browser);
        options(temp.path(), serde_json::json!({"wrong_root":true}));
        browser.delete(Some("saved-1"), vec![]).unwrap();
        wait(&mut browser);
        assert!(deleted(temp.path()).is_empty());
        assert_eq!(browser.entries.len(), 1);
        options(temp.path(), serde_json::json!({"delete_error":"saved-2"}));
        let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
        wait(&mut browser);
        browser.load_more().unwrap();
        wait(&mut browser);
        browser.delete(None, vec![]).unwrap();
        wait(&mut browser);
        assert_eq!(deleted(temp.path()), ["saved-1"]);
        assert!(
            browser.status.contains("Deleted 1 chats before"),
            "{}",
            browser.status
        );
        assert!(
            browser.status.contains("Delete failed"),
            "{}",
            browser.status
        );
        assert_eq!(browser.entries.len(), 1);
        assert_eq!(browser.entries[0].id, "saved-2");
    }
}

#[test]
fn an_idle_history_process_exit_disables_restoration_deletion_and_pagination() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let (temp, launch) = fixture(provider, false);
        options(temp.path(), serde_json::json!({"exit_after_list": true}));
        let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
        wait(&mut browser);
        let end = Instant::now() + Duration::from_secs(10);
        while browser.can_resume {
            browser.poll();
            assert!(
                Instant::now() < end,
                "History still appears connected: {}",
                browser.status
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            browser.status.contains("History agent exited"),
            "{}",
            browser.status
        );
        assert!(!browser.busy && !browser.more && !browser.can_delete);
        assert_eq!(browser.entries[0].id, "saved-1");
        assert!(browser.resume("saved-1").is_err());
        assert!(browser.delete(Some("saved-1"), vec![]).is_err());
        assert!(browser.load_more().is_err());
    }
}

#[test]
fn active_writer_restore_keeps_current_chat_and_explains_how_to_reattach() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let (temp, launch) = fixture(provider, false);
        let mut current = Chat::default();
        current
            .submit(
                launch.clone(),
                "Current conversation".into(),
                Arc::new(|| {}),
            )
            .unwrap();
        wait_chat(&mut current);
        let current_id = current.conversation_id().unwrap().to_owned();
        let count = current.messages.len();
        options(
            temp.path(),
            serde_json::json!({
                "resume_error": "saved-1",
                "resume_error_message": format!("thread saved-1 already has an active writer{}", "x".repeat(65536)),
                "startup_stderr": "Codex could not find bubblewrap on PATH. Codex will use the bundled bubblewrap in the meantime."
            }),
        );
        let mut browser = Browser::open(launch.clone(), Arc::new(|| {})).unwrap();
        wait(&mut browser);
        browser.resume("saved-1").unwrap();
        wait(&mut browser);
        assert!(browser.take_restored().is_none());
        assert!(
            browser.status.contains("In Running, choose Attach"),
            "{}",
            browser.status
        );
        assert!(browser.status.contains("idle or detached"));
        assert!(browser.status.contains("window/client that owns it"));
        assert!(!browser.status.contains("bubblewrap"));
        assert!(!browser.status.contains("deleted"));
        assert!(
            browser
                .diagnostics()
                .contains("thread saved-1 already has an active writer")
        );
        assert!(!browser.diagnostics().contains("bubblewrap"));
        assert!(
            browser.diagnostics().len() <= 16384,
            "The error exceeded the history display budget"
        );
        assert!(browser.backend_output().contains("bundled bubblewrap"));
        assert_eq!(
            browser.owners.get("saved-1"),
            Some(&rode::agent::history::Owner::OtherProcess)
        );
        assert!(
            browser.can_resume,
            "An owned chat must not disable other chats"
        );
        assert!(browser.resume("saved-1").is_err());
        assert_eq!(current.conversation_id(), Some(current_id.as_str()));
        assert_eq!(current.messages.len(), count);
        assert!(current.connected());
        current
            .submit(launch.clone(), "Still here".into(), Arc::new(|| {}))
            .unwrap();
        wait_chat(&mut current);
        assert_eq!(current.completed, 2);

        // Keep using this connection after a rejected resume. No refresh or
        // backend restart is needed to restore another saved conversation.
        let before_other = log(temp.path()).len();
        browser.load_more().unwrap();
        wait(&mut browser);
        browser.resume("saved-2").unwrap();
        wait(&mut browser);
        assert!(browser.take_restored().is_some(), "{}", browser.status);
        assert!(
            !log(temp.path())[before_other..]
                .iter()
                .any(|call| call["method"] == "initialize")
        );

        options(temp.path(), serde_json::json!({}));
        let before = log(temp.path()).len();
        let mut retry = Browser::open(launch, Arc::new(|| {})).unwrap();
        wait(&mut retry);
        retry.resume("saved-1").unwrap();
        wait(&mut retry);
        assert!(retry.take_restored().is_some(), "{}", retry.status);
        assert!(retry.diagnostics().is_empty());
        assert!(log(temp.path())[before..].iter().all(|call| !matches!(
            call["method"].as_str(),
            Some(
                "thread/start" | "session/new" | "turn/start" | "session/prompt" | "thread/delete"
            )
        )));
    }
}

#[test]
fn active_writer_deletions_explain_idle_or_detached_owners_and_keep_raw_diagnostics() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        for (target, count) in [("saved-1", 0), ("saved-2", 1)] {
            let (temp, launch) = fixture(provider, false);
            options(
                temp.path(),
                serde_json::json!({
                    "delete_error": target,
                    "delete_error_message": format!("thread {target} already has an active writer"),
                    "startup_stderr": "Codex could not find bubblewrap on PATH. Codex will use the bundled bubblewrap in the meantime."
                }),
            );
            let mut browser = Browser::open(launch.clone(), Arc::new(|| {})).unwrap();
            wait(&mut browser);
            browser.load_more().unwrap();
            wait(&mut browser);
            browser.delete(None, vec![]).unwrap();
            wait(&mut browser);
            let progress = if count == 0 {
                "No chats were deleted."
            } else {
                "Deleted 1 chat before stopping."
            };
            assert!(browser.status.starts_with(progress), "{}", browser.status);
            assert!(browser.status.contains("idle or detached"));
            assert!(
                browser
                    .status
                    .contains("In Running, find the owning agent and choose End")
            );
            assert!(!browser.status.contains("bubblewrap"));
            assert!(
                browser
                    .diagnostics()
                    .contains("already has an active writer")
            );
            assert!(!browser.diagnostics().contains("bubblewrap"));
            assert!(browser.backend_output().contains("bundled bubblewrap"));
            assert_eq!(deleted(temp.path()).len(), count);
            assert!(browser.entries.iter().any(|entry| entry.id == target));
            options(temp.path(), serde_json::json!({}));
            let mut refreshed = Browser::open(launch, Arc::new(|| {})).unwrap();
            wait(&mut refreshed);
            assert!(refreshed.diagnostics().is_empty());
            refreshed.delete(None, vec![]).unwrap();
            wait(&mut refreshed);
            assert_eq!(deleted(temp.path()).len(), 2);
            assert!(log(temp.path()).iter().all(|call| !matches!(
                call["method"].as_str(),
                Some("turn/start" | "session/prompt" | "thread/resume" | "session/load")
            )));
        }
    }
}

#[test]
fn unsupported_deletion_keeps_history_resumable_and_invalid_pagination_never_deletes() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let (temp, launch) = fixture(provider, false);
        options(temp.path(), serde_json::json!({"delete_supported":false}));
        let mut browser = Browser::open(launch.clone(), Arc::new(|| {})).unwrap();
        wait(&mut browser);
        if provider.is_acp() {
            assert!(!browser.can_delete);
            assert!(browser.delete(Some("saved-1"), vec![]).is_err());
            assert!(
                !log(temp.path())
                    .iter()
                    .any(|r| r["method"] == "session/delete")
            );
        } else {
            browser.delete(Some("saved-1"), vec![]).unwrap();
            wait(&mut browser);
            assert!(!browser.can_delete);
            assert!(browser.status.contains("does not support deleting"));
        }
        assert!(browser.can_resume);
        assert_eq!(browser.entries.len(), 1);
        browser.resume("saved-1").unwrap();
        wait(&mut browser);
        assert!(browser.take_restored().is_some());
        options(temp.path(), serde_json::json!({"repeat_cursor":true}));
        let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
        wait(&mut browser);
        browser.delete(None, vec![]).unwrap();
        wait(&mut browser);
        assert!(browser.status.contains("Repeated delete discovery cursor"));
        assert!(deleted(temp.path()).is_empty());
    }
}

#[test]
fn acp_missing_session_delete_is_idempotent_success() {
    let (temp, launch) = fixture(Provider::Acp, false);
    options(temp.path(), serde_json::json!({"missing_delete":true}));
    let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
    wait(&mut browser);
    browser.delete(Some("saved-1"), vec![]).unwrap();
    wait(&mut browser);
    assert!(browser.status.contains("Deleted 1"));
    assert!(browser.can_delete);
    assert!(browser.entries.is_empty());
}

#[test]
fn a_failed_refresh_reports_the_deletion_that_already_committed() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let (temp, launch) = fixture(provider, false);
        let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
        wait(&mut browser);
        options(temp.path(), serde_json::json!({"refresh_error":true}));
        browser.delete(Some("saved-1"), vec![]).unwrap();
        wait(&mut browser);
        assert_eq!(deleted(temp.path()), ["saved-1"]);
        assert!(
            browser
                .status
                .contains("Deleted 1 saved chats. Refresh failed"),
            "{}",
            browser.status
        );
        assert!(
            browser.status.contains("List refresh failed"),
            "{}",
            browser.status
        );
    }
}

#[test]
fn both_protocols_list_without_inference_filter_projects_page_and_resume_in_place() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        for (requested, unavailable) in [(false, false), (true, false), (true, true)] {
            let (temp, mut launch) = fixture(provider, requested && !unavailable);
            if unavailable {
                // Exercise requested-but-inactive fallback even on hosts where
                // the real probe succeeds. Do not fabricate an active sandbox.
                launch.plan.requested = true;
                launch.plan.reason = "Sandbox unavailable (fixture)".into();
            }
            let active = launch.plan.active;
            launch.config.access = Access::Full;
            launch.config.approval = Approval::Never;
            let mut browser = Browser::open(launch.clone(), Arc::new(|| {})).unwrap();
            wait(&mut browser);
            assert!(browser.can_resume, "{}", browser.status);
            assert_eq!(browser.entries.len(), 1);
            assert_eq!(browser.entries[0].id, "saved-1");
            assert!(browser.more);
            let calls = log(temp.path());
            assert!(calls.iter().all(|v| !matches!(
                v["method"].as_str(),
                Some("thread/start" | "session/new" | "turn/start" | "session/prompt")
            )));
            browser.load_more().unwrap();
            wait(&mut browser);
            assert_eq!(browser.entries.len(), 2);
            assert!(!browser.more);
            assert!(browser.resume("foreign").is_err());
            browser.resume("saved-1").unwrap();
            wait(&mut browser);
            let restored = browser
                .take_restored()
                .unwrap_or_else(|| panic!("{}", browser.status));
            let mut chat = Chat::default();
            chat.restore(restored);
            assert!(chat.connected());
            let texts: Vec<_> = chat
                .messages
                .iter()
                .filter(|m| m.role != Role::Tool)
                .map(|m| m.text.as_str())
                .collect();
            assert_eq!(
                texts,
                [
                    "Earlier question 1",
                    "Earlier answer 1",
                    "Earlier question 2",
                    "Earlier answer 2"
                ]
            );
            chat.submit(launch, "Continue earlier work".into(), Arc::new(|| {}))
                .unwrap();
            wait_chat(&mut chat);
            assert!(
                chat.messages
                    .iter()
                    .any(|m| m.role == Role::Assistant && m.text.contains("Continue earlier work"))
            );
            let calls = log(temp.path());
            let prompt = calls
                .iter()
                .rfind(|v| matches!(v["method"].as_str(), Some("turn/start" | "session/prompt")))
                .unwrap();
            assert_eq!(
                prompt["params"][if provider.is_acp() {
                    "sessionId"
                } else {
                    "threadId"
                }],
                "saved-1"
            );
            assert_eq!(
                calls.iter().filter(|v| v["method"] == "initialize").count(),
                1
            );
            assert!(
                calls
                    .iter()
                    .all(|v| v["method"] != "thread/start" && v["method"] != "session/new")
            );
            if provider == Provider::Codex {
                let resume = calls
                    .iter()
                    .find(|v| v["method"] == "thread/resume")
                    .unwrap();
                assert_eq!(resume["params"]["sandbox"], "danger-full-access");
                assert_eq!(resume["params"]["approvalPolicy"], "never");
                assert_eq!(resume["params"]["excludeTurns"], true);
                assert_eq!(
                    prompt["params"]["sandboxPolicy"]["type"],
                    if active {
                        "externalSandbox"
                    } else {
                        "dangerFullAccess"
                    }
                );
            }
        }
    }
}

#[test]
fn unsupported_history_and_cancelled_replay_preserve_the_current_chat() {
    for flag in ["--no-history", "--wait-history"] {
        let (temp, mut launch) = fixture(Provider::Acp, false);
        let mut chat = Chat::default();
        chat.submit(
            launch.clone(),
            "Current conversation".into(),
            Arc::new(|| {}),
        )
        .unwrap();
        wait_chat(&mut chat);
        let count = chat.messages.len();
        let current_launch = launch.clone();
        launch.config.acp_arguments_mut().push(flag.into());
        let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
        wait(&mut browser);
        if flag == "--no-history" {
            assert!(browser.status.contains("does not support"));
            assert!(
                !log(temp.path())
                    .iter()
                    .any(|v| v["method"] == "session/list")
            );
        } else {
            browser.resume("saved-1").unwrap();
            assert!(browser.busy);
        }
        drop(browser);
        assert!(chat.connected());
        assert_eq!(chat.messages.len(), count);
        chat.submit(current_launch, "Still here".into(), Arc::new(|| {}))
            .unwrap();
        wait_chat(&mut chat);
        assert_eq!(chat.completed, 2);
    }
}

#[test]
fn changed_saved_project_is_rejected_before_resume_without_replacing_chat() {
    let (temp, launch) = fixture(Provider::Codex, false);
    let program = temp.path().join("agent.py");
    let source = fs::read_to_string(&program)
        .unwrap()
        .replace("if \"--wrong-history-root\" in sys.argv:", "if True:");
    fs::write(program, source).unwrap();
    let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
    wait(&mut browser);
    browser.resume("saved-1").unwrap();
    wait(&mut browser);
    assert!(
        browser.status.contains("does not belong"),
        "{}",
        browser.status
    );
    assert!(browser.take_restored().is_none());
    assert!(
        log(temp.path())
            .iter()
            .all(|v| v["method"] != "thread/resume")
    );
}

#[test]
fn local_history_does_not_require_a_model_and_read_only_wins_over_saved_access() {
    let (temp, mut launch) = fixture(Provider::Local, false);
    launch.config.access = Access::ReadOnly;
    assert!(
        launch.config.argv().is_err(),
        "Sending still requires a local model"
    );
    let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
    wait(&mut browser);
    browser.resume("saved-1").unwrap();
    wait(&mut browser);
    assert!(browser.take_restored().is_some(), "{}", browser.status);
    let calls = log(temp.path());
    let resume = calls
        .iter()
        .find(|v| v["method"] == "thread/resume")
        .unwrap();
    assert_eq!(resume["params"]["sandbox"], "read-only");
    assert_eq!(resume["params"]["approvalPolicy"], "never");
    assert_eq!(resume["params"]["modelProvider"], "rode_local");
}

#[test]
fn large_history_pages_and_later_tool_results_share_the_live_reply_budget() {
    for provider in Provider::ALL {
        let (temp, mut launch) = fixture(provider, false);
        launch.config.local_model = "fixture-local".into();
        options(
            temp.path(),
            serde_json::json!({"replay_bytes": 5 * 1024 * 1024}),
        );
        let mut browser = Browser::open(launch.clone(), Arc::new(|| {})).unwrap();
        wait(&mut browser);
        browser.resume("saved-1").unwrap();
        wait(&mut browser);
        let mut chat = Chat::default();
        chat.restore(
            browser
                .take_restored()
                .unwrap_or_else(|| panic!("{}", browser.status)),
        );
        chat.submit(launch, "large-output".into(), Arc::new(|| {}))
            .unwrap();
        wait_chat(&mut chat);
        assert!(chat.connected(), "{:?}", chat.messages);
        assert!(chat.last_turn_succeeded);
        assert!(chat.messages.iter().any(|m| m.role == Role::Tool
            && m.text.contains("apply_patch verification failed")));
        assert!(chat.messages.iter().map(|m| m.text.len()).sum::<usize>() < 512 * 1024);
    }
}

#[test]
fn restored_prompts_continue_beyond_the_display_budget_and_32_turns() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let (temp, launch) = fixture(provider, false);
        options(
            temp.path(),
            serde_json::json!({"history_turns": 40, "replay_tools": 8}),
        );
        let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
        wait(&mut browser);
        browser.resume("saved-1").unwrap();
        wait(&mut browser);
        let mut chat = Chat::default();
        chat.restore(browser.take_restored().unwrap());
        assert!(!chat.messages.iter().any(|m| m.text == "Earlier question 1"));
        assert_eq!(
            chat.input_history().collect::<Vec<_>>(),
            (1..=40)
                .map(|n| format!("Earlier question {n}"))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn restored_input_history_survives_tool_replay_and_later_submissions() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        let (temp, launch) = fixture(provider, false);
        options(temp.path(), serde_json::json!({"replay_tools": 80}));
        let mut browser = Browser::open(launch.clone(), Arc::new(|| {})).unwrap();
        wait(&mut browser);
        browser.resume("saved-1").unwrap();
        wait(&mut browser);
        let mut chat = Chat::default();
        chat.restore(browser.take_restored().unwrap());
        assert!(
            !chat.messages.iter().any(|m| m.text == "Earlier question 1"),
            "The fixture must evict the oldest user row"
        );
        assert_eq!(
            chat.input_history().collect::<Vec<_>>(),
            ["Earlier question 1", "Earlier question 2"]
        );
        chat.submit(launch, "new follow-up".into(), Arc::new(|| {}))
            .unwrap();
        wait_chat(&mut chat);
        assert_eq!(
            chat.input_history().collect::<Vec<_>>(),
            ["Earlier question 1", "Earlier question 2", "new follow-up"]
        );

        // Reattachment transfers recall even when the display has no user rows.
        let mut view = chat.view();
        view.messages.clear();
        let mut mirror = rode_agent_core::protocol::Chat::default();
        mirror.apply_view(view);
        assert_eq!(
            mirror.input_history().collect::<Vec<_>>(),
            chat.input_history().collect::<Vec<_>>()
        );
    }
}

#[test]
fn restored_tones_use_native_settings_and_preserve_existing_codex_instructions() {
    for provider in [
        Provider::Codex,
        Provider::Local,
        Provider::Claude,
        Provider::ClaudeLocal,
    ] {
        for selected in rode::agent::Personality::ALL {
            let (temp, mut launch) = fixture(provider, false);
            launch.config.personality = selected;
            options(
                temp.path(),
                serde_json::json!({"developer_instructions":"Existing project rules"}),
            );
            let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
            wait(&mut browser);
            browser.resume("saved-1").unwrap();
            wait(&mut browser);
            assert!(browser.take_restored().is_some(), "{}", browser.status);
            let calls = log(temp.path());
            if provider.is_claude() {
                let loaded = calls
                    .iter()
                    .find(|call| call["method"] == "session/load")
                    .unwrap();
                assert_eq!(
                    loaded["params"]["_meta"]["claudeCode"]["options"]["settings"]["outputStyle"]
                        .as_str(),
                    selected.claude_style()
                );
            } else {
                let loaded = calls
                    .iter()
                    .find(|call| call["method"] == "thread/resume")
                    .unwrap();
                let instructions = loaded["params"]["developerInstructions"].as_str().unwrap();
                assert!(instructions.starts_with("Existing project rules\n\n"));
                assert!(instructions.contains(&format!("name=\"{}\"", selected.id())));
            }
            assert!(!calls.iter().any(|call| matches!(
                call["method"].as_str(),
                Some("turn/start" | "session/prompt")
            )));
        }
    }
}

#[test]
fn restored_acp_sessions_keep_their_negotiated_attachment_capabilities() {
    for provider in [Provider::Claude, Provider::Acp] {
        for images in [false, true] {
            let (_temp, mut launch) = fixture(provider, false);
            if images {
                launch
                    .config
                    .acp_arguments_mut()
                    .push("--image-input".into());
            }
            let config = launch.config.clone();
            let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
            wait(&mut browser);
            browser.resume("saved-1").unwrap();
            wait(&mut browser);
            let mut chat = Chat::default();
            chat.restore(browser.take_restored().unwrap());
            assert_eq!(chat.view().attachment_limits.images, Some(images));
            assert_eq!(chat.attachment_policy(&config).image().maximum > 0, images);
        }
    }
}

#[test]
fn both_protocols_hide_saved_personality_instructions_in_previews_and_recalled_prompts() {
    for provider in [Provider::Codex, Provider::Claude, Provider::Acp] {
        for hint in [
            include_str!("../crates/rode-agent-core/src/personality/lamb.txt"),
            "<rode_response_style version=\"2\" name=\"jackson_lamb\">\nOlder personality instructions.\n</rode_response_style>",
        ] {
            let (temp, launch) = fixture(provider, false);
            fs::write(temp.path().join("saved-response-style.txt"), hint).unwrap();
            // The backend cuts the preview inside the style's opening tag.
            let preview = format!("Earlier work on this project\n\n{hint}");
            options(
                temp.path(),
                serde_json::json!({"previews": {"saved-1": &preview[..55]}}),
            );
            let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
            wait(&mut browser);
            assert_eq!(browser.entries[0].title, "Saved conversation saved-1");
            assert_eq!(browser.entries[0].preview, "Earlier work on this project");
            browser.resume("saved-1").unwrap();
            wait(&mut browser);
            let mut chat = Chat::default();
            chat.restore(browser.take_restored().unwrap());
            assert_eq!(
                chat.messages
                    .iter()
                    .filter(|m| m.role == Role::User)
                    .map(|m| m.text.as_str())
                    .collect::<Vec<_>>(),
                ["Earlier question 1", "Earlier question 2"]
            );
            // Restoring display text must not rewrite the agent-owned transcript.
            assert_eq!(
                fs::read_to_string(temp.path().join("saved-response-style.txt")).unwrap(),
                hint
            );
            assert!(!log(temp.path()).iter().any(|call| matches!(
                call["method"].as_str(),
                Some("turn/start" | "session/prompt")
            )));
        }
    }
}

#[test]
fn acp_replay_hides_fragmented_style_hints_and_default_resets_a_restored_chat() {
    let (temp, mut launch) = fixture(Provider::Acp, false);
    launch.config.personality = rode::agent::Personality::JacksonLamb;
    let mut chat = Chat::default();
    chat.submit(launch.clone(), "first".into(), Arc::new(|| {}))
        .unwrap();
    wait_chat(&mut chat);
    let calls = log(temp.path());
    let hint = calls
        .iter()
        .find(|r| r["method"] == "session/prompt")
        .unwrap()["params"]["prompt"][1]["text"]
        .as_str()
        .unwrap();
    fs::write(temp.path().join("saved-response-style.txt"), hint).unwrap();
    launch.config.personality = rode::agent::Personality::Default;
    let mut browser = Browser::open(launch.clone(), Arc::new(|| {})).unwrap();
    wait(&mut browser);
    browser.resume("saved-1").unwrap();
    wait(&mut browser);
    chat.restore(
        browser
            .take_restored()
            .unwrap_or_else(|| panic!("{}", browser.status)),
    );
    assert_eq!(
        chat.messages
            .iter()
            .filter(|m| m.role == Role::User)
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>(),
        ["Earlier question 1", "Earlier question 2"]
    );
    chat.submit(launch, "normal tone".into(), Arc::new(|| {}))
        .unwrap();
    wait_chat(&mut chat);
    let calls = log(temp.path());
    let prompt = calls
        .iter()
        .rev()
        .find(|r| r["method"] == "session/prompt")
        .unwrap();
    assert_eq!(prompt["params"]["sessionId"], "saved-1");
    assert!(
        prompt["params"]["prompt"][1]["text"]
            .as_str()
            .unwrap()
            .contains("name=\"default\"")
    );
}

#[test]
fn bulk_deletion_handles_cascaded_children_with_inflight_reads_and_duplicate_notifications() {
    for notifications_first in [false, true] {
        let (temp, launch) = fixture(Provider::Codex, false);
        options(
            temp.path(),
            serde_json::json!({
                "count":4, "cascade":true, "notifications_first":notifications_first,
                "duplicate_notifications":true,
                "parents":{"saved-1":"saved-0", "saved-2":"saved-1"}
            }),
        );
        let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
        wait(&mut browser);
        browser.delete(None, vec![]).unwrap();
        wait(&mut browser);
        assert_eq!(
            deleted(temp.path()),
            ["saved-0", "saved-1", "saved-2", "saved-3"]
        );
        assert!(
            browser.status.contains("Deleted 4 saved chats"),
            "{}",
            browser.status
        );
        let calls = log(temp.path());
        assert_eq!(
            calls
                .iter()
                .filter(|r| r["method"] == "thread/delete")
                .count(),
            2
        );
        if !notifications_first {
            // The parent's response advances the queue before its notifications.
            assert!(
                calls
                    .iter()
                    .any(|r| r["method"] == "thread/read" && r["params"]["threadId"] == "saved-1")
            );
        }
    }
}

#[test]
fn a_missing_chat_without_a_confirmed_removal_still_stops_bulk_deletion() {
    let (temp, launch) = fixture(Provider::Codex, false);
    options(
        temp.path(),
        serde_json::json!({
            "count":5, "cascade":true, "read_error":"saved-3",
            "parents":{"saved-1":"saved-0", "saved-2":"saved-1"}
        }),
    );
    let mut browser = Browser::open(launch, Arc::new(|| {})).unwrap();
    wait(&mut browser);
    browser.delete(None, vec![]).unwrap();
    wait(&mut browser);
    assert_eq!(deleted(temp.path()), ["saved-0", "saved-1", "saved-2"]);
    assert!(
        browser.status.contains("Thread not found"),
        "{}",
        browser.status
    );
    assert!(
        browser.status.contains("Deleted 3 chats before"),
        "{}",
        browser.status
    );
    assert!(browser.entries.iter().any(|row| row.id == "saved-4"));
}
