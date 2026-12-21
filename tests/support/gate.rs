//! Hold fixture work until its observer has acknowledged the state under test.
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
};

/// A bounded one-byte FIFO release and Python code that waits for that release.
/// Keep both FIFO ends owned so publishing readiness never races its open().
pub fn python(root: &Path, name: &str) -> (File, String) {
    let path = root.join(name);
    let name = CString::new(path.as_os_str().as_bytes()).unwrap();
    assert_eq!(
        unsafe { libc::mkfifo(name.as_ptr(), 0o600) },
        0,
        "Create fixture gate: {}",
        std::io::Error::last_os_error()
    );
    let release = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&path)
        .unwrap();
    (
        release,
        format!(
            "assert open({}, 'rb', buffering=0).read(1) == b'!'",
            serde_json::to_string(path.to_str().unwrap()).unwrap()
        ),
    )
}
