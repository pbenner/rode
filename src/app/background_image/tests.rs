use super::*;

#[test]
fn preset_popup_stays_above_its_reopened_settings_dialog() {
    let directory = tempfile::tempdir().unwrap();
    let probe = directory.path().join("popup.json");
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.select_theme("samurai", &ctx);
    // Keep this popup-layering scenario's first row visible rather than
    // scrolling the dropdown to the initially selected default picture.
    app.background_image.remove(&ctx);
    ui_probe::install_at(&ctx, probe.clone());

    let frame = |app: &mut EditorApp, events| {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1380., 900.),
                )),
                events,
                ..Default::default()
            },
            |ctx| app.dialogs(ctx),
        );
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&probe).unwrap()).unwrap()
    };
    let click = |app: &mut EditorApp, name: &str| {
        let state = frame(app, vec![]);
        let button = state["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|button| button["name"] == name)
            .expect(name);
        assert_eq!(button["enabled"], true, "{name} is blocked");
        let bounds: [f32; 4] = serde_json::from_value(button["rect"].clone()).unwrap();
        let pos = egui::pos2((bounds[0] + bounds[2]) / 2., (bounds[1] + bounds[3]) / 2.);
        frame(app, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        for _ in 0..3 {
            frame(app, vec![]);
        }
    };
    for preset in ["pine-trees", "storm-below-fuji"] {
        app.set_dialog(Dialog::BackgroundSettings);
        for _ in 0..3 {
            frame(&mut app, vec![]);
        }
        click(&mut app, "background-image-presets");
        if preset == "storm-below-fuji" {
            // A raised parent modal must not cover its open child popup.
            ctx.move_to_top(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("dialog"),
            ));
            frame(&mut app, vec![]);
        }
        click(&mut app, &format!("background-preset:{preset}"));
        assert_eq!(app.background_image.preset.unwrap().id, preset);
        click(&mut app, "background-image-close");
        assert!(app.dialog == Dialog::None);
    }
}

#[derive(Default)]
struct Storage(BTreeMap<String, String>, usize);
impl eframe::Storage for Storage {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.into(), value);
    }
    fn flush(&mut self) {
        self.1 += 1;
    }
}

fn image_file(directory: &std::path::Path) -> PathBuf {
    let path = directory.join("wallpaper.png");
    image::RgbaImage::from_pixel(8, 4, image::Rgba([90, 150, 200, 255]))
        .save(&path)
        .unwrap();
    path
}

#[test]
fn reads_are_local_bounded_and_release_the_shared_preview_budget() {
    let directory = tempfile::tempdir().unwrap();
    let path = image_file(directory.path());
    let budget = Arc::new(crate::images::Budget::default());
    let decoded = load_image(path.to_str().unwrap(), &budget, 4).unwrap();
    assert_eq!(decoded.original, [8, 4]);
    assert_eq!(decoded.pixels.size, [4, 2]);
    assert_eq!(budget.used(), 4 * 2 * 4);
    drop(decoded);
    assert_eq!(budget.used(), 0);
    for path in [
        directory.path().join("missing.png"),
        directory.path().into(),
    ] {
        let error = load_image(path.to_str().unwrap(), &budget, 4096).unwrap_err();
        assert!(format!("{error:#}").contains(path.to_str().unwrap()));
    }
    let large = directory.path().join("large.png");
    std::fs::File::create(&large)
        .unwrap()
        .set_len(MAX_BYTES + 1)
        .unwrap();
    assert!(
        load_image(large.to_str().unwrap(), &budget, 4096)
            .unwrap_err()
            .to_string()
            .contains("32 MiB")
    );
    std::fs::write(&large, b"not an image").unwrap();
    assert!(
        load_image(large.to_str().unwrap(), &budget, 4096)
            .unwrap_err()
            .to_string()
            .contains("Cannot decode")
    );
    for path in [
        "https://example.org/image.png",
        "relative.png",
        "/tmp/image\0.png",
    ] {
        assert!(local_path(path).is_err());
    }
    assert_eq!(budget.used(), 0);
}

