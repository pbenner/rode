//! One early helper dispatch path for both installed and standalone frontends.
//! Keep bootstrap dispatch here so the two packaging targets cannot drift.

use crate::terminal::attach_stream;
use crate::*;

/// Run the headless helper's process entry point, reporting fatal CLI failures.
///
/// Both the Cargo-installed frontend and the standalone/static helper use this
/// entry point. It reads process arguments and exits with status 1 on failure;
/// ordinary library callers should use [`crate::cli`] and handle its result.
///
/// # Safety
/// Call only at process startup before creating worker threads or initializing
/// a runtime. The bubblewrap branch may replace process state and exec in place.
pub unsafe fn helper_main() {
    // SAFETY: required by this entry point, before any runtime or worker thread.
    if let Err(error) = unsafe { rode_host_core::private_tmp::initialize() } {
        eprintln!("Cannot prepare private temporary storage: {error:#}");
        std::process::exit(1);
    }
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    if arguments.first().is_some_and(|arg| arg == "--bwrap-launch") {
        // SAFETY: this entry point requires a fresh, single-threaded process.
        if let Err(error) = unsafe { rode_host_core::bwrap::launch(&arguments[1..]) } {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return;
    }
    if let Err(error) = crate::cli(&arguments) {
        crate::report_error(&arguments, &error);
        std::process::exit(1);
    }
}

/// Entry point shared by the standalone headless helper and the GUI binary's
/// local fallback. No windowing code is linked into rode-sessiond.
pub fn cli(args: &[String]) -> Result<()> {
    if args
        .first()
        .is_some_and(|arg| arg == rode_host_core::agent_styles::FLAG)
    {
        return rode_host_core::agent_styles::launch(&args[1..]);
    }
    if args
        .first()
        .is_some_and(|arg| arg == rode_host_core::agent_catalog::FLAG)
    {
        return rode_host_core::agent_catalog::launch(&args[1..]);
    }
    if args == ["--agent-undo"] {
        return rode_host_core::agent_undo::serve();
    }
    if args
        .first()
        .is_some_and(|arg| arg.starts_with("--shared-folder-"))
    {
        return rode_host_core::shared_folders::cli(args);
    }
    if args.first().is_some_and(|s| s == "--git-credential") {
        return rode_host_core::project::git_auth::helper(&args[1..]);
    }
    if args.first().is_some_and(|s| s == "--landlock-launch") {
        return rode_host_core::landlock::launch(&args[1..]);
    }
    if args.first().is_some_and(|s| s == "--mise-launch") {
        rode_host_core::supervisor::signals()?;
        return rode_host_core::mise::native::launch(&args[1..]);
    }
    match args.first().map(String::as_str) {
        Some("--slurm-step") => return rode_host_core::slurm::native::step(&args[1..]),
        Some("--slurm-terminal") => return rode_host_core::slurm::native::terminal(&args[1..]),
        Some("--compute-step") => return rode_host_core::slurm::native::compute(&args[1..], false),
        Some("--compute-runtime") => {
            return rode_host_core::slurm::native::compute(&args[1..], true);
        }
        _ => {}
    }
    if args.len() == 1 {
        match args[0].as_str() {
            "--inference-worker" => return inference::worker(),
            "--file-transfer" => return rode_host_core::transfer::launch(),
            "--file-transfer-worker" => return rode_host_core::transfer::serve(),
            "--agent-file-tool" => return rode_host_core::agent_files::serve(),
            "host-rpc" => return host::serve(),
            "--host-info" => return host::info(),
            "--runtime-cache" => return rode_host_core::runtime_cache::serve(),
            "--process" => return rode_host_core::supervisor::serve(),
            "--workspace-request" => return host::workspace_request(),
            "--host-worker" => return host::worker(),
            "--file-helper" => return host::file_request(),
            "--directory-watch" => return rode_host_core::directory_watch::serve(),
            "--debug-helper" => return rode_host_core::debugger::bridge::coordinator(),
            "--vault-helper" => return rode_host_core::vault::coordinator(),
            "--latex-helper" => return rode_host_core::latex::coordinator(),
            "--marp-helper" => return rode_host_core::marp::coordinator(),
            "--extension-helper" => return rode_host_core::extensions::coordinator(),
            _ => {}
        }
    }
    match args.first().map(String::as_str) {
        Some("protocol") if args.len() == 1 => {
            println!("{PROTOCOL}");
            Ok(())
        }
        Some("protocol") if args.len() == 2 && args[1] == "--capabilities" => {
            // Local overrides need the same capability check as SSH helpers,
            // without hashing the executable or enforcing deployment sizes.
            serde_json::to_writer(
                std::io::stdout().lock(),
                &rode_host_protocol::helper::Info::current(env!("CARGO_PKG_VERSION"), PROTOCOL),
            )?;
            Ok(())
        }
        Some("serve") => serve(),
        Some("request") => {
            let mut bytes = vec![];
            std::io::stdin()
                .take(framing::AGENT.limit() as u64 + 1)
                .read_to_end(&mut bytes)?;
            let request = framing::decode_request(&bytes)?;
            let launcher = Launcher {
                executable: current_executable()?,
                prefix: vec![],
            };
            let response = request_result(request, &launcher);
            serde_json::to_writer(std::io::stdout().lock(), &response)?;
            Ok(())
        }
        Some("attach-runtime") if args.len() == 3 => runtimes::bridge(&args[1], &args[2]),
        Some("attach-agent") if args.len() == 3 => {
            agents::bridge(&args[1], &args[2], false, Default::default())
        }
        Some("attach-agent") if args.len() == 4 && args[1] == "--heartbeat" => {
            agents::bridge(&args[2], &args[3], true, Default::default())
        }
        Some("attach-agent") if args.len() == 5 && args[1] == "--heartbeat" => {
            agents::bridge(&args[2], &args[3], true, serde_json::from_str(&args[4])?)
        }
        Some("attach") if args.len() == 3 => attach(&args[1], &args[2], false),
        Some("attach") if args.len() == 4 && args[1] == "--framed" => {
            attach(&args[2], &args[3], true)
        }
        Some("attach") if args.len() == 5 && args[1..3] == ["--framed", "--heartbeat"] => {
            attach_stream(&args[3], &args[4], true, true)
        }
        _ => bail!("Usage: rode-sessiond serve | request | attach SESSION POLICY"),
    }
}
fn request_result(request: Request, launcher: &Launcher) -> Response {
    crate::request(&request, launcher).unwrap_or_else(|error| Response::Error(format!("{error:#}")))
}
