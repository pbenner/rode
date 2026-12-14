//! Bounded, self-contained user attachments. Payloads cross host boundaries;
//! desktop paths and encoded image data never enter the displayed transcript.
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
mod limits;
pub use limits::{Advertised, Bound, Policy, Source};

/// Maximum number of files submitted with one prompt.
pub const MAX_ATTACHMENTS: usize = 8;
/// Maximum UTF-8 document content per attachment, before JSON escaping.
pub const DOCUMENT_LIMIT: usize = 8 * 1024 * 1024;
/// RODE's maximum base64 image content; provider policy may impose a lower bound.
pub const IMAGE_LIMIT: usize = 8 * 1024 * 1024;
/// Maximum serialized attachment list, leaving room for prompt/configuration in transport frames.
pub const TOTAL_LIMIT: usize = 12 * 1024 * 1024;
const _: () = assert!(TOTAL_LIMIT + crate::PROMPT_LIMIT + 64 * 1024 < crate::LINE_LIMIT);

/// Immutable file contents captured when the user attaches a file.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Attachment {
    /// Normalized raster image, sent as native image content.
    Image {
        /// Display filename, without a desktop path.
        name: String,
        /// Supported normalized image media type.
        mime_type: String,
        /// Standard base64-encoded image bytes.
        data: String,
    },
    /// UTF-8 document or text extracted from a PDF.
    Document {
        /// Original display filename.
        name: String,
        /// Complete extracted text, never silently truncated.
        text: String,
    },
}
impl Attachment {
    /// Original filename used in the composer and transcript.
    pub fn name(&self) -> &str {
        match self {
            Self::Image { name, .. } | Self::Document { name, .. } => name,
        }
    }
    /// Whether this attachment needs image input support from the agent.
    pub fn is_image(&self) -> bool {
        matches!(self, Self::Image { .. })
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            !self.name().is_empty()
                && self.name().len() <= 255
                && !self.name().chars().any(char::is_control),
            "Invalid attachment filename"
        );
        match self {
            Self::Image {
                mime_type, data, ..
            } => {
                ensure!(
                    data.len() <= IMAGE_LIMIT,
                    "RODE image memory limit: encoded image data exceeds 8 MiB"
                );
                let bytes = STANDARD.decode(data)?;
                ensure!(
                    match mime_type.as_str() {
                        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
                        "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
                        _ => false,
                    },
                    "Unsupported attachment image type"
                );
            }
            Self::Document { text, .. } => ensure!(
                !text.trim().is_empty() && text.len() <= DOCUMENT_LIMIT && !text.contains('\0'),
                "RODE document memory limit: text must contain 1 byte–8 MiB, without NUL bytes"
            ),
        }
        Ok(())
    }

    /// Encode validated captured content as ACP or Codex prompt blocks; image bytes
    /// remain portable and document text is labeled with its original display filename.
    pub(crate) fn blocks(&self, acp: bool) -> Vec<Value> {
        match self {
            Self::Image {
                name,
                mime_type,
                data,
            } => vec![
                json!({"type":"text","text":format!("Attached image: {name}")}),
                if acp {
                    json!({"type":"image","mimeType":mime_type,"data":data})
                } else {
                    json!({"type":"image","url":format!("data:{mime_type};base64,{data}")})
                },
            ],
            Self::Document { name, text } => {
                vec![json!({"type":"text","text":format!("Attached document: {name}\n\n{text}")})]
            }
        }
    }
}

/// Validate content and RODE ceilings, independently of provider policy.
pub fn validate(text: &str, attachments: &[Attachment]) -> Result<()> {
    validated_size(text, attachments).map(|_| ())
}

