//! Stateless Task delegation example using the models.dev catalog.
//!
//! Loads markdown agents from `examples/agents/task-demo/`, builds the primary
//! orchestrator through [`AgentBuildContext::build`], and runs one
//! prompt that should delegate exactly once to `reader`.
//!
//! The tags in the transcript show which request produced each message.
//! For example, `<m0:assistant>` belongs to the first request.
//!
//! Set `SYNTHETIC_API_KEY` or change the provider constants below.
//!      cargo run --example runtime-task -p reloaded-code-runtime --features models-dev

use core::fmt::Write;
use futures_util::StreamExt;
use reloaded_code_agents::{AgentCatalog, AgentLoader, AgentRuntimeBuilder};
use reloaded_code_core::{TaskInput, resolve_workspace_root};
use reloaded_code_runtime::ModelsDevCatalog;
use reloaded_code_runtime::{AgentBuildContext, AgentDefaults, RunEvent};
use std::{
    io::{self, Write as IoWrite},
    path::PathBuf,
    sync::Arc,
};

#[path = "support/key.rs"]
mod key;

const AGENT_NAME: &str = "orchestrator";
const API_KEY_NAME: &str = "SYNTHETIC_API_KEY";
const API_KEY_VALUE: &str = "";
const MODEL_ID: &str = "synthetic/hf:zai-org/GLM-4.7-Flash";

struct OpenStreamTag {
    message_id: u32,
    tag: &'static str,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn core::error::Error>> {
    let agents_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("agents")
        .join("task-demo");
    let readme_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("README.md");
    let credentials = key::credentials(API_KEY_NAME, API_KEY_VALUE)?;

    let load_result = ModelsDevCatalog::load().await?;
    println!(
        "Loaded model catalog from models.dev (source: {:?})",
        load_result.source
    );

    let mut catalog = AgentCatalog::new();
    let loader = AgentLoader::new();
    loader.add_file(&mut catalog, agents_dir.join("orchestrator.md"))?;
    loader.add_file(&mut catalog, agents_dir.join("reader.md"))?;

    let runtime = AgentRuntimeBuilder::new()
        .catalog(catalog)
        .defaults(AgentDefaults::with_model(MODEL_ID))
        .build()?;
    let build_context = AgentBuildContext::new(
        Arc::new(runtime),
        Arc::new(load_result.catalog),
        Arc::new(credentials),
        Arc::from(resolve_workspace_root()?),
    );

    println!(
        "Loading named agent `{AGENT_NAME}` from {}",
        agents_dir.display()
    );
    let agent = build_context.build(AGENT_NAME)?;
    println!(
        "Built `{AGENT_NAME}` on demand with {} tools.",
        agent.tools().len()
    );

    let prompt = format!(
        "If the model supports visible reasoning output, think briefly before acting, then ask `reader` to give a short summary of {}.",
        readme_path.display(),
    );

    println!("\n=== Transcript (message ids, streamed where possible) ===");
    log_xml(0, "user", &prompt);

    let mut stream = agent.run_stream(prompt).await?;
    let mut current_message_id = 0u32;
    let mut request_count = 0u32;
    let mut tool_call_count = 0u32;

    // Track the open XML tag so we can append deltas without reopening it.
    let mut open_tag: Option<OpenStreamTag> = None;
    let mut arguments = String::new();

    while let Some(event) = stream.next().await {
        match event? {
            RunEvent::StepStart { step } => {
                close_stream_xml(&mut open_tag);
                current_message_id = step;
                request_count = request_count.saturating_add(1);
            }
            RunEvent::ThinkingDelta { text } => {
                write_stream_delta(&mut open_tag, current_message_id, "thinking", &text);
            }
            RunEvent::TextDelta { text } => {
                write_stream_delta(&mut open_tag, current_message_id, "assistant", &text);
            }
            RunEvent::ToolCallStart { tool_name, .. } => {
                close_stream_xml(&mut open_tag);
                log_xml(current_message_id, "tool", &tool_name);
                arguments.clear();
            }
            RunEvent::ToolCallDelta { delta, .. } => arguments.push_str(&delta),
            RunEvent::ToolCallComplete { tool_name, .. } => {
                tool_call_count += 1;
                let tag = if tool_name == "task" {
                    "task-input"
                } else {
                    "tool-input"
                };

                let content = render_tool_input(&tool_name, &arguments);
                log_xml(current_message_id, tag, &content);
            }
            RunEvent::StepEnd { .. } => {
                close_stream_xml(&mut open_tag);
            }
            RunEvent::RunComplete { .. } => {
                close_stream_xml(&mut open_tag);
            }
            _ => {}
        }
    }

    close_stream_xml(&mut open_tag);

    println!(
        "Root agent activity: {} model requests, {} tool calls",
        request_count, tool_call_count
    );

    Ok(())
}

fn log_xml(message_id: u32, tag: &str, content: &str) {
    // Long or multiline content gets block-style tags; short content fits on one line.
    if content.contains('\n') || content.len() > 120 {
        println!("<m{message_id}:{tag}>");
        println!("{content}");
        println!("</{tag}>");
        return;
    }

    let mut line = String::with_capacity(content.len() + tag.len() * 2 + 18);
    let _ = write!(line, "<m{message_id}:{tag}>{content}</{tag}>");
    println!("{line}");
}

fn write_stream_delta(
    open_tag: &mut Option<OpenStreamTag>,
    message_id: u32,
    tag: &'static str,
    text: &str,
) {
    if text.is_empty() {
        return;
    }

    // If the message or tag changed, close the previous open tag and start a new one.
    let is_same = open_tag
        .as_ref()
        .is_some_and(|t| t.message_id == message_id && t.tag == tag);
    if !is_same {
        close_stream_xml(open_tag);
        println!("<m{message_id}:{tag}>");
        *open_tag = Some(OpenStreamTag { message_id, tag });
    }

    print!("{text}");
    let _ = io::stdout().flush();
}

fn close_stream_xml(open_tag: &mut Option<OpenStreamTag>) {
    if let Some(tag) = open_tag.take() {
        println!();
        println!("</{}>", tag.tag);
    }
}

fn render_tool_input(tool_name: &str, args_text: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(args_text) {
        Ok(args) if tool_name == "task" => render_task_input(&args),
        Ok(args) => {
            serde_json::to_string_pretty(&args).expect("tool args serialization should succeed")
        }
        Err(_) => args_text.to_string(),
    }
}

fn render_task_input(args: &serde_json::Value) -> String {
    // Try to decode into the typed TaskInput shape; fall back to raw JSON.
    serde_json::from_value::<TaskInput>(args.clone())
        .and_then(|input| serde_json::to_string_pretty(&input))
        .unwrap_or_else(|_| {
            serde_json::to_string_pretty(args).expect("task args serialization should succeed")
        })
}
