//! # Agent Loading Errors
//!
//! Errors returned while reading, parsing, or validating agent definitions.
//!
//! ## Variants
//! - [`AgentLoadError::Io`] for file and directory I/O failures.
//! - [`AgentLoadError::Parse`] for frontmatter parsing failures.
//! - [`AgentLoadError::SchemaValidation`] for unsupported/invalid schema data.
//!
//! ## Path Semantics
//! - `path: Some(...)` for file-based sources.
//! - `path: None` for in-memory sources (rendered as `<memory>`).

use crate::parser::AgentParseError;
use std::fmt;
use std::path::PathBuf;

/// Result type alias for agent configuration operations.
pub type AgentLoadResult<T> = Result<T, AgentLoadError>;

/// Error type for agent configuration operations.
#[derive(Debug)]
pub enum AgentLoadError {
    /// File I/O failed.
    Io {
        /// Path that failed to read, or None for in-memory sources.
        path: Option<PathBuf>,
        /// Underlying I/O error.
        source: std::io::Error,
    },

    /// Frontmatter parsing failed.
    Parse {
        /// Path that failed to parse, or None for in-memory sources.
        path: Option<PathBuf>,
        /// Underlying parse error.
        source: AgentParseError,
    },

    /// Schema validation failed.
    SchemaValidation {
        /// Path with invalid schema, or None for in-memory sources.
        path: Option<PathBuf>,
        /// Validation error message.
        message: String,
    },
}

impl AgentLoadError {
    /// Creates an error for a failed file read or directory scan.
    ///
    /// # Arguments
    ///
    /// - `path`: Affected path, or [`None`] for an in-memory source.
    /// - `source`: Underlying I/O error.
    ///
    /// # Returns
    ///
    /// An [`AgentLoadError::Io`] with the original cause.
    pub fn io(path: Option<PathBuf>, source: std::io::Error) -> Self {
        Self::Io { path, source }
    }

    /// Creates an error for invalid agent frontmatter.
    ///
    /// # Arguments
    ///
    /// - `path`: Agent file, or [`None`] for an in-memory source.
    /// - `source`: Underlying parser error.
    ///
    /// # Returns
    ///
    /// An [`AgentLoadError::Parse`] with the original cause.
    pub fn parse(path: Option<PathBuf>, source: AgentParseError) -> Self {
        Self::Parse { path, source }
    }

    /// Creates an error for an invalid agent definition.
    ///
    /// # Arguments
    ///
    /// - `path`: Agent file, or [`None`] for an in-memory source.
    /// - `message`: Explanation of the failed validation rule.
    ///
    /// # Returns
    ///
    /// An [`AgentLoadError::SchemaValidation`] with the supplied message.
    pub fn schema_validation(path: Option<PathBuf>, message: impl Into<String>) -> Self {
        Self::SchemaValidation {
            path,
            message: message.into(),
        }
    }
}

impl fmt::Display for AgentLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AgentLoadError::Io { path, source } => {
                let path_str = path
                    .as_deref()
                    .map_or("<memory>", |p| p.to_str().unwrap_or("<invalid>"));
                write!(f, "I/O error reading {path_str}: {source}")
            }
            AgentLoadError::Parse { path, source } => {
                let path_str = path
                    .as_deref()
                    .map_or("<memory>", |p| p.to_str().unwrap_or("<invalid>"));
                write!(f, "parse error in {path_str}: {source}")
            }
            AgentLoadError::SchemaValidation { path, message } => {
                let path_str = path
                    .as_deref()
                    .map_or("<memory>", |p| p.to_str().unwrap_or("<invalid>"));
                write!(f, "schema validation failed in {path_str}: {message}")
            }
        }
    }
}

impl core::error::Error for AgentLoadError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            AgentLoadError::Io { source, .. } => Some(source),
            AgentLoadError::Parse { source, .. } => Some(source),
            AgentLoadError::SchemaValidation { .. } => None,
        }
    }
}
