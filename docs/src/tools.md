# Tools

ReloadedCode provides eight standard tools for coding agents.

[reloaded-code-runtime] uses [reloaded-code-core] for file, shell and web
access. It runs delegated tasks itself.

Jump to [Tool overview] for the tool list, or read on for how
configuration and permissions work.

## How it fits together

Tools are configured through [agent files] or in code.

The configuration is best illustrated with an agent file. The example below
covers three concepts - which tools are available, what they may access, and
how defaults are configured:

```yaml
---
name: code-searcher
mode: subagent
description: Searches codebases to find relevant files

# (1) Permissions: which tools the agent can use, and optionally which
#     file paths, commands, or agent names each tool may access.
#     Unlisted tools are blocked except for task.
permission:
  read: allow
  glob: allow
  grep: allow
  bash: deny       # explicit deny (same as omitting it)
  task: deny       # keep this agent from calling other agents

# (2) Tool settings: host-side defaults for tools that support them.
#     These are NOT per-call parameters - they set the limits the agent
#     operates within. The LLM never sees or overrides these.
tool_settings:
  read:
    line_numbers: false     # omit line numbers (we parse output programmatically)
    limit: 500              # return at most 500 lines per read
  grep:
    line_numbers: false
    limit: 50               # cap search results at 50 matches
---

You are a code search assistant. Use grep to find relevant files, then read
the matching files to extract and summarize the content.
```

| Concept            | Where configured      | What it controls                                                                                          |
| ------------------ | --------------------- | --------------------------------------------------------------------------------------------------------- |
| Availability       | `permission`          | Which tools the agent may call, and optionally which file paths, commands, or agent names they may access |
| Defaults & limits  | `tool_settings`       | Host-side constraints like line counts, timeouts                                                          |
| Per-call behaviour | (LLM-supplied params) | `offset`, `limit` within the host's bounds, etc.                                                          |

See [Agents] for the full agent file specification.

### Permission rules

The last matching rule wins.
Use patterns to limit access to files, commands or other agents:

| Tool(s)                       | Pattern matches against          | Supports patterns    |
| ----------------------------- | -------------------------------- | -------------------- |
| read, write, edit, glob, grep | File path (relative or absolute) | yes                  |
| bash                          | Command string                   | yes                  |
| task                          | Target agent name                | yes                  |
| webfetch                      | -                                | no (allow/deny only) |

File tools check the resolved path against the rules.
Absolute paths start with `/` or a drive letter like `C:/`.

Relative paths start at the **workspace root** you pass to `AgentBuildContext`.

| Pattern | Matches                                               |
| ------- | ----------------------------------------------------- |
| `**`    | Any file at any depth, relative to the workspace root |
| `*`     | Any number of bytes, including directory separators   |
| `?`     | One byte                                              |

```yaml
permission:
  read:
    "**": allow       # allow the workspace
    "private/**": deny # except for private files
  grep:
    "**": allow
    "private/**": deny # read rules don't apply to grep
  task:
    "*": deny         # deny all delegation by default
    "reader-*": allow # allow delegation to reader-* agents (last match wins)
```

!!! note "Rule order matters"

    Rules are evaluated in reverse order: the **last matching rule wins**.<br/>
    Write specific rules **last** in your config so they override the catch-all patterns.

    The runtime checks whether a file tool is allowed for `"*"` before adding it.
    Allowing only `src/**` won't make the tool available.

!!! warning "Keep file tools inside the workspace"

    If all rules for a file tool allow access and include `"/**"`, the runtime
    uses `AbsolutePathResolver`. The tool can then use any absolute path your
    process can access. Use `"**"` without the leading slash for workspace access.

## Tool overview

| Tool           | Core function            | What it does                                            |
| -------------- | ------------------------ | ------------------------------------------------------- |
| [**read**]     | `read_file`              | Read a file with offset/limit and optional line numbers |
| [**write**]    | `write_file`             | Create or overwrite a file at a resolved path           |
| [**edit**]     | `edit_file`              | Apply exact text replacements (find-and-replace)        |
| [**glob**]     | `glob_files`             | Match filesystem paths by glob pattern                  |
| [**grep**]     | `grep_search`            | Search file contents by regex with match metadata       |
| [**bash**]     | `execute_command`        | Execute shell commands with timeout and captured output |
| [**webfetch**] | `fetch_url`              | Fetch a URL and return content as text or markdown      |
| [**task**]     | `TaskInput`/`TaskOutput` | Delegate work to a named sub-agent                      |
| [**custom**]   | `ToolFactory`            | User-defined tool registered by the embedder            |

