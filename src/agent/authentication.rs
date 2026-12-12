//! Explicit provider login on the captured project host. Interactive login uses
//! a temporary terminal; API keys use a separate private stdio connection.
//! Runtime preparation and native-session control stay off the UI thread. No
//! credentials enter preferences, chat messages or the agent protocol.
use super::{Launch, Provider};
use crate::{bundled, sessions, terminal::Terminal};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use std::{
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[cfg(test)]
mod tests;

pub(crate) struct Session {
    pub terminal: Terminal,
    // Drop the attachment before asking the service to end only this login.
    _lease: Lease,
}

impl Session {
    /// Use the CLI's complete authorization URL, including its OAuth query. The
    /// terminal parser rejoins soft-wrapped lines; never reconstruct an issuer URL.
    pub fn browser_url(&self) -> Option<String> {
        login_url(
            &self.terminal.recent_contents(1024),
            self._lease.launch.config.provider,
        )
    }
}

fn login_url(output: &str, provider: Provider) -> Option<String> {
    // Login retries can leave an expired URL in scrollback. Offer the newest one.
    output.split_whitespace().rev().find_map(|word| {
        let url = word.trim_matches(['\'', '"', '`', '<', '>']);
        if url.len() > 8192 {
            return None;
        }
        let uri = url.parse::<ureq::http::Uri>().ok()?;
        let host = uri.host()?;
        let allowed = match provider {
            Provider::Codex => matches!(host, "auth.openai.com" | "chatgpt.com"),
            Provider::Claude => matches!(
                host,
                "claude.ai" | "console.anthropic.com" | "platform.claude.com"
            ),
            _ => false,
        };
        (allowed && uri.scheme_str() == Some("https") && uri.path() != "/").then(|| url.to_owned())
    })
}

struct Lease {
    launch: Launch,
    identity: Option<(String, String)>,
    done: Arc<AtomicBool>,
    ctx: egui::Context,
}
impl Drop for Lease {
    fn drop(&mut self) {
        let Some((id, policy)) = self.identity.take() else {
            self.done.store(true, Ordering::Release);
            self.ctx.request_repaint();
            return;
        };
        let launch = self.launch.clone();
        let done = self.done.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = sessions::on_host(
                &launch.plan,
                launch.remote.as_ref(),
                sessions::Operation::End { id, policy },
            );
            done.store(true, Ordering::Release);
            ctx.request_repaint();
        });
    }
}

pub(crate) struct Job {
    cancel: Arc<AtomicBool>,
    pub done: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<Outcome, String>>,
    pub session: Option<Session>,
    pub complete: bool,
    pub error: String,
}
enum Outcome {
    Terminal(Box<Session>),
    Complete,
}
impl Job {
    pub fn start(launch: Launch, device_code: bool, ctx: &egui::Context) -> Result<Self> {
        Self::spawn(launch, ctx, move |lease, cancel| {
            start(lease, device_code, cancel).map(|session| Outcome::Terminal(Box::new(session)))
        })
    }

    pub fn api_key(launch: Launch, key: Zeroizing<String>, ctx: &egui::Context) -> Result<Self> {
        Self::spawn(launch, ctx, move |lease, cancel| {
            api_key(lease.launch.clone(), key, cancel, &lease.ctx)?;
            Ok(Outcome::Complete)
        })
    }

    fn spawn(
        launch: Launch,
        ctx: &egui::Context,
        authenticate: impl FnOnce(Lease, &AtomicBool) -> Result<Outcome> + Send + 'static,
    ) -> Result<Self> {
        let (tx, result) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let lease = Lease {
            launch,
            identity: None,
            done: done.clone(),
            ctx: ctx.clone(),
        };
        let stopping = cancel.clone();
        let wake = ctx.clone();
        std::thread::Builder::new()
            .name("agent-login".into())
            .spawn(move || {
                let outcome = authenticate(lease, &stopping).map_err(|error| format!("{error:#}"));
                let _ = tx.send(outcome);
                wake.request_repaint();
            })?;
        Ok(Self {
            cancel,
            done,
            result,
            session: None,
            complete: false,
            error: String::new(),
        })
    }

