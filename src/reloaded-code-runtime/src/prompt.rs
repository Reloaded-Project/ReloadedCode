//! User input for one agent run.

use reloaded_code_core::{PreambleRole, RunConfig};
use serde_json::json;
use std::borrow::Cow;

/// User input with any extra instructions from config hooks.
pub(crate) enum Input<'a> {
    Text(Cow<'a, str>),
    Parts {
        prefix: Option<Part>,
        parts: &'a [Part],
        #[cfg(any(
            feature = "openai-completions",
            feature = "openai-responses",
            feature = "anthropic"
        ))]
        encoded: std::sync::OnceLock<Vec<serde_json::Value>>,
    },
}

/// Pass text directly to an agent or combine several [`Part`]s.
#[derive(Debug, Clone)]
pub enum Prompt {
    /// Plain user message.
    Text(String),

    /// Ordered text and image inputs.
    Parts(Vec<Part>),
}

/// One part of a multipart user message.
#[derive(Debug, Clone)]
pub enum Part {
    /// User text.
    Text(String),

    /// Image fetched by the model provider.
    ImageUrl(String),

    /// Image uploaded with the request.
    Image {
        /// MIME type, for example `image/png`.
        media_type: String,
        /// Raw image bytes.
        data: Vec<u8>,
    },
}

impl Input<'_> {
    /// Keeps the image type and size in the transcript, not the image itself.
    pub(crate) fn audit_text(&self) -> String {
        let (prefix, parts) = match self {
            Self::Text(text) => return text.to_string(),
            Self::Parts { prefix, parts, .. } => (prefix, parts),
        };

        let mut summary = Vec::with_capacity(parts.len() + usize::from(prefix.is_some()));
        for part in prefix.iter().chain(parts.iter()) {
            summary.push(match part {
                Part::Text(text) => json!({"type":"text", "text":text}),
                Part::ImageUrl(url) => json!({"type":"image_url", "url":url}),
                Part::Image { media_type, data } => {
                    json!({"type":"image", "media_type":media_type, "bytes":data.len()})
                }
            });
        }

        serde_json::Value::Array(summary).to_string()
    }
}

impl Prompt {
    /// Adds the hook's instructions without copying image data.
    pub(crate) fn configured(&self, config: &RunConfig) -> Input<'_> {
        let mut head = String::new();
        if let Some(system) = &config.system_prompt {
            head.push_str(system);
            head.push_str("\n\n");
        }

        for message in &config.preamble_messages {
            head.push_str(match message.role {
                PreambleRole::System => "[System] ",
                PreambleRole::User => "[User] ",
            });
            head.push_str(&message.content);
            head.push_str("\n\n");
        }

        match self {
            Self::Text(text) if head.is_empty() => Input::Text(Cow::Borrowed(text)),
            Self::Text(text) => {
                head.push_str(text);
                Input::Text(Cow::Owned(head))
            }
            Self::Parts(parts) => Input::Parts {
                prefix: (!head.is_empty()).then_some(Part::Text(head)),
                parts,
                #[cfg(any(
                    feature = "openai-completions",
                    feature = "openai-responses",
                    feature = "anthropic"
                ))]
                encoded: std::sync::OnceLock::new(),
            },
        }
    }
}

impl From<String> for Prompt {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<&str> for Prompt {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}
