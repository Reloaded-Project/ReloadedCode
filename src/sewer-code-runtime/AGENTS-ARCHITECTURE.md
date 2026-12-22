# Agent runtime architecture

The runtime sends prompts to a model and runs the tools it requests.

## Build once

- `AgentBuildContext::build` resolves `provider/model` in `src/build.rs`.
- `Api::select` in `src/provider/mod.rs` checks that the matching protocol is
  compiled in.
- `Endpoint::new` in `src/provider/transport.rs` validates the URL and
  resolves the provider's credential variables in order.
- `tools::build` in `src/tools/mod.rs` attaches only allowed actions and
  generates matching system guidance and schemas.

The context shares its HTTP pool across builds, including delegates.
Authentication belongs to the endpoint, never the pool or the web tool.
A mock still requires a valid catalog selection, but skips HTTP setup.

## Running an agent

`Run::drive` in `src/agent.rs` owns a run's history.
Both entry points use the same model and tool loop:

- `Agent::run` uses config, run and tool hooks and returns the final answer
  and reported token counts.
- `Agent::run_stream` uses config, event and tool hooks and emits a transcript
  at completion.

Reading the stream advances the agent loop.
Dropping the stream stops new requests and cancels a running shell command.

A file search already in progress can finish in the background.
Dropping the stream cannot undo a change a tool already made.

Event hooks change published events, not the model history.
Use a tool hook to change the input or output of a tool.

The loop permits 50 requests per run and 128 calls per response.
It reserves a follow-up request before executing tools.
Each request has a 300-second timeout.

The event reader limits a single event to 8 MiB and a response to 64 MiB.
Responses accepts up to 1,024 output items per reply.
Anthropic accepts up to 1,024 content blocks.

Use `AgentBuildContext::with_byte_limits` to limit tool results per run and
JSON bytes per request.
These limits do not cap a tool's own memory use.

The runtime checks each result after the tool runs.
If the result is too large, the stream reports the tool's outcome, then the
error. The runtime stops before the next call.

## Stream and replay

`src/provider/sse.rs` reads server-sent events, even when one event spans
several network reads.

The runtime waits for the whole reply and checks all call IDs and JSON
arguments before running the first tool.

| Decoder        | Completion                                    | Follow-up after a tool call                                                                          |
| -------------- | --------------------------------------------- | ---------------------------------------------------------------------------------------------------- |
| `chat.rs`      | Successful finish reason followed by `[DONE]` | Assistant calls and one `tool` message per `tool_call_id`                                            |
| `responses.rs` | `response.completed` with completed output    | Original items, including reasoning, then `function_call_output` by `call_id`                        |
| `anthropic.rs` | `message_stop` with a successful stop reason  | Ordered assistant blocks, including signed thinking, then user `tool_result` blocks by `tool_use_id` |

The transcript shows what happened during the run.
It omits private reasoning and replaces binary prompt data with type and size.

## Permissions and delegation

`src/tools/execute.rs` runs tool hooks before resolving the final arguments.
File actions use the resolver built from the agent's permission rules.

Shell commands go through core's command permission check and the context's
execution mode.
A tool error becomes feedback to the model.
An invalid model stream terminates the run.

`task` is available only below the configured depth with a callable target.
The runtime checks the target again after hooks have had a chance to change it.

It builds a child with its own permissions and history, using the same
workspace, sandbox, key lookup and hooks.
