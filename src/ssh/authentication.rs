//! Connection-scoped desktop authentication for Rust SSH and OpenSSH askpass.
//! Only prompts cross into the UI; responses stay in transient, zeroed memory.
use super::*;
use anyhow::ensure;
use portable_pty::CommandBuilder;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::{Arc, mpsc},
    time::Duration,
};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

const SOCKET: &str = "RODE_SSH_AUTH_SOCKET";
const RESPONSE_LIMIT: usize = 4096;
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const IO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize)]
struct Question {
    label: String,
    echo: bool,
}

/// A pending connection challenge. Dropping it cancels that authentication attempt.
pub struct Prompt {
    /// Peer-supplied text with terminal controls removed.
    pub label: String,
    /// Whether this answer may be displayed, such as a username or host-key confirmation.
    pub echo: bool,
    reply: Option<oneshot::Sender<Option<Zeroizing<String>>>>,
}
impl Prompt {
    #[cfg(test)]
    pub(crate) fn fixture(
        label: &str,
        echo: bool,
    ) -> (Self, oneshot::Receiver<Option<Zeroizing<String>>>) {
        let (reply, response) = oneshot::channel();
        (
            Self {
                label: label.into(),
                echo,
                reply: Some(reply),
            },
            response,
        )
    }
    /// Whether the login process is still waiting for this answer.
    pub fn pending(&self) -> bool {
        self.reply.as_ref().is_some_and(|reply| !reply.is_closed())
    }
    /// Submit one response, or cancel without storing credentials.
    pub fn respond(&mut self, answer: Option<Zeroizing<String>>) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(answer);
        }
    }
}

