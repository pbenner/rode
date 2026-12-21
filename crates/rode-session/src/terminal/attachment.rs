//! Shared PTY views, bounded replay and attachment release.
use super::*;

struct Replay {
    info: Info,
    size: [u8; 4],
    bytes: Vec<u8>,
}

#[cfg(test)]
mod tests;

impl Server {
    pub(crate) fn attach_terminal(
        &self,
        mut stream: UnixStream,
        id: &str,
        policy: &str,
    ) -> Result<()> {
        let session = self.find(id, policy)?;
        let viewer = self.next_viewer.fetch_add(1, Ordering::Relaxed);
        let writer = stream.try_clone()?;
        let replay = session.add_viewer(viewer, &stream)?;
        let writing = session.clone();
        std::thread::spawn(move || {
            let _ = writing.write_viewer(writer, viewer, replay);
            // Release capacity even if the command reader is waiting to
            // resize, and wake both blocked producers and this view's reader.
            writing.remove_viewer(viewer);
        });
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
        session.remove_viewer(viewer);
        session.resize();
        self.end_unattached(id, false);
        Ok(())
    }
}

impl Session {
    /// Capture replay and register live delivery atomically. Socket writes run
    /// after releasing the state lock, so replay cannot stall service control.
    fn add_viewer(&self, viewer: u64, stream: &UnixStream) -> Result<Replay> {
        // Authentication deadlines must not terminate an established terminal
        // when a slow desktop or SSH channel applies output backpressure.
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        let mut state = self.state.lock().unwrap();
        ensure!(
            !self.stopped.load(Ordering::Acquire) || !state.info.alive,
            "Terminal session is closing"
        );
        ensure!(
            state.viewers.len() < MAX_CLIENTS,
            "At most 8 clients can share a terminal"
        );
        let info = state.info.clone();
        state.startup_deadline = None;
        let bytes = snapshot(&mut state);
        let (rows, cols) = state.parser.screen().size();
        let mut size = [0; 4];
        size[..2].copy_from_slice(&rows.to_be_bytes());
        size[2..].copy_from_slice(&cols.to_be_bytes());
        state.viewers.insert(
            viewer,
            Viewer {
                pending: VecDeque::new(),
                pending_bytes: 0,
                reported_persistence: info.persistent,
                rows,
                cols,
                close: stream.try_clone()?,
            },
        );
        Ok(Replay { info, size, bytes })
    }

    fn write_viewer(&self, mut stream: UnixStream, viewer: u64, replay: Replay) -> Result<()> {
        send_json(&mut stream, &Response::Session(replay.info.clone()))?;
        frame(&mut stream, b'P', &[u8::from(replay.info.persistent)])?;
        // The size belongs to the replay snapshot, not to a later resize.
        frame(&mut stream, b'S', &replay.size)?;
        for bytes in replay.bytes.chunks(8192) {
            frame(&mut stream, b'O', bytes)?;
        }
        if !replay.info.alive {
            frame(&mut stream, b'X', b"\r\n[terminal session ended]\r\n")?;
            return Ok(());
        }
        while let Some(output) = self.next_output(viewer) {
            if output.kind == b'O' {
                for bytes in output.bytes.chunks(8192) {
                    frame(&mut stream, output.kind, bytes)?;
                }
            } else {
                frame(&mut stream, output.kind, &output.bytes)?;
            }
            if output.kind == b'X' {
                break;
            }
        }
        Ok(())
    }
}
