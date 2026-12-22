//! Stream a read-only coding agent with a single provider.
//!
//! Set `SYNTHETIC_API_KEY` or change the provider constants below.

use futures_util::StreamExt;
use reloaded_code_agents::{AgentCatalog, AgentDefaults, AgentLoader, AgentRuntimeBuilder};
use reloaded_code_core::models::ProviderType;
use reloaded_code_runtime::AgentBuildContext;
use reloaded_code_runtime::RunEvent;
use std::sync::Arc;

mod support;

// Change the protocol, URL, model and key variable together.
const API: ProviderType = ProviderType::OpenAiCompletions;
const API_KEY_NAME: &str = "SYNTHETIC_API_KEY";
const API_KEY_VALUE: &str = ""; // Fallback when the variable is unset.
const BASE_URL: &str = "https://api.synthetic.new/openai/v1";
const MODEL_ID: &str = "synthetic/hf:zai-org/GLM-4.7-Flash";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), support::Error> {
    let credentials = support::key::credentials(API_KEY_NAME, API_KEY_VALUE)?;
    let models = support::catalog(MODEL_ID, API, BASE_URL, API_KEY_NAME)?;
    let mut agents = AgentCatalog::new();
    let markdown = "---
mode: primary
description: Example agent
permission:
  glob: allow
  task: deny
---
Use the available tools and answer briefly.";
    AgentLoader::new().add_from_str(&mut agents, markdown, "demo")?;
    let runtime = AgentRuntimeBuilder::new()
        .catalog(agents)
        .defaults(AgentDefaults::with_model(MODEL_ID))
        .build()?;

    let context = AgentBuildContext::new(
        Arc::new(runtime),
        Arc::new(models),
        Arc::new(credentials),
        Arc::from(std::env::current_dir()?),
    );
    let agent = context.build("demo")?;
    let prompt = "Use glob with path . and pattern *.rs to list Rust files in this directory.";
    let mut events = agent.run_stream(prompt).await?;
    while let Some(event) = events.next().await {
        match event? {
            RunEvent::TextDelta { text } => print!("{text}"),
            RunEvent::ToolCallStart { tool_name, .. } => println!("Calling {tool_name}"),
            RunEvent::RunComplete { .. } => println!(),
            _ => (),
        }
    }

    Ok(())
}
