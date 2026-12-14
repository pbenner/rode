//! Provider compatibility defaults and backend-advertised attachment limits.
//! Missing values remain unknown; token windows are never converted into byte
//! limits. Adapters populate only fields defined by their negotiated protocol.
use super::{Attachment, DOCUMENT_LIMIT, IMAGE_LIMIT, MAX_ATTACHMENTS, TOTAL_LIMIT};
use crate::Provider;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

const CODEX_VERSION: &str = "0.166.0";
const CLAUDE_ADAPTER_VERSION: &str = "0.115.0";
const COMPATIBLE_IMAGE_BYTES: usize = 5_000_000;

/// Limits actually supplied by a backend, retained with its live conversation.
/// Current ACP advertises image support; current Codex model metadata supplies
/// input modalities. Neither currently advertises the numeric fields below.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Advertised {
    /// Whether image input is supported; omitted means unknown.
    pub images: Option<bool>,
    /// Maximum UTF-8 bytes per document, before JSON escaping.
    pub document_bytes: Option<usize>,
    /// Maximum base64 bytes per image.
    pub image_bytes: Option<usize>,
    /// Maximum serialized attachment bytes per message.
    pub total_bytes: Option<usize>,
    /// Maximum number of attachments per message.
    pub files: Option<usize>,
}
impl Advertised {
    /// ACP v1 treats absent prompt capabilities as unsupported. It does not
    /// define numeric attachment limits, so those remain unknown.
    pub(crate) fn acp_initialize(result: &serde_json::Value) -> Self {
        Self {
            images: Some(
                result["agentCapabilities"]["promptCapabilities"]["image"]
                    .as_bool()
                    .unwrap_or(false),
            ),
            ..Default::default()
        }
    }
}

/// Why an effective limit applies. A fallback is not a backend-advertised fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// RODE's transport or decoded-memory ceiling.
    Rode,
    /// Compatibility default, reviewed for the bundled backend version.
    Compatibility,
    /// An explicit limit reported by the backend.
    Backend,
}

/// One effective limit and its origin, used for both admission and explanations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bound {
    /// Maximum allowed bytes or items, inclusive.
    pub maximum: usize,
    /// Authority imposing this limit.
    pub source: Source,
}

