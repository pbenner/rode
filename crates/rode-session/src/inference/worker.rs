//! Compute-side model supervision and forwarding to its fixed loopback endpoint.
mod colibri;
mod gateway;
mod launch;
mod ollama;
use anyhow::{Context, Result, ensure};
use rode_runtime_core::inference::{self, Command as Input, Event};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

type Output = Arc<Mutex<std::io::Stdout>>;
fn emit(output: &Output, event: Event) -> Result<()> {
    let mut out = output.lock().unwrap();
    serde_json::to_writer(&mut *out, &event)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}
fn packet(input: &mut impl std::io::BufRead) -> Result<Input> {
    // Every command is small and physically bounded, including escaped byte arrays.
    let mut bytes = vec![];
    input.take(128 * 1024).read_until(b'\n', &mut bytes)?;
    ensure!(
        bytes.last() == Some(&b'\n'),
        "Incomplete or oversized model packet"
    );
    Ok(serde_json::from_slice(&bytes)?)
}
/// Stop the child without releasing a live PID before signalling. The worker and
/// its descendants also remain in the transport/Slurm task's supervised group.
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
fn get(port: u16, path: &str, key: &str) -> Result<Vec<u8>> {
    let mut socket =
        TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(200))?;
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    socket.set_write_timeout(Some(Duration::from_millis(500)))?;
    write!(
        socket,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {key}\r\nConnection: close\r\n\r\n"
    )?;
    let mut bytes = vec![];
    socket.take(64 * 1024).read_to_end(&mut bytes)?;
    let text = std::str::from_utf8(&bytes)?;
    ensure!(
        text.starts_with("HTTP/1.1 200 ") || text.starts_with("HTTP/1.0 200 "),
        "Model health check failed"
    );
    Ok(text
        .split_once("\r\n\r\n")
        .context("Invalid model HTTP response")?
        .1
        .as_bytes()
        .to_vec())
}

/// Keep only a small undecided tail so a capability split between reads cannot
/// leak into replayable logs. UTF-8 boundaries are retained across pipe reads too.
fn diagnostics(
    input: &mut impl Read,
    key: &str,
    mut emit: impl FnMut(String) -> Result<()>,
) -> Result<()> {
    let mut pending = vec![];
    let mut chunk = [0; 4096];
    loop {
        let n = input.read(&mut chunk)?;
        pending.extend_from_slice(&chunk[..n]);
        while let Some(at) = pending.windows(key.len()).position(|v| v == key.as_bytes()) {
            pending.splice(at..at + key.len(), b"[redacted]".iter().copied());
        }
        let mut cut = pending.len();
        if n != 0 {
            // Retain only a suffix that can become the capability on the next
            // read. Short ordinary diagnostics must appear immediately.
            let tail = (1..key.len().min(pending.len() + 1))
                .rev()
                .find(|&len| pending.ends_with(&key.as_bytes()[..len]))
                .unwrap_or(0);
            cut -= tail;
            if let Err(error) = std::str::from_utf8(&pending[..cut])
                && error.error_len().is_none()
            {
                cut = error.valid_up_to();
            }
        }
        if cut > 0 {
            emit(String::from_utf8_lossy(&pending[..cut]).into_owned())?;
            pending.drain(..cut);
        }
        if n == 0 {
            return Ok(());
        }
    }
}

