# Architecture

reloaded-code is a Rust workspace with six crates that layer on top of each
other. This page explains how they connect and where your code plugs in.

## Crate dependency graph

```mermaid
graph TD
    core["reloaded-code-core<br/><i>Tools, permissions and hooks</i>"]
    agents["reloaded-code-agents<br/><i>Agent markdown loader + runtime</i>"]
    runtime["reloaded-code-runtime<br/><i>Streaming model and tool loop</i>"]
    bubblewrap["reloaded-code-bubblewrap<br/><i>Linux sandbox profiles</i>"]
    modelsdev["reloaded-code-models-dev<br/><i>models.dev catalog sync</i>"]
    providerconfig["reloaded-code-provider-config<br/><i>Provider config loading</i>"]

    agents --> core
    runtime --> core
    runtime --> agents
    runtime -.->|optional| bubblewrap
    runtime -.->|catalog examples| modelsdev
    modelsdev --> core
    providerconfig --> core

    classDef default fill:#1C1C1C,stroke:#fa7774,strokeWidth:2px,color:#fff
```

## Layer overview

### reloaded-code-core

Core provides file, shell and web tools as plain functions
(`read_file`, `write_file`, `edit_file`, etc.), plus supporting types:

- **Path resolvers** - control which files tools can access
- **System prompt builder** - generates context-aware tool guidance
- **Permission engine** - last-match-wins rules with wildcard patterns
- **Custom tools** - register a `ToolFactory` by name in `CustomToolRegistry`
  and list the tool in the catalog with `ToolCatalogEntry`
- **Credential resolver** - API key lookup with override support ([details])
- **Model catalog** - compact hash-table-based provider/model lookup
- **Hook types** - `HookSet` and `HookSetBuilder` group tool and run hooks.
  See [Hooks](hooks.md).

Core doesn't depend on an LLM framework.
You can call these functions directly or use them with your own framework.

### reloaded-code-agents

Loads agent definitions from markdown files with YAML frontmatter. Provides:

- **AgentLoader** - scans directories for `.md` agent files
- **AgentCatalog** - name-to-config lookup table
- **AgentRuntime** - bundles catalog + defaults + permissions + task settings
  + the registered `HookSet`
- **AgentRuntimeBuilder** - accepts core tool catalogs, custom tool factories,
  and a `HookSet` (`.hooks(set)`)

Agent files use Markdown with YAML frontmatter, like [OpenCode] v1.

Permissions are [not identical].
Grant tools explicitly.
Set `task: deny` to disable delegation, which otherwise allows non-primary
targets.

### reloaded-code-runtime

Runs a named `Agent` with the permissions, hooks and limits from `AgentRuntime`.

Use [feature flags] to enable the APIs your models need.
The model catalog tells the runtime which API to use for each provider.

- `AgentBuildContext` shares the model catalog and connection pool across
  agents.
- `Agent::run` returns the answer and usage reported by the provider.
- `Agent::run_stream` delivers events as you poll, ending with a transcript.
- `task` starts an independent run for a permitted target, up to the
  configured depth.

### reloaded-code-bubblewrap

This Linux-only crate isolates shell commands with [bubblewrap].
Choose one of two sandbox profiles:

- **Public Bot** - for untrusted input (no network, minimal filesystem)
- **Trusted Maintenance** - trusted automation (read-only host `/`, network on)

### reloaded-code-models-dev

Syncs the online [models.dev] catalog into a compact
`ModelCatalog`. Features:

- ETag-based conditional HTTP requests
- [zstd]-compressed cache at level 3
- Offline fallback when network is unavailable

### reloaded-code-provider-config

Loads provider override configuration and turns it into provider catalog entries
that can be merged with or replace the defaults from models.dev.

## Where your code plugs in

Use `reloaded-code-runtime` to [build a streaming agent].
Supply your own model catalog or load it with `reloaded-code-models-dev`.

For a different agent loop, follow [Custom Framework] to call core tools
directly.

[OpenCode]: https://opencode.ai/
[bubblewrap]: https://github.com/containers/bubblewrap
[zstd]: https://facebook.github.io/zstd/
[details]: getting-started.md#credential-management
[Hooks]: hooks
[not identical]: migration.md
[models.dev]: https://models.dev
[Custom Framework]: guides/custom-framework.md
[feature flags]: feature-flags.md
[build a streaming agent]: getting-started.md
