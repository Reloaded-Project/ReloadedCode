//! Collects hooks in execution order for a [`HookSet`].

use crate::hooks::{HookSet, RunConfigHook, RunEventHook, RunHook, SessionCompactFn, ToolHook};
use std::fmt;
use std::sync::Arc;

/// Builder for constructing [`HookSet`].
#[derive(Default)]
pub struct HookSetBuilder {
    hooks: HookSet,
}

impl HookSetBuilder {
    /// Creates a new, empty builder.
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a hook to the tool call chain.
    ///
    /// # Arguments
    ///
    /// - `hook`: intercepts a tool call and can pass it on via `original`.
    #[inline]
    #[must_use]
    pub fn tool_hook(self, hook: impl ToolHook) -> Self {
        self.shared_tool_hook(Arc::new(hook))
    }

    /// Appends a shared hook to the tool call chain.
    ///
    /// # Arguments
    ///
    /// - `hook`: shared instance that intercepts tool calls.
    #[inline]
    #[must_use]
    pub fn shared_tool_hook(mut self, hook: Arc<dyn ToolHook>) -> Self {
        self.hooks.tool_hooks.push(hook);
        self
    }

    /// Registers a session compaction callback separately from run events.
    ///
    /// # Arguments
    ///
    /// - `event`: function to call with the run context on compaction.
    #[inline]
    #[must_use]
    pub fn on_session_compact(mut self, event: SessionCompactFn) -> Self {
        self.hooks.session_compact.push(Some(event));
        self
    }

    /// Appends a hook that configures the run before run hooks start.
    ///
    /// # Arguments
    ///
    /// - `hook`: updates the configuration in place after earlier hooks.
    #[inline]
    #[must_use]
    pub fn run_config_hook(self, hook: impl RunConfigHook) -> Self {
        self.shared_run_config_hook(Arc::new(hook))
    }

    /// Appends a shared hook to the run configuration chain.
    ///
    /// # Arguments
    ///
    /// - `hook`: shared instance that updates the configuration in place.
    #[inline]
    #[must_use]
    pub fn shared_run_config_hook(mut self, hook: Arc<dyn RunConfigHook>) -> Self {
        self.hooks.run_config_hooks.push(hook);
        self
    }

    /// Appends a hook to the non-streaming run chain.
    ///
    /// # Arguments
    ///
    /// - `hook`: intercepts a run and can pass it on via `original`.
    #[inline]
    #[must_use]
    pub fn run_hook(self, hook: impl RunHook) -> Self {
        self.shared_run_hook(Arc::new(hook))
    }

    /// Appends a shared hook to the non-streaming run chain.
    ///
    /// # Arguments
    ///
    /// - `hook`: shared instance that intercepts runs.
    #[inline]
    #[must_use]
    pub fn shared_run_hook(mut self, hook: Arc<dyn RunHook>) -> Self {
        self.hooks.run_hooks.push(hook);
        self
    }

    /// Appends a hook that sees streamed events before the consumer does.
    ///
    /// # Arguments
    ///
    /// - `hook`: observes, rewrites or suppresses each event it receives.
    #[inline]
    #[must_use]
    pub fn run_event_hook(self, hook: impl RunEventHook) -> Self {
        self.shared_run_event_hook(Arc::new(hook))
    }

    /// Appends a shared hook to the streamed event chain.
    ///
    /// # Arguments
    ///
    /// - `hook`: shared instance that intercepts streamed events.
    #[inline]
    #[must_use]
    pub fn shared_run_event_hook(mut self, hook: Arc<dyn RunEventHook>) -> Self {
        self.hooks.run_event_hooks.push(hook);
        self
    }

    /// Finishes hook registration.
    ///
    /// # Returns
    ///
    /// A [`HookSet`] with each chain in registration order.
    #[inline]
    #[must_use]
    pub fn build(self) -> HookSet {
        self.hooks
    }
}

