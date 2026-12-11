//! Host-bound, reusable reverse-tunnel settings stored in desktop preferences.
//! Records contain paths and public relay-key pins, never private key material.
use anyhow::{Context, Result, ensure};
use rode_session::tunnels::Spec;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// Structured preference map, merged by record and field across editor windows.
pub const STORAGE_KEY: &str = "tunnel_profiles";

pub use super::Host;

/// One saved setup; loading it changes a draft and never starts a tunnel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    /// Host that owns the tunnel and its credential paths.
    pub host: Host,
    /// Tunnel settings, including any explicitly verified relay public key.
    pub spec: Spec,
    /// Optional desktop return-route alias/jump chain.
    #[serde(default)]
    pub relay_jump: String,
}

/// Stable record IDs allow renames without replacing another saved setup.
pub type Profiles = BTreeMap<String, Saved>;

/// Validate bounded saved data before loading or publishing a preference edit.
pub fn decode(text: &str) -> Result<Profiles> {
    ensure!(text.len() <= 1024 * 1024, "Saved tunnels exceed 1 MiB");
    let profiles: Profiles =
        serde_json::from_str(text).context("Invalid saved tunnels; existing data was preserved")?;
    ensure!(
        profiles.len() <= 128,
        "At most 128 saved tunnels are supported"
    );
    let mut names = HashSet::new();
    for (id, profile) in &profiles {
        ensure!(
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
            "Invalid saved tunnel ID"
        );
        profile.host.validate()?;
        profile.spec.validate()?;
        ensure!(
            profile.relay_jump.len() <= 4096
                && !profile
                    .relay_jump
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace()),
            "Invalid saved tunnel return route"
        );
        ensure!(
            names.insert((&profile.host, &profile.spec.name)),
            "A tunnel named {:?} is already saved for {}",
            profile.spec.name,
            profile.host.label()
        );
    }
    Ok(profiles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::Profile;

    #[test]
    fn host_binding_survives_project_and_transport_changes_but_keeps_login_identity() {
        let profile = Profile {
            host: "researcher@compute".into(),
            port: "2222".into(),
            config: "~/.ssh/site-config".into(),
            ..Default::default()
        };
        let host = Host::for_profile(Some(&profile));
        let mut routed = profile.clone();
        routed.host = "compute".into();
        routed.user = "researcher".into();
        routed.name = "Compute through relay".into();
        routed.root = "/different/project".into();
        routed.backend = super::super::Backend::OpenSsh;
        routed.jump = "relay.example.org".into();
        routed.tunnel = Some(Box::new(super::super::TunnelRoute {
            port: 22022,
            host_key_alias: "[compute]:2222".into(),
        }));
        assert_eq!(Host::for_profile(Some(&routed)), host);
        assert_ne!(Host::for_profile(None), host);
        assert_eq!(
            host.label(),
            "SSH · researcher@compute:2222 · ~/.ssh/site-config"
        );
        routed.user = "other-account".into();
        assert_ne!(Host::for_profile(Some(&routed)), host);
    }
}
