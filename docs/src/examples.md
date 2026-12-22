# Examples

Each crate's `examples/` directory contains runnable examples.

## Native runtime

Set `SYNTHETIC_API_KEY` for the live examples or edit their provider constants.

Hook examples use a scripted model. They do not need a key.

| Example                          | Description                                                                                                           | Run                                                                                               |
| -------------------------------- | --------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| [runtime-basic]                  | Read-only agent with an inline catalog and streamed output.                                                           | `cargo run --example runtime-basic -p reloaded-code-runtime`                                      |
| [runtime-agents]                 | Load markdown agents through `AgentLoader`, build a named agent via `AgentBuildContext` using the models.dev catalog. | `cargo run --example runtime-agents -p reloaded-code-runtime --features models-dev`               |
| [runtime-custom-tool]            | Register a portable custom tool, build a markdown agent with models.dev, and run it.                                  | `cargo run --example runtime-custom-tool -p reloaded-code-runtime --features models-dev`          |
| [runtime-custom-tool-standalone] | Portable custom tool with an inline agent and model catalog.                                                          | `cargo run --example runtime-custom-tool-standalone -p reloaded-code-runtime`                     |
| [runtime-task]                   | Orchestrator delegates a read-only task to a reader sub-agent, with streamed transcript and tool-call logging.        | `cargo run --example runtime-task -p reloaded-code-runtime --features models-dev`                 |
| [runtime-sandboxed]              | Agent with `AllowedPathResolver` - file operations restricted to specific directories.                                | `cargo run --example runtime-sandboxed -p reloaded-code-runtime`                                  |
| [runtime-sandboxed-bash]         | Sandboxed shell execution with a bubblewrap `public_bot` profile (Linux only).                                        | `cargo run --example runtime-sandboxed-bash --features linux-bubblewrap -p reloaded-code-runtime` |
| [runtime-run-hook]               | Log a non-streaming run with a `RunHook`.                                                                             | `cargo run --example runtime-run-hook -p reloaded-code-runtime --features mock`                   |
| [runtime-run-chain]              | Two `RunHook`s showing nesting order around an agent run.                                                             | `cargo run --example runtime-run-chain -p reloaded-code-runtime --features mock`                  |

[runtime-basic]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/runtime-basic.rs
[runtime-agents]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/runtime-agents.rs
[runtime-custom-tool]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/runtime-custom-tool.rs
[runtime-custom-tool-standalone]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/runtime-custom-tool-standalone.rs
[runtime-task]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/runtime-task.rs
[runtime-sandboxed]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/runtime-sandboxed.rs
[runtime-sandboxed-bash]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/runtime-sandboxed-bash.rs
[runtime-run-hook]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/hooks/run/runtime-run-hook.rs
[runtime-run-chain]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-runtime/examples/hooks/run/runtime-run-chain.rs

## Core Library

| Example                          | Description                                                                       | Run                                                                        |
| -------------------------------- | --------------------------------------------------------------------------------- | -------------------------------------------------------------------------- |
| [system_prompt_preview]          | Full system prompt with all tools enabled, prints static token cost breakdown.    | `cargo run --example system_prompt_preview -p reloaded-code-core`          |
| [system_prompt_preview_readonly] | Smaller read-only system prompt - minimal tool set, lower token cost.             | `cargo run --example system_prompt_preview_readonly -p reloaded-code-core` |
| [system_prompt_preview_compare]  | Compares full vs read-only prompt footprints, prints character and token savings. | `cargo run --example system_prompt_preview_compare -p reloaded-code-core`  |

[system_prompt_preview]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-core/examples/system_prompt_preview.rs
[system_prompt_preview_readonly]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-core/examples/system_prompt_preview_readonly.rs
[system_prompt_preview_compare]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-core/examples/system_prompt_preview_compare.rs

## Provider Config

| Example         | Description                                                                          | Run                                                                  |
| --------------- | ------------------------------------------------------------------------------------ | -------------------------------------------------------------------- |
| [config-loader] | Load custom provider YAML files and programmatic entries via `ProviderConfigLoader`. | `cargo run --example config-loader -p reloaded-code-provider-config` |

[config-loader]: https://github.com/Reloaded-Project/ReloadedCode/blob/main/src/reloaded-code-provider-config/examples/config-loader.rs