### Custom tools

This example replaces the standard tools with `web_search`.
The tool echoes the query so you can try it without a search service.

To try it with [Getting Started]:

1. Add `serde_json = "1"` to your dependencies.
2. Add `web_search: allow` under `permission` in `agents/coder.md`.
3. Replace the `let runtime = ...` statement in `main` with this snippet.
4. Change the prompt to `Use web_search to look up Rust.`

```rust
use reloaded_code_core::{
    CustomTool, CustomToolDefinition, CustomToolFuture, ToolBuildContext,
    ToolCatalogEntry, ToolCatalogKind, ToolContext, ToolFactory, ToolOutput,
    ToolResult, ToolRunContext,
};
use reloaded_code_core::context::ToolPrompt;
use serde_json::json;

struct WebSearchFactory;
struct WebSearchTool;

// Name + prompt guidance.
impl ToolContext for WebSearchFactory {
    fn name(&self) -> &'static str { "web_search" }
    fn context(&self) -> ToolPrompt {
        ToolPrompt::Static("Use web_search to find information online.")
    }
}

// Build portable tool instance.
impl ToolFactory for WebSearchFactory {
    fn create(&self, _ctx: &ToolBuildContext) -> ToolResult<Arc<dyn CustomTool>> {
        Ok(Arc::new(WebSearchTool))
    }
}

impl ToolContext for WebSearchTool {
    fn name(&self) -> &'static str { "web_search" }
    fn context(&self) -> ToolPrompt {
        ToolPrompt::Static("Use web_search to find information online.")
    }
}

impl CustomTool for WebSearchTool {
    fn definition(&self) -> CustomToolDefinition {
        CustomToolDefinition::new("web_search", "Find information online")
            .with_parameters(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query" }
                },
                "required": ["query"]
            }))
    }

    fn call<'a>(&'a self, _ctx: ToolRunContext<'a>, args: serde_json::Value) -> CustomToolFuture<'a> {
        Box::pin(async move {
            let query = args["query"].as_str().unwrap_or_default();
            Ok(ToolOutput::new(format!("searched for {query}")))
        })
    }
}

let runtime = AgentRuntimeBuilder::new()
    .catalog(catalog)
    .defaults(AgentDefaults::with_model(MODEL_ID))
    // Register factory.
    .custom_tool(WebSearchFactory)
    // Enable tool in catalog.
    .tools(vec![
        ToolCatalogEntry::new("web_search", ToolCatalogKind::Custom),
    ])
    .build()?;
```

Rules:

- Factory name must match catalog entry name.
- The tool and its definition must both use the name in the catalog.
- `ToolContext::context()` adds system-prompt guidance.
- Custom tool names work in agent `permission` maps.
- Missing factory: `AgentBuildError::UnknownCustomTool`.
- Factory creation failure: `AgentBuildError::CustomToolCreateFailed`.
- Definition/catalog mismatch: `AgentBuildError::CustomToolNameMismatch`.

See [reloaded-code-core API docs] for full API details.

### read

Reads a file, optionally with line numbers and a windowed range.

**Parameters:**

| Parameter   | Type    | Required | Description                                         |
| ----------- | ------- | -------- | --------------------------------------------------- |
| `file_path` | string  | yes      | File to read, relative to the workspace or absolute |
| `offset`    | integer | no       | Starting line number (1-indexed, default: 1)        |
| `limit`     | integer | no       | Max lines to return (default: from tool settings)   |

**Output:** File content with optional line numbers.
Lines beyond `max_line_length` end in `...`.

**Configurable via [tool settings]:** `line_numbers`, `limit`,
`max_line_length`

### write

Creates or overwrites a file. Creates parent directories if they don't exist.

**Parameters:**

| Parameter   | Type   | Required | Description        |
| ----------- | ------ | -------- | ------------------ |
| `file_path` | string | yes      | File path to write |
| `content`   | string | yes      | Content to write   |

**Output:** Confirmation message.

### edit

Applies exact text replacements to a file. The old text must match exactly
(including whitespace and indentation) or the edit fails.

**Parameters:**

| Parameter     | Type    | Required | Description                            |
| ------------- | ------- | -------- | -------------------------------------- |
| `file_path`   | string  | yes      | File path to edit                      |
| `old_string`  | string  | yes      | Exact text to find                     |
| `new_string`  | string  | yes      | Replacement text                       |
| `replace_all` | boolean | no       | Replace every match (default: `false`) |

