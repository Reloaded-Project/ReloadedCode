//! Shares the connection pool but keeps credentials on individual requests.

use super::{Api, Request, sse};
use crate::{AgentBuildError, AgentBuildError::ModelInit, Part, prompt::Input};
use base64::{Engine, engine::general_purpose::STANDARD};
use core::time::Duration;
use reloaded_code_core::{
    CredentialLookup, ToolError, ToolResult,
    models::{Provider, ProviderType},
};
use reqwest::{
    Client, Url,
    header::{self, HeaderMap, HeaderValue},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{io, sync::OnceLock};

/// Plain text or a list of text and images in the provider's format.
#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Content<'a> {
    Text(&'a str),
    Parts(&'a [Value]),
}

/// Model URL, per-provider headers and shared client.
pub(crate) struct Endpoint {
    api: Api,
    url: Url,
    headers: HeaderMap,
    client: Client,

    #[cfg(feature = "anthropic")]
    max_output: u32,
}

/// Shares one HTTP client across agents built from the same context.
pub(crate) type Pool = OnceLock<reqwest::Result<Client>>;

struct RequestBody {
    data: Vec<u8>,
    limit: usize,
}

/// Per-request sampling settings, omitting unspecified fields.
#[derive(Serialize)]
pub(super) struct Sampling {
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,

    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
}

impl Endpoint {
    /// Validates the endpoint and credentials before creating a client.
    pub(crate) fn new(
        api: Api,
        provider_name: &str,
        provider: &Provider<'_>,
        max_output: u32,
        credentials: &dyn CredentialLookup,
        pool: &Pool,
    ) -> Result<Self, AgentBuildError> {
        let url = model_url(api, provider_name, provider.api_url)?;
        let headers = headers(provider, credentials)?;
        let client = pool
            .get_or_init(|| {
                Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(300))
                    .build()
            })
            .as_ref()
            .map_err(|e| AgentBuildError::ModelInit(e.to_string()))?
            .clone();
        #[cfg(not(feature = "anthropic"))]
        let _ = max_output;
        Ok(Self {
            api,
            url,
            headers,
            client,
            #[cfg(feature = "anthropic")]
            max_output,
        })
    }

    /// Posts one model request and opens its event reader.
    pub(super) async fn send(&self, request: &Request<'_>) -> ToolResult<sse::Reader> {
        let body = match self.api {
            #[cfg(feature = "openai-completions")]
            Api::Chat => super::chat::encode(request)?,
            #[cfg(feature = "openai-responses")]
            Api::Responses => super::responses::encode(request)?,
            #[cfg(feature = "anthropic")]
            Api::Anthropic => super::anthropic::encode(request, self.max_output)?,
        };

        let response = self
            .client
            .post(self.url.clone())
            .headers(self.headers.clone())
            .body(body)
            .send()
            .await
            .map_err(http_error)?;
        if !response.status().is_success() {
            return Err(ToolError::Http(format!(
                "model request failed: {}",
                response.status()
            )));
        }

        Ok(sse::Reader::new(response, self.api))
    }
}

impl io::Write for RequestBody {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.data.len() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }

        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Request<'_> {
    /// Merges hook overrides with agent settings field by field.
    pub(super) fn sampling(&self) -> Sampling {
        let overrides = self.config.model_settings_overrides.as_ref();
        Sampling {
            temperature: overrides
                .and_then(|s| s.temperature)
                .or(self.agent.temperature),
            top_p: overrides.and_then(|s| s.top_p).or(self.agent.top_p),
        }
    }

    /// Reuses the same encoded images for every request in the run.
    pub(super) fn input(&self, api: Api) -> ToolResult<Content<'_>> {
        let (prefix, parts, encoded) = match self.prompt {
            Input::Text(text) => return Ok(Content::Text(text)),
            Input::Parts {
                prefix,
                parts,
                encoded,
            } => (prefix, parts, encoded),
        };

        if let Some(input) = encoded.get() {
            return Ok(Content::Parts(input));
        }

        let parts = prefix.iter().chain(parts.iter());
        let limit = self.agent.context.max_request_bytes;
        if limit != usize::MAX {
            check_parts(parts.clone(), limit)?;
        }

        let input = encoded.get_or_init(|| parts.map(|part| encode_part(part, api)).collect());
        Ok(Content::Parts(input))
    }

    /// Stops writing JSON as soon as it would go over the request limit.
    pub(super) fn encode(&self, body: &impl Serialize) -> ToolResult<Vec<u8>> {
        let mut writer = RequestBody {
            data: Vec::with_capacity(1024.min(self.agent.context.max_request_bytes)),
            limit: self.agent.context.max_request_bytes,
        };
        serde_json::to_writer(&mut writer, body).map_err(|e| {
            if e.is_io() {
                request_too_large()
            } else {
                e.into()
            }
        })?;
        Ok(writer.data)
    }
}

