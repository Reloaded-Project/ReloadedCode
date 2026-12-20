//! Shell command execution tool.
//!
//! # Public API
//!
//! - [`BashTool::host`] - runs commands directly on the host shell.
//! - [`BashTool::new`] - backward-compatible alias for [`BashTool::host`].
#![cfg_attr(
    all(feature = "linux-bubblewrap", target_os = "linux"),
    doc = "\
        - [`BashTool::with_linux_bwrap`] — runs commands inside a Linux bubblewrap sandbox.\n\
        \n\
        # Linux Sandbox Profiles\n\
        \n\
        On Linux with the `linux-bubblewrap` feature, commands can run \
        inside a bubblewrap sandbox. Two profile presets are available:\n\
        \n\
        - [`Builder::public_bot`](crate::profile::Builder::public_bot) — \
          strict isolation for untrusted input.\n\
        - [`Builder::trusted_maintenance`](crate::profile::Builder::trusted_maintenance) — \
          looser sandbox for build automation. Not safe against hostile commands.\n\
        \n\
        See the workspace guide at \
        <https://reloaded-project.github.io/ReloadedCode/sandboxing/> \
        for full profile configuration and setup instructions."
)]

use crate::convert::{core_error_to_serdes, to_serdes_result};
use async_trait::async_trait;
#[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
use reloaded_code_bubblewrap::profile::{NetworkPolicy, Profile};
use reloaded_code_core::context::{ToolContext, ToolPrompt};
use reloaded_code_core::permissions::Ruleset;
use reloaded_code_core::tool_metadata::bash as bash_meta;
use reloaded_code_core::tools::{BashExecutionMode, BashRequest, BashSettings, execute_command};
use serdes_ai::tools::{RunContext, SchemaBuilder, Tool, ToolDefinition, ToolResult};
use std::path::PathBuf;
use std::sync::Arc;

/// Tool for executing shell commands.
///
/// Uses bash on Unix, cmd on Windows.
#[derive(Debug, Clone)]
pub struct BashTool {
    definition: ToolDefinition,

    /// Explicit execution mode for this tool instance.
    mode: BashExecutionMode, // ZST. 0 bytes when all optionals disabled.

    /// Default timeout in milliseconds for commands when not specified in args.
    default_timeout_ms: u32,

    /// Maximum timeout allowed for LLM requests.
    max_timeout_ms: u32,

    /// Default working directory when not specified in args.
    default_workdir: Option<PathBuf>,

    /// Optional permission ruleset for command access control.
    permission: Option<Arc<Ruleset>>,
}

impl BashTool {
    /// Creates a new bash tool instance with default settings.
    ///
    /// This is an alias for [`Self::host`] for backward compatibility.
    /// Prefer [`Self::host`] in examples so host execution stays explicit.
    #[inline]
    pub fn new() -> Self {
        Self::host()
    }

    /// Creates a shell tool for host execution.
    ///
    /// # Returns
    ///
    /// A tool that runs commands without a sandbox or permission checks.
    ///
    /// # Remarks
    ///
    /// On Linux, enable `linux-bubblewrap` and call `with_linux_bwrap`
    /// to sandbox commands.
    pub fn host() -> Self {
        Self {
            definition: build_definition(bash_meta::MAX_TIMEOUT_MS),
            mode: BashExecutionMode::Host,
            default_timeout_ms: bash_meta::DEFAULT_TIMEOUT_MS,
            max_timeout_ms: bash_meta::MAX_TIMEOUT_MS,
            default_workdir: None,
            permission: None,
        }
    }

    /// Checks where commands run.
    ///
    /// # Returns
    ///
    /// The configured [`BashExecutionMode`] for host or sandbox execution.
    pub fn mode(&self) -> &BashExecutionMode {
        &self.mode
    }

    /// Sets the default and maximum timeouts together.
    ///
    /// # Arguments
    ///
    /// - `default_timeout_ms`: timeout in milliseconds unless a call overrides it.
    /// - `max_timeout_ms`: upper limit in milliseconds for all commands.
    ///
    /// Pass [`None`] for either timeout to keep its current value.
    ///
    /// # Returns
    ///
    /// The tool with the updated timeouts.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// use reloaded_code_serdesai::BashTool;
    ///
    /// // Set both timeouts atomically
    /// let tool = BashTool::new().with_timeouts(Some(5_000), Some(30_000));
    ///
    /// // Change only the default, keep max at its current/default value
    /// let tool = BashTool::new().with_timeouts(Some(10_000), None);
    ///
    /// // Change only the max, keep default at its current/default value
    /// let tool = BashTool::new().with_timeouts(None, Some(300_000));
    /// ```
    ///
    /// # Panics
    ///
    /// If either timeout is zero or the default exceeds the maximum.
    pub fn with_timeouts(
        mut self,
        default_timeout_ms: Option<u32>,
        max_timeout_ms: Option<u32>,
    ) -> Self {
        let new_default = default_timeout_ms.unwrap_or(self.default_timeout_ms);
        let new_max = max_timeout_ms.unwrap_or(self.max_timeout_ms);

        if let Some(0) = default_timeout_ms {
            panic!("with_timeouts: default_timeout_ms must be at least 1 (got 0)");
        }
        if let Some(0) = max_timeout_ms {
            panic!("with_timeouts: max_timeout_ms must be at least 1 (got 0)");
        }
        if new_default > new_max {
            panic!(
                "with_timeouts: default_timeout_ms ({}) cannot exceed max_timeout_ms ({})",
                new_default, new_max
            );
        }
        self.default_timeout_ms = new_default;
        self.max_timeout_ms = new_max;
        // Regenerate the schema to reflect the new ceiling for `timeout_ms`.
        if max_timeout_ms.is_some() {
            self.definition = build_definition(new_max);
        }
        self
    }

