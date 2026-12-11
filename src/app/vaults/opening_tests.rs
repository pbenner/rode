//! Shared project opening must retain encryption's admission and secret handling
//! without requiring an installed encryption tool or kernel mounts.
use super::*;

fn app() -> (EditorApp, egui::Context) {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    (EditorApp::new(&cc, Startup::default()), ctx)
}

#[test]
fn explorer_and_encrypted_command_use_the_standard_picker_without_opening_storage() {
    let (mut app, _) = app();
    app.new_file();
    app.documents
        .active_mut()
        .unwrap()
        .set_source("keep this draft".into());
    app.vaults.form.create = true;
    app.encrypted_dialog_at("/selected encrypted folder".into());
    assert!(app.dialog == Dialog::Folder && app.project_picker.encrypted);
    assert_eq!(app.project_picker.path, "/selected encrypted folder");
    assert!(!app.vaults.form.create);
    assert!(app.vaults.pending.is_none() && app.vaults.active.is_none());
    assert_eq!(app.documents.active().unwrap().text, "keep this draft");
    assert!(app.documents.active().unwrap().dirty());
}

#[test]
fn encrypted_submission_captures_the_full_shared_sandbox_draft() {
    let (mut app, ctx) = app();
    app.encrypted_dialog_at("/cipher".into());
    let options = sandbox::Options {
        enabled: true,
        backend: sandbox::Backend::Landlock,
        project_read_only: true,
        share_network: false,
        read_only: vec!["/shared-config".into()],
        read_write: vec!["/tool-cache".into()],
        ..Default::default()
    };
    // A password mismatch stops before process launch, independently of whether
    // the development host has gocryptfs, FUSE or a native helper installed.
    app.vaults.form.create = true;
    app.open_encrypted_from_picker("/cipher".into(), false, options.clone(), false, &ctx);
    assert_eq!(app.vaults.form.options, options);
    assert_eq!(app.vaults.form.settings.cipherdir, "/cipher");
    assert!(!app.vaults.form.remote);
    assert!(app.dialog == Dialog::UnlockEncrypted);
    assert!(app.vaults.pending.is_none());
    app.vaults.form.password = "first".into();
    app.vaults.form.confirmation = "different".into();
    app.submit_encrypted_password(&ctx);
    assert!(app.vaults.form.message.contains("passwords do not match"));
    assert!(app.vaults.pending.is_none() && !app.workspace.preparing());
    assert!(
        app.notice
            .as_ref()
            .unwrap()
            .0
            .contains("passwords do not match")
    );
}

#[test]
fn cancelling_or_replacing_the_shared_dialog_clears_credentials() {
    for replacement in [Dialog::Open, Dialog::Connect, Dialog::Folder] {
        let (mut app, _) = app();
        app.encrypted_dialog_at("/cipher".into());
        app.vaults.form.password = "secret".into();
        app.vaults.form.confirmation = "secret".into();
        app.set_dialog(replacement);
        assert!(app.vaults.form.password.is_empty() && app.vaults.form.confirmation.is_empty());
    }
    let (mut app, ctx) = app();
    app.encrypted_dialog_at("/cipher".into());
    app.project_picker.needs_load = false;
    app.vaults.form.password = "secret".into();
    for _ in 0..3 {
        let _ = ctx.run(Default::default(), |ctx| app.dialogs(ctx));
    }
    let _ = ctx.run(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
            ..Default::default()
        },
        |ctx| app.dialogs(ctx),
    );
    assert!(app.dialog == Dialog::None);
    assert!(app.vaults.form.password.is_empty() && app.vaults.form.confirmation.is_empty());
}

