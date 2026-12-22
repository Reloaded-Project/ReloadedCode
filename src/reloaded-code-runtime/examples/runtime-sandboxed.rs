//! Restrict file tools to a temporary workspace.
//!
//! Set `SYNTHETIC_API_KEY` or change the provider constants below.

use reloaded_code_agents::{AgentCatalog, AgentDefaults, AgentLoader, AgentRuntimeBuilder};
use reloaded_code_core::models::ProviderType;
use reloaded_code_runtime::AgentBuildContext;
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
  read: allow
  glob: allow
  grep: allow
  edit: allow
  write: allow
  task: deny
---
Use the available tools and answer briefly.";
    AgentLoader::new().add_from_str(&mut agents, markdown, "demo")?;
    let runtime = AgentRuntimeBuilder::new()
        .catalog(agents)
        .defaults(AgentDefaults::with_model(MODEL_ID))
        .build()?;

    // Only this directory is visible to the file tools.
    let workspace = tempfile::tempdir()?;
    std::fs::write(
        workspace.path().join("notes.txt"),
        "The cache uses resolve_entry.",
    )?;
    let context = AgentBuildContext::new(
        Arc::new(runtime),
        Arc::new(models),
        Arc::new(credentials),
        Arc::from(workspace.path()),
    );
    let agent = context.build("demo")?;
    let prompt = "Read notes.txt and write a one-sentence summary to summary.txt.";
    println!("{}", agent.run(prompt).await?.content);

    Ok(())
}
