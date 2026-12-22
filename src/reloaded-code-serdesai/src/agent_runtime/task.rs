//! Builds SerdesAI agents that can delegate tasks to other agents.
//!
//! - [`AgentBuildContext`] shares build inputs across agents.
//! - [`HookedAgent`] runs an agent with the runtime's hooks.
//! - [`HookedAgentRunResult`] holds the final text of a non-streaming run.

#[cfg(not(all(feature = "linux-bubblewrap", target_os = "linux")))]
use super::build::Profile;
use super::build::{AgentBuildError, attach_standard_tools, prepare_build};
pub use super::hooked_agent::{HookedAgent, HookedAgentRunResult};
use crate::task::TaskHandle;
use reloaded_code_agents::AgentRuntime;
#[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
use reloaded_code_bubblewrap::{CreateSandboxError, Preset, Profile, TempSandboxDirs};
use reloaded_code_core::{CredentialLookup, CredentialResolver, models::ModelCatalog};
use serdes_ai::AgentBuilder;
#[cfg(any(test, feature = "mock"))]
use serdes_ai_models::BoxedModel;
use std::path::Path;
use std::sync::Arc;

/// Reusable shared inputs for building runnable SerdesAI agents.
///
/// Create once and call [`AgentBuildContext::build`] for each catalog agent
/// name you want to run.
///
/// This build path always applies Task delegation semantics; the Task tool is
/// still attached conditionally based on callable targets and `max_task_depth`.
#[derive(Clone)]
pub struct AgentBuildContext<C: CredentialLookup + Send + Sync + 'static = CredentialResolver> {
    context: Arc<TaskBuildContext<C>>,
}

/// Shared owned state for builds that may happen later during Task delegation.
#[derive(Clone)]
pub(crate) struct TaskBuildContext<C: CredentialLookup + Send + Sync + ?Sized = CredentialResolver>
{
    runtime: Arc<AgentRuntime>,
    model_catalog: Arc<ModelCatalog>,
    credentials: Arc<C>,
    workspace_root: Arc<Path>,

    #[cfg(any(test, feature = "mock"))]
    model_override: Option<BoxedModel>,

    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    bash_sandbox: Option<Arc<Profile>>,

    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    _sandbox_tmpdir: Option<Arc<TempSandboxDirs>>,
}

