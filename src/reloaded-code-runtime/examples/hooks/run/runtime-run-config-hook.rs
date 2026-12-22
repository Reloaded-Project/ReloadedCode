//! `RunConfigHook` preamble injection on both run paths with a mock model.
//!
//! This example registers a `RunConfigHook` via `AgentRuntimeBuilder::hooks()`
//! that injects a preamble message into every run's config, then runs the
//! same agent through `Agent::run()` and `Agent::run_stream()`.
//!
//! `MockModel::echo()` shows that the `[System]` line is part of the user message.
//!
//! Mode scoping: `RunConfigHook` fires on `run()` and `run_stream()`.
//! `RunHook` keeps lifecycle control on `run()` only; run the
//! `runtime-run-hook` example for that demo.
//!
//! Expected output:
//!   Built agent with 0 tools.
//!   [PreambleInjector] injecting preamble for agent=config-hook-demo
//!   run() prompt:
//!   [System] You are a helpful assistant.
//!
//!   Say hello.
//!   [PreambleInjector] injecting preamble for agent=config-hook-demo
//!   run_stream() prompt:
//!   [System] You are a helpful assistant.
//!
//!   Say hello.
//!
//! Run with:
//! ```sh
//! cargo run --example runtime-run-config-hook \
//!     -p reloaded-code-runtime --features mock
//! ```

use futures_util::StreamExt;
use reloaded_code_agents::AgentCatalog;
use reloaded_code_core::{
    HookRunContext, HookSet, PreambleMessage, PreambleRole, RunConfig, RunConfigHook,
    RunConfigHookFuture,
};
use reloaded_code_runtime::RunEvent;
use reloaded_code_runtime::mock::MockModel;

#[path = "../shared.rs"]
mod shared;

struct PreambleInjector;

impl RunConfigHook for PreambleInjector {
    fn configure<'a>(
        &'a self,
        ctx: &'a HookRunContext<'a>,
        config: &'a mut RunConfig,
    ) -> RunConfigHookFuture<'a> {
        Box::pin(async move {
            println!(
                "[PreambleInjector] injecting preamble for agent={}",
                ctx.agent_name
            );
            config.preamble_messages.push(PreambleMessage {
                role: PreambleRole::System,
                content: "You are a helpful assistant.".into(),
            });
            Ok(())
        })
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn core::error::Error>> {
    let hooks = HookSet::builder().run_config_hook(PreambleInjector).build();

    let catalog = AgentCatalog::from_entries([shared::agent_config(
        "config-hook-demo",
        "config hook demo",
        "You are a config hook demo agent.",
    )]);

    let build_context = shared::build_agent_context(catalog, hooks);

    let agent = build_context
        .with_model_override(MockModel::echo())
        .build("config-hook-demo")?;
    println!("Built agent with {} tools.", agent.tools().len());

    let response = agent.run("Say hello.").await?;
    println!("run() prompt:\n{}", response.content);

    let mut stream = agent.run_stream("Say hello.").await?;
    let mut streamed_prompt = String::new();
    while let Some(item) = stream.next().await {
        if let RunEvent::TextDelta { text } = item? {
            streamed_prompt.push_str(&text);
        }
    }

    println!("run_stream() prompt:\n{streamed_prompt}");
    Ok(())
}
