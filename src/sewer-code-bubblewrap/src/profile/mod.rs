//! Bubblewrap profile types, builders, and preset helpers.
//!
//! ## Re-exports
//!
//! Public callers should use the short aliases in this module:
//! - [`Builder`] - builds a sandbox profile
//! - [`Profile`] - validated sandbox profile ready for repeated execution
//! - [`Preset`] - preset name stored on the profile
//! - [`TmpBacking`] - how sandbox `/tmp` is mounted
//!
//! Sandbox setup:
//! - [`create_sandbox`] and [`create_sandbox_with`] use caller-supplied paths.
//! - [`create_temp_sandbox`] uses temporary directories.

pub use builder::Builder;
pub use factory::{
    create_sandbox, create_sandbox_with, create_temp_sandbox, CreateSandboxError, SandboxDirs,
    TempSandboxDirs,
};
pub use types::{
    Availability, EnvVar, FileMount, FileOverlay, NetworkPolicy, Preset, Profile, Symlink,
    TmpBacking,
};

mod builder;
mod factory;
pub(crate) mod layout;
mod presets;
mod types;
pub(crate) mod validation;
