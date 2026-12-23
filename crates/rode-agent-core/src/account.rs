//! Credential-free account status shared by metadata discovery and live views.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Backend-reported authentication state, separate from connection readiness.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// The backend reports configured credentials; their validity is not guaranteed.
    SignedIn,
    /// The backend requires missing, expired or rejected credentials.
    Required,
    /// The configured provider does not require account authentication.
    NotRequired,
    /// No reliable status was reported, or this backend cannot report one.
    #[default]
    #[serde(other)]
    Unknown,
}

impl Status {
    /// Compact account label, independent of the current turn's status.
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Account status unknown",
            Self::SignedIn => "Signed in",
            Self::Required => "Sign-in required",
            Self::NotRequired => "Sign-in not required",
        }
    }

    pub(crate) fn codex(result: &Value) -> Self {
        if result["account"].is_object() {
            Self::SignedIn
        } else {
            match result["requiresOpenaiAuth"].as_bool() {
                Some(true) => Self::Required,
                Some(false) => Self::NotRequired,
                None => Self::Unknown,
            }
        }
    }

    pub(crate) fn acp(result: &Value) -> Self {
        match result["state"].as_str() {
            Some("authenticated") => Self::SignedIn,
            Some("unauthenticated") => Self::Required,
            Some("not_required") => Self::NotRequired,
            _ => Self::Unknown,
        }
    }
}

/// ACP v1 gates the read-only auth/status method and its notifications on this marker.
pub(crate) fn acp_supported(result: &Value) -> bool {
    result["agentCapabilities"]["auth"]["status"].is_object()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn account_names_and_authentication_methods_do_not_imply_a_login() {
        for value in [
            json!({}),
            json!({"accounts":[{"label":"Account"}]}),
            json!({"state":"future_state"}),
        ] {
            assert_eq!(Status::acp(&value), Status::Unknown);
        }
        assert_eq!(Status::codex(&json!({})), Status::Unknown);
        for (state, expected) in [
            ("authenticated", Status::SignedIn),
            ("unauthenticated", Status::Required),
            ("not_required", Status::NotRequired),
            ("unknown", Status::Unknown),
        ] {
            assert_eq!(Status::acp(&json!({"state":state})), expected);
        }
        assert!(!acp_supported(&json!({"authMethods":[{"id":"login"}]})));
        assert!(!acp_supported(
            &json!({"agentCapabilities":{"auth":{"status":null}}})
        ));
        assert!(acp_supported(
            &json!({"agentCapabilities":{"auth":{"status":{}}}})
        ));
    }
}
