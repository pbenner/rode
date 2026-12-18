use super::*;

#[test]
fn html_paths_and_resource_types() {
    for path in ["report.html", "REPORT.HTM", "/project/index.xhtml"] {
        assert!(is_path(path));
    }
    assert!(!is_path("report.html.txt"));
    assert_eq!(site::mime("style.CSS"), "text/css; charset=utf-8");
    assert_eq!(site::mime("plot.svg"), "image/svg+xml");
    assert_eq!(
        site::mime("interactive.mjs"),
        "text/javascript; charset=utf-8"
    );
}

#[test]
fn site_encodes_names_and_limits_assets_to_the_preview_root() {
    let site = Site::new(
        "unsaved".into(),
        "/project/reports/a % ü.html",
        Some("/project"),
    )
    .unwrap();
    let url = site.url().unwrap();
    assert_eq!(
        site.resolve(&url).unwrap(),
        PathBuf::from("/project/reports/a % ü.html")
    );
    assert_eq!(
        site.resolve(&format!("{}/styles/main.css?version=1", site.origin))
            .unwrap(),
        PathBuf::from("/project/styles/main.css")
    );
    for path in [
        "/.env",
        "/%2eenv",
        "/folder/%2e%2e/secret",
        "/%2f..%2fsecret",
        "/a%5cb",
        "/a%00b",
    ] {
        // Browsers normalize literal dot segments before issuing a request; they
        // must never map to a path outside the captured root.
        if let Ok(path) = site.resolve(&format!("{}{path}", site.origin)) {
            assert!(path.starts_with("/project"));
            assert!(
                !path
                    .components()
                    .any(|part| matches!(part, std::path::Component::ParentDir))
            );
        }
    }
    assert!(site.resolve("https://example.com/secret").is_err());
    assert!(
        site.resolve(&format!("{}-other/file", site.origin))
            .is_err()
    );
    let reader: ReadAsset = Arc::new(|_| panic!("the open document must use its unsaved buffer"));
    assert_eq!(site.resource(&url, &reader).unwrap(), b"unsaved");
}

#[test]
#[ignore = "requires RODE_HTML_BROWSER pointing to Chromium"]
fn browser_renders_css_javascript_and_cleans_up_its_process() {
    let context = egui::Context::default();
    let (wake, ready) = mpsc::channel();
    context.set_request_repaint_callback(move |_| {
        let _ = wake.send(());
    });
    let site = Site::new("<link rel='stylesheet' href='style.css'><h1>HTML preview</h1><script>document.body.style.background='rgb(20,120,40)'</script>".into(), "/project/index.html", Some("/project")).unwrap();
    let read: ReadAsset = Arc::new(|path| {
        ensure!(path == "/project/style.css", "unexpected resource {path}");
        Ok(b"h1 {color:white; font-size:32px}".to_vec())
    });
    let renderer = Renderer::start(
        site,
        read,
        true,
        false,
        Arc::new(crate::images::Budget::default()),
        context.clone(),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let _ = context.run(egui::RawInput::default(), |_| {});
        {
            let state = renderer.state();
            assert!(state.error.is_none(), "{:?}", state.error);
            if state.loaded
                && state.frame.as_ref().is_some_and(|frame| {
                    frame
                        .pixels
                        .pixels
                        .iter()
                        .any(|c| c.g() > 90 && c.r() < 60 && c.b() < 90)
                })
            {
                break;
            }
        }
        ready
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("HTML never rendered CSS and JavaScript");
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let group = renderer.group.clone();
    drop(renderer);
    while !group.is_finished() {
        assert!(Instant::now() < deadline, "HTML browser did not stop");
        std::thread::yield_now();
    }
}

#[test]
fn hidden_paths_control_bytes_and_other_origins_are_rejected() {
    let site = Site::new(String::new(), "/project/index.html", Some("/project")).unwrap();
    for suffix in [
        "/.env",
        "/%2eenv",
        "/assets/.secret",
        "/a%00b",
        "/a%5cb",
        "/assets/%0ab",
    ] {
        assert!(
            site.resolve(&format!("{}{suffix}", site.origin)).is_err(),
            "{suffix}"
        );
    }
    let site = Site::new(String::new(), "/outside/report.html", Some("/project")).unwrap();
    assert_eq!(site.root, PathBuf::from("/outside"));
}

#[test]
fn explicitly_opened_hidden_html_keeps_its_source_without_exposing_hidden_siblings() {
    for path in ["/project/.report.html", "/project/.preview/index.html"] {
        let site = Site::new("<h1>Private report</h1>".into(), path, Some("/project")).unwrap();
        let reader: ReadAsset = Arc::new(|_| panic!("Source must use its captured buffer"));
        assert_eq!(
            site.resource(&site.url().unwrap(), &reader).unwrap(),
            b"<h1>Private report</h1>"
        );
        assert!(
            site.resource(&format!("{}/.env", site.origin), &reader)
                .is_err()
        );
    }
    assert!(Site::new(String::new(), "/", None).is_err());
}

#[test]
fn canonical_asset_replies_reject_hidden_aliases_and_sibling_projects() {
    let root = Path::new("/project");
    assert!(Site::validate_asset(root, Path::new("/project/assets/style.css")).is_ok());
    for path in [
        "/project/.env",
        "/project/assets/.secret.json",
        "/project-neighbor/style.css",
        "/outside/asset.js",
    ] {
        assert!(
            Site::validate_asset(root, Path::new(path)).is_err(),
            "{path}"
        );
    }
}

#[test]
fn browser_discovery_skips_non_executable_path_entries() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = tempfile::tempdir().unwrap();
    let first = fixture.path().join("first");
    let last = fixture.path().join("last");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&last).unwrap();
    for (directory, mode) in [(&first, 0o600), (&last, 0o700)] {
        let path = directory.join("chromium");
        std::fs::write(&path, "fixture").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    let paths = std::env::join_paths([&first, &last]).unwrap();
    assert_eq!(
        find_executable(&paths, "chromium"),
        Some(last.join("chromium"))
    );
}
