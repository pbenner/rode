//! Private NUL-framed CDP pipe. Browser I/O, image decoding and project-host
//! reads happen on this worker; the GUI retains only the latest budgeted frame.
use super::*;
use base64::Engine as _;
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    process::{Command, Stdio},
};
const MAX_MESSAGE: usize = 96 * 1024 * 1024;
struct Browser {
    pipe: UnixStream,
    events: mpsc::Receiver<Result<Value, String>>,
    next: u64,
    session: Option<String>,
    site: Site,
    read: ReadAsset,
    network: bool,
    budget: Arc<crate::images::Budget>,
    state: Arc<Mutex<State>>,
    ctx: egui::Context,
    active: Arc<AtomicBool>,
    pointer: Option<egui::Pos2>,
    cursor_request: Option<(u64, egui::Pos2)>,
    cursor_dirty: bool,
}
impl Browser {
    fn send(&mut self, method: &str, params: Value) -> Result<u64> {
        self.next += 1;
        let mut value = json!({"id":self.next,"method":method,"params":params});
        if let Some(session) = &self.session {
            value["sessionId"] = json!(session);
        }
        let mut bytes = serde_json::to_vec(&value)?;
        ensure!(
            bytes.len() <= MAX_MESSAGE,
            "HTML browser request is too large"
        );
        bytes.push(0);
        self.pipe.write_all(&bytes)?;
        Ok(self.next)
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.send(method, params)?;
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            ensure!(!wait.is_zero(), "HTML browser did not acknowledge {method}");
            let value = self
                .events
                .recv_timeout(wait)
                .with_context(|| format!("HTML browser disconnected or timed out during {method}"))?
                .map_err(anyhow::Error::msg)?;
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(error) = value.get("error") {
                    bail!("HTML browser rejected {method}: {error}");
                }
                return Ok(value.get("result").cloned().unwrap_or(Value::Null));
            }
            self.event(value)?;
        }
    }
    fn event(&mut self, event: Value) -> Result<()> {
        if let Some((id, point)) = self.cursor_request
            && event["id"].as_u64() == Some(id)
        {
            self.cursor_request = None;
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.hover == Some(point) && self.active.load(Ordering::Acquire) {
                let cursor = super::cursor::icon(
                    event["result"]["result"]["value"]
                        .as_str()
                        .unwrap_or("default"),
                );
                if state.cursor != cursor {
                    state.cursor = cursor;
                    drop(state);
                    self.ctx.request_repaint();
                }
            }
            return Ok(());
        }
        let params = &event["params"];
        match event["method"].as_str().unwrap_or_default() {
            "Fetch.requestPaused" => {
                let request = params["requestId"]
                    .as_str()
                    .context("HTML browser omitted a request identity")?;
                let raw = params["request"]["url"].as_str().unwrap_or_default();
                let main = params["resourceType"] == "Document";
                if raw.starts_with(&format!("{}/", self.site.origin)) {
                    let result = if params["request"]["method"] == "GET"
                        || params["request"]["method"] == "HEAD"
                    {
                        self.site.resource(raw, &self.read)
                    } else {
                        Err(anyhow::anyhow!("HTML preview resources are read-only"))
                    };
                    let result = result.and_then(|body| {
                        ensure!(
                            body.len() <= 64 * 1024 * 1024,
                            "HTML resource exceeds 64 MiB"
                        );
                        Ok(body)
                    });
                    let (status, body) = match result {
                        Ok(bytes) => (200, bytes),
                        Err(error) => {
                            let message = format!(
                                "{}: {error:#}",
                                url::Url::parse(raw)
                                    .map(|u| u.path().to_owned())
                                    .unwrap_or_default()
                            );
                            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                            state.problem(message);
                            self.ctx.request_repaint();
                            (403, format!("{error:#}").into_bytes())
                        }
                    };
                    let mime = self
                        .site
                        .resolve(raw)
                        .ok()
                        .map(|p| super::site::mime(p.to_str().unwrap_or_default()))
                        .unwrap_or("text/plain");
                    self.send("Fetch.fulfillRequest",json!({"requestId":request,"responseCode":status,"responseHeaders":[{"name":"Content-Type","value":mime},{"name":"Cache-Control","value":"no-store"},{"name":"X-Content-Type-Options","value":"nosniff"},{"name":"Content-Security-Policy","value":policy(self.network)}],"body":base64::engine::general_purpose::STANDARD.encode(body)}))?;
                } else if self.network
                    && !main
                    && (raw.starts_with("https://") || raw.starts_with("http://"))
                {
                    self.send("Fetch.continueRequest", json!({"requestId":request}))?;
                } else {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.blocked += 1;
                    if main && (raw.starts_with("https://") || raw.starts_with("http://")) {
                        state.external = Some(raw.into());
                    }
                    drop(state);
                    if main {
                        self.send(
                            "Fetch.fulfillRequest",
                            json!({"requestId":request,"responseCode":204,"body":""}),
                        )?;
                    } else {
                        self.send(
                            "Fetch.failRequest",
                            json!({"requestId":request,"errorReason":"BlockedByClient"}),
                        )?;
                    }
                    self.ctx.request_repaint();
                }
            }
            "Page.screencastFrame" => {
                self.send(
                    "Page.screencastFrameAck",
                    json!({"sessionId":params["sessionId"]}),
                )?;
                if self.active.load(Ordering::Acquire) {
                    self.cursor_dirty = true;
                    let bytes = base64::engine::general_purpose::STANDARD.decode(
                        params["data"]
                            .as_str()
                            .context("HTML browser omitted frame pixels")?,
                    )?;
                    // An unpainted older frame is disposable before reserving
                    // the next one; the UI's displayed texture keeps its lease.
                    self.state.lock().unwrap_or_else(|e| e.into_inner()).frame = None;
                    let decoded =
                        crate::images::decode_bytes(&bytes, "html-frame.jpg", &self.budget, 4096)?;
                    self.state.lock().unwrap_or_else(|e| e.into_inner()).frame = Some(decoded);
                    self.ctx.request_repaint();
                }
            }
            "Page.loadEventFired" => {
                // Trusted, bundled typesetting also works when document scripts
                // are disabled. It adds no external resource access.
                self.send(
                    "Runtime.evaluate",
                    json!({"expression":super::math::script()}),
                )?;
                self.state.lock().unwrap_or_else(|e| e.into_inner()).loaded = true;
                self.start_frames()?;
                self.ctx.request_repaint();
            }
            "Page.frameNavigated" => {
                if params["frame"].get("parentId").is_none() {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.location = params["frame"]["url"].as_str().unwrap_or_default().into();
                    state.loaded = false;
                    state.cursor = egui::CursorIcon::Default;
                    state.external = None;
                    state.blocked = 0;
                    state.problems.clear();
                }
            }
            "Target.attachedToTarget" => {
                // New windows and workers stay paused until their target is
                // closed; they must not escape the page resource policy.
                if self
                    .session
                    .as_deref()
                    .is_some_and(|session| event["sessionId"].as_str() == Some(session))
                    && let Some(target) = params["targetInfo"]["targetId"].as_str()
                {
                    self.send("Target.closeTarget", json!({"targetId":target}))?;
                }
            }
            "Network.loadingFailed" if self.network && params["canceled"] != true => {
                let error = format!(
                    "Web resource failed: {} {}",
                    params["errorText"].as_str().unwrap_or_default(),
                    params["corsErrorStatus"]["corsError"]
                        .as_str()
                        .or(params["blockedReason"].as_str())
                        .unwrap_or_default()
                );
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.problem(error);
                self.ctx.request_repaint();
            }
            "Page.javascriptDialogOpening" => {
                self.send("Page.handleJavaScriptDialog", json!({"accept":false}))?;
            }
            "Inspector.targetCrashed" => {
                bail!("The HTML renderer stopped. Reload the preview to restart it.")
            }
            _ => {}
        }
        Ok(())
    }
    fn start_frames(&mut self) -> Result<()> {
        // Navigation or an early viewport resize may leave the previous capture
        // active without producing frames. Restart it instead of issuing a second
        // start that Chromium rejects as already active.
        self.send("Page.stopScreencast", json!({}))?;
        // Keep the final repaint when decoding or host reads delay an ACK.
        // Dropping it can leave a static page showing the previous document.
        self.send("Page.startScreencast",json!({"format":"jpeg","quality":90,"maxWidth":4096,"maxHeight":4096,"everyNthFrame":1,"maxFramesInFlight":1,"sendLastFrame":true}))?;
        Ok(())
    }
    /// One in-flight hit test, independent of input delivery. A slow page must
    /// not hold clicks, typing or scrolling behind a synchronous cursor query.
    fn update_cursor(&mut self) -> Result<()> {
        let pointer = self.state.lock().unwrap_or_else(|e| e.into_inner()).hover;
        if self.pointer != pointer {
            self.pointer = pointer;
            self.cursor_dirty = true;
        }
        if self.cursor_dirty
            && self.cursor_request.is_none()
            && self.active.load(Ordering::Acquire)
            && let Some(point) = self.pointer
        {
            let id = self.send(
                "Runtime.evaluate",
                json!({
                    "expression":super::cursor::expression(point), "returnByValue":true,
                }),
            )?;
            self.cursor_request = Some((id, point));
            self.cursor_dirty = false;
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run(
    site: Site,
    read: ReadAsset,
    scripts: bool,
    network: bool,
    budget: Arc<crate::images::Budget>,
    ctx: &egui::Context,
    state: &Arc<Mutex<State>>,
    group: &Arc<ProcessGroup>,
    active: &Arc<AtomicBool>,
    input: mpsc::Receiver<(String, Value)>,
) -> Result<()> {
    let _reader_lease = read.clone();
    if group.cancelled().load(Ordering::Acquire) {
        return Ok(());
    }
    let profile = rode_host_core::temporary::Directory::new_in(
        &rode_host_core::private_tmp::root(&crate::files::expand_home("~"))?,
        rode_host_core::temporary::Kind::Browser,
    )?;
    let (parent, child) = UnixStream::pair()?;
    // Duplicate above CDP's fixed descriptors before pre_exec; stdio setup can
    // otherwise overwrite a source descriptor while arranging fds 3 and 4.
    let fd = unsafe { libc::fcntl(child.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10) };
    ensure!(fd >= 0, "Cannot prepare private HTML browser pipe");
    let inherited = unsafe { std::fs::File::from_raw_fd(fd) };
    let mut command = Command::new(executable()?);
    command
        .args([
            "--headless",
            "--remote-debugging-pipe",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-sync",
            "--disable-extensions",
            "--disable-breakpad",
            "--disable-dev-shm-usage",
            "--disable-quic",
            "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
            "--autoplay-policy=user-gesture-required",
        ])
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if !network {
        // Also deny speculative DNS/WebRTC and protocols outside Fetch's HTTP
        // interception. A fixed unreachable proxy has no DIRECT fallback.
        command.args([
            "--proxy-server=http://rode-offline.invalid:9",
            "--proxy-bypass-list=<-loopback>",
            "--host-resolver-rules=MAP * ~NOTFOUND",
        ]);
    }
    crate::process::new_session(&mut command);
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(fd, 3) < 0 || libc::dup2(fd, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut process = command.spawn().context("Cannot start the HTML browser")?;
    group.started(process.id());
    let diagnostics = Arc::new(Mutex::new(Vec::new()));
    let tail = diagnostics.clone();
    let mut stderr = process
        .stderr
        .take()
        .context("HTML browser omitted its diagnostics pipe")?;
    let diagnostic_reader = std::thread::spawn(move || {
        let mut bytes = [0; 1024];
        while let Ok(size) = stderr.read(&mut bytes) {
            if size == 0 {
                break;
            }
            let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
            tail.extend_from_slice(&bytes[..size]);
            if tail.len() > 8192 {
                let discard = tail.len() - 8192;
                tail.drain(..discard);
            }
        }
    });
    drop(inherited);
    drop(child);
    let result = (|| {
        let reader = parent.try_clone()?;
        let (tx, events) = mpsc::sync_channel(16);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            loop {
                let result = message(&mut reader)
                    .and_then(|bytes| serde_json::from_slice(&bytes).map_err(Into::into));
                let stop = result.is_err();
                if tx.send(result.map_err(|e| format!("{e:#}"))).is_err() || stop {
                    break;
                }
            }
        });
        let mut browser = Browser {
            pipe: parent,
            events,
            next: 0,
            session: None,
            site,
            read,
            network,
            budget,
            state: state.clone(),
            ctx: ctx.clone(),
            active: active.clone(),
            pointer: None,
            cursor_request: None,
            cursor_dirty: false,
        };
        let context = browser.call(
            "Target.createBrowserContext",
            json!({"disposeOnDetach":true}),
        )?["browserContextId"]
            .as_str()
            .context("HTML browser omitted its private context")?
            .to_owned();
        if network {
            // Names changed as Chromium split LAN and loopback permissions.
            // Optional grants are scoped to this private document origin;
            // older engines may reject names for checks they do not implement.
            for name in ["local-network-access", "local-network", "loopback-network"] {
                browser.send("Browser.setPermission",json!({"permission":{"name":name},"setting":"granted","origin":browser.site.origin,"browserContextId":context}))?;
            }
        }
        browser.call(
            "Browser.setDownloadBehavior",
            json!({"behavior":"deny","browserContextId":context}),
        )?;
        let target = browser.call(
            "Target.createTarget",
            json!({"url":"about:blank","browserContextId":context}),
        )?["targetId"]
            .as_str()
            .context("HTML browser omitted its target")?
            .to_owned();
        let attached = browser.call(
            "Target.attachToTarget",
            json!({"targetId":target,"flatten":true}),
        )?;
        browser.session = Some(
            attached["sessionId"]
                .as_str()
                .context("HTML browser omitted its session")?
                .into(),
        );
        browser.call("Page.enable", json!({}))?;
        browser.call(
            "Page.setInterceptFileChooserDialog",
            json!({"enabled":true}),
        )?;
        browser.call(
            "Target.setAutoAttach",
            json!({"autoAttach":true,"waitForDebuggerOnStart":true,"flatten":true}),
        )?;
        browser.call("Fetch.enable", json!({"patterns":[{"urlPattern":"*"}]}))?;
        browser.call("Network.enable", json!({}))?;
        browser.call("Network.setCacheDisabled", json!({"cacheDisabled":true}))?;
        browser.call("Network.setBypassServiceWorker", json!({"bypass":true}))?;
        browser.call(
            "Emulation.setScriptExecutionDisabled",
            json!({"value":!scripts}),
        )?;
        browser.call(
            "Network.emulateNetworkConditions",
            json!({"offline":!network,"latency":0,"downloadThroughput":-1,"uploadThroughput":-1}),
        )?;
        browser.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":1000,"height":700,"deviceScaleFactor":1,"mobile":false}),
        )?;
        browser.start_frames()?;
        let url = browser.site.url()?;
        browser.call("Page.navigate", json!({"url":url}))?;
        while !group.cancelled().load(Ordering::Acquire) {
            for _ in 0..64 {
                let Ok((method, params)) = input.try_recv() else {
                    break;
                };
                match method.as_str() {
                    "Emulation.setDeviceMetricsOverride" => {
                        // A resize can replace the surface after navigation has
                        // already restarted capture. Bind to the acknowledged
                        // viewport so a static page cannot retain its old frame.
                        browser.call(&method, params)?;
                        browser.start_frames()?;
                    }
                    "rode.visibility" => {
                        let visible = params["visible"] == true;
                        browser.call(
                            "Page.setWebLifecycleState",
                            json!({"state":if visible{"active"}else{"frozen"}}),
                        )?;
                        // Freezing also hides Chromium's page. Unfreezing alone
                        // leaves it hidden and wheel input waits indefinitely.
                        // Restore visibility before restarting frames or input;
                        // this affects only the embedded page, not native focus.
                        browser.call(
                            "Emulation.setFocusEmulationEnabled",
                            json!({"enabled":visible}),
                        )?;
                        if visible {
                            browser.cursor_dirty = true;
                            browser.start_frames()?;
                        } else {
                            browser.send("Page.stopScreencast", json!({}))?;
                        }
                    }
                    "rode.history" => {
                        let history = browser.call("Page.getNavigationHistory", json!({}))?;
                        let index = history["currentIndex"].as_i64().unwrap_or_default()
                            + params["direction"].as_i64().unwrap_or_default();
                        if index >= 0
                            && let Some(entry) = history["entries"].get(index as usize)
                        {
                            browser.send(
                                "Page.navigateToHistoryEntry",
                                json!({"entryId":entry["id"]}),
                            )?;
                        }
                    }
                    "rode.home" => {
                        let url = browser.site.url()?;
                        browser.send("Page.navigate", json!({"url":url}))?;
                    }
                    "rode.selection" => {
                        let result = browser.call(
                            "Runtime.evaluate",
                            json!({"expression":super::math::selection(),"returnByValue":true}),
                        )?;
                        browser
                            .state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .selection = Some(
                            result["result"]["value"]
                                .as_str()
                                .unwrap_or_default()
                                .into(),
                        );
                        browser.ctx.request_repaint();
                    }
                    _ => {
                        browser.send(&method, params)?;
                        if method == "Input.dispatchMouseEvent" {
                            browser.cursor_dirty = true;
                        }
                    }
                }
            }
            browser.update_cursor()?;
            match browser.events.recv_timeout(Duration::from_millis(16)) {
                Ok(Ok(value)) => browser.event(value)?,
                Ok(Err(error)) => bail!("{error}"),
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("HTML browser disconnected"),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        Ok(())
    })();
    group.stop();
    let _ = group.wait(&mut process);
    let _ = diagnostic_reader.join();
    result.map_err(|error| {
        let tail = diagnostics.lock().unwrap_or_else(|e| e.into_inner());
        if tail.is_empty() {
            error
        } else {
            anyhow::anyhow!(
                "{error:#}\nBrowser diagnostics: {}",
                String::from_utf8_lossy(&tail).trim()
            )
        }
    })
}
fn message(reader: &mut impl BufRead) -> Result<Vec<u8>> {
    let mut result = vec![];
    loop {
        let part = reader.fill_buf()?;
        ensure!(!part.is_empty(), "HTML browser closed its pipe");
        let end = part.iter().position(|byte| *byte == 0);
        let size = end.unwrap_or(part.len());
        ensure!(
            result.len() + size <= MAX_MESSAGE,
            "HTML browser message exceeds its memory budget"
        );
        result.extend_from_slice(&part[..size]);
        reader.consume(size + usize::from(end.is_some()));
        if end.is_some() {
            return Ok(result);
        }
    }
}

fn policy(network: bool) -> String {
    let sources = if network {
        "'self' data: blob: http: https:"
    } else {
        "'self' data: blob:"
    };
    let connect = if network {
        "'self' http: https:"
    } else {
        "'self'"
    };
    format!(
        "default-src {sources}; script-src {sources} 'unsafe-inline' 'unsafe-eval'; style-src {sources} 'unsafe-inline'; connect-src {connect}; worker-src 'none'; object-src 'none'; form-action 'none'; base-uri 'self'"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_pipe_preserves_message_boundaries_and_reports_truncated_input() {
        let mut input = std::io::Cursor::new(b"{\"id\":1}\0{\"id\":2}\0");
        assert_eq!(message(&mut input).unwrap(), b"{\"id\":1}");
        assert_eq!(message(&mut input).unwrap(), b"{\"id\":2}");
        assert!(message(&mut input).is_err());
        assert!(message(&mut std::io::Cursor::new(b"unterminated")).is_err());
    }
    #[test]
    fn document_policy_disables_background_execution_and_requires_external_opt_in() {
        for network in [true, false] {
            let policy = policy(network);
            assert!(policy.contains("worker-src 'none'"));
            assert!(policy.contains("object-src 'none'"));
            assert_eq!(policy.contains("http:"), network);
        }
    }
}