impl fmt::Debug for HookSetBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.hooks.fmt_counts(f, "HookSetBuilder")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::run_event::{RunEvent, RunEventContext, RunEventHook, RunEventHookResult};
    use crate::hooks::run_hook::{
        HookRunContext, RunConfig, RunConfigHook, RunConfigHookFuture, RunHookFuture, RunOriginal,
    };
    use crate::hooks::tool_hook::{ToolCallContext, ToolHookFuture, ToolOriginal, ToolRequest};

    #[test]
    fn hook_set_builder_new_produces_empty() {
        let hooks = HookSetBuilder::new().build();
        assert!(hooks.is_empty());
    }

    #[test]
    fn hook_set_builder_roundtrip() {
        let hooks = HookSet::builder().build();
        assert!(hooks.is_empty());
    }

    #[test]
    fn tool_hook_registration_makes_hook_set_non_empty() {
        struct Noop;

        impl ToolHook for Noop {
            fn hook<'a>(
                &'a self,
                ctx: &'a ToolCallContext<'a>,
                req: ToolRequest,
                original: ToolOriginal<'a>,
            ) -> ToolHookFuture<'a> {
                original.call(ctx, req)
            }
        }

        let hooks = HookSetBuilder::new().tool_hook(Noop).build();
        assert!(!hooks.is_empty());
        assert!(!hooks.tool_hooks_is_empty());
        assert_eq!(hooks.tool_hooks().len(), 1);
    }

    #[test]
    fn run_hook_registration_makes_hook_set_non_empty() {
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
        let hooks = HookSetBuilder::new().run_hook(NoopRun).build();
        assert!(!hooks.is_empty());
        assert!(!hooks.run_hooks_is_empty());
        assert_eq!(hooks.run_hooks().len(), 1);
    }

    #[test]
    fn shared_run_hook_registration() {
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
        let shared: Arc<dyn RunHook> = Arc::new(NoopRun);
        let hooks = HookSetBuilder::new().shared_run_hook(shared).build();
        assert!(!hooks.run_hooks_is_empty());
        assert_eq!(hooks.run_hooks().len(), 1);
    }

    #[test]
    fn run_event_hook_registration_makes_hook_set_non_empty() {
        struct NoopEvent;
        impl RunEventHook for NoopEvent {
            fn hook(&self, _ctx: &RunEventContext<'_>, event: RunEvent) -> RunEventHookResult {
                Ok(Some(event))
            }
        }

        let hooks = HookSetBuilder::new().run_event_hook(NoopEvent).build();
        assert!(!hooks.is_empty());
        assert!(!hooks.run_event_hooks_is_empty());
    }

    #[test]
    fn shared_run_event_hook_registration() {
        struct NoopEvent;
        impl RunEventHook for NoopEvent {
            fn hook(&self, _ctx: &RunEventContext<'_>, event: RunEvent) -> RunEventHookResult {
                Ok(Some(event))
            }
        }

        let shared: Arc<dyn RunEventHook> = Arc::new(NoopEvent);
        let hooks = HookSetBuilder::new().shared_run_event_hook(shared).build();
        assert!(!hooks.run_event_hooks_is_empty());
    }

    #[test]
    fn run_config_hook_registration_makes_hook_set_non_empty() {
        struct NoopConfig;
        impl RunConfigHook for NoopConfig {
            fn configure<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: &'a mut RunConfig,
            ) -> RunConfigHookFuture<'a> {
                Box::pin(async { Ok(()) })
            }
        }

        let hooks = HookSetBuilder::new().run_config_hook(NoopConfig).build();
        assert!(!hooks.is_empty());
        assert!(!hooks.run_config_hooks_is_empty());
        assert_eq!(hooks.run_config_hooks().len(), 1);
    }

    #[test]
    fn shared_run_config_hook_registration() {
        struct NoopConfig;
        impl RunConfigHook for NoopConfig {
            fn configure<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: &'a mut RunConfig,
            ) -> RunConfigHookFuture<'a> {
                Box::pin(async { Ok(()) })
            }
        }

        let shared: Arc<dyn RunConfigHook> = Arc::new(NoopConfig);
        let hooks = HookSetBuilder::new().shared_run_config_hook(shared).build();
        assert!(!hooks.run_config_hooks_is_empty());
        assert_eq!(hooks.run_config_hooks().len(), 1);
    }

    #[test]
    // Pins manual Debug: counts only, never hook contents (traits lack Debug).
    fn builder_debug_includes_run_config_hooks() {
        struct NoopConfig;
        impl RunConfigHook for NoopConfig {
            fn configure<'a>(
                &'a self,
                _ctx: &'a HookRunContext<'a>,
                _config: &'a mut RunConfig,
            ) -> RunConfigHookFuture<'a> {
                Box::pin(async { Ok(()) })
            }
        }

        let builder = HookSetBuilder::new().run_config_hook(NoopConfig);
        let debug = format!("{builder:?}");
        assert!(debug.contains("run_config_hooks: 1"));
    }

    #[test]
    fn builder_debug_includes_run_hooks() {
        let builder = HookSetBuilder::new();
        let debug = format!("{:?}", builder);
        assert!(debug.contains("run_hooks"));
    }

    #[test]
    fn builder_debug_includes_run_event_hooks() {
        struct NoopEvent;
        impl RunEventHook for NoopEvent {
            fn hook(&self, _ctx: &RunEventContext<'_>, event: RunEvent) -> RunEventHookResult {
                Ok(Some(event))
            }
        }

        let builder = HookSetBuilder::new().run_event_hook(NoopEvent);
        let debug = format!("{builder:?}");
        assert!(debug.contains("run_event_hooks: 1"));
    }
}
