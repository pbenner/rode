//! Installed-model preparation and an authenticated, single-model Messages gateway.
//! Ollama's native API stays on loopback; clients cannot reach its model-management routes.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tiny_http::{Header, Request, Response, Server as HttpServer};

const BODY_LIMIT: u64 = 64 * 1024 * 1024;

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(2)))
        .timeout_global(Some(timeout))
        .build()
        .into()
}
fn json(mut response: ureq::http::Response<ureq::Body>) -> Result<serde_json::Value> {
    let status = response.status();
    let value: serde_json::Value = response
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_json()?;
    ensure!(
        status.is_success(),
        "Ollama: {}",
        value["error"]
            .as_str()
            .unwrap_or("API request failed")
            .chars()
            .take(512)
            .collect::<String>()
    );
    Ok(value)
}
fn prepare(port: u16, profile: &inference::Profile) -> Result<()> {
    let base = format!("http://127.0.0.1:{port}");
    let until = Instant::now() + Duration::from_secs(30);
    let probe = agent(Duration::from_millis(500));
    loop {
        if probe
            .get(format!("{base}/api/version"))
            .call()
            .is_ok_and(|r| r.status().is_success())
        {
            break;
        }
        ensure!(Instant::now() < until, "Ollama did not start its local API");
        std::thread::sleep(Duration::from_millis(100));
    }
    let client = agent(Duration::from_secs(20 * 60));
    let show = json(client.post(format!("{base}/api/show")).send_json(serde_json::json!({"model": profile.model}))?)
        .with_context(|| format!("Installed Ollama model '{}' is unavailable. Pull it into the selected model store first; RODE does not download models.", profile.model))?;
    ensure!(
        show["capabilities"]
            .as_array()
            .is_some_and(|c| c.iter().any(|c| c == "tools")),
        "Choose an Ollama model with tool-calling support for the coding agent"
    );
    // A Modelfile's explicit num_ctx overrides the server default. Do not silently
    // advertise a context to the agent which its model will not actually receive.
    for line in show["parameters"].as_str().unwrap_or("").lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.first() == Some(&"num_ctx") {
            let context = fields
                .get(1)
                .context("Invalid Ollama model context")?
                .parse::<u32>()?;
            ensure!(
                context == 0 || context == profile.context,
                "This Ollama model fixes num_ctx to {context}; select that context size or use a model without a num_ctx override"
            );
        }
    }
    let mut options =
        serde_json::json!({"num_ctx": profile.context, "num_predict": profile.output});
    if !profile.gpu {
        options["num_gpu"] = 0.into();
    }
    let loaded = json(client.post(format!("{base}/api/generate")).send_json(
        serde_json::json!({
            "model": profile.model, "stream": false, "keep_alive": -1, "options": options
        }),
    )?)?;
    ensure!(
        loaded["done"] == true,
        "Ollama did not finish loading the model"
    );
    let ps = json(client.get(format!("{base}/api/ps")).call()?)?;
    let model = ps["models"]
        .as_array()
        .and_then(|rows| {
            rows.iter().find(|r| {
                let name = r["name"].as_str().unwrap_or("");
                name == profile.model
                    || name == format!("{}:latest", profile.model)
                    || loaded["model"].as_str() == Some(name)
            })
        })
        .context("Ollama did not retain the selected model")?;
    if let Some(context) = model["context_length"].as_u64() {
        ensure!(
            context >= u64::from(profile.context),
            "Ollama loaded only {context} context tokens; reduce the profile's context size"
        );
    }
    if let Some(vram) = model["size_vram"].as_u64() {
        ensure!(
            (vram > 0) == profile.gpu,
            "Ollama's loaded processor does not match the CPU/GPU selection; check device access or change Processor"
        );
    }
    Ok(())
}