impl<C> AgentBuildContext<C>
where
    C: CredentialLookup + Send + Sync + 'static,
{
    /// Creates a shared build context without a sandbox.
    ///
    /// [`BashTool`] will run commands directly on the host.
    ///
    /// # Platform
    ///
    /// For sandboxed builds on Linux with the `linux-bubblewrap` feature, use
    /// `new_with_sandbox` or `new_with_temp_sandbox` instead.
    ///
    /// # Arguments
    /// - `runtime`: Shared agent runtime holding the catalog and defaults.
    /// - `model_catalog`: Available models for agent resolution.
    /// - `credentials`: Credential lookup used to authenticate model requests.
    /// - `workspace_root`: Project directory exposed to tools.
    ///
    /// [`BashTool`]: crate::BashTool
    pub fn new(
        runtime: Arc<AgentRuntime>,
        model_catalog: Arc<ModelCatalog>,
        credentials: Arc<C>,
        workspace_root: Arc<Path>,
    ) -> Self {
        Self {
            context: Arc::new(TaskBuildContext {
                runtime,
                model_catalog,
                credentials,
                workspace_root,
                #[cfg(any(test, feature = "mock"))]
                model_override: None,
                #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
                bash_sandbox: None,
                #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
                _sandbox_tmpdir: None,
            }),
        }
    }

    /// Creates a shared build context with an explicitly-provided sandbox.
    ///
    /// Pass `sandbox_tmpdir` to tie the temp directory lifetime to this
    /// context; omit it when the backing storage is managed elsewhere.
    ///
    /// # Arguments
    /// - `runtime`: Shared agent runtime holding the catalog and defaults.
    /// - `model_catalog`: Available models for agent resolution.
    /// - `credentials`: Credential lookup used to authenticate model requests.
    /// - `workspace_root`: Project directory exposed to tools.
    /// - `profile`: Pre-built sandbox profile for [`BashTool`].
    /// - `sandbox_tmpdir`: Optional owning temp directories that keep the
    ///   profile's backing storage alive for the context's lifetime.
    ///
    /// # Platform
    ///
    /// Only available on Linux with the `linux-bubblewrap` feature enabled.
    ///
    /// [`BashTool`]: crate::BashTool
    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    pub fn new_with_sandbox(
        runtime: Arc<AgentRuntime>,
        model_catalog: Arc<ModelCatalog>,
        credentials: Arc<C>,
        workspace_root: Arc<Path>,
        profile: Arc<Profile>,
        sandbox_tmpdir: Option<Arc<TempSandboxDirs>>,
    ) -> Self {
        Self {
            context: Arc::new(TaskBuildContext::new_with_sandbox(
                runtime,
                model_catalog,
                credentials,
                workspace_root,
                profile,
                sandbox_tmpdir,
            )),
        }
    }

    /// Creates a shared build context with an auto-managed temp sandbox.
    ///
    /// Convenience wrapper that creates a [`TempSandboxDirs`] and builds a
    /// sandbox profile from the given preset.
    ///
    /// # Arguments
    /// - `runtime`: Shared agent runtime holding the catalog and defaults.
    /// - `model_catalog`: Available models for agent resolution.
    /// - `credentials`: Credential lookup used to authenticate model requests.
    /// - `workspace_root`: Project directory exposed to tools.
    /// - `preset`: Sandbox preset controlling mount layout and permissions.
    ///
    /// # Returns
    /// - `Ok(`[`AgentBuildContext`]`)`: A shared context backed by the new
    ///   sandbox.
    ///
    /// # Errors
    /// - Returns [`CreateSandboxError::Dirs`] when the system temp directory or
    ///   any subdirectory cannot be created.
    /// - Returns [`CreateSandboxError::Unavailable`] when `bwrap` is not found
    ///   on `PATH` or is otherwise unusable on the host.
    /// - Returns [`CreateSandboxError::Profile`] when profile validation or
    ///   assembly fails (e.g., invalid paths, missing host shell).
    ///
    /// # Platform
    ///
    /// Only available on Linux with the `linux-bubblewrap` feature enabled.
    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    pub fn new_with_temp_sandbox(
        runtime: Arc<AgentRuntime>,
        model_catalog: Arc<ModelCatalog>,
        credentials: Arc<C>,
        workspace_root: Arc<Path>,
        preset: Preset,
    ) -> Result<Self, CreateSandboxError> {
        let (profile, sandbox_tmpdir) =
            reloaded_code_bubblewrap::create_temp_sandbox(&workspace_root, preset)?;
        Ok(Self::new_with_sandbox(
            runtime,
            model_catalog,
            credentials,
            workspace_root,
            profile,
            Some(sandbox_tmpdir),
        ))
    }

    /// Builds a runnable SerdesAI agent for the named catalog entry.
    ///
    /// # Arguments
    ///
    /// - `name`: Agent name in the runtime catalog.
    ///
    /// # Returns
    ///
    /// A [`HookedAgent`] with the configured model, tools and runtime hooks.
    ///
    /// # Errors
    ///
    /// Agent and model selection:
    ///
    /// - [`AgentBuildError::UnknownAgent`]: No catalog entry matches `name`.
    /// - [`AgentBuildError::ModelResolution`]: Model lookup or validation fails.
    /// - [`AgentBuildError::ModelInit`]: SerdesAI cannot initialize the model.
    ///
    /// Tool setup:
    ///
    /// - [`AgentBuildError::ToolSettingsValidation`]: Invalid tool settings.
    /// - [`AgentBuildError::UnsupportedToolKind`]: Unsupported catalog tool kind.
    /// - [`AgentBuildError::UnknownCustomTool`]: No registered tool factory.
    /// - [`AgentBuildError::CustomToolCreateFailed`]: The factory fails.
    /// - [`AgentBuildError::CustomToolNameMismatch`]: The tool or its definition
    ///   reports a name different from the catalog entry.
    #[inline]
    pub fn build(&self, name: &str) -> Result<HookedAgent, AgentBuildError> {
        build_agent(Arc::clone(&self.context), name, 0)
    }

    /// Borrows the runtime used to build agents.
    ///
    /// # Returns
    ///
    /// The shared [`AgentRuntime`] with its catalog, defaults and hooks.
    #[inline]
    pub fn runtime(&self) -> &AgentRuntime {
        self.context.runtime()
    }

    /// Borrows the catalog used to resolve model selections.
    ///
    /// # Returns
    ///
    /// The providers and models available to this context.
    #[inline]
    pub fn model_catalog(&self) -> &ModelCatalog {
        self.context.model_catalog.as_ref()
    }

    /// Borrows the credential lookup used to authenticate model requests.
    ///
    /// # Returns
    ///
    /// The lookup supplied when creating this context.
    #[inline]
    pub fn credentials(&self) -> &C {
        self.context.credentials.as_ref()
    }

    /// Sets a mock model that overrides the resolved catalog model.
    ///
    /// # Arguments
    /// - `model`: Any [`serdes_ai_models::Model`] implementation to use instead
    ///   of the catalog-resolved model.
    ///
    /// # Returns
    /// `Self` for chaining.
    ///
    /// # Panics
    /// Panics if the [`AgentBuildContext`] has already been cloned (i.e., the
    /// inner `Arc` is not unique). This must be called before sharing the context.
    #[cfg(any(test, feature = "mock"))]
    pub fn with_model_override(mut self, model: impl serdes_ai_models::Model + 'static) -> Self {
        Arc::get_mut(&mut self.context)
            .expect("with_model_override must be called before sharing the context")
            .model_override = Some(Arc::new(model));
        self
    }
}

impl<C> TaskBuildContext<C>
where
    C: CredentialLookup + Send + Sync + 'static,
{
    /// Returns a reference to the runtime.
    #[inline]
    pub(crate) fn runtime(&self) -> &AgentRuntime {
        self.runtime.as_ref()
    }

    /// Creates a task build context with an explicitly-provided sandbox.
    ///
    /// Pass `_sandbox_tmpdir` to tie the temp directory lifetime to this
    /// context; omit it when the backing storage is managed elsewhere.
    ///
    /// # Arguments
    /// - `runtime`: Shared agent runtime holding the catalog and defaults.
    /// - `model_catalog`: Available models for agent resolution.
    /// - `credentials`: Credential lookup used to authenticate model requests.
    /// - `workspace_root`: Project directory exposed to tools.
    /// - `bash_sandbox`: Pre-built sandbox profile for [`BashTool`].
    /// - `_sandbox_tmpdir`: Optional owning temp directories that keep the
    ///   profile's backing storage alive.
    ///
    /// [`BashTool`]: crate::BashTool
    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    pub(crate) fn new_with_sandbox(
        runtime: Arc<AgentRuntime>,
        model_catalog: Arc<ModelCatalog>,
        credentials: Arc<C>,
        workspace_root: Arc<Path>,
        bash_sandbox: Arc<Profile>,
        _sandbox_tmpdir: Option<Arc<TempSandboxDirs>>,
    ) -> Self {
        Self {
            runtime,
            model_catalog,
            credentials,
            workspace_root,
            #[cfg(any(test, feature = "mock"))]
            model_override: None,
            bash_sandbox: Some(bash_sandbox),
            _sandbox_tmpdir,
        }
    }
}

