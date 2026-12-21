//! Slow terminal readers retain ordered output without expiring their attachment.
use super::*;

#[derive(Debug)]
struct Killer;
impl portable_pty::ChildKiller for Killer {
    fn kill(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
        Box::new(Self)
    }
}

fn socket_pair() -> (UnixStream, UnixStream) {
    let (stream, peer) = UnixStream::pair().unwrap();
    let buffer: libc::c_int = 4096;
    // A small socket makes backpressure deterministic without depending on
    // GUI throughput, machine load, scheduler delays or megabytes of pipes.
    assert_eq!(
        unsafe {
            libc::setsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                (&buffer as *const libc::c_int).cast(),
                std::mem::size_of_val(&buffer) as libc::socklen_t,
            )
        },
        0
    );
    let deadline = Some(Duration::from_millis(40));
    stream.set_read_timeout(deadline).unwrap();
    stream.set_write_timeout(deadline).unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    (stream, peer)
}

struct Fixture {
    session: Arc<Session>,
    _control: UnixStream,
}
impl Fixture {
    fn new(persistent: bool) -> Self {
        let (stop, control) = UnixStream::pair().unwrap();
        Self {
            session: Arc::new(Session {
                _helpers: vec![],
                _runtime_images: vec![],
                state: Mutex::new(State {
                    info: Info {
                        id: new_id().unwrap(),
                        name: "Slow terminal fixture".into(),
                        root: "/fixture".into(),
                        policy: "fixture-policy".into(),
                        mode: "NORMAL MODE".into(),
                        alive: true,
                        clients: 0,
                        created: 0,
                        exit_code: None,
                        persistent,
                        allocation: None,
                        execution_target: None,
                    },
                    parser: vt100::Parser::new(24, 100, 1000),
                    viewers: HashMap::new(),
                    startup_deadline: Some(Instant::now() + Duration::from_secs(30)),
                    output_stopped: false,
                }),
                output_changed: Condvar::new(),
                master: Mutex::new(None),
                input: Mutex::new(None),
                stopped: Arc::new(AtomicBool::new(false)),
                killer: Mutex::new(Box::new(Killer)),
                pid: Mutex::new(None),
                stop: Mutex::new(stop),
            }),
            _control: control,
        }
    }

    fn attach(&self, id: u64) -> (UnixStream, std::thread::JoinHandle<Result<()>>) {
        let (stream, mut peer) = socket_pair();
        let replay = self.session.add_viewer(id, &stream).unwrap();
        assert_eq!(stream.read_timeout().unwrap(), None);
        assert_eq!(stream.write_timeout().unwrap(), None);
        let session = self.session.clone();
        let writing = std::thread::spawn(move || {
            let result = session.write_viewer(stream, id, replay);
            session.remove_viewer(id);
            result
        });
        let Response::Session(info) = recv_json(&mut peer).unwrap() else {
            panic!("Expected terminal metadata");
        };
        assert_eq!(info.persistent, self.session.info().persistent);
        assert_eq!(read_frame(&mut peer).unwrap().0, b'P');
        assert_eq!(read_frame(&mut peer).unwrap().0, b'S');
        assert_eq!(read_frame(&mut peer).unwrap().0, b'O');
        (peer, writing)
    }

    fn wait_full(&self) {
        let state = self.session.state.lock().unwrap();
        let (state, _) = self
            .session
            .output_changed
            .wait_timeout_while(state, Duration::from_secs(5), |state| {
                !state
                    .viewers
                    .values()
                    .any(|view| view.pending.len() == MAX_PENDING_FRAMES)
            })
            .unwrap();
        assert!(
            state
                .viewers
                .values()
                .any(|view| view.pending.len() == MAX_PENDING_FRAMES),
            "Expected a bounded queue waiting for its reader"
        );
        assert!(state.viewers.values().all(|view| {
            view.pending.len() <= MAX_PENDING_FRAMES && view.pending_bytes <= MAX_PENDING_BYTES
        }));
    }
}

fn payload() -> Vec<u8> {
    (0..MAX_PENDING_FRAMES * 3)
        .flat_map(|index| {
            let mut chunk = format!("./.tmp/pytest-of-user/test-{index}/application/.git/objects/")
                .into_bytes();
            chunk.resize(8190, b'x');
            chunk.extend_from_slice(b"\r\n");
            chunk
        })
        .collect()
}

fn produce(session: Arc<Session>, bytes: Vec<u8>) -> mpsc::Receiver<()> {
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        for chunk in bytes.chunks(8192) {
            let mut state = session.output_state();
            if state.output_stopped {
                break;
            }
            state.parser.process(chunk);
            session.broadcast(&mut state, b'O', chunk);
        }
        let mut state = session.state.lock().unwrap();
        state.info.alive = false;
        session.broadcast(&mut state, b'X', b"finished");
        done.send(()).unwrap();
    });
    finished
}

