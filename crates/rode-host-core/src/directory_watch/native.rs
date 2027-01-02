//! Kernel event backend; unsupported or network filesystems retain the stat fallback.
use super::*;
#[cfg(target_os = "linux")]
use std::{
    ffi::CString,
    os::fd::{FromRawFd, OwnedFd},
};

pub(super) struct Notifications {
    #[cfg(target_os = "linux")]
    fd: Option<OwnedFd>,
    paths: BTreeMap<i32, BTreeSet<String>>,
}
impl Notifications {
    pub fn new(enabled: bool) -> Self {
        #[cfg(target_os = "linux")]
        let fd = if enabled {
            let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
            (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
        } else {
            None
        };
        #[cfg(not(target_os = "linux"))]
        let _ = enabled;
        Self {
            #[cfg(target_os = "linux")]
            fd,
            paths: BTreeMap::new(),
        }
    }
    pub fn fd(&self) -> i32 {
        #[cfg(target_os = "linux")]
        if let Some(fd) = &self.fd {
            return fd.as_raw_fd();
        }
        -1
    }
    pub fn add(&mut self, path: &str, directory: &File) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(fd) = &self.fd {
            let captured =
                CString::new(format!("/proc/self/fd/{}", directory.as_raw_fd())).unwrap();
            let mask = libc::IN_CREATE
                | libc::IN_DELETE
                | libc::IN_MOVED_FROM
                | libc::IN_MOVED_TO
                | libc::IN_ATTRIB
                | libc::IN_DELETE_SELF
                | libc::IN_MOVE_SELF
                | libc::IN_ONLYDIR;
            let wd = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), captured.as_ptr(), mask) };
            if wd >= 0 {
                self.paths.entry(wd).or_default().insert(path.into());
                let mut fs = std::mem::MaybeUninit::<libc::statfs>::uninit();
                if unsafe { libc::fstatfs(directory.as_raw_fd(), fs.as_mut_ptr()) } == 0 {
                    // NFS/FUSE/SMB changes from another client may never reach inotify.
                    return matches!(
                        unsafe { fs.assume_init() }.f_type as u64,
                        0xef53
                            | 0x0102_1994
                            | 0x9123_683e
                            | 0x5846_5342
                            | 0x794c_7630
                            | 0xf2f5_2010
                    );
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (path, directory);
        false
    }
    pub fn read(&mut self) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
        let mut changed = BTreeSet::new();
        let mut invalid = BTreeSet::new();
        #[cfg(target_os = "linux")]
        if let Some(fd) = &self.fd {
            let mut bytes = [0u8; 64 * 1024];
            // Return to the debounce/control loop even during a continuous
            // producer burst; notification traffic must not starve shutdown.
            for _ in 0..16 {
                let n =
                    unsafe { libc::read(fd.as_raw_fd(), bytes.as_mut_ptr().cast(), bytes.len()) };
                if n < 0 {
                    let error = std::io::Error::last_os_error();
                    if error.kind() == std::io::ErrorKind::WouldBlock {
                        break;
                    }
                    if error.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(error.into());
                }
                if n == 0 {
                    break;
                }
                let mut offset = 0;
                while offset + std::mem::size_of::<libc::inotify_event>() <= n as usize {
                    let event = unsafe {
                        std::ptr::read_unaligned(
                            bytes.as_ptr().add(offset).cast::<libc::inotify_event>(),
                        )
                    };
                    offset += std::mem::size_of::<libc::inotify_event>() + event.len as usize;
                    if event.mask & libc::IN_Q_OVERFLOW != 0 {
                        changed.extend(self.paths.values().flatten().cloned());
                    }
                    if let Some(paths) = self.paths.get(&event.wd) {
                        changed.extend(paths.iter().cloned());
                        if event.mask
                            & (libc::IN_IGNORED | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF)
                            != 0
                        {
                            invalid.extend(paths.iter().cloned());
                        }
                    }
                }
            }
        }
        Ok((changed, invalid))
    }
}