#[test]
fn shared_picker_keeps_actions_visible_and_never_publishes_passwords() {
    for (size, scale) in [(egui::vec2(850., 560.), 1.), (egui::vec2(640., 360.), 1.5)] {
        let (mut app, ctx) = app();
        ctx.set_zoom_factor(scale);
        let fixture = tempfile::tempdir().unwrap();
        let probe = fixture.path().join("project-form.json");
        ui_probe::install_at(&ctx, probe.clone());
        app.encrypted_dialog_at("/encrypted".into());
        app.project_picker.needs_load = false;
        app.vaults.form.password = "never-publish-this-password".into();
        for _ in 0..5 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ctx| app.dialogs(ctx),
            );
        }
        let snapshot = std::fs::read_to_string(probe).unwrap();
        assert!(!snapshot.contains("never-publish-this-password"));
        let value: serde_json::Value = serde_json::from_str(&snapshot).unwrap();
        let rect = |name: &str| {
            let control = value["buttons"]
                .as_array()
                .unwrap()
                .iter()
                .find(|control| control["name"] == name)
                .unwrap_or_else(|| panic!("Missing {name}: {size}/{scale}: {value}"));
            let [x, y, right, bottom]: [f32; 4] =
                serde_json::from_value(control["rect"].clone()).unwrap();
            egui::Rect::from_min_max(egui::pos2(x, y), egui::pos2(right, bottom))
        };
        for name in [
            "project-dialog-open",
            "project-dialog-cancel",
            "project-dialog-path",
        ] {
            assert!(
                ctx.content_rect().contains_rect(rect(name)),
                "Clipped {name}: {size}/{scale}: {value}"
            );
        }
        assert!(!rect("project-dialog-open").intersects(rect("project-dialog-cancel")));
        assert!(!rect("project-dialog-path").intersects(rect("project-dialog-browse")));
    }
}

#[test]
fn closing_a_shared_encrypted_form_releases_pending_unlocks() {
    let (mut app, ctx) = app();
    app.encrypted_dialog_at("/cipher".into());
    app.project_picker.needs_load = false;
    app.vaults.pending = Some(super::tests::fixture_client(
        "import sys\nfor line in sys.stdin: pass\n".into(),
    ));
    app.cancel_encrypted_dialog();
    assert!(app.vaults.pending.is_none());
    assert_eq!(app.vaults.closing.len(), 1);
    app.poll_vaults(&ctx);
    assert!(app.vaults.cleanup_pending());
}

#[test]
fn host_changes_clear_secrets_and_reject_late_folder_replies() {
    let (mut app, ctx) = app();
    app.workspace
        .set_fixture(Some(crate::app::tests::remote_workspace()));
    app.encrypted_dialog_at("/cipher".into());
    app.vaults.form.password = "remote-secret".into();
    app.vaults.form.confirmation = "remote-secret".into();
    app.vaults.form.settings.mountpoint = "/remote-mount".into();
    let old = app.project_picker.begin("/cipher".into());
    app.select_project_dialog_host(false);
    assert!(!app.project_picker.remote && app.project_picker.encrypted);
    assert!(app.vaults.form.password.is_empty() && app.vaults.form.confirmation.is_empty());
    assert!(app.vaults.form.settings.mountpoint.is_empty());
    let selected = app.project_picker.path.clone();
    app.workers
        .workspace(&ctx)
        .send(WorkspaceEvent::Done {
            job: Job::Browse {
                token: old.token,
                path: old.path,
                remote: true,
                options: old.options,
            },
            result: Box::new(Ok(Response {
                path: "/obsolete-remote".into(),
                ..Default::default()
            })),
        })
        .unwrap();
    app.poll(&ctx);
    assert_eq!(app.project_picker.path, selected);
    assert!(app.project_picker.entries.is_empty());
}

#[test]
fn disconnected_ssh_selection_cannot_fall_back_to_local_browsing() {
    let (mut app, _) = app();
    app.encrypted_dialog_at("/cipher".into());
    let selected = app.project_picker.path.clone();
    app.select_project_dialog_host(true);
    assert!(!app.project_picker.remote);
    assert_eq!(app.project_picker.path, selected);
    assert!(
        app.project_picker
            .error
            .as_ref()
            .unwrap()
            .contains("Connect SSH")
    );
}

#[test]
fn encrypted_bookmarks_use_verified_recipes_and_never_serialize_credentials_or_default_mount_paths()
{
    for remote in [false, true] {
        let (mut app, _) = super::tests::active_reply(true, "");
        if remote {
            let mut workspace = crate::app::tests::remote_workspace();
            workspace.root = "/plain".into();
            workspace.plan.root = "/plain".into();
            app.vaults.active.as_mut().unwrap().remote = workspace.remote.clone();
            app.workspace.set_fixture(Some(workspace));
        }
        app.vaults.active.as_mut().unwrap().settings = vault::Settings {
            cipherdir: "/cipher".into(),
            program: "/usr/bin/custom-gocryptfs".into(),
            ..Default::default()
        };
        app.vaults.form.settings.mountpoint = "/unsubmitted/form/draft".into();
        app.vaults.form.password = "never-save-this-password".into();
        let bookmark = app.bookmark_candidate().unwrap();
        assert_eq!(bookmark.project.root(), "/cipher");
        let settings = bookmark.encryption.as_ref().unwrap();
        assert_eq!(settings.program, "/usr/bin/custom-gocryptfs");
        assert!(settings.mountpoint.is_empty());
        let serialized = serde_json::to_string(&bookmark).unwrap();
        assert!(!serialized.contains("never-save-this-password"));
        assert!(!serialized.contains("/plain"));
        assert!(!serialized.contains("/unsubmitted/form/draft"));
        assert!(app.bookmark_is_current(&bookmark));
        assert!(matches!(
            app.bookmark_transition(&bookmark),
            Transition::Stay
        ));
    }
}

