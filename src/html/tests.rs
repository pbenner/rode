use super::*;

#[test]
fn hover_feedback_stays_current_when_the_input_channel_is_full() {
    let (input, pending) = mpsc::sync_channel(1);
    let renderer = Renderer {
        state: Arc::new(Mutex::new(State::default())),
        input,
        group: Arc::new(ProcessGroup::default()),
        active: Arc::new(AtomicBool::new(true)),
    };
    assert!(renderer.send("Input.insertText", json!({"text":"keep this"})));
    for x in 0..4000 {
        renderer.hover(Some(egui::pos2(x as f32, 10.)));
    }
    assert_eq!(renderer.state().hover, Some(egui::pos2(3999., 10.)));
    assert_eq!(
        pending.try_recv().unwrap(),
        ("Input.insertText".into(), json!({"text":"keep this"}))
    );
    assert!(matches!(pending.try_recv(), Err(mpsc::TryRecvError::Empty)));
    renderer.hover(None);
    assert!(renderer.state().hover.is_none());
}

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
#[ignore = "requires RODE_HTML_BROWSER pointing to Chromium"]
fn browser_keeps_the_final_static_repaint_after_navigation() {
    let context = egui::Context::default();
    let (wake, ready) = mpsc::channel();
    context.set_request_repaint_callback(move |_| {
        let _ = wake.send(());
    });
    let document = |color: &str| {
        format!(
            "<body style='background:rgb(200,20,20)'><script>\
         let frame=0;function paint(){{document.body.style.background=\
         ++frame<6?'rgb(20,200,20)':'{color}';if(frame<6)requestAnimationFrame(paint)}}\
         requestAnimationFrame(paint)</script>"
        )
    };
    let site = Site::new(
        document("rgb(20,20,200)"),
        "/project/index.html",
        Some("/project"),
    )
    .unwrap();
    let origin = site.origin.clone();
    let details = document("rgb(200,180,20)");
    let read: ReadAsset = Arc::new(move |path| {
        ensure!(
            path == "/project/details.html",
            "unexpected resource {path}"
        );
        Ok(details.as_bytes().to_vec())
    });
    let renderer = Renderer::start(
        site,
        read,
        true,
        false,
        Arc::new(crate::images::Budget::default()),
        context.clone(),
    );
    let await_page = |path: &str, yellow: bool, height: usize| {
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut resize = true;
        loop {
            assert!(
                Instant::now() < deadline,
                "No final painted frame for {path}"
            );
            let _ = context.run(egui::RawInput::default(), |_| {});
            {
                let mut state = renderer.state();
                assert!(state.error.is_none(), "{:?}", state.error);
                if state.loaded && state.location.ends_with(path) && resize {
                    // The native toolbar can resize the canvas just after
                    // navigation, when resource warnings disappear or return.
                    drop(state);
                    assert!(renderer.send(
                        "Emulation.setDeviceMetricsOverride",
                        json!({
                            "width":1000,"height":height,"deviceScaleFactor":1,"mobile":false
                        })
                    ));
                    resize = false;
                    continue;
                }
                if state.loaded
                    && state.location.ends_with(path)
                    && state.frame.take().is_some_and(|frame| {
                        if frame.pixels.size != [1000, height] {
                            return false;
                        }
                        let pixels = &frame.pixels.pixels;
                        let color = pixels[pixels.len() / 2];
                        if yellow {
                            color.r() > 150 && color.g() > 150 && color.b() < 60
                        } else {
                            color.r() < 60 && color.g() < 60 && color.b() > 150
                        }
                    })
                {
                    return;
                }
            }
            ready
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| panic!("No final painted frame for {path}"));
        }
    };
    await_page("/index.html", false, 700);
    for _ in 0..4 {
        // Moving between document tabs freezes and resumes the same browser.
        // Its next navigation must still produce a fresh static frame.
        renderer.visible(false);
        renderer.visible(true);
        await_page("/index.html", false, 700);
        assert!(renderer.send(
            "Page.navigate",
            json!({"url":format!("{origin}/details.html")})
        ));
        await_page("/details.html", true, 660);
        assert!(renderer.send("rode.home", json!({})));
        await_page("/index.html", false, 700);
    }
}

