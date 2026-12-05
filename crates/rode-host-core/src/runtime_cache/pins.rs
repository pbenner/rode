//! Runtime release pins shared by desktop selection and host cache deployment.
//!
//! Deserialize metadata, then validate versions and targets before deriving a
//! pathname or trusting an upload size. The main executable comes first and
//! helpers follow in sorted filename order. Every cache key covers that complete
//! ordered artifact metadata, including targets with only a main executable.
//! Filesystem ownership, notice-name policies, downloads and publication belong
//! to the calling desktop installer or host cache, not to these data types.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_EXECUTABLE_SIZE: u64 = 512 * 1024 * 1024;

/// Supported managed runtimes. Omitted metadata retains the original Codex wire format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Codex app-server and its native helpers.
    #[default]
    Codex,
    /// Claude Code with its adjacent ACP adapter.
    Claude,
}

impl Kind {
    /// Stable directory and metadata identifier.
    pub fn id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
        }
    }
    /// Human-readable runtime name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
        }
    }
    /// Entry point used by the agent protocol.
    pub fn program(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude-agent-acp",
        }
    }
    /// Explicit local bundle override.
    pub fn bundle_env(self) -> &'static str {
        match self {
            Self::Codex => "RODE_CODEX_BUNDLE",
            Self::Claude => "RODE_CLAUDE_BUNDLE",
        }
    }
    /// Host deployment cache override.
    pub fn cache_env(self) -> &'static str {
        match self {
            Self::Codex => "RODE_CODEX_CACHE",
            Self::Claude => "RODE_CLAUDE_CACHE",
        }
    }
    /// Resolve the reserved process-launch marker, never a project executable.
    pub fn from_marker(marker: &str) -> Option<Self> {
        match marker {
            "@rode/codex" => Some(Self::Codex),
            "@rode/claude" => Some(Self::Claude),
            _ => None,
        }
    }
}

/// Expected byte count and SHA-256 for one auxiliary runtime executable.
#[derive(Deserialize)]
pub struct Artifact {
    /// Exact executable length, from 1 byte through 512 MiB after validation.
    pub size: u64,
    /// Lowercase hexadecimal SHA-256 digest, checked before cache publication.
    pub sha256: String,
}

/// Main executable and optional helpers for one runtime architecture.
/// Deserialization does not validate pins; callers must use [`Self::validate`].
#[derive(Deserialize)]
pub struct Target {
    /// Exact main executable length, from 1 byte through 512 MiB after validation.
    pub size: u64,
    /// Lowercase hexadecimal SHA-256 digest of the main executable.
    pub sha256: String,
    /// Auxiliary executables keyed by their allowed runtime filenames.
    #[serde(default)]
    pub helpers: BTreeMap<String, Artifact>,
}

impl Target {
    /// Check executable sizes, digests, helper count and allowed helper names.
    /// This validates metadata, not the content or provenance of an executable.
    pub fn validate(&self, runtime: Kind) -> Result<()> {
        ensure!(
            (1..=MAX_EXECUTABLE_SIZE).contains(&self.size) && valid_sha256(&self.sha256),
            "Invalid runtime executable pin"
        );
        ensure!(
            self.helpers.len() <= 8,
            "Too many runtime helper executables"
        );
        for (name, pin) in &self.helpers {
            ensure!(
                (match runtime {
                    Kind::Codex =>
                        matches!(name.as_str(), "codex-code-mode-host" | "codex-exec-server"),
                    Kind::Claude => name == "claude",
                }) && (1..=MAX_EXECUTABLE_SIZE).contains(&pin.size)
                    && valid_sha256(&pin.sha256),
                "Invalid runtime helper pin"
            );
        }
        ensure!(
            runtime != Kind::Claude || self.helpers.contains_key("claude"),
            "Claude runtime requires the adjacent Claude Code executable"
        );
        Ok(())
    }

    /// List transfer members as `(filename, exact bytes, SHA-256)` in wire order.
    /// The main executable is first; helpers follow sorted by filename.
    pub fn artifacts(&self, runtime: Kind) -> Vec<(&str, u64, &str)> {
        std::iter::once((runtime.program(), self.size, self.sha256.as_str()))
            .chain(
                self.helpers
                    .iter()
                    .map(|(name, pin)| (name.as_str(), pin.size, pin.sha256.as_str())),
            )
            .collect()
    }

