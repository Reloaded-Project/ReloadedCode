//! File writing operation.

use crate::error::{ToolError, ToolResult};
use crate::fs;
use crate::path::PathResolver;
use serde::Deserialize;
use serde_json::Value;

/// Serde-friendly write request owned by the core crate.
#[derive(Debug, Deserialize)]
pub struct WriteRequest {
    pub file_path: String,
    pub content: String,
}

/// Runtime settings for write requests.
///
/// Reserved for future use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteSettings {}

impl WriteRequest {
    /// Parses a file write request.
    ///
    /// # Arguments
    ///
    /// - `args`: JSON with `file_path` and `content` strings.
    ///
    /// # Returns
    ///
    /// The target path and text for [`write_file`].
    ///
    /// # Errors
    ///
    /// [`ToolError::Json`] if `args` does not match [`WriteRequest`].
    pub fn parse(args: Value) -> ToolResult<Self> {
        serde_json::from_value(args).map_err(ToolError::from)
    }
}

impl WriteSettings {
    /// Creates default write settings.
    #[must_use]
    pub fn new() -> Self {
        Self {}
    }
}

/// Creates or overwrites a file, creating parent directories as needed.
///
/// # Arguments
///
/// - `resolver`: resolves `request.file_path` to an absolute path.
/// - `request`: target path and file contents.
/// - `_settings`: unused.
///
/// # Returns
///
/// A message with the byte count and resolved path.
///
/// # Errors
///
/// - The resolver's error if it rejects `request.file_path`.
/// - [`ToolError::Io`] if creating a directory or writing the file fails.
#[maybe_async::maybe_async]
pub async fn write_file<R: PathResolver>(
    resolver: &R,
    request: WriteRequest,
    _settings: &WriteSettings,
) -> ToolResult<String> {
    let path = resolver.resolve(&request.file_path)?;

    // Create parent directories if they don't exist
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).await?;
        }
    }

    fs::write(&path, request.content.as_bytes()).await?;

    let len = request.content.len();

    // Reserve 32 bytes for the message, 20 for the byte count, then the path.
    let mut out = String::with_capacity(32 + 20 + path.as_os_str().len());
    let _ = core::fmt::write(
        &mut out,
        core::format_args!("Successfully wrote {} bytes to {}", len, path.display()),
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::AbsolutePathResolver;
    use tempfile::TempDir;

    #[maybe_async::test(feature = "blocking", async(feature = "tokio-local", tokio::test))]
    async fn write_creates_new_file() {
        let temp = TempDir::new().unwrap();
        let file_path = temp.path().join("new_file.txt");
        let resolver = AbsolutePathResolver;

        let result = write_file(
            &resolver,
            WriteRequest {
                file_path: file_path.to_str().unwrap().to_string(),
                content: "hello world".to_string(),
            },
            &WriteSettings::new(),
        )
        .await
        .unwrap();

        assert!(result.contains("11 bytes"));
        assert_eq!(std::fs::read_to_string(&file_path).unwrap(), "hello world");
    }

    #[maybe_async::test(feature = "blocking", async(feature = "tokio-local", tokio::test))]
    async fn write_creates_parent_directories() {
        let temp = TempDir::new().unwrap();
        let file_path = temp.path().join("a/b/c/deep.txt");
        let resolver = AbsolutePathResolver;

        write_file(
            &resolver,
            WriteRequest {
                file_path: file_path.to_str().unwrap().to_string(),
                content: "nested".to_string(),
            },
            &WriteSettings::new(),
        )
        .await
        .unwrap();

        assert!(file_path.exists());
    }
}
