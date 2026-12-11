//! Model launch intent stays separate from resource ownership and presentation.
use super::*;

fn app(ctx: &egui::Context) -> EditorApp {
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    EditorApp::new(&cc, Startup::default())
}

#[test]
fn a_new_model_allocation_waits_for_its_exact_owner_without_changing_the_profile() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    app.open_model_server(None);
    app.models.draft.name = "My model".into();
    app.models.draft.gpu = false;
    let profile = app.models.draft.clone();
    let owner: rode_session::Info = serde_json::from_value(serde_json::json!({
        "id": "s-model", "name": "Resources", "root": "/project", "policy": "policy", "mode": "NORMAL MODE",
        "alive": true, "clients": 1, "created": 0, "exit_code": null, "persistent": false,
        "allocation": slurm::owner_name("s-model")
    })).unwrap();
    app.models.allocation_submitted();
    app.models.allocation_created(Some(&owner));
    for (name, state, ready) in [
        ("unrelated", "RUNNING", false),
        (owner.allocation.as_deref().unwrap(), "PENDING", false),
        (owner.allocation.as_deref().unwrap(), "RUNNING", true),
    ] {
        app.slurm.snapshot = Some(slurm::Snapshot {
            jobs: vec![slurm::Job {
                id: "4242".into(),
                state: state.into(),
                name: name.into(),
                nodes: "compute".into(),
                elapsed: "0:00".into(),
                remaining: "1:00:00".into(),
                tres: "cpu=1".into(),
                gpus: (state == "RUNNING").then_some(0),
                requested_gpus: Some(0),
            }],
            warning: String::new(),
        });
        app.model_servers_tick(&ctx);
        assert_eq!(app.models.allocation.is_none(), ready);
        assert_eq!(app.models.draft, profile);
        if ready {
            assert_eq!(app.models.target.as_ref().unwrap().id, "4242");
        } else {
            assert!(
                app.start_model_server(&ctx)
                    .unwrap_err()
                    .to_string()
                    .contains("Wait for the allocation")
            );
        }
    }
    assert!(
        app.models.owners.is_empty(),
        "Readiness must not launch a server automatically"
    );
}

#[test]
fn failed_allocations_and_project_changes_cannot_silently_select_host_execution() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    app.open_model_server(None);
    assert!(
        !app.model_scheduler_needed(),
        "Direct inference must work without Slurm"
    );
    app.models.allocation_submitted();
    app.models.allocation_created(None);
    assert!(matches!(app.models.allocation, Some(Allocation::Failed)));
    assert!(app.start_model_server(&ctx).is_err());
    assert!(app.models.owners.is_empty());
    app.reset_project_services();
    assert!(!app.models.open);
    assert!(app.models.allocation.is_none());
    assert!(app.models.target.is_none());
}

#[test]
fn editing_an_unknown_server_does_not_substitute_an_unrelated_profile() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    app.workbench
        .save_model_profile(Profile {
            name: "Another server".into(),
            model: "/another/model".into(),
            ..Default::default()
        })
        .unwrap();
    let info: Info = serde_json::from_value(serde_json::json!({
        "id": "model", "name": "Deleted profile", "kind": "inference",
        "root": app.root(), "policy": crate::sessions::fingerprint(&app.session_plan()),
        "mode": "NORMAL MODE", "document": "", "python": "off",
        "configuration": "colibri", "alive": false, "busy": false,
        "status": "Failed", "attached": false, "persistent": true, "created": 0,
    }))
    .unwrap();
    let draft = app.models.draft.clone();
    let error = app.edit_model_server(&info).unwrap_err();
    assert!(error.to_string().contains("Open this server's log"));
    assert_eq!(app.models.draft, draft);
    assert!(!app.models.open);
}

#[test]
fn editing_a_discovered_server_requires_unambiguous_launch_settings_across_scopes() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let project = Profile {
        name: "Shared model".into(),
        model: "/project/model".into(),
        ..Default::default()
    };
    app.workbench.save_model_profile(project.clone()).unwrap();
    app.models.scope = Scope::Host;
    app.models.draft = Profile {
        model: "/host/model".into(),
        ..project.clone()
    };
    app.save_model_profile().unwrap();
    let mut info: Info = serde_json::from_value(serde_json::json!({
        "id": "model", "name": project.name, "kind": "inference",
        "root": app.root(), "policy": crate::sessions::fingerprint(&app.session_plan()),
        "mode": "NORMAL MODE", "document": "", "python": "off",
        "configuration": project.model_id, "alive": false, "busy": false,
        "status": "Failed", "attached": false, "persistent": true, "created": 0,
    }))
    .unwrap();
    let draft = app.models.draft.clone();
    assert!(app.edit_model_server(&info).is_err());
    assert!(!app.models.open);
    assert_eq!(app.models.draft, draft);
    // Older runtimes have no provenance: identical settings still cannot choose
    // which of the two saved presets to overwrite.
    app.models.draft = project.clone();
    app.save_model_profile().unwrap();
    let error = app.edit_model_server(&info).unwrap_err();
    assert!(error.to_string().contains("both project and host profiles"));
    assert!(!app.models.open);
    // New runtimes retain the original scope even after discovery in another window.
    info.profile_scope = Some(Scope::Host);
    app.models.scope = Scope::Project;
    app.edit_model_server(&info).unwrap();
    assert_eq!(app.models.draft, project);
    assert_eq!(app.models.scope, Scope::Host);
    app.models.draft.model = "/changed/host/model".into();
    app.save_model_profile().unwrap();
    assert_eq!(app.workbench.model_profiles(), &[project]);
    let saved = app.saved_model_profiles();
    assert!(saved.iter().any(|(scope, profile)| *scope == Scope::Host && profile.model == "/changed/host/model"));
    info.profile_scope = Some(Scope::Project);
    app.edit_model_server(&info).unwrap();
    assert_eq!(app.models.scope, Scope::Project);
    assert_eq!(app.models.draft.model, "/project/model");
}
