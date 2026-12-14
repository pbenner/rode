//! Same-user host authority, capability and protocol checks precede dispatch.
use super::*;

pub(super) struct Authenticated {
    stream: UnixStream,
    request: Request,
}
impl Authenticated {
    pub(super) fn into_parts(self) -> (UnixStream, Request) {
        (self.stream, self.request)
    }
}
/// Deny control if mount namespaces differ or either identity cannot be read.
/// Kernel ptrace/proc restrictions can deny the read before comparison, so both
/// rejection paths need to explain the same host-only control boundary.
#[cfg(target_os = "linux")]
pub(crate) fn verify_control_namespace(
    peer: std::io::Result<PathBuf>,
    host: std::io::Result<PathBuf>,
) -> Result<()> {
    let context =
        "Cannot verify terminal control mount namespace; use a client outside the project sandbox";
    ensure!(
        peer.context(context)? == host.context(context)?,
        "Terminal control must originate outside the project sandbox"
    );
    Ok(())
}

pub(super) fn authenticate(
    server: &Arc<Server>,
    mut stream: UnixStream,
    admission: tokio::sync::OwnedSemaphorePermit,
) -> Result<Authenticated> {
    #[cfg(target_os = "linux")]
    {
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        ensure!(
            unsafe {
                libc::getsockopt(
                    stream.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    (&mut cred as *mut libc::ucred).cast(),
                    &mut len,
                )
            } == 0
                && cred.uid == unsafe { libc::geteuid() },
            "Session client must have the same UID"
        );
        // Workspace tools must not gain host execution by reaching an exposed
        // runtime socket. The broker/attach clients run in the host namespace.
        verify_control_namespace(
            fs::read_link(format!("/proc/{}/ns/mnt", cred.pid)),
            fs::read_link("/proc/self/ns/mnt"),
        )?;
    }
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    #[cfg(target_os = "linux")]
    {
        server.control_auth.verify(&mut stream)?;
        send_json(&mut stream, &Response::Ok)?;
    }
    ensure!(
        matches!(recv_json::<_, Request>(&mut stream)?, Request::Protocol),
        "Session protocol handshake required"
    );
    send_json(&mut stream, &Response::Protocol(PROTOCOL))?;
    // Established attachments have their own controller/view limits. They must
    // not occupy the budget reserved for clients still proving their authority.
    drop(admission);
    let request = framing::recv_request(&mut stream)?;
    Ok(Authenticated { stream, request })
}
