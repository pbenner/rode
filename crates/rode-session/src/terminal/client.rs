//! Terminal stdin/stdout framing, resize delivery and disposable client views.
use super::*;

static RESIZED: AtomicBool = AtomicBool::new(true);
extern "C" fn resized(_: libc::c_int) {
    RESIZED.store(true, Ordering::Release);
}
/// Attach stdin/stdout to a session after policy verification. Framed mode multiplexes
/// input/resize/output; dropping a view obeys the session's persistence policy.
pub fn attach(id: &str, policy: &str, framed: bool) -> Result<()> {
    attach_stream(id, policy, framed, false)
}

pub(crate) fn attach_stream(id: &str, policy: &str, framed: bool, heartbeat: bool) -> Result<()> {
    let mut stream = connect_control(&directory()?)?;
    send_json(
        &mut stream,
        &Request::Attach {
            id: id.into(),
            policy: policy.into(),
        },
    )?;
    recv_json::<_, Response>(&mut stream)?.checked()?;
    stream.set_read_timeout(None)?;
    struct Raw(Option<libc::termios>);
    impl Drop for Raw {
        fn drop(&mut self) {
            if let Some(termios) = self.0 {
                unsafe {
                    libc::tcsetattr(0, libc::TCSANOW, &termios);
                }
            }
        }
    }
    let mut old: libc::termios = unsafe { std::mem::zeroed() };
    let termios = if !framed && unsafe { libc::tcgetattr(0, &mut old) } == 0 {
        let mut raw = old;
        unsafe {
            libc::cfmakeraw(&mut raw);
            libc::tcsetattr(0, libc::TCSANOW, &raw);
        }
        Some(old)
    } else {
        None
    };
    let _raw = Raw(termios);
    let mut framed_input = framed
        .then(rode_host_core::connection::Input::stdin)
        .transpose()?;
    if !heartbeat && let Some(input) = &mut framed_input {
        input.unbounded();
    }
    if !framed {
        unsafe {
            libc::signal(libc::SIGWINCH, resized as *const () as libc::sighandler_t);
        }
    }
    let input = Arc::new(Mutex::new(stream.try_clone()?));
    let stopped = Arc::new(AtomicBool::new(false));
    let stop = stopped.clone();
    std::thread::spawn(move || {
        if let Some(mut stdin) = framed_input {
            // A remote attachment has pipes, not a TTY. Carry dimensions in
            // the same ordered stream as input instead of relying on SIGWINCH.
            while !stop.load(Ordering::Acquire) {
                let Ok((kind, bytes)) = read_frame(&mut stdin) else {
                    break;
                };
                if kind == b'H' && bytes.is_empty() {
                    continue;
                }
                if !matches!((kind, bytes.len()), (b'I', _) | (b'R', 4)) {
                    break;
                }
                if frame(&mut *input.lock().unwrap(), kind, &bytes).is_err() {
                    break;
                }
            }
            let _ = input.lock().unwrap().shutdown(std::net::Shutdown::Both);
            return;
        }
        let mut bytes = [0; 8192];
        while !stop.load(Ordering::Acquire) {
            if RESIZED.swap(false, Ordering::AcqRel) {
                let mut size: libc::winsize = unsafe { std::mem::zeroed() };
                if unsafe { libc::ioctl(0, libc::TIOCGWINSZ, &mut size) } == 0 {
                    let mut data = size.ws_row.to_be_bytes().to_vec();
                    data.extend(size.ws_col.to_be_bytes());
                    if frame(&mut *input.lock().unwrap(), b'R', &data).is_err() {
                        break;
                    }
                }
            }
            let mut fd = libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            };
            if unsafe { libc::poll(&mut fd, 1, 100) } <= 0 {
                continue;
            }
            let n = match std::io::stdin().read(&mut bytes) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            if frame(&mut *input.lock().unwrap(), b'I', &bytes[..n]).is_err() {
                break;
            }
        }
        let _ = input.lock().unwrap().shutdown(std::net::Shutdown::Both);
    });
    let result = (|| -> Result<()> {
        let mut output: Box<dyn Write> = if framed {
            Box::new(rode_host_core::connection::Output::stdout()?)
        } else {
            Box::new(std::io::stdout().lock())
        };
        loop {
            let (kind, data) = read_frame(&mut stream)?;
            if framed {
                frame(&mut output, kind, &data)?;
            } else if kind == b'O' || kind == b'X' {
                output.write_all(&data)?;
                output.flush()?;
            }
            if kind == b'X' {
                break;
            }
        }
        Ok(())
    })();
    stopped.store(true, Ordering::Release);
    let _ = stream.shutdown(std::net::Shutdown::Both);
    result
}
