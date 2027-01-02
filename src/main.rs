//! Desktop entry point and internal helper dispatch.
//!
//! Helper flags return before GUI/storage initialization. Ordinary startup parses
//! local/SSH choices, creates private framework persistence, and hands shared
//! preferences to the field-merging writer before constructing the native window.

use std::path::PathBuf;

fn main() -> eframe::Result {
    // SAFETY: startup precedes GUI, runtime and worker-thread initialization.
    if let Err(error) = unsafe { rode_host_core::private_tmp::initialize() } {
        eprintln!("Cannot prepare private temporary storage: {error:#}");
        std::process::exit(1);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 3 && args[0] == "--csv-helper" {
        let result = serde_json::from_str(&args[2])
            .map_err(anyhow::Error::from)
            .and_then(|options| {
                rode::spreadsheet::coordinator_csv(std::path::Path::new(&args[1]), options)
            });
        if let Err(error) = result {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.len() == 2 && args[0] == "--spreadsheet-helper" {
        if let Err(error) = rode::spreadsheet::coordinator(std::path::Path::new(&args[1])) {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(unix)]
    let askpass_alias = std::env::args_os().next().is_some_and(|program| {
        std::path::Path::new(&program).file_name() == Some(std::ffi::OsStr::new("askpass"))
    });
    #[cfg(unix)]
    if askpass_alias || args.first().is_some_and(|arg| arg == "--ssh-askpass") {
        let question = if askpass_alias { &args[..] } else { &args[1..] };
        if let Err(error) = rode::ssh::authentication::askpass(question) {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.len() == 2
        && matches!(
            args[0].as_str(),
            "--pdf-helper" | "--pptx-helper" | "--docx-helper"
        )
    {
        let format = match args[0].as_str() {
            "--pptx-helper" => rode::pdf::Format::Pptx,
            "--docx-helper" => rode::pdf::Format::Docx,
            _ => rode::pdf::Format::Pdf,
        };
        if let Err(error) = rode::pdf::coordinator_for(std::path::Path::new(&args[1]), format) {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args
        .first()
        .is_some_and(|arg| matches!(arg.as_str(), "--ssh-client-master" | "--ssh-client-channel"))
    {
        match rode::ssh::client_cli(&args) {
            Ok(code) => std::process::exit(code),
            Err(error) => {
                eprintln!("{error:#}");
                std::process::exit(255);
            }
        }
    }
    if args.first().is_some_and(|arg| arg == "--bwrap-launch") {
        // SAFETY: This is a fresh process; no GUI, workers or services have
        // been initialized. Bubblewrap takes ownership of process setup/exit.
        if let Err(error) = unsafe { rode_host_core::bwrap::launch(&args[1..]) } {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.first().is_some_and(|arg| {
        matches!(
            arg.as_str(),
            "--landlock-launch"
                | "--codex-models-refresh"
                | "--claude-output-styles"
                | "--git-credential"
                | "--agent-file-tool"
                | "--agent-undo"
                | "--mise-launch"
                | "--slurm-step"
                | "--slurm-terminal"
                | "--compute-step"
                | "--compute-runtime"
                | "--process"
                | "--runtime-cache"
                | "--inference-worker"
                | "--file-transfer"
                | "--file-transfer-worker"
                | "--directory-watch"
                | "--shared-folder-export"
                | "--shared-folder-export-worker"
                | "--shared-folder-mount"
                | "--shared-folder-unmount"
        )
    }) {
        if let Err(error) = rode_session::cli(&args) {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.first().is_some_and(|a| a == "--codex") {
        if let Err(error) = rode::bundled::codex(&args[1..]) {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.as_slice() == ["--debug-helper"] {
        if let Err(error) = rode::debugger::bridge::coordinator() {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.as_slice() == ["--vault-helper"] {
        if let Err(error) = rode::vault::coordinator() {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.as_slice() == ["--latex-helper"] {
        if let Err(error) = rode::latex::coordinator() {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "--session-service") {
        let result = if args.get(1).is_some_and(|arg| arg == "request") {
            use std::io::Read;
            let mut bytes = vec![];
            std::io::stdin()
                .take(256 * 1024 + 1)
                .read_to_end(&mut bytes)
                .map_err(anyhow::Error::from)
                .and_then(|_| {
                    anyhow::ensure!(bytes.len() <= 256 * 1024, "Session request too large");
                    let request = serde_json::from_slice(&bytes)?;
                    let response = rode_session::request(
                        &request,
                        &rode_session::Launcher {
                            executable: rode_session::current_executable()?,
                            prefix: vec!["--session-service".into()],
                        },
                    )?;
                    serde_json::to_writer(std::io::stdout().lock(), &response)?;
                    Ok(())
                })
        } else {
            rode_session::cli(&args[1..])
        };
        if let Err(error) = result {
            rode_session::report_error(&args[1..], &error);
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.as_slice() == ["--theme-licenses"] {
        print!(
            "Inter 4.1 — Rasmus Andersson and the Inter Project Authors\nUpstream: https://github.com/rsms/inter/releases/tag/v4.1\n\n{}\n",
            include_str!("../assets/fonts/Inter-LICENSE.txt")
        );
        print!(
            "JetBrains Mono 2.304 — The JetBrains Mono Project Authors\nUpstream: https://github.com/JetBrains/JetBrainsMono/releases/tag/v2.304\n\n{}\n",
            include_str!("../assets/fonts/JetBrainsMono-OFL.txt")
        );
        print!(
            "Oxanium — The Oxanium Project Authors\nUpstream: https://github.com/googlefonts/oxanium\n\n{}\n",
            include_str!("../assets/fonts/Oxanium-OFL.txt")
        );
        print!(
            "DejaVu fonts 2.37 — Unicode fallback faces (Sans and Sans Mono)\nUpstream: https://github.com/dejavu-fonts/dejavu-fonts/releases/tag/version_2_37\n\n{}\n",
            include_str!("../assets/fonts/DejaVu-LICENSE.txt")
        );
        print!(
            "Noto Sans Math 3.000 — The Noto Project Authors\nUpstream: https://github.com/notofonts/math/releases/tag/NotoSansMath-v3.000\n\n{}\n",
            include_str!("../assets/fonts/NotoSansMath-OFL.txt")
        );
        print!(
            "KaTeX 0.19.1 — Khan Academy and other contributors (HTML math engine, extensions and fonts)\nUpstream: https://github.com/KaTeX/KaTeX/releases/tag/v0.19.1\n\n{}\n",
            include_str!("../assets/katex/LICENSE")
        );
        for license in two_face::acknowledgement::listing().for_themes() {
            println!("{}\n{}\n", license.rel_path.display(), license.text);
        }
        print!(
            "\nSynthWave ’84 — Robb Owen\nUpstream: https://github.com/robb0wen/synthwave-vscode\nRevision: ecfa2fe1279f7233663fa3f98a96e6756000567b\n\n{}",
            include_str!("../packaging/licenses/synthwave84-LICENSE-MIT")
        );
        print!(
            "\nMonokai Pro (CE) — Monokai\nUpstream: https://github.com/monokai-pro/zed\nRevision: 7b4ebf709abe9870a3fc9bafc1e80796e5f0e97c\n\n{}",
            include_str!("../packaging/licenses/monokai-pro-ce-LICENSE-MIT")
        );
        for (name, upstream, revision, license) in [
            (
                "Monokai Classic — Microsoft Corporation; based on Monokai by Wimer Hazenberg",
                "https://github.com/microsoft/vscode/tree/3a1b4ed48dd0c8518f4cbee18e546b51979a71f4/extensions/theme-monokai",
                "3a1b4ed48dd0c8518f4cbee18e546b51979a71f4",
                include_str!("../packaging/licenses/monokai-classic-LICENSE-MIT"),
            ),
            (
                "One Monokai — Joshua Azemoh",
                "https://github.com/azemoh/vscode-one-monokai",
                "42444827bc178f289285bb9acc79066ecff18f83",
                include_str!("../packaging/licenses/one-monokai-LICENSE-MIT"),
            ),
            (
                "Monokai Vibrant — Dylan Marsh",
                "https://github.com/dylantmarsh/monokai-vibrant",
                "7ce4e6131aa3b0a0ffd354f7c8b1223711115529",
                include_str!("../packaging/licenses/monokai-vibrant-LICENSE-MIT"),
            ),
            (
                "Monokai Dimmed — Microsoft Corporation",
                "https://github.com/microsoft/vscode",
                "3a1b4ed48dd0c8518f4cbee18e546b51979a71f4",
                include_str!("../packaging/licenses/monokai-dimmed-LICENSE-MIT"),
            ),
        ] {
            print!("\n{name}\nUpstream: {upstream}\nRevision: {revision}\n\n{license}");
        }
        print!(
            "\n{}\n{}",
            include_str!("../packaging/licenses/backgrounds-NOTICE"),
            include_str!("../packaging/licenses/backgrounds-CC0-1.0"),
        );
        return Ok(());
    }
    if args.as_slice() == ["--syntax-licenses"] {
        for license in two_face::acknowledgement::listing().for_syntaxes() {
            println!("{}\n{}\n", license.rel_path.display(), license.text);
        }
        return Ok(());
    }
    if args.as_slice() == ["--marp-helper"] {
        if let Err(error) = rode::marp::coordinator() {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.as_slice() == ["--extension-helper"] {
        if let Err(error) = rode::extensions::coordinator() {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.as_slice() == ["--file-helper"] {
        let result = (|| -> anyhow::Result<()> {
            let request = serde_json::from_reader(std::io::stdin().lock())?;
            let response = if let rode::files::Request::Prepare { path, sandbox } = &request {
                let plan = rode::sandbox::prepare_native(path, sandbox)?;
                let mut response = rode::files::local(&rode::files::Request::List {
                    path: plan.root.clone(),
                })?;
                response.project = Some(plan);
                response
            } else {
                rode::files::local(&request)?
            };
            serde_json::to_writer(std::io::stdout().lock(), &response)?;
            Ok(())
        })();
        if let Err(error) = result {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        let theme_ids = rode::theme::Theme::builtins()
            .into_iter()
            .map(|theme| theme.id)
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "RODE — native Rust editor\n\nUsage: rode [FILE|DIRECTORY] [--theme THEME] [--syntax-theme THEME] [--sandbox]\n       rode --ssh HOST [--remote-path PATH] [--user USER] [--port PORT]\n            [--identity FILE] [--jump HOST] [--ssh-config FILE] [--ssh-backend russh|openssh] [--remote-helper PATH] [--no-x11] [--sandbox]\n\nWith no target, the current directory opens in Normal mode unless --sandbox is explicit.\nLocal files open in a tab. Their folder becomes a project when safe to infer one.\nRust SSH is the default and needs no local ssh executable.\nCommon ~/.ssh/config settings are supported; select openssh for advanced configurations.\nAuthentication happens in the terminal. Host services use a matching native Linux helper.\nThemes: {theme_ids}, or custom:FILENAME.\nDefault theme: {}.\nSyntax themes: ui (follow UI), monokai-classic, monokai-pro, one-monokai, monokai-vibrant, monokai-dimmed, synthwave84, synthwave84-neon, dracula, catppuccin-mocha, nord, monokai, one-half-dark, or custom:FILENAME.\nEmbedded acknowledgements: rode --syntax-licenses / --theme-licenses.",
            rode::theme::DEFAULT_THEME_ID
        );
        println!(
            "\nOptional Codex runtime: rode --codex [ARGUMENTS], e.g. rode --codex login.\nUse Install Codex in Agent chat or supply an installed Codex executable."
        );
        return Ok(());
    }
    let mut startup = rode::app::Startup::default();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--no-x11" {
            startup
                .remote
                .get_or_insert_with(Default::default)
                .x11_forwarding = false;
        } else if arg == "--sandbox" {
            startup.sandbox = true;
        } else if arg == "--theme" || arg == "--syntax-theme" {
            i += 1;
            let Some(value) = args.get(i) else {
                eprintln!("Missing value for {arg}. Run rode --help.");
                std::process::exit(2);
            };
            if arg == "--syntax-theme" {
                startup.syntax_theme = Some(value.clone());
            } else {
                startup.theme = Some(value.clone());
            }
        } else if matches!(
            arg.as_str(),
            "--ssh"
                | "--remote-path"
                | "--user"
                | "--port"
                | "--identity"
                | "--jump"
                | "--ssh-config"
                | "--ssh-backend"
                | "--remote-helper"
        ) {
            i += 1;
            let Some(value) = args.get(i) else {
                eprintln!("Missing value for {arg}. Run rode --help.");
                std::process::exit(2);
            };
            let profile = startup.remote.get_or_insert_with(Default::default);
            match arg.as_str() {
                "--ssh" => profile.host.clone_from(value),
                "--remote-path" => profile.root.clone_from(value),
                "--user" => profile.user.clone_from(value),
                "--port" => profile.port.clone_from(value),
                "--identity" => profile.identity.clone_from(value),
                "--jump" => profile.jump.clone_from(value),
                "--ssh-config" => profile.config.clone_from(value),
                "--ssh-backend" => {
                    profile.backend = match value.as_str() {
                        "russh" => rode::ssh::Backend::Russh,
                        "openssh" => rode::ssh::Backend::OpenSsh,
                        _ => {
                            eprintln!("SSH backend must be russh or openssh");
                            std::process::exit(2);
                        }
                    }
                }
                "--remote-helper" => profile.remote_helper.clone_from(value),
                _ => unreachable!(),
            }
        } else if arg.starts_with('-') {
            eprintln!("Unknown option: {arg}. Run rode --help.");
            std::process::exit(2);
        } else {
            startup.local = Some(PathBuf::from(arg));
        }
        i += 1;
    }
    // No target defaults to CWD in Normal mode; retain that implicit intent.
    // Explicit files/directories and SSH targets retain their normal resolution.
    if startup.local.is_none() && startup.remote.is_none() {
        startup.cwd = Some(std::env::current_dir().map_err(|error| {
            eframe::Error::AppCreation(format!("Cannot open the current directory: {error}").into())
        })?);
    }
    let wake = std::sync::Arc::new(std::sync::OnceLock::<eframe::egui::Context>::new());
    let notify = wake.clone();
    let path = eframe::storage_dir("RODE")
        .ok_or_else(|| eframe::Error::AppCreation("Cannot find the preferences directory".into()))?
        .join("app.ron");
    let preferences = rode::persistence::Preferences::open(
        path,
        std::sync::Arc::new(move || {
            if let Some(ctx) = notify.get() {
                ctx.request_repaint();
            }
        }),
    );
    let native_state = rode::persistence::NativeState::new(&preferences)
        .map_err(|e| eframe::Error::AppCreation(e.into()))?;
    let options = eframe::NativeOptions {
        persistence_path: Some(native_state.path.clone()),
        viewport: eframe::egui::ViewportBuilder::default()
            // X11 needs an alpha-capable visual at creation for the initial
            // appearance and saved window-opacity settings.
            .with_transparent(true)
            .with_title("RODE · Rust / SSH / Development Environment")
            .with_inner_size([1380.0, 900.0])
            .with_min_inner_size([850.0, 560.0]),
        renderer: eframe::Renderer::Glow,
        vsync: true,
        ..Default::default()
    };
    let display_guard = std::sync::Arc::new(std::sync::Mutex::new(None));
    let monitor = display_guard.clone();
    let result = eframe::run_native(
        "RODE",
        options,
        Box::new(move |cc| {
            let _ = wake.set(cc.egui_ctx.clone());
            let app = rode::app::EditorApp::new_native(cc, startup, preferences);
            let checkpoint = app.recovery_barrier();
            match rode::desktop::Guard::watch(cc, move || {
                // Never depend on the failed UI thread or filesystem for exit.
                std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    unsafe { libc::_exit(70) };
                });
                eprintln!("Native display disconnected; releasing desktop attachments.");
                checkpoint();
                unsafe { libc::_exit(70) };
            }) {
                Ok(guard) => *monitor.lock().unwrap() = guard,
                Err(error) => eprintln!("Native display monitoring unavailable: {error:#}"),
            }
            Ok(Box::new(app))
        }),
    );
    drop(display_guard.lock().unwrap().take());
    drop(native_state);
    #[cfg(target_os = "linux")]
    if matches!(
        &result,
        Err(eframe::Error::Glutin(_)) | Err(eframe::Error::NoGlutinConfigs(..))
    ) && std::env::var_os("RODE_GL_FALLBACK").is_none()
        && std::path::Path::new("/usr/share/glvnd/egl_vendor.d/50_mesa.json").exists()
    {
        use std::os::unix::process::CommandExt;
        eprintln!("OpenGL startup failed; retrying with Mesa software rendering.");
        if let Ok(executable) = rode_session::current_executable() {
            let error = std::process::Command::new(executable)
                .args(std::env::args_os().skip(1))
                .env("RODE_GL_FALLBACK", "1")
                .env("__GLX_VENDOR_LIBRARY_NAME", "mesa")
                .env(
                    "__EGL_VENDOR_LIBRARY_FILENAMES",
                    "/usr/share/glvnd/egl_vendor.d/50_mesa.json",
                )
                .env("LIBGL_ALWAYS_SOFTWARE", "1")
                .exec();
            eprintln!("Could not restart with software rendering: {error}");
        }
    }
    result
}
