# Hooks

Hooks let your code see, change, or stop things the agent does.

Tool hooks work like game mods.
Each hook gets an `original` function.
`original` calls the next hook or the real tool.

This lets you run code before and after the tool call in the same method.

## Examples

### Observe and wrap a tool call

A hook can modify the request before the tool sees it, or rewrite the
result after the real tool runs.

In the full example, the hook removes `API_KEY=` and `TOKEN=` values from
the `read` result before the model sees them.

Permission rules can allow or deny the call; they cannot rewrite what the tool
returns.

`$HOME` in string arguments expands to the user's home directory:

```rust
use std::env;
use serde_json::Value;
use reloaded_code_core::{
    HookSet, ToolCallContext, ToolHook, ToolHookFuture, ToolOriginal,
    ToolOutput, ToolRequest,
};

struct HomeExpander;

impl ToolHook for HomeExpander {
    fn hook<'a>(
        &'a self,
        ctx: &'a ToolCallContext<'a>,
        mut req: ToolRequest,
        original: ToolOriginal<'a>,
    ) -> ToolHookFuture<'a> {
        Box::pin(async move {
            // Expand $HOME → real home directory in all string args
            if let Some(home) = env::var("HOME").ok() {
                if let Some(map) = req.args.as_object_mut() {
                    for val in map.values_mut() {
                        if let Value::String(s) = val {
                            *s = s.replace("$HOME", &home);
                        }
                    }
                }
            }

            original.call(ctx, req).await
        })
    }
}

let hooks = HookSet::builder()
    .tool_hook(HomeExpander)
    .build();
```

Full example: [runtime-tool-hook]
(`cargo run --example runtime-tool-hook -p reloaded-code-runtime
--features mock`).

### Block a tool call

To block or replace a tool call, do not call `original`.

In the full example, the hook records every file the agent reads during a run.
It blocks `write` before the tool runs if the agent hasn't read that file.
Permission rules can't account for earlier calls.

This example checks the `file_path` argument before `read`, `write` or `edit`.
It only sees the path as written. Use [file permissions]
to restrict which files the tool can actually open.

```rust
use reloaded_code_core::{
    HookSet, ToolCallContext, ToolHook, ToolHookFuture, ToolOriginal,
    ToolOutput, ToolRequest,
};

struct EnvFileGuard;

impl ToolHook for EnvFileGuard {
    fn hook<'a>(
        &'a self,
        ctx: &'a ToolCallContext<'a>,
        req: ToolRequest,
        original: ToolOriginal<'a>,
    ) -> ToolHookFuture<'a> {
        Box::pin(async move {
            // Block requests that name an .env file.
            if matches!(ctx.tool_name, "read" | "write" | "edit")
                && let Some(path) = req.args.get("file_path").and_then(|v| v.as_str())
                && path.rsplit(['/', '\\']).next().is_some_and(|name| name.starts_with(".env"))
            {
                return Ok(ToolOutput::new("Blocked: .env files can contain secrets"));
            }

            // All other calls pass through
            original.call(ctx, req).await
        })
    }
}

let hooks = HookSet::builder()
    .tool_hook(EnvFileGuard)
    .build();
```

Full example: [runtime-tool-block]
(`cargo run --example runtime-tool-block -p reloaded-code-runtime
--features mock`).

If a tool or tool hook returns an error, the runtime sends it to the model
as the tool result. The model can try again or answer without that tool.

### Stack hooks

Hooks run in registration order. Each hook wraps the next one, so code after
`original.call(...)` runs in reverse order.

In the full example, an audit hook logs the original `bash` arguments.
A second hook sets `timeout_ms` before the tool runs.

`tool_hook` takes ownership of the hook. `shared_tool_hook` registers an
existing `Arc<dyn ToolHook>` when the same instance must be used in several
hook sets:

```rust
use std::sync::Arc;
use reloaded_code_core::{
    HookSet, ToolCallContext, ToolHook, ToolHookFuture, ToolOriginal, ToolRequest,
};

struct AuditHook(&'static str);

impl ToolHook for AuditHook {
    fn hook<'a>(
        &'a self,
        ctx: &'a ToolCallContext<'a>,
        req: ToolRequest,
        original: ToolOriginal<'a>,
    ) -> ToolHookFuture<'a> {
        Box::pin(async move {
            println!("{}: before {}", self.0, ctx.tool_name);
            let output = original.call(ctx, req).await?;
            println!("{}: after {}", self.0, ctx.tool_name);
            Ok(output)
        })
    }
}

let shared: Arc<dyn ToolHook> = Arc::new(AuditHook("inner"));
let hooks = HookSet::builder()
    .tool_hook(AuditHook("outer"))
    .shared_tool_hook(shared)
    .build();
```

Full example: [runtime-tool-chain]
(`cargo run --example runtime-tool-chain -p reloaded-code-runtime
--features mock`).

### Amend run config

`RunConfigHook::configure` updates `RunConfig` in place before a run.
Use it to add instructions before the user's text or change `temperature`
and `top_p`.

The runtime puts `config.system_prompt` and the preamble in the user message.
The agent's system instructions stay in place.

```rust
use reloaded_code_core::{
    HookRunContext, HookSet, PreambleMessage, PreambleRole, RunConfig,
    RunConfigHook, RunConfigHookFuture,
};

struct PreambleInjector;

impl RunConfigHook for PreambleInjector {
    fn configure<'a>(
        &'a self,
        _ctx: &'a HookRunContext<'a>,
        config: &'a mut RunConfig,
    ) -> RunConfigHookFuture<'a> {
        Box::pin(async move {
            config.preamble_messages.push(PreambleMessage {
                role: PreambleRole::System,
                content: "You are a helpful assistant.".into(),
            });
            Ok(())
        })
    }
}

let hooks = HookSet::builder()
    .run_config_hook(PreambleInjector)
    .build();
```

A `RunConfigHook` runs before the request is made. Hooks run in
registration order; the chain stops at the first error, and the run does
not start.

Full example: [runtime-run-config-hook]
(`cargo run --example runtime-run-config-hook -p reloaded-code-runtime
--features mock`).

### Observe run start and end

`run()` calls `RunHook`s, but `run_stream()` does not.
This example logs the start and end of a run without changing the result.

The `config` argument is a read-only view of the final `RunConfig`.
Register a `RunConfigHook` to change it.

```rust
use reloaded_code_core::{
    EndReason, HookRunContext, HookSet, RunConfig, RunHook, RunHookFuture,
    RunOriginal,
};

struct RunObserver;

impl RunHook for RunObserver {
    fn hook<'a>(
        &'a self,
        ctx: &'a HookRunContext<'a>,
        _config: &'a RunConfig,
        original: RunOriginal<'a>,
    ) -> RunHookFuture<'a> {
        Box::pin(async move {
            println!("run starting for {}", ctx.agent_name);
            let result = original.call(ctx).await;
            let reason = match &result {
                Ok(output) => output.reason,
                Err(_) => EndReason::Failed,
            };
            println!("run ended for {} ({:?})", ctx.agent_name, reason);
            result
        })
    }
}

let hooks = HookSet::builder()
    .run_hook(RunObserver)
    .build();
```

This hook logs `EndReason::Failed` if `original` fails.
It passes the error back to the caller.

An outer hook that skips `original` never reaches this hook, so do not rely on
it for cleanup that must run on every path.

Full example: [runtime-run-hook]
(`cargo run --example runtime-run-hook -p reloaded-code-runtime
--features mock`).

### Intercept streamed events

Only `run_stream()` calls `RunEventHook`s.
Hooks receive each event in registration order until one suppresses it or
ends the stream with an error.

Per event, a hook returns one of three decisions:

- `Ok(Some(event))` publishes it, changed or unchanged.
- `Ok(None)` suppresses it. Later hooks and the consumer never see it.
- `Err(ToolError)` ends the stream with `Err(ToolError::Execution(message))`.