#[test]
fn removing_or_replacing_images_discards_late_replies_and_disabling_releases_textures() {
    let directory = tempfile::tempdir().unwrap();
    let path = image_file(directory.path());
    let ctx = egui::Context::default();
    let budget = Arc::new(crate::images::Budget::default());
    let mut state = State::load(None);
    state.choose(path.to_str().unwrap(), &ctx).unwrap();
    let generation = state.generation.load(Ordering::Relaxed);
    let decoded = load_image(path.to_str().unwrap(), &budget, 4096).unwrap();
    state.remove(&ctx);
    state.complete(generation, Ok(decoded), &ctx);
    assert!(state.loaded.is_none());
    assert_eq!(budget.used(), 0);
    state.choose(path.to_str().unwrap(), &ctx).unwrap();
    let generation = state.generation.load(Ordering::Relaxed);
    state.choose(path.to_str().unwrap(), &ctx).unwrap();
    state.complete(generation, Err("Stale failure".into()), &ctx);
    assert!(state.error.is_none());
    state.complete(
        state.generation.load(Ordering::Relaxed),
        Ok(load_image(path.to_str().unwrap(), &budget, 4096).unwrap()),
        &ctx,
    );
    let texture = state.loaded.as_ref().unwrap().texture.id();
    state.set_opacity(0.5, &ctx);
    assert_eq!(state.loaded.as_ref().unwrap().texture.id(), texture);
    state.enable(false, &ctx);
    assert!(state.loaded.is_none());
    assert_eq!(budget.used(), 0);
}

#[test]
fn preferences_merge_only_edited_fields_and_restore_without_idle_writes() {
    let ctx = egui::Context::default();
    let mut storage = Storage::default();
    let mut first = State::load(Some(&storage));
    let mut second = State::load(Some(&storage));
    first.choose("/pictures/landscape.png", &ctx).unwrap();
    first.store(&mut storage);
    second.set_opacity(0.45, &ctx);
    second.store(&mut storage);
    assert_eq!(storage.0[PATH], "/pictures/landscape.png");
    assert_eq!(storage.0[ENABLED], "true");
    assert_eq!(storage.0[OPACITY], "0.45");
    let mut restored = State::load(Some(&storage));
    assert!(restored.enabled && restored.needs_load);
    assert_eq!(restored.opacity, 0.45);
    restored.store(&mut storage);
    first.store(&mut storage);
    assert_eq!(storage.1, 2);
    first.remove(&ctx);
    first.store(&mut storage);
    assert_eq!(storage.0[OPACITY], "0.45");
    assert!(!State::load(Some(&storage)).enabled);
    storage.0.insert(OPACITY.into(), "NaN".into());
    assert_eq!(State::load(Some(&storage)).opacity, 1.);
}

#[test]
fn included_pictures_match_reviewed_bytes_and_fit_the_preview_budget() {
    use sha2::{Digest, Sha256};
    let notice = include_str!("../../../packaging/licenses/backgrounds-NOTICE");
    let budget = Arc::new(crate::images::Budget::default());
    let mut ids = std::collections::BTreeSet::new();
    for preset in presets::ALL {
        assert!(ids.insert(preset.id), "Duplicate preset {}", preset.id);
        assert!(
            presets::FULL_IMAGE.contains_rect(preset.content_uv) && preset.content_uv.is_positive(),
            "Invalid artwork region for {}",
            preset.id
        );
        assert!(
            notice.contains(preset.source),
            "Missing source for {}",
            preset.id
        );
        assert!(
            notice.contains(&format!("{:x}", Sha256::digest(preset.bytes))),
            "Unreviewed image bytes for {}",
            preset.id
        );
        let decoded = preset.decode(&budget, 2048).unwrap();
        // Check real detail in both dimensions, retaining native originals
        // rather than padding/upscaling generated art to a nominal resolution.
        let [width, height] = decoded.original;
        assert!(
            width >= 1600 && height >= 900 && u64::from(width) * u64::from(height) >= 1_500_000,
            "Low-resolution preset {}: {width} x {height}",
            preset.id
        );
        assert!(decoded.pixels.size.iter().all(|side| *side <= 2048));
        assert!(budget.used() > 0);
        drop(decoded);
        assert_eq!(budget.used(), 0);
    }
}

