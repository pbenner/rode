//! Installed-model preparation and an authenticated, single-model Messages gateway.
//! Ollama's native API stays on loopback; clients cannot reach its model-management routes.
use super::gateway::{self, Gateway, agent};
use super::*;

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
    let probe = agent(Some(Duration::from_millis(500)));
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
    let client = agent(Some(Duration::from_secs(20 * 60)));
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

/// Loading can take minutes. Keep it off the worker's lifecycle/stdio loop so
/// cancelling a queued or loading server still stops its owned engine promptly.
pub(super) fn start(
    profile: inference::Profile,
    port: u16,
    key: String,
) -> mpsc::Receiver<Result<Gateway>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let result = prepare(port, &profile).and_then(|_| gateway::start(port, profile, key));
        let _ = send.send(result);
    });
    receive
}
