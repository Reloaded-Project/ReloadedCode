//! HookSet - container and dispatch for all registered hooks and lifecycle events.

use crate::hooks::{
    HookRunContext, RunConfig, RunConfigHook, RunEvent, RunEventContext, RunEventHook,
    RunEventHookResult, RunExecutor, RunHook, RunHookFuture, RunOriginal, RunResult,
    SessionCompactFn, ToolCallContext, ToolExecutor, ToolHook, ToolHookFuture, ToolOriginal,
    ToolRequest, INLINE_CAP,
};
use std::fmt;
use std::sync::Arc;
use tinyvec::TinyVec;

/// All registered hooks and lifecycle events, stored per point.
#[derive(Clone, Default)]
pub struct HookSet {
    pub(super) tool_hooks: Vec<Arc<dyn ToolHook>>,
    pub(super) run_config_hooks: Vec<Arc<dyn RunConfigHook>>,
    pub(super) run_hooks: Vec<Arc<dyn RunHook>>,
    pub(super) run_event_hooks: Vec<Arc<dyn RunEventHook>>,
    pub(super) session_compact: TinyVec<[Option<SessionCompactFn>; INLINE_CAP]>,
}

impl HookSet {
    /// Returns `true` if no hooks are registered at any point.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tool_hooks.is_empty()
            && self.run_config_hooks.is_empty()
            && self.run_hooks.is_empty()
            && self.run_event_hooks.is_empty()
            && self.session_compact.is_empty()
    }

    /// Returns `true` if no tool hooks are registered.
    #[inline]
    #[must_use]
    pub fn tool_hooks_is_empty(&self) -> bool {
        self.tool_hooks.is_empty()
    }

    /// Returns `true` if no run-config hooks are registered.
    #[inline]
    #[must_use]
    pub fn run_config_hooks_is_empty(&self) -> bool {
        self.run_config_hooks.is_empty()
    }

    /// Returns `true` if no run hooks are registered.
    #[inline]
    #[must_use]
    pub fn run_hooks_is_empty(&self) -> bool {
        self.run_hooks.is_empty()
    }

    /// Returns `true` if no run-event hooks are registered.
    #[inline]
    #[must_use]
    pub fn run_event_hooks_is_empty(&self) -> bool {
        self.run_event_hooks.is_empty()
    }

    /// Borrows the tool call chain.
    ///
    /// # Returns
    ///
    /// Tool hooks in dispatch order, outermost first.
    #[inline]
    #[must_use]
    pub fn tool_hooks(&self) -> &[Arc<dyn ToolHook>] {
        &self.tool_hooks
    }

    /// Borrows the run configuration chain.
    ///
    /// # Returns
    ///
    /// Hooks in the order they update the configuration.
    #[inline]
    #[must_use]
    pub fn run_config_hooks(&self) -> &[Arc<dyn RunConfigHook>] {
        &self.run_config_hooks
    }

    /// Borrows the run hook chain.
    ///
    /// # Returns
    ///
    /// Run hooks in dispatch order, outermost first.
    #[inline]
    #[must_use]
    pub fn run_hooks(&self) -> &[Arc<dyn RunHook>] {
        &self.run_hooks
    }

    /// Starts building a [`HookSet`].
    ///
    /// # Returns
    ///
    /// A builder with no registered hooks.
    #[inline]
    #[must_use]
    pub fn builder() -> crate::hooks::builder::HookSetBuilder {
        crate::hooks::builder::HookSetBuilder::new()
    }

    /// Dispatches a tool call through the hook chain.
    ///
    /// # Arguments
    ///
    /// - `ctx`: identifies the tool, agent and run.
    /// - `req`: JSON arguments for the call.
    /// - `real_tool`: executor to call after the last hook or directly
    ///   if the chain is empty.
    ///
    /// # Returns
    ///
    /// A future yielding the tool output or a hook's replacement output.
    ///
    /// # Errors
    ///
    /// The future yields a [`ToolError`] if dispatch fails.
    ///
    /// [`ToolError`]: crate::ToolError
    #[inline]
    pub fn dispatch_tool<'a>(
        &'a self,
        ctx: &'a ToolCallContext<'a>,
        req: ToolRequest,
        real_tool: &'a dyn ToolExecutor,
    ) -> ToolHookFuture<'a> {
        if self.tool_hooks.is_empty() {
            return real_tool.execute(ctx, req);
        }
        ToolOriginal::new(&self.tool_hooks, real_tool).call(ctx, req)
    }

    /// Applies the run-config hook chain to `config`.
    ///
    /// # Arguments
    ///
    /// - `ctx`: identifies the agent, run and model.
    /// - `config`: initial settings for hooks to update in registration order.
    ///
    /// # Returns
    ///
    /// The final configuration, unchanged if the chain is empty.
    ///
    /// # Errors
    ///
    /// The first [`ToolError`] stops the chain.
    ///
    /// [`ToolError`]: crate::ToolError
    #[inline]
    pub async fn dispatch_run_config(
        &self,
        ctx: &HookRunContext<'_>,
        mut config: RunConfig,
    ) -> RunResult<RunConfig> {
        for hook in &self.run_config_hooks {
            hook.configure(ctx, &mut config).await?;
        }
        Ok(config)
    }

    /// Dispatches a run through the config and run hook chains.
    ///
    /// # Arguments
    ///
    /// - `ctx`: identifies the agent, run and model.
    /// - `config`: settings that config hooks update before run hooks read them.
    /// - `real_run`: executor that receives the final settings if the run
    ///   hooks pass the call through.
    ///
    /// # Returns
    ///
    /// A future yielding the run output or a hook's replacement output.
    ///
    /// # Errors
    ///
    /// - A config hook's [`ToolError`] prevents run hooks and execution.
    /// - The future also propagates errors from the run hook chain or executor.
    ///
    /// [`ToolError`]: crate::ToolError
    #[inline]
    pub fn dispatch_run<'a>(
        &'a self,
        ctx: &'a HookRunContext<'a>,
        config: RunConfig,
        real_run: &'a dyn RunExecutor,
    ) -> RunHookFuture<'a> {
        if self.run_hooks.is_empty() && self.run_config_hooks.is_empty() {
            return real_run.execute(ctx, config);
        }
        Box::pin(async move {
            let final_config = self.dispatch_run_config(ctx, config).await?;
            if self.run_hooks.is_empty() {
                real_run.execute(ctx, final_config).await
            } else {
                RunOriginal::new(&self.run_hooks, real_run, &final_config)
                    .call(ctx)
                    .await
            }
        })
    }

    /// Dispatches one streamed run event through the run-event hook chain.
    ///
    /// # Arguments
    ///
    /// - `ctx`: identifies the agent and model producing the stream.
    /// - `event`: event to pass from hook to hook in registration order.
    ///
    /// # Returns
    ///
    /// - `Ok(Some(event))`: final event, unchanged if the chain is empty.
    /// - `Ok(None)`: a hook suppressed the event and stopped the chain.
    ///
    /// # Errors
    ///
    /// The first [`ToolError`] stops the chain.
    ///
    /// [`ToolError`]: crate::ToolError
    #[inline]
    pub fn dispatch_run_event(
        &self,
        ctx: &RunEventContext<'_>,
        mut event: RunEvent,
    ) -> RunEventHookResult {
        if self.run_event_hooks.is_empty() {
            return Ok(Some(event));
        }
        for hook in &self.run_event_hooks {
            match hook.hook(ctx, event)? {
                Some(next) => event = next,
                None => return Ok(None),
            }
        }
        Ok(Some(event))
    }

    /// Calls session compaction callbacks separately from run hooks.
    ///
    /// # Arguments
    ///
    /// - `ctx`: run context to pass to each callback in registration order.
    #[inline]
    pub fn dispatch_session_compact(&self, ctx: &HookRunContext<'_>) {
        for event in self.session_compact.iter().flatten() {
            event(ctx);
        }
    }

    /// Shows hook counts under the builder's or the finished set's name.
    pub(super) fn fmt_counts(&self, f: &mut fmt::Formatter<'_>, name: &str) -> fmt::Result {
        f.debug_struct(name)
            .field("tool_hooks", &self.tool_hooks.len())
            .field("run_config_hooks", &self.run_config_hooks.len())
            .field("run_hooks", &self.run_hooks.len())
            .field("run_event_hooks", &self.run_event_hooks.len())
            .field("session_compact", &self.session_compact.len())
            .finish()
    }
}

