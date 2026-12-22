# reloaded-code-agents

[![Crates.io]][crates-io] [![Docs.rs]][docs-rs]

Load Markdown agents into a typed catalog and evaluate tool permissions.

[Documentation] · [API Reference]

Agent files resemble [OpenCode] v1 files, but permissions are [not identical].

## Loading agents

Use [`AgentLoader`] to read agent files from a directory, then store them in
an [`AgentCatalog`] for lookup by name:

```rust,no_run
use reloaded_code_agents::{AgentCatalog, AgentLoader};

let loader = AgentLoader::new();
let mut catalog = AgentCatalog::new();

loader.add_directory(&mut catalog, "/home/user/.opencode")?;

for agent in catalog.iter() {
    println!("{}: {}", agent.name, agent.description);
}
# Ok::<(), reloaded_code_agents::AgentLoadError>(())
```

## Agent file format

Agent files are markdown with YAML frontmatter.

If you use [OpenCode], you may recognize fields such as [`mode`],
[`model`] and [`permissions`].

### Complete example

```markdown
---
name: code-searcher
mode: subagent
description: Searches codebases to find relevant files and extracts content
model: synthetic/hf:moonshotai/Kimi-K2.5
permission:
  read: allow
  grep: allow
  task: deny
tool_settings:
  read:
    line_numbers: false
  grep:
    line_numbers: false
---

You are a code search assistant. Use grep to find relevant files and code patterns,
then read the matching files to extract and summarize the content.
```

### Frontmatter fields

**Required:**
- `description` - What this agent does

**Optional:**
- `name` - Agent identifier (defaults to filename)
- `mode` - Agent behaviour mode
- `model` - LLM provider/model specification
- `permission` - Tool access permissions
- `tool_settings` - Per-tool configuration
- `temperature`, `top_p` - Sampling parameters

#### Mode

- `all` (default) - Both primary and subagent capabilities
- `primary` - Top-level agent, can delegate to subagents
- `subagent` - Can only be invoked by other agents via `task` tool

#### Model

Specify which LLM to use.

Format: `provider/model` or `synthetic/hf:model-id`.

Examples:
- `openai/gpt-5.3-codex`
- `synthetic/hf:moonshotai/Kimi-K2.5`
- `fireworks/accounts/fireworks/routers/kimi-k2p5-turbo`

**Tip:** Use the `reloaded-code-models-dev` crate for [models.dev] support.
         You can find examples using it in main repo.

#### Permissions

Map tool names to `allow` or `deny`.
Unlisted tools are denied except for `task`.

Omitting `task` allows delegation to non-primary agents up to the depth limit.

```yaml
permission:
  read: allow
  write: deny
  bash: allow
  task: allow  # All non-primary agents
```

Several tools support **pattern-based rules** instead of a single action.
Evaluation uses **last-match-wins**: the final matching rule takes effect.

| Tool(s)                       | Pattern matches against          | Supports patterns    |
| ----------------------------- | -------------------------------- | -------------------- |
| read, write, edit, glob, grep | File path (relative or absolute) | yes                  |
| bash                          | Command string                   | yes                  |
| task                          | Target agent name                | yes                  |
| webfetch                      | -                                | no (allow/deny only) |

**File tools** check the resolved path. A plain `allow` limits the tool to
the workspace you pass to `AgentBuildContext`.

The runtime checks whether the tool is allowed for `"*"` before adding it
to an agent. A rule for `src/**` alone won't make `read` available.
Put the general rule first, then list exceptions:

```yaml
permission:
  read:
    "**": allow
    "secrets/**": deny
  task: deny
```

This restricts `read` only. If you also grant `grep` or `glob`, give each
its own restrictions.

**Bash** checks the command text. These patterns don't isolate the shell.
Use a sandbox for untrusted input.

```yaml
permission:
  bash:
    "*": allow
    "rm *": deny
    "curl *": deny
  task: deny
```

**Task delegation** - patterns match against the target agent name:

```yaml
permission:
  task:
    "*": deny
    "reader-*": allow
```

**Note:** `task` is special - when omitted entirely (not just set to a pattern),
it allows delegation to all callable subagents for [OpenCode] compatibility.
To disable delegation, explicitly set `task: deny`.

