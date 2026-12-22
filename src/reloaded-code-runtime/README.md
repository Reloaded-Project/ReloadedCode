# reloaded-code-runtime

Run coding agents from Rust with streaming model replies and
permission-checked tools.

## Choose an API

The default build includes OpenAI Chat Completions, OpenAI Responses,
Anthropic Messages, HTTPS and the `webfetch` tool.

For a smaller HTTPS client, enable only the API you use:

```toml
[dependencies.reloaded-code-runtime]
version = "0.3"
default-features = false
features = ["openai-completions", "tls"]
```

- `openai-responses` enables Responses.
- `openai` enables both OpenAI APIs.
- `anthropic` enables Messages.
- `models-dev` adds the `ModelsDevCatalog` loader and enables `tls`.
- `webfetch` adds the web tool and HTML conversion.
- `mock` enables scripted runs without a provider.

The model catalog chooses which API an agent uses.
For Responses, enable `openai-responses` and use `ProviderType::OpenAiResponses`
in the catalog or `api_type: openai-responses` in YAML.

Only `webfetch` has its own tool feature.
Use the tool catalog and agent permissions to control the other tools.

Remote models require HTTPS. For local HTTP, use `127.0.0.1` or `[::1]`.
You can omit `tls` when you only use local HTTP.

For a build without TLS dependencies, also omit `webfetch` and `models-dev`.
Use `tokio-local` with default features disabled if you depend directly on core.

## Run an example

From the workspace root, try a scripted model first:

```sh
cargo run -p reloaded-code-runtime --no-default-features --features mock --example runtime-run-event-hook
```

For a live read-only agent, set `SYNTHETIC_API_KEY` and run:

```sh
cargo run -p reloaded-code-runtime --example runtime-basic
```

To change providers, edit the constants above `main` in [runtime-basic].
Change the model, protocol, key name and base URL together.

Check the API URL before sending your key.
Check which tools an agent can use before running it.

## Embed an agent

- Load agent files with `reloaded_code_agents::AgentLoader`.
- Set the default model, tools and hooks with `AgentRuntimeBuilder`.
- Use `AgentBuildContext::new` with that runtime, a model catalog, credentials
  and workspace.
- Call `build` with an agent name and reuse the agent across runs.

`agent.run(prompt).await?` returns a `RunOutput` with `content`, `reason` and
`usage`.

`agent.run_stream(prompt).await?` yields `Result<RunEvent, ToolError>`.
Read the stream to the end to run tools and get the transcript.
Each run starts with fresh history.

To limit the data sent to the model, call
`with_byte_limits(tool_bytes, request_bytes)` before building the agent.

- `tool_bytes` limits the total bytes in tool results after hooks, per run.
- `request_bytes` limits the JSON body of each model request, in bytes.

Both limits default to unlimited. Pass `usize::MAX` for either limit you
don't need. These limits don't cap the memory a tool uses while it runs.

The runtime checks the result after the tool runs.
If a write succeeds, a size error won't undo it.

**Shell commands run on the host by default.**
On Linux, enable `linux-bubblewrap` and apply `with_temp_sandbox` or
`with_sandbox` to the context before building any agent.

Set `task: deny` to prevent delegation to other agents.

See the [getting started guide]
and [hook examples].

[runtime-basic]: examples/runtime-basic.rs
[getting started guide]: https://reloaded-project.github.io/ReloadedCode/getting-started/
[hook examples]: examples/hooks/README.MD