    /// Sets the default working directory.
    ///
    /// # Arguments
    ///
    /// - `workdir`: directory to use when a command omits `workdir`.
    ///
    /// # Returns
    ///
    /// The tool with the new default directory.
    pub fn with_default_workdir(mut self, workdir: impl Into<PathBuf>) -> Self {
        self.default_workdir = Some(workdir.into());
        self
    }

    /// Sets the permission ruleset for this tool.
    ///
    /// # Arguments
    ///
    /// * `permission` - Optional [`Ruleset`] for command access control.
    ///   Use `None` to disable permission checking.
    #[must_use]
    pub fn with_permission(mut self, permission: Option<Arc<Ruleset>>) -> Self {
        self.permission = permission;
        self
    }

    /// Configures a Linux bubblewrap sandbox for shell commands.
    ///
    /// # Arguments
    ///
    /// - `profile`: owned [`Profile`] or `Arc<Profile>` shared across tools.
    ///
    /// # Returns
    ///
    /// The tool configured to run commands under `profile`.
    ///
    /// # Remarks
    ///
    /// Requires Linux and the `linux-bubblewrap` feature.
    /// Check support at startup with [`crate::profile::Availability::detect`].
    ///
    /// - [`crate::profile::Builder::public_bot`] handles untrusted input.
    /// - [`crate::profile::Builder::trusted_maintenance`] allows network access
    ///   and is unsafe for hostile commands.
    ///   Use short-lived tokens instead of forwarding the host's SSH agent.
    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    pub fn with_linux_bwrap(mut self, profile: impl Into<std::sync::Arc<Profile>>) -> Self {
        self.mode = BashExecutionMode::LinuxBwrap(profile.into());
        self
    }
}

impl Default for BashTool {
    fn default() -> Self {
        Self::host()
    }
}

#[async_trait]
impl<Deps: Send + Sync> Tool<Deps> for BashTool {
    fn definition(&self) -> ToolDefinition {
        self.definition.clone()
    }

    /// Executes a shell command through the configured [`BashExecutionMode`].
    ///
    /// # Errors
    ///
    /// - `ToolError::ValidationFailed` if the JSON arguments cannot be decoded
    ///   or `timeout_ms` is invalid.
    /// - `ToolError::ExecutionFailed` if the working directory is invalid,
    ///   the command cannot start, or output collection times out or fails.
    async fn call(&self, _ctx: &RunContext<Deps>, args: serde_json::Value) -> ToolResult {
        let args =
            BashRequest::parse(args).map_err(|e| core_error_to_serdes(bash_meta::NAME, e))?;

        // Route execution through mode-aware entrypoint to honour explicit mode selection
        let result = execute_command(
            &self.mode,
            args,
            BashSettings {
                default_timeout_ms: self.default_timeout_ms,
                max_timeout_ms: self.max_timeout_ms,
                default_workdir: self.default_workdir.as_deref(),
                permission: self.permission.as_deref(),
            },
        )
        .await;

        to_serdes_result(bash_meta::NAME, result.map(|output| output.format_output()))
    }
}

impl ToolContext for BashTool {
    fn name(&self) -> &'static str {
        bash_meta::NAME
    }

    fn context(&self) -> ToolPrompt {
        ToolPrompt::Bash {
            network_disabled: bash_prompt_network_disabled(&self.mode),
            sandboxed: bash_prompt_sandboxed(&self.mode),
        }
    }
}

#[inline]
fn bash_prompt_network_disabled(mode: &BashExecutionMode) -> bool {
    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    {
        matches!(
            mode,
            BashExecutionMode::LinuxBwrap(config)
                if matches!(config.network_policy(), NetworkPolicy::Disabled)
        )
    }

    #[cfg(not(all(feature = "linux-bubblewrap", target_os = "linux")))]
    {
        let _ = mode;
        false
    }
}

#[inline]
fn bash_prompt_sandboxed(mode: &BashExecutionMode) -> bool {
    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    {
        matches!(mode, BashExecutionMode::LinuxBwrap(_))
    }

    #[cfg(not(all(feature = "linux-bubblewrap", target_os = "linux")))]
    {
        let _ = mode;
        false
    }
}

