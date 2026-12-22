---
hide:
  - toc
---

<link rel="stylesheet" href="assets/landing.css">

<div class="landing-hero">
  <h1>ReloadedCode</h1>
  <p class="tagline">
    Production-grade coding agent tools in Rust.<br>
    Stream model replies and tool calls in your application.
  </p>
</div>

<div class="landing-badges">
  <img alt="CI" src="https://github.com/Reloaded-Project/ReloadedCode/actions/workflows/rust.yml/badge.svg">
  <img alt="crates.io" src="https://img.shields.io/crates/v/reloaded-code-core.svg">

  <img alt="docs.rs" src="https://img.shields.io/docsrs/reloaded-code-core">
  <img alt="License" src="https://img.shields.io/crates/l/reloaded-code-core">

</div>

<div class="landing-cta">
  <a href="getting-started" class="md-button md-button--primary">Get Started</a>
  <a href="https://github.com/Reloaded-Project/ReloadedCode"
     class="md-button">View on GitHub</a>

  <a href="https://docs.rs/reloaded-code-core/latest/reloaded_code_core/"
     class="md-button">API Reference</a>
  <a href="examples.md" class="md-button">Examples</a>
</div>

---

## Why this project?

reloaded-code started as "an OpenCode for servers." Headless,
sandboxed, and cheap to host for non-commercial use.

[OpenCode] is a **TypeScript application** in its own process.
It uses <abbr title="opencode v1.14.21&#10;serve: 305 MiB RSS&#10;TUI: 525 MiB
RSS&#10;&#10;v1.4.2&#10;serve: 392 MiB RSS&#10;TUI: 679 MiB RSS">~305 MiB</abbr>
of RAM.

What if you need those same tools for a server? A Discord bot?
A CI pipeline? A custom product?

**reloaded-code** ships the same agent tools as a Rust library.
Choose your model API and grant tools explicitly.
Set `task: deny` to disable delegation.

<div class="landing-stats">
  <div class="stat-card">
    <div class="stat-value">3</div>
    <div class="stat-label">Selectable model APIs</div>
  </div>
  <div class="stat-card">
    <div class="stat-value">8</div>
    <div class="stat-label">Built-in tools</div>
  </div>
  <div class="stat-card">
    <div class="stat-value">~1,650</div>
    <div class="stat-label">Prompt and tool definition tokens</div>
  </div>
  <div class="stat-card">
    <div class="stat-value">6 / 11</div>
    <div class="stat-label">CI platforms / semver-stable APIs</div>
  </div>
</div>

## Features

<div class="feature-grid">
  <div class="feature-card">
    <h3>📄 File Operations</h3>
    <p>Read, write, and edit files with line-numbered output, offset/limit, and exact text replacement.</p>
  </div>
  <div class="feature-card">
    <h3>🔍 Search</h3>
    <p>Glob pattern matching and regex content search with match metadata and configurable limits.</p>
  </div>
  <div class="feature-card">
    <h3>💻 Shell Execution</h3>
    <p>Cross-platform command execution with timeout, captured output, and optional Linux sandboxing.</p>
  </div>
  <div class="feature-card">
    <h3>🌐 Web Fetch</h3>
    <p>Fetch URLs and convert HTML to markdown. Configurable timeouts and size limits.</p>
  </div>
  <div class="feature-card">
    <h3>🔒 Sandboxing</h3>
    <p>Linux <a href="https://github.com/containers/bubblewrap">bubblewrap</a> profiles for shell isolation. Network isolation, filtered filesystem, scrubbed env.</p>
  </div>
  <div class="feature-card">
    <h3>🤖 Agent Runtime</h3>
    <p>Load agent markdown files based on the OpenCode v1 format. Multi-agent delegation with recursion depth limits.</p>
  </div>
  <div class="feature-card">
    <h3>🗄️ Model Catalog</h3>
    <p>Sync the <a href="https://models.dev">models.dev</a> catalog with ETag caching, zstd compression, and offline fallback.</p>
  </div>
  <div class="feature-card">
    <h3>🔑 Permissions</h3>
    <p>Tools need permission, except <code>task</code>. If you omit it, agents can call any agent with mode <code>subagent</code> or <code>all</code>.</p>
  </div>
  <div class="feature-card">
    <h3>⚡ Async + Sync</h3>
    <p>Run agents with <a href="https://tokio.rs">Tokio</a>. If you only need the core tools, you can also use them in blocking mode.</p>
  </div>
  <div class="feature-card">
    <h3>🧩 Embeddable</h3>
    <p>Framework-agnostic core. Use the native runtime or build your own with the core primitives.</p>
  </div>
  <div class="feature-card">
    <h3>🪝 Hooks</h3>
    <p>Block, transform, observe tool calls and sessions. See <a href="hooks">Hooks</a>.</p>
  </div>
