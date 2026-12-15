//! A service-owned stderr drain. Rotation never depends on a desktop remaining
//! alive, and descendants cannot retain a descriptor to a superseded log inode.
use anyhow::Result;
use rode_host_core::locking::{PrivateFile, open_private};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::{Path, PathBuf},
};

const LIMIT: u64 = 1024 * 1024;
struct Log {
    _directory: File,
    root: PathBuf,
    file: File,
    bytes: u64,
}
impl Log {
    fn open(root: &Path) -> Result<Self> {
        let directory = rode_host_core::locking::open_directory(root)?;
        let root = crate::runtime_directory::runtime_path(root, &directory);
        let mut file = open_private(&root.join("service.log"), PrivateFile::Append)?;
        trim(&mut file)?;
        match open_private(&root.join("service.log.1"), PrivateFile::Existing) {
            Ok(mut backup) => trim(&mut backup)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let bytes = file.metadata()?.len();
        Ok(Self {
            _directory: directory,
            root,
            file,
            bytes,
        })
    }
    fn rotate(&mut self) -> std::io::Result<()> {
        // Validate existing leaves before replacement. The parent is pinned by
        // serve's open runtime descriptor, and the singleton service owns writes.
        match open_private(&self.root.join("service.log.1"), PrivateFile::Existing) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        fs::rename(
            self.root.join("service.log"),
            self.root.join("service.log.1"),
        )?;
        self.file = open_private(&self.root.join("service.log"), PrivateFile::New)?;
        self.bytes = 0;
        Ok(())
    }
    fn append(&mut self, mut bytes: &[u8]) -> std::io::Result<()> {
        while !bytes.is_empty() {
            if self.bytes >= LIMIT {
                self.rotate()?;
            }
            let count = bytes.len().min((LIMIT - self.bytes) as usize);
            self.file.write_all(&bytes[..count])?;
            self.bytes += count as u64;
            bytes = &bytes[count..];
        }
        Ok(())
    }
}
fn trim(file: &mut File) -> std::io::Result<()> {
    if file.metadata()?.len() > LIMIT {
        file.seek(SeekFrom::End(-(LIMIT as i64)))?;
        let mut tail = Vec::new();
        file.take(LIMIT).read_to_end(&mut tail)?;
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&tail)?;
    }
    Ok(())
}

/// Install after taking the singleton service lock and before launching workers.
/// Logging failures after startup discard diagnostics rather than ending jobs.
pub(super) fn install(root: &Path) -> Result<()> {
    let mut log = Log::open(root)?;
    let (mut reader, writer) = UnixStream::pair()?;
    std::thread::Builder::new()
        .name("service-log".into())
        .spawn(move || {
            let mut bytes = [0; 8192];
            let mut writable = true;
            loop {
                match reader.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(count) => {
                        if writable {
                            writable = log.append(&bytes[..count]).is_ok();
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        })?;
    anyhow::ensure!(
        unsafe { libc::dup2(writer.as_raw_fd(), libc::STDERR_FILENO) } >= 0,
        "Cannot connect bounded service diagnostics: {}",
        std::io::Error::last_os_error()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn bursts_and_restarts_keep_only_two_bounded_files_and_the_latest_tail() {
        let root = tempfile::tempdir().unwrap();
        let mut log = Log::open(root.path()).unwrap();
        log.append(&vec![b'a'; (LIMIT * 4 + 17) as usize]).unwrap();
        log.append(b"latest diagnostic").unwrap();
        assert_eq!(
            fs::metadata(root.path().join("service.log.1"))
                .unwrap()
                .len(),
            LIMIT
        );
        assert_eq!(
            fs::read(root.path().join("service.log")).unwrap(),
            [vec![b'a'; 17], b"latest diagnostic".to_vec()].concat()
        );
        drop(log);
        let mut log = Log::open(root.path()).unwrap();
        log.append(b" after restart").unwrap();
        assert!(
            fs::read_to_string(root.path().join("service.log"))
                .unwrap()
                .ends_with("latest diagnostic after restart")
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }

    #[test]
    fn oversized_legacy_logs_are_trimmed_and_unsafe_backups_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        for name in ["service.log", "service.log.1"] {
            let mut file = open_private(&root.path().join(name), PrivateFile::New).unwrap();
            file.write_all(&vec![b'z'; (LIMIT * 2) as usize]).unwrap();
        }
        drop(Log::open(root.path()).unwrap());
        for name in ["service.log", "service.log.1"] {
            assert_eq!(fs::metadata(root.path().join(name)).unwrap().len(), LIMIT);
        }
        let outside = root.path().join("outside");
        fs::write(&outside, "keep").unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o600)).unwrap();
        fs::remove_file(root.path().join("service.log.1")).unwrap();
        symlink(&outside, root.path().join("service.log.1")).unwrap();
        assert!(Log::open(root.path()).is_err());
        assert_eq!(fs::read_to_string(outside).unwrap(), "keep");
    }
}