/// Provider-specific admission under independent, immutable RODE ceilings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    provider: Provider,
    advertised: Advertised,
}
impl Default for Policy {
    fn default() -> Self {
        Self::new(Provider::Codex)
    }
}
impl Policy {
    /// Resolve compatibility defaults before a backend process is started.
    pub fn new(provider: Provider) -> Self {
        Self {
            provider,
            advertised: Advertised::default(),
        }
    }
    /// Use negotiated limits when supplied. Missing values keep their fallback;
    /// advertised values cannot enlarge RODE's own transport or memory budget.
    pub fn with_advertised(mut self, advertised: Advertised) -> Self {
        self.advertised = advertised;
        self
    }
    fn bound(&self, ceiling: usize, fallback: usize, advertised: Option<usize>) -> Bound {
        let (maximum, source) = match advertised {
            Some(value) => (value, Source::Backend),
            None if fallback < ceiling => (fallback, Source::Compatibility),
            None => (ceiling, Source::Rode),
        };
        if maximum >= ceiling {
            Bound {
                maximum: ceiling,
                source: Source::Rode,
            }
        } else {
            Bound { maximum, source }
        }
    }
    /// Maximum document text under both backend and RODE admission.
    pub fn document(&self) -> Bound {
        self.bound(
            DOCUMENT_LIMIT,
            DOCUMENT_LIMIT,
            self.advertised.document_bytes,
        )
    }
    /// Maximum encoded image payload under the selected provider policy.
    pub fn image(&self) -> Bound {
        if self.advertised.images == Some(false) {
            return Bound {
                maximum: 0,
                source: Source::Backend,
            };
        }
        self.bound(
            IMAGE_LIMIT,
            COMPATIBLE_IMAGE_BYTES,
            self.advertised.image_bytes,
        )
    }
    /// Maximum serialized attachment list, including JSON escaping.
    pub fn total(&self) -> Bound {
        self.bound(TOTAL_LIMIT, TOTAL_LIMIT, self.advertised.total_bytes)
    }
    /// Maximum attachment count for the selected backend.
    pub fn files(&self) -> Bound {
        self.bound(MAX_ATTACHMENTS, MAX_ATTACHMENTS, self.advertised.files)
    }
    fn origin(&self, source: Source) -> String {
        match source {
            Source::Rode => "RODE transport/memory limit".into(),
            Source::Backend => format!("{} backend-advertised limit", self.provider.label()),
            Source::Compatibility => format!(
                "{} compatibility default (size not advertised)",
                self.provider.label()
            ),
        }
    }
    fn check(&self, actual: usize, bound: Bound, description: &str, unit: &str) -> Result<()> {
        ensure!(
            actual <= bound.maximum,
            "{}: {description} limited to {} {unit}; received {actual}.",
            self.origin(bound.source),
            bound.maximum
        );
        Ok(())
    }
    /// Validate count before reading or decoding copied files.
    pub fn check_files(&self, count: usize) -> Result<()> {
        self.check(count, self.files(), "attachments per message", "files")
    }
    /// Validate an encoded image size before normalization or payload decoding.
    pub fn check_image(&self, bytes: usize) -> Result<()> {
        ensure!(
            self.advertised.images != Some(false),
            "{} backend does not advertise image input support. Remove the image or select another model or agent.",
            self.provider.label()
        );
        self.check(bytes, self.image(), "base64 image data", "bytes")
    }
    /// Validate captured content and explain the authority behind a rejection.
    pub fn validate(&self, text: &str, attachments: &[Attachment]) -> Result<()> {
        let bytes = super::validated_size(text, attachments)?;
        self.check_files(attachments.len())?;
        for file in attachments {
            match file {
                Attachment::Image { data, .. } => {
                    self.check_image(data.len())?;
                }
                Attachment::Document { text, .. } => {
                    self.check(text.len(), self.document(), "document text", "bytes")?
                }
            }
        }
        if !attachments.is_empty() {
            self.check(
                bytes,
                self.total(),
                "serialized attachments per message",
                "bytes",
            )?;
        }
        Ok(())
    }
    /// Human-readable limits and sources for the Attach tooltip and diagnostics.
    pub fn describe(&self) -> String {
        let image = self.image();
        let document = self.document();
        let total = self.total();
        let files = self.files();
        let version = match self.provider {
            Provider::Codex | Provider::Local => Some(CODEX_VERSION),
            Provider::Claude | Provider::ClaudeLocal => Some(CLAUDE_ADAPTER_VERSION),
            Provider::Acp => None,
        };
        format!(
            "Document text: {} bytes ({}).\nEncoded images: {} bytes ({}).\nMessage attachments: {} bytes ({}).\nFiles per message: {} ({}).{}",
            document.maximum,
            self.origin(document.source),
            image.maximum,
            self.origin(image.source),
            total.maximum,
            self.origin(total.source),
            files.maximum,
            self.origin(files.source),
            version.map_or(String::new(), |v| format!(
                "\nCompatibility defaults reviewed with bundled backend {v}."
            ))
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advertised_limits_replace_defaults_and_remain_bounded_by_rode() {
        let fallback = Policy::new(Provider::Claude);
        assert_eq!(
            fallback.image(),
            Bound {
                maximum: 5_000_000,
                source: Source::Compatibility
            }
        );
        let policy = fallback.with_advertised(Advertised {
            image_bytes: Some(6_000_000),
            document_bytes: Some(1024),
            total_bytes: Some(2048),
            files: Some(1),
            ..Default::default()
        });
        assert_eq!(
            policy.image(),
            Bound {
                maximum: 6_000_000,
                source: Source::Backend
            }
        );
        assert_eq!(policy.document().maximum, 1024);
        assert_eq!(policy.total().maximum, 2048);
        assert_eq!(policy.files().maximum, 1);
        assert_eq!(
            fallback
                .with_advertised(Advertised {
                    image_bytes: Some(usize::MAX),
                    ..Default::default()
                })
                .image(),
            Bound {
                maximum: IMAGE_LIMIT,
                source: Source::Rode
            }
        );
        let file = Attachment::Document {
            name: "notes.txt".into(),
            text: "a".repeat(1025),
        };
        assert!(
            policy
                .validate("", &[file])
                .unwrap_err()
                .to_string()
                .contains("backend-advertised")
        );
    }

    #[test]
    fn bundled_backend_updates_require_reviewing_compatibility_defaults() {
        let codex: serde_json::Value =
            serde_json::from_str(include_str!("../../../../packaging/codex.json")).unwrap();
        let claude: serde_json::Value =
            serde_json::from_str(include_str!("../../../../packaging/claude.json")).unwrap();
        assert_eq!(
            codex["version"], CODEX_VERSION,
            "Review attachment defaults when updating bundled Codex"
        );
        assert_eq!(
            claude["version"], CLAUDE_ADAPTER_VERSION,
            "Review attachment defaults when updating the Claude adapter"
        );
    }

    #[test]
    fn missing_limits_use_defaults_and_zero_attachment_budgets_allow_plain_text() {
        let fallback = Policy::new(Provider::Acp);
        assert_eq!(
            fallback
                .with_advertised(Advertised {
                    images: Some(true),
                    ..Default::default()
                })
                .image(),
            fallback.image()
        );
        let disabled = fallback.with_advertised(Advertised {
            images: Some(false),
            document_bytes: Some(0),
            image_bytes: Some(0),
            total_bytes: Some(0),
            files: Some(0),
        });
        disabled.validate("Plain text", &[]).unwrap();
        assert!(
            disabled
                .check_files(1)
                .unwrap_err()
                .to_string()
                .contains("backend-advertised")
        );
        let oversized = fallback.with_advertised(Advertised {
            document_bytes: Some(usize::MAX),
            image_bytes: Some(usize::MAX),
            total_bytes: Some(usize::MAX),
            files: Some(usize::MAX),
            images: None,
        });
        for bound in [
            oversized.image(),
            oversized.document(),
            oversized.total(),
            oversized.files(),
        ] {
            assert_eq!(bound.source, Source::Rode);
        }
    }
}