#[test]
fn password_dialog_clears_secrets_on_cancel_and_refuses_a_replaced_host() {
    let (mut app, ctx) = app();
    app.open_encrypted_from_picker(
        "/cipher".into(),
        false,
        sandbox::Options::default(),
        false,
        &ctx,
    );
    app.vaults.form.password = "transient-password".into();
    app.workers.invalidate_workspace();
    app.submit_encrypted_password(&ctx);
    assert!(app.vaults.pending.is_none());
    assert!(app.vaults.form.password.is_empty());
    assert!(app.vaults.form.message.contains("host changed"));
    app.vaults.form.password = "clear-on-cancel".into();
    app.set_dialog(Dialog::None);
    assert!(app.vaults.form.password.is_empty() && app.vaults.form.confirmation.is_empty());
    assert!(app.vaults.form.unlock.is_none());
}

#[test]
fn password_dialog_keeps_actions_visible_and_secrets_out_of_layout_snapshots() {
    for (size, scale) in [(egui::vec2(850., 560.), 1.), (egui::vec2(640., 360.), 1.5)] {
        for create in [false, true] {
            let (mut app, ctx) = app();
            ctx.set_zoom_factor(scale);
            let fixture = tempfile::tempdir().unwrap();
            let path = fixture.path().join("password-layout.json");
            ui_probe::install_at(&ctx, path.clone());
            app.vaults.form.create = create;
            app.open_encrypted_from_picker(
                "/encrypted/long-folder-name".repeat(10),
                false,
                sandbox::Options::default(),
                false,
                &ctx,
            );
            app.vaults.form.password = "never-publish-this-password".into();
            app.vaults.form.confirmation = "never-publish-this-password".into();
            for _ in 0..5 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |ctx| app.dialogs(ctx),
                );
            }
            let snapshot = std::fs::read_to_string(path).unwrap();
            assert!(!snapshot.contains("never-publish-this-password"));
            let snapshot: serde_json::Value = serde_json::from_str(&snapshot).unwrap();
            let buttons = snapshot["buttons"].as_array().unwrap();
            assert!(
                !buttons
                    .iter()
                    .any(|button| button["name"] == "project-dialog-path")
            );
            for name in [
                "vault-unlock",
                "vault-password-cancel",
                "vault-password-back",
            ] {
                let control = buttons
                    .iter()
                    .find(|button| button["name"] == name)
                    .unwrap();
                let [left, top, right, bottom]: [f32; 4] =
                    serde_json::from_value(control["rect"].clone()).unwrap();
                let rect =
                    egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom));
                assert!(
                    ctx.content_rect().contains_rect(rect),
                    "Clipped {name} at {size}/{scale}: {snapshot}"
                );
            }
            assert_eq!(
                buttons
                    .iter()
                    .any(|button| button["name"] == "vault-confirmation"),
                create
            );
            assert!(app.vaults.pending.is_none());
        }
    }
}

#[test]
fn a_late_unlock_reply_releases_its_lease_instead_of_preparing_a_replaced_host() {
    let (mut app, ctx) = app();
    app.open_encrypted_from_picker(
        "/cipher".into(),
        false,
        sandbox::Options::default(),
        false,
        &ctx,
    );
    let reply = serde_json::json!({"kind":"opened", "info":{"cipherdir":"/cipher", "mountpoint":"/old-host/mount"}});
    app.vaults.pending = Some(super::tests::fixture_client(format!(
        "import sys\nprint({},flush=True)\nfor line in sys.stdin: pass\n",
        serde_json::to_string(&reply.to_string()).unwrap(),
    )));
    app.workers.invalidate_workspace();
    let until = Instant::now() + Duration::from_secs(5);
    while app.vaults.pending.is_some() {
        assert!(
            Instant::now() < until,
            "The late unlock reply was not handled"
        );
        app.poll_vaults(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!app.workspace.preparing());
    assert!(app.vaults.staged.is_none() && !app.vaults.has_active());
    assert_eq!(app.vaults.closing.len(), 1);
    assert!(
        app.vaults
            .form
            .message
            .contains("host changed while unlocking")
    );
}

fn password_keyboard_frame(
    app: &mut EditorApp,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(850., 560.),
            )),
            events,
            ..Default::default()
        },
        |ctx| app.dialogs(ctx),
    )
}

