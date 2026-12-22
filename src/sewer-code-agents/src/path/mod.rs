//! File-tool path resolver construction.
//!
//! ## Re-exports
//!
//! - [`FileToolResolver`] represents the selected path resolver.
//! - [`build_resolver_for_tool`] selects a resolver from permission rules.
//!   See its optimisation tiers for the mapping.

pub use resolver::{build_resolver_for_tool, FileToolResolver};

mod resolver;
