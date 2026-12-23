//! Explicit Codex model-cache expiration, inside the agent's existing host policy.
//!
//! `model/list` can reuse a fresh disk cache even after restarting app-server.
//! Preserve the complete catalogue data and expire only its timestamp;
//! Codex retains ownership of authentication, fetching and catalogue publication.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::Path,
};

/// Internal process marker, resolved before the configured Codex executable.
pub const MARKER: &str = "@rode/codex-models-refresh";
/// Early helper entry point, always launched under the captured execution prefix.
pub const FLAG: &str = "--codex-models-refresh";

fn expire(home: &Path) -> Result<()> {
    let path = home.join("models_cache.json");
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).context("Cannot open Codex's model cache for refresh"),
    };
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o022 == 0,
        "Codex's model cache must be a regular file owned by this user and protected from other users' writes"
    );
    crate::paths::trusted_ancestors(home)?;
    let mut bytes = vec![];
    file.take(crate::persistence::LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= crate::persistence::LIMIT,
        "Codex's model cache exceeds its size limit"
    );
    let mut cache: Value =
        serde_json::from_slice(&bytes).context("Cannot parse Codex's model cache")?;
    ensure!(
        cache["fetched_at"].is_string() && cache["models"].is_array(),
        "Unrecognized Codex model-cache format"
    );
    cache["fetched_at"] = "1970-01-01T00:00:00Z".into();
    crate::persistence::replace(&path, &serde_json::to_vec(&cache)?, true)
        .context("Cannot expire Codex's model cache within the current sandbox policy")
}

/// Expire only model metadata, then replace this wrapper with the selected Codex.
/// No credential, configuration, history or conversation file is read or changed.
pub fn launch(args: &[String]) -> Result<()> {
    let (home, args) = args.split_first().context("Missing Codex home directory")?;
    ensure!(
        home.len() <= 4096 && !home.contains('\0') && Path::new(home).is_absolute(),
        "Invalid Codex home directory"
    );
    let (program, arguments) = args.split_first().context("Missing Codex executable")?;
    expire(Path::new(home))?;
    Err(std::process::Command::new(program).args(arguments).exec())
        .context("Cannot start Codex after refreshing its model cache")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::symlink;

    #[test]
    fn expiration_preserves_models_identity_and_every_other_file() {
        let home = tempfile::tempdir().unwrap();
        let cache = home.path().join("models_cache.json");
        let before = json!({"fetched_at":"2099-01-01T00:00:00Z", "models":[{"slug":"a-model"}],
            "identity":{"account":"fixture"}, "client_version":"fixture", "etag":"fixture"});
        fs::write(&cache, serde_json::to_vec(&before).unwrap()).unwrap();
        for name in ["auth.json", "config.toml", "history.jsonl"] {
            fs::write(home.path().join(name), name).unwrap();
        }
        expire(home.path()).unwrap();
        let after: Value = serde_json::from_slice(&fs::read(&cache).unwrap()).unwrap();
        assert_ne!(after["fetched_at"], before["fetched_at"]);
        for key in ["models", "identity", "client_version", "etag"] {
            assert_eq!(after[key], before[key]);
        }
        for name in ["auth.json", "config.toml", "history.jsonl"] {
            assert_eq!(fs::read_to_string(home.path().join(name)).unwrap(), name);
        }
    }

    #[test]
    fn missing_caches_are_not_created_and_unrecognized_data_is_untouched() {
        let home = tempfile::tempdir().unwrap();
        expire(&home.path().join("missing")).unwrap();
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
        let cache = home.path().join("models_cache.json");
        for contents in ["invalid JSON", "{}", "{\"models\":[]}"] {
            fs::write(&cache, contents).unwrap();
            assert!(expire(home.path()).is_err());
            assert_eq!(fs::read_to_string(&cache).unwrap(), contents);
        }
    }

    #[test]
    fn redirected_and_nonregular_caches_are_rejected_without_touching_the_target() {
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("auth.json");
        fs::write(&target, "keep this file").unwrap();
        let cache = home.path().join("models_cache.json");
        symlink(&target, &cache).unwrap();
        assert!(expire(home.path()).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep this file");
        fs::remove_file(&cache).unwrap();
        let name = std::ffi::CString::new(cache.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(expire(home.path()).is_err());
        fs::remove_file(&cache).unwrap();
        fs::create_dir(&cache).unwrap();
        assert!(expire(home.path()).is_err());
    }
}
