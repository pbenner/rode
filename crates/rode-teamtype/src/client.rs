//! Bounded JSON-line to Teamtype Content-Length framing adapter.
//! File checkpoints run on the same captured project host and sandbox as the client.
use anyhow::{Context, Result, ensure};
use rode_extension_api::collaboration::{MESSAGE_LIMIT, TEXT_LIMIT};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
};

/// Read exactly one bounded LSP-style frame; EOF is accepted only between frames.
pub fn read_frame(reader: &mut impl BufRead) -> Result<Option<Value>> {
    let mut length = None;
    let mut headers = 0;
    loop {
        let mut line = Vec::new();
        let count = Read::take(&mut *reader, 8193).read_until(b'\n', &mut line)?;
        if count == 0 && headers == 0 {
            return Ok(None);
        }
        ensure!(
            count > 0 && count <= 8192 && line.ends_with(b"\n"),
            "Incomplete or oversized Teamtype header"
        );
        headers += count;
        ensure!(headers <= 8192, "Teamtype headers exceed 8 KiB");
        if line == b"\r\n" || line == b"\n" {
            break;
        }
        let line = std::str::from_utf8(&line)?;
        let (key, value) = line
            .trim_end()
            .split_once(':')
            .context("Malformed Teamtype header")?;
        if key.eq_ignore_ascii_case("Content-Length") {
            ensure!(length.is_none(), "Duplicate Content-Length");
            length = Some(value.trim().parse::<usize>()?);
        }
    }
    let length = length.context("Missing Content-Length")?;
    ensure!(
        length > 0 && length <= MESSAGE_LIMIT,
        "Teamtype frame exceeds 8 MiB"
    );
    let mut bytes = vec![0; length];
    reader
        .read_exact(&mut bytes)
        .context("Truncated Teamtype frame")?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}
/// Write a single canonical framed request.
pub fn write_frame(writer: &mut impl Write, value: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(
        bytes.len() <= MESSAGE_LIMIT,
        "Teamtype request exceeds 8 MiB"
    );
    write!(writer, "Content-Length: {}\r\n\r\n", bytes.len())?;
    writer.write_all(&bytes)?;
    writer.flush()?;
    Ok(())
}
fn line(reader: &mut impl BufRead) -> Result<Option<Value>> {
    let mut bytes = Vec::new();
    let count =
        Read::take(&mut *reader, (MESSAGE_LIMIT + 1) as u64).read_until(b'\n', &mut bytes)?;
    if count == 0 {
        return Ok(None);
    }
    ensure!(
        count <= MESSAGE_LIMIT && bytes.ends_with(b"\n"),
        "Incomplete or oversized collaboration message"
    );
    Ok(Some(serde_json::from_slice(&bytes)?))
}
fn output(writer: &Arc<Mutex<std::io::Stdout>>, message: &Value) -> Result<()> {
    let mut writer = writer
        .lock()
        .map_err(|_| anyhow::anyhow!("Provider output lock failed"))?;
    serde_json::to_writer(&mut *writer, message)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}