/// The worker owns this gateway alongside the engine. Drop retires only this listener.
pub(super) struct Gateway {
    server: Arc<HttpServer>,
    stop: Arc<AtomicBool>,
    pub port: u16,
}
impl Drop for Gateway {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.server.unblock();
    }
}
fn error(request: Request, status: u16, message: &str) {
    let kind = match status {
        401 => "authentication_error",
        500..=599 => "api_error",
        _ => "invalid_request_error",
    };
    let body = serde_json::json!({"type":"error", "error":{"type":kind, "message":message}});
    let _ = request.respond(
        Response::from_string(body.to_string())
            .with_status_code(status)
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
    );
}
fn authorized(request: &Request, key: &str) -> bool {
    let bearer = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .and_then(|h| h.value.as_str().strip_prefix("Bearer "));
    let credential = bearer.or_else(|| {
        request
            .headers()
            .iter()
            .find(|h| h.field.equiv("x-api-key"))
            .map(|h| h.value.as_str())
    });
    credential.is_some_and(|value| {
        value.len() == key.len()
            && value
                .bytes()
                .zip(key.bytes())
                .fold(0u8, |diff, (a, b)| diff | (a ^ b))
                == 0
    })
}
fn serve(
    mut request: Request,
    client: &ureq::Agent,
    port: u16,
    profile: &inference::Profile,
    key: &str,
) {
    if !authorized(&request, key) {
        return error(request, 401, "Invalid model capability");
    }
    let path = request.url().split('?').next().unwrap_or("").to_owned();
    if request.method() == &tiny_http::Method::Get && path == "/v1/models" {
        let body = serde_json::json!({"object":"list", "data":[{"id":profile.model_id, "object":"model", "owned_by":"ollama"}]});
        let _ = request.respond(
            Response::from_string(body.to_string())
                .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
        );
        return;
    }
    if request.method() != &tiny_http::Method::Post
        || !matches!(path.as_str(), "/v1/messages" | "/v1/messages/count_tokens")
    {
        return error(
            request,
            404,
            "This managed endpoint serves only its selected model's Messages API",
        );
    }
    if request.http_version() < &tiny_http::HTTPVersion(1, 1) {
        return error(request, 400, "Use HTTP/1.1");
    }
    let result = (|| -> Result<_> {
        let mut bytes = vec![];
        request
            .as_reader()
            .take(BODY_LIMIT + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= BODY_LIMIT,
            "Model request exceeds 64 MiB"
        );
        let mut body: serde_json::Value = serde_json::from_slice(&bytes)?;
        ensure!(
            body["model"] == profile.model_id,
            "Select this server's configured API model ID"
        );
        body["model"] = profile.model.clone().into();
        if path == "/v1/messages" {
            let limit = body["max_tokens"]
                .as_u64()
                .filter(|n| *n > 0)
                .context("A positive max_tokens is required")?;
            body["max_tokens"] = limit.min(u64::from(profile.output)).into();
        }
        let mut call = client.post(format!("http://127.0.0.1:{port}{path}"));
        for header in request.headers() {
            if header.field.equiv("anthropic-version") || header.field.equiv("anthropic-beta") {
                call = call.header(header.field.as_str().as_str(), header.value.as_str());
            }
        }
        Ok((call, body))
    })();
    let (call, body) = match result {
        Ok(request) => request,
        Err(e) => return error(request, 400, &format!("{e:#}")),
    };
    let response = match call.send_json(body) {
        Ok(response) => response,
        Err(e) => return error(request, 502, &format!("Ollama request failed: {e}")),
    };
    // tiny_http buffers ordinary response bodies. Write and flush every decoded
    // HTTP chunk explicitly so even a short first SSE event arrives immediately.
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("application/json")
        .to_owned();
    let mut reader = response.into_body().into_reader();
    let mut writer = request.into_writer();
    let _ = (|| -> std::io::Result<()> {
        write!(
            writer,
            "HTTP/1.1 {} {}\r\nContent-Type: {content_type}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            status.as_u16(),
            status.canonical_reason().unwrap_or("Response")
        )?;
        writer.flush()?;
        let mut bytes = [0; inference::CHUNK];
        loop {
            let n = reader.read(&mut bytes)?;
            if n == 0 {
                break;
            }
            write!(writer, "{n:X}\r\n")?;
            writer.write_all(&bytes[..n])?;
            writer.write_all(b"\r\n")?;
            writer.flush()?;
        }
        writer.write_all(b"0\r\n\r\n")?;
        writer.flush()
    })();
}
fn gateway(port: u16, profile: inference::Profile, key: String) -> Result<Gateway> {
    let server = Arc::new(HttpServer::http(("127.0.0.1", 0)).map_err(|e| anyhow::anyhow!("{e}"))?);
    let listening = server
        .server_addr()
        .to_ip()
        .context("Missing model gateway address")?
        .port();
    let stop = Arc::new(AtomicBool::new(false));
    let running = stop.clone();
    let listener = server.clone();
    std::thread::spawn(move || {
        let client = agent(Duration::from_secs(20 * 60));
        let active = Arc::new(AtomicUsize::new(0));
        while !running.load(Ordering::Acquire) {
            let Ok(Some(request)) = listener.recv_timeout(Duration::from_millis(200)) else {
                continue;
            };
            if active.fetch_add(1, Ordering::AcqRel) >= inference::CONNECTIONS {
                active.fetch_sub(1, Ordering::AcqRel);
                error(request, 503, "Model connection limit reached");
                continue;
            }
            let (client, profile, key, active) =
                (client.clone(), profile.clone(), key.clone(), active.clone());
            std::thread::spawn(move || {
                serve(request, &client, port, &profile, &key);
                active.fetch_sub(1, Ordering::AcqRel);
            });
        }
    });
    Ok(Gateway {
        server,
        stop,
        port: listening,
    })
}

/// Loading can take minutes. Keep it off the worker's lifecycle/stdio loop so
/// cancelling a queued or loading server still stops its owned engine promptly.
pub(super) fn start(
    profile: inference::Profile,
    port: u16,
    key: String,
) -> mpsc::Receiver<Result<Gateway>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let result = prepare(port, &profile).and_then(|_| gateway(port, profile, key));
        let _ = send.send(result);
    });
    receive
}
