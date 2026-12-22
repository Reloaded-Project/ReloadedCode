//! Blocking `process-wrap` integration for bubblewrap execution.
//!
//! # Public API
//!
//! [`build_command_wrap`] builds the blocking command.

use super::wrap_command;
use crate::{LinuxBwrapError, Profile};
use process_wrap::std::{CommandWrap, ProcessGroup};
use std::path::Path;
use std::process::Stdio;

/// Builds a sync [`CommandWrap`] from a [`Profile`].
///
/// # Arguments
///
/// - `profile`: Validated sandbox settings.
/// - `command`: Shell command to run inside the sandbox.
/// - `workdir`: Host working directory, or [`None`] for the workspace.
///
/// # Returns
///
/// A command ready to start a new process group with null stdin and
/// piped stdout and stderr.
///
/// # Errors
///
/// [`LinuxBwrapError::InvalidPath`] if `workdir` is relative, missing,
/// not a directory, or hidden from the sandbox.
pub fn build_command_wrap(
    profile: &Profile,
    command: &str,
    workdir: Option<&Path>,
) -> Result<CommandWrap, LinuxBwrapError> {
    let wrapped = wrap_command(profile, command, workdir)?;

    let mut wrap = CommandWrap::with_new(wrapped.program(), |cmd| {
        cmd.args(wrapped.args());
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    });
    wrap.wrap(ProcessGroup::leader());
    Ok(wrap)
}
