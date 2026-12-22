//! Tokio-based async shell command execution.

use super::{
    string_from_utf8_or_lossy, timeout_error_with_kill_failure,
    timeout_message_with_buffered_output, validate_workdir, BashExecutionMode, BashOutput,
};
use crate::error::{ToolError, ToolResult};
use crate::permissions_ext::OptionRulesetExt;
use crate::tool_metadata::bash as bash_meta;
use core::time::Duration;
use process_wrap::tokio::*;
#[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
use reloaded_code_bubblewrap::wrap::tokio as linux_bwrap_wrap;
use std::path::Path;
use std::process::Stdio;
use tokio::io::AsyncReadExt;
use tokio::sync::oneshot;
use tokio::time::Instant;

/// Maximum time to wait for pipe drains after timeout kill.
const PIPE_DRAIN_GRACE_PERIOD: Duration = Duration::from_millis(100);

// Kill the whole group or Windows job if Tokio shuts down during a command.
struct RunningChild(Box<dyn ChildWrapper>);

impl RunningChild {
    async fn capture(
        &mut self,
        deadline: Instant,
        timeout: Duration,
        mut cancelled: oneshot::Receiver<()>,
    ) -> ToolResult<BashOutput> {
        let child = &mut *self.0;
        let mut stdout = child.stdout().take().expect("stdout was piped");
        let mut stderr = child.stderr().take().expect("stderr was piped");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let status = {
            // Keep the group leader until both pipes close. A background command
            // can keep writing after the shell exits.
            let drains = async {
                // Drain both pipes while waiting so a full pipe cannot block the child.
                let _ = tokio::join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err));
            };

            tokio::pin!(drains);
            let mut drained = false;
            tokio::select! {
                biased;
                _ = &mut cancelled => {
                    stop_command(child).await?;
                    return Err(ToolError::Execution("command cancelled".into()));
                }
                _ = tokio::time::sleep_until(deadline) => {
                    // Timeout: explicitly kill the process tree (Job Object on Windows,
                    // process group on Unix), then briefly await pipe drains for buffered output.
                    let error = stop_command(child).await.err();
                    if !drained {
                        let _ = tokio::time::timeout(PIPE_DRAIN_GRACE_PERIOD, &mut drains).await;
                    }

                    Err(error)
                }
                result = async {
                    (&mut drains).await;
                    drained = true;
                    child.wait().await
                } => Ok(result?),
            }
        };

        match status {
            Ok(status) => Ok(BashOutput {
                exit_code: status.code(),
                stdout: string_from_utf8_or_lossy(out),
                stderr: string_from_utf8_or_lossy(err),
            }),
            Err(error) => Err(timeout_error_with_kill_failure(
                timeout_message_with_buffered_output(timeout, &out, &err),
                error.map(|e| e.to_string()),
            )),
        }
    }
}

impl Drop for RunningChild {
    fn drop(&mut self) {
        if self.0.id().is_some() {
            let _ = self.0.start_kill();
        }
    }
}

/// Checks permissions and runs a shell command.
///
/// # Arguments
///
/// - `mode`: host or Linux sandbox.
/// - `request`: command with optional working directory and timeout.
/// - `settings`: permission rules, default directory and timeout limits.
///
/// # Returns
///
/// Captured stdout, stderr and exit code, even for a nonzero exit.
///
/// # Errors
///
/// - [`ToolError::PermissionDenied`] if the rules block the command.
/// - Errors from [`execute_command_with_mode`] after permission checks.
pub async fn execute_command(
    mode: &BashExecutionMode,
    request: super::BashRequest,
    settings: super::BashSettings<'_>,
) -> ToolResult<BashOutput> {
    settings
        .permission
        .check(bash_meta::NAME, &request.command)?;

    let workdir = request
        .workdir
        .as_deref()
        .map(Path::new)
        .or(settings.default_workdir);
    let timeout_ms = request.timeout_ms.unwrap_or(settings.default_timeout_ms);

    execute_command_with_mode(
        mode,
        &request.command,
        workdir,
        timeout_ms,
        settings.max_timeout_ms,
    )
    .await
}