    /// Derive the immutable directory key for a previously validated target.
    /// Hash ordered artifact metadata so changes to any member select a new cache.
    pub fn cache_key(&self, runtime: Kind) -> Result<String> {
        Ok(crate::files::digest(&serde_json::to_vec(
            &self.artifacts(runtime),
        )?))
    }
}

/// Required license/notice content shipped with a runtime release.
#[derive(Deserialize)]
pub struct Notice {
    /// Runtime-relative filename; each caller applies its supported name policy.
    pub file: String,
    /// Expected lowercase hexadecimal SHA-256 digest of the notice bytes.
    pub sha256: String,
}

/// Whether a pin is exactly 64 lowercase hexadecimal SHA-256 characters.
pub fn valid_sha256(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Require a bounded, path-safe runtime version beginning with an ASCII digit.
/// Versions contain at most 64 ASCII alphanumeric characters or `.`, `+`, `-`.
pub fn validate_version(version: &str) -> Result<()> {
    ensure!(
        !version.is_empty()
            && version.len() <= 64
            && version.as_bytes()[0].is_ascii_digit()
            && version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b)),
        "Invalid runtime version"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target(helpers: bool) -> Target {
        let helpers = if helpers {
            json!({
                "codex-exec-server": {"size":3,"sha256":"c".repeat(64)},
                "codex-code-mode-host": {"size":2,"sha256":"b".repeat(64)},
            })
        } else {
            json!({})
        };
        serde_json::from_value(json!({"size":1,"sha256":"a".repeat(64),"helpers":helpers})).unwrap()
    }

    #[test]
    fn cache_identity_covers_metadata_and_ordered_single_and_multi_executable_paths() {
        let mut single = target(false);
        single.validate(Kind::Codex).unwrap();
        let single_key = single.cache_key(Kind::Codex).unwrap();
        assert_ne!(single_key, single.sha256);
        assert_eq!(single_key, target(false).cache_key(Kind::Codex).unwrap());
        single.size += 1;
        assert_ne!(single_key, single.cache_key(Kind::Codex).unwrap());
        let mut multiple = target(true);
        multiple.validate(Kind::Codex).unwrap();
        assert_eq!(
            multiple
                .artifacts(Kind::Codex)
                .iter()
                .map(|(name, _, _)| *name)
                .collect::<Vec<_>>(),
            ["codex", "codex-code-mode-host", "codex-exec-server"]
        );
        // Desktop and helper must derive the same key from the same metadata.
        assert_eq!(
            multiple.cache_key(Kind::Codex).unwrap(),
            "e0e15a0cdf1000dbff809ae7c512dc2dc1a013f08380a1cb1c446335fb2474ef"
        );
        multiple.helpers.get_mut("codex-exec-server").unwrap().size = 4;
        assert_ne!(
            multiple.cache_key(Kind::Codex).unwrap(),
            target(true).cache_key(Kind::Codex).unwrap()
        );
    }

    #[test]
    fn pins_and_versions_reject_invalid_paths_sizes_and_digests() {
        for size in [0, MAX_EXECUTABLE_SIZE + 1] {
            let mut pin = target(false);
            pin.size = size;
            assert!(pin.validate(Kind::Codex).is_err());
        }
        for hash in ["a".repeat(63), "A".repeat(64), "g".repeat(64)] {
            let mut pin = target(false);
            pin.sha256 = hash;
            assert!(pin.validate(Kind::Codex).is_err());
        }
        for name in ["../helper", "arbitrary-helper", "codex"] {
            let mut pin = target(true);
            let helper = pin.helpers.remove("codex-exec-server").unwrap();
            pin.helpers.insert(name.into(), helper);
            assert!(pin.validate(Kind::Codex).is_err());
        }
        let mut pin = target(true);
        pin.helpers.get_mut("codex-exec-server").unwrap().size = 0;
        assert!(pin.validate(Kind::Codex).is_err());
        for version in ["", "../1", "1/2", "1\\2", "v1", "1\0"] {
            assert!(validate_version(version).is_err(), "{version:?}");
        }
        validate_version("0.166.0-rc.1+build").unwrap();
    }
}
