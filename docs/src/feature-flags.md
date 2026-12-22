# Feature Flags

Use Cargo feature flags to choose the runtime mode, platforms and LLM
providers each crate supports.

## reloaded-code-core

| Flag               | Default     | Description                                                 |
| ------------------ | ----------- | ----------------------------------------------------------- |
| `tokio`            | yes         | Async tools, including `webfetch`.                          |
| `tokio-local`      | via `tokio` | Async tools without the HTTP client and HTML parser.        |
| `webfetch`         | via `tokio` | HTTP requests and HTML conversion.                          |
| `blocking`         | no          | Synchronous tools, including `webfetch`.                    |
| `async`            | (internal)  | Base async signatures. Enabled by `tokio-local`.            |
| `linux-bubblewrap` | no          | Linux bubblewrap sandboxing for shell commands. Linux only. |

Choose either Tokio or `blocking`.
To omit the HTTP client, set `default-features = false` and enable only
`tokio-local`.

## reloaded-code-runtime

| Flag                 | Default      | Description                                        |
| -------------------- | ------------ | -------------------------------------------------- |
| `full`               | no           | All APIs, TLS, `webfetch`, `mock` and `models-dev` |
| `openai`             | yes          | Both OpenAI APIs                                   |
| `openai-completions` | via `openai` | OpenAI Chat Completions                            |
| `openai-responses`   | via `openai` | OpenAI Responses                                   |
| `anthropic`          | yes          | Anthropic Messages                                 |
| `webfetch`           | yes          | Web tool and HTML conversion                       |
| `tls`                | yes          | Verified HTTPS for models                          |
| `mock`               | no           | Scripted model replies                             |
| `models-dev`         | no           | Re-export `ModelsDevCatalog` and enable TLS        |
| `linux-bubblewrap`   | no           | Linux sandbox support                              |

Select the API your catalog entry uses.
For example, to use Responses without Chat Completions or the web tool:

```toml
[dependencies.reloaded-code-runtime]
version = "0.3"
default-features = false
features = ["openai-responses", "tls"]
```

Use `ProviderType::OpenAiResponses` in the model catalog or
`api_type: openai-responses` in [provider YAML].
The feature enables the API. It doesn't change an existing Chat Completions
entry into a Responses entry.

For a local HTTP server, omit `tls` and use a literal loopback IP such as
`http://127.0.0.1:18987/v1`.
Remote models require HTTPS and the `tls` feature.

Add `webfetch` if an agent should fetch URLs.
Without it, the runtime skips web fetching even if the agent allows it.

`webfetch` is the only tool with its own feature.
Choose other tools through the tool catalog and agent permissions.
The model URL rules don't restrict `webfetch` or shell commands.

Cargo combines features across dependencies.
To omit TLS and HTML parsing, also omit `webfetch` and `models-dev`.
Use `tokio-local` with defaults disabled on direct core dependencies.

A separate models.dev client also pulls in HTTPS support.

## reloaded-code-agents

No feature flags. The crate is feature-free.

## reloaded-code-bubblewrap

| Flag       | Default | Description                           |
| ---------- | ------- | ------------------------------------- |
| `tokio`    | yes     | Async wrapped command execution       |
| `blocking` | no      | Synchronous wrapped command execution |

Compile-time guard: produces a `compile_error!` on non-Linux targets.

## reloaded-code-models-dev

| Flag       | Default | Description                        |
| ---------- | ------- | ---------------------------------- |
| `tokio`    | yes     | Async catalog loading with reqwest |
| `blocking` | no      | Synchronous catalog loading        |

Exactly one must be enabled.

## Common patterns

### Minimal async agent (Chat Completions only)

```toml
[dependencies.reloaded-code-runtime]
version = "0.3"
default-features = false
features = ["openai-completions", "tls"]
```

### Full async agent with Linux sandboxing

```toml
[dependencies]
reloaded-code-runtime = { version = "0.3", features = ["full", "linux-bubblewrap"] }
```

### Blocking core tools

```toml
[dependencies]
reloaded-code-core = { version = "0.3", default-features = false, features = ["blocking"] }
```

### Small release builds

Cargo takes profile settings from the application workspace.
For an embedded agent, start with this repository's release settings:

```toml
[profile.release]
opt-level = "s"
codegen-units = 1
lto = true
strip = true

[profile.release.package.serde_json]
opt-level = 3
```

The JSON override favors speed when parsing streamed model output.
This repository also uses `panic = "abort"` in release builds.
Use it only if terminating the process on panic is acceptable.

For a single agent, `#[tokio::main(flavor = "current_thread")]` avoids
starting a worker on every CPU.
Reuse the built agent across requests to keep its connection pool warm.

[provider YAML]: guides/custom-providers.md
