//! File editing tool with exact string replacement.

use crate::error::{ToolError, ToolResult};
use crate::fs;
use crate::path::PathResolver;
use crate::tool_metadata::edit as edit_meta;
use memchr::memmem;
use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

/// Errors specific to edit tools.
#[derive(Debug, Error)]
pub enum EditError {
    /// I/O or path validation error.
    #[error(transparent)]
    Tool(#[from] ToolError),

    /// The old_string parameter was empty.
    #[error("old_string must not be empty")]
    EmptyOldString,

    /// The old_string and new_string are identical.
    #[error("old_string and new_string must be different")]
    IdenticalStrings,

    /// The old_string was not found in the file.
    #[error("old_string not found in file content")]
    NotFound,

    /// Multiple matches found when replace_all is false.
    ///
    /// This variant intentionally does not include an exact count so single-replace
    /// mode can stop searching as soon as it finds a second match.
    #[error(
        "old_string found multiple times and requires more code context to uniquely identify the intended match"
    )]
    AmbiguousMatch,
}

/// Serde-friendly edit request owned by the core crate.
#[derive(Debug, Deserialize)]
pub struct EditRequest {
    pub file_path: String,
    pub old_string: String,
    pub new_string: String,

    #[serde(default = "edit_meta::default_replace_all")]
    pub replace_all: bool,
}

/// Runtime settings for edit requests.
///
/// Reserved for future use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditSettings {}

impl EditRequest {
    /// Parses an edit request.
    ///
    /// # Arguments
    ///
    /// - `args`: JSON with `file_path`, `old_string`, `new_string` and
    ///   optional `replace_all`.
    ///
    /// # Returns
    ///
    /// The request for [`edit_file`] to validate and apply.
    ///
    /// # Errors
    ///
    /// [`ToolError::Json`] if `args` does not match [`EditRequest`].
    pub fn parse(args: Value) -> ToolResult<Self> {
        serde_json::from_value(args).map_err(ToolError::from)
    }
}

impl EditSettings {
    /// Creates default edit settings.
    #[must_use]
    pub fn new() -> Self {
        Self {}
    }
}

impl From<std::io::Error> for EditError {
    fn from(e: std::io::Error) -> Self {
        EditError::Tool(ToolError::from(e))
    }
}

impl From<EditError> for ToolError {
    fn from(err: EditError) -> Self {
        match err {
            EditError::Tool(tool_err) => tool_err,
            validation => ToolError::validation_for("old_string", validation.to_string()),
        }
    }
}

/// Performs exact string replacement in a file.
///
/// # Arguments
///
/// - `resolver`: resolves `request.file_path` to a filesystem path.
/// - `request`: file, search text, replacement and `replace_all` flag.
/// - `_settings`: unused.
///
/// # Returns
///
/// A message with the number of replacements.
///
/// # Errors
///
/// - [`EditError::AmbiguousMatch`] for multiple matches in single-edit mode,
///   including overlaps.
/// - [`EditError::EmptyOldString`] if `old_string` is empty.
/// - [`EditError::IdenticalStrings`] if the replacement matches `old_string`.
/// - [`EditError::NotFound`] if the file does not contain `old_string`.
/// - [`EditError::Tool`] if path resolution, reading or writing fails.
#[maybe_async::maybe_async]
pub async fn edit_file<R: PathResolver>(
    resolver: &R,
    request: EditRequest,
    _settings: &EditSettings,
) -> Result<String, EditError> {
    if request.old_string.is_empty() {
        return Err(EditError::EmptyOldString);
    }

    if request.old_string == request.new_string {
        return Err(EditError::IdenticalStrings);
    }

    let path = resolver.resolve(&request.file_path)?;
    let mut content = fs::read_to_string(&path).await?;

    let (new_content, replacement_count) = if request.replace_all {
        // Single-pass: build the result string while counting every match.
        let mut result = String::with_capacity(content.len());
        let mut last_end = 0;
        let mut count: usize = 0;
        for idx in memmem::find_iter(content.as_bytes(), request.old_string.as_bytes()) {
            result.push_str(&content[last_end..idx]);
            result.push_str(&request.new_string);
            last_end = idx + request.old_string.len();
            count += 1;
        }

        if count == 0 {
            return Err(EditError::NotFound);
        }

        result.push_str(&content[last_end..]);
        (result, count)
    } else {
        let start = content
            .find(&request.old_string)
            .ok_or(EditError::NotFound)?;

        // Advance one character to catch overlaps: "aa" starts at 0 and 1 in "aaa".
        let next = content.ceil_char_boundary(start + 1);
        if content[next..].contains(&request.old_string) {
            return Err(EditError::AmbiguousMatch);
        }

        content.replace_range(start..start + request.old_string.len(), &request.new_string);
        (content, 1)
    };

    fs::write(&path, &new_content).await?;

    Ok(format!(
        "Successfully replaced {replacement_count} occurrence(s)"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::AbsolutePathResolver;
    use rstest::rstest;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn create_temp_file(content: &str) -> NamedTempFile {
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(content.as_bytes()).unwrap();
        file.flush().unwrap();
        file
    }

    #[maybe_async::maybe_async]
    #[rstest]
    #[case::multibyte_single("hello 世界", "世界", "rust", false, "hello rust", 1)]
    #[case::non_overlapping_bulk("aaa aa", "aa", "b", true, "ba b", 2)]
    #[cfg_attr(feature = "tokio-local", tokio::test)]
    async fn edit_should_replace_and_count_matches(
        #[case] content: &str,
        #[case] old: &str,
        #[case] new: &str,
        #[case] replace_all: bool,
        #[case] expected: &str,
        #[case] count: usize,
    ) {
        // Arrange
        let file = create_temp_file(content);
        let request = EditRequest {
            file_path: file.path().to_str().unwrap().into(),
            old_string: old.into(),
            new_string: new.into(),
            replace_all,
        };

        // Act
        let result = edit_file(&AbsolutePathResolver, request, &EditSettings::new())
            .await
            .unwrap();

        // Assert
        assert_eq!(std::fs::read_to_string(file.path()).unwrap(), expected);
        assert_eq!(
            result,
            format!("Successfully replaced {count} occurrence(s)")
        );
    }

    #[maybe_async::test(feature = "blocking", async(feature = "tokio-local", tokio::test))]
    async fn not_found_returns_error() {
        let file = create_temp_file("hello world");
        let resolver = AbsolutePathResolver;

        let err = edit_file(
            &resolver,
            EditRequest {
                file_path: file.path().to_str().unwrap().to_string(),
                old_string: "missing".to_string(),
                new_string: "x".to_string(),
                replace_all: false,
            },
            &EditSettings::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, EditError::NotFound));
    }

    #[maybe_async::test(feature = "blocking", async(feature = "tokio-local", tokio::test))]
    async fn overlapping_match_is_ambiguous() {
        let file = create_temp_file("aaa");
        let resolver = AbsolutePathResolver;

        let err = edit_file(
            &resolver,
            EditRequest {
                file_path: file.path().to_str().unwrap().to_string(),
                old_string: "aa".to_string(),
                new_string: "x".to_string(),
                replace_all: false,
            },
            &EditSettings::new(),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, EditError::AmbiguousMatch),
            "expected AmbiguousMatch for overlapping occurrences of 'aa' in 'aaa', got {:?}",
            err
        );
    }
}
