<div align="center">

# ReloadedCode

**Embed coding agent tools in Rust with a small native runtime.**

[![CI]][ci-page] [![crates.io]][crates-io]
[![docs.rs]][docs-rs] [![License]][license-page]

[Get Started] · [Documentation] · [API Reference] · [Examples]

</div>

---

## Why this project?

ReloadedCode started as "an OpenCode for servers." Headless,
sandboxed, and cheap to host for non-commercial use.

[OpenCode] runs as a separate TypeScript process.
Its server uses about 305 MiB of resident memory (RSS).

What if you want those tools inside a **server**, **Discord bot**,
**CI pipeline**, or **custom product**?

**ReloadedCode** ships the same agent tools as a Rust library.
Choose your model API and grant tools explicitly.
Set `task: deny` to disable delegation.

|              | OpenCode                                                                                                                                                | ReloadedCode                             |
| ------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------- |
| Language     | TypeScript                                                                                                                                              | Rust                                     |
| Memory       | <abbr title="opencode v1.14.21&#10;serve: 305 MiB RSS&#10;TUI: 525 MiB RSS&#10;&#10;v1.4.2&#10;serve: 392 MiB RSS&#10;TUI: 679 MiB RSS">~305 MiB</abbr> | Depends on enabled features and workload |
| Interface    | TUI / Desktop / IDE                                                                                                                                     | Library (headless)                       |
| Agent format | Markdown + YAML                                                                                                                                         | Similar format                           |
| Embeddable   | HTTP API                                                                                                                                                | Rust crate                               |

## Features

**Tools and agents**

- **8 tools**: read, write, edit, glob, grep, bash, webfetch and task.
- **Agent files**: Markdown with YAML frontmatter, similar to [OpenCode] v1.
- **Delegation**: limit the depth of task chains across agents.
- **Prompt and tool definitions**: about 1,650 tokens for all tools or 560 for
  search only.

**Access controls**

- **Linux shell isolation**: Public Bot and Trusted Maintenance profiles
  for bubblewrap.
- **Path restrictions**: allowed directories and glob rules.
- **Permissions**: tools need permission, except `task`.
  If you omit `task`, agents can call any `subagent` or `all` agent.
  The last matching rule wins.

**Integration**

- **[models.dev] catalog**: ETag caching and offline fallback.
- **Async or blocking**: the runtime uses Tokio. Core tools also work in
  blocking programs.
- **Frameworks**: use the native runtime or bring your own.
- **Providers**: OpenAI Chat Completions, OpenAI Responses and Anthropic by
  default. [Select APIs and tools].
- **API compatibility**: CI checks 11 package and feature combinations
  for breaking changes and runs Clippy with `-D warnings`.

## Quick Start

```toml
[dependencies]
reloaded-code-runtime = "0.3"
reloaded-code-core = "0.3"
reloaded-code-agents = "0.1"
reloaded-code-models-dev = "0.1"
tokio = { version = "1", features = ["rt", "macros"] }
```

Our agent files resemble [OpenCode] Markdown with YAML frontmatter.

**1.** Create `agents/coder.md`:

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

**2.** Set `OPENAI_API_KEY` in your environment, then run this program:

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

    // Load the model catalog from models.dev.
    let load_result = ModelsDevCatalog::load().await?;

    let runtime = AgentRuntimeBuilder::new()
        .catalog(catalog)
        .defaults(AgentDefaults::with_model(MODEL_ID)) // Default model if not specified by agent.
        .build()?;

    let build_context = AgentBuildContext::new(
        Arc::new(runtime),
        Arc::new(load_result.catalog),
        Arc::new(CredentialResolver::new()),
        Arc::from(reloaded_code_core::resolve_workspace_root()?),
    );

    let agent = build_context.build("coder")?;
    let response = agent.run("Find the Rust files in src/").await?;
    println!("{}", response.content);
    Ok(())
}
```

## Crate Map

| Crate                               | Version | Description                                                                 |
| ----------------------------------- | ------- | --------------------------------------------------------------------------- |
| [**reloaded-code-core**]            | 0.3     | File, shell and web tools, path checks, permissions and custom tools        |
| [**reloaded-code-agents**]          | 0.1     | agent markdown loader similar to [OpenCode], typed catalog, runtime builder |
| [**reloaded-code-runtime**]         | 0.3     | Streaming model clients, tool execution, hooks and task delegation          |
| [**reloaded-code-bubblewrap**]      | 0.1     | Linux bubblewrap sandbox profiles (Public Bot + Trusted Maintenance)        |
| [**reloaded-code-models-dev**]      | 0.1     | models.dev catalog sync with ETag caching and offline fallback              |
| [**reloaded-code-provider-config**] | 0.1     | Provider configuration loading and provider catalog overrides               |

## Examples

```bash
# These examples use Synthetic. Set SYNTHETIC_API_KEY or edit the provider constants.
cargo run --example runtime-basic -p reloaded-code-runtime