**Output:** Confirmation with the number of replacements made.

**Behaviour:**

- If `old_string` matches once, the tool replaces it.
- If it matches more than once, the edit fails unless `replace_all` is `true`.
- If it doesn't match, the edit fails.

### glob

Matches filesystem paths by glob pattern. Uses the `.gitignore`-aware `ignore`
crate for fast traversal.

**Parameters:**

| Parameter | Type   | Required | Description                                    |
| --------- | ------ | -------- | ---------------------------------------------- |
| `pattern` | string | yes      | Glob pattern (e.g. `**/*.rs`, `src/**/*.toml`) |
| `path`    | string | yes      | Root directory for the search                  |

**Output:** List of matching file paths.

**Configurable via [tool settings]:** `limit`

### grep

Searches file contents by regex pattern. Returns matching lines with metadata.

**Parameters:**

| Parameter | Type    | Required | Description                                              |
| --------- | ------- | -------- | -------------------------------------------------------- |
| `pattern` | string  | yes      | Regex pattern to search for                              |
| `path`    | string  | yes      | File or directory to search in                           |
| `include` | string  | no       | File pattern filter (e.g. `*.rs`)                        |
| `limit`   | integer | no       | Positive match count, capped by the agent's `grep.limit` |

**Output:** Matching lines with file paths and optional line numbers.

**Configurable via [tool settings]:** `line_numbers`, `limit`,
`max_line_length`

### bash

Executes a shell command with timeout and captured output.

**Parameters:**

| Parameter    | Type   | Required | Description                                     |
| ------------ | ------ | -------- | ----------------------------------------------- |
| `command`    | string | yes      | Shell command to execute                        |
| `timeout_ms` | number | no       | Timeout in milliseconds (default from settings) |
| `workdir`    | string | no       | Working directory for the command               |

**Output:** Combined stdout and stderr. Non-zero exit codes are included in
the output.

**Configurable via [tool settings]:** `timeout_ms`, `max_timeout_ms`

**Sandboxing:** On Linux, enable `linux-bubblewrap` and set a [bubblewrap]
profile on the build context. See [Sandboxing] for details.

### webfetch

Requires the `webfetch` feature, enabled by default in `reloaded-code-runtime`.
Without it, the agent omits this tool even when permissions allow it.

Fetches a URL and returns the content. HTML pages are automatically converted
to markdown.

**Parameters:**

| Parameter    | Type   | Required | Description             |
| ------------ | ------ | -------- | ----------------------- |
| `url`        | string | yes      | URL to fetch            |
| `timeout_ms` | number | no       | Timeout in milliseconds |

**Output:** Page content as text or markdown.

**Configurable via [tool settings]:** `timeout_ms`,
`max_timeout_ms`, `max_response_size`

### task

`task` sends a prompt to another agent and returns its answer.
That agent uses its own tool permissions.

If you omit `permission.task`, the caller can ask any `subagent` or `all`
agent, including itself if eligible. Set `task: deny` to disable delegation.

**Parameters:**

| Parameter       | Type   | Required | Description                                                  |
| --------------- | ------ | -------- | ------------------------------------------------------------ |
| `subagent_type` | string | yes      | Exact name of the target subagent                            |
| `prompt`        | string | yes      | Full instructions for the delegated agent                    |
| `description`   | string | yes      | Short task label (3-5 words)                                 |
| `command`       | string | no       | Optional context string identifying what triggered this task |

**Output:** The delegated agent's response as a text summary.

See [Agents] for agent modes and delegation permissions.

## Tool Settings

Some tools expose configurable settings. These are **host-side** constraints,
not parameters the LLM passes per call.

### read

| Setting           | Type    | Default | Min | Description                 |
| ----------------- | ------- | ------- | --- | --------------------------- |
| `line_numbers`    | `bool`  | `true`  | -   | Show line numbers in output |
| `limit`           | `usize` | `2000`  | `1` | Max lines returned per read |
| `max_line_length` | `usize` | `2000`  | `4` | Max characters per line     |

### grep

| Setting           | Type    | Default | Min | Description                   |
| ----------------- | ------- | ------- | --- | ----------------------------- |
| `line_numbers`    | `bool`  | `true`  | -   | Show line numbers in output   |
| `limit`           | `usize` | `100`   | `1` | Max matches returned          |
| `max_line_length` | `usize` | `2000`  | `4` | Max characters per match line |

### glob