impl fmt::Debug for HookSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_counts(f, "HookSet")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::run_event::{RunEvent, RunEventContext, RunEventHook, RunEventHookResult};
    use crate::hooks::run_hook::{
        EndReason, ModelSettingsOverrides, PreambleMessage, PreambleRole, RunConfig, RunConfigHook,
        RunConfigHookFuture, RunExecutor, RunHook, RunHookFuture, RunOriginal, RunOutput, RunUsage,
    };
    use crate::{ToolError, ToolOutput};
    use core::sync::atomic::{AtomicUsize, Ordering};
    use serde_json::json;
    use std::sync::Mutex;

    fn ready(output: impl Into<ToolOutput>) -> ToolHookFuture<'static> {
        let output = output.into();
        Box::pin(async move { Ok(output) })
    }

    const ECHO_CONTEXT: ToolCallContext<'static> = ToolCallContext {
        tool_name: "echo",
        agent_name: "coder",
        run_id: "r1",
    };

    fn echo<'a>(_: &'a ToolCallContext<'a>, request: ToolRequest) -> ToolHookFuture<'a> {
        ready(request.args["value"].as_str().unwrap())
    }

    /// Wraps a config mutation closure as a hook.
    fn mutate_hook<F>(mutate: F) -> impl RunConfigHook
    where
        F: Fn(&mut RunConfig) + Send + Sync + 'static,
    {
        struct Mutate<F>(F);
        impl<F> RunConfigHook for Mutate<F>
        where
            F: Fn(&mut RunConfig) + Send + Sync + 'static,
        {
            fn configure<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                config: &'a mut RunConfig,
            ) -> RunConfigHookFuture<'a> {
                Box::pin(async move {
                    (self.0)(config);
                    Ok(())
                })
            }
        }
        Mutate(mutate)
    }

    /// Builds a hook whose configure always fails validation.
    fn fail_hook(message: &'static str) -> impl RunConfigHook {
        struct Fail(&'static str);
        impl RunConfigHook for Fail {
            fn configure<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: &'a mut RunConfig,
            ) -> RunConfigHookFuture<'a> {
                Box::pin(async { Err(ToolError::validation(self.0)) })
            }
        }
        Fail(message)
    }

    #[test]
    fn hook_set_default_is_empty() {
        let hooks = HookSet::default();
        assert!(hooks.is_empty());
        assert!(hooks.tool_hooks_is_empty());
        assert!(hooks.run_hooks_is_empty());
    }

    #[test]
    fn hook_set_with_run_hooks_is_not_empty() {
        struct NoopRun;
        impl RunHook for NoopRun {
            fn hook<'a>(
                &'a self,
                ctx: &'a HookRunContext<'a>,
                _config: &'a RunConfig,
                original: RunOriginal<'a>,
            ) -> RunHookFuture<'a> {
                original.call(ctx)
            }
        }
        let hooks = HookSet::builder().run_hook(NoopRun).build();
        assert!(!hooks.is_empty());
        assert!(!hooks.run_hooks_is_empty());
        assert_eq!(hooks.run_hooks().len(), 1);
    }

    // ── Tool dispatch ──────────────────────────────────────────────────────────

    #[tokio::test]
    async fn dispatch_should_call_tool_when_no_hooks() {
        // Arrange
        let hooks = HookSet::default();
        let request = ToolRequest::new(json!({"value": "ok"}));

        // Act
        let output = hooks
            .dispatch_tool(&ECHO_CONTEXT, request, &echo)
            .await
            .unwrap();

        // Assert
        assert_eq!(output.content, "ok");
    }

    #[tokio::test]
    async fn dispatch_should_nest_tool_hooks_in_registration_order() {
        // Arrange
        struct Prefix;
        struct Suffix;

        impl ToolHook for Prefix {
            fn hook<'a>(
                &'a self,
                ctx: &'a ToolCallContext<'a>,
                mut req: ToolRequest,
                original: ToolOriginal<'a>,
            ) -> ToolHookFuture<'a> {
                Box::pin(async move {
                    req.args["value"] =
                        json!(format!("pre-{}", req.args["value"].as_str().unwrap()));
                    let mut output = original.call(ctx, req).await?;
                    output.content.push_str("-post");
                    Ok(output)
                })
            }
        }

        impl ToolHook for Suffix {
            fn hook<'a>(
                &'a self,
                ctx: &'a ToolCallContext<'a>,
                mut req: ToolRequest,
                original: ToolOriginal<'a>,
            ) -> ToolHookFuture<'a> {
                Box::pin(async move {
                    req.args["value"] =
                        json!(format!("{}-inner", req.args["value"].as_str().unwrap()));
                    let mut output = original.call(ctx, req).await?;
                    output.content.push_str("-innerpost");
                    Ok(output)
                })
            }
        }

        let hooks = HookSet::builder()
            .tool_hook(Prefix)
            .tool_hook(Suffix)
            .build();
        let request = ToolRequest::new(json!({"value": "x"}));

        // Act
        let output = hooks
            .dispatch_tool(&ECHO_CONTEXT, request, &echo)
            .await
            .unwrap();

        // Assert
        assert_eq!(output.content, "pre-x-inner-innerpost-post");
    }

    #[tokio::test]
    async fn dispatch_tool_hook_can_block_without_calling_original() {
        struct Block;
        struct RealTool;

        impl ToolHook for Block {
            fn hook<'a>(
                &'a self,
                _ctx: &'a ToolCallContext<'a>,
                _req: ToolRequest,
                _original: ToolOriginal<'a>,
            ) -> ToolHookFuture<'a> {
                Box::pin(async { Ok(ToolOutput::new("blocked")) })
            }
        }

        impl ToolExecutor for RealTool {
            fn execute<'a>(
                &'a self,
                _ctx: &'a ToolCallContext<'a>,
                _req: ToolRequest,
            ) -> ToolHookFuture<'a> {
                ready("should not run")
            }
        }

        let hooks = crate::hooks::builder::HookSetBuilder::new()
            .tool_hook(Block)
            .build();
        let ctx = ToolCallContext {
            tool_name: "bash",
            agent_name: "coder",
            run_id: "r1",
        };
        let output = hooks
            .dispatch_tool(&ctx, ToolRequest::new(json!({})), &RealTool)
            .await
            .unwrap();

        assert_eq!(output.content, "blocked");
    }

    // --- Run config dispatch tests ---------------------------------------------

    fn run_ctx() -> HookRunContext<'static> {
        HookRunContext {
            agent_name: "coder",
            run_id: "r1",
            model_name: "gpt-4o",
        }
    }

    #[tokio::test]
    async fn dispatch_run_config_applies_hooks_in_registration_order() {
        let hooks = HookSet::builder()
            .run_config_hook(mutate_hook(|config| {
                config.system_prompt = Some("base".into());
            }))
            .run_config_hook(mutate_hook(|config| {
                let tagged = format!("{}-tagged", config.system_prompt.take().unwrap_or_default());
                config.system_prompt = Some(tagged);
            }))
            .build();
        let config = hooks
            .dispatch_run_config(&run_ctx(), RunConfig::default())
            .await
            .unwrap();

        // "base-tagged" proves the second hook saw the first hook's
        // mutation, not its own starting value.
        assert_eq!(config.system_prompt.as_deref(), Some("base-tagged"));
    }

    #[tokio::test]
    async fn dispatch_run_config_accumulates_mutations_across_hooks() {
        let mut input = RunConfig::default();
        input.preamble_messages.push(PreambleMessage {
            role: PreambleRole::System,
            content: "seeded".into(),
        });

        let hooks = HookSet::builder()
            .run_config_hook(mutate_hook(|config| {
                config.system_prompt = Some("sys".into());
            }))
            .run_config_hook(mutate_hook(|config| {
                config.preamble_messages.push(PreambleMessage {
                    role: PreambleRole::User,
                    content: "ctx".into(),
                });
                config.model_settings_overrides = Some(ModelSettingsOverrides {
                    temperature: Some(0.2),
                    top_p: Some(0.9),
                });
            }))
            .build();
        let config = hooks.dispatch_run_config(&run_ctx(), input).await.unwrap();

        // The caller's seeded preamble survives and every hook's field
        // writes accumulate: the config is threaded through, not replaced.
        assert_eq!(config.system_prompt.as_deref(), Some("sys"));
        assert_eq!(config.preamble_messages.len(), 2);
        let overrides = config.model_settings_overrides.unwrap();
        assert_eq!(overrides.temperature, Some(0.2));
        assert_eq!(overrides.top_p, Some(0.9));
    }

    #[tokio::test]
    async fn dispatch_run_config_stops_at_first_error() {
        struct MustNotRun;

        impl RunConfigHook for MustNotRun {
            fn configure<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: &'a mut RunConfig,
            ) -> RunConfigHookFuture<'a> {
                panic!("later hooks must not run after a hook error");
            }
        }

        let hooks = HookSet::builder()
            .run_config_hook(fail_hook("config rejected the run"))
            .run_config_hook(MustNotRun)
            .build();
        let result = hooks
            .dispatch_run_config(&run_ctx(), RunConfig::default())
            .await;
        assert!(matches!(result, Err(ToolError::Validation { .. })));
    }

    #[tokio::test]
    async fn dispatch_run_config_empty_chain_returns_config_unchanged() {
        struct Passthrough;
        impl RunEventHook for Passthrough {
            fn hook(&self, _ctx: &RunEventContext<'_>, event: RunEvent) -> RunEventHookResult {
                Ok(Some(event))
            }
        }

        let input = RunConfig {
            system_prompt: Some("sys".into()),
            preamble_messages: vec![PreambleMessage {
                role: PreambleRole::System,
                content: "ctx".into(),
            }],
            ..RunConfig::default()
        };

        // Other hook chains registered, config chain empty: the config
        // bypasses the chain untouched.
        let hooks = HookSet::builder().run_event_hook(Passthrough).build();
        assert!(!hooks.is_empty());
        assert!(hooks.run_config_hooks_is_empty());

        let config = hooks.dispatch_run_config(&run_ctx(), input).await.unwrap();
        assert_eq!(config.system_prompt.as_deref(), Some("sys"));
        assert_eq!(config.preamble_messages.len(), 1);
    }

    #[test]
    fn hook_set_with_run_config_hooks_is_not_empty() {
        let hooks = HookSet::builder()
            .run_config_hook(mutate_hook(|_| {}))
            .build();
        assert!(!hooks.is_empty());
        assert!(!hooks.run_config_hooks_is_empty());
        assert_eq!(hooks.run_config_hooks().len(), 1);
    }

    #[test]
    // Pins manual Debug: counts only, never hook contents (traits lack Debug).
    fn hook_set_debug_includes_run_config_hooks_count() {
        let hooks = HookSet::builder()
            .run_config_hook(mutate_hook(|_| {}))
            .build();
        let debug = format!("{hooks:?}");
        assert!(debug.contains("run_config_hooks: 1"));
    }

    // --- Run dispatch tests ----------------------------------------------------

    #[tokio::test]
    async fn dispatch_run_empty_calls_real_run_directly() {
        struct RealRun;

        impl RunExecutor for RealRun {
            fn execute<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                config: RunConfig,
            ) -> RunHookFuture<'a> {
                let content = config.system_prompt.unwrap_or_else(|| "default".into());
                Box::pin(async move {
                    Ok(RunOutput {
                        content,
                        reason: EndReason::Completed,
                        usage: RunUsage::default(),
                    })
                })
            }
        }

        let hooks = HookSet::default();
        let ctx = HookRunContext {
            agent_name: "coder",
            run_id: "r1",
            model_name: "gpt-4o",
        };
        let output = hooks
            .dispatch_run(&ctx, RunConfig::default(), &RealRun)
            .await
            .unwrap();

        assert_eq!(output.content, "default");
    }

    #[tokio::test]
    async fn dispatch_run_hooks_wrap_real_run() {
        struct Wrap;
        impl RunHook for Wrap {
            fn hook<'a>(
                &'a self,
                ctx: &'a HookRunContext<'a>,
                config: &'a RunConfig,
                original: RunOriginal<'a>,
            ) -> RunHookFuture<'a> {
                Box::pin(async move {
                    // The run hook sees the config-hook-amended final
                    // config: the same values the executor receives.
                    let seen = config.system_prompt.clone();
                    let mut output = original.call(ctx).await?;
                    output
                        .content
                        .push_str(&format!("-saw:{}-post", seen.unwrap_or_default()));
                    Ok(output)
                })
            }
        }

        struct RealRun;
        impl RunExecutor for RealRun {
            fn execute<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                config: RunConfig,
            ) -> RunHookFuture<'a> {
                let prompt = config.system_prompt.unwrap_or_else(|| "default".into());
                let preamble = config
                    .preamble_messages
                    .iter()
                    .map(|message| message.content.as_str())
                    .collect::<Vec<_>>()
                    .join("+");
                Box::pin(async move {
                    Ok(RunOutput {
                        content: format!("{prompt}|{preamble}"),
                        reason: EndReason::Completed,
                        usage: RunUsage::default(),
                    })
                })
            }
        }

        let hooks = crate::hooks::builder::HookSetBuilder::new()
            .run_config_hook(mutate_hook(|config| {
                config.system_prompt = Some("overridden".into());
                config.preamble_messages.push(PreambleMessage {
                    role: PreambleRole::User,
                    content: "ctx".into(),
                });
            }))
            .run_hook(Wrap)
            .build();
        let ctx = HookRunContext {
            agent_name: "coder",
            run_id: "r1",
            model_name: "gpt-4o",
        };
        // Seed a preamble no hook writes: the executor's owned config
        // must carry both the seed and the hook-amended fields.
        let mut input = RunConfig::default();
        input.preamble_messages.push(PreambleMessage {
            role: PreambleRole::System,
            content: "seeded".into(),
        });
        let output = hooks.dispatch_run(&ctx, input, &RealRun).await.unwrap();

        assert_eq!(output.content, "overridden|seeded+ctx-saw:overridden-post");
        assert_eq!(output.reason, EndReason::Completed);
    }

    #[tokio::test]
    async fn dispatch_run_config_hooks_only_feed_executor() {
        struct RealRun;
        impl RunExecutor for RealRun {
            fn execute<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                config: RunConfig,
            ) -> RunHookFuture<'a> {
                let content = config.system_prompt.unwrap_or_else(|| "default".into());
                Box::pin(async move {
                    Ok(RunOutput {
                        content,
                        reason: EndReason::Completed,
                        usage: RunUsage::default(),
                    })
                })
            }
        }

        let hooks = crate::hooks::builder::HookSetBuilder::new()
            .run_config_hook(mutate_hook(|config| {
                config.system_prompt = Some("cfg-only".into());
            }))
            .build();
        assert!(hooks.run_hooks_is_empty());
        let ctx = HookRunContext {
            agent_name: "coder",
            run_id: "r1",
            model_name: "gpt-4o",
        };
        let output = hooks
            .dispatch_run(&ctx, RunConfig::default(), &RealRun)
            .await
            .unwrap();

        assert_eq!(output.content, "cfg-only");
    }

    #[tokio::test]
    async fn dispatch_run_config_hook_error_aborts_before_run_chain() {
        struct MustNotRun;
        impl RunHook for MustNotRun {
            fn hook<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: &'a RunConfig,
                _original: RunOriginal<'a>,
            ) -> RunHookFuture<'a> {
                panic!("run hooks must not run after a config hook error");
            }
        }

        struct PanicRun;
        impl RunExecutor for PanicRun {
            fn execute<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: RunConfig,
            ) -> RunHookFuture<'a> {
                panic!("executor must not run after a config hook error");
            }
        }

        let hooks = crate::hooks::builder::HookSetBuilder::new()
            .run_config_hook(fail_hook("config rejected the run"))
            .run_hook(MustNotRun)
            .build();
        let ctx = HookRunContext {
            agent_name: "coder",
            run_id: "r1",
            model_name: "gpt-4o",
        };
        let result = hooks
            .dispatch_run(&ctx, RunConfig::default(), &PanicRun)
            .await;
        assert!(matches!(result, Err(ToolError::Validation { .. })));
    }

    #[tokio::test]
    async fn dispatch_run_hook_error_stops_the_chain() {
        struct FailingHook;
        impl RunHook for FailingHook {
            fn hook<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: &'a RunConfig,
                _original: RunOriginal<'a>,
            ) -> RunHookFuture<'a> {
                Box::pin(async { Err(ToolError::validation("hook rejected the run")) })
            }
        }

        struct MustNotRun;
        impl RunHook for MustNotRun {
            fn hook<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: &'a RunConfig,
                _original: RunOriginal<'a>,
            ) -> RunHookFuture<'a> {
                panic!("later hooks must not run after a hook error");
            }
        }

        struct PanicRun;
        impl RunExecutor for PanicRun {
            fn execute<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: RunConfig,
            ) -> RunHookFuture<'a> {
                panic!("executor must not run after a hook error");
            }
        }

        let hooks = crate::hooks::builder::HookSetBuilder::new()
            .run_hook(FailingHook)
            .run_hook(MustNotRun)
            .build();
        let ctx = HookRunContext {
            agent_name: "coder",
            run_id: "r1",
            model_name: "gpt-4o",
        };
        let result = hooks
            .dispatch_run(&ctx, RunConfig::default(), &PanicRun)
            .await;
        assert!(matches!(result, Err(ToolError::Validation { .. })));
    }

    #[tokio::test]
    async fn dispatch_run_hook_can_skip_without_calling_original() {
        struct Skip;
        struct RealRun;

        impl RunHook for Skip {
            fn hook<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: &'a RunConfig,
                _original: RunOriginal<'a>,
            ) -> RunHookFuture<'a> {
                Box::pin(async {
                    Ok(RunOutput {
                        content: "skipped".into(),
                        reason: EndReason::Completed,
                        usage: RunUsage::default(),
                    })
                })
            }
        }

        impl RunExecutor for RealRun {
            fn execute<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: RunConfig,
            ) -> RunHookFuture<'a> {
                Box::pin(async {
                    Ok(RunOutput {
                        content: "should not run".into(),
                        reason: EndReason::Completed,
                        usage: RunUsage::default(),
                    })
                })
            }
        }

        let hooks = crate::hooks::builder::HookSetBuilder::new()
            .run_hook(Skip)
            .build();
        let ctx = HookRunContext {
            agent_name: "coder",
            run_id: "r1",
            model_name: "gpt-4o",
        };
        let output = hooks
            .dispatch_run(&ctx, RunConfig::default(), &RealRun)
            .await
            .unwrap();

        assert_eq!(output.content, "skipped");
    }

    #[tokio::test]
    async fn dispatch_run_two_hooks_unwind_order() {
        static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

        struct First;
        struct Second;

        impl RunHook for First {
            fn hook<'a>(
                &'a self,
                ctx: &'a HookRunContext<'a>,
                _config: &'a RunConfig,
                original: RunOriginal<'a>,
            ) -> RunHookFuture<'a> {
                LOG.lock().unwrap().push("first-before".into());
                Box::pin(async move {
                    let output = original.call(ctx).await?;
                    LOG.lock().unwrap().push("first-after".into());
                    Ok(output)
                })
            }
        }

        impl RunHook for Second {
            fn hook<'a>(
                &'a self,
                ctx: &'a HookRunContext<'a>,
                _config: &'a RunConfig,
                original: RunOriginal<'a>,
            ) -> RunHookFuture<'a> {
                LOG.lock().unwrap().push("second-before".into());
                Box::pin(async move {
                    let output = original.call(ctx).await?;
                    LOG.lock().unwrap().push("second-after".into());
                    Ok(output)
                })
            }
        }

        struct RealRun;
        impl RunExecutor for RealRun {
            fn execute<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: RunConfig,
            ) -> RunHookFuture<'a> {
                Box::pin(async {
                    Ok(RunOutput {
                        content: "ok".into(),
                        reason: EndReason::Completed,
                        usage: RunUsage::default(),
                    })
                })
            }
        }

        LOG.lock().unwrap().clear();
        let hooks = crate::hooks::builder::HookSetBuilder::new()
            .run_hook(First)
            .run_hook(Second)
            .build();
        let ctx = HookRunContext {
            agent_name: "t",
            run_id: "r1",
            model_name: "m",
        };
        hooks
            .dispatch_run(&ctx, RunConfig::default(), &RealRun)
            .await
            .unwrap();

        let log = LOG.lock().unwrap();
        assert_eq!(
            *log,
            vec![
                "first-before".to_string(),
                "second-before".to_string(),
                "second-after".to_string(),
                "first-after".to_string(),
            ]
        );
    }

    // --- Run event dispatch tests ---------------------------------------------

    fn event_ctx() -> RunEventContext<'static> {
        RunEventContext {
            agent_name: "coder",
            model_name: "gpt-5.6-luna",
        }
    }

    #[test]
    fn dispatch_run_event_empty_chain_returns_event_unchanged() {
        let hooks = HookSet::default();
        assert!(hooks.run_event_hooks_is_empty());
        let event = RunEvent::TextDelta { text: "hi".into() };
        let decision = hooks
            .dispatch_run_event(&event_ctx(), event.clone())
            .unwrap();
        assert_eq!(decision, Some(event));
    }

    #[test]
    fn dispatch_run_event_rewrite_publishes_rewritten_event() {
        struct UpperCase;
        impl RunEventHook for UpperCase {
            fn hook(&self, _ctx: &RunEventContext<'_>, event: RunEvent) -> RunEventHookResult {
                match event {
                    RunEvent::TextDelta { text } => Ok(Some(RunEvent::TextDelta {
                        text: text.to_uppercase(),
                    })),
                    other => Ok(Some(other)),
                }
            }
        }

        let hooks = HookSet::builder().run_event_hook(UpperCase).build();
        let decision = hooks
            .dispatch_run_event(&event_ctx(), RunEvent::TextDelta { text: "raw".into() })
            .unwrap();
        assert_eq!(decision, Some(RunEvent::TextDelta { text: "RAW".into() }));
    }

    #[test]
    fn dispatch_run_event_suppression_stops_the_chain() {
        struct SuppressText;
        impl RunEventHook for SuppressText {
            fn hook(&self, _ctx: &RunEventContext<'_>, event: RunEvent) -> RunEventHookResult {
                match event {
                    RunEvent::TextDelta { .. } => Ok(None),
                    other => Ok(Some(other)),
                }
            }
        }
        struct MustNotRun;
        impl RunEventHook for MustNotRun {
            fn hook(&self, _ctx: &RunEventContext<'_>, _event: RunEvent) -> RunEventHookResult {
                panic!("later hooks must not see a suppressed event");
            }
        }

        let hooks = HookSet::builder()
            .run_event_hook(SuppressText)
            .run_event_hook(MustNotRun)
            .build();
        let decision = hooks
            .dispatch_run_event(
                &event_ctx(),
                RunEvent::TextDelta {
                    text: "secret".into(),
                },
            )
            .unwrap();
        assert_eq!(decision, None);
    }

    #[test]
    fn dispatch_run_event_applies_hooks_in_registration_order() {
        struct Tag(&'static str);
        impl RunEventHook for Tag {
            fn hook(&self, _ctx: &RunEventContext<'_>, event: RunEvent) -> RunEventHookResult {
                match event {
                    RunEvent::TextDelta { text } => Ok(Some(RunEvent::TextDelta {
                        text: format!("{text}-{}", self.0),
                    })),
                    other => Ok(Some(other)),
                }
            }
        }

        let hooks = HookSet::builder()
            .run_event_hook(Tag("first"))
            .run_event_hook(Tag("second"))
            .build();
        let decision = hooks
            .dispatch_run_event(&event_ctx(), RunEvent::TextDelta { text: "x".into() })
            .unwrap();
        // The second hook must see the first hook's rewrite, proving
        // registration order.
        assert_eq!(
            decision,
            Some(RunEvent::TextDelta {
                text: "x-first-second".into()
            })
        );
    }

    #[test]
    fn dispatch_run_event_error_propagates_and_stops_the_chain() {
        struct Fail;
        impl RunEventHook for Fail {
            fn hook(&self, _ctx: &RunEventContext<'_>, _event: RunEvent) -> RunEventHookResult {
                Err(ToolError::validation("hook rejected the event"))
            }
        }
        struct MustNotRun;
        impl RunEventHook for MustNotRun {
            fn hook(&self, _ctx: &RunEventContext<'_>, _event: RunEvent) -> RunEventHookResult {
                panic!("later hooks must not run after a hook error");
            }
        }

        let hooks = HookSet::builder()
            .run_event_hook(Fail)
            .run_event_hook(MustNotRun)
            .build();
        let error = hooks
            .dispatch_run_event(&event_ctx(), RunEvent::OutputReady)
            .unwrap_err();
        assert!(matches!(error, ToolError::Validation { .. }));
    }

    #[test]
    fn hook_set_debug_includes_run_event_hooks_count() {
        struct Passthrough;
        impl RunEventHook for Passthrough {
            fn hook(&self, _ctx: &RunEventContext<'_>, event: RunEvent) -> RunEventHookResult {
                Ok(Some(event))
            }
        }

        let hooks = HookSet::builder().run_event_hook(Passthrough).build();
        let debug = format!("{hooks:?}");
        assert!(debug.contains("run_event_hooks: 1"));
    }

    #[tokio::test]
    async fn session_compact_dispatch_untouched() {
        static COMPACTS: AtomicUsize = AtomicUsize::new(0);

        fn on_compact(_ctx: &HookRunContext<'_>) {
            COMPACTS.fetch_add(1, Ordering::SeqCst);
        }

        COMPACTS.store(0, Ordering::SeqCst);
        let hooks = crate::hooks::builder::HookSetBuilder::new()
            .on_session_compact(on_compact)
            .build();
        let ctx = HookRunContext {
            agent_name: "coder",
            run_id: "r1",
            model_name: "gpt-4o",
        };

        hooks.dispatch_session_compact(&ctx);
        assert_eq!(COMPACTS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn hook_set_debug_includes_run_hooks_count() {
        struct NoopRun;
        impl RunHook for NoopRun {
            fn hook<'a>(
                &'a self,
                ctx: &'a HookRunContext<'a>,
                _config: &'a RunConfig,
                original: RunOriginal<'a>,
            ) -> RunHookFuture<'a> {
                original.call(ctx)
            }
        }
        let hooks = HookSet::builder().run_hook(NoopRun).build();
        let debug = format!("{:?}", hooks);
        assert!(debug.contains("run_hooks: 1"));
    }
}