#[test]
fn default_picture_can_be_disabled_reenabled_and_removed_without_idle_writes() {
    let ctx = egui::Context::default();
    let mut storage = Storage::default();
    let mut state = State::load(Some(&storage));
    assert_eq!(state.preset.unwrap().id, "dystopian-megacity");
    assert!(state.enabled && state.needs_load);
    assert_eq!(state.opacity, 1.);
    state.store(&mut storage);
    assert_eq!(storage.1, 0);

    state.enable(false, &ctx);
    state.store(&mut storage);
    let mut state = State::load(Some(&storage));
    assert!(!state.enabled && !state.needs_load);
    assert_eq!(state.preset.unwrap().id, presets::DEFAULT_ID);
    state.enable(true, &ctx);
    state.set_opacity(0.35, &ctx);
    state.store(&mut storage);
    let mut state = State::load(Some(&storage));
    assert!(state.enabled && state.needs_load);
    assert_eq!(state.preset.unwrap().id, presets::DEFAULT_ID);
    assert_eq!(state.opacity, 0.35);
    state.remove(&ctx);
    state.store(&mut storage);
    let state = State::load(Some(&storage));
    assert!(!state.enabled && !state.has_source());
}

#[test]
fn presets_and_local_images_restore_exclusively_without_idle_preference_writes() {
    let ctx = egui::Context::default();
    let mut storage = Storage::default();
    let mut state = State::load(None);
    assert!(state.enabled && state.has_source());
    assert_eq!(state.preset.unwrap().id, presets::DEFAULT_ID);
    state.choose("/pictures/mine.jpg", &ctx).unwrap();
    state.choose_preset(&presets::ALL[0], &ctx);
    state.set_opacity(0.6, &ctx);
    state.store(&mut storage);
    assert_eq!(storage.0[PATH], "");
    let mut restored = State::load(Some(&storage));
    assert_eq!(restored.preset.unwrap().id, presets::ALL[0].id);
    assert!(restored.enabled && restored.needs_load);
    assert_eq!(restored.opacity, 0.6);
    restored.store(&mut storage);
    assert_eq!(storage.1, 1);
    restored.enable(false, &ctx);
    restored.store(&mut storage);
    let disabled = State::load(Some(&storage));
    assert!(!disabled.enabled && !disabled.needs_load && disabled.preset.is_some());
    restored.choose("/pictures/another.jpg", &ctx).unwrap();
    restored.store(&mut storage);
    let local = State::load(Some(&storage));
    assert!(local.preset.is_none());
    assert_eq!(local.path, "/pictures/another.jpg");
    assert_eq!(storage.0[PRESET], "");
    restored.choose_preset(&presets::ALL[1], &ctx);
    restored.remove(&ctx);
    restored.store(&mut storage);
    assert!(!State::load(Some(&storage)).has_source());
    // Unknown future/removed IDs must neither start a load nor use an old path.
    storage.0.insert(PRESET.into(), "unknown-preset".into());
    storage.0.insert(PATH.into(), "/pictures/stale.jpg".into());
    storage.0.insert(ENABLED.into(), "true".into());
    let unknown = State::load(Some(&storage));
    assert!(!unknown.enabled && !unknown.has_source() && !unknown.needs_load);
    assert!(unknown.error.as_ref().unwrap().contains("unavailable"));
}

