//! A killable decoder shares document snapshots and address-space limits with
//! the paged readers. Untrusted packages cannot allocate on the GUI thread.
use super::*;
use crate::document_worker::{Snapshot, desktop_executable, limit_process};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::{Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_RESULT: usize = 128 * 1024 * 1024;
struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Decode a transferred workbook on a cancellable, bounded desktop process.
pub fn load(
    encoded: &str,
    budget: &Arc<crate::images::Budget>,
    cancel: &AtomicBool,
) -> Result<Loaded> {
    ensure!(
        !cancel.load(Ordering::Acquire),
        "Spreadsheet preview cancelled"
    );
    let bytes = STANDARD
        .decode(encoded)
        .context("Invalid workbook transfer")?;
    let snapshot = Snapshot::new(&bytes)?;
    drop(bytes);
    load_snapshot(snapshot, None, budget, cancel)
}

/// Decode current delimited text through the same bounded desktop worker.
pub fn load_csv(
    source: &str,
    options: delimited::Options,
    budget: &Arc<crate::images::Budget>,
    cancel: &AtomicBool,
) -> Result<Loaded> {
    ensure!(
        source.len() <= MAX_TEXT,
        "Table source exceeds the 64 MiB preview allowance"
    );
    ensure!(!cancel.load(Ordering::Acquire), "Table preview cancelled");
    load_snapshot(
        Snapshot::new(source.as_bytes())?,
        Some(options),
        budget,
        cancel,
    )
}

fn load_snapshot(
    snapshot: Snapshot,
    options: Option<delimited::Options>,
    budget: &Arc<crate::images::Budget>,
    cancel: &AtomicBool,
) -> Result<Loaded> {
    ensure!(
        !cancel.load(Ordering::Acquire),
        "Spreadsheet preview cancelled"
    );
    let (mut stream, child_stream) = UnixStream::pair()?;
    stream.set_read_timeout(Some(Duration::from_millis(50)))?;
    let output: OwnedFd = child_stream.into();
    let mut command = Command::new(desktop_executable()?);
    command
        .arg(if options.is_some() {
            "--csv-helper"
        } else {
            "--spreadsheet-helper"
        })
        .arg(snapshot.path())
        .stdin(Stdio::null())
        .stdout(Stdio::from(output))
        .stderr(Stdio::null());
    if let Some(options) = options {
        command.arg(serde_json::to_string(&options)?);
    }
    limit_process(&mut command);
    let _worker = Worker(
        command
            .spawn()
            .context("Cannot start the bundled spreadsheet decoder")?,
    );
    // Command retains configured Stdio descriptors across spawn. Release the
    // parent's write end so a crashed decoder produces EOF immediately.
    drop(command);
    let start = Instant::now();
    let mut read = |bytes: &mut [u8]| -> Result<()> {
        let mut offset = 0;
        while offset < bytes.len() {
            ensure!(
                !cancel.load(Ordering::Acquire),
                "Spreadsheet preview cancelled"
            );
            ensure!(
                start.elapsed() < Duration::from_secs(30),
                "Spreadsheet preview timed out"
            );
            match stream.read(&mut bytes[offset..]) {
                Ok(0) => anyhow::bail!(
                    "Spreadsheet decoder stopped; this file may be corrupt or exceed its memory allowance"
                ),
                Ok(n) => offset += n,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    };
    let mut length = [0; 8];
    read(&mut length)?;
    let length = usize::try_from(u64::from_be_bytes(length))?;
    ensure!(
        length <= MAX_RESULT,
        "Spreadsheet preview exceeds its memory allowance"
    );
    let lease = Arc::new(budget.reserve_source(length)?);
    let mut data = vec![0; length];
    read(&mut data)?;
    let result: Result<Workbook, String> =
        serde_json::from_slice(&data).context("Invalid spreadsheet decoder response")?;
    let book = result.map_err(anyhow::Error::msg)?;
    ensure!(
        !book.sheets.is_empty() && book.sheets.len() <= 1000,
        "Invalid spreadsheet sheet count"
    );
    Ok(Loaded {
        book: Arc::new(book),
        _lease: lease,
    })
}

/// Internal decoder entry point; returns before GUI or project initialization.
pub fn coordinator(path: &Path) -> Result<()> {
    coordinator_for(path, None)
}

/// Internal CSV decoder entry point; no project or GUI is initialized.
pub fn coordinator_csv(path: &Path, options: delimited::Options) -> Result<()> {
    coordinator_for(path, Some(options))
}

fn coordinator_for(path: &Path, options: Option<delimited::Options>) -> Result<()> {
    let result = std::panic::catch_unwind(|| {
        std::fs::read(path)
            .context("Cannot read spreadsheet snapshot")
            .and_then(|bytes| match options {
                Some(options) => delimited::parse(&bytes, options),
                None => parse(bytes),
            })
    })
    .unwrap_or_else(|_| {
        Err(anyhow::anyhow!(
            "Spreadsheet decoder failed; this file may be corrupt"
        ))
    })
    .map_err(|error| format!("{error:#}"));
    let data = serde_json::to_vec(&result)?;
    ensure!(
        data.len() <= MAX_RESULT,
        "Spreadsheet preview exceeds its memory allowance"
    );
    let mut output = std::io::stdout().lock();
    output.write_all(&(data.len() as u64).to_be_bytes())?;
    output.write_all(&data)?;
    output.flush()?;
    Ok(())
}