#[test]
fn slow_shared_terminal_views_keep_every_byte_and_the_final_exit_in_order() {
    for persistent in [false, true] {
        let fixture = Fixture::new(persistent);
        let (mut first, first_writer) = fixture.attach(1);
        let (mut second, second_writer) = fixture.attach(2);
        let bytes = payload();
        let finished = produce(fixture.session.clone(), bytes.clone());
        fixture.wait_full();
        assert_eq!(fixture.session.info().clients, 2);
        assert!(matches!(
            finished.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));

        let second_reader = std::thread::spawn(move || collect(&mut second));
        assert_eq!(collect(&mut first), bytes);
        assert_eq!(second_reader.join().unwrap(), bytes);
        finished.recv_timeout(Duration::from_secs(5)).unwrap();
        first_writer.join().unwrap().unwrap();
        second_writer.join().unwrap().unwrap();
        assert_eq!(fixture.session.info().clients, 0);
    }
}

fn collect(peer: &mut UnixStream) -> Vec<u8> {
    let mut bytes = vec![];
    loop {
        let (kind, chunk) = read_frame(peer).unwrap();
        if kind == b'X' {
            assert_eq!(chunk, b"finished");
            return bytes;
        }
        assert_eq!(kind, b'O');
        bytes.extend(chunk);
    }
}

#[test]
fn persistence_updates_remain_responsive_while_terminal_output_is_backpressured() {
    let fixture = Fixture::new(false);
    let (mut peer, writer) = fixture.attach(1);
    let bytes = payload();
    let finished = produce(fixture.session.clone(), bytes.clone());
    fixture.wait_full();
    let (saved, updated) = mpsc::channel();
    let session = fixture.session.clone();
    std::thread::spawn(move || {
        for persistent in [true, false, true] {
            session.set_persistence(persistent).unwrap();
            assert_eq!(session.info().persistent, persistent);
        }
        saved.send(()).unwrap();
    });
    updated.recv_timeout(Duration::from_secs(5)).unwrap();
    fixture.wait_full();

    let mut received = vec![];
    let mut persistent = false;
    loop {
        let (kind, chunk) = read_frame(&mut peer).unwrap();
        match kind {
            b'P' => persistent = chunk == [1],
            b'O' => received.extend(chunk),
            b'X' => break,
            _ => panic!("Unexpected terminal frame: {kind}"),
        }
    }
    assert!(
        persistent,
        "The writer did not report the latest Persist flag"
    );
    assert_eq!(received, bytes);
    finished.recv_timeout(Duration::from_secs(5)).unwrap();
    writer.join().unwrap().unwrap();
}

#[test]
fn replay_keeps_service_state_accessible_and_uses_its_captured_size() {
    let fixture = Fixture::new(true);
    {
        let mut state = fixture.session.state.lock().unwrap();
        for _ in 0..1000 {
            state.parser.process(&[b'x'; 100]);
            state.parser.process(b"\r\n");
        }
    }
    let (stream, mut peer) = socket_pair();
    let replay = fixture.session.add_viewer(1, &stream).unwrap();
    let expected_size = replay.size;
    assert!(replay.bytes.len() > 8192);
    // A resize arriving before the writer starts must follow the original
    // replay rather than changing the size announced for that snapshot.
    {
        let mut state = fixture.session.state.lock().unwrap();
        let view = state.viewers.get_mut(&1).unwrap();
        view.rows = 30;
        view.cols = 80;
    }
    let session = fixture.session.clone();
    let writer = std::thread::spawn(move || {
        let result = session.write_viewer(stream, 1, replay);
        session.remove_viewer(1);
        result
    });
    recv_json::<_, Response>(&mut peer).unwrap();
    read_frame(&mut peer).unwrap();
    assert_eq!(
        read_frame(&mut peer).unwrap(),
        (b'S', expected_size.to_vec())
    );
    let (checked, state_accessible) = mpsc::channel();
    let session = fixture.session.clone();
    std::thread::spawn(move || checked.send(session.info().clients).unwrap());
    assert_eq!(
        state_accessible
            .recv_timeout(Duration::from_secs(5))
            .unwrap(),
        1
    );
    peer.shutdown(std::net::Shutdown::Both).unwrap();
    // The real attachment's command reader unregisters an idle disconnected
    // view even when the writer has already sent the whole replay.
    fixture.session.remove_viewer(1);
    let _ = writer.join().unwrap();
}

#[test]
fn disconnect_and_explicit_stop_release_a_backpressured_terminal_producer() {
    for stop in [false, true] {
        let fixture = Fixture::new(true);
        let (peer, writer) = fixture.attach(1);
        let finished = produce(fixture.session.clone(), payload());
        fixture.wait_full();
        if stop {
            // End must also cancel a tail drain after the supervisor has
            // already observed child exit and relinquished signal ownership.
            fixture.session.stopped.store(true, Ordering::Release);
            let mut state = fixture.session.state.lock().unwrap();
            fixture.session.request_stop(&mut state);
        } else {
            peer.shutdown(std::net::Shutdown::Both).unwrap();
        }
        finished.recv_timeout(Duration::from_secs(5)).unwrap();
        peer.shutdown(std::net::Shutdown::Both).unwrap();
        let _ = writer.join().unwrap();
        assert_eq!(fixture.session.info().clients, 0);
    }
}