fn password_key(key: Key) -> Vec<egui::Event> {
    [true, false]
        .into_iter()
        .map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        })
        .collect()
}

#[test]
fn password_dialog_keyboard_cancel_does_not_submit_the_credentials() {
    let (mut app, ctx) = app();
    app.vaults.form.create = true;
    app.open_encrypted_from_picker(
        "/cipher".into(),
        false,
        sandbox::Options::default(),
        false,
        &ctx,
    );
    app.vaults.form.password = "keep-private".into();
    app.vaults.form.confirmation = "different".into();
    for _ in 0..5 {
        password_keyboard_frame(&mut app, &ctx, vec![]);
    }
    let mut cancel_focused = false;
    for _ in 0..12 {
        let output = password_keyboard_frame(&mut app, &ctx, password_key(Key::Tab));
        let settled = password_keyboard_frame(&mut app, &ctx, vec![]);
        if output.platform_output.events.iter().chain(&settled.platform_output.events)
            .any(|event| matches!(event, egui::output::OutputEvent::FocusGained(info) if info.label.as_deref() == Some("Cancel"))) {
            cancel_focused = true;
            break;
        }
    }
    assert!(
        cancel_focused,
        "Cancel never received native keyboard focus"
    );
    password_keyboard_frame(&mut app, &ctx, password_key(Key::Enter));
    assert!(
        app.dialog == Dialog::None,
        "Enter on Cancel submitted the unlock form"
    );
    assert!(app.vaults.pending.is_none());
    assert!(app.vaults.form.password.is_empty() && app.vaults.form.confirmation.is_empty());
}

#[test]
fn password_dialog_keyboard_enter_does_not_submit_an_ime_confirmation() {
    let (mut app, ctx) = app();
    app.vaults.form.create = true;
    app.open_encrypted_from_picker(
        "/cipher".into(),
        false,
        sandbox::Options::default(),
        false,
        &ctx,
    );
    app.vaults.form.password = "keep-private".into();
    app.vaults.form.confirmation = "different".into();
    for _ in 0..5 {
        password_keyboard_frame(&mut app, &ctx, vec![]);
    }
    let password = ctx.memory(|memory| memory.focused()).unwrap();
    password_keyboard_frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::Ime(egui::ImeEvent::Enabled),
            egui::Event::Ime(egui::ImeEvent::Preedit("仮".into())),
        ],
    );
    let mut committed = vec![egui::Event::Ime(egui::ImeEvent::Commit("確定".into()))];
    committed.extend(password_key(Key::Enter));
    password_keyboard_frame(&mut app, &ctx, committed);
    assert!(
        app.vaults.form.message.is_empty(),
        "IME confirmation submitted the unlock form"
    );
    assert!(app.vaults.pending.is_none());
    ctx.memory_mut(|memory| memory.request_focus(password));
    password_keyboard_frame(&mut app, &ctx, password_key(Key::Enter));
    assert!(
        app.vaults.form.message.contains("passwords do not match"),
        "A fresh Enter no longer submits the form"
    );
}

#[test]
fn a_rejected_open_preserves_the_original_backing_identity_before_asking_for_passwords() {
    for state in ["needs-lock", "pending", "active"] {
        let (mut app, ctx) = if state == "active" {
            super::tests::active_reply(true, "")
        } else {
            app()
        };
        app.vaults.form.settings.cipherdir = "/original-storage".into();
        match state {
            "needs-lock" => app.vaults.needs_lock = true,
            "pending" => {
                app.vaults.pending = Some(super::tests::fixture_client(
                    "import sys\nfor line in sys.stdin: pass\n".into(),
                ))
            }
            _ => {}
        }
        app.open_encrypted_from_picker(
            "/different-storage".into(),
            false,
            sandbox::Options::default(),
            false,
            &ctx,
        );
        assert_eq!(app.vaults.form.settings.cipherdir, "/original-storage");
        assert!(app.dialog != Dialog::UnlockEncrypted);
        assert!(app.vaults.form.unlock.is_none());
        assert!(!app.vaults.form.message.is_empty());
    }
}