fn validated_size(text: &str, attachments: &[Attachment]) -> Result<usize> {
    ensure!(
        !text.trim().is_empty() || !attachments.is_empty(),
        "Enter a message or attach a file."
    );
    ensure!(
        text.len() <= crate::PROMPT_LIMIT,
        "RODE prompt limit: agent messages are limited to 32 KiB."
    );
    ensure!(
        attachments.len() <= MAX_ATTACHMENTS,
        "RODE attachment count limit: attach at most 8 files per message."
    );
    for attachment in attachments {
        attachment.validate()?;
    }
    let bytes = serde_json::to_vec(attachments)?.len();
    ensure!(
        bytes <= TOTAL_LIMIT,
        "RODE transport limit: attachments exceed 12 MiB per message. Remove a file or send it separately."
    );
    Ok(bytes)
}

/// Human-readable submission summary, excluding document contents and image payloads.
pub fn summary(text: &str, attachments: &[Attachment]) -> String {
    if attachments.is_empty() {
        return text.into();
    }
    format!(
        "{}Attachments: {}",
        if text.is_empty() {
            String::new()
        } else {
            format!("{text}\n\n")
        },
        attachments
            .iter()
            .map(Attachment::name)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn larger_documents_and_images_keep_complete_protocol_payloads() {
        let text = "quoted \" Unicode λ\\\n".repeat(100_000);
        assert!(text.len() > 1024 * 1024);
        let document = Attachment::Document {
            name: "large.txt".into(),
            text: text.clone(),
        };
        validate("Inspect", std::slice::from_ref(&document)).unwrap();
        for acp in [false, true] {
            assert_eq!(
                document.blocks(acp)[0]["text"],
                format!("Attached document: large.txt\n\n{text}")
            );
        }

        let mut bytes = vec![0; IMAGE_LIMIT / 4 * 3];
        bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut image = Attachment::Image {
            name: "large.png".into(),
            mime_type: "image/png".into(),
            data: STANDARD.encode(&bytes),
        };
        validate("", std::slice::from_ref(&image)).unwrap();
        if let Attachment::Image { data, .. } = &mut image {
            assert_eq!(data.len(), IMAGE_LIMIT);
            bytes.push(0);
            *data = STANDARD.encode(bytes);
        }
        assert!(validate("", &[image]).is_err());
    }

    #[test]
    fn document_and_aggregate_budgets_include_escaping_without_expanding_transport_limits() {
        let document = Attachment::Document {
            name: "boundary.txt".into(),
            text: "a".repeat(DOCUMENT_LIMIT),
        };
        validate("", std::slice::from_ref(&document)).unwrap();
        assert!(validate("", &[document.clone(), document]).is_err());
        let escaped = Attachment::Document {
            name: "escaped.txt".into(),
            text: "\"".repeat(TOTAL_LIMIT / 2),
        };
        assert!(validate("", &[escaped]).is_err());
    }

    #[test]
    fn rejects_invalid_or_oversized_payloads_and_keeps_transcripts_small() {
        let doc = Attachment::Document {
            name: "notes.md".into(),
            text: "private document contents".into(),
        };
        assert!(validate("", &[]).is_err());
        assert!(validate("", std::slice::from_ref(&doc)).is_ok());
        assert!(validate("", &vec![doc.clone(); 9]).is_err());
        assert!(
            !summary("Read this", std::slice::from_ref(&doc)).contains("private document contents")
        );
        assert_eq!(
            summary("Read this", &[doc]),
            "Read this\n\nAttachments: notes.md"
        );
        let doc = Attachment::Document {
            name: "large.txt".into(),
            text: "a".repeat(DOCUMENT_LIMIT + 1),
        };
        assert!(validate("", &[doc]).is_err());
        let doc = Attachment::Document {
            name: "escaped.txt".into(),
            text: "\n".repeat(DOCUMENT_LIMIT),
        };
        assert!(validate("", &[doc]).is_err());
        let image = Attachment::Image {
            name: "image.png".into(),
            mime_type: "image/png".into(),
            data: "invalid base64".into(),
        };
        assert!(validate("", &[image]).is_err());
    }
}
