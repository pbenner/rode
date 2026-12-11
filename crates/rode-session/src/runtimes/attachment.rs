//! Exclusive desktop attachment, output replay and bounded wire delivery.
use super::*;
use serde_json::Value;

impl Store {
    /// Serve a blocking bidirectional attachment under one exclusive controlling lease.
    /// A second controller is rejected; disconnect releases the lease and applies the
    /// record's persistence policy rather than transferring process ownership to the view.
    pub fn attach(&self, mut stream: UnixStream, id: &str, policy: &str) -> Result<()> {
        let job = self.find(id, policy)?;
        {
            let mut shared = job.shared.lock().unwrap();
            ensure!(
                !shared.view.info.attached,
                "This runtime already has a controlling RODE window; detach it there first"
            );
            shared.view.info.attached = true;
            shared.ever_attached = true;
            shared.revision += 1;
        }
        struct Lease(Arc<Job>, Arc<Mutex<HashMap<String, Arc<Job>>>>, String);
        impl Drop for Lease {
            fn drop(&mut self) {
                let mut s = self.0.shared.lock().unwrap();
                s.view.info.attached = false;
                s.revision += 1;
                let remove = self.0.completed.load(Ordering::Acquire) && !s.view.info.persistent;
                drop(s);
                if remove {
                    self.1.lock().unwrap().remove(&self.2);
                }
                self.0.changed.notify_all();
            }
        }
        let _lease = Lease(job.clone(), self.jobs.clone(), id.into());
        // Authentication deadlines bound startup, not an established view. A
        // slow reader must apply backpressure without expiring its lease and
        // stopping a nonpersistent controller. Peer shutdown releases blocked I/O.
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        let mut writer = stream.try_clone()?;
        let writing = job.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        std::thread::spawn(move || {
            let mut revision = u64::MAX;
            let mut cells = BTreeMap::new();
            let mut sequence = 0;
            let result = (|| -> Result<()> {
                loop {
                    let shared = writing.shared.lock().unwrap();
                    let mut shared = writing
                        .changed
                        .wait_timeout_while(shared, Duration::from_millis(200), |s| {
                            s.revision == revision && !stop.load(Ordering::Acquire)
                        })
                        .unwrap()
                        .0;
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    if revision == shared.revision {
                        continue;
                    }
                    let first = revision == u64::MAX;
                    revision = shared.revision;
                    let mut state = shared.view.clone();
                    state.output_retained_bytes = shared.output_bytes;
                    let updated: Vec<_> = shared
                        .cells
                        .iter()
                        .filter(|(key, cell)| {
                            cells.get(*key).and_then(service::outputs::Cursor::revision)
                                != Some(cell.revision)
                        })
                        .map(|(key, cell)| (key.clone(), cell.clone()))
                        .collect();
                    let mut events = vec![];
                    if first {
                        for (id, (title, parser, alive)) in &shared.terminals {
                            events.push(debugger::Event::Terminal {
                                id: *id,
                                title: title.clone(),
                            });
                            use base64::{Engine, engine::general_purpose::STANDARD};
                            events.push(debugger::Event::Data {
                                id: *id,
                                data: STANDARD.encode(parser.screen().contents_formatted()),
                            });
                            if !alive {
                                events.push(debugger::Event::TerminalExited { id: *id });
                            }
                        }
                    } else {
                        ensure!(
                            shared
                                .events
                                .front()
                                .is_none_or(|(n, _)| *n <= sequence + 1),
                            "Debug terminal replay overflow; reattach to recover its current screen"
                        );
                        events.extend(
                            shared
                                .events
                                .iter()
                                .filter(|(n, _)| *n > sequence)
                                .map(|(_, e)| e.clone()),
                        );
                    }
                    sequence = shared.event_sequence;
                    shared.terminal_read_sequence = sequence;
                    drop(shared);
                    let delivering = state.info.kind == Kind::Notebook
                        && state.info.alive
                        && !state.info.busy
                        && !updated.is_empty();
                    let completion = delivering.then(|| state.clone());
                    if delivering {
                        // An idle snapshot is only complete after its outputs reach
                        // the reader. Keep the initial state frame for attachment metadata,
                        // but do not enable Run/Save completion checks ahead of a large cell.
                        state.info.busy = true;
                        state.info.status = "Receiving output…".into();
                    }
                    send(&mut writer, &Update::State(Box::new(state)))?;
                    for (key, cell) in updated {
                        if let Some(update) = cells
                            .entry(key)
                            .or_insert_with(service::outputs::Cursor::default)
                            .update(&cell)
                        {
                            send(&mut writer, &update)?;
                        }
                    }
                    if let Some(completion) = completion {
                        send(&mut writer, &Update::State(Box::new(completion)))?;
                    }
                    for event in events {
                        send(&mut writer, &Update::Terminal(event))?;
                    }
                }
                Ok(())
            })();
            if let Err(error) = result {
                let _ = send(&mut writer, &Update::Error(error.to_string()));
            }
            let _ = writer.shutdown(std::net::Shutdown::Both);
        });
        while let Ok(action) = receive::<Envelope>(&mut stream) {
            if !valid_id(&action.id) {
                let _ = send(
                    &mut stream,
                    &Update::Error("Invalid runtime command ID".into()),
                );
                break;
            }
            if job.input.try_send(action).is_err() {
                let _ = send(
                    &mut stream,
                    &Update::Error(
                        "Runtime command queue is full; reattach before retrying".into(),
                    ),
                );
                break;
            }
        }
        stopped.store(true, Ordering::Release);
        job.changed.notify_all();
        let _ = stream.shutdown(std::net::Shutdown::Both);
        Ok(())
    }
}
/// Encode the runtime envelope with its larger limit through the shared codec.
pub(super) fn send<T: serde::Serialize>(stream: &mut UnixStream, value: &T) -> Result<()> {
    rode_runtime_core::json_stream::send(value, |packet| {
        crate::framing::RUNTIME.send_json(stream, packet)
    })
}
/// Decode one runtime update without allowing the control connection's smaller limit to leak in.
pub(super) fn receive<T: serde::de::DeserializeOwned>(stream: &mut UnixStream) -> Result<T> {
    let mut incoming = rode_runtime_core::json_stream::Incoming::default();
    loop {
        if let Some(value) =
            incoming.message(crate::framing::RUNTIME.recv_json::<Value>(stream)?)?
        {
            return Ok(value);
        }
    }
}

/// Bridge bounded stdio messages through the current service's authenticated
/// local socket; require the original policy.
pub(crate) fn bridge(id: &str, policy: &str) -> Result<()> {
    let mut stream = connect_control(&directory()?)?;
    send_json(
        &mut stream,
        &Request::AttachRuntime {
            id: id.into(),
            policy: policy.into(),
        },
    )?;
    // This is now a long-lived duplex stream; bounded queues and peer shutdown
    // govern flow and cancellation after the authenticated handshake.
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    crate::attachment::forward_commands::<Envelope>(
        stream.try_clone()?,
        FRAME_LIMIT - 1,
        false,
        send,
    );
    let mut output = std::io::BufWriter::new(rode_host_core::connection::Output::stdout()?);
    loop {
        // The service already packetizes updates. Forward each bounded packet
        // unchanged rather than rebuilding a large payload on the SSH relay.
        let value = crate::framing::RUNTIME.recv_json::<Value>(&mut stream)?;
        if value["kind"] == "error" {
            bail!(
                "{}",
                value["data"]
                    .as_str()
                    .unwrap_or("Runtime attachment failed")
            );
        }
        serde_json::to_writer(&mut output, &value)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
}