#### Tool settings

Configure per-tool behaviour via `tool_settings`:

```yaml
tool_settings:
  read:
    line_numbers: true          # default: true
    limit: 2000                 # default: 2000
    max_line_length: 2000       # default: 2000
  grep:
    line_numbers: true          # default: true
    limit: 100                  # default: 100
    max_line_length: 2000       # default: 2000
  glob:
    limit: 1000                 # default: 1000
  bash:
    timeout_ms: 120000          # default: 120000 (2 minutes)
    max_timeout_ms: 600000      # default: 600000 (10 minutes)
  webfetch:
    timeout_ms: 30000           # default: 30000 (30 seconds)
    max_timeout_ms: 600000      # default: 600000 (10 minutes)
    max_response_size: 5242880  # default: 5242880 (5 MiB in bytes)
```

**Setting reference:**

| Tool     | Setting             | Type  | Default   | Min  | Description                                             |
| -------- | ------------------- | ----- | --------- | ---- | ------------------------------------------------------- |
| read     | `line_numbers`      | bool  | `true`    | -    | Show line numbers in output                             |
| read     | `limit`             | usize | `2000`    | 1    | Max lines per file read                                 |
| read     | `max_line_length`   | usize | `2000`    | 4    | Max characters per line (truncates longer lines)        |
| grep     | `line_numbers`      | bool  | `true`    | -    | Show line numbers in output                             |
| grep     | `limit`             | usize | `100`     | 1    | Max matches returned                                    |
| grep     | `max_line_length`   | usize | `2000`    | 4    | Max characters per match line                           |
| glob     | `limit`             | usize | `1000`    | 1    | Max files returned                                      |
| bash     | `timeout_ms`        | u32   | `120000`  | 1000 | Default command timeout in milliseconds                 |
| bash     | `max_timeout_ms`    | u32   | `600000`  | *    | Maximum timeout LLM can request (must be >= timeout_ms) |
| webfetch | `timeout_ms`        | u32   | `30000`   | 1000 | Fetch timeout in milliseconds                           |
| webfetch | `max_timeout_ms`    | u32   | `600000`  | *    | Maximum timeout LLM can request (must be >= timeout_ms) |
| webfetch | `max_response_size` | usize | `5242880` | 1    | Max response body size in bytes                         |

**Output format:**

With line numbers (default `true`):
```text
   1: fn main() {
   2:     println!("Hello");
   3: }
```

Without line numbers (`false`):
```text
fn main() {
    println!("Hello");
}
```

**Line numbers:**

- Keep `line_numbers: true` for code review, edits and line references.
- Use `line_numbers: false` to save tokens when a read-only agent can
  summarize or answer questions without citing lines.

**File and search limits:**

- `read.limit` sets the default and maximum number of lines per read.
- `grep.limit` sets the default and maximum number of matching lines per search.
- `read.max_line_length` and `grep.max_line_length` cap characters per line.
  Truncated lines end in `...`.
- `glob.limit` caps returned paths.
  When more paths match, the result includes `truncated: true`.

**Command and network limits:**

- `bash.timeout_ms` sets the default time before a command is killed.
- `webfetch.timeout_ms` sets the default wait for a response.
- Both tools use milliseconds when the agent requests a different timeout.
  Each tool's `max_timeout_ms` caps requests and must be at least `timeout_ms`.
- `webfetch.max_response_size` rejects responses over the byte limit.
  The default is 5242880 bytes (5 MiB).

## Building agents

Pass agents, defaults and tools to `reloaded-code-runtime` with
[`AgentRuntime`].

