//! Fetches web content within the caller's time and size limits.
//!
//! - [`fetch_url`] downloads and formats a response.
//! - [`WebFetchRequest`] specifies the URL and optional timeout.
//! - [`WebFetchSettings`] sets limits for the request.
//! - [`WebFetchOutput`] holds the formatted content and original byte count.

use crate::error::{ToolError, ToolResult};
use crate::tool_metadata::webfetch as webfetch_meta;
use crate::util::{MIN_LIMIT, MIN_TIMEOUT_MS};
#[cfg(all(feature = "blocking", not(feature = "tokio")))]
pub use blocking_impl::fetch_url;
use core::time::Duration;
use html_to_markdown_rs::{
    convert, ConversionOptions, ConversionResult, PreprocessingOptions, PreprocessingPreset,
};
use reqwest::header::{HeaderMap, CONTENT_TYPE};
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::Value;
#[cfg(feature = "tokio")]
pub use tokio_impl::fetch_url;

#[cfg(all(feature = "blocking", not(feature = "tokio")))]
mod blocking_impl;
#[cfg(feature = "tokio")]
mod tokio_impl;

struct ResponseBody<'a> {
    url: &'a str,
    limit: usize,
    content_type: String,
    bytes: Vec<u8>,
}

/// Result from URL fetch operation.
#[derive(Debug, Clone)]
pub struct WebFetchOutput {
    /// The processed content (HTML converted to markdown, JSON prettified).
    pub content: String,

    /// The Content-Type header value.
    pub content_type: String,

    /// Original byte length before processing.
    pub byte_length: usize,
}

/// Serde-friendly webfetch request owned by the core crate.
#[derive(Debug, Clone, Deserialize)]
pub struct WebFetchRequest {
    /// The URL to fetch.
    pub url: String,

    /// Timeout in milliseconds. If omitted, uses the tool's default timeout.
    #[serde(default)]
    pub timeout_ms: Option<u32>,
}

/// Runtime settings applied to webfetch requests.
///
/// Controls request duration using a two-timeout model:
/// - **Default timeout**: applied when the request doesn't specify one.
/// - **Max timeout**: hard cap applied regardless of what the caller requests.
///
/// A separate `max_response_size` field limits downloaded bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebFetchSettings {
    default_timeout_ms: u32,
    max_timeout_ms: u32,
    max_response_size: usize,
}

impl<'a> ResponseBody<'a> {
    fn new(
        url: &'a str,
        limit: usize,
        status: StatusCode,
        headers: &HeaderMap,
        content_length: Option<u64>,
    ) -> ToolResult<Self> {
        // Skip the body on HTTP errors.
        if !status.is_success() {
            return Err(ToolError::Http(format!("HTTP {status} for {url}")));
        }

        // Check Content-Length before allocating.
        let len = content_length.unwrap_or(0);
        let capacity = usize::try_from(len).map_err(|_| {
            ToolError::Http(format!(
                "Content-Length {len} exceeds platform limits for {url}"
            ))
        })?;
        check_size(capacity, url, limit)?;

        // Default to plain text.
        let content_type = headers
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("text/plain")
            .to_owned();

        Ok(Self {
            url,
            limit,
            content_type,
            bytes: Vec::with_capacity(capacity),
        })
    }

    fn append(&mut self, chunk: &[u8]) -> ToolResult<()> {
        // Content-Length can be missing or wrong.
        let current_len = self.bytes.len();
        let new_len = current_len
            .checked_add(chunk.len())
            .ok_or_else(|| ToolError::Http(format!("Response size overflow for {}", self.url)))?;
        check_size(new_len, self.url, self.limit)?;

        self.bytes.extend_from_slice(chunk);
        Ok(())
    }

