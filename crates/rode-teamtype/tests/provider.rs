use rode_extension_api::tool::Request;
use rode_teamtype::{ID, handle, manifest};
use serde_json::json;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn request(operation: &str) -> Request {
    serde_json::from_value(json!({"api":1,"extension":ID,"operation":operation,"root":"/project/a folder;$(literal)","path":null,"text":"","settings":{}})).unwrap()
}
#[test]
fn sharing_commands_are_literal_and_join_secrets_are_request_scoped() {
    let response = handle(request("teamtype.share")).unwrap();
    assert_eq!(
        response.terminal,
        vec![
            "teamtype",
            "share",
            "--directory",
            "/project/a folder;$(literal)"
        ]
    );
    let mut join = request("teamtype.join");
    assert!(handle(join.clone()).is_err());
    join.settings
        .insert("join_code".into(), json!("5-shared-session"));
    let response = handle(join.clone()).unwrap();
    assert_eq!(
        response.terminal,
        vec![
            "teamtype",
            "join",
            "5-shared-session",
            "--directory",
            "/project/a folder;$(literal)"
        ]
    );
    for code in ["--help", "-x --execute bad", "bad\ncode", "$(bad)"] {
        join.settings.insert("join_code".into(), json!(code));
        assert!(handle(join.clone()).is_err());
    }
    let manifest = manifest(Path::new("/installed/rode-teamtype")).unwrap();
    assert!(manifest.collaboration().is_some());
    assert!(manifest.project_tool().is_some());
    assert!(
        !serde_json::to_string(&manifest)
            .unwrap()
            .contains("5-shared-session")
    );
}
#[test]
fn absent_teamtype_reports_an_installation_error_without_running_a_daemon() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("missing-teamtype");
    let mut child = Command::new(env!("CARGO_BIN_EXE_rode-teamtype"))
        .arg("--client")
        .current_dir(temp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(),"{}",json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"settings":{"teamtype":missing}}})).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Install Teamtype on this project host")
    );
    assert!(output.stdout.is_empty());
    assert!(!temp.path().join(".teamtype").exists());
}
