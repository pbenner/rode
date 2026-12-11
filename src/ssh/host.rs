//! Stable host/account identity for settings shared across projects.
use super::Profile;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// Computer/account on which saved paths and host-level settings apply.
/// Desktop routing, project folders and transport choices do not change it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Host {
    /// A local service on this named computer.
    Local {
        /// Hostname prevents shared desktop preferences crossing local machines.
        hostname: String,
    },
    /// An authenticated SSH destination, retaining its original configuration identity.
    Ssh {
        /// Original hostname or SSH configuration alias, without an embedded user.
        host: String,
        /// Explicit login; empty retains SSH configuration's default.
        user: String,
        /// Original port override; empty retains SSH configuration's default.
        port: String,
        /// Desktop configuration file used to interpret the alias.
        config: String,
    },
}
impl Host {
    /// Capture host identity without connecting, reading SSH files or resolving aliases.
    pub fn for_profile(profile: Option<&Profile>) -> Self {
        match profile {
            None => Self::Local {
                hostname: rode_session::tunnels::local_hostname().unwrap_or_default(),
            },
            Some(profile) => {
                let (embedded_user, host) =
                    profile.host.rsplit_once('@').unwrap_or(("", &profile.host));
                Self::Ssh {
                    host: host.into(),
                    user: if profile.user.is_empty() {
                        embedded_user
                    } else {
                        &profile.user
                    }
                    .into(),
                    port: profile.port.clone(),
                    config: profile.config.clone(),
                }
            }
        }
    }

    /// Host/account label used to explain where saved settings can be reopened.
    pub fn label(&self) -> String {
        match self {
            Self::Local { hostname } => format!("Local · {hostname}"),
            Self::Ssh {
                host,
                user,
                port,
                config,
            } => {
                let host = if host.contains(':') && !host.starts_with('[') {
                    format!("[{host}]")
                } else {
                    host.clone()
                };
                format!(
                    "SSH · {}{host}{}{}",
                    if user.is_empty() {
                        String::new()
                    } else {
                        format!("{user}@")
                    },
                    if port.is_empty() {
                        String::new()
                    } else {
                        format!(":{port}")
                    },
                    if config.is_empty() {
                        String::new()
                    } else {
                        format!(" · {config}")
                    }
                )
            }
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let fields = match self {
            Self::Local { hostname } => {
                ensure!(
                    !hostname.is_empty(),
                    "Cannot save host settings without this computer's hostname"
                );
                vec![hostname]
            }
            Self::Ssh {
                host,
                user,
                port,
                config,
            } => {
                ensure!(
                    !host.is_empty(),
                    "Saved settings are missing their SSH host"
                );
                ensure!(
                    port.is_empty() || port.parse::<u16>().is_ok_and(|port| port > 0),
                    "Invalid saved host port"
                );
                vec![host, user, port, config]
            }
        };
        ensure!(
            fields
                .iter()
                .all(|value| value.len() <= 4096 && !value.chars().any(char::is_control)),
            "Invalid saved host"
        );
        Ok(())
    }
}