    fn finish(self) -> WebFetchOutput {
        // Count bytes before formatting.
        let byte_length = self.bytes.len();
        let content_type = self.content_type;

        // Format HTML and JSON.
        let content = if content_type.contains("text/html") {
            html_to_markdown(&String::from_utf8_lossy(&self.bytes))
        } else if content_type.contains("application/json") {
            format_json(&String::from_utf8_lossy(&self.bytes))
        } else {
            // Valid UTF-8 needs no copy.
            String::from_utf8(self.bytes)
                .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
        };

        WebFetchOutput {
            content,
            content_type,
            byte_length,
        }
    }
}

impl WebFetchRequest {
    /// Parses a fetch request.
    ///
    /// # Arguments
    ///
    /// - `args`: JSON with a `url` string and optional `timeout_ms`.
    ///
    /// # Returns
    ///
    /// The URL and requested timeout for [`fetch_url`].
    ///
    /// # Errors
    ///
    /// [`ToolError::Json`] if `args` does not match [`WebFetchRequest`].
    pub fn parse(args: Value) -> ToolResult<Self> {
        serde_json::from_value(args).map_err(ToolError::from)
    }
}

impl WebFetchSettings {
    fn timeout(self, requested_ms: Option<u32>) -> ToolResult<Duration> {
        let ms = requested_ms.unwrap_or(self.default_timeout_ms);
        if ms == 0 {
            return Err(ToolError::validation_for(
                "timeout_ms",
                "timeout_ms must be at least 1",
            ));
        }

        if ms > self.max_timeout_ms {
            return Err(ToolError::validation_for(
                "timeout_ms",
                format!(
                    "timeout_ms exceeds maximum allowed value of {}",
                    self.max_timeout_ms
                ),
            ));
        }

        Ok(Duration::from_millis(ms.into()))
    }

    /// Creates valid webfetch settings with the standard timeout and size limits.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            default_timeout_ms: webfetch_meta::DEFAULT_TIMEOUT_MS,
            max_timeout_ms: webfetch_meta::MAX_TIMEOUT_MS,
            max_response_size: webfetch_meta::MAX_RESPONSE_SIZE,
        }
    }

    /// Sets the default and maximum request timeout in one validated step.
    ///
    /// # Arguments
    ///
    /// - `default_timeout_ms`: fallback duration in milliseconds.
    /// - `max_timeout_ms`: longest allowed duration in milliseconds.
    ///
    /// # Returns
    ///
    /// Settings with both timeouts updated and the size limit unchanged.
    ///
    /// # Errors
    ///
    /// [`ToolError::Validation`] if either timeout is below [`MIN_TIMEOUT_MS`]
    /// or the default exceeds the maximum.
    ///
    /// [`MIN_TIMEOUT_MS`]: crate::util::MIN_TIMEOUT_MS
    pub fn with_timeouts(
        mut self,
        default_timeout_ms: u32,
        max_timeout_ms: u32,
    ) -> ToolResult<Self> {
        ensure_timeouts(default_timeout_ms, max_timeout_ms)?;
        self.default_timeout_ms = default_timeout_ms;
        self.max_timeout_ms = max_timeout_ms;
        Ok(self)
    }

    /// Sets the timeout used when the request doesn't specify one.
    ///
    /// # Arguments
    ///
    /// - `default_timeout_ms`: fallback duration in milliseconds.
    ///
    /// # Returns
    ///
    /// Settings with the new default and the same maximum timeout.
    ///
    /// # Errors
    ///
    /// [`ToolError::Validation`] if the default falls below [`MIN_TIMEOUT_MS`]
    /// or exceeds the maximum.
    ///
    /// [`MIN_TIMEOUT_MS`]: crate::util::MIN_TIMEOUT_MS
    pub fn with_default_timeout_ms(self, default_timeout_ms: u32) -> ToolResult<Self> {
        self.with_timeouts(default_timeout_ms, self.max_timeout_ms)
    }

    /// Limits request duration.
    ///
    /// # Arguments
    ///
    /// - `max_timeout_ms`: longest allowed duration in milliseconds.
    ///
    /// # Returns
    ///
    /// Settings with the new maximum and the same default timeout.
    ///
    /// # Errors
    ///
    /// [`ToolError::Validation`] if the maximum falls below [`MIN_TIMEOUT_MS`]
    /// or the default timeout.
    ///
    /// [`MIN_TIMEOUT_MS`]: crate::util::MIN_TIMEOUT_MS
    pub fn with_max_timeout_ms(self, max_timeout_ms: u32) -> ToolResult<Self> {
        self.with_timeouts(self.default_timeout_ms, max_timeout_ms)
    }

    /// Limits the response body size.
    ///
    /// # Arguments
    ///
    /// - `max_response_size`: byte limit before formatting the response.
    ///
    /// # Returns
    ///
    /// Settings with the new size limit and unchanged timeouts.
    ///
    /// # Errors
    ///
    /// [`ToolError::Validation`] if the limit falls below [`MIN_LIMIT`].
    ///
    /// [`MIN_LIMIT`]: crate::util::MIN_LIMIT
    pub fn with_max_response_size(mut self, max_response_size: usize) -> ToolResult<Self> {
        if max_response_size < MIN_LIMIT {
            return Err(ToolError::validation_for(
                "max_response_size",
                format!("max_response_size must be >= {}", MIN_LIMIT),
            ));
        }
        self.max_response_size = max_response_size;
        Ok(self)
    }

    /// Reads the default timeout.
    ///
    /// # Returns
    ///
    /// Duration in milliseconds for requests that omit `timeout_ms`.
    #[must_use]
    pub const fn default_timeout_ms(self) -> u32 {
        self.default_timeout_ms
    }

    /// Reads the timeout limit.
    ///
    /// # Returns
    ///
    /// Longest timeout a request can specify, in milliseconds.
    #[must_use]
    pub const fn max_timeout_ms(self) -> u32 {
        self.max_timeout_ms
    }

    /// Reads the response size limit.
    ///
    /// # Returns
    ///
    /// Maximum body size in bytes before formatting.
    #[must_use]
    pub const fn max_response_size(self) -> usize {
        self.max_response_size
    }
}