/// Owns one login's private, authenticated prompt endpoint and askpass launcher.
pub struct Broker {
    directory: Arc<rode_host_core::temporary::Directory>,
    prompts: mpsc::Receiver<Prompt>,
    stop: Option<oneshot::Sender<()>>,
}
impl Broker {
    /// Start a prompt endpoint before launching the SSH master. `notify` wakes its UI owner.
    pub fn new(notify: impl Fn() + Send + 'static) -> Result<Self> {
        let directory = Arc::new(rode_host_core::temporary::Directory::new(
            rode_host_core::temporary::Kind::Connection,
        )?);
        let launcher = directory.path().join("askpass");
        // Resolve directly to the running image, including an unlinked executable.
        // The temporary filesystem need not permit executing new files or scripts.
        std::os::unix::fs::symlink(super::client_executable(), &launcher)?;
        let listener = std::os::unix::net::UnixListener::bind(directory.path().join("ssh"))?;
        listener.set_nonblocking(true)?;
        #[cfg(target_os = "linux")]
        let capability = Arc::new(rode_session::control_auth::Token::publish(
            directory.path(),
        )?);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (send, prompts) = mpsc::channel();
        let (stop, mut stopping) = oneshot::channel();
        let retained = directory.clone();
        std::thread::Builder::new()
            .name("ssh-authentication".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let _directory = retained;
                    let Ok(listener) = tokio::net::UnixListener::from_std(listener) else {
                        return;
                    };
                    loop {
                        let accepted = tokio::select! {
                            biased;
                            _ = &mut stopping => break,
                            accepted = listener.accept() => accepted,
                        };
                        let Ok((stream, _)) = accepted else { break };
                        let service = async {
                            let stream = stream.into_std()?;
                            #[cfg(target_os = "linux")]
                            let capability = capability.clone();
                            let (mut stream, question) =
                                tokio::task::spawn_blocking(move || -> Result<_> {
                                    stream.set_nonblocking(false)?;
                                    stream.set_read_timeout(Some(IO_TIMEOUT))?;
                                    stream.set_write_timeout(Some(IO_TIMEOUT))?;
                                    let mut stream = stream;
                                    #[cfg(target_os = "linux")]
                                    {
                                        capability.verify(&mut stream)?;
                                        // Complete the existing host-control authentication contract.
                                        let body = serde_json::to_vec(&rode_session::Response::Ok)?;
                                        stream
                                            .write_all(&((body.len() + 1) as u32).to_be_bytes())?;
                                        stream.write_all(b"J")?;
                                        stream.write_all(&body)?;
                                    }
                                    let question: Question =
                                        serde_json::from_slice(&read(&mut stream, 64 * 1024)?)?;
                                    Ok((stream, question))
                                })
                                .await??;
                            let (reply, response) = oneshot::channel();
                            send.send(Prompt {
                                label: visible(&question.label),
                                echo: question.echo,
                                reply: Some(reply),
                            })?;
                            notify();
                            let answer = tokio::time::timeout(LOGIN_TIMEOUT, response)
                                .await
                                .ok()
                                .and_then(Result::ok)
                                .flatten();
                            tokio::task::spawn_blocking(move || -> Result<()> {
                                let mut bytes = Zeroizing::new(Vec::new());
                                bytes.push(u8::from(answer.is_some()));
                                if let Some(answer) = answer {
                                    ensure!(
                                        answer.len() <= RESPONSE_LIMIT,
                                        "SSH response exceeds limit"
                                    );
                                    bytes.extend_from_slice(answer.as_bytes());
                                }
                                write(&mut stream, &bytes)
                            })
                            .await??;
                            Ok::<_, anyhow::Error>(())
                        };
                        tokio::select! {
                            biased;
                            _ = &mut stopping => break,
                            _ = service => {},
                        }
                    }
                });
                runtime.shutdown_timeout(Duration::ZERO);
            })?;
        Ok(Self {
            directory,
            prompts,
            stop: Some(stop),
        })
    }

    /// Configure only the login subprocess; project tools never inherit this endpoint.
    pub fn configure(&self, command: &mut CommandBuilder) {
        command.env(SOCKET, self.directory.path().join("ssh"));
        command.env("SSH_ASKPASS", self.directory.path().join("askpass"));
        command.env("SSH_ASKPASS_REQUIRE", "force");
    }

    /// Take the next challenge without doing socket I/O on the UI thread.
    pub fn poll(&self) -> Option<Prompt> {
        self.prompts.try_recv().ok().filter(Prompt::pending)
    }
}
impl Drop for Broker {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

fn write(stream: &mut UnixStream, bytes: &[u8]) -> Result<()> {
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(bytes)?;
    Ok(())
}
fn read(stream: &mut UnixStream, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    let mut size = [0; 4];
    stream.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    ensure!(size <= limit, "SSH authentication message exceeds limit");
    let mut bytes = Zeroizing::new(vec![0; size]);
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Bound peer-controlled display text and strip terminal controls except newline/tab.
pub(super) fn visible(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .take(8192)
        .collect()
}

/// Ask the owning desktop when this login has a configured endpoint; otherwise use its PTY.
pub(super) fn request(label: &str, echo: bool) -> Result<Option<Zeroizing<String>>> {
    let Some(socket) = std::env::var_os(SOCKET) else {
        return Ok(None);
    };
    request_at(Path::new(&socket), label, echo).map(Some)
}
fn request_at(socket: &Path, label: &str, echo: bool) -> Result<Zeroizing<String>> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    #[cfg(target_os = "linux")]
    rode_session::control_auth::authenticate(
        &mut stream,
        socket
            .parent()
            .context("Missing SSH authentication directory")?,
    )?;
    let question = Question {
        label: visible(label),
        echo,
    };
    write(&mut stream, &serde_json::to_vec(&question)?)?;
    stream.set_read_timeout(Some(LOGIN_TIMEOUT))?;
    let mut answer = read(&mut stream, RESPONSE_LIMIT + 1)?;
    ensure!(answer.first() == Some(&1), "SSH authentication cancelled");
    answer.remove(0);
    Ok(Zeroizing::new(std::str::from_utf8(&answer)?.to_owned()))
}

/// OpenSSH askpass entry point. The response is written only to its credential pipe.
pub fn askpass(args: &[String]) -> Result<()> {
    let [label] = args else {
        bail!("Invalid SSH authentication request")
    };
    let confirm = std::env::var("SSH_ASKPASS_PROMPT").is_ok_and(|value| value == "confirm");
    let answer = request(label, confirm)?.context("No desktop owns this SSH login")?;
    ensure!(
        !confirm || answer.as_str() == "yes",
        "SSH confirmation cancelled"
    );
    std::io::stdout().lock().write_all(answer.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopping_the_broker_cancels_an_unanswered_prompt_without_waiting_for_the_user() {
        let (notify, requests) = mpsc::channel();
        let broker = Broker::new(move || {
            let _ = notify.send(());
        })
        .unwrap();
        let socket = broker.directory.path().join("ssh");
        let (done, completed) = mpsc::channel();
        let client = std::thread::spawn(move || {
            let _ = done.send(request_at(&socket, "Password: ", false).map(|_| ()));
        });
        requests.recv_timeout(IO_TIMEOUT).unwrap();
        let prompt = broker.poll().unwrap();
        assert!(prompt.pending() && !prompt.echo);
        drop(broker);
        assert!(completed.recv_timeout(IO_TIMEOUT).unwrap().is_err());
        client.join().unwrap();
        assert!(!prompt.pending());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn unauthenticated_requests_never_open_a_desktop_prompt() {
        let broker = Broker::new(|| {}).unwrap();
        let mut stream = UnixStream::connect(broker.directory.path().join("ssh")).unwrap();
        stream.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
        stream.write_all(&0u32.to_be_bytes()).unwrap();
        assert!(matches!(stream.read(&mut [0]), Ok(0) | Err(_)));
        assert!(broker.poll().is_none());
    }
}
