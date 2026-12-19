//! Tokio-based async web content fetching.

use super::{categorize_reqwest_error, ResponseBody, WebFetchOutput};
use crate::error::{ToolError, ToolResult};

/// Fetches content from a URL and returns processed content.
///
/// - HTML is converted to markdown
/// - JSON is pretty-printed
/// - Other content types returned as-is
/// - Response size is limited to `max_response_size` bytes
///
/// # Arguments
/// - `client`: Async HTTP client used to perform the request.
/// - `request`: The fetch request containing the URL and optional timeout.
/// - `settings`: Runtime settings that determine the default timeout and the
///   maximum allowed timeout and response size.
///
/// # Returns
/// Formatted content, content type and original byte length.
///
/// # Errors
/// - [`ToolError::Http`] for a failed request, unsuccessful status or oversized body.
/// - [`ToolError::Timeout`] if sending the request times out.
/// - [`ToolError::Validation`] if the timeout is zero or exceeds the maximum.
pub async fn fetch_url(
    client: &reqwest::Client,
    request: super::WebFetchRequest,
    settings: super::WebFetchSettings,
) -> ToolResult<WebFetchOutput> {
    let timeout = settings.timeout(request.timeout_ms)?;
    let mut response = client
        .get(&request.url)
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| categorize_reqwest_error(e, &request.url))?;

    let mut body = ResponseBody::new(
        &request.url,
        settings.max_response_size(),
        response.status(),
        response.headers(),
        response.content_length(),
    )?;

    // Stream response body with incremental size checks to avoid memory exhaustion
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| ToolError::Http(e.to_string()))?
    {
        body.append(&chunk)?;
    }

    Ok(body.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::webfetch::WebFetchSettings;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_settings() -> WebFetchSettings {
        WebFetchSettings::new()
            .with_timeouts(5_000, 10_000)
            .unwrap()
    }

    fn test_client() -> reqwest::Client {
        reqwest::Client::builder()
            .build()
            .expect("client build failed")
    }

    #[tokio::test]
    async fn fetches_plain_text() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/text"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes("Hello, world!")
                    .insert_header("content-type", "text/plain"),
            )
            .mount(&server)
            .await;

        let client = test_client();
        let result = fetch_url(
            &client,
            super::super::WebFetchRequest {
                url: format!("{}/text", server.uri()),
                timeout_ms: None,
            },
            test_settings(),
        )
        .await
        .unwrap();

        assert!(result.content.contains("Hello, world!"));
        assert!(result.content_type.contains("text/plain"));
    }

    #[tokio::test]
    async fn converts_html_to_markdown() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/html"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes("<h1>Hello</h1><p>World</p>")
                    .insert_header("content-type", "text/html"),
            )
            .mount(&server)
            .await;

        let client = test_client();
        let result = fetch_url(
            &client,
            super::super::WebFetchRequest {
                url: format!("{}/html", server.uri()),
                timeout_ms: None,
            },
            test_settings(),
        )
        .await
        .unwrap();

        assert!(result.content.contains("Hello"));
        assert!(!result.content.contains("<h1>"));
    }

    #[tokio::test]
    async fn formats_json() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/json"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"key":"value"})),
            )
            .mount(&server)
            .await;

        let client = test_client();
        let result = fetch_url(
            &client,
            super::super::WebFetchRequest {
                url: format!("{}/json", server.uri()),
                timeout_ms: None,
            },
            test_settings(),
        )
        .await
        .unwrap();

        assert!(result.content.contains("\"key\""));
    }

    #[tokio::test]
    async fn handles_404() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/notfound"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let client = test_client();
        let result = fetch_url(
            &client,
            super::super::WebFetchRequest {
                url: format!("{}/notfound", server.uri()),
                timeout_ms: None,
            },
            test_settings(),
        )
        .await;

        assert!(matches!(result, Err(ToolError::Http(_))));
    }

    #[tokio::test]
    async fn rejects_timeout_zero() {
        let client = test_client();
        let result = fetch_url(
            &client,
            super::super::WebFetchRequest {
                url: "http://localhost:1".to_string(),
                timeout_ms: Some(0),
            },
            test_settings(),
        )
        .await;
        assert!(matches!(result, Err(ToolError::Validation { .. })));
    }

    #[tokio::test]
    async fn rejects_timeout_exceeding_max() {
        let client = test_client();
        let result = fetch_url(
            &client,
            super::super::WebFetchRequest {
                url: "http://localhost:1".to_string(),
                timeout_ms: Some(11_000),
            },
            test_settings(),
        )
        .await;
        assert!(matches!(result, Err(ToolError::Validation { .. })));
    }
}
