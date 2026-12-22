//! Blocking/sync filesystem operations.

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
pub fn create_dir_all(path: impl AsRef<Path>) -> ToolResult<()> {
    Ok(std::fs::create_dir_all(path)?)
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
pub fn open_buffered(
    path: impl AsRef<Path>,
    capacity: usize,
) -> ToolResult<std::io::BufReader<std::fs::File>> {
    let file = std::fs::File::open(path)?;
    Ok(std::io::BufReader::with_capacity(capacity, file))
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
pub fn read_to_string(path: impl AsRef<Path>) -> ToolResult<String> {
    Ok(std::fs::read_to_string(path)?)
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
pub fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> ToolResult<()> {
    Ok(std::fs::write(path, contents)?)
}
