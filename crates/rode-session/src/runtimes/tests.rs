//! Runtime transport and output retention regressions.
use super::attachment::{receive, send};
use super::notebook_output::update_displays as update_notebook_displays;
use super::*;
use serde_json::Value;
use serde_json::json;

#[test]
fn attached_runtime_backpressure_does_not_inherit_handshake_deadlines() {
    use std::os::fd::AsRawFd;

    for persistent in [false, true] {
        let store = Arc::new(Store::default());
        let id = new_id().unwrap();
        let policy = "fixture-policy";
        let (input, commands) = mpsc::sync_channel(64);
        let mut cells = display_cells();
        let mut cell = cells.remove("cell-0").unwrap();
        cell.outputs[0] =
            service::Output::new(json!({"text/plain": "payload".repeat(64 * 1024)}), None).unwrap();
        cell.output_bytes = cell.outputs[0].bytes;
        let expected = cell.outputs[0].value.clone();
        let job = Arc::new(Job {
            _helpers: vec![],
            _runtime_images: vec![],
            model_profile: None,
            dependents: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            shared: Mutex::new(Shared {
                model_endpoint: None,
                view: View {
                    inference: None,
                    output_budget: Default::default(),
                    output_retained_bytes: 0,
                    acknowledgement: String::new(),
                    acknowledgements: vec![],
                    info: Info {
                        sources: BTreeMap::new(),
                        id: id.clone(),
                        name: "Slow reader fixture".into(),
                        kind: service::Kind::Notebook,
                        root: "/fixture".into(),
                        policy: policy.into(),
                        mode: "NORMAL MODE".into(),
                        document: "/fixture/notebook.ipynb".into(),
                        target: None,
                        python: "python3".into(),
                        configuration: "python3".into(),
                        profile_scope: None,
                        alive: true,
                        busy: false,
                        status: "Idle".into(),
                        attached: false,
                        persistent,
                        created: 0,
                    },
                    runs: vec![],
                    language: Value::Null,
                    python: "python3".into(),
                    execution: "Project host".into(),
                    debugger: None,
                    error: String::new(),
                },
                output_bytes: cell.output_bytes,
                cells: BTreeMap::from([("cell-0".into(), cell)]),
                revision: 0,
                terminals: BTreeMap::new(),
                events: VecDeque::new(),
                event_sequence: 0,
                terminal_read_sequence: 0,
                ever_attached: false,
                finished: false,
            }),
            changed: Condvar::new(),
            input,
            stop: AtomicBool::new(false),
            discard: AtomicBool::new(false),
            completed: AtomicBool::new(false),
            created: Instant::now(),
        });
        store.jobs.lock().unwrap().insert(id.clone(), job);
        let (server, mut peer) = UnixStream::pair().unwrap();
        let buffer: libc::c_int = 4096;
        // SAFETY: server owns the descriptor and buffer is a live c_int of
        // the exact length required by SO_SNDBUF.
        assert_eq!(
            unsafe {
                libc::setsockopt(
                    server.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_SNDBUF,
                    (&buffer as *const libc::c_int).cast(),
                    std::mem::size_of_val(&buffer) as libc::socklen_t,
                )
            },
            0
        );
        let handshake = Some(Duration::from_millis(40));
        server.set_read_timeout(handshake).unwrap();
        server.set_write_timeout(handshake).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let (done, finished) = mpsc::channel();
        let attached = store.clone();
        let attaching_id = id.clone();
        let worker = std::thread::spawn(move || {
            done.send(attached.attach(server, &attaching_id, policy))
                .unwrap();
        });
        let Update::State(receiving) = receive::<Update>(&mut peer).unwrap() else {
            panic!("Expected attachment metadata before the cell")
        };
        assert!(
            receiving.info.busy,
            "Idle must wait until the complete output is delivered"
        );
        assert_eq!(receiving.info.status, "Receiving output…");
        // Read the next frame's header and one payload byte. The remaining
        // cell exceeds SO_SNDBUF, so the writer must wait for this reader.
        let mut header = [0; 5];
        peer.read_exact(&mut header).unwrap();
        assert_eq!(header[4], b'J');
        let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        assert!(
            (2..=FRAME_LIMIT).contains(&size),
            "Invalid output frame size: {size}"
        );
        let mut payload = vec![0; size - 1];
        peer.read_exact(&mut payload[..1]).unwrap();
        assert!(matches!(
            finished.recv_timeout(Duration::from_millis(250)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        assert!(store.list()[0].attached);
        peer.read_exact(&mut payload[1..]).unwrap();
        let mut incoming = rode_runtime_core::json_stream::Incoming::default();
        let mut complete = incoming
            .message::<Update>(serde_json::from_slice(&payload).unwrap())
            .unwrap();
        while complete.is_none() {
            complete = incoming
                .message(
                    super::super::framing::RUNTIME
                        .recv_json::<Value>(&mut peer)
                        .unwrap(),
                )
                .unwrap();
        }
        let Some(Update::Cell(delivered)) = complete else {
            panic!("Expected the complete retained output cell");
        };
        assert_eq!(delivered.outputs[0].value, expected);
        let Update::State(complete) = receive::<Update>(&mut peer).unwrap() else {
            panic!("Expected completion state after the cell")
        };
        assert!(!complete.info.busy);
        assert_eq!(complete.info.status, "Idle");

        // The command reader must also survive an idle period longer than
        // its handshake deadline, while retaining the same attachment.
        let token = new_id().unwrap();
        send(
            &mut peer,
            &Envelope {
                id: token.clone(),
                command: Action::Persistence { persistent },
            },
        )
        .unwrap();
        assert_eq!(
            commands.recv_timeout(Duration::from_secs(5)).unwrap().id,
            token
        );
        peer.shutdown(std::net::Shutdown::Both).unwrap();
        finished
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        worker.join().unwrap();
        assert!(!store.list()[0].attached);
    }
}

fn display_cells() -> BTreeMap<String, Cell> {
    (0..20)
        .map(|uid| {
            let id = format!("cell-{uid}");
            (
                id.clone(),
                Cell {
                    run: notebook::Run {
                        uid,
                        cell: id,
                        version: 0,
                        code: "display(value, display_id='shared')".into(),
                    },
                    outputs: vec![
                        service::Output::new(
                            json!({"output_type":"display_data", "data":{"text/plain":"seed"}}),
                            Some("shared".into()),
                        )
                        .unwrap(),
                    ],
                    output_bytes: notebook::outputs::retained_bytes(
                        &json!({"output_type":"display_data", "data":{"text/plain":"seed"}}),
                    )
                    .unwrap()
                        + "shared".len(),
                    epoch: 1,
                    count: Some(uid + 1),
                    done: Some("ok".into()),
                    revision: 9,
                },
            )
        })
        .collect()
}

#[test]
fn oversized_display_fan_out_preserves_every_previous_output_and_revision() {
    let mut cells = display_cells();
    let previous = serde_json::to_vec(&cells).unwrap();
    let output =
        json!({"output_type":"display_data", "data":{"image/png":"x".repeat(4*1024*1024)}});
    let mut used = cells.values().map(|cell| cell.output_bytes).sum();
    let error = update_notebook_displays(
        &mut cells,
        "shared",
        Arc::new(output),
        &mut used,
        64.try_into().unwrap(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("64 MiB"));
    assert_eq!(serde_json::to_vec(&cells).unwrap(), previous);
}

#[test]
fn permitted_display_updates_replace_matching_outputs_across_cells() {
    let mut cells = display_cells();
    cells.get_mut("cell-0").unwrap().outputs[0].display = Some("other".into());
    let output = json!({"output_type":"display_data", "data":{"text/plain":"updated"}});
    let mut used = cells.values().map(|cell| cell.output_bytes).sum();
    update_notebook_displays(
        &mut cells,
        "shared",
        Arc::new(output.clone()),
        &mut used,
        Default::default(),
    )
    .unwrap();
    assert_eq!(
        cells["cell-0"].outputs[0].value["data"]["text/plain"],
        "seed"
    );
    assert_eq!(cells["cell-0"].revision, 9);
    for cell in cells.values().filter(|c| c.run.cell != "cell-0") {
        assert_eq!(cell.outputs[0].value.as_ref(), &output);
        assert_eq!(cell.revision, 10);
        assert_eq!(cell.done.as_deref(), Some("ok"));
    }
    assert!(json_size(&cells).unwrap() <= notebook::outputs::MemoryBudget::default().bytes());
}
