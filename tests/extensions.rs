//! Native activation preferences and opt-in API v1 executable adapters with cancellation and
//! host-policy checks.

#[path = "support/native.rs"]
mod native_peer;

use rode::{
    extensions::{self, Feature, Registry},
    files, project,
};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
fn manifest() -> extensions::Manifest {
    serde_json::from_value(serde_json::json!({"api":1,"id":"test.adapter","name":"Test adapter","version":"1.0","description":"A test","tool":{"program":"python3","args":[concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/extension.py")],"languages":["rust","text"],"format":true,"check":true,"commands":[{"id":"test.inspect","title":"Inspect"}]}})).unwrap()
}
#[test]
fn registry_keeps_bundled_features_and_never_activates_installed_tools_implicitly() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = manifest();
    let source = dir.path().join("source");
    fs::write(&source, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let destination = dir.path().join("extensions");
    extensions::install(&source, &destination).unwrap();
    assert!(extensions::install(&source, &destination).is_err());
    let mut registry = Registry::load(&destination, Default::default());
    assert!(registry.feature(Feature::Stocks));
    assert!(registry.feature(Feature::Git));
    assert!(registry.feature(Feature::Binary));
    assert!(!registry.feature(Feature::Mise));
    assert!(!registry.feature(Feature::Quarto));
    assert!(
        registry
            .notebook_provider("/project/report.qmd", None)
            .is_none()
    );
    assert!(!registry.enabled("test.adapter"));
    assert_eq!(
        registry
            .commands()
            .iter()
            .map(|c| c.0.as_str())
            .collect::<Vec<_>>(),
        vec!["rode.stocks"]
    );
    assert!(registry.provider("rust", true, true).is_none());
    registry.set_enabled("test.adapter", true);
    assert_eq!(registry.commands().len(), 2);
    assert!(registry.provider("rust", true, true).is_some());
    registry.set_enabled(Feature::Monitor.id(), false);
    assert!(!registry.feature(Feature::Monitor));
    assert!(registry.feature(Feature::Git));
    let text = serde_json::to_string(&registry.preferences).unwrap();
    let restored = Registry::load(&destination, extensions::preferences(&text).unwrap());
    assert!(restored.enabled("test.adapter"));
    assert!(!restored.feature(Feature::Monitor));
    let mut bad = manifest.clone();
    bad.id = "../outside".into();
    assert!(bad.validate().is_err());
    bad = manifest.clone();
    bad.api = 99;
    assert!(bad.validate().is_err());
    bad = manifest;
    bad.tool.as_mut().unwrap().program = "./from-project".into();
    assert!(bad.validate().is_err());
}

#[test]
fn included_quarto_is_opt_in_and_explicit_provider_overrides_keep_their_saved_identity() {
    let dir = tempfile::tempdir().unwrap();
    let mut registry = Registry::load(dir.path(), Default::default());
    registry.set_enabled(Feature::Quarto.id(), true);
    let quarto = registry
        .notebook_provider("/project/report.QMD", None)
        .unwrap()
        .clone();
    quarto.validate().unwrap();
    assert_eq!(quarto.id, "pbenner.quarto");
    assert_eq!(quarto.project_tool().unwrap().program, "rode-quarto");
    assert_eq!(
        registry
            .commands()
            .iter()
            .filter(|(id, _, _)| id == &quarto.id)
            .count(),
        9
    );
    assert!(quarto.project_scoped());
    assert!(quarto.panel().is_none());

    let mut custom = quarto.clone();
    let extensions::Manifest { contributions, .. } = &mut custom;
    let rode_extension_api::manifest::Contribution::ProjectTool { tool, .. } =
        &mut contributions[0]
    else {
        panic!()
    };
    tool.program = "/custom/bin/rode-quarto".into();
    fs::write(
        dir.path().join("a-quarto.json"),
        serde_json::to_vec(&custom).unwrap(),
    )
    .unwrap();
    fs::write(
        dir.path().join("z-quarto.json"),
        serde_json::to_vec(&quarto).unwrap(),
    )
    .unwrap();
    let mut native_override = manifest();
    native_override.id = Feature::Git.id().into();
    fs::write(
        dir.path().join("native.json"),
        serde_json::to_vec(&native_override).unwrap(),
    )
    .unwrap();
    let mut restored = Registry::load(dir.path(), registry.preferences);
    assert_eq!(
        restored
            .notebook_provider("report.qmd", None)
            .unwrap()
            .project_tool()
            .unwrap()
            .program,
        "/custom/bin/rode-quarto"
    );
    assert_eq!(restored.warnings.len(), 2);
    assert!(
        restored
            .entries
            .iter()
            .find(|e| e.id == Feature::Git.id())
            .unwrap()
            .manifest
            .is_none()
    );
    restored.set_enabled(Feature::Quarto.id(), false);
    assert!(restored.notebook_provider("report.qmd", None).is_none());
    assert!(!Registry::load(dir.path(), Default::default()).enabled(Feature::Quarto.id()));
}
#[test]
fn adapters_format_unsaved_snapshots_and_match_the_headless_helper_without_saving_files() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("source.rs");
    fs::write(&path, "disk").unwrap();
    let manifest = manifest();
    let registry = Registry::default();
    let invocation = registry
        .invocation(
            &manifest,
            "format".into(),
            Some(path.to_string_lossy().into()),
            "unsaved 🦀".into(),
        )
        .unwrap();
    let request = project::Request::Extension {
        root: root.path().to_string_lossy().into(),
        invocation,
    };
    let project::Response::Extension(local) = project::local(&request).unwrap() else {
        panic!()
    };
    assert_eq!(local.text.as_deref(), Some("UNSAVED 🦀"));
    assert_eq!(local.diagnostics[0].code, "DEMO");
    let mut child = native_peer::command()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&files::Request::Tool { request }).unwrap())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let peer: files::Response = serde_json::from_slice(&output.stdout).unwrap();
    let project::Response::Extension(reply) = peer.tool.unwrap() else {
        panic!()
    };
    reply.validate("format").unwrap();
    assert_eq!(local.text, reply.text);
    assert_eq!(fs::read_to_string(path).unwrap(), "disk");
    let reply = extensions::Reply {
        api: 1,
        text: Some("bad".into()),
        ..Default::default()
    };
    assert!(reply.validate("check").is_err());
}
#[test]
fn adapter_readiness_marker_is_not_visible_until_its_pid_is_written() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join("pid");
    let mut invocation = Registry::default()
        .invocation(&manifest(), "format".into(), None, "ready".into())
        .unwrap();
    invocation
        .settings
        .insert("marker".into(), serde_json::json!(marker));
    // Force the exact interleaving behind the CI failure: inspect the public marker
    // after opening the writer's file, while it is still empty. No sleeps or retries.
    let source = r#"
import runpy, sys
from pathlib import Path
marker = Path(sys.argv[1])
def observed_write(path, value):
    with path.open('w') as output:
        assert not marker.exists(), 'PID marker became visible before its contents were written'
        return output.write(value)
Path.write_text = observed_write
runpy.run_path(sys.argv[2], run_name='__main__')
"#;
    let mut child = Command::new("python3")
        .args(["-c", source])
        .arg(&marker)
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/extension.py"
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&invocation).unwrap())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(marker).unwrap().parse::<u32>().unwrap(),
        pid
    );
    let reply: extensions::Reply = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply.text.as_deref(), Some("READY"));
}

