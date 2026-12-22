//! Markdown-agent runtime example using models.dev catalog.
//!
//! Loads markdown agents through [`AgentLoader`], builds one named agent through
//! [`AgentBuildContext`], and runs it.
//!
//! The model catalog is loaded from models.dev, which provides up-to-date
//! provider and model information from <https://models.dev/api.json>.
//!
//! Set `SYNTHETIC_API_KEY` or change the provider constants below.
//!      cargo run --example runtime-agents -p reloaded-code-runtime --features models-dev

use reloaded_code_agents::{AgentCatalog, AgentLoader, AgentRuntimeBuilder};
use reloaded_code_core::resolve_workspace_root;
use reloaded_code_runtime::ModelsDevCatalog;
use reloaded_code_runtime::{AgentBuildContext, AgentDefaults};
use std::{path::PathBuf, sync::Arc};

#[path = "support/key.rs"]
mod key;

const AGENT_NAME: &str = "basic/file-reader";
const API_KEY_NAME: &str = "SYNTHETIC_API_KEY";
const API_KEY_VALUE: &str = "";
const MODEL_ID: &str = "synthetic/hf:zai-org/GLM-4.7-Flash";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn core::error::Error>> {
    let examples_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples");
    let readme_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("README.md");
    let credentials = key::credentials(API_KEY_NAME, API_KEY_VALUE)?;

    // Load model catalog from models.dev (online-first with local cache fallback)
    let load_result = ModelsDevCatalog::load().await?;
    println!(
        "Loaded model catalog from models.dev (source: {:?})",
        load_result.source
    );

    // Load agents from the "agents" directory.
    let mut catalog = AgentCatalog::new();
    AgentLoader::new().add_directory(&mut catalog, &examples_root)?;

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
        examples_root.display()
    );
    let agent = build_context.build(AGENT_NAME)?;
    println!(
        "Built `{AGENT_NAME}` on demand with {} tools.",
        agent.tools().len()
    );

    let prompt = format!(
        "Read {} and summarize the runtime flow in three bullets.",
        readme_path.display()
    );
    let response = agent.run(prompt).await?;
    println!("{}", response.content);

    Ok(())
}