/// Runs inside the captured compute policy. EOF, explicit stop and task exit all
/// close active streams and the server; model stdout never becomes relay data.
pub(super) fn run() -> Result<()> {
    let output = Arc::new(Mutex::new(std::io::stdout()));
    let result = serve(output.clone());
    if let Err(error) = &result {
        let _ = emit(
            &output,
            Event::Error {
                message: format!("{error:#}"),
            },
        );
    }
    result
}
fn serve(output: Output) -> Result<()> {
    let mut input = BufReader::new(std::io::stdin());
    let Input::Start { profile, key } = packet(&mut input)? else {
        anyhow::bail!("Missing model launch profile")
    };
    let profile = *profile;
    profile.validate()?;
    ensure!(
        key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid model capability"
    );
    let reservation = TcpListener::bind(("127.0.0.1", 0))?;
    let port = reservation.local_addr()?.port();
    drop(reservation);
    emit(
        &output,
        Event::Log {
            text: "Loading model…".into(),
        },
    )?;
    let mut child = launch::spawn(&profile, &key, port)?;
    let (logged, logs_done) = mpsc::channel();
    let mut pending_logs = 0;
    for mut pipe in [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let output = output.clone();
        let key = key.clone();
        let logged = logged.clone();
        let require_gpu = profile.backend == inference::Backend::Colibri && profile.gpu;
        pending_logs += 1;
        std::thread::spawn(move || {
            // Inspect each pipe independently so concurrent stdout cannot split
            // a GPU failure emitted on stderr. Publish diagnostics before error.
            let mut gpu = colibri::GpuCheck::default();
            let result = diagnostics(&mut pipe, &key, |text| {
                let result = if require_gpu {
                    gpu.observe(text.as_bytes())
                } else {
                    Ok(())
                };
                emit(&output, Event::Log { text })?;
                result
            });
            let _ = logged.send(result);
        });
    }
    drop(logged);
    let mut server = Server(child);
    let mut preparation = (profile.backend == inference::Backend::Ollama)
        .then(|| ollama::start(profile.clone(), port, key.clone()));
    let mut gateway = None;
    let mut relay_port = port;
    let (send, incoming) = mpsc::sync_channel(32);
    std::thread::spawn(move || {
        while let Ok(value) = packet(&mut input) {
            if send.send(value).is_err() {
                break;
            }
        }
    });
    let mut ready = false;
    let mut checked = Instant::now() - Duration::from_secs(1);
    let mut sockets: HashMap<u64, TcpStream> = HashMap::new();
    let result = (|| -> Result<()> {
        loop {
            while let Ok(result) = logs_done.try_recv() {
                pending_logs -= 1;
                result?;
            }
            if let Some(status) = server.0.try_wait()? {
                // Preserve startup errors before reporting terminal failure. A
                // descendant holding a pipe cannot prevent bounded cleanup.
                let until = Instant::now() + Duration::from_millis(500);
                for _ in 0..pending_logs {
                    match logs_done.recv_timeout(until.saturating_duration_since(Instant::now())) {
                        Ok(result) => result?,
                        Err(_) => break,
                    }
                }
                if !ready {
                    anyhow::bail!(
                        "{} failed before becoming ready ({status}). Check the model server log and the {} installation, model files and GPU drivers on the execution host.",
                        profile.backend.label(),
                        profile.backend.label()
                    );
                }
                anyhow::bail!(
                    "{} stopped unexpectedly ({status}). Check the model server log.",
                    profile.backend.label()
                );
            }
            if let Some(pending) = &preparation {
                match pending.try_recv() {
                    Ok(result) => {
                        let prepared = result?;
                        relay_port = prepared.port;
                        gateway = Some(prepared);
                        preparation = None;
                        ready = true;
                        emit(&output, Event::Ready)?;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        anyhow::bail!("Ollama preparation ended unexpectedly")
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            if !ready && preparation.is_none() && checked.elapsed() >= Duration::from_millis(200) {
                checked = Instant::now();
                if get(port, "/health", &key).ok().is_some_and(|body| {
                    profile.backend == inference::Backend::Vllm
                        || serde_json::from_slice::<serde_json::Value>(&body)
                            .ok()
                            .is_some_and(|v| v["status"] == "ok")
                }) && get(port, "/v1/models", &key)
                    .ok()
                    .and_then(|body| serde_json::from_slice::<serde_json::Value>(&body).ok())
                    .is_some_and(|v| {
                        v["data"]
                            .as_array()
                            .is_some_and(|rows| rows.iter().any(|r| r["id"] == profile.model_id))
                    })
                {
                    if profile.backend == inference::Backend::Colibri
                        && profile.colibri_thinking != inference::Thinking::Default
                    {
                        let prepared = gateway::start(port, profile.clone(), key.clone())?;
                        relay_port = prepared.port;
                        gateway = Some(prepared);
                    }
                    emit(&output, Event::Ready)?;
                    ready = true;
                }
            }
            let command = match incoming.recv_timeout(Duration::from_millis(20)) {
                Ok(value) => value,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            };
            match command {
                Input::Start { .. } => anyhow::bail!("Model worker is already initialized"),
                Input::Open { id } => {
                    if !ready
                        || sockets.len() >= inference::CONNECTIONS
                        || sockets.contains_key(&id)
                    {
                        emit(&output, Event::Close { id })?;
                        continue;
                    }
                    match TcpStream::connect(("127.0.0.1", relay_port)) {
                        Ok(socket) => {
                            socket.set_write_timeout(Some(Duration::from_secs(5)))?;
                            let mut reader = socket.try_clone()?;
                            let output = output.clone();
                            std::thread::spawn(move || {
                                let mut bytes = [0; inference::CHUNK];
                                while let Ok(n) = reader.read(&mut bytes) {
                                    if n == 0 {
                                        break;
                                    }
                                    if emit(
                                        &output,
                                        Event::Data {
                                            id,
                                            bytes: bytes[..n].to_vec(),
                                        },
                                    )
                                    .is_err()
                                    {
                                        break;
                                    }
                                }
                                let _ = emit(&output, Event::Close { id });
                            });
                            sockets.insert(id, socket);
                        }
                        Err(_) => emit(&output, Event::Close { id })?,
                    }
                }
                Input::Data { id, bytes } => {
                    ensure!(
                        bytes.len() <= inference::CHUNK,
                        "Model data packet is too large"
                    );
                    if let Some(socket) = sockets.get_mut(&id)
                        && socket.write_all(&bytes).is_err()
                    {
                        let _ = socket.shutdown(Shutdown::Both);
                        sockets.remove(&id);
                        emit(&output, Event::Close { id })?;
                    }
                }
                Input::Close { id } => {
                    if let Some(socket) = sockets.remove(&id) {
                        let _ = socket.shutdown(Shutdown::Both);
                    }
                }
            }
        }
    })();
    for socket in sockets.into_values() {
        let _ = socket.shutdown(Shutdown::Both);
    }
    drop(gateway);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostic_capabilities_and_unicode_survive_every_pipe_split() {
        let key = "0123456789abcdef".repeat(4);
        let source = format!("日本語 {key} {key} café");
        for size in 1..=source.len() {
            struct Split<'a>(&'a [u8], usize);
            impl Read for Split<'_> {
                fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                    let n = self.0.len().min(self.1).min(out.len());
                    out[..n].copy_from_slice(&self.0[..n]);
                    self.0 = &self.0[n..];
                    Ok(n)
                }
            }
            let mut text = String::new();
            diagnostics(&mut Split(source.as_bytes(), size), &key, |part| {
                text.push_str(&part);
                Ok(())
            })
            .unwrap();
            assert_eq!(
                text, "日本語 [redacted] [redacted] café",
                "read size {size}"
            );
        }
    }
}
