//! Authenticated, selected-model Messages and Responses gateway shared by managed engines.
//! Keep request policies, bounded HTTP bodies and unbuffered SSE forwarding in one place.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tiny_http::{Header, Request, Response, Server as HttpServer};

const BODY_LIMIT: u64 = 64 * 1024 * 1024;

pub(super) fn agent(timeout: Option<Duration>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(2)))
        .timeout_global(timeout)
        .build()
        .into()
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
/// Enforce the captured profile on every request, independently of client defaults.
fn request_body(
    profile: &inference::Profile,
    path: &str,
    mut body: serde_json::Value,
) -> Result<serde_json::Value> {
    ensure!(
        body["model"] == profile.model_id,
        "Select this server's configured API model ID"
    );
    if profile.backend == inference::Backend::Ollama {
        body["model"] = profile.model.clone().into();
    } else if profile.backend == inference::Backend::Colibri && path != "/v1/responses" {
        match profile.colibri_thinking {
            inference::Thinking::Default => {}
            inference::Thinking::On => {
                body["thinking"] = serde_json::json!({"type":"enabled"});
            }
            inference::Thinking::Off => {
                body["thinking"] = serde_json::json!({"type":"disabled"});
            }
        }
    }
    if path == "/v1/messages" {
        let limit = body["max_tokens"]
            .as_u64()
            .filter(|n| *n > 0)
            .context("A positive max_tokens is required")?;
        body["max_tokens"] = limit.min(u64::from(profile.output)).into();
    }
    Ok(body)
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
        let body = serde_json::json!({"object":"list", "data":[{
            "id":profile.model_id, "object":"model",
            "owned_by":profile.backend.label().to_lowercase(), "context_length":profile.context
        }]});
        let _ = request.respond(
            Response::from_string(body.to_string())
                .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
        );
        return;
    }
    if request.method() != &tiny_http::Method::Post
        || !matches!(
            path.as_str(),
            "/v1/messages" | "/v1/messages/count_tokens" | "/v1/responses"
        )
    {
        return error(
            request,
            404,
            "This managed endpoint serves only its selected model's Messages and Responses APIs",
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
        let body = request_body(profile, &path, serde_json::from_slice(&bytes)?)?;
        let translated = if path == "/v1/responses" {
            Some(responses::translate(body.clone(), profile)?)
        } else {
            None
        };
        let target = if translated.is_some() {
            "/v1/chat/completions"
        } else {
            &path
        };
        let mut call = client.post(format!("http://127.0.0.1:{port}{target}"));
        if profile.backend != inference::Backend::Ollama {
            call = call.header("Authorization", format!("Bearer {key}"));
        }
        for header in request.headers() {
            if header.field.equiv("anthropic-version") || header.field.equiv("anthropic-beta") {
                call = call.header(header.field.as_str().as_str(), header.value.as_str());
            }
        }
        Ok((call, body, translated))
    })();
    let (call, body, translated) = match result {
        Ok(request) => request,
        Err(e) => return error(request, 400, &format!("{e:#}")),
    };
    let response = match call.send_json(translated.as_ref().map(|r| &r.body).unwrap_or(&body)) {
        Ok(response) => response,
        Err(e) => {
            return error(
                request,
                502,
                &format!("{} request failed: {e}", profile.backend.label()),
            );
        }
    };
    if let Some(translated) = translated {
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let mut diagnostic = String::new();
            let _ = response
                .into_body()
                .into_reader()
                .take(8192)
                .read_to_string(&mut diagnostic);
            return error(
                request,
                status,
                &format!(
                    "{} rejected the local-model request: {}",
                    profile.backend.label(),
                    diagnostic.replace(key, "[redacted]")
                ),
            );
        }
        if !response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream"))
        {
            return error(
                request,
                502,
                "Model server did not return a Chat Completions event stream",
            );
        }
        let mut writer = request.into_writer();
        let _ = (|| -> Result<()> {
            write!(
                writer,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            )?;
            writer.flush()?;
            let mut chunks = Chunks(&mut writer);
            if let Err(error) = responses::forward(
                response.into_body().into_reader(),
                &mut chunks,
                translated,
                &profile.model_id,
            ) {
                let event = serde_json::json!({"type":"error", "code":"model_stream_error", "message":format!("{error:#}").replace(key, "[redacted]")});
                writeln!(chunks, "event: error\ndata: {event}\n")?;
                chunks.flush()?;
            }
            writer.write_all(b"0\r\n\r\n")?;
            writer.flush()?;
            Ok(())
        })();
        return;
    }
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