impl Default for WebFetchSettings {
    fn default() -> Self {
        Self::new()
    }
}

/// Formats JSON content for readability.
///
/// # Arguments
///
/// - `json_str`: JSON text to pretty-print.
///
/// # Returns
///
/// Indented JSON, or the original text if parsing or formatting fails.
pub fn format_json(json_str: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(json_str) {
        Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| json_str.to_string()),
        Err(_) => json_str.to_string(),
    }
}

/// Converts HTML to Markdown, filtering out navigation and forms.
///
/// # Arguments
///
/// - `html`: HTML source to convert.
///
/// # Returns
///
/// Markdown, or the original HTML if conversion fails or yields no content.
pub fn html_to_markdown(html: &str) -> String {
    let options = ConversionOptions {
        preprocessing: PreprocessingOptions {
            enabled: true,
            preset: PreprocessingPreset::Aggressive,
            remove_navigation: true,
            remove_forms: true,
        },
        strip_tags: vec![
            "img".into(),
            "svg".into(),
            "script".into(),
            "style".into(),
            "noscript".into(),
        ],
        ..Default::default()
    };

    convert(html, Some(options))
        .ok()
        .and_then(|result: ConversionResult| result.content)
        .unwrap_or_else(|| html.to_string())
}

/// Categorises reqwest errors into appropriate [`ToolError`] variants.
fn categorize_reqwest_error(e: reqwest::Error, url: &str) -> ToolError {
    if e.is_timeout() {
        ToolError::Timeout(format!("Request timed out for {}", url))
    } else if e.is_connect() {
        ToolError::Http(format!("Connection failed for {}: {}", url, e))
    } else if e.is_redirect() {
        ToolError::Http(format!("Too many redirects for {}", url))
    } else {
        ToolError::Http(e.to_string())
    }
}

/// Returns an error if the response size exceeds the maximum.
#[inline]
fn check_size(len: usize, url: &str, max_size: usize) -> ToolResult<()> {
    if len > max_size {
        return Err(ToolError::Http(format!(
            "Response too large: {} bytes (max {}) for {}",
            len, max_size, url
        )));
    }
    Ok(())
}

