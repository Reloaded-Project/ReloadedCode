//! Holds your loaded agents, default settings, Task settings, and available tools.
//!
//! ## Public API
//!
//! - [`AgentRuntime`] holds agents, defaults, Task settings and tools.
//! - [`AgentDefaults`] supplies missing model settings.

use super::task::{build_callers, Caller, TaskTargetSummary};
use crate::AgentCatalog;
use ahash::AHashMap;
use reloaded_code_core::permissions::{ExpandError, Ruleset};
use reloaded_code_core::HookSet;
use reloaded_code_core::{SharedToolRegistry, TaskSettings, ToolCatalogEntry};
use std::sync::Arc;

/// Loaded agents, their defaults, Task settings and available tools.
#[derive(Debug, Clone)]
pub struct AgentRuntime {
    catalog: AgentCatalog,
    defaults: AgentDefaults,
    task_settings: TaskSettings,
    tools: Vec<ToolCatalogEntry>,
    custom_tool_registry: SharedToolRegistry,
    hooks: HookSet,
    callers: AHashMap<String, Caller>,
}

/// Default settings used when an agent doesn't specify them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentDefaults {
    /// Default model in `provider/model-id` format.
    pub model: Option<Box<str>>,

    /// Default sampling temperature.
    pub temperature: Option<f32>,

    /// Default nucleus sampling top-p.
    pub top_p: Option<f32>,
}

impl AgentRuntime {
    /// Resolves permissions and delegation targets before accepting runs.
    #[inline]
    pub(super) fn from_parts(
        catalog: AgentCatalog,
        defaults: AgentDefaults,
        task_settings: TaskSettings,
        tools: Vec<ToolCatalogEntry>,
        custom_tool_registry: SharedToolRegistry,
        hooks: HookSet,
    ) -> Result<Self, ExpandError> {
        let callers = build_callers(&catalog, &tools)?;

        Ok(Self {
            catalog,
            defaults,
            task_settings,
            tools,
            custom_tool_registry,
            hooks,
            callers,
        })
    }

    /// Provides access to the loaded agents.
    ///
    /// # Returns
    ///
    /// The catalog used for agent lookup by name.
    #[inline]
    pub fn catalog(&self) -> &AgentCatalog {
        &self.catalog
    }

    /// Provides defaults for settings an agent omits.
    ///
    /// # Returns
    ///
    /// The runtime's fallback model, temperature and top-p settings.
    #[inline]
    pub fn defaults(&self) -> &AgentDefaults {
        &self.defaults
    }

    /// Provides the delegation limits shared by all agents.
    ///
    /// # Returns
    ///
    /// A copy of the runtime's [`TaskSettings`].
    #[inline]
    pub fn task_settings(&self) -> TaskSettings {
        self.task_settings
    }

    /// Lists tools before applying agent permissions.
    ///
    /// # Returns
    ///
    /// All tool entries in catalog order.
    /// Use [`Self::allowed_tools`] for a specific agent.
    #[inline]
    pub fn tools(&self) -> &[ToolCatalogEntry] {
        &self.tools
    }

    /// Provides access to custom tool factories.
    ///
    /// # Returns
    ///
    /// The registry shared by agents in this runtime.
    #[inline]
    pub fn custom_tool_registry(&self) -> &SharedToolRegistry {
        &self.custom_tool_registry
    }

    /// Provides access to the registered hooks.
    ///
    /// # Returns
    ///
    /// Handlers for tool calls and run events.
    #[inline]
    pub fn hooks(&self) -> &HookSet {
        &self.hooks
    }

    /// Looks up a caller's permissions.
    ///
    /// # Arguments
    /// - `caller_name`: agent requesting access.
    ///
    /// # Returns
    /// The shared ruleset, or [`None`] for an unknown caller.
    #[inline]
    pub fn permission_ruleset(&self, caller_name: &str) -> Option<Arc<Ruleset>> {
        self.callers
            .get(caller_name)
            .map(|caller| Arc::clone(&caller.permissions))
    }

    /// Lists the tools available to a caller.
    ///
    /// # Arguments
    /// - `caller_name`: agent requesting access.
    ///
    /// # Returns
    /// Allowed tools in catalog order, or an empty slice for an unknown caller.
    ///
    /// # Remarks
    /// Most tools require permission for `"*"`.
    /// `task` requires at least one callable target with mode `all` or `subagent`.
    #[inline]
    pub fn allowed_tools(&self, caller_name: &str) -> &[ToolCatalogEntry] {
        self.callers
            .get(caller_name)
            .map_or(&[], |caller| caller.tools.as_slice())
    }

    /// Lists the agents the caller may delegate to via Task.
    ///
    /// # Arguments
    ///
    /// * `caller_name` - Name of the agent that wants to delegate.
    ///
    /// # Returns
    ///
    /// Summaries sorted by name, or an empty slice for an unknown caller.
    ///
    /// # Remarks
    /// Without `permission.task`, all [`AgentMode::All`] and
    /// [`AgentMode::Subagent`] agents qualify.
    /// Explicit rules filter that list by target name.
    ///
    /// [`AgentMode::All`]: crate::AgentMode::All
    /// [`AgentMode::Subagent`]: crate::AgentMode::Subagent
    #[inline]
    pub fn summarize_callable_targets(&self, caller_name: &str) -> &[TaskTargetSummary] {
        self.callers
            .get(caller_name)
            .map_or(&[], |caller| &caller.targets)
    }

    /// Returns whether the named caller may delegate to the given target.
    ///
    /// Looks up the caller's filtered callable-target list and performs a
    /// binary search for `target_name`.
    ///
    /// # Arguments
    /// - `caller_name`: Name of the agent that would originate the delegation.
    /// - `target_name`: Name of the candidate delegate target.
    ///
    /// # Returns
    /// - `true` if `target_name` appears in the caller's permitted target list.
    /// - `false` if the caller is not in the catalog or the target is absent.
    #[inline]
    pub fn can_delegate_to(&self, caller_name: &str, target_name: &str) -> bool {
        self.callers.get(caller_name).is_some_and(|caller| {
            caller
                .targets
                .binary_search_by(|summary| summary.name.as_ref().cmp(target_name))
                .is_ok()
        })
    }
}

impl AgentDefaults {
    /// Sets a default model and leaves temperature and `top_p` unset.
    ///
    /// # Arguments
    ///
    /// - `model`: Fallback model in `provider/model-id` format.
    #[inline]
    pub fn with_model(model: impl Into<Box<str>>) -> Self {
        Self {
            model: Some(model.into()),
            temperature: None,
            top_p: None,
        }
    }
}
