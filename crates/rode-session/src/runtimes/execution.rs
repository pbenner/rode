//! Controller launch, command dispatch, publication and acknowledged shutdown.
use super::notebook_output::event as notebook_event;
use super::*;

const TERMINAL_EVENT_LIMIT: usize = 128;

enum Controller {
    Inference(Box<crate::inference::Client>),
    Notebook(Box<notebook::Kernel>),
    Debugger(Box<debugger::protocol::Client>),
}
fn launch(spec: &Spec) -> Result<Controller> {
    let argv: Vec<_> = spec.prefix.iter().chain(&spec.argv).cloned().collect();
    let mut command = rode_host_core::command::from_argv(&argv)?;
    command
        .current_dir(&spec.root)
        .env_clear()
        .envs(&spec.env)
        .env("NO_COLOR", "1");
    rode_host_core::private_tmp::command(&mut command)?;
    let session = rode_runtime_core::process::spawn(command)?;
    match &spec.start {
        Start::Inference { profile, .. } => Ok(Controller::Inference(Box::new(
            crate::inference::Client::new(session, profile.clone())?,
        ))),
        Start::Notebook { name } => Ok(Controller::Notebook(Box::new(
            notebook::Kernel::from_session(
                session,
                spec.python.clone(),
                name.clone(),
                spec.target
                    .as_ref()
                    .map(|target| format!("Slurm job {}", target.id))
                    .unwrap_or_else(|| "Project host".into()),
                Duration::from_secs(60),
            )?,
        ))),
        Start::Debugger { launch, settings } => Ok(Controller::Debugger(Box::new(
            debugger::protocol::Client::from_session(
                session,
                launch.as_ref().clone(),
                settings.as_ref().clone(),
            )?,
        ))),
    }
}
pub(super) fn run(job: Arc<Job>, input: mpsc::Receiver<Envelope>, spec: Spec) {
    let mut controller = match launch(&spec) {
        Ok(c) => c,
        Err(error) => {
            let mut s = job.shared.lock().unwrap();
            s.view.error = format!("{error:#}");
            s.view.info.alive = false;
            s.view.info.busy = false;
            if s.view.info.kind == Kind::Inference {
                s.view.info.status = "Failed".into();
            }
            s.finished = true;
            s.revision += 1;
            job.changed.notify_all();
            return;
        }
    };
    loop {
        let mut changed = false;
        let shared = job.shared.lock().unwrap();
        if !shared.view.info.persistent
            && !shared.view.info.attached
            && job.dependents.load(Ordering::Acquire) == 0
            && (shared.ever_attached || job.created.elapsed() > Duration::from_secs(30))
        {
            job.stop.store(true, Ordering::Release);
        }
        let stopping = job.stop.load(Ordering::Acquire);
        drop(shared);
        if stopping {
            break;
        }
        for _ in 0..32 {
            let Ok(envelope) = input.try_recv() else {
                break;
            };
            if job
                .shared
                .lock()
                .unwrap()
                .view
                .acknowledgements
                .contains(&envelope.id)
            {
                continue;
            }
            changed = true;
            let result = apply(&mut controller, &job, envelope.command);
            let mut shared = job.shared.lock().unwrap();
            shared.view.acknowledgement = envelope.id;
            let acknowledgement = shared.view.acknowledgement.clone();
            shared.view.acknowledgements.push(acknowledgement);
            if shared.view.acknowledgements.len() > 256 {
                shared.view.acknowledgements.remove(0);
            }
            shared.view.error = result.err().map(|e| format!("{e:#}")).unwrap_or_default();
            shared.revision += 1;
        }
        let mut shared = job.shared.lock().unwrap();
        match &mut controller {
            Controller::Inference(client) => {
                match client.poll() {
                    Ok(updated) => changed |= updated,
                    Err(error) => {
                        client.error = format!("{error:#}");
                        client.finished = true;
                    }
                }
                shared.view.info.busy = !client.ready && !client.finished;
                shared.view.info.status = if client.finished {
                    if client.error.is_empty() {
                        "Stopped"
                    } else {
                        "Failed"
                    }
                } else if client.ready {
                    "Ready"
                } else {
                    "Loading model…"
                }
                .into();
                shared.model_endpoint = if client.ready && !client.finished {
                    Some(client.endpoint.clone())
                } else {
                    None
                };
                shared.view.inference = Some(rode_runtime_core::inference::View {
                    profile: Some(client.endpoint.profile.clone()),
                    logs: client.logs.clone(),
                });
                shared.view.error = client.error.clone();
                shared.finished = client.finished;
            }
            Controller::Notebook(kernel) => {
                for event in kernel.poll() {
                    changed = true;
                    if let Err(error) = notebook_event(&mut shared, event) {
                        shared.view.error = format!("{error:#}");
                        // A retention limit rejects this candidate atomically. The
                        // computation and its variables remain useful; keep its kernel alive.
                    }
                }
                shared.view.info.busy = !shared.finished && kernel.busy();
                shared.view.info.status = kernel.status.clone();
                if changed {
                    shared.view.runs = kernel.executions().map(service::RunRef::from).collect();
                }
                shared.view.python = kernel.python.clone();
                shared.view.execution = kernel.execution.clone();
            }
            Controller::Debugger(client) => {
                // Keep unread events for a slow controlling view instead of
                // overflowing its replay window and disconnecting it. Retain
                // one bounded client batch; once it fills, pipe backpressure
                // reaches the coordinator and PTY without blocking host control.
                if client.terminal_events.is_empty() {
                    changed |= client.poll();
                }
                while terminal_event_room(&shared) {
                    let Some(event) = client.terminal_events.pop_front() else {
                        break;
                    };
                    terminal_event(&mut shared, event);
                    changed = true;
                }
                shared.view.info.busy = client.phase == debugger::protocol::Phase::Starting;
                client.status = client.status.chars().take(4096).collect();
                client.error = client.error.chars().take(8192).collect();
                shared.view.info.status = client.status.chars().take(512).collect();
                if !client.error.is_empty() {
                    shared.view.error = client.error.clone();
                }
                if changed {
                    shared.view.debugger = Some(client.view());
                }
                // A completed adapter may still have a final terminal batch
                // waiting for its reader. Publish it before retiring the worker.
                shared.finished = client.phase == debugger::protocol::Phase::Ended
                    && !client.is_stopping()
                    && client.terminal_events.is_empty();
            }
        }
        shared.view.info.alive = !shared.finished;
        if changed || shared.finished {
            shared.revision += 1;
        }
        let finished = shared.finished;
        drop(shared);
        if changed || finished {
            job.changed.notify_all();
        }
        if finished {
            break;
        }
        // Drain ready work without imposing a fixed delay on every bounded
        // batch. Small PTY reads can otherwise keep a detached program blocked
        // for seconds even though its retained screen has room. An idle worker
        // (including one waiting for a slow view) still sleeps between polls.
        if !changed {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    // Do not acknowledge removal before the supervisor has reaped owned children.
    match &mut controller {
        Controller::Inference(client) => {
            client.stop();
            while client.stopping() {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        Controller::Notebook(kernel) => {
            kernel.stop();
            while !kernel.is_finished() {
                kernel.poll();
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        Controller::Debugger(client) => {
            client.stop();
            while client.is_stopping() {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    let mut shared = job.shared.lock().unwrap();
    if let Controller::Debugger(client) = &controller {
        shared.view.debugger = Some(client.view());
    }
    shared.finished = true;
    shared.view.info.alive = false;
    shared.view.info.busy = false;
    if shared.view.info.kind == Kind::Inference {
        shared.view.info.status = if shared.view.error.is_empty() {
            "Stopped"
        } else {
            "Failed"
        }
        .into();
        shared.model_endpoint = None;
    }
    shared.view.runs.clear();
    shared.revision += 1;
    drop(shared);
    job.changed.notify_all();
}
fn apply(controller: &mut Controller, job: &Job, action: Action) -> Result<()> {
    match action {
        Action::Widget { comm_id, data } => {
            let Controller::Notebook(kernel) = controller else {
                bail!("This is not a notebook kernel")
            };
            kernel.widget(comm_id, data)
        }
        Action::Document { path } => {
            ensure!(
                matches!(controller, Controller::Notebook(_))
                    && path.len() <= 4096
                    && !path.contains('\0')
                    && Path::new(&path).is_absolute(),
                "Invalid notebook document path"
            );
            job.shared.lock().unwrap().view.info.document = path;
            Ok(())
        }
        Action::ClearOutputs { cell } => {
            ensure!(
                matches!(controller, Controller::Notebook(_)),
                "This is not a notebook kernel"
            );
            let mut shared = job.shared.lock().unwrap();
            let mut freed = 0;
            for (id, result) in &mut shared.cells {
                if cell.as_ref().is_none_or(|wanted| wanted == id) {
                    freed += result.output_bytes;
                    result.outputs.clear();
                    result.output_bytes = 0;
                    result.count = None;
                    result.revision += 1;
                    result.epoch = result.revision;
                }
            }
            shared.output_bytes = shared.output_bytes.saturating_sub(freed);
            Ok(())
        }
        Action::Replay { cell } => {
            ensure!(
                matches!(controller, Controller::Notebook(_)),
                "This is not a notebook kernel"
            );
            let mut shared = job.shared.lock().unwrap();
            if let Some(result) = shared.cells.get_mut(&cell) {
                // Invalidating the delivery baseline makes the existing cursor
                // send a reset with all retained records, without cloning them.
                result.revision += 1;
                result.epoch = result.revision;
            }
            Ok(())
        }
        Action::Persistence { persistent } => {
            let mut s = job.shared.lock().unwrap();
            s.view.info.persistent = persistent;
            s.revision += 1;
            Ok(())
        }
        Action::Stop => {
            job.stop.store(true, Ordering::Release);
            Ok(())
        }
        Action::Run {
            runs,
            output_budget,
        } => {
            let Controller::Notebook(kernel) = controller else {
                bail!("This is not a notebook kernel")
            };
            ensure!(
                serde_json::to_vec(&runs)?.len() <= 8 * 1024 * 1024,
                "Notebook queue exceeds 8 MiB encoded size"
            );
            kernel.run_with_output_budget(runs, output_budget)?;
            // A warning belongs to the previously submitted queue. Do not
            // replay it as a new failure after accepting another execution.
            let mut shared = job.shared.lock().unwrap();
            shared.view.error.clear();
            shared.view.output_budget = output_budget;
            Ok(())
        }
        Action::Retain { cells } => {
            let Controller::Notebook(kernel) = controller else {
                bail!("This is not a notebook kernel")
            };
            ensure!(cells.len() <= 1024, "Too many notebook cells");
            kernel.retain_queued(|run| {
                cells
                    .iter()
                    .any(|(id, source)| id == &run.cell && source == &run.code)
            });
            Ok(())
        }
        Action::Interrupt => {
            let Controller::Notebook(kernel) = controller else {
                bail!("This is not a notebook kernel")
            };
            kernel.interrupt()
        }
        Action::Debug { epoch, operation } => {
            let Controller::Debugger(client) = controller else {
                bail!("This is not a debugger")
            };
            if !matches!(
                operation.as_ref(),
                DebugAction::Configure { .. } | DebugAction::Terminal { .. }
            ) {
                ensure!(
                    epoch == client.inspection_epoch(),
                    "Debugger stop changed; review its current state before using an inspection handle"
                );
            }
            match *operation {
                DebugAction::Control { command } => client.control(&command),
                DebugAction::Thread { id } => client.select_thread(id),
                DebugAction::Frame { id } => client.select_frame(id),
                DebugAction::Variables { reference } => {
                    ensure!(
                        client.variables.contains_key(&reference) || client.variables.len() < 32,
                        "Persistent debugger variable budget reached; select the frame again before expanding more references"
                    );
                    client.load_variables(reference)
                }
                DebugAction::Evaluate { expression } => client.evaluate(&expression),
                DebugAction::Configure {
                    settings,
                    paths,
                    watches,
                } => {
                    settings.validate()?;
                    ensure!(
                        settings.config == client.settings.config,
                        "Changing debugger launch settings requires a new session"
                    );
                    ensure!(paths.len() <= 128, "Too many breakpoint sources");
                    client.settings = settings;
                    for path in paths {
                        client.sync_breakpoints(&path)?;
                    }
                    if watches {
                        client.refresh_watches()?;
                    }
                    Ok(())
                }
                DebugAction::Terminal { command } => {
                    ensure!(
                        matches!(
                            command,
                            debugger::Command::Input { .. }
                                | debugger::Command::Resize { .. }
                                | debugger::Command::EndTerminal { .. }
                        ),
                        "Only terminal controls are accepted"
                    );
                    client
                        .writer()
                        .context("Debugger coordinator ended")?
                        .send(&serde_json::to_value(command)?)
                }
            }
        }
    }
}
fn terminal_event_room(shared: &Shared) -> bool {
    !shared.view.info.attached
        || shared.events.len() < TERMINAL_EVENT_LIMIT
        || shared
            .events
            .front()
            .is_some_and(|(sequence, _)| *sequence <= shared.terminal_read_sequence)
}

fn terminal_event(shared: &mut Shared, event: debugger::Event) {
    use base64::{Engine, engine::general_purpose::STANDARD};
    match &event {
        debugger::Event::Terminal { id, title } => {
            if shared.terminals.len() < 4 {
                shared
                    .terminals
                    .insert(*id, (title.clone(), vt100::Parser::new(24, 80, 1000), true));
            }
        }
        debugger::Event::Data { id, data } => {
            if let Some((_, parser, _)) = shared.terminals.get_mut(id)
                && let Ok(bytes) = STANDARD.decode(data)
            {
                parser.process(&bytes);
            }
        }
        debugger::Event::TerminalExited { id } => {
            if let Some((_, _, alive)) = shared.terminals.get_mut(id) {
                *alive = false;
            }
        }
        _ => {}
    }
    shared.event_sequence += 1;
    shared.events.push_back((shared.event_sequence, event));
    while shared.events.len() > TERMINAL_EVENT_LIMIT {
        shared.events.pop_front();
    }
}