/// Runs a shell command without checking permission rules.
///
/// # Arguments
///
/// - `mode`: host or Linux sandbox.
/// - `command`: shell input for Bash on Unix or `cmd` on Windows.
/// - `workdir`: optional absolute path to an existing directory.
/// - `timeout_ms`: time to allow the command, in milliseconds.
/// - `max_timeout_ms`: longest allowed timeout in milliseconds.
///
/// # Returns
///
/// Captured stdout, stderr and exit code, even for a nonzero exit.
///
/// # Errors
///
/// - [`ToolError::Validation`] if the timeout is zero or exceeds the maximum.
/// - [`ToolError::InvalidPath`] for an invalid working directory.
/// - [`ToolError::Execution`] if process handling fails or `bwrap` is unusable.
/// - [`ToolError::Timeout`] if the command exceeds its deadline.
/// - [`ToolError::TimeoutWithKillFailure`] if termination also fails.
///
/// # Remarks
///
/// On timeout, termination targets the Unix process group or Windows job.
/// Dropping the command future also stops the command.
pub async fn execute_command_with_mode(
    mode: &BashExecutionMode,
    command: &str,
    workdir: Option<&Path>,
    timeout_ms: u32,
    max_timeout_ms: u32,
) -> ToolResult<BashOutput> {
    // Validate timeout_ms
    if timeout_ms == 0 {
        return Err(ToolError::validation_for(
            "timeout_ms",
            "timeout_ms must be at least 1",
        ));
    }

    if timeout_ms > max_timeout_ms {
        return Err(ToolError::validation_for(
            "timeout_ms",
            format!(
                "timeout_ms exceeds maximum allowed value of {}",
                max_timeout_ms
            ),
        ));
    }

    let timeout = Duration::from_millis(timeout_ms as u64);
    let wrap = match mode {
        BashExecutionMode::Host => build_host_wrap(command, workdir),
        #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
        BashExecutionMode::LinuxBwrap(config) => {
            linux_bwrap_wrap::build_command_wrap(config, command, workdir)
                .map_err(super::map_linux_bwrap_error)
        }
    }?;
    run_wrapped_command(wrap, timeout).await
}

/// Drains both pipes while waiting for a host or sandbox command to finish.
pub(in crate::tools::bash) async fn run_wrapped_command(
    mut wrap: CommandWrap,
    timeout: Duration,
) -> ToolResult<BashOutput> {
    wrap.wrap(KillOnDrop);
    let child = wrap
        .spawn()
        .map_err(|e| ToolError::Execution(e.to_string()))?;
    let mut child = RunningChild(child);
    let deadline = Instant::now() + timeout;

    // The timeout must keep running even if the caller stops polling the stream.
    let (cancel, cancelled) = oneshot::channel();
    let task = tokio::spawn(async move { child.capture(deadline, timeout, cancelled).await });
    let result = task
        .await
        .map_err(|e| ToolError::Execution(e.to_string()))?;
    drop(cancel);
    result
}

fn build_host_wrap(command: &str, workdir: Option<&Path>) -> ToolResult<CommandWrap> {
    validate_workdir(workdir)?;

    #[cfg(windows)]
    let mut wrap = CommandWrap::with_new("cmd", |cmd| {
        cmd.args(["/C", command]);
        if let Some(dir) = workdir {
            cmd.current_dir(dir);
        }

        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    });

    #[cfg(not(windows))]
    let mut wrap = CommandWrap::with_new("bash", |cmd| {
        cmd.args(["-c", command]);
        if let Some(dir) = workdir {
            cmd.current_dir(dir);
        }

        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    });

    #[cfg(windows)]
    wrap.wrap(JobObject);
    #[cfg(unix)]
    wrap.wrap(ProcessGroup::leader());

    Ok(wrap)
}