    pub fn poll(&mut self) {
        if self.session.is_some() || self.complete || !self.error.is_empty() {
            return;
        }
        match self.result.try_recv() {
            Ok(Ok(Outcome::Terminal(session))) => self.session = Some(*session),
            Ok(Ok(Outcome::Complete)) => self.complete = true,
            Ok(Err(error)) => self.error = error,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.error =
                    "Sign-in preparation stopped unexpectedly. Close this view and try again."
                        .into();
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
}

/// API keys use the app-server's private JSON stdin rather than a PTY, where
/// terminal echo or shell history could retain a submitted credential.
fn api_key(
    mut launch: Launch,
    key: Zeroizing<String>,
    cancel: &AtomicBool,
    ctx: &egui::Context,
) -> Result<()> {
    ensure!(
        launch.config.provider == Provider::Codex,
        "OpenAI API keys require the Codex provider"
    );
    let key = Zeroizing::new(key.trim().to_owned());
    ensure!(
        !key.is_empty() && key.len() <= 4096 && key.bytes().all(|b| b.is_ascii_graphic()),
        "Enter an API key without spaces or line breaks (up to 4096 bytes)"
    );
    let result = (|| -> Result<()> {
        launch.config.argv()?;
        prepare_policy(bundled::Kind::Codex, &mut launch, cancel)?;
        let context = ctx.clone();
        let session = super::Session::start(launch, Arc::new(move || context.request_repaint()))?;
        let result = api_key_rpc(&session, key.as_str(), cancel);
        session.stop();
        let until = Instant::now() + Duration::from_secs(10);
        while !session.is_finished() {
            ensure!(Instant::now() < until, "Sign-in process cleanup timed out");
            std::thread::sleep(Duration::from_millis(20));
        }
        result
    })();
    result.map_err(|error| {
        let escaped = serde_json::to_string(key.as_str()).unwrap_or_default();
        let escaped = escaped
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .unwrap_or(key.as_str());
        anyhow::anyhow!(
            format!("{error:#}")
                .replace(key.as_str(), "[redacted]")
                .replace(escaped, "[redacted]")
        )
    })
}
fn api_key_rpc(session: &super::Session, key: &str, cancel: &AtomicBool) -> Result<()> {
    use serde_json::json;
    use zeroize::Zeroize;
    let deadline = Instant::now() + Duration::from_secs(60);
    let reply = |id| -> Result<serde_json::Value> {
        loop {
            ensure!(!cancel.load(Ordering::Acquire), "Sign-in cancelled");
            ensure!(Instant::now() < deadline, "API-key sign-in timed out");
            match session.poll() {
                Some(super::Event::Message(value))
                    if value.get("method").is_some() && value.get("id").is_some() =>
                {
                    session.send(&json!({"id":value["id"],"error":{"code":-32601,"message":"The sign-in connection does not execute tools"}}))?;
                }
                Some(super::Event::Message(value))
                    if value.get("method").is_none() && value["id"].as_u64() == Some(id) =>
                {
                    if let Some(error) = value.get("error") {
                        anyhow::bail!(
                            "{}",
                            error["message"]
                                .as_str()
                                .unwrap_or("Codex rejected sign-in")
                        );
                    }
                    return Ok(value);
                }
                Some(super::Event::Error(error)) => anyhow::bail!("{error}"),
                // Stderr is chunked and can echo only part of a key. Never
                // expose it through this private authentication channel.
                Some(super::Event::Stderr(_)) => {}
                Some(super::Event::Exited(code)) => {
                    anyhow::bail!(
                        "Codex exited before completing sign-in (status {code:?}). Check its executable and credential storage permissions."
                    )
                }
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    };
    session.send(&json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"rode_login","title":"RODE sign-in","version":env!("CARGO_PKG_VERSION")}}}))?;
    reply(1)?;
    session.send(&json!({"method":"initialized","params":{}}))?;
    let mut request =
        json!({"id":2,"method":"account/login/start","params":{"type":"apiKey","apiKey":key}});
    let sent = session.send(&request);
    if let serde_json::Value::String(secret) = &mut request["params"]["apiKey"] {
        secret.zeroize();
    }
    sent?;
    ensure!(
        reply(2)?["result"]["type"] == "apiKey",
        "Unexpected API-key sign-in response"
    );
    Ok(())
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn provider(launch: &Launch) -> Result<(bundled::Kind, Vec<String>)> {
    Ok(match launch.config.provider {
        Provider::Codex => (
            bundled::Kind::Codex,
            vec![launch.config.codex.trim().to_owned()],
        ),
        Provider::Claude => {
            let mut args = vec![launch.config.acp_program().to_owned()];
            args.extend(launch.config.claude_arguments.clone());
            (bundled::Kind::Claude, args)
        }
        _ => anyhow::bail!("This provider manages authentication outside RODE"),
    })
}

fn start(mut lease: Lease, device_code: bool, cancel: &AtomicBool) -> Result<Session> {
    ensure!(!cancel.load(Ordering::Acquire), "Sign-in cancelled");
    let (kind, mut args) = provider(&lease.launch)?;
    lease.launch.config.argv()?;
    prepare_policy(kind, &mut lease.launch, cancel)?;
    if bundled::Kind::from_marker(&args[0]) == Some(kind)
        || (kind == bundled::Kind::Codex && matches!(args[0].as_str(), "" | "auto" | "codex"))
    {
        let (program, prefix) = bundled::prepare(
            kind,
            &lease.launch.plan,
            lease.launch.remote.as_ref(),
            cancel,
        )?;
        args[0] = program;
        lease.launch.plan.prefix = prefix;
    }
    args.extend(match kind {
        bundled::Kind::Codex if device_code => vec!["login".into(), "--device-auth".into()],
        bundled::Kind::Codex => vec!["login".into()],
        bundled::Kind::Claude => vec!["--cli".into(), "auth".into(), "login".into()],
    });
    let command = login_command(&args)?;
    ensure!(!cancel.load(Ordering::Acquire), "Sign-in cancelled");
    let id = rode_session::new_id()?;
    let policy = sessions::fingerprint(&lease.launch.plan);
    lease.identity = Some((id.clone(), policy.clone()));
    let reply = sessions::on_host(
        &lease.launch.plan,
        lease.launch.remote.as_ref(),
        sessions::Operation::Create {
            id: id.clone(),
            name: format!("{} sign-in", kind.name()),
            plan: Box::new(lease.launch.plan.clone()),
            policy: policy.clone(),
            python: "off".into(),
            environment: Box::new(lease.launch.plan.environment.clone()),
            persistent: false,
            allocation: None,
        },
    )?;
    let info = match &reply.response {
        rode_session::Response::Session(info)
            if info.id == id
                && info.policy == policy
                && info.root == lease.launch.plan.root
                && !info.persistent
                && info.allocation.is_none() =>
        {
            info
        }
        rode_session::Response::Error(error) => anyhow::bail!("{error}"),
        _ => anyhow::bail!(
            "Sign-in terminal did not match the requested host policy. No login command was sent."
        ),
    };
    ensure!(!cancel.load(Ordering::Acquire), "Sign-in cancelled");
    let terminal =
        Terminal::native_session(&lease.ctx, lease.launch.remote.as_ref(), &reply, info)?;
    let deadline = Instant::now() + Duration::from_secs(15);
    while !terminal.attached() {
        ensure!(!cancel.load(Ordering::Acquire), "Sign-in cancelled");
        ensure!(
            terminal.is_alive() && Instant::now() < deadline,
            "Sign-in terminal did not attach"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(!cancel.load(Ordering::Acquire), "Sign-in cancelled");
    terminal.send(command.into_bytes())?;
    Ok(Session {
        terminal,
        _lease: lease,
    })
}

fn prepare_policy(kind: bundled::Kind, launch: &mut Launch, cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Acquire), "Sign-in cancelled");
    if launch.config.network == super::Network::ModelOnly {
        launch.plan.prefix = launch
            .core()
            .plan
            .controller_prefix(super::Network::ModelOnly)?;
    }
    if launch.plan.active {
        check_storage(kind, launch, cancel)?;
    }
    Ok(())
}

fn login_command(args: &[String]) -> Result<String> {
    ensure!(
        !args.is_empty() && args.iter().all(|arg| !arg.contains(['\0', '\n', '\r'])),
        "Invalid sign-in arguments"
    );
    let mut quoted: Vec<_> = args.iter().map(|arg| crate::ssh::quote(arg)).collect();
    if let Some(path) = args[0].strip_prefix("~/") {
        quoted[0] = format!("\"$HOME\"/{}", crate::ssh::quote(path));
    }
    // Shell input is bounded and goes only to a newly attached private terminal.
    // No generated command or policy is placed in process arguments.
    let command = format!("exec {}\n", quoted.join(" "));
    ensure!(
        command.len() < 4096,
        "Sign-in command exceeds the terminal input limit. Shorten custom adapter arguments or authenticate using its CLI in a terminal."
    );
    Ok(command)
}

fn check_storage(kind: bundled::Kind, launch: &Launch, cancel: &AtomicBool) -> Result<()> {
    ensure!(
        launch.plan.prefix.iter().any(|arg| arg == "--share-net"),
        "Sign-in requires network access. Enable it in this project's Sandbox settings first."
    );
    let variable = match kind {
        bundled::Kind::Codex => "CODEX_HOME",
        bundled::Kind::Claude => "CLAUDE_CONFIG_DIR",
    };
    let (home, directory) = if let Some(remote) = &launch.remote {
        let host = bundled::remote_call(
            remote,
            &serde_json::json!({"action":"host", "runtime":kind}),
            std::io::empty(),
            cancel,
        )?;
        (
            host["home"].as_str().map(str::to_owned),
            host["config_directory"].as_str().map(str::to_owned),
        )
    } else {
        (std::env::var("HOME").ok(), std::env::var(variable).ok())
    };
    let setting = |name| {
        launch
            .plan
            .environment
            .variables
            .get(name)
            .map(String::as_str)
            .or_else(|| rode_host_core::command::sandbox_variable(&launch.plan.prefix, name))
    };
    let home = setting("HOME").or(home.as_deref()).context(
        "Cannot locate the account directory on this host; update the SSH helper and reconnect",
    )?;
    let directory = setting(variable)
        .or(directory.as_deref())
        .filter(|value| !value.is_empty());
    let missing: Vec<_> = configuration_paths(kind, home, directory, &launch.plan.root)?
        .into_iter()
        .filter(|path| !rode_host_core::command::sandbox_persists_writes(path, &launch.plan.prefix))
        .map(|path| path.display().to_string())
        .collect();
    ensure!(
        missing.is_empty(),
        "{} sign-in needs persistent Read + write access to {} on this project host. Create missing paths there, then add them in Project settings → Sandbox and apply. {}RODE has not changed your access rules or credentials.",
        kind.name(),
        missing.join(", "),
        if kind == bundled::Kind::Claude {
            "Alternatively, set CLAUDE_CONFIG_DIR in the project environment to a writable account directory and grant that directory access. "
        } else {
            ""
        }
    );
    Ok(())
}

fn configuration_paths(
    kind: bundled::Kind,
    home: &str,
    directory: Option<&str>,
    root: &str,
) -> Result<Vec<PathBuf>> {
    ensure!(
        Path::new(home).is_absolute(),
        "Account HOME must be absolute"
    );
    let default = format!("{home}/.{}", kind.id());
    let directory_path = directory.unwrap_or(&default);
    let path = if let Some(suffix) = directory_path.strip_prefix("~/") {
        Path::new(home).join(suffix)
    } else {
        Path::new(root).join(directory_path)
    };
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            other => normalized.push(other),
        }
    }
    let mut paths = vec![normalized];
    if kind == bundled::Kind::Claude {
        paths.push(if directory.is_some() {
            paths[0].join(".claude.json")
        } else {
            Path::new(home).join(".claude.json")
        });
    }
    Ok(paths)
}
