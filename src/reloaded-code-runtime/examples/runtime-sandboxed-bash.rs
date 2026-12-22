//! Run the shell tool in a temporary Linux bubblewrap sandbox.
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
  bash: allow
  task: deny
---
Use the available tools and answer briefly.";
    AgentLoader::new().add_from_str(&mut agents, markdown, "demo")?;
    let runtime = AgentRuntimeBuilder::new()
        .catalog(agents)
        .defaults(AgentDefaults::with_model(MODEL_ID))
        .build()?;

    // Run the command in an empty directory, away from the checkout.
    let workspace = tempfile::tempdir()?;
    let context = AgentBuildContext::new(
        Arc::new(runtime),
        Arc::new(models),
        Arc::new(credentials),
        Arc::from(workspace.path()),
    );
    let context = context.with_temp_sandbox(reloaded_code_bubblewrap::Preset::PublicBot)?;
    let agent = context.build("demo")?;
    let prompt = "Run pwd and report the working directory.";
    println!("{}", agent.run(prompt).await?.content);

    Ok(())
}
