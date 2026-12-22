# Getting Started

Build a read-only coding agent in Rust.
You'll need a Rust project and an API key for your LLM provider, such as
`OPENAI_API_KEY`.

The default build includes OpenAI Chat Completions, OpenAI Responses,
Anthropic and the web tool.
Use [feature flags] to select just one API or run a local model.

## Build your first agent

=== "With Agent Files"

    !!! info "Agents are defined as markdown files with YAML frontmatter"
        The format resembles [OpenCode] v1, but permissions are [not identical].

    **1.** Create an agent file at `agents/coder.md`:

    ```markdown
    ---
    name: coder
    mode: all
    description: A read-only coding agent.
    permission:
      read: allow
      glob: allow
      grep: allow
      task: deny
    ---

    You are a coding assistant. Use the available tools to complete the user's task.
    ```

    **2.** Add the dependencies:
    ```toml
    [dependencies]
    reloaded-code-runtime = "0.3"
    reloaded-code-agents = "0.1"
    reloaded-code-core = "0.3"
    reloaded-code-models-dev = "0.1"
    tokio = { version = "1", features = ["rt", "macros"] }
    ```

    **3.** Set `OPENAI_API_KEY` in your environment, then run the agent:

    ```rust
    use reloaded_code_agents::{AgentCatalog, AgentLoader, AgentRuntimeBuilder};
    use reloaded_code_core::CredentialResolver;
    use reloaded_code_models_dev::ModelsDevCatalog;
    use reloaded_code_runtime::{AgentBuildContext, AgentDefaults};
    use std::sync::Arc;

    const MODEL_ID: &str = "openai/gpt-4o";

    #[tokio::main(flavor = "current_thread")]
    async fn main() -> Result<(), Box<dyn std::error::Error>> {
        // Load agents from the "agents" directory.
        let mut catalog = AgentCatalog::new();
        AgentLoader::new().add_directory(&mut catalog, ".")?;

        // Sync the models.dev catalog (with ETag caching and offline fallback)
        let load_result = ModelsDevCatalog::load().await?;

        // Build runtime with a default model and the loaded agents
        let runtime = AgentRuntimeBuilder::new()
            .catalog(catalog)
            .defaults(AgentDefaults::with_model(MODEL_ID))
            .build()?;

        // Create a shared build context (catalog, credentials and workspace).
        // API keys and endpoints are resolved automatically by matching the
        // model string against the models.dev catalog (e.g. OPENAI_API_KEY).
        let build_context = AgentBuildContext::new(
            Arc::new(runtime),
            Arc::new(load_result.catalog),
            Arc::new(CredentialResolver::new()),
            Arc::from(reloaded_code_core::resolve_workspace_root()?),
        );

        // Build a named agent and run it
        let agent = build_context.build("coder")?;
        let response = agent.run("Find the Rust files in src/").await?;
        println!("{}", response.content);
        Ok(())
    }
    ```

=== "Without Agent Files"

    Use `AgentLoader::add_from_str` instead of `add_directory`:

    ```rust
    let mut catalog = AgentCatalog::new();
    let markdown = "---\nmode: primary\ndescription: Reader\npermission:\n  read: allow\n  glob: allow\n  task: deny\n---\nInspect Rust files.";
    AgentLoader::new().add_from_str(&mut catalog, markdown, "coder")?;
    ```

    The rest of the setup is the same as in **With Agent Files**.
    See [runtime-basic] for a complete example that supplies its own model
    catalog and prints text as the model generates it.

## Custom tools

Implement [`CustomTool`] and use [`ToolContext`] to tell the model when to
call it.
Register a [`ToolFactory`] on the same builder that holds your agents.

See [Tools > Custom tools] to give `coder` a `web_search` tool.

## Credential management

`CredentialResolver` looks up API keys by name, such as `"OPENAI_API_KEY"`.
If the override is missing or empty, it checks the environment variable.

```rust
use reloaded_code_core::CredentialResolver;

let mut resolver = CredentialResolver::new();
resolver.set_override("OPENAI_API_KEY", "sk-...");
```

For multi-tenant servers or shared CI runners where environment variables
should be ignored, use `CredentialResolver::without_env()`.

## Run the examples

Live examples use Synthetic by default.
Set `SYNTHETIC_API_KEY` or change the provider constants above `main`.

The OpenAI walkthrough uses `OPENAI_API_KEY` instead.

```bash
# Basic agent setup
cargo run --example runtime-basic -p reloaded-code-runtime

# Sandboxed file access (restricted to allowed directories)
cargo run --example runtime-sandboxed -p reloaded-code-runtime

# Sandboxed bash execution (Linux, requires bubblewrap)
cargo run --example runtime-sandboxed-bash --features linux-bubblewrap -p reloaded-code-runtime

# Agent catalog loading from markdown files
cargo run --example runtime-agents -p reloaded-code-runtime --features models-dev

# Multi-agent task delegation (orchestrator delegates to sub-agents)
cargo run --example runtime-task -p reloaded-code-runtime --features models-dev
```

See [Examples] for the full list with descriptions and
source links.

## Sandboxing for production

For production deployments handling untrusted input, enable sandboxing:

```toml
[dependencies]
reloaded-code-runtime = { version = "0.3", features = ["linux-bubblewrap"] }
```

Set file permissions and call `with_temp_sandbox` on the build context to
isolate shell commands with [bubblewrap].
The feature flag alone leaves the shell on the host. See
[Sandboxing](sandboxing.md) for the full guide.

### Common deployment profiles

- **Discord bot / chat bot** - For untrusted prompts, use the Public Bot
  profile with `AllowedPathResolver` to restrict file access.
  See [Sandboxing].
- **CI/CD pipeline** - Use the Trusted Maintenance profile
  (permissive; see [Sandboxing]) for build jobs
  where you control the inputs. Explicitly mount the cache directories so that
  build artifacts persist between runs.

To integrate another framework, see [Custom Framework].

## Blocking mode

The agent runtime requires Tokio.
For a separate program that calls core tools directly, you can use `blocking`:

```toml
[dependencies]
reloaded-code-core = { version = "0.3", default-features = false, features = ["blocking"] }
```

Don't combine `blocking` with `tokio`, `tokio-local` or the agent runtime.

## Next steps

- [Tools] - every tool's behaviour, inputs, and outputs
- [Agents] - define agents with markdown files and YAML frontmatter
- [Crate Structure] - understand how the six crates fit together

[OpenCode]: https://opencode.ai/
[bubblewrap]: https://github.com/containers/bubblewrap
[`ToolContext`]: https://docs.rs/reloaded-code-core/latest/reloaded_code_core/trait.ToolContext.html
[`CustomTool`]: https://docs.rs/reloaded-code-core/latest/reloaded_code_core/trait.CustomTool.html
[`ToolFactory`]: https://docs.rs/reloaded-code-core/latest/reloaded_code_core/trait.ToolFactory.html
[Examples]: examples.md
[Sandboxing]: sandboxing.md#the-two-profiles
[not identical]: migration.md
[runtime-basic]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/runtime-basic.rs
[runtime-agents]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/runtime-agents.rs
[Tools > Custom tools]: tools.md#custom-tools
[Custom Framework]: guides/custom-framework.md
[Tools]: tools.md
[Agents]: agents.md
[Crate Structure]: architecture.md
[feature flags]: feature-flags.md