| Setting | Type    | Default | Min | Description             |
| ------- | ------- | ------- | --- | ----------------------- |
| `limit` | `usize` | `1000`  | `1` | Max file paths returned |

### bash

| Setting          | Type  | Default  | Min    | Description                     |
| ---------------- | ----- | -------- | ------ | ------------------------------- |
| `timeout_ms`     | `u32` | `120000` | `1000` | Default command timeout (ms)    |
| `max_timeout_ms` | `u32` | `600000` | `1`    | Max timeout the LLM can request |

### webfetch

| Setting             | Type    | Default   | Min    | Description                     |
| ------------------- | ------- | --------- | ------ | ------------------------------- |
| `timeout_ms`        | `u32`   | `30000`   | `1000` | Default fetch timeout (ms)      |
| `max_timeout_ms`    | `u32`   | `600000`  | `1`    | Max timeout the LLM can request |
| `max_response_size` | `usize` | `5242880` | `1`    | Max response body size (bytes)  |

### Setting in agent files

Override defaults in the agent file front matter under `tool_settings`:

```yaml
---
name: my-agent
description: Reads and searches files.
permission:
  read: allow
  grep: allow
  task: deny
tool_settings:
  read:
    line_numbers: false
    limit: 500
  grep:
    limit: 50
---
Search for matching files and summarize the relevant lines.
```

!!! warning "Validation rules"

    - `max_timeout_ms` must be greater than or equal to `timeout_ms` (for both
      bash and webfetch).
    - `max_line_length` must be at least 4 to accommodate the `...`
      truncation suffix plus at least one visible character.

### Override in code

There are two levels of API depending on how you use the library.

**Agent-level settings** (reloaded-code-agents):

Use [`AgentToolSettings`]
when building an agent from an [`AgentConfig`]:

```rust
use reloaded_code_agents::{AgentToolSettings, ReadToolSettings};

let settings = AgentToolSettings {
    read: ReadToolSettings {
        line_numbers: false,
        limit: 500,
        max_line_length: 2000,
    },
    ..AgentToolSettings::default()
};
```

**Calling core tools directly:**

```rust
use reloaded_code_core::ReadSettings;

let settings = ReadSettings::new()
    .with_default_limit(500)?
    .with_max_line_length(1000)?
    .with_line_numbers(false);
// Pass &settings to read_file with the path resolver and request.
```

Use `grep_for_display` with the same `GrepFormattingSettings` as
`GrepOutput::format`
to limit how much text the search keeps for each matching line.
Use `grep_search` if you need whole matches.

See the [API reference] for the full builder API on each settings type.

## Path resolvers

File tools (`read`, `write`, `edit`, `glob`, `grep`) are generic over a
`PathResolver`.
This controls which paths the tools can access:

| Resolver               | Behaviour                                                 |
| ---------------------- | --------------------------------------------------------- |
| `AbsolutePathResolver` | Any absolute path is allowed. No restrictions.            |
| `AllowedPathResolver`  | Only paths within configured directories. Sandboxed mode. |
| `AllowedGlobResolver`  | A workspace directory with glob-based allow/deny rules.   |

The runtime picks the resolver for each permitted file tool.
A plain `allow` uses `AllowedPathResolver` with the workspace root.
Use [permission rules] to exclude specific paths.

For a deeper dive into path security, see [Sandboxing].

[bubblewrap]: https://github.com/containers/bubblewrap
[reloaded-code-core]: https://docs.rs/reloaded-code-core
[reloaded-code-runtime]: https://docs.rs/reloaded-code-runtime
[tool settings]: #tool-settings
[Sandboxing]: sandboxing.md
[Tool overview]: #tool-overview
[**read**]: #read
[**write**]: #write
[**edit**]: #edit
[**glob**]: #glob
[**grep**]: #grep
[**bash**]: #bash
[**webfetch**]: #webfetch
[**task**]: #task
[**custom**]: #custom-tools
[reloaded-code-core API docs]: https://docs.rs/reloaded-code-core/latest
[agent files]: agents.md#agent-file-format
[Agents]: agents.md#mode
[Getting Started]: getting-started.md
[`AgentToolSettings`]: https://docs.rs/reloaded-code-agents/latest/reloaded_code_agents/struct.AgentToolSettings.html
[`AgentConfig`]: https://docs.rs/reloaded-code-agents/latest/reloaded_code_agents/struct.AgentConfig.html
[API reference]: https://docs.rs/reloaded-code-core
[permission rules]: #permission-rules