# Sandboxed file access (restricted to allowed directories)
cargo run --example runtime-sandboxed -p reloaded-code-runtime

# Sandboxed bash execution (Linux, requires bubblewrap)
cargo run --example runtime-sandboxed-bash --features linux-bubblewrap -p reloaded-code-runtime

# Agent catalog loading from markdown files
cargo run --example runtime-agents -p reloaded-code-runtime --features models-dev

# Multi-agent task delegation (orchestrator + reader sub-agent)
cargo run --example runtime-task -p reloaded-code-runtime --features models-dev
```

## Documentation

- **[Documentation Site]** - guides, architecture, examples
- [reloaded-code-core README]
- [reloaded-code-agents README]
- [reloaded-code-runtime README]
- [reloaded-code-bubblewrap README]
- [reloaded-code-models-dev README]
- [Sandbox profiles and operator checklist]
- [API Reference (docs.rs)]

## Contributing

Contributions are welcome! Please ensure all tests pass and the code follows
our guidelines.

## License

Licensed under [Apache 2.0].

[OpenCode]: https://opencode.ai
[ci-page]: https://github.com/Reloaded-Project/ReloadedCode/actions
[crates-io]: https://crates.io/crates/reloaded-code-core
[docs-rs]: https://docs.rs/reloaded-code-core
[license-page]: ./LICENSE
[Get Started]: #quick-start
[Documentation]: https://reloaded-project.github.io/ReloadedCode/
[API Reference]: https://docs.rs/reloaded-code-core
[Examples]: #examples
[models.dev]: https://models.dev
[**reloaded-code-core**]: ./src/reloaded-code-core/
[**reloaded-code-agents**]: ./src/reloaded-code-agents/
[**reloaded-code-runtime**]: ./src/reloaded-code-runtime/
[**reloaded-code-bubblewrap**]: ./src/reloaded-code-bubblewrap/
[**reloaded-code-models-dev**]: ./src/reloaded-code-models-dev/
[**reloaded-code-provider-config**]: ./src/reloaded-code-provider-config/
[Documentation Site]: https://reloaded-project.github.io/ReloadedCode/
[reloaded-code-core README]: ./src/reloaded-code-core/README.md
[reloaded-code-agents README]: ./src/reloaded-code-agents/README.md
[reloaded-code-runtime README]: ./src/reloaded-code-runtime/README.md
[reloaded-code-bubblewrap README]: ./src/reloaded-code-bubblewrap/README.md
[reloaded-code-models-dev README]: ./src/reloaded-code-models-dev/README.md
[Sandbox profiles and operator checklist]: https://reloaded-project.github.io/ReloadedCode/extra_sandboxing_notes/
[API Reference (docs.rs)]: https://docs.rs/reloaded-code-core
[Apache 2.0]: ./LICENSE
[CI]: https://github.com/Reloaded-Project/ReloadedCode/actions/workflows/rust.yml/badge.svg
[crates.io]: https://img.shields.io/crates/v/reloaded-code-core.svg
[docs.rs]: https://img.shields.io/docsrs/reloaded-code-core
[License]: https://img.shields.io/crates/l/reloaded-code-core
[Select APIs and tools]: docs/src/feature-flags.md