</div>

## Quick Start

**1.** Add the dependencies:

```toml
[dependencies]
reloaded-code-runtime = "0.3"
reloaded-code-agents = "0.1"
reloaded-code-core = "0.3"
reloaded-code-models-dev = "0.1"
tokio = { version = "1", features = ["rt", "macros"] }
```

**2.** Create an agent file (`agents/coder.md`):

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

**3.** Set `OPENAI_API_KEY` in your environment, then run this program:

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
        .catalog(catalog) // Use the agents we loaded above.
        .defaults(AgentDefaults::with_model(MODEL_ID))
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

See [Getting Started] for the full walkthrough with
dependency setup and an alternate path without agent files.

## Crate Map

<div class="crate-grid">
  <div class="crate-card">
    <h3><a href="https://crates.io/crates/reloaded-code-core">core</a></h3>
    <p>Framework-agnostic tools for building coding agents. File operations, search, shell, permissions, system prompts - use with any LLM framework.</p>
  </div>
  <div class="crate-card">
    <h3><a href="https://crates.io/crates/reloaded-code-agents">agents</a></h3>
    <p>Load agents from Markdown files, set tool permissions and add <a href="hooks">hooks</a> to watch or change tool calls.</p>
  </div>
  <div class="crate-card">
    <h3><a href="https://crates.io/crates/reloaded-code-runtime">runtime</a></h3>
    <p>Streaming Chat Completions, Responses and Anthropic Messages clients with tool calls, hooks and delegation.</p>
  </div>
  <div class="crate-card">
    <h3><a href="https://crates.io/crates/reloaded-code-provider-config">provider-config</a></h3>
    <p>YAML-based custom provider definitions. Add providers without writing Rust code, merge multiple config sources, convert to catalog types.</p>
  </div>
  <div class="crate-card">
    <h3><a href="https://crates.io/crates/reloaded-code-bubblewrap">bubblewrap</a></h3>
    <p>Sandbox shell execution on Linux. Network-isolated, filesystem-filtered profiles for untrusted input. Two presets included.</p>
  </div>
  <div class="crate-card">
    <h3><a href="https://crates.io/crates/reloaded-code-models-dev">models-dev</a></h3>
    <p>Sync the <a href="https://models.dev">models.dev</a> catalog with ETag caching and offline fallback.</p>
  </div>
</div>

## Comparison with OpenCode

<div class="md-typeset__table">
<table>
  <thead>
    <tr>
      <th>Aspect</th>
      <th>OpenCode</th>
      <th>reloaded-code</th>
    </tr>
  </thead>
  <tbody>
    <tr><td>Language</td><td>TypeScript</td><td>Rust</td></tr>
    <tr><td>Runtime</td><td>Bun</td><td><a href="https://tokio.rs">tokio</a> / blocking</td></tr>
    <tr><td>Memory</td><td><abbr title="OpenCode v1.14.21
serve: 305 MiB RSS
TUI: 525 MiB RSS

v1.4.2
serve: 392 MiB RSS
TUI: 679 MiB RSS">~305 MiB</abbr></td>

      <td>Depends on enabled features and workload</td></tr>
    <tr><td>Interface</td><td>TUI / Desktop / IDE</td><td>Library (headless, no UI)</td></tr>
    <tr><td>Agent format</td><td>Markdown + YAML</td><td>Similar format</td></tr>
    <tr><td>Permissions</td><td>Default-allow + interactive ask</td><td>Denied by default except for <code>task</code></td></tr>
    <tr><td>Tool set</td><td>14 tools</td><td>8 tools (core set)</td></tr>
    <tr><td>LLM framework</td><td>AI SDK (TypeScript)</td><td>Native runtime / bring your own</td></tr>
    <tr><td>Sandboxing</td><td>-</td><td>Linux <a href="https://github.com/containers/bubblewrap">bubblewrap</a> profiles</td></tr>
    <tr><td>Embeddable</td><td><abbr title="OpenCode runs as a separate server process; you embed it by calling its HTTP API from your client. The team is developing additional embedding options at time of writing.">Client/server HTTP API</abbr></td><td>Rust crate (library)</td></tr>
  </tbody>
</table>
</div>

See [Comparison with OpenCode] for a deeper breakdown.

[OpenCode]: https://opencode.ai/
[Getting Started]: getting-started.md
[Comparison with OpenCode]: comparison.md
