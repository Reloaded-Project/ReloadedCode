//! Minimal models.dev API schema used by this crate.
//!
//! The catalog reads only provider metadata, token limits and input/output formats.
//!
//! Representative payload shape from `https://models.dev/api.json`:
//!
//! ```json
//! {
//!   "openai": {
//!     "id": "openai",
//!     "npm": "@ai-sdk/openai",
//!     "api": null,
//!     "env": ["OPENAI_API_KEY"],
//!     "models": {
//!       "gpt-4o": {
//!         "id": "gpt-4o",
//!         "modalities": {
//!           "input": ["text", "image"],
//!           "output": ["text"]
//!         },
//!         "limit": {
//!           "context": 128000,
//!           "output": 16384
//!         }
//!       }
//!     }
//!   }
//! }
//! ```
//!
//! Mapping into local structs:
//! - top-level provider map entry -> [`ApiProviderEntry`]
//! - `models.<model_id>` object -> [`ApiModelEntry`]
//! - `models.<model_id>.modalities` object -> [`ApiModelModalities`]
//! - `models.<model_id>.limit` object -> [`ApiModelLimit`]
//!
//! Unknown fields are intentionally ignored so we can drop large unused sections
//! early and keep parse memory bounded.

use crate::error::CatalogResult;
use core::fmt;
use reloaded_code_core::models::Modality;
use serde::de::{SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::borrow::Cow;
use std::collections::HashMap;

/// A provider entry from the models.dev API: `npm` package, API base URL, env
/// var names, and the provider's model map.
#[derive(Debug, Deserialize)]
pub(crate) struct ApiProviderEntry {
    #[serde(default)]
    pub(crate) npm: Option<String>,

    #[serde(default)]
    pub(crate) api: Option<String>,

    #[serde(default)]
    pub(crate) env: Vec<String>,

    #[serde(default)]
    pub(crate) models: HashMap<String, ApiModelEntry>,
}

/// A model entry with optional token limits and directional modalities.
#[derive(Debug, Deserialize)]
pub(crate) struct ApiModelEntry {
    #[serde(default)]
    pub(crate) limit: Option<ApiModelLimit>,

    #[serde(default)]
    pub(crate) modalities: Option<ApiModelModalities>,
}

/// Token limits for a model: `context`, `input`, and `output`.
#[derive(Debug, Deserialize)]
pub(crate) struct ApiModelLimit {
    #[serde(default)]
    pub(crate) context: u32,

    #[serde(default)]
    pub(crate) input: u32,

    #[serde(default)]
    pub(crate) output: u32,
}

/// Formats the model can read and produce.
///
/// Missing `input` or `output` lists are empty.
/// Only a missing `modalities` object defaults to text for both.
#[derive(Debug, Deserialize)]
pub(crate) struct ApiModelModalities {
    #[serde(default = "Modality::empty", deserialize_with = "parse_modalities")]
    input: Modality,

    #[serde(default = "Modality::empty", deserialize_with = "parse_modalities")]
    output: Modality,
}

impl ApiModelModalities {
    /// Keeps input and output support separate.
    /// A model that reads images can't necessarily produce them.
    pub(super) fn flags(&self) -> Modality {
        let inputs = Modality::TEXT_INPUT
            | Modality::IMAGE_INPUT
            | Modality::AUDIO_INPUT
            | Modality::VIDEO_INPUT;
        (self.input & inputs) | (self.output & !inputs)
    }
}

/// Parses upstream `api.json` bytes into a provider map.
///
/// Input must match the current models.dev shape: a flat top-level object where
/// each key is a provider id and each value is a provider entry.
///
/// # Errors
/// - Returns [`CatalogError::Json`] when `json_bytes` is not valid JSON or does not
///   match the expected models.dev API schema structure.
///
/// [`CatalogError::Json`]: crate::error::CatalogError::Json
#[inline]
pub(crate) fn parse_api_json(
    json_bytes: &[u8],
) -> CatalogResult<HashMap<String, ApiProviderEntry>> {
    Ok(serde_json::from_slice(json_bytes)?)
}

// Set the flags as we read each label so we don't store two lists per model.
// Only labels with JSON escapes need a separate string.
fn parse_modalities<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Modality, D::Error> {
    #[derive(Deserialize)]
    struct Label<'a>(#[serde(borrow)] Cow<'a, str>);

    struct Labels;

    impl<'de> Visitor<'de> for Labels {
        type Value = Modality;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an array of modality names")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut labels: A) -> Result<Modality, A::Error> {
            let mut flags = Modality::empty();
            while let Some(Label(label)) = labels.next_element()? {
                if let Some(flag) = Modality::from_label(&label) {
                    flags |= flag;
                }
            }

            Ok(flags)
        }
    }

    deserializer.deserialize_seq(Labels)
}

#[cfg(test)]
mod tests {
    use super::parse_api_json;
    use reloaded_code_core::models::Modality;

    #[test]
    fn parse_api_json_supports_flat_provider_map() {
        let api_json = br#"{"alpha":{"id":"alpha","npm":"@ai-sdk/openai","api":null,"env":["ALPHA_KEY"],"models":{"m1":{"modalities":{"input":["text","image"],"output":["text"]},"limit":{"context":4096,"output":512}}}}}"#;
        let providers = parse_api_json(api_json).expect("API payload should parse");
        let provider = providers.get("alpha").expect("provider should exist");

        assert_eq!(provider.npm.as_deref(), Some("@ai-sdk/openai"));
        assert_eq!(provider.env.as_slice(), ["ALPHA_KEY"]);

        let model = provider.models.get("m1").expect("model should exist");
        let modalities = model.modalities.as_ref().expect("modalities should exist");
        let limit = model.limit.as_ref().expect("limit should exist");
        assert_eq!(modalities.flags(), Modality::TEXT | Modality::IMAGE_INPUT);
        assert_eq!(limit.context, 4096);
        assert_eq!(limit.output, 512);
    }

    #[test]
    fn parse_api_json_ignores_unknown_fields() {
        let api_json = br#"
        {
            "alpha": {
                "id": "alpha",
                "name": "Alpha",
                "npm": "@ai-sdk/openai",
                "api": "https://alpha.example/v1",
                "env": ["ALPHA_KEY"],
                "models": {
                    "m1": {
                        "description": "ignored",
                        "limit": {
                            "context": 128000,
                            "input": 124000,
                            "output": 4096
                        }
                    }
                }
            }
        }
        "#;

        let providers = parse_api_json(api_json).expect("API payload should parse");
        let provider = providers.get("alpha").expect("provider should exist");
        let model = provider.models.get("m1").expect("model should exist");
        let limit = model.limit.as_ref().expect("limit should exist");

        assert_eq!(limit.context, 128000);
        assert_eq!(limit.input, 124000);
        assert_eq!(limit.output, 4096);
    }
}