/// Strips the request URL before exposing transport errors to hooks.
pub(super) fn http_error(error: reqwest::Error) -> ToolError {
    ToolError::Http(error.without_url().to_string())
}

// Reject inputs that can't fit before building the JSON objects. The writer
// checks the exact size, including escaping and the rest of the request.
fn check_parts<'a>(parts: impl Iterator<Item = &'a Part>, mut left: usize) -> ToolResult<()> {
    // Even an empty text part needs a type and a value.
    const MIN_PART: usize = r#"{"type":"text","text":""}"#.len();
    for part in parts {
        let payload = match part {
            Part::Text(text) | Part::ImageUrl(text) => text.len(),
            Part::Image { media_type, data } => base64::encoded_len(data.len(), true)
                .and_then(|size| size.checked_add(media_type.len()))
                .ok_or_else(request_too_large)?,
        };

        left = left
            .checked_sub(MIN_PART)
            .and_then(|bytes| bytes.checked_sub(payload))
            .ok_or_else(request_too_large)?;
    }

    Ok(())
}

fn request_too_large() -> ToolError {
    ToolError::validation("model request exceeds the byte limit")
}

fn encode_part(part: &Part, api: Api) -> Value {
    let url = match part {
        Part::Text(text) => {
            let kind = match api {
                #[cfg(feature = "openai-responses")]
                Api::Responses => "input_text",
                #[cfg(any(feature = "openai-completions", feature = "anthropic"))]
                _ => "text",
            };

            return json!({"type":kind, "text":text});
        }
        Part::ImageUrl(url) => url.clone(),
        Part::Image { media_type, data } => {
            #[cfg(feature = "anthropic")]
            if matches!(api, Api::Anthropic) {
                let mut image =
                    json!({"type":"image", "source":{"type":"base64", "media_type":media_type}});
                image["source"]["data"] = STANDARD.encode(data).into();
                return image;
            }

            let mut url = format!("data:{media_type};base64,");
            STANDARD.encode_string(data, &mut url);
            url
        }
    };

    match api {
        #[cfg(feature = "openai-completions")]
        Api::Chat => {
            let mut image = json!({"type":"image_url", "image_url":{}});
            image["image_url"]["url"] = url.into();
            image
        }
        #[cfg(feature = "openai-responses")]
        Api::Responses => {
            let mut image = json!({"type":"input_image"});
            image["image_url"] = url.into();
            image
        }
        #[cfg(feature = "anthropic")]
        Api::Anthropic => json!({"type":"image", "source":{"type":"url", "url":url}}),
    }
}

