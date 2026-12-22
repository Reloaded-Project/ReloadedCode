//! Run shell commands on the host or inside a Linux bubblewrap sandbox.
//!
//! # Public API
//!
//! - [`BashExecutionMode`] selects host or sandbox execution.
//! - [`BashOutput`] holds stdout, stderr and the exit code.
//!
//! ## Re-exports
//!
//! - [`execute_command`] applies request settings and permission rules.
//! - [`execute_command_with_mode`] runs a command with explicit limits.
//!
//! # Linux Sandbox
#![cfg_attr(
    all(feature = "linux-bubblewrap", target_os = "linux"),
    doc = "Enable the `linux-bubblewrap` feature on Linux to wrap commands in a bubblewrap sandbox."
)]
#![cfg_attr(
    all(feature = "linux-bubblewrap", target_os = "linux"),
    doc = "Build a profile with `linux_bwrap_profile::Builder`:"
)]
#![cfg_attr(
    all(feature = "linux-bubblewrap", target_os = "linux"),
    doc = "- `Builder::public_bot` for untrusted input (no network, filtered mounts, cleared env)."
)]
#![cfg_attr(
    all(feature = "linux-bubblewrap", target_os = "linux"),
    doc = "- `Builder::trusted_maintenance` for trusted jobs (network enabled, read-only host rootfs)."
)]
//!
//! See <https://reloaded-project.github.io/ReloadedCode/sandboxing/>
//! for the full operator guide.

use crate::error::{ToolError, ToolResult};
use crate::permissions::Ruleset;
use crate::ToolOutput;
#[cfg(all(feature = "blocking", not(feature = "tokio-local")))]
pub use blocking_impl::{execute_command, execute_command_with_mode};
use core::fmt::Write;
use core::time::Duration;
#[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
pub use reloaded_code_bubblewrap::profile as linux_bwrap_profile;
#[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
use reloaded_code_bubblewrap::{profile::Profile, LinuxBwrapError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::path::Path;
#[cfg(feature = "tokio-local")]
pub use tokio_impl::{execute_command, execute_command_with_mode};

#[cfg(all(feature = "blocking", not(feature = "tokio-local")))]
mod blocking_impl;
#[cfg(feature = "tokio-local")]
mod tokio_impl;

// Enough room for both labels, separators and the longest signed exit code.
const OUTPUT_LABEL_BYTES: usize = "\n[stderr]\n\n[exit code: -2147483648]".len();

/// Execution mode for bash commands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BashExecutionMode {
    #[default]
    Host,

    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    LinuxBwrap(std::sync::Arc<Profile>),
}

/// Result of shell command execution.
#[derive(Debug, Clone, Serialize)]
pub struct BashOutput {
    /// Exit code from the command (None if killed by timeout).
    pub exit_code: Option<i32>,

    /// Standard output from the command.
    pub stdout: String,

    /// Standard error output from the command.
    pub stderr: String,
}

/// Serde-friendly bash request owned by the core crate.
#[derive(Debug, Clone, Deserialize)]
pub struct BashRequest {
    /// The shell command to execute.
    pub command: String,

    /// Optional working directory.
    pub workdir: Option<String>,

    /// Timeout in milliseconds. If omitted, uses the tool's default timeout.
    pub timeout_ms: Option<u32>,
}

/// Runtime settings applied to bash requests.
///
/// When [`BashSettings::permission`] is set, operations may return
/// [`ToolError::PermissionDenied`] if the command is blocked by the ruleset.
#[derive(Debug, Clone, Copy)]
pub struct BashSettings<'a> {
    /// Default timeout when omitted from the request.
    pub default_timeout_ms: u32,

    /// Maximum allowed timeout.
    pub max_timeout_ms: u32,

    /// Default working directory when omitted from the request.
    pub default_workdir: Option<&'a Path>,

    /// Optional permission ruleset applied to command strings.
    ///
    /// When set, blocked commands return [`ToolError::PermissionDenied`].
    pub permission: Option<&'a Ruleset>,
}

impl BashOutput {
    /// Formats command output for the model.
    ///
    /// # Returns
    ///
    /// [`ToolOutput`] with stdout, any stderr under `[stderr]` and any
    /// nonzero exit code.
    pub fn format_output(&self) -> ToolOutput {
        let mut content =
            String::with_capacity(self.stdout.len() + self.stderr.len() + OUTPUT_LABEL_BYTES);
        content.push_str(&self.stdout);
        finish_output(content, &self.stderr, self.exit_code)
    }
}

