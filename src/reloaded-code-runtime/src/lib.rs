//! Runs coding agents against streaming model APIs.
//!
//! - [`AgentBuildContext`] shares a catalog, credentials and workspace.
//! - [`Agent`] runs a named agent with its permitted tools and hooks.
//! - [`Prompt`] accepts text or a sequence of text and image parts.
//! - [`RunEvent`] reports streamed output, tools and the final transcript.

pub use agent::{Agent, RunStream};
pub use build::{AgentBuildContext, AgentBuildError};
pub use prompt::{Part, Prompt};
pub use reloaded_code_agents::AgentDefaults;
pub use reloaded_code_core::hooks::{RunEvent, RunEventHook, RunOutput};
#[cfg(feature = "models-dev")]
pub use reloaded_code_models_dev::ModelsDevCatalog;

mod agent;
mod build;
#[cfg(any(test, feature = "mock"))]
pub mod mock;
mod prompt;
mod provider;
#[cfg(test)]
mod test_helpers;
mod tools;