#[test]
fn closing_a_coordinator_lifeline_stops_the_adapter_process() {
    let root = tempfile::tempdir().unwrap();
    let pid = root.path().join("pid");
    let manifest = manifest();
    let registry = Registry::default();
    let mut invocation = registry
        .invocation(&manifest, "test.inspect".into(), None, String::new())
        .unwrap();
    invocation
        .settings
        .insert("marker".into(), serde_json::json!(pid));
    invocation
        .settings
        .insert("sleep".into(), serde_json::json!(30));
    let request = project::Request::Extension {
        root: root.path().to_string_lossy().into(),
        invocation,
    };
    for remote in [false, true] {
        let _ = fs::remove_file(&pid);
        let mut command = if remote {
            let mut command = Command::new(native_peer::binary());
            command.arg("--extension-helper");
            command
        } else {
            let mut command = Command::new(env!("CARGO_BIN_EXE_rode"));
            command.arg("--extension-helper");
            command
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input
            .write_all(&serde_json::to_vec(&request).unwrap())
            .unwrap();
        input.write_all(b"\n").unwrap();
        input.flush().unwrap();
        let start = Instant::now();
        while !pid.exists() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(10));
        }
        let adapter: i32 = fs::read_to_string(&pid).unwrap().parse().unwrap();
        drop(input);
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "coordinator did not stop"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            unsafe { libc::kill(adapter, 0) },
            -1,
            "adapter survived coordinator cancellation"
        );
    }
}