impl BashRequest {
    /// Parses a shell command request.
    ///
    /// # Arguments
    ///
    /// - `args`: JSON with `command` and optional `workdir` and `timeout_ms`.
    ///
    /// # Returns
    ///
    /// The request for [`execute_command`] to check and run.
    ///
    /// # Errors
    ///
    /// [`ToolError::Json`] if `args` does not match [`BashRequest`].
    pub fn parse(args: Value) -> ToolResult<Self> {
        serde_json::from_value(args).map_err(ToolError::from)
    }
}

impl From<BashOutput> for ToolOutput {
    fn from(output: BashOutput) -> Self {
        finish_output(output.stdout, &output.stderr, output.exit_code)
    }
}

fn finish_output(mut content: String, stderr: &str, exit_code: Option<i32>) -> ToolOutput {
    let error_code = exit_code.filter(|&code| code != 0);
    if !stderr.is_empty() || error_code.is_some() {
        content.reserve_exact(stderr.len() + OUTPUT_LABEL_BYTES);
    }

    if !stderr.is_empty() {
        if !content.is_empty() {
            content.push('\n');
        }

        content.push_str("[stderr]\n");
        content.push_str(stderr);
    }

    if let Some(code) = error_code {
        if !content.is_empty() {
            content.push('\n');
        }

        // Use write! to avoid format! allocation
        let _ = write!(content, "[exit code: {code}]");
    }

    ToolOutput::new(content)
}

#[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
#[inline]
fn map_linux_bwrap_error(error: reloaded_code_bubblewrap::LinuxBwrapError) -> ToolError {
    match error {
        LinuxBwrapError::InvalidPath(message) => ToolError::InvalidPath(message),
        LinuxBwrapError::Execution(message) => ToolError::Execution(message),
    }
}

#[inline]
fn string_from_utf8_or_lossy(bytes: Vec<u8>) -> String {
    match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => match String::from_utf8_lossy(&error.into_bytes()) {
            Cow::Borrowed(text) => text.to_owned(),
            Cow::Owned(text) => text,
        },
    }
}

#[inline]
fn timeout_error_with_kill_failure(message: String, kill_error: Option<String>) -> ToolError {
    match kill_error {
        Some(kill_error) => ToolError::TimeoutWithKillFailure {
            message,
            kill_error,
        },
        None => ToolError::Timeout(message),
    }
}

#[inline]
fn timeout_message_with_buffered_output(
    timeout: Duration,
    stdout_data: &[u8],
    stderr_data: &[u8],
) -> String {
    let stdout = String::from_utf8_lossy(stdout_data);
    let stderr = String::from_utf8_lossy(stderr_data);

    let mut message = String::with_capacity(stdout.len() + stderr.len() + 64);
    let _ = write!(message, "command timed out after {}ms", timeout.as_millis());

    if !stdout.is_empty() {
        message.push('\n');
        message.push_str(&stdout);
    }

    if !stderr.is_empty() {
        if stdout.is_empty() || !stdout.ends_with('\n') {
            message.push('\n');
        }

        message.push_str("[stderr]\n");
        message.push_str(&stderr);
    }

    message
}

#[inline]
fn validate_workdir(workdir: Option<&Path>) -> ToolResult<()> {
    if let Some(dir) = workdir {
        if !dir.is_absolute() {
            return Err(ToolError::InvalidPath(format!(
                "working directory must be an absolute path: {}",
                dir.display()
            )));
        }

        if !dir.is_dir() {
            let msg = if dir.exists() {
                format!("working directory is not a directory: {}", dir.display())
            } else {
                format!("working directory does not exist: {}", dir.display())
            };

            return Err(ToolError::InvalidPath(msg));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Output formatting ─────────────────────────────────────────────────────

    #[test]
    fn output_should_keep_stderr_and_exit_code_after_stdout() {
        // Arrange
        let result = BashOutput {
            stdout: "out".into(),
            stderr: "warning".into(),
            exit_code: Some(2),
        };

        // Act
        let borrowed = result.format_output();
        let output = ToolOutput::from(result);

        // Assert
        assert_eq!(output.content, "out\n[stderr]\nwarning\n[exit code: 2]");
        assert_eq!(borrowed.content, output.content);
        assert!(!borrowed.truncated && !output.truncated);
    }

    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    #[test]
    fn bwrap_error_mapping_preserves_variants() {
        let mapped = map_linux_bwrap_error(reloaded_code_bubblewrap::LinuxBwrapError::Execution(
            "bwrap missing".to_string(),
        ));
        assert!(matches!(mapped, ToolError::Execution(m) if m.contains("bwrap")));

        let mapped = map_linux_bwrap_error(reloaded_code_bubblewrap::LinuxBwrapError::InvalidPath(
            "bad path".to_string(),
        ));
        assert!(matches!(mapped, ToolError::InvalidPath(m) if m.contains("bad")));
    }
}