#[cfg(test)]
impl<C> TaskBuildContext<C>
where
    C: CredentialLookup + Send + Sync + 'static,
{
    /// Creates a test context without a sandbox or model override.
    ///
    /// # Arguments
    ///
    /// - `runtime`: Agent catalog, defaults and hooks for the test.
    /// - `model_catalog`: Providers and models available to the agents.
    /// - `credentials`: Lookup for provider credentials.
    /// - `workspace_root`: Directory exposed to tools.
    ///
    /// # Returns
    ///
    /// A context shared by the test agent and its delegated tasks.
    pub fn new_for_test(
        runtime: Arc<AgentRuntime>,
        model_catalog: Arc<ModelCatalog>,
        credentials: Arc<C>,
        workspace_root: Arc<Path>,
    ) -> Self {
        Self {
            runtime,
            model_catalog,
            credentials,
            workspace_root,
            #[cfg(any(test, feature = "mock"))]
            model_override: None,
            #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
            bash_sandbox: None,
            #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
            _sandbox_tmpdir: None,
        }
    }
}

/// Builds one runnable agent using the shared build context.
///
/// # Arguments
/// - `context`: Shared build context holding runtime, model catalog,
///   credentials, workspace root, and optional sandbox.
/// - `name`: Catalog entry name to build.
/// - `current_depth`: Current Task delegation depth (0 for top-level calls).
///
/// # Returns
///
/// An agent whose delegation options reflect `current_depth`.
///
/// # Errors
///
/// The same catalog, model and tool errors as [`AgentBuildContext::build`].
pub(crate) fn build_agent<C>(
    context: Arc<TaskBuildContext<C>>,
    name: &str,
    current_depth: u8,
) -> Result<HookedAgent, AgentBuildError>
where
    C: CredentialLookup + Send + Sync + 'static,
{
    // Check whether Task delegation summaries should be included at this depth.
    let with_summaries = context
        .runtime()
        .task_settings()
        .allows_delegation(current_depth);

    // Resolve model, tools, and prompt from the runtime catalog.
    let prepared = prepare_build(
        context.runtime.as_ref(),
        name,
        context.model_catalog.as_ref(),
        context.credentials.as_ref(),
        with_summaries,
    )?;

    // Create an AgentBuilder with the model (override wins over catalog-resolved).
    #[cfg(any(test, feature = "mock"))]
    let model = context
        .model_override
        .clone()
        .unwrap_or_else(|| prepared.model().clone());
    #[cfg(not(any(test, feature = "mock")))]
    let model = prepared.model().clone();
    let builder = AgentBuilder::<(), String>::from_arc(model);

    // Create a TaskHandle for delegation if Task tool is attached later.
    let task_handle = TaskHandle::new(context.clone(), current_depth);

    // Select the sandbox profile (None on non-Linux or without the feature).
    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    let sandbox_ref = context.bash_sandbox.as_ref();
    #[cfg(not(all(feature = "linux-bubblewrap", target_os = "linux")))]
    let sandbox_ref: Option<&Arc<Profile>> = None;

    // Attach standard tools and build the system prompt.
    let (builder, prompt_builder) = attach_standard_tools(
        builder,
        &prepared,
        Some(&task_handle),
        &context.workspace_root,
        sandbox_ref,
        context.runtime.custom_tool_registry(),
        context.runtime().hooks(),
    )?;
    let agent = builder.system_prompt(prompt_builder.build()).build();
    let hooks = context.runtime().hooks().clone();
    let model_name = prepared.model().name().to_string();
    Ok(HookedAgent::new(agent, hooks, name.to_string(), model_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_runtime::test_stubs::{
        agent, allow_tools, catalog, credentials, pattern_task, workspace_root,
    };
    use crate::mock::{FunctionModel, two_tools_then_text};
    use reloaded_code_agents::{AgentCatalog, AgentDefaults, AgentMode, AgentRuntimeBuilder};
    use reloaded_code_core::ToolOutput;
    use reloaded_code_core::hooks::{
        HookRunContext, HookSet, ModelSettingsOverrides, PreambleMessage, PreambleRole, RunConfig,
        RunConfigHook, RunConfigHookFuture, RunHook, RunHookFuture, RunOriginal, ToolCallContext,
        ToolHook, ToolHookFuture, ToolOriginal, ToolRequest,
    };
    use reloaded_code_core::permissions::{ExpandError, PermissionAction};
    use reloaded_code_core::tool_metadata::{
        read as read_meta, task as task_meta, write as write_meta,
    };
    use serde_json::json;
    use serdes_ai::core::{ModelRequest, ModelResponse, ModelSettings};
    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use tempfile::TempDir;

    type TestResult = Result<(), ExpandError>;

    #[test]
    fn build_agent_skips_task_tool_when_no_targets_are_callable() -> TestResult {
        let credentials = Arc::new(credentials());
        let model_catalog = Arc::new(catalog());

        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([
                agent(
                    "caller",
                    AgentMode::Primary,
                    allow_tools(&[read_meta::NAME]),
                    "prompt",
                ),
                agent("other", AgentMode::Primary, allow_tools(&[]), "prompt"),
            ]))
            .defaults(AgentDefaults::with_model("openrouter/openai/gpt-4.1-mini"))
            .build()?;

        let context = Arc::new(TaskBuildContext::new_for_test(
            Arc::new(runtime),
            model_catalog,
            credentials,
            workspace_root(),
        ));

        let agent = build_agent(context, "caller", 0).expect("build should succeed");
        let names: Vec<_> = agent.tools().iter().map(|t| t.name()).collect();
        assert!(!names.contains(&task_meta::NAME));
        Ok(())
    }

    #[test]
    fn build_agent_attaches_task_when_callable_targets_exist() -> TestResult {
        let credentials = Arc::new(credentials());
        let model_catalog = Arc::new(catalog());

        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([
                agent(
                    "caller",
                    AgentMode::All,
                    allow_tools(&[task_meta::NAME, read_meta::NAME]),
                    "prompt",
                ),
                agent(
                    "target",
                    AgentMode::All,
                    allow_tools(&[write_meta::NAME]),
                    "prompt",
                ),
            ]))
            .defaults(AgentDefaults::with_model("openrouter/openai/gpt-4.1-mini"))
            .build()?;

        let context = Arc::new(TaskBuildContext::new_for_test(
            Arc::new(runtime),
            model_catalog,
            credentials,
            workspace_root(),
        ));

        let agent = build_agent(context, "caller", 0).expect("build should succeed");
        let names: Vec<_> = agent.tools().iter().map(|t| t.name()).collect();
        assert!(names.contains(&task_meta::NAME));
        assert!(names.contains(&read_meta::NAME));
        Ok(())
    }

    #[test]
    fn build_agent_attaches_task_according_to_task_permission() -> TestResult {
        // Task permission absent: delegation defaults to every non-Primary
        // target, so the Task tool attaches alongside the allowed `read`.
        let credentials = Arc::new(credentials());
        let model_catalog = Arc::new(catalog());

        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([
                agent(
                    "caller",
                    AgentMode::Primary,
                    allow_tools(&[read_meta::NAME]),
                    "prompt",
                ),
                agent("reader", AgentMode::Subagent, allow_tools(&[]), "prompt"),
            ]))
            .defaults(AgentDefaults::with_model("openrouter/openai/gpt-4.1-mini"))
            .build()?;

        let context = Arc::new(TaskBuildContext::new_for_test(
            Arc::new(runtime),
            model_catalog.clone(),
            credentials.clone(),
            workspace_root(),
        ));

        let built = build_agent(context, "caller", 0).expect("build should succeed");
        let names: Vec<_> = built.tools().iter().map(|t| t.name()).collect();
        assert!(names.contains(&read_meta::NAME));
        assert!(names.contains(&task_meta::NAME));

        // Pattern-scoped Task permission: only the `reader` target is
        // callable and no other tool is allowed, so Task attaches alone.
        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([
                agent(
                    "caller",
                    AgentMode::Primary,
                    pattern_task(&[
                        ("*", PermissionAction::Deny),
                        ("reader", PermissionAction::Allow),
                    ]),
                    "prompt",
                ),
                agent("reader", AgentMode::Subagent, allow_tools(&[]), "prompt"),
            ]))
            .defaults(AgentDefaults::with_model("openrouter/openai/gpt-4.1-mini"))
            .build()?;

        let context = Arc::new(TaskBuildContext::new_for_test(
            Arc::new(runtime),
            model_catalog.clone(),
            credentials.clone(),
            workspace_root(),
        ));

        let built = build_agent(context, "caller", 0).expect("build should succeed");
        let names: Vec<_> = built.tools().iter().map(|t| t.name()).collect();
        assert_eq!(names, vec![task_meta::NAME]);
        Ok(())
    }

    #[test]
    fn build_agent_omits_task_tool_at_max_depth() -> TestResult {
        let credentials = Arc::new(credentials());
        let model_catalog = Arc::new(catalog());

        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([
                agent(
                    "caller",
                    AgentMode::All,
                    allow_tools(&[task_meta::NAME, read_meta::NAME]),
                    "prompt",
                ),
                agent(
                    "target",
                    AgentMode::All,
                    allow_tools(&[write_meta::NAME]),
                    "prompt",
                ),
            ]))
            .defaults(AgentDefaults::with_model("openrouter/openai/gpt-4.1-mini"))
            .max_task_depth(1)
            .build()?;

        let context = Arc::new(TaskBuildContext::new_for_test(
            Arc::new(runtime),
            model_catalog,
            credentials,
            workspace_root(),
        ));

        let agent = build_agent(context, "caller", 1).expect("build should succeed");
        let names: Vec<_> = agent.tools().iter().map(|t| t.name()).collect();
        assert!(!names.contains(&task_meta::NAME));
        assert!(names.contains(&read_meta::NAME));
        Ok(())
    }

    /// Denies `write` calls to files the run has not `read`.
    ///
    /// The shared hook instance fires for every tool call of the run, so the
    /// set of read files lives behind interior mutability.
    ///
    /// Key reads by `(run_id, path)` so one run cannot authorize another.
    /// For unread paths, explain the denial without calling `original`.
    struct ReadBeforeWriteHook {
        read_files: Mutex<HashSet<(String, PathBuf)>>,
    }

    impl ToolHook for ReadBeforeWriteHook {
        fn hook<'a>(
            &'a self,
            ctx: &'a ToolCallContext<'a>,
            req: ToolRequest,
            original: ToolOriginal<'a>,
        ) -> ToolHookFuture<'a> {
            Box::pin(async move {
                let target = req
                    .args
                    .get("file_path")
                    .and_then(|value| value.as_str())
                    .map(PathBuf::from);

                match (ctx.tool_name, target) {
                    (read_meta::NAME, Some(path)) => {
                        // Record the read before continuing so the lock is
                        // never held across the await.
                        self.read_files
                            .lock()
                            .expect("read_files should not be poisoned")
                            .insert((ctx.run_id.to_string(), path));
                        original.call(ctx, req).await
                    }
                    (write_meta::NAME, Some(path)) => {
                        let was_read = self
                            .read_files
                            .lock()
                            .expect("read_files should not be poisoned")
                            .contains(&(ctx.run_id.to_string(), path.clone()));
                        if was_read {
                            return original.call(ctx, req).await;
                        }

                        // Skipping `original` blocks the call: the real
                        // `write` sits behind it and is never reached.
                        Ok(ToolOutput::new(format!(
                            "[blocked by hook] write to {} denied: no read of that file \
                             happened this run",
                            path.display()
                        )))
                    }
                    _ => original.call(ctx, req).await,
                }
            })
        }
    }

    #[tokio::test]
    async fn tool_hook_denies_write_to_never_read_file_during_agent_run() {
        // Workspace fixture: the model reads `service.env`, then tries to
        // write `draft.md`, a file the run never reads.
        let workspace = TempDir::new().expect("create temp workspace");
        let read_file = workspace.path().join("service.env");
        std::fs::write(&read_file, "LOG_LEVEL=debug\n").expect("write read fixture");
        let unread_target = workspace.path().join("draft.md");

        let hooks = HookSet::builder()
            .tool_hook(ReadBeforeWriteHook {
                read_files: Mutex::new(HashSet::new()),
            })
            .build();

        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([agent(
                "caller",
                AgentMode::Primary,
                allow_tools(&[read_meta::NAME, write_meta::NAME]),
                "prompt",
            )]))
            .defaults(AgentDefaults::with_model("openrouter/openai/gpt-4.1-mini"))
            .hooks(hooks)
            .build()
            .expect("runtime should build");

        // Script the model: first turn reads the fixture, second turn writes
        // the never-read target, final turn echoes the collected tool returns.
        let context = AgentBuildContext::new(
            Arc::new(runtime),
            Arc::new(catalog()),
            Arc::new(credentials()),
            Arc::from(workspace.path()),
        )
        .with_model_override(two_tools_then_text(
            (read_meta::NAME, json!({"file_path": "service.env"})),
            (
                write_meta::NAME,
                json!({"file_path": "draft.md", "content": "Draft notes."}),
            ),
            "Run finished.",
        ));
        let hooked = context.build("caller").expect("build should succeed");

        let result = hooked
            .run("Read the config, then write the draft.", ())
            .await
            .expect("run should complete");

        // The real `read` executed: its result is the only source of the
        // fixture content in the final answer.
        assert!(
            result.output().contains("LOG_LEVEL=debug"),
            "real read result should reach the model: {}",
            result.output()
        );

        // The denied `write` never executed; the hook's response reached the
        // model in its place and the target file was never created.
        assert!(
            result.output().contains("[blocked by hook]"),
            "hook denial should reach the model: {}",
            result.output()
        );
        assert!(
            !unread_target.exists(),
            "the denied write must not create {}",
            unread_target.display()
        );
    }

    /// Model settings overrides: applied per run, merged over the agent's
    /// configured settings, with prompt-prepend behavior untouched.
    ///
    /// Run-config hook that installs fixed model settings overrides.
    struct OverridingConfigHook {
        temperature: Option<f32>,
        top_p: Option<f32>,
    }

    impl RunConfigHook for OverridingConfigHook {
        fn configure<'a>(
            &'a self,
            _ctx: &'a HookRunContext<'a>,
            config: &'a mut RunConfig,
        ) -> RunConfigHookFuture<'a> {
            let temperature = self.temperature;
            let top_p = self.top_p;
            Box::pin(async move {
                config.model_settings_overrides =
                    Some(ModelSettingsOverrides { temperature, top_p });
                Ok(())
            })
        }
    }

    /// Run-config hook that injects prompt sections plus a temperature
    /// override.
    struct PromptAndSettingsOverrideConfigHook;

    impl RunConfigHook for PromptAndSettingsOverrideConfigHook {
        fn configure<'a>(
            &'a self,
            _ctx: &'a HookRunContext<'a>,
            config: &'a mut RunConfig,
        ) -> RunConfigHookFuture<'a> {
            Box::pin(async move {
                config.system_prompt = Some("agent system override".into());
                config.preamble_messages = vec![
                    PreambleMessage {
                        role: PreambleRole::System,
                        content: "sys note".into(),
                    },
                    PreambleMessage {
                        role: PreambleRole::User,
                        content: "user note".into(),
                    },
                ];
                config.model_settings_overrides = Some(ModelSettingsOverrides {
                    temperature: Some(0.9),
                    top_p: None,
                });
                Ok(())
            })
        }
    }

    /// Builds an agent that records each request's [`ModelSettings`] and
    /// echoes the last user prompt.
    ///
    /// The agent starts with temperature 0.3 and `top_p` 0.8.
    fn hooked_agent_with_settings_capture(
        hooks: HookSet,
    ) -> (HookedAgent, Arc<Mutex<Vec<ModelSettings>>>) {
        let captured: Arc<Mutex<Vec<ModelSettings>>> = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&captured);
        let model = FunctionModel::new(move |messages, settings| {
            seen.lock()
                .expect("captured settings should not be poisoned")
                .push(settings.clone());
            let last_user = messages
                .iter()
                .rev()
                .flat_map(|m| m.user_prompts())
                .next()
                .and_then(|prompt| prompt.as_text())
                .unwrap_or_default()
                .to_string();
            ModelResponse::text(last_user)
        });

        let mut defaults = AgentDefaults::with_model("openrouter/openai/gpt-4.1-mini");
        defaults.temperature = Some(0.3);
        defaults.top_p = Some(0.8);
        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([agent(
                "caller",
                AgentMode::Primary,
                allow_tools(&[]),
                "prompt",
            )]))
            .defaults(defaults)
            .hooks(hooks)
            .build()
            .expect("runtime should build");

        let context = AgentBuildContext::new(
            Arc::new(runtime),
            Arc::new(catalog()),
            Arc::new(credentials()),
            workspace_root(),
        )
        .with_model_override(model);
        let hooked = context.build("caller").expect("build should succeed");
        (hooked, captured)
    }

    #[tokio::test]
    async fn model_settings_override_replaces_only_the_overridden_setting_in_request() {
        let (hooked, captured) = hooked_agent_with_settings_capture(
            HookSet::builder()
                .run_config_hook(OverridingConfigHook {
                    temperature: Some(0.9),
                    top_p: None,
                })
                .build(),
        );

        hooked.run("hello", ()).await.expect("run should complete");

        {
            let seen = captured
                .lock()
                .expect("captured settings should not be poisoned");
            assert_eq!(seen.len(), 1, "one model request should have been made");
            assert_eq!(seen[0].temperature, Some(f64::from(0.9_f32)));
            assert_eq!(
                seen[0].top_p,
                Some(f64::from(0.8_f32)),
                "agent-configured top_p should be retained"
            );
        }

        // Mirror direction: a top_p-only override replaces top_p and keeps
        // the agent-configured temperature.
        let (hooked, captured) = hooked_agent_with_settings_capture(
            HookSet::builder()
                .run_config_hook(OverridingConfigHook {
                    temperature: None,
                    top_p: Some(0.6),
                })
                .build(),
        );

        hooked.run("hello", ()).await.expect("run should complete");

        {
            let seen = captured
                .lock()
                .expect("captured settings should not be poisoned");
            assert_eq!(seen.len(), 1, "one model request should have been made");
            assert_eq!(seen[0].top_p, Some(f64::from(0.6_f32)));
            assert_eq!(
                seen[0].temperature,
                Some(f64::from(0.3_f32)),
                "agent-configured temperature should be retained"
            );
        }
    }

    #[tokio::test]
    async fn run_without_model_settings_overrides_uses_agent_configured_settings() {
        // Absent overrides: `RunConfig::default()` flows through untouched.
        let (hooked, captured) = hooked_agent_with_settings_capture(
            HookSet::builder().run_hook(PassthroughRunHook).build(),
        );
        hooked.run("hello", ()).await.expect("run should complete");

        // All-None overrides: no field is set, so agent settings apply as-is.
        let (hooked, captured_empty) = hooked_agent_with_settings_capture(
            HookSet::builder()
                .run_config_hook(OverridingConfigHook {
                    temperature: None,
                    top_p: None,
                })
                .build(),
        );
        hooked.run("hello", ()).await.expect("run should complete");

        let expected = ModelSettings {
            temperature: Some(f64::from(0.3_f32)),
            top_p: Some(f64::from(0.8_f32)),
            ..ModelSettings::default()
        };
        for run in [captured, captured_empty] {
            let seen = run
                .lock()
                .expect("captured settings should not be poisoned");
            assert_eq!(seen.len(), 1, "one model request should have been made");
            assert_eq!(
                seen[0], expected,
                "no-override runs must use the agent's configured settings"
            );
        }
    }

    #[tokio::test]
    async fn prompt_sections_are_unchanged_when_model_settings_overrides_are_present() {
        let (hooked, captured) = hooked_agent_with_settings_capture(
            HookSet::builder()
                .run_config_hook(PromptAndSettingsOverrideConfigHook)
                .build(),
        );

        let output = hooked
            .run("base prompt", ())
            .await
            .expect("run should complete")
            .into_output();

        // The echoed prompt still leads with system prompt, preamble
        // messages in configured order, then the original prompt.
        assert_eq!(
            output,
            "agent system override\n\n[System] sys note\n\n[User] user note\n\nbase prompt"
        );

        // The same run carried the override, proving prompt handling is
        // untouched while model settings change.
        let seen = captured
            .lock()
            .expect("captured settings should not be poisoned");
        assert_eq!(seen[0].temperature, Some(f64::from(0.9_f32)));
        assert_eq!(
            seen[0].top_p,
            Some(f64::from(0.8_f32)),
            "agent-configured top_p should be retained"
        );
    }

    /// Run-config hook that records each dispatch it observes and injects
    /// one preamble section, standing in for config-hooks-only
    /// registrations.
    struct RecordingConfigHook {
        fires: Arc<Mutex<Vec<String>>>,
    }

    impl RunConfigHook for RecordingConfigHook {
        fn configure<'a>(
            &'a self,
            ctx: &'a HookRunContext<'a>,
            config: &'a mut RunConfig,
        ) -> RunConfigHookFuture<'a> {
            Box::pin(async move {
                self.fires
                    .lock()
                    .expect("fires should not be poisoned")
                    .push(ctx.run_id.to_string());
                config.preamble_messages.push(PreambleMessage {
                    role: PreambleRole::User,
                    content: "config-only note".into(),
                });
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn run_applies_config_hooks_when_no_run_hooks_are_registered() {
        // Configuration hooks must run even when there are no run hooks.
        let fires = Arc::new(Mutex::new(Vec::new()));
        let (hooked, _captured) = hooked_agent_with_settings_capture(
            HookSet::builder()
                .run_config_hook(RecordingConfigHook {
                    fires: Arc::clone(&fires),
                })
                .build(),
        );

        let output = hooked
            .run("base prompt", ())
            .await
            .expect("run should complete")
            .into_output();

        assert_eq!(
            output, "[User] config-only note\n\nbase prompt",
            "the config hook's preamble section must reach the model request"
        );
        let fires = fires.lock().expect("fires should not be poisoned");
        assert_eq!(fires.len(), 1, "the config hook must fire exactly once");
        assert!(!fires[0].is_empty(), "the hook context must carry a run id");
    }

    /// Model whose every request fails, so the inner agent run surfaces a
    /// real `AgentRunError::Model` failure.
    struct FailingModel {
        profile: serdes_ai_models::ModelProfile,
    }

    impl FailingModel {
        fn new() -> Self {
            Self {
                profile: serdes_ai_models::ModelProfile::default(),
            }
        }
    }

    #[async_trait::async_trait]
    impl serdes_ai_models::Model for FailingModel {
        fn name(&self) -> &str {
            "failing-model"
        }

        fn system(&self) -> &str {
            "test"
        }

        fn profile(&self) -> &serdes_ai_models::ModelProfile {
            &self.profile
        }

        async fn request(
            &self,
            _messages: &[ModelRequest],
            _settings: &serdes_ai::core::ModelSettings,
            _params: &serdes_ai_models::ModelRequestParameters,
        ) -> Result<serdes_ai::core::ModelResponse, serdes_ai_models::ModelError> {
            Err(serdes_ai_models::ModelError::api("upstream exploded"))
        }

        async fn request_stream(
            &self,
            _messages: &[ModelRequest],
            _settings: &serdes_ai::core::ModelSettings,
            _params: &serdes_ai_models::ModelRequestParameters,
        ) -> Result<serdes_ai_models::StreamedResponse, serdes_ai_models::ModelError> {
            Err(serdes_ai_models::ModelError::api("upstream exploded"))
        }
    }

    /// Run hook that delegates straight to `original`, standing in for any
    /// observer hook that never interferes with the run.
    struct PassthroughRunHook;

    impl RunHook for PassthroughRunHook {
        fn hook<'a>(
            &'a self,
            ctx: &'a HookRunContext<'a>,
            _config: &'a RunConfig,
            original: RunOriginal<'a>,
        ) -> RunHookFuture<'a> {
            original.call(ctx)
        }
    }

    /// Run hook that skips `original` and fails on its own.
    struct FailingRunHook;

    impl RunHook for FailingRunHook {
        fn hook<'a>(
            &'a self,
            _ctx: &'a HookRunContext<'a>,
            _config: &'a RunConfig,
            _original: RunOriginal<'a>,
        ) -> RunHookFuture<'a> {
            Box::pin(async {
                Err(reloaded_code_core::ToolError::Execution(
                    "hook rejected the run".into(),
                ))
            })
        }
    }

    /// Run hook that observes the original run's failure and substitutes its
    /// own error instead of propagating it.
    struct SubstitutingRunHook;

    impl RunHook for SubstitutingRunHook {
        fn hook<'a>(
            &'a self,
            ctx: &'a HookRunContext<'a>,
            _config: &'a RunConfig,
            original: RunOriginal<'a>,
        ) -> RunHookFuture<'a> {
            Box::pin(async move {
                match original.call(ctx).await {
                    Err(_) => Err(reloaded_code_core::ToolError::Execution(
                        "policy veto".into(),
                    )),
                    ok => ok,
                }
            })
        }
    }

    /// Run-config hook that fails its configuration step.
    struct FailingConfigHook;

    impl RunConfigHook for FailingConfigHook {
        fn configure<'a>(
            &'a self,
            _ctx: &'a HookRunContext<'a>,
            _config: &'a mut RunConfig,
        ) -> RunConfigHookFuture<'a> {
            Box::pin(async {
                Err(reloaded_code_core::ToolError::Execution(
                    "config hook rejected the run".into(),
                ))
            })
        }
    }

    #[tokio::test]
    async fn run_failure_keeps_original_error_variant_when_hook_propagates_it_untouched() {
        // The hook calls `original`, so the inner model failure flows
        // through the whole chain before reaching the caller.
        let hooks = HookSet::builder().run_hook(PassthroughRunHook).build();

        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([agent(
                "caller",
                AgentMode::Primary,
                allow_tools(&[]),
                "prompt",
            )]))
            .defaults(AgentDefaults::with_model("openrouter/openai/gpt-4.1-mini"))
            .hooks(hooks)
            .build()
            .expect("runtime should build");

        let context = AgentBuildContext::new(
            Arc::new(runtime),
            Arc::new(catalog()),
            Arc::new(credentials()),
            workspace_root(),
        )
        .with_model_override(FailingModel::new());
        let hooked = context.build("caller").expect("build should succeed");

        let err = hooked
            .run("trigger the failure", ())
            .await
            .err()
            .expect("run should fail");

        assert!(
            matches!(
                err,
                serdes_ai::agent::AgentRunError::Model(serdes_ai_models::ModelError::Api { .. })
            ),
            "inner model failure should keep its variant, got: {err:?}"
        );
        assert!(
            !err.to_string().contains("run hook error"),
            "untouched inner failure must not be labeled as a hook error: {err}"
        );
    }

    #[tokio::test]
    async fn run_failure_keeps_original_error_variant_when_model_settings_overrides_are_present() {
        // The override routes the run through `run_with_options`; its
        // failures must keep the same untouched-projection handling as
        // plain runs.
        let hooks = HookSet::builder()
            .run_config_hook(OverridingConfigHook {
                temperature: Some(0.9),
                top_p: None,
            })
            .build();

        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([agent(
                "caller",
                AgentMode::Primary,
                allow_tools(&[]),
                "prompt",
            )]))
            .defaults(AgentDefaults::with_model("openrouter/openai/gpt-4.1-mini"))
            .hooks(hooks)
            .build()
            .expect("runtime should build");

        let context = AgentBuildContext::new(
            Arc::new(runtime),
            Arc::new(catalog()),
            Arc::new(credentials()),
            workspace_root(),
        )
        .with_model_override(FailingModel::new());
        let hooked = context.build("caller").expect("build should succeed");

        let err = hooked
            .run("trigger the failure", ())
            .await
            .err()
            .expect("run should fail");

        assert!(
            matches!(
                err,
                serdes_ai::agent::AgentRunError::Model(serdes_ai_models::ModelError::Api { .. })
            ),
            "inner model failure should keep its variant, got: {err:?}"
        );
        assert!(
            !err.to_string().contains("run hook error"),
            "untouched inner failure must not be labeled as a hook error: {err}"
        );
    }

    #[tokio::test]
    async fn run_failure_is_labeled_hook_error_when_hook_returns_its_own_error() {
        // The hook skips `original` and fails on its own, so the model is
        // never invoked and the failure can only be hook-origin.
        let hooks = HookSet::builder().run_hook(FailingRunHook).build();

        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([agent(
                "caller",
                AgentMode::Primary,
                allow_tools(&[]),
                "prompt",
            )]))
            .defaults(AgentDefaults::with_model("openrouter/openai/gpt-4.1-mini"))
            .hooks(hooks)
            .build()
            .expect("runtime should build");

        let context = AgentBuildContext::new(
            Arc::new(runtime),
            Arc::new(catalog()),
            Arc::new(credentials()),
            workspace_root(),
        )
        .with_model_override(crate::mock::MockModel::new("unused").with_text_response("unused"));
        let hooked = context.build("caller").expect("build should succeed");

        let err = hooked
            .run("trigger the hook failure", ())
            .await
            .err()
            .expect("run should fail");

        match err {
            serdes_ai::agent::AgentRunError::Other(source) => {
                let message = source.to_string();
                assert!(
                    message.contains("run hook error"),
                    "hook-origin failure should be labeled as such: {message}"
                );
                assert!(
                    message.contains("hook rejected the run"),
                    "dispatched hook error should be preserved: {message}"
                );
            }
            other => panic!("hook-substituted failure should surface as Other, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn run_failure_is_labeled_hook_error_when_hook_substitutes_its_own_error() {
        // The hook replaces the model failure, so the caller should see a
        // hook error rather than the original failure.
        let hooks = HookSet::builder().run_hook(SubstitutingRunHook).build();

        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([agent(
                "caller",
                AgentMode::Primary,
                allow_tools(&[]),
                "prompt",
            )]))
            .defaults(AgentDefaults::with_model("openrouter/openai/gpt-4.1-mini"))
            .hooks(hooks)
            .build()
            .expect("runtime should build");

        let context = AgentBuildContext::new(
            Arc::new(runtime),
            Arc::new(catalog()),
            Arc::new(credentials()),
            workspace_root(),
        )
        .with_model_override(FailingModel::new());
        let hooked = context.build("caller").expect("build should succeed");

        let err = hooked
            .run("trigger the failure", ())
            .await
            .err()
            .expect("run should fail");

        match err {
            serdes_ai::agent::AgentRunError::Other(source) => {
                let message = source.to_string();
                assert!(
                    message.contains("run hook error"),
                    "hook-substituted failure should be labeled hook-origin: {message}"
                );
                assert!(
                    message.contains("policy veto"),
                    "hook's substituted error should be preserved: {message}"
                );
            }
            other => {
                panic!("hook-substituted failure must not surface the inner error, got: {other:?}")
            }
        }
    }

    #[tokio::test]
    async fn run_failure_is_labeled_config_hook_error_when_config_hook_fails() {
        // The config hook fails before the run chain or the model starts,
        // so the model is never invoked and the failure can only be
        // config-hook-origin.
        let hooks = HookSet::builder()
            .run_config_hook(FailingConfigHook)
            .build();

        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([agent(
                "caller",
                AgentMode::Primary,
                allow_tools(&[]),
                "prompt",
            )]))
            .defaults(AgentDefaults::with_model("openrouter/openai/gpt-4.1-mini"))
            .hooks(hooks)
            .build()
            .expect("runtime should build");

        let context = AgentBuildContext::new(
            Arc::new(runtime),
            Arc::new(catalog()),
            Arc::new(credentials()),
            workspace_root(),
        )
        .with_model_override(crate::mock::MockModel::new("unused").with_text_response("unused"));
        let hooked = context.build("caller").expect("build should succeed");

        let err = hooked
            .run("trigger the config hook failure", ())
            .await
            .err()
            .expect("run should fail");

        match err {
            serdes_ai::agent::AgentRunError::Other(source) => {
                let message = source.to_string();
                assert!(
                    message.contains("run config hook error"),
                    "config-hook failure should be labeled as such: {message}"
                );
                assert!(
                    message.contains("config hook rejected the run"),
                    "dispatched config-hook error should be preserved: {message}"
                );
            }
            other => panic!("config-hook failure should surface as Other, got: {other:?}"),
        }
    }
}