#[test]
fn coordinators_finish_successfully_while_the_lifetime_pipe_stays_open() {
    let root = tempfile::tempdir().unwrap();
    let manifest = manifest();
    let registry = Registry::default();
    let invocation = registry
        .invocation(&manifest, "format".into(), None, "normal finish".into())
        .unwrap();
    let request = project::Request::Extension {
        root: root.path().to_string_lossy().into(),
        invocation,
    };
    for remote in [false, true] {
        let mut command = if remote {
            let mut command = Command::new(native_peer::binary());
            command.arg("--extension-helper");
            command
        } else {
            let mut command = Command::new(env!("CARGO_BIN_EXE_rode"));
            command.arg("--extension-helper");
            command
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input
            .write_all(&serde_json::to_vec(&request).unwrap())
            .unwrap();
        input.write_all(b"\n").unwrap();
        input.flush().unwrap();
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "normal coordinator exit waited for lifetime EOF"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let reply: extensions::Reply = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply.text.as_deref(), Some("NORMAL FINISH"));
        drop(input);
    }
}

#[test]
fn combined_extensions_route_desktop_panels_and_project_tools_independently() {
    let dir = tempfile::tempdir().unwrap();
    let mut value = serde_json::to_value(manifest()).unwrap();
    let project_tool = value.as_object_mut().unwrap().remove("tool").unwrap();
    value["contributions"] = serde_json::json!([
        {"kind":"panel","host":"desktop","protocol":2,"tool":{"program":"unused-desktop-provider"}},
        {"kind":"project-tool","host":"project","tool":project_tool}
    ]);
    fs::write(
        dir.path().join("test.adapter.json"),
        serde_json::to_vec(&value).unwrap(),
    )
    .unwrap();
    let mut registry = Registry::load(dir.path(), Default::default());
    registry.set_enabled("test.adapter", true);
    assert_eq!(
        registry.panels().filter(|e| e.id == "test.adapter").count(),
        1
    );
    assert!(
        registry
            .commands()
            .iter()
            .any(|c| c.0 == "test.adapter" && c.1 == "@panel.open")
    );
    assert!(
        registry
            .commands()
            .iter()
            .any(|c| c.0 == "test.adapter" && c.1 == "test.inspect")
    );
    let manifest = registry.provider("rust", true, true).unwrap();
    let invocation = registry
        .invocation(manifest, "format".into(), None, "project snapshot".into())
        .unwrap();
    let reply = extensions::run(dir.path().to_str().unwrap(), &invocation).unwrap();
    assert_eq!(reply.text.as_deref(), Some("PROJECT SNAPSHOT"));
    let revision = registry.revision;
    registry
        .set_settings(
            "test.adapter",
            std::collections::BTreeMap::from([("option".into(), true.into())]),
        )
        .unwrap();
    assert!(
        registry.revision > revision,
        "Settings for the project contribution invalidate captured work"
    );
    let revision = registry.revision;
    registry.set_enabled("test.adapter", false);
    assert!(registry.revision > revision);
    assert!(registry.provider("rust", true, true).is_none());
    assert!(!registry.panels().any(|e| e.id == "test.adapter"));
}

