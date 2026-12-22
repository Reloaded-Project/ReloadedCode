//! Tokio-based async filesystem operations.

use crate::error::ToolResult;
use std::path::Path;

/// Creates a directory and all parent directories.
///
/// # Arguments
///
/// - `path`: directory to create.
///
/// # Returns
///
/// [`Ok`] if the directory was created or already exists.
///
/// # Errors
///
/// - [`ToolError::Io`]: the directory or a parent could not be created.
///
/// [`ToolError::Io`]: crate::error::ToolError::Io
pub async fn create_dir_all(path: impl AsRef<Path>) -> ToolResult<()> {
    Ok(tokio::fs::create_dir_all(path).await?)
}

/// Opens a file for buffered reading.
///
/// # Arguments
///
/// - `path`: file to open.
/// - `capacity`: buffer capacity in bytes.
///
/// # Returns
///
/// A buffered reader positioned at the start of the file.
///
/// # Errors
///
/// - [`ToolError::Io`]: the file could not be opened for reading.
///
/// [`ToolError::Io`]: crate::error::ToolError::Io
pub async fn open_buffered(
    path: impl AsRef<Path>,
    capacity: usize,
) -> ToolResult<tokio::io::BufReader<tokio::fs::File>> {
    let file = tokio::fs::File::open(path).await?;
    Ok(tokio::io::BufReader::with_capacity(capacity, file))
}

/// Reads a UTF-8 text file.
///
/// # Arguments
///
/// - `path`: file to read.
///
/// # Returns
///
/// The full text, including any trailing newline.
///
/// # Errors
///
/// - [`ToolError::Io`]: the file could not be read or contains invalid UTF-8.
///
/// [`ToolError::Io`]: crate::error::ToolError::Io
pub async fn read_to_string(path: impl AsRef<Path>) -> ToolResult<String> {
    Ok(tokio::fs::read_to_string(path).await?)
}

/// Creates a file or replaces its contents.
///
/// # Arguments
///
/// - `path`: destination file in an existing directory.
/// - `contents`: bytes to write.
///
/// # Returns
///
/// [`Ok`] when all bytes have been written.
///
/// # Errors
///
/// - [`ToolError::Io`]: the file could not be opened or written.
///
/// [`ToolError::Io`]: crate::error::ToolError::Io
pub async fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> ToolResult<()> {
    Ok(tokio::fs::write(path, contents).await?)
}