#[test]
#[ignore = "requires RODE_HTML_BROWSER pointing to Chromium"]
fn browser_typesets_offline_math_and_copies_latex_with_document_scripts_on_or_off() {
    fn copy(
        renderer: &Renderer,
        context: &egui::Context,
        wakes: &mpsc::Receiver<()>,
        accept: impl Fn(&str) -> bool,
    ) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let _ = context.run(egui::RawInput::default(), |_| {});
            {
                let mut state = renderer.state();
                assert!(state.error.is_none(), "{:?}", state.error);
                assert!(state.problems.is_empty(), "{:?}", state.problems);
                if let Some(value) = state.selection.take() {
                    if accept(&value) {
                        return value;
                    }
                    assert!(Instant::now() < deadline, "Unexpected clipboard: {value:?}");
                }
            }
            assert!(renderer.send("rode.selection", json!({})));
            wakes
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("HTML math or clipboard never became ready");
        }
    }
    for scripts in [true, false] {
        let context = egui::Context::default();
        let (wake, ready) = mpsc::channel();
        context.set_request_repaint_callback(move |_| {
            let _ = wake.send(());
        });
        let source = r#"<!doctype html><meta charset="utf-8">
<span id="inline">Before \(\frac{1}{2}+\sqrt{x}\) after<script>void 'INVISIBLE_SCRIPT';</script><style>#absent{color:red}</style><span hidden>INVISIBLE_COPY</span></span>
<div id="display">\[\int_0^1 x^2\,dx=\frac{1}{3}\]</div>
<p id="dollar">$x^2$ and $$y^2$$</p>
<pre id="code">\(code stays literal\)</pre>
<span class="no-math" id="literal">$not math$</span>
<mjx-container id="existing">\(already rendered\)</mjx-container>
<math id="native"><mfrac><mn>1</mn><mn>2</mn></mfrac></math>
<p id="invalid">$\frac{1}$</p>
<script>window.katex={marker:'document renderer'};
window.MathJax={startup:{promise:Promise.resolve()}};</script>"#;
        let site = Site::new(source.into(), "/project/math.html", Some("/project")).unwrap();
        let reader: ReadAsset = Arc::new(|path| bail!("Unexpected math asset read: {path}"));
        let renderer = Renderer::start(
            site,
            reader,
            scripts,
            false,
            Arc::new(crate::images::Budget::default()),
            context.clone(),
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        while !renderer.state().loaded {
            let _ = context.run(egui::RawInput::default(), |_| {});
            assert!(
                renderer.state().error.is_none(),
                "{:?}",
                renderer.state().error
            );
            ready
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("HTML math page did not load");
        }
        // Run after the fallback's DOM work and actual font loading. Report via
        // the same copy bridge as the GUI; no test-only browser protocol exists.
        assert!(renderer.send(
            "Runtime.evaluate",
            json!({"expression":r#"
document.body.getBoundingClientRect();
document.fonts.ready.then(() => {
    const report = {
        inline: document.querySelector('#inline annotation')?.textContent,
        display: !!document.querySelector('#display .katex-display'),
        dollar: document.querySelectorAll('#dollar .katex').length,
        code: document.querySelector('#code').innerHTML,
        literal: document.querySelector('#literal').innerHTML,
        existing: document.querySelector('#existing').innerHTML,
        native: document.querySelector('#native mfrac')?.textContent,
        invalid: !!document.querySelector('#invalid .katex-error'),
        font: document.fonts.check('16px KaTeX_Main'),
        ownRenderer: window.katex?.marker || null,
    };
    const result = document.createElement('p');
    result.textContent = JSON.stringify(report);
    document.body.append(result);
    getSelection().selectAllChildren(result);
});"#})
        ));
        let report = copy(&renderer, &context, &ready, |value| value.starts_with('{'));
        let report: Value = serde_json::from_str(&report).unwrap();
        assert_eq!(report["inline"], r"\frac{1}{2}+\sqrt{x}");
        assert_eq!(report["display"], true);
        assert_eq!(report["dollar"], 2);
        assert_eq!(report["code"], r"\(code stays literal\)");
        assert_eq!(report["literal"], "$not math$");
        assert_eq!(report["existing"], r"\(already rendered\)");
        assert_eq!(report["native"], "12");
        assert_eq!(report["invalid"], true);
        assert_eq!(report["font"], true);
        assert_eq!(
            report["ownRenderer"].as_str(),
            scripts.then_some("document renderer")
        );
        assert!(renderer.send(
            "Runtime.evaluate",
            json!({"expression":
            "getSelection().selectAllChildren(document.querySelector('#inline'))"})
        ));
        assert_eq!(
            copy(&renderer, &context, &ready, |value| value
                .starts_with("Before")),
            r"Before $\frac{1}{2}+\sqrt{x}$ after"
        );
        assert!(renderer.send("Runtime.evaluate", json!({"expression":r#"
(() => {
    const node = document.createTreeWalker(document.querySelector('#inline .katex-html'), NodeFilter.SHOW_TEXT).nextNode();
    const range = document.createRange(); range.selectNodeContents(node);
    getSelection().removeAllRanges(); getSelection().addRange(range);
    window.beforeCopy = {node, start: getSelection().anchorOffset, end: getSelection().focusOffset};
})();"#})));
        assert_eq!(
            copy(&renderer, &context, &ready, |value| value.starts_with('$')),
            r"$\frac{1}{2}+\sqrt{x}$"
        );
        assert!(renderer.send("Runtime.evaluate", json!({"expression":r#"
window.keptSelection = getSelection().anchorNode === beforeCopy.node
    && getSelection().focusNode === beforeCopy.node
    && getSelection().anchorOffset === beforeCopy.start && getSelection().focusOffset === beforeCopy.end;
document.body.innerHTML = '<span class="katex" id="pretypeset">Already rendered</span>';
document.head.querySelectorAll('style').forEach(node => node.remove());
const style = document.createElement('style'); style.textContent = '.katex {font-size:31px}'; document.head.append(style);
"#})));
        assert!(renderer.send(
            "Runtime.evaluate",
            json!({"expression":super::math::script()})
        ));
        assert!(renderer.send("Runtime.evaluate", json!({"expression":r#"
const report = document.createElement('p');
report.textContent = `kept:${keptSelection}|styles:${document.querySelectorAll('style').length}|size:${getComputedStyle(document.querySelector('#pretypeset')).fontSize}`;
document.body.append(report); getSelection().selectAllChildren(report);
"#})));
        assert_eq!(
            copy(&renderer, &context, &ready, |value| value
                .starts_with("kept:")),
            "kept:true|styles:1|size:31px"
        );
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
fn hidden_visualization_folders_admit_sibling_assets_without_exposing_other_hidden_paths() {
    let site = Site::new(
        String::new(),
        "/project/.visualizations/plot.html",
        Some("/project"),
    )
    .unwrap();
    assert_eq!(site.root, Path::new("/project/.visualizations"));
    let css = format!("{}/style.css", site.origin);
    assert_eq!(
        site.resolve(&css).unwrap(),
        Path::new("/project/.visualizations/style.css")
    );
    assert!(
        Site::validate_asset(&site.root, Path::new("/project/.visualizations/style.css")).is_ok()
    );
    for path in ["/.env", "/%2e%2e%2fprivate.txt", "/.secret/hidden.js"] {
        assert!(
            site.resolve(&format!("{}{path}", site.origin)).is_err(),
            "{path}"
        );
    }
    assert!(Site::validate_asset(&site.root, Path::new("/project/.env")).is_err());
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
