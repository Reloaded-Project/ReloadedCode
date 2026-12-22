//! Core tools for file systems and utilities.
//!
//! ## Re-exports
//!
//! - File operations: [`read_file`], [`write_file`], [`edit_file`].
//! - Search: [`glob_files`], [`grep_search`], [`grep_for_display`].
//! - Commands: [`execute_command`], [`execute_command_with_mode`].
//! - Tasks: [`TaskInput`], [`TaskOutput`], [`TaskSettings`].
//! - Web requests: `fetch_url` with the `webfetch` feature.

// Always available (sync or async based on runtime feature)
#[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
pub use bash::linux_bwrap_profile;
pub use bash::{
    execute_command, execute_command_with_mode, BashExecutionMode, BashOutput, BashRequest,
    BashSettings,
};
pub use edit::{edit_file, EditError, EditRequest, EditSettings};
pub use glob::{glob_files, GlobOutput, GlobRequest, GlobSettings};
pub use grep::{
    grep_for_display, grep_search, GrepFileMatches, GrepFormattingSettings, GrepLineMatch,
    GrepOutput, GrepRequest, GrepSettings, DEFAULT_MAX_LINE_LENGTH,
};
pub use read::{read_file, ReadRequest, ReadSettings};
pub use task::{TaskInput, TaskOutput, TaskSettings};
#[cfg(feature = "webfetch")]
pub use webfetch::{
    fetch_url, format_json, html_to_markdown, WebFetchOutput, WebFetchRequest, WebFetchSettings,
};
pub use write::{write_file, WriteRequest, WriteSettings};

pub mod bash;
pub mod edit;
pub mod glob;
pub mod grep;
pub mod read;
pub mod task;
pub mod write;
// Webfetch available in both tokio and blocking modes
#[cfg(feature = "webfetch")]
pub mod webfetch;