```rust,no_run
use reloaded_code_agents::{
    AgentCatalog, AgentDefaults, AgentLoader, AgentRuntimeBuilder,
};

let loader = AgentLoader::new();
let mut catalog = AgentCatalog::new();
loader.add_directory(&mut catalog, "/home/user/.opencode")?;

let builder = AgentRuntimeBuilder::new()
    .catalog(catalog)
    // .max_task_depth(5)  // optional; defaults to 3 Task hops
    // .tools(my_custom_tools)  // optional; defaults to the standard tool catalog
    .defaults(AgentDefaults::with_model("openai/gpt-5.4"));

// Pass `runtime` to AgentBuildContext::new to build agents by name.
let runtime = builder.build()?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Custom tools

Implement [`ToolContext`] and [`ToolFactory`] from `reloaded-code-core`.

Register the factory on the runtime builder to use the same permissions
and prompt builder as the built-in tools.

Add `web_search: allow` under `permission` in your agent file.
Both `tool.name()` and `tool.definition().name` must be `web_search`.

Pass your `Arc<dyn CustomTool>` as `tool`.
Replace `builder.build()?` above with `register(builder, tool)?`.

This keeps the agents and default model but replaces the standard tools with
`web_search`.

```rust,no_run
use reloaded_code_agents::{AgentRuntime, AgentRuntimeBuilder};
use reloaded_code_core::{
    CustomTool, ToolBuildContext, ToolCatalogEntry, ToolCatalogKind, ToolContext,
    ToolFactory, ToolResult,
};
use reloaded_code_core::{context::ToolPrompt, permissions::ExpandError};
use std::sync::Arc;

struct WebSearchFactory(Arc<dyn CustomTool>);

impl ToolContext for WebSearchFactory {
    fn name(&self) -> &'static str { "web_search" }
    fn context(&self) -> ToolPrompt {
        ToolPrompt::Static("Use web_search to find information online.")
    }
}

impl ToolFactory for WebSearchFactory {
    fn create(&self, _ctx: &ToolBuildContext) -> ToolResult<Arc<dyn CustomTool>> {
        Ok(Arc::clone(&self.0))
    }
}

fn register(
    builder: AgentRuntimeBuilder,
    tool: Arc<dyn CustomTool>,
) -> Result<AgentRuntime, ExpandError> {
    let tools = vec![
        ToolCatalogEntry::new("web_search", ToolCatalogKind::Custom),
    ];

    builder
        .custom_tool(WebSearchFactory(tool))
        .tools(tools)
        .build()
}
```

`create()` returns an `Arc<dyn CustomTool>` that the runtime can call directly.

If an agent has permission for a custom tool with no matching factory,
`AgentBuildContext::build` returns `AgentBuildError::UnknownCustomTool`.

## Differences from OpenCode

Check these settings before reusing an OpenCode agent file.

### Default-deny permissions

OpenCode allows tools by default.
For predictable automation, this library **denies tools by default** except
for `task`.

For default-allow behaviour, [open a PR].

### File path matching

File tools accept absolute and relative paths inside the workspace.
OpenCode's `external_directory` setting does not grant access outside it.

To work on another project, give the agent that project's workspace.

### Interactive settings

The runtime cannot prompt for approval.
It rejects settings that require interaction and ignores display settings:

- `permission.task: ask` - Rejected with a schema validation error
  (`allow`/`deny` only), because `ask` is an interactive approval mode in
  [OpenCode].
- `hidden` - Accepted for compatibility, but ignored at runtime.

For the internal architecture, see [ARCHITECTURE.md].

[`mode`]: https://opencode.ai/docs/agents#mode
[`model`]: https://opencode.ai/docs/agents#model
[`permissions`]: https://opencode.ai/docs/agents#permissions
[models.dev]: https://models.dev
[OpenCode agent schema]: https://opencode.ai/docs/agents/
[open a PR]: https://github.com/Reloaded-Project/ReloadedCode/pulls
[OpenCode]: https://opencode.ai/
[Documentation]: https://reloaded-project.github.io/ReloadedCode/agents
[API Reference]: https://docs.rs/reloaded-code-agents
[`ToolFactory`]: https://docs.rs/reloaded_code_core/latest/reloaded_code_core/trait.ToolFactory.html
[`ToolContext`]: https://docs.rs/reloaded_code_core/latest/reloaded_code_core/trait.ToolContext.html
[crates-io]: https://crates.io/crates/reloaded-code-agents
[docs-rs]: https://docs.rs/reloaded-code-agents
[not identical]: #differences-from-opencode
[ARCHITECTURE.md]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-agents/ARCHITECTURE.md
[Crates.io]: https://img.shields.io/crates/v/reloaded-code-agents.svg
[Docs.rs]: https://docs.rs/reloaded-code-agents/badge.svg
