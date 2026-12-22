# Hooks

Hooks let your code see or change what an agent does.

## Run hooks

- `RunHook` trait
  - Read the final `RunConfig` after config hooks have run.
  - Intercept the run, then call `original` to continue.
  - Skip `original.call()` to block or replace the run entirely.
  - Observe start and end: code before `original` is "start", code
    after is "end" (logging, metrics).

- `RunEventHook` trait
  - Fires only on `run_stream()`: observe, rewrite, or suppress each
    streamed event before the consumer sees it.
  - Skipping an event doesn't cancel a tool call.
    To block the tool, use a `ToolHook` and skip `original`.

### Example programs

- runtime-run-hook
  - Single `RunHook` that logs a run.
  - Only `run()` calls `RunHook`.
  - `cargo run --example runtime-run-hook -p reloaded-code-runtime
    --features mock`

- runtime-run-config-hook
  - Adds instructions to the user message in both `run()` and `run_stream()`.
  - `cargo run --example runtime-run-config-hook -p reloaded-code-runtime
    --features mock`

- runtime-run-chain
  - Two `RunHook`s showing nesting order.
  - Register A before B to run A-before, B-before, the executor, B-after,
    then A-after.
  - `cargo run --example runtime-run-chain -p reloaded-code-runtime
    --features mock`

- runtime-run-event-hook
  - One hook changes streamed text to uppercase and the other hides
    `RunEvent::OutputReady`. The transcript still has the original text.
  - `cargo run --example runtime-run-event-hook -p reloaded-code-runtime
    --features mock`

## Tool hooks

- `ToolHook` trait
  - Full control over tool arguments and results.
  - Inspect or rewrite arguments, call `original` to run the real tool,
    then wrap the result.
  - Skip `original.call()` to block the call and return your own response.

### Example programs

- runtime-tool-hook
  - Single `ToolHook` that lets a real `read` of a secrets fixture run,
    then scrubs the `API_KEY=` and `TOKEN=` values from the result
    before the model sees it.
  - `cargo run --example runtime-tool-hook -p reloaded-code-runtime
    --features mock`

- runtime-tool-block
  - Stateful `ToolHook` that records each file the run reads, then skips
    `original` on a `write` to a never-read file; the real `write` never
    executes and the hook-supplied response completes the run.
  - `cargo run --example runtime-tool-block -p reloaded-code-runtime
    --features mock`

- runtime-tool-chain
  - Two `ToolHook`s around one real `bash` call: an audit hook logs the
    original arguments and run context, and a hardening hook injects a
    `timeout_ms` into the arguments before the real tool runs; the
    second is registered via `shared_tool_hook`.
  - `cargo run --example runtime-tool-chain -p reloaded-code-runtime
    --features mock`

## Shared code

`shared.rs` supplies a mock catalog, credentials, agents and models.
Each example includes it with `#[path = "../shared.rs"] mod shared;`.

Run the example binaries rather than `shared.rs` itself.

Run examples use `agent_config`.
Tool examples use `agent_config_with_tools` to grant access to the standard
tools their hooks intercept.