async fn stop_command(child: &mut dyn ChildWrapper) -> std::io::Result<()> {
    #[cfg(unix)]
    if child.id().is_none() {
        return Ok(());
    }

    child.start_kill()?;
    child.wait().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::{ExpandError, PermissionAction, Rule, Ruleset};
    use crate::tool_metadata::bash as bash_meta;
    use crate::tools::{BashRequest, BashSettings};
    use std::io::Write;
    use tempfile::TempDir;

    type TestResult = Result<(), ExpandError>;

    #[tokio::test]
    async fn execute_echo_returns_output() {
        let result = execute_command(
            &BashExecutionMode::Host,
            BashRequest {
                command: "echo hello".to_string(),
                workdir: None,
                timeout_ms: None,
            },
            BashSettings {
                default_timeout_ms: 5000,
                max_timeout_ms: 10000,
                default_workdir: None,
                permission: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(result.exit_code, Some(0));
        assert!(result.stdout.contains("hello"));
    }

    #[tokio::test]
    async fn rejected_command_returns_permission_denied() -> TestResult {
        let mut ruleset = Ruleset::new();
        ruleset.push(Rule::new(bash_meta::NAME, "*", PermissionAction::Allow)?);
        ruleset.push(Rule::new(
            bash_meta::NAME,
            "echo hello",
            PermissionAction::Deny,
        )?);

        let err = execute_command(
            &BashExecutionMode::Host,
            BashRequest {
                command: "echo hello".to_string(),
                workdir: None,
                timeout_ms: None,
            },
            BashSettings {
                default_timeout_ms: 5000,
                max_timeout_ms: 10000,
                default_workdir: None,
                permission: Some(&ruleset),
            },
        )
        .await
        .unwrap_err();

        assert!(matches!(
            err,
            ToolError::PermissionDenied { tool: "bash", .. }
        ));
        Ok(())
    }

    #[tokio::test]
    async fn respects_working_directory() {
        let temp = TempDir::new().unwrap();
        let cmd = if cfg!(target_os = "windows") {
            "cd"
        } else {
            "pwd"
        };

        let result = execute_command(
            &BashExecutionMode::Host,
            BashRequest {
                command: cmd.to_string(),
                workdir: Some(temp.path().to_str().unwrap().to_string()),
                timeout_ms: None,
            },
            BashSettings {
                default_timeout_ms: 5000,
                max_timeout_ms: 10000,
                default_workdir: None,
                permission: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(result.exit_code, Some(0));
        let temp_path = temp.path().to_string_lossy();
        assert!(result.stdout.contains(temp_path.as_ref()));
    }

    #[tokio::test]
    async fn timeout_returns_error() {
        let cmd = if cfg!(target_os = "windows") {
            "ping -n 10 127.0.0.1"
        } else {
            "sleep 10"
        };

        let result = execute_command(
            &BashExecutionMode::Host,
            BashRequest {
                command: cmd.to_string(),
                workdir: None,
                timeout_ms: Some(100),
            },
            BashSettings {
                default_timeout_ms: 5000,
                max_timeout_ms: 10000,
                default_workdir: None,
                permission: None,
            },
        )
        .await;
        assert!(matches!(
            result,
            Err(ToolError::Timeout(_) | ToolError::TimeoutWithKillFailure { .. })
        ));
    }

    #[tokio::test]
    async fn timeout_preserves_buffered_output() {
        let cmd = if cfg!(target_os = "windows") {
            "echo stdout-before-timeout & echo stderr-before-timeout 1>&2 & ping -n 10 127.0.0.1 >nul"
        } else {
            "echo stdout-before-timeout; echo stderr-before-timeout 1>&2; sleep 10"
        };

        let result = execute_command(
            &BashExecutionMode::Host,
            BashRequest {
                command: cmd.to_string(),
                workdir: None,
                timeout_ms: Some(500),
            },
            BashSettings {
                default_timeout_ms: 5000,
                max_timeout_ms: 10000,
                default_workdir: None,
                permission: None,
            },
        )
        .await;
        match result {
            Err(ToolError::Timeout(message))
            | Err(ToolError::TimeoutWithKillFailure { message, .. }) => {
                assert!(message.contains("stdout-before-timeout"));
                assert!(message.contains("stderr-before-timeout"));
            }
            other => panic!("expected timeout error, got: {other:?}"),
        }
    }

    // The deadline still applies when a descendant holds the output pipe open.
    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_should_keep_output_when_a_pipe_stays_open() {
        // Arrange
        let command = "echo partial-output; sleep 1 &";

        // Act
        let result =
            execute_command_with_mode(&BashExecutionMode::Host, command, None, 150, 1000).await;

        // Assert
        assert!(matches!(result, Err(ToolError::Timeout(text)) if text.contains("partial-output")));
    }

    #[tokio::test]
    async fn invalid_workdir_returns_error() {
        let result = execute_command(
            &BashExecutionMode::Host,
            BashRequest {
                command: "echo hello".to_string(),
                workdir: Some("/nonexistent/path".to_string()),
                timeout_ms: None,
            },
            BashSettings {
                default_timeout_ms: 5000,
                max_timeout_ms: 10000,
                default_workdir: None,
                permission: None,
            },
        )
        .await;

        assert!(matches!(result, Err(ToolError::InvalidPath(_))));
    }

    #[tokio::test]
    async fn captures_exit_code() {
        let cmd = if cfg!(target_os = "windows") {
            "exit /b 42"
        } else {
            "exit 42"
        };

        let result = execute_command(
            &BashExecutionMode::Host,
            BashRequest {
                command: cmd.to_string(),
                workdir: None,
                timeout_ms: None,
            },
            BashSettings {
                default_timeout_ms: 5000,
                max_timeout_ms: 10000,
                default_workdir: None,
                permission: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(result.exit_code, Some(42));
    }

    /// Checks that output larger than a typical pipe buffer cannot deadlock
    /// the parent waiting for the child to exit.
    #[tokio::test]
    async fn large_output_does_not_deadlock() {
        // Create a temp file with large content, then cat/type it
        // Use tempfile::Builder to create directory without dot prefix
        let temp_dir = tempfile::Builder::new()
            .prefix("llmtest")
            .tempdir()
            .unwrap();
        let large_file = temp_dir.path().join("large.txt");
        {
            let mut file = std::fs::File::create(&large_file).unwrap();

            // Write 100KB of 'x' characters (single line to avoid newline issues)
            let content = "x".repeat(102400);
            file.write_all(content.as_bytes()).unwrap();
        }

        let cmd = if cfg!(target_os = "windows") {
            // type command on Windows - path without quotes, use short 8.3 name if needed
            format!("type {}", large_file.display())
        } else {
            format!("cat {}", large_file.display())
        };

        let result = execute_command(
            &BashExecutionMode::Host,
            BashRequest {
                command: cmd,
                workdir: None,
                timeout_ms: Some(30000),
            },
            BashSettings {
                default_timeout_ms: 5000,
                max_timeout_ms: 60000,
                default_workdir: None,
                permission: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(result.exit_code, Some(0));

        // Verify we got all the output (102400 bytes written)
        assert_eq!(result.stdout.len(), 102400);
    }
}