#[test]
fn public_invocation_builder_rejects_panel_roles_and_undeclared_operations() {
    let registry = Registry::default();
    let tool = manifest();
    assert!(
        registry
            .invocation(&tool, "test.undeclared".into(), None, String::new())
            .is_err()
    );
    let mut panel = tool.clone();
    panel.panel = true;
    panel.tool.as_mut().unwrap().commands.clear();
    panel.tool.as_mut().unwrap().languages.clear();
    panel.tool.as_mut().unwrap().format = false;
    panel.tool.as_mut().unwrap().check = false;
    panel.validate().unwrap();
    assert!(
        registry
            .invocation(&panel, "format".into(), None, String::new())
            .is_err()
    );
}

#[test]
fn capped_discovery_preserves_filename_priority_independent_of_creation_order() {
    let dir = tempfile::tempdir().unwrap();
    for i in (0..extensions::MAX_EXTENSIONS + 4).rev() {
        let mut item = manifest();
        item.id = format!("test.tool-{i:03}");
        fs::write(
            dir.path().join(format!("{i:03}.json")),
            serde_json::to_vec(&item).unwrap(),
        )
        .unwrap();
    }
    let registry = Registry::load(dir.path(), Default::default());
    let installed: Vec<_> = registry
        .entries
        .iter()
        .filter(|e| !e.included())
        .map(|e| e.id.clone())
        .collect();
    assert_eq!(
        installed,
        (0..extensions::MAX_EXTENSIONS)
            .map(|i| format!("test.tool-{i:03}"))
            .collect::<Vec<_>>()
    );
    assert_eq!(registry.warnings.len(), 1);
}

#[test]
fn notebook_codecs_are_opt_in_suffix_matches_and_saves_remain_pinned_to_the_original_provider() {
    let root = tempfile::tempdir().unwrap();
    let make = |id: &str| serde_json::json!({"api":1,"id":id,"name":"Notebook format","version":"1","description":"Fixture","tool":{"program":"provider","notebooks":["qmd"]}});
    for id in ["test.first", "test.second"] {
        fs::write(root.path().join(format!("{id}.json")), make(id).to_string()).unwrap();
    }
    let mut registry = Registry::load(root.path(), Default::default());
    assert!(registry.notebook_provider("/project/a.qmd", None).is_none());
    registry.set_enabled("test.second", true);
    assert_eq!(
        registry.notebook_codec("test.second").unwrap().id,
        "test.second"
    );
    let manifest = registry.notebook_provider("/project/A.QMD", None).unwrap();
    assert_eq!(manifest.id, "test.second");
    assert_eq!(
        registry
            .invocation(manifest, "notebook.decode".into(), None, "source".into())
            .unwrap()
            .operation,
        "notebook.decode"
    );
    assert!(
        registry
            .invocation(manifest, "format".into(), None, "source".into())
            .is_err()
    );
    registry.set_enabled("test.first", true);
    assert_eq!(
        registry.notebook_provider("a.qmd", None).unwrap().id,
        "test.first"
    );
    assert_eq!(
        registry
            .notebook_provider("a.qmd", Some("test.second"))
            .unwrap()
            .id,
        "test.second"
    );
    registry.set_enabled("test.second", false);
    assert!(registry.notebook_codec("test.second").is_none());
    assert!(
        registry
            .notebook_provider("a.qmd", Some("test.second"))
            .is_none()
    );
    assert!(registry.notebook_provider("a.ipynb", None).is_none());
    for suffix in ["../qmd", "", "QMD", ".qmd", "qmd\n", "ipynb"] {
        let mut invalid = make("test.invalid");
        invalid["tool"]["notebooks"] = serde_json::json!([suffix]);
        assert!(
            serde_json::from_value::<extensions::Manifest>(invalid)
                .unwrap()
                .validate()
                .is_err()
        );
    }
}