fn build_definition(max_timeout_ms: u32) -> ToolDefinition {
    ToolDefinition {
        name: bash_meta::NAME.to_owned(),
        description: bash_meta::DESCRIPTION.to_owned(),
        parameters_json_schema: SchemaBuilder::new()
            .string_constrained(
                bash_meta::param::COMMAND.name,
                bash_meta::param::COMMAND.description,
                bash_meta::param::COMMAND.required,
                Some(1),
                None,
                None,
            )
            .string(
                bash_meta::param::WORKDIR.name,
                bash_meta::param::WORKDIR.description,
                bash_meta::param::WORKDIR.required,
            )
            .integer_constrained(
                bash_meta::param::TIMEOUT_MS.name,
                bash_meta::param::TIMEOUT_MS.description,
                bash_meta::param::TIMEOUT_MS.required,
                Some(1),
                Some(i64::from(max_timeout_ms)),
            )
            .build()
            .expect("schema serialization should never fail"),
        strict: None,
        outer_typed_dict_key: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    fn mock_ctx() -> RunContext<()> {
        RunContext::minimal("test-model")
    }

    #[tokio::test]
    #[serial]
    async fn executes_echo() {
        let tool = BashTool::new();
        let args = serde_json::json!({
            "command": "echo hello",
            "timeout_ms": 5000
        });
        let result = tool.call(&mock_ctx(), args).await.unwrap();
        assert!(result.as_text().unwrap().contains("hello"));
    }

    #[tokio::test]
    #[serial]
    async fn timeout_returns_error() {
        let tool = BashTool::new();
        let cmd = if cfg!(target_os = "windows") {
            "ping -n 10 127.0.0.1"
        } else {
            "sleep 10"
        };
        let args = serde_json::json!({
            "command": cmd,
            "timeout_ms": 100
        });
        let result = tool.call(&mock_ctx(), args).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    #[serial]
    async fn workdir_parameter_changes_directory() {
        let temp = tempfile::TempDir::new().unwrap();
        let temp_path = temp.path().to_string_lossy();
        let cmd = if cfg!(target_os = "windows") {
            "cd"
        } else {
            "pwd"
        };
        let tool = BashTool::new();
        let args = serde_json::json!({
            "command": cmd,
            "workdir": temp_path,
            "timeout_ms": 5000
        });
        let result = tool.call(&mock_ctx(), args).await.unwrap();
        let output = result.as_text().unwrap();
        assert!(output.contains(temp_path.as_ref()));
    }

    #[tokio::test]
    #[serial]
    async fn default_workdir_is_used() {
        let temp = tempfile::TempDir::new().unwrap();
        let temp_path = temp.path().to_string_lossy();
        let cmd = if cfg!(target_os = "windows") {
            "cd"
        } else {
            "pwd"
        };
        let tool = BashTool::new().with_default_workdir(temp_path.as_ref());
        let args = serde_json::json!({
            "command": cmd
        });
        let result = tool.call(&mock_ctx(), args).await.unwrap();
        let output = result.as_text().unwrap();
        assert!(output.contains(temp_path.as_ref()));
    }

    #[tokio::test]
    #[serial]
    async fn per_call_timeout_overrides_default() {
        // Constructor sets 10s default, but per-call arg specifies 100ms
        let tool = BashTool::new().with_timeouts(Some(10_000), Some(bash_meta::MAX_TIMEOUT_MS));
        let cmd = if cfg!(target_os = "windows") {
            "ping -n 10 127.0.0.1"
        } else {
            "sleep 10"
        };
        let args = serde_json::json!({
            "command": cmd,
            "timeout_ms": 100  // Should override the 10s default
        });
        let result = tool.call(&mock_ctx(), args).await;
        // Should timeout with the 100ms, not wait 10s
        assert!(result.is_err());
    }

    #[tokio::test]
    #[serial]
    async fn default_timeout_used_when_arg_omitted() {
        let tool = BashTool::new().with_timeouts(Some(100), Some(200));
        let cmd = if cfg!(target_os = "windows") {
            "ping -n 10 127.0.0.1"
        } else {
            "sleep 10"
        };
        // No timeout_ms in args - should use constructor default
        let args = serde_json::json!({
            "command": cmd
        });
        let result = tool.call(&mock_ctx(), args).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    #[serial]
    async fn new_reports_host_mode_by_default() {
        let tool = BashTool::new();
        assert!(matches!(tool.mode(), BashExecutionMode::Host));
    }

    #[tokio::test]
    #[serial]
    async fn bash_context_reports_host_mode() {
        let host_tool = BashTool::new();
        assert!(
            matches!(
                host_tool.context(),
                ToolPrompt::Bash {
                    network_disabled: false,
                    sandboxed: false,
                }
            ),
            "host bash should report network_disabled: false, sandboxed: false"
        );
    }
}
