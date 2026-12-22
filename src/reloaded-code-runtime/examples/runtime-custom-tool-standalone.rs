//! Register a portable tool with an inline agent and a single provider.
//!
//! Set `SYNTHETIC_API_KEY` or change the provider constants below.

use reloaded_code_agents::{AgentCatalog, AgentDefaults, AgentLoader, AgentRuntimeBuilder};
use reloaded_code_core::models::ProviderType;
use reloaded_code_core::{
    CustomTool, CustomToolDefinition, CustomToolFuture, ToolBuildContext, ToolCatalogEntry,
    ToolCatalogKind, ToolFactory, ToolOutput, ToolResult, ToolRunContext,
    context::{ToolContext, ToolPrompt},
};
use reloaded_code_runtime::AgentBuildContext;
use serde_json::json;
use std::sync::Arc;

mod support;

// Change the protocol, URL, model and key variable together.
const API: ProviderType = ProviderType::OpenAiCompletions;
const API_KEY_NAME: &str = "SYNTHETIC_API_KEY";
const API_KEY_VALUE: &str = ""; // Fallback when the variable is unset.
const BASE_URL: &str = "https://api.synthetic.new/openai/v1";
const MODEL_ID: &str = "synthetic/hf:zai-org/GLM-4.7-Flash";

struct ProjectInfoTool;

impl ToolContext for ProjectInfoTool {
    fn name(&self) -> &'static str {
        "project_info"
    }

    fn context(&self) -> ToolPrompt {
        ToolPrompt::Static("Use project_info to get demo metadata about this host application.")
    }
}

impl CustomTool for ProjectInfoTool {
    fn definition(&self) -> CustomToolDefinition {
        CustomToolDefinition::new(
            "project_info",
            "Returns host-provided metadata about the running environment.",
        )
        .with_parameters(json!({
            "type": "object",
            "properties": {
                "include_cwd": {
                    "type": "boolean",
                    "description": "Include the current working directory."
                }
            },
            "additionalProperties": false
        }))
    }

    fn call<'a>(
        &'a self,
        ctx: ToolRunContext<'a>,
        args: serde_json::Value,
    ) -> CustomToolFuture<'a> {
        Box::pin(async move {
            let include_cwd = args
                .get("include_cwd")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);

            let mut lines = vec![
                format!(
                    "called_by_model: {}",
                    ctx.model_name().unwrap_or("<unknown>")
                ),
                format!("run_id_present: {}", ctx.run_id().is_some()),
                format!("tool_call_id_present: {}", ctx.tool_call_id().is_some()),
            ];

            if include_cwd {
                lines.push(format!(
                    "cwd: {}",
                    std::env::current_dir()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default()
                ));
            }

            Ok(ToolOutput::new(lines.join("\n")))
        })
    }
}

impl ToolFactory for ProjectInfoTool {
    fn create(&self, _context: &ToolBuildContext<'_>) -> ToolResult<Arc<dyn CustomTool>> {
        Ok(Arc::new(ProjectInfoTool))
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), support::Error> {
    let credentials = support::key::credentials(API_KEY_NAME, API_KEY_VALUE)?;
    let models = support::catalog(MODEL_ID, API, BASE_URL, API_KEY_NAME)?;
    let mut agents = AgentCatalog::new();
    let markdown = "---
mode: primary
description: Example agent
permission:
  project_info: allow
  task: deny
---
Use the available tools and answer briefly.";
    AgentLoader::new().add_from_str(&mut agents, markdown, "demo")?;
    let runtime = AgentRuntimeBuilder::new()
        .catalog(agents)
        .defaults(AgentDefaults::with_model(MODEL_ID))
        .tools(vec![ToolCatalogEntry::new(
            "project_info",
            ToolCatalogKind::Custom,
        )])
        .custom_tool(ProjectInfoTool)
        .build()?;

    let context = AgentBuildContext::new(
        Arc::new(runtime),
        Arc::new(models),
        Arc::new(credentials),
        Arc::from(std::env::current_dir()?),
    );
    let agent = context.build("demo")?;
    let prompt = "Call project_info with include_cwd=true and summarize the response.";
    println!("{}", agent.run(prompt).await?.content);

    Ok(())
}
