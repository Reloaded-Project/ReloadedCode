//! Defines agent configurations, loading errors and tool settings.
//!
//! ## Re-exports
//!
//! **Configuration**
//!
//! - [`AgentConfig`] holds an agent's settings and prompt.
//! - [`AgentMode`] determines how callers can invoke the agent.
//! - [`PermissionRule`] controls access to a tool.
//! - [`parse_model_parts`] splits a model identifier into provider and model.
//!
//! **Load errors**
//!
//! - [`AgentLoadResult`] reports loading failures as [`AgentLoadError`].
//!
//! **Tool settings**
//!
//! - [`AgentToolSettings`] groups the settings for each agent.
//! - File tools: [`ReadToolSettings`], [`GrepToolSettings`], [`GlobToolSettings`].
//! - Shell and web tools: [`BashToolSettings`], [`WebFetchToolSettings`].

pub(crate) use config::RawFrontmatter;
pub use config::{parse_model_parts, AgentConfig, AgentMode, PermissionRule};
pub use error::{AgentLoadError, AgentLoadResult};
pub use tool_settings::{
    AgentToolSettings, BashToolSettings, GlobToolSettings, GrepToolSettings, ReadToolSettings,
    WebFetchToolSettings,
};

mod config;
mod error;
mod tool_settings;
