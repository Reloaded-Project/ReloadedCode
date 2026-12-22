//! Core tools for file systems and utilities.
//!
//! ## Re-exports
//!
//! - File operations: [`read_file`], [`write_file`], [`edit_file`].
//! - Search: [`glob_files`], [`grep_search`].
//! - Commands: [`execute_command`], [`execute_command_with_mode`].
//! - Tasks: [`TaskInput`], [`TaskOutput`], [`TaskSettings`].
//! - Todo lists: [`read_todos`], [`write_todos`].
//! - Web requests: `fetch_url` with the `tokio` or `blocking` feature.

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
    grep_search, GrepFileMatches, GrepFormattingSettings, GrepLineMatch, GrepOutput, GrepRequest,
    GrepSettings, DEFAULT_MAX_LINE_LENGTH,
};
pub use read::{read_file, ReadRequest, ReadSettings};
pub use task::{TaskInput, TaskOutput, TaskSettings};
pub use todo::{
    read_todos, write_todos, Todo, TodoPriority, TodoReadRequest, TodoState, TodoStatus,
    TodoWriteRequest,
};
#[cfg(any(feature = "tokio", feature = "blocking"))]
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
pub mod todo;
pub mod write;
// Webfetch available in both tokio and blocking modes
#[cfg(any(feature = "tokio", feature = "blocking"))]
pub mod webfetch;