fn headers(
    provider: &Provider<'_>,
    credentials: &dyn CredentialLookup,
) -> Result<HeaderMap, AgentBuildError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        header::ACCEPT,
        HeaderValue::from_static("text/event-stream"),
    );
    let mut required = provider.api_type != ProviderType::OpenAiCompletions;
    for &name in provider.env_vars() {
        if !name.ends_with("_API_KEY") && !name.ends_with("_TOKEN") {
            continue;
        }

        required = true;
        let key = match credentials.resolve(name) {
            Some(key) if !key.trim().is_empty() => key,
            _ => continue,
        };

        let (name, value) = if provider.api_type == ProviderType::Anthropic {
            headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
            ("x-api-key", key)
        } else {
            ("authorization", format!("Bearer {key}"))
        };

        let mut value = HeaderValue::from_str(&value)
            .map_err(|_| AgentBuildError::ModelInit("invalid credential header".into()))?;
        value.set_sensitive(true);
        headers.insert(name, value);
        return Ok(headers);
    }

    if required {
        return Err(AgentBuildError::ModelInit(format!(
            "missing provider credential; check the catalog's API key or token variables: {:?}",
            provider.env_vars()
        )));
    }

    Ok(headers)
}

fn model_url(api: Api, name: &str, base: &str) -> Result<Url, AgentBuildError> {
    let base = match (base.trim(), name, api) {
        #[cfg(feature = "openai-completions")]
        ("", "openai", Api::Chat) => "https://api.openai.com/v1",
        #[cfg(feature = "openai-responses")]
        ("", "openai", Api::Responses) => "https://api.openai.com/v1",
        #[cfg(feature = "anthropic")]
        ("", "anthropic", Api::Anthropic) => "https://api.anthropic.com/v1",
        ("", _, _) => return Err(ModelInit(format!("set the API URL for `{name}`"))),
        (url, _, _) => url,
    };

    // Parse the host before adding the API path. Otherwise `https://` can
    // turn the first part of the path into a hostname.
    let (scheme, rest) = base.split_once("://").unwrap_or_default();
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(ModelInit(
            "start the model URL with http:// or https://".into(),
        ));
    }

    let host = rest.split('/').next().unwrap_or_default();
    if host.is_empty()
        || host.contains('@')
        || base.contains('\\')
        || base.chars().any(char::is_control)
    {
        return Err(ModelInit(
            "expected a model URL with a host and no login details".into(),
        ));
    }

    let mut url = Url::parse(base).map_err(|e| ModelInit(format!("invalid API URL: {e}")))?;
    if !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
    {
        return Err(ModelInit(
            "expected a model URL without a query or fragment".into(),
        ));
    }

    match url.scheme() {
        "http" if is_loopback(&url) => (),
        "https" if cfg!(feature = "tls") => (),
        "https" => return Err(ModelInit("enable the `tls` feature to use HTTPS".into())),
        _ => {
            return Err(ModelInit(
                "use HTTPS for remote models or HTTP with a loopback IP".into(),
            ));
        }
    }

    let path = match api {
        #[cfg(feature = "openai-completions")]
        Api::Chat => "chat/completions",
        #[cfg(feature = "openai-responses")]
        Api::Responses => "responses",
        #[cfg(feature = "anthropic")]
        Api::Anthropic if !url.path().trim_end_matches('/').ends_with("/v1") => "v1/messages",
        #[cfg(feature = "anthropic")]
        Api::Anthropic => "messages",
    };

    url.set_path(&format!("{}/{path}", url.path().trim_end_matches('/')));
    Ok(url)
}

fn is_loopback(url: &Url) -> bool {
    url.host_str().is_some_and(|s| {
        s.trim_matches(['[', ']'])
            .parse::<core::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // These parts have no image or text bytes but still take space in JSON.
    #[rstest::rstest]
    #[case::empty_parts(vec![Part::Text(String::new()); 10_000])] // <- too many parts
    #[case::long_type(vec![Part::Image {media_type: "x".repeat(4096), data: vec![]}])] // <- too long
    fn check_parts_should_count_fields_before_encoding(#[case] parts: Vec<Part>) {
        // Arrange
        let limit = 4096;

        // Act
        let result = check_parts(parts.iter(), limit); // <- check size before encoding

        // Assert
        assert!(result.is_err()); // <- over the limit
    }
}
