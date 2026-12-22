# Comparison with OpenCode

Compare [OpenCode] v1 with the tools you can embed in a Rust application.

## At a glance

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
    <tr><td><strong>What it is</strong></td><td>A coding agent application</td><td>A coding agent library</td></tr>
    <tr><td><strong>Language</strong></td><td>TypeScript</td><td>Rust</td></tr>
    <tr><td><strong>Runtime</strong></td><td><a href="https://bun.sh">Bun</a></td><td>Native binary / library</td></tr>
    <tr><td><strong>Memory</strong></td><td><abbr title="OpenCode v1.14.21&#10;serve: 305 MiB RSS&#10;TUI: 525 MiB RSS&#10;&#10;v1.4.2&#10;serve: 392 MiB RSS&#10;TUI: 679 MiB RSS">~305 MiB RSS (Resident Set Size)</abbr></td><td>Depends on enabled features and workload</td></tr>
    <tr><td><strong>Interface</strong></td><td>TUI (Terminal User Interface), Desktop, IDE</td><td>Library (no UI - headless)</td></tr>
    <tr><td><strong>Target user</strong></td><td>Developer at a terminal</td><td>Developer building a server/bot/tool</td></tr>
    <tr><td><strong>Agent format</strong></td><td>Markdown + YAML frontmatter</td><td>Similar format</td></tr>
    <tr><td><strong>Permissions</strong></td><td><abbr title="Tools are allowed unless explicitly denied.&#10;An interactive &quot;ask&quot; mode prompts the user for approval in the TUI.">Default-allow + interactive ask</abbr></td><td>Denied by default except for <code>task</code>. No interactive approval.</td></tr>
    <tr><td><strong>Tool set</strong></td><td>14 tools</td><td>8 tools (core set)</td></tr>
    <tr><td><strong>LLM framework</strong></td><td>AI SDK (TypeScript)</td><td>Native runtime / bring your own</td></tr>
    <tr><td><strong>Providers</strong></td><td>75+ via <a href="https://models.dev">models.dev</a></td><td>Chat Completions, Responses and Anthropic Messages</td></tr>
    <tr><td><strong>Sandboxing</strong></td><td>-</td><td>Linux <a href="https://github.com/containers/bubblewrap">bubblewrap</a> (2 profiles)</td></tr>
    <tr><td><strong>Embeddable</strong></td><td><abbr title="OpenCode runs as a separate server process; you embed it by calling its HTTP API from your client. The team is developing additional embedding options at time of writing.">Client/server HTTP API</abbr></td><td>Rust crate (library)</td></tr>
    <tr><td><strong>Async</strong></td><td>Yes (<a href="https://bun.sh">Bun</a>)</td><td>Yes (<a href="https://tokio.rs">tokio</a>) and blocking mode</td></tr>
    <tr><td><strong>System prompt</strong></td><td>~2000+ tokens</td><td>~1,650 tokens for guidance and definitions with all eight tools</td></tr>
  </tbody>
</table>
</div>

## Where they overlap

- **Agent markdown** - Add explicit permissions to [OpenCode] agent files.
  See [Agents] for YAML fields and [Migrating from OpenCode] for differences.

- **Core tools** - Both provide `read`, `write`, `edit`, `glob`, `grep`,
  `bash`, and `webfetch` (see [Tools]).

- **[models.dev]** - Both use this catalog to look up providers and models.

- **Multi-agent delegation** - Both limit the depth of nested `task` calls
  when agents delegate work to other agents.

## Where they differ

### Permissions

[OpenCode] uses **default-allow**: tools run unless you deny them.
In `ask` mode, the terminal UI asks for approval before a tool runs.

reloaded-code denies ordinary tools until you grant access in the agent file.
Delegation allows non-primary agents by default.
Set `task: deny` to turn it off.

The agent runs unattended, without interactive approval.

See [Migrating from OpenCode] for a side-by-side YAML example,
a [portable default-deny configuration],
and a migration checklist.

### Interface

[OpenCode] offers a terminal UI, desktop app, VS Code extension and HTTP API.
With reloaded-code, you build your own UI or API.

### Framework

[OpenCode] uses the [Vercel AI SDK] (TypeScript).
With reloaded-code, use the native runtime or adapt the core to your
own LLM framework.

See [Custom Framework Integration] for details.

### Sandboxing

Isolate the whole [OpenCode] process in a container or virtual machine.
With reloaded-code, you sandbox each tool within your application.

Two layers are available:

- **Path resolvers** - restrict which paths the file tools
  (`read`, `write`, `edit`, `glob`, `grep`) can access.
  See [Path resolvers] for the resolver types
  and configuration.

- **Shell sandboxing** - On Linux, [bubblewrap] can restrict `bash` access
  to files, networks, and processes.
  Use [Public Bot] for untrusted input and [Trusted Maintenance] for trusted
  automation.

Because sandboxing is per-tool, each agent or client can use a different
configuration. See [Sandboxing] for the full guide.

### Features unique to OpenCode

- TUI / desktop app / IDE extensions (notifications, themes, keybindings)
- Interactive permission prompts (`ask` mode)
- LSP (Language Server Protocol) integration
- Session sharing (share live agent sessions with other users)

### Features unique to reloaded-code

- In-process sandboxing: path resolvers + shell sandboxing ([bubblewrap])
- Use the core tools with your own LLM framework
- Embeddable inside any process
- Compile only the model APIs you need and leave out `webfetch` if unused

---

Ready to get started? See [Getting Started] or
[Migrating from OpenCode].

[OpenCode]: https://opencode.ai/
[models.dev]: https://models.dev
[bubblewrap]: https://github.com/containers/bubblewrap
[Bun]: https://bun.sh
[tokio]: https://tokio.rs
[Migrating from OpenCode]: migration.md
[Agents]: agents.md
[Tools]: tools.md
[portable default-deny configuration]: migration.md#portable-default-deny
[Vercel AI SDK]: https://sdk.vercel.ai
[Custom Framework Integration]: guides/custom-framework.md
[Path resolvers]: tools.md#path-resolvers
[Public Bot]: sandboxing.md#public-bot
[Trusted Maintenance]: sandboxing.md#trusted-maintenance
[Sandboxing]: sandboxing.md
[Getting Started]: getting-started.md
