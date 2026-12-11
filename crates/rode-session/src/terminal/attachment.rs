//! Shared PTY views, bounded replay and attachment release.
use super::*;

impl Server {
    pub(crate) fn attach_terminal(
        &self,
        mut stream: UnixStream,
        id: &str,
        policy: &str,
    ) -> Result<()> {
        let session = self.find(id, policy)?;
        let viewer = self.next_viewer.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::sync_channel(128);
        {
            let mut state = session.state.lock().unwrap();
            ensure!(
                !session.stopped.load(Ordering::Acquire) || !state.info.alive,
                "Terminal session is closing"
            );
            ensure!(
                state.viewers.len() < MAX_CLIENTS,
                "At most 8 clients can share a terminal"
            );
            send_json(&mut stream, &Response::Session(state.info.clone()))?;
            frame(&mut stream, b'P', &[u8::from(state.info.persistent)])?;
            let (rows, cols) = state.parser.screen().size();
            let mut size = rows.to_be_bytes().to_vec();
            size.extend(cols.to_be_bytes());
            frame(&mut stream, b'S', &size)?;
            let replay = snapshot(&mut state);
            for bytes in replay.chunks(8192) {
                frame(&mut stream, b'O', bytes)?;
            }
            if !state.info.alive {
                frame(&mut stream, b'X', b"\r\n[terminal session ended]\r\n")?;
                return Ok(());
            }
            let (rows, cols) = state.parser.screen().size();
            state.viewers.insert(
                viewer,
                Viewer {
                    send: tx,
                    rows,
                    cols,
                    close: stream.try_clone()?,
                },
            );
        }
        let mut writer = stream.try_clone()?;
        std::thread::spawn(move || {
            while let Ok((kind, bytes)) = rx.recv() {
                if frame(&mut writer, kind, &bytes).is_err() {
                    break;
                }
            }
            let _ = writer.shutdown(std::net::Shutdown::Both);
        });
        stream.set_read_timeout(None)?;
        while let Ok((kind, bytes)) = read_frame(&mut stream) {
            match kind {
                b'I' => {
                    let input = session.input.lock().unwrap();
                    if let Some(input) = input.as_ref()
                        && input.try_send(bytes).is_err()
                    {
                        break;
                    }
                }
                b'R' if bytes.len() == 4 => {
                    let rows = u16::from_be_bytes([bytes[0], bytes[1]]).clamp(2, 200);
                    let cols = u16::from_be_bytes([bytes[2], bytes[3]]).clamp(10, 400);
                    if let Some(v) = session.state.lock().unwrap().viewers.get_mut(&viewer) {
                        v.rows = rows;
                        v.cols = cols;
                    }
                    session.resize();
                }
                b'D' => break,
                _ => break,
            }
        }
        session.state.lock().unwrap().viewers.remove(&viewer);
        session.resize();
        self.end_unattached(id, false);
        Ok(())
    }
}