#[test]
fn choosing_a_preset_supersedes_a_pending_local_read_and_removal_releases_it() {
    let ctx = egui::Context::default();
    let budget = Arc::new(crate::images::Budget::default());
    let gate = budget.io.lock().unwrap();
    let mut state = State::load(None);
    state.choose("/missing/old-wallpaper.png", &ctx).unwrap();
    state.tick(&ctx, &budget);
    let old = state.worker.as_ref().unwrap().0;
    state.choose_preset(&presets::ALL[0], &ctx);
    state.choose_preset(&presets::ALL[1], &ctx);
    state.tick(&ctx, &budget);
    assert_eq!(state.worker.as_ref().unwrap().0, old);
    drop(gate);
    let deadline = Instant::now() + Duration::from_secs(10);
    while (state.needs_load || state.worker.is_some()) && Instant::now() < deadline {
        state.tick(&ctx, &budget);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(state.error.is_none(), "{:?}", state.error);
    let loaded = state.loaded.as_ref().expect("Preset worker did not finish");
    assert_eq!(loaded.texture.size(), [1969, 1336]);
    assert_eq!(loaded.content_uv, presets::ALL[1].content_uv);
    state.remove(&ctx);
    assert_eq!(budget.used(), 0);
    assert!(state.loaded.is_none());
}

#[test]
fn rapid_choices_keep_one_worker_and_load_only_the_latest_pending_path() {
    let directory = tempfile::tempdir().unwrap();
    let path = image_file(directory.path());
    let missing = directory.path().join("latest-missing.png");
    let ctx = egui::Context::default();
    let budget = Arc::new(crate::images::Budget::default());
    // Hold the shared decoder gate so the first worker cannot complete yet.
    let gate = budget.io.lock().unwrap();
    let mut state = State::load(None);
    state.choose(path.to_str().unwrap(), &ctx).unwrap();
    state.tick(&ctx, &budget);
    let first = state.worker.as_ref().unwrap().0;
    state.choose(missing.to_str().unwrap(), &ctx).unwrap();
    state.tick(&ctx, &budget);
    assert_eq!(state.worker.as_ref().unwrap().0, first);
    assert!(state.needs_load);
    drop(gate);
    let deadline = Instant::now() + Duration::from_secs(5);
    while (state.needs_load || state.worker.is_some()) && Instant::now() < deadline {
        state.tick(&ctx, &budget);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(state.worker.is_none() && !state.needs_load);
    assert!(state.error.as_ref().unwrap().contains("latest-missing.png"));
    assert!(state.loaded.is_none());
    assert_eq!(budget.used(), 0);
}

#[test]
fn wallpaper_is_cropped_without_distortion_and_painted_below_translucent_panes() {
    assert_eq!(
        cover_uv(
            egui::vec2(8., 4.),
            egui::vec2(100., 100.),
            presets::FULL_IMAGE
        ),
        egui::Rect::from_min_max(egui::pos2(0.25, 0.), egui::pos2(0.75, 1.))
    );
    assert_eq!(
        cover_uv(
            egui::vec2(4., 8.),
            egui::vec2(100., 100.),
            presets::FULL_IMAGE
        ),
        egui::Rect::from_min_max(egui::pos2(0., 0.25), egui::pos2(1., 0.75))
    );
    // Cover calculations use the artwork's aspect ratio, excluding the scan
    // margins. A square and a wide viewport must crop opposite axes.
    let artwork = egui::Rect::from_min_max(egui::pos2(0.125, 0.25), egui::pos2(0.875, 0.75));
    assert_eq!(
        cover_uv(egui::vec2(8., 8.), egui::vec2(100., 100.), artwork),
        egui::Rect::from_min_max(egui::pos2(0.25, 0.25), egui::pos2(0.75, 0.75))
    );
    assert_eq!(
        cover_uv(egui::vec2(8., 8.), egui::vec2(200., 100.), artwork),
        egui::Rect::from_min_max(egui::pos2(0.125, 0.3125), egui::pos2(0.875, 0.6875))
    );
    let directory = tempfile::tempdir().unwrap();
    let path = image_file(directory.path());
    let ctx = egui::Context::default();
    let budget = Arc::new(crate::images::Budget::default());
    let mut state = State::load(None);
    state.choose(path.to_str().unwrap(), &ctx).unwrap();
    state.complete(
        state.generation.load(Ordering::Relaxed),
        Ok(load_image(path.to_str().unwrap(), &budget, 4096).unwrap()),
        &ctx,
    );
    state.set_opacity(0.5, &ctx);
    let texture = state.loaded.as_ref().unwrap().texture.id();
    let mut palette = theme::Theme::carbon().palette;
    palette.background_opacity = 0.8;
    let output = ctx.run(Default::default(), |ctx| {
        state.paint(ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(palette.surface_fill(palette.background)))
            .show(ctx, |ui| {
                ui.label("Readable foreground");
            });
    });
    let image = output.shapes.iter().position(|shape| matches!(&shape.shape, egui::Shape::Mesh(mesh) if mesh.texture_id == texture && mesh.vertices.iter().all(|v| v.color.a() == 128))).unwrap();
    let panel = output.shapes.iter().position(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == palette.surface_fill(palette.background))).unwrap();
    assert!(image < panel);
}

#[test]
fn background_picker_and_worker_stay_local_during_an_ssh_workspace() {
    let directory = tempfile::tempdir().unwrap();
    let path = image_file(directory.path());
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = EditorApp::new(&cc, Startup::default());
    app.workspace
        .set_fixture(Some(crate::app::tests::remote_workspace()));
    app.new_file();
    app.documents[0].fixture_content().text = "unsaved work".into();
    app.set_dialog(Dialog::BackgroundImage);
    app.browse_files(directory.path().to_str().unwrap().into(), &ctx);
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.file_browser.loading && Instant::now() < deadline {
        app.poll(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!app.file_browser.loading);
    assert!(
        app.file_browser.error.is_none(),
        "{:?}",
        app.file_browser.error
    );
    assert!(
        app.file_browser
            .entries
            .iter()
            .any(|e| e.path == path.to_str().unwrap())
    );
    app.choose_background_image(path.to_str().unwrap(), &ctx);
    while app.background_image.loaded.is_none() && Instant::now() < deadline {
        app.background_image.tick(&ctx, &app.image_budget);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        app.background_image.loaded.is_some(),
        "{:?}",
        app.background_image.error
    );
    assert!(app.workspace.as_ref().unwrap().remote.is_some());
    assert_eq!(app.documents[0].text, "unsaved work");
    let texture = app.background_image.loaded.as_ref().unwrap().texture.id();
    app.select_theme("monokai-classic", &ctx);
    assert_eq!(
        app.background_image.loaded.as_ref().unwrap().texture.id(),
        texture
    );
}

#[test]
fn settings_keep_close_visible_with_long_paths_and_errors_in_small_windows() {
    let directory = tempfile::tempdir().unwrap();
    for (width, height, preset) in [
        (850., 600., false),
        (480., 320., false),
        (850., 600., true),
        (480., 320., true),
    ] {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = EditorApp::new(&cc, Startup::default());
        app.background_image
            .choose(
                &format!("/pictures/{}/wallpaper.png", "long-directory/".repeat(15)),
                &ctx,
            )
            .unwrap();
        app.background_image.error =
            Some("Cannot decode background image: unsupported or corrupt data. ".repeat(12));
        if preset {
            app.background_image.choose_preset(&presets::ALL[1], &ctx);
            let budget = Arc::new(crate::images::Budget::default());
            app.background_image.complete(
                app.background_image.generation.load(Ordering::Relaxed),
                Ok(presets::ALL[1].decode(&budget, 2048).unwrap()),
                &ctx,
            );
        }
        app.set_dialog(Dialog::BackgroundSettings);
        let probe = directory.path().join("layout.json");
        ui_probe::install_at(&ctx, probe.clone());
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
        for _ in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| app.dialogs(ctx),
            );
        }
        let data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&probe).unwrap()).unwrap();
        let close = data["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["name"] == "background-image-close")
            .unwrap();
        let coordinates = close["rect"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap() as f32)
            .collect::<Vec<_>>();
        let bounds = egui::Rect::from_min_max(
            egui::pos2(coordinates[0], coordinates[1]),
            egui::pos2(coordinates[2], coordinates[3]),
        );
        assert!(
            screen.contains_rect(bounds),
            "Close outside {screen:?}: {bounds:?}"
        );
        assert_eq!(close["enabled"], true);
    }
}