/// HTTP chunk framing without buffering complete generations.
struct Chunks<'a>(&'a mut dyn Write);
impl Write for Chunks<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if !bytes.is_empty() {
            write!(self.0, "{:X}\r\n", bytes.len())?;
            self.0.write_all(bytes)?;
            self.0.write_all(b"\r\n")?;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}
pub(super) fn start(port: u16, profile: inference::Profile, key: String) -> Result<Gateway> {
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
        // A healthy reasoning stream can outlive a fixed request deadline.
        // The worker still owns cancellation and the engine's process lifetime.
        let client = agent(None);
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

#[cfg(test)]
mod tests {
    use super::*;
    use inference::{Backend, Profile, Thinking};
    use serde_json::json;

    #[test]
    fn thinking_policy_overrides_client_defaults_without_changing_conversation_or_tools() {
        for mode in [Thinking::Default, Thinking::On, Thinking::Off] {
            let profile = Profile {
                colibri_thinking: mode,
                ..Default::default()
            };
            for thinking in [
                None,
                Some(json!({"type":"enabled", "budget_tokens":1024})),
                Some(json!({"type":"disabled"})),
                Some(json!({"type":"adaptive", "display":"omitted"})),
            ] {
                let mut body = json!({
                    "model":"colibri", "max_tokens":8192,
                    "messages":[{"role":"user", "content":"Solve this"}],
                    "tools":[{"name":"read", "input_schema":{"type":"object"}}],
                    "stream":true, "output_config":{"effort":"high"}
                });
                if let Some(thinking) = &thinking {
                    body["thinking"] = thinking.clone();
                }
                let mut expected = body.clone();
                expected["max_tokens"] = profile.output.into();
                match mode {
                    Thinking::Default => {}
                    Thinking::On => expected["thinking"] = json!({"type":"enabled"}),
                    Thinking::Off => expected["thinking"] = json!({"type":"disabled"}),
                }
                assert_eq!(
                    request_body(&profile, "/v1/messages", body.clone()).unwrap(),
                    expected
                );
                body.as_object_mut().unwrap().remove("max_tokens");
                expected.as_object_mut().unwrap().remove("max_tokens");
                assert_eq!(
                    request_body(&profile, "/v1/messages/count_tokens", body).unwrap(),
                    expected
                );
            }
        }
    }

    #[test]
    fn requests_validate_model_and_budget_and_keep_ollama_thinking_unchanged() {
        let profile = Profile::default();
        for body in [
            json!(null),
            json!([]),
            json!({"model":"other", "max_tokens":1}),
            json!({"model":"colibri"}),
            json!({"model":"colibri", "max_tokens":0}),
            json!({"model":"colibri", "max_tokens":-1}),
            json!({"model":"colibri", "max_tokens":"1000"}),
        ] {
            assert!(request_body(&profile, "/v1/messages", body).is_err());
        }
        let profile = Profile {
            backend: Backend::Ollama,
            model: "local-tag:latest".into(),
            colibri_thinking: Thinking::Off,
            ..profile
        };
        let body = json!({"model":"colibri", "max_tokens":128, "thinking":{"type":"adaptive"}});
        let result = request_body(&profile, "/v1/messages", body).unwrap();
        assert_eq!(result["model"], "local-tag:latest");
        assert_eq!(result["thinking"], json!({"type":"adaptive"}));
        assert_eq!(result["max_tokens"], 128);
    }
}