Hiding an event doesn't cancel the tool call.
To block a tool, use a tool hook and skip `original`.

This hook forwards the events a TUI renders. The consumer still sees
every event:

```rust
use reloaded_code_core::{HookSet, RunEventContext, RunEventHookResult};
use reloaded_code_runtime::{RunEvent, RunEventHook};

struct TuiSender { /* channel to the UI thread */ }

impl TuiSender {
    /// Stub: cheap, non-blocking send; the UI thread draws.
    fn send_to_tui(&self, _event: &RunEvent) {}
}

struct ForwardToTui {
    tui: TuiSender,
}

impl RunEventHook for ForwardToTui {
    fn hook(&self, _ctx: &RunEventContext<'_>, event: RunEvent) -> RunEventHookResult {
        // Forward only what the TUI renders
        match &event {
            RunEvent::TextDelta { .. } | RunEvent::RunComplete { .. } => {
                self.tui.send_to_tui(&event);
            }
            _ => {}
        }
        Ok(Some(event))
    }
}

let hooks = HookSet::builder()
    .run_event_hook(ForwardToTui { tui: TuiSender {} })
    .build();
```

Hooks run synchronously at token rate; keep per-event work cheap. Each
call sees one event. Text can split across several `TextDelta`s, so
buffer cross-event context inside the hook.

Full example: [runtime-run-event-hook] rewrites text deltas to
uppercase and suppresses the output-ready milestone
(`cargo run --example runtime-run-event-hook -p reloaded-code-runtime
--features mock`).

## How tool hooks stack

This diagram assumes you register two hooks. If you set no hooks, the
tool call goes straight to the real tool (fast path).

Tool hooks run in registration order. Each hook receives an `original`
function. That function calls the next hook or the real tool.

```mermaid
flowchart TD
    TC[Tool call] --> H1[Hook 1]
    H1 -->|"original.call(ctx, req)"| H2[Hook 2]
    H1 -->|"skip original"| Done[Result to agent]
    H2 -->|"original.call(ctx, req)"| Exec[Real tool]
    H2 -->|"skip original"| H1A
    Exec --> H2A[Hook 2 after]
    H2A --> H1A[Hook 1 after]
    H1A --> Done
```
This works like game mods.
Your hook gets a function.
That function is `original`.
It calls the next hook, not always the real tool.

## Getting started

Build a `HookSet` with your hooks, then pass it to the runtime:

```rust
use reloaded_code_agents::AgentRuntimeBuilder;
use reloaded_code_core::HookSet;

let hooks = HookSet::builder()
    .tool_hook(EnvFileGuard)
    .build();

let runtime = AgentRuntimeBuilder::new()
    .hooks(hooks)
    .build()?;

assert!(!runtime.hooks().is_empty());
```

Calling `.hooks(set)` replaces any existing `HookSet`. Omitting it
passes `HookSet::default()`.

## Design notes

- **Everything is a hook**: Observers follow the same order as other `RunHook`s.
  Observe the start before calling `original` and the end after it returns.

- **Natural unwind order.** Hook code after `original.call(...)` runs in
  reverse order. Later hooks run first after the operation.

- **Blocking by omission.** A hook blocks or replaces a call by not calling
  `original`.

- **Empty fast path.** `dispatch_tool` calls the real tool directly when you
  set no hooks.

[runtime-tool-hook]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/hooks/tool/runtime-tool-hook.rs
[runtime-tool-block]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/hooks/tool/runtime-tool-block.rs
[runtime-tool-chain]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/hooks/tool/runtime-tool-chain.rs
[runtime-run-config-hook]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/hooks/run/runtime-run-config-hook.rs
[runtime-run-hook]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/hooks/run/runtime-run-hook.rs
[runtime-run-event-hook]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/hooks/run/runtime-run-event-hook.rs
[file permissions]: tools.md#permission-rules
