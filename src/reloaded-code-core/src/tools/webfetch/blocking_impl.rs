//! Blocking web content fetching.

use super::{categorize_reqwest_error, ResponseBody, WebFetchOutput};
use crate::error::{ToolError, ToolResult};
use std::io::{BufRead, BufReader};

/// Fetches content from a URL and returns processed content.
///
/// - HTML is converted to markdown
/// - JSON is pretty-printed
/// - Other content types returned as-is
/// - Response size is limited to `max_response_size` bytes
///
/// # Arguments
/// - `client`: Blocking HTTP client used to perform the request.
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
pub fn fetch_url(
    client: &reqwest::blocking::Client,
    request: super::WebFetchRequest,
    settings: super::WebFetchSettings,
) -> ToolResult<WebFetchOutput> {
    let timeout = settings.timeout(request.timeout_ms)?;
    let response = client
        .get(&request.url)
        .timeout(timeout)
        .send()
        .map_err(|e| categorize_reqwest_error(e, &request.url))?;

    let mut body = ResponseBody::new(
        &request.url,
        settings.max_response_size(),
        response.status(),
        response.headers(),
        response.content_length(),
    )?;

    // Stream response body with incremental size checks to avoid memory exhaustion
    const BUFFER_SIZE: usize = 65536;
    let mut reader = BufReader::with_capacity(BUFFER_SIZE, response);

    loop {
        let chunk = reader
            .fill_buf()
            .map_err(|e| ToolError::Http(e.to_string()))?;
        if chunk.is_empty() {
            break;
        }

        let n = chunk.len();
        body.append(chunk)?;
        reader.consume(n);
    }

    Ok(body.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::webfetch::WebFetchSettings;
    use rstest::rstest;
    use std::sync::mpsc;
    use std::sync::Arc;
    use tokio::runtime::Runtime;
    use tokio::sync::Notify;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_settings() -> WebFetchSettings {
        WebFetchSettings::new()
            .with_timeouts(10_000, 20_000)
            .unwrap()
    }

    fn test_client() -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .build()
            .expect("client build failed")
    }

    /// Handle to a running mock server. When dropped, signals the server to shut down
    /// and waits for the server thread to exit, ensuring proper cleanup.
    struct MockServerHandle {
        uri: String,
        shutdown: Arc<Notify>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl MockServerHandle {
        fn uri(&self) -> &str {
            &self.uri
        }
    }

    impl Drop for MockServerHandle {
        fn drop(&mut self) {
            self.shutdown.notify_one();
            if let Some(thread) = self.thread.take() {
                thread.join().ok();
            }
        }
    }

    /// Starts a wiremock server in a dedicated tokio thread for blocking tests.
    /// Returns a handle that shuts down the server and joins the thread when dropped.
    fn start_mock_server(
        setup: impl for<'a> FnOnce(
                &'a MockServer,
            )
                -> core::pin::Pin<Box<dyn core::future::Future<Output = ()> + Send + 'a>>
            + Send
            + 'static,
    ) -> MockServerHandle {
        let (tx, rx) = mpsc::channel::<String>();
        let shutdown = Arc::new(Notify::new());
        let shutdown_clone = shutdown.clone();

        let thread = std::thread::spawn(move || {
            let rt = Runtime::new().expect("Failed to create tokio runtime");
            rt.block_on(async {
                let server = MockServer::start().await;
                let uri = server.uri();
                setup(&server).await;
                tx.send(uri).expect("Failed to send server URI");
                // Wait for shutdown signal
                shutdown_clone.notified().await;
            })
        });

        let uri = rx.recv().expect("Failed to receive server URI");
        MockServerHandle {
            uri,
            shutdown,
            thread: Some(thread),
        }
    }

    /// Verifies that invalid timeout values are rejected before making any
    /// network request. The URL is intentionally unreachable.
    #[rstest]
    #[case::zero_timeout(0, 10_000)]
    #[case::exceeds_max(21_000, 20_000)]
    fn rejects_invalid_timeout(#[case] timeout_ms: u32, #[case] max_timeout_ms: u32) {
        let client = test_client();
        let settings = WebFetchSettings::new()
            .with_timeouts(5_000, max_timeout_ms)
            .unwrap();

        let result = fetch_url(
            &client,
            super::super::WebFetchRequest {
                url: "http://localhost:1".to_string(),
                timeout_ms: Some(timeout_ms),
            },
            settings,
        );

        assert!(matches!(result, Err(ToolError::Validation { .. })));
    }

    #[test]
    fn fetches_plain_text() {
        let server = start_mock_server(|mock_server| {
            Box::pin(async move {
                Mock::given(method("GET"))
                    .and(path("/robots.txt"))
                    .respond_with(
                        ResponseTemplate::new(200)
                            .set_body_bytes("User-agent: *\nDisallow: /")
                            .insert_header("content-type", "text/plain"),
                    )
                    .mount(&mock_server)
                    .await;
            })
        });

        let client = test_client();
        let result = fetch_url(
            &client,
            super::super::WebFetchRequest {
                url: format!("{}/robots.txt", server.uri()),
                timeout_ms: None,
            },
            test_settings(),
        );

        let output = result.expect("Should successfully fetch");
        assert!(output.content.contains("User-agent"));
        assert!(output.content_type.contains("text/plain"));
    }

    #[test]
    fn handles_404() {
        let server = start_mock_server(|mock_server| {
            Box::pin(async move {
                Mock::given(method("GET"))
                    .and(path("/not-found"))
                    .respond_with(ResponseTemplate::new(404))
                    .mount(&mock_server)
                    .await;
            })
        });

        let client = test_client();
        let result = fetch_url(
            &client,
            super::super::WebFetchRequest {
                url: format!("{}/not-found", server.uri()),
                timeout_ms: None,
            },
            test_settings(),
        );

        assert!(
            matches!(result, Err(ToolError::Http(_))),
            "Should return HTTP error for 404"
        );
    }
}
