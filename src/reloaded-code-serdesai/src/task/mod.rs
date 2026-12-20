//! Builds and runs the SerdesAI `task` tool for delegating work to other agents.

pub(crate) use definition::task_tool_definition;
pub(crate) use handle::TaskHandle;
pub(crate) use tool::TaskTool;

mod definition;
mod handle;
mod tool;