/// File URIs cannot move the provider outside its captured canonical project.
pub fn source_path(root: &Path, uri: &str) -> Result<PathBuf> {
    ensure!(uri.len() <= 16 * 1024, "File URI is too long");
    let path = url::Url::parse(uri)?
        .to_file_path()
        .map_err(|_| anyhow::anyhow!("Use an absolute local file URI"))?;
    ensure!(
        path.starts_with(root),
        "Collaboration path is outside this project"
    );
    let canonical = path
        .canonicalize()
        .context("Cannot resolve collaborative file")?;
    ensure!(
        canonical.starts_with(root) && canonical.is_file(),
        "Collaborative file escapes this project or is not a regular file"
    );
    Ok(canonical)
}
/// Read one exact bounded on-disk snapshot. The editor decides which version it acknowledges.
fn checkpoint(root: &Path, uri: &str) -> Result<Value> {
    let path = source_path(root, uri)?;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take((TEXT_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= TEXT_LIMIT,
        "Collaborative source exceeds 1 MiB"
    );
    let revision = format!("{:x}", Sha256::digest(&bytes));
    Ok(json!({"uri":uri,"content":String::from_utf8(bytes)?,"revision":revision}))
}
struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
/// Connect to an explicitly started daemon; never auto-start or download one.
pub fn run() -> Result<()> {
    let root = std::env::current_dir()?.canonicalize()?;
    let mut input = BufReader::new(std::io::stdin());
    let initialize = line(&mut input)?.context("Missing collaboration initialize request")?;
    ensure!(
        initialize["jsonrpc"] == "2.0" && initialize["method"] == "initialize",
        "Initialize collaboration before opening files"
    );
    let settings: BTreeMap<String, Value> =
        serde_json::from_value(initialize["params"]["settings"].clone())?;
    let program = super::executable(&settings)?;
    let mut child = OwnedChild(Command::new(program).arg("client").current_dir(&root)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()
        .context("Cannot start Teamtype client. Install Teamtype on this project host, then start or join a sharing session before connecting")?);
    let mut stdin = child.0.stdin.take().context("Missing Teamtype stdin")?;
    let stdout = child.0.stdout.take().context("Missing Teamtype stdout")?;
    let writer = Arc::new(Mutex::new(std::io::stdout()));
    let replies = writer.clone();
    std::thread::spawn(move || {
        let result = (|| -> Result<()> {
            let mut reader = BufReader::new(stdout);
            while let Some(message) = read_frame(&mut reader)? {
                output(&replies, &message)?;
            }
            anyhow::bail!(
                "Teamtype client disconnected. Start or join a daemon in this project, then reconnect the editor"
            )
        })();
        if let Err(error) = result {
            let _ = output(
                &replies,
                &json!({"jsonrpc":"2.0","method":"provider.error","params":{"message":error.to_string()}}),
            );
        }
    });
    output(
        &writer,
        &json!({"jsonrpc":"2.0","id":initialize["id"],"result":{"auto_save":true}}),
    )?;
    let mut open = HashSet::new();
    while let Some(message) = line(&mut input)? {
        ensure!(
            message["jsonrpc"] == "2.0",
            "Unsupported collaboration envelope"
        );
        let method = message["method"]
            .as_str()
            .context("Missing collaboration method")?;
        let uri = message["params"]["uri"]
            .as_str()
            .context("Missing file URI")?;
        if method == "checkpoint" {
            let result = (|| {
                ensure!(open.contains(uri), "File is not open in collaboration");
                checkpoint(&root, uri)
            })();
            let response = match result {
                Ok(result) => json!({"jsonrpc":"2.0","id":message["id"],"result":result}),
                Err(error) => {
                    json!({"jsonrpc":"2.0","id":message["id"],"error":{"code":-32000,"message":error.to_string()}})
                }
            };
            output(&writer, &response)?;
            continue;
        }
        ensure!(
            matches!(method, "open" | "close" | "edit" | "cursor"),
            "Unknown collaboration method"
        );
        if method != "close" {
            let path = source_path(&root, uri)?;
            if matches!(method, "open" | "edit") {
                // A local daemon may have been started with broader rights.
                // Its socket must not turn a read-only project path writable.
                std::fs::OpenOptions::new().write(true).open(path).context(
                    "The project policy does not permit writing this collaborative file",
                )?;
            }
        }
        if method == "open" {
            ensure!(
                open.len() < 32 || open.contains(uri),
                "At most 32 collaborative documents may be open"
            );
            ensure!(
                message["params"]["content"]
                    .as_str()
                    .is_some_and(|s| s.len() <= TEXT_LIMIT),
                "Collaborative source exceeds 1 MiB"
            );
            open.insert(uri.to_string());
        } else {
            ensure!(open.contains(uri), "File was not opened in collaboration");
            if method == "close" {
                open.remove(uri);
            }
        }
        write_frame(&mut stdin, &message)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_frames_roundtrip_and_bad_lengths_fail_closed() {
        let value = json!({"jsonrpc":"2.0","method":"edit","params":{"text":"😀 λ"}});
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &value).unwrap();
        assert_eq!(
            read_frame(&mut std::io::Cursor::new(bytes)).unwrap(),
            Some(value)
        );
        for invalid in [
            "Content-Length: 1\r\nContent-Length: 1\r\n\r\n{}",
            "Content-Length: 999999999\r\n\r\n",
            "Content-Length: 20\r\n\r\n{}",
            "Content-Length: 2",
        ] {
            assert!(read_frame(&mut std::io::Cursor::new(invalid)).is_err());
        }
    }
    #[test]
    fn checkpoints_reject_symlink_and_parent_escapes() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::NamedTempFile::new().unwrap();
        let linked = root.path().join("linked.txt");
        std::os::unix::fs::symlink(other.path(), &linked).unwrap();
        assert!(
            source_path(
                root.path(),
                url::Url::from_file_path(linked).unwrap().as_str()
            )
            .is_err()
        );
        assert!(
            source_path(
                root.path(),
                url::Url::from_file_path(other.path()).unwrap().as_str()
            )
            .is_err()
        );
        let path = root.path().join("λ.txt");
        std::fs::write(&path, "hello 😀").unwrap();
        let value = checkpoint(
            root.path(),
            url::Url::from_file_path(path).unwrap().as_str(),
        )
        .unwrap();
        assert_eq!(value["content"], "hello 😀");
        assert_eq!(value["revision"].as_str().unwrap().len(), 64);
    }
}