fn ensure_timeouts(default_timeout_ms: u32, max_timeout_ms: u32) -> ToolResult<()> {
    if default_timeout_ms < MIN_TIMEOUT_MS {
        return Err(ToolError::validation_for(
            "default_timeout_ms",
            format!("default_timeout_ms must be >= {}", MIN_TIMEOUT_MS),
        ));
    }
    if max_timeout_ms < MIN_TIMEOUT_MS {
        return Err(ToolError::validation_for(
            "max_timeout_ms",
            format!("max_timeout_ms must be >= {}", MIN_TIMEOUT_MS),
        ));
    }
    if default_timeout_ms > max_timeout_ms {
        return Err(ToolError::validation_for(
            "default_timeout_ms",
            format!(
                "default_timeout_ms ({default_timeout_ms}) must be <= max_timeout_ms ({max_timeout_ms})"
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::MIN_TIMEOUT_MS;

    // WebFetchSettings tests
    #[test]
    fn webfetch_settings_should_create_standard_defaults() {
        let settings = WebFetchSettings::new();
        assert_eq!(
            settings.default_timeout_ms(),
            webfetch_meta::DEFAULT_TIMEOUT_MS
        );
        assert_eq!(settings.max_timeout_ms(), webfetch_meta::MAX_TIMEOUT_MS);
        assert_eq!(
            settings.max_response_size(),
            webfetch_meta::MAX_RESPONSE_SIZE
        );
    }

    #[test]
    fn webfetch_settings_should_reject_timeout_below_minimum() {
        let below_min = MIN_TIMEOUT_MS - 1;
        assert!(WebFetchSettings::new()
            .with_default_timeout_ms(below_min)
            .is_err());
        assert!(WebFetchSettings::new()
            .with_max_timeout_ms(below_min)
            .is_err());
    }

    #[test]
    fn webfetch_settings_should_reject_default_timeout_above_max_timeout() {
        assert!(WebFetchSettings::new()
            .with_timeouts(30_001, 30_000)
            .is_err());
    }

    #[test]
    fn webfetch_settings_should_reject_zero_max_response_size() {
        assert!(WebFetchSettings::new().with_max_response_size(0).is_err());
    }

    #[test]
    fn html_to_markdown_strips_scripts() {
        let html = "<p>Before</p><script>alert('xss')</script><p>After</p>";
        let result = html_to_markdown(html);
        assert!(!result.contains("alert"));
    }

    #[test]
    fn format_json_prettifies() {
        let json = r#"{"a":1}"#;
        let result = format_json(json);
        assert!(result.contains("\"a\": 1"));
    }

    #[test]
    fn format_json_returns_original_on_invalid() {
        let invalid = "not json";
        assert_eq!(format_json(invalid), "not json");
    }

    #[test]
    fn check_size_ok_for_small_content() {
        assert!(check_size(1000, "http://example.com", 5 * 1024 * 1024).is_ok());
    }

    #[test]
    fn check_size_fails_for_large_content() {
        let max_size = 5 * 1024 * 1024;
        assert!(check_size(max_size + 1, "http://example.com", max_size).is_err());
    }

    // ── Response limits ───────────────────────────────────────────────────────

    #[test]
    fn response_should_check_each_chunk_without_a_length() {
        // Arrange
        let mut body =
            ResponseBody::new("test", 3, StatusCode::OK, &HeaderMap::new(), None).unwrap();
        body.append(b"ab").unwrap();

        // Act
        body.append(&[0xff]).unwrap(); // <- invalid UTF-8 at the byte limit
        let excess = body.append(b"c"); // <- one byte over
        let result = body.finish();

        // Assert
        assert!(matches!(excess, Err(ToolError::Http(_)))); // <- rejected before copying
        assert_eq!(result.content, "ab\u{fffd}");
        assert_eq!(result.byte_length, 3);
    }
}
