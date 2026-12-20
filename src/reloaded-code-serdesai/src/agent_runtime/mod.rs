//! Builds and runs SerdesAI agents from the `reloaded-code-agents` runtime.
//!
//! ## Re-exports
//!
//! From `reloaded-code-agents`:
//! - [`AgentRuntimeBuilder`] builds an [`AgentRuntime`] with [`AgentDefaults`].
//! - [`resolve_model_with_catalog`] returns a [`ResolvedModel`] or a
//!   [`ModelResolutionError`].
//!
//! SerdesAI adapters:
//! - [`AgentBuildContext`] builds agents by catalog name.
//! - [`HookedAgent`] runs an agent with the runtime's hooks.
//! - [`HookedAgentRunResult`] holds the output of a non-streaming run.
//! - [`AgentBuildError`] explains why an agent could not be built.

pub use build::AgentBuildError;
pub use reloaded_code_agents::{
    AgentDefaults, AgentRuntime, AgentRuntimeBuilder, ModelResolutionError, ResolvedModel,
    resolve_model_with_catalog,
};
pub use task::{AgentBuildContext, HookedAgent, HookedAgentRunResult};
pub(crate) use task::{TaskBuildContext, build_agent};

mod build;
mod hooked_agent;
mod model;
mod provider_bridge;
mod stream_events;
mod task;
#[cfg(test)]
pub(crate) mod test_stubs;
