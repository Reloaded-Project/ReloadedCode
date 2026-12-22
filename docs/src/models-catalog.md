# Models Catalog

`reloaded-code-models-dev` syncs [models.dev](https://models.dev) data into
a compact `ModelCatalog` for lookup, validation, and display.

## Why this exists

Models, capabilities, and API endpoints change over time.
[models.dev](https://models.dev) tracks them for 75+ providers.

This crate downloads from [models.dev], keeps only the fields needed, and builds
a `ModelCatalog` optimized for fast lookups.

## Load flow

```mermaid
graph TD
    A[Check for cached ETag] --> B{Send request with If-None-Match}
    B -->|304 Not Modified| C[Load from cache]
    B -->|200 OK| D[Parse JSON + Build catalog + Write cache]
    B -->|Network error| E{Cached data exists?}
    E -->|Yes| F[Load from fallback cache]
    E -->|No| G[Error]
```

1. Read cache header and get the old ETag (if present)
2. Send request to [models.dev] with `If-None-Match` when ETag exists
3. If `304 Not Modified`, load catalog from cache
4. If `200 OK`, parse JSON, build catalog, write fresh cache
5. If network fails, try cached data as fallback

## Usage

### Async ([tokio], default)

```rust
use reloaded_code_models_dev::{CatalogLoadSource, ModelsDevCatalog};

async fn load() -> Result<(), Box<dyn std::error::Error>> {
    let result = ModelsDevCatalog::load().await?;

    match result.source {
        CatalogLoadSource::Downloaded => println!("Downloaded fresh catalog"),
        CatalogLoadSource::NotModifiedCache => println!("Cache is up to date"),
        CatalogLoadSource::FallbackCache => println!("Using cached data (offline)"),
    }

    if let Some((provider, model)) = result.catalog.lookup("openai", "gpt-4") {
        println!("API URL: {}", provider.api_url);
        println!("Max input tokens: {}", model.max_input);
    }

    Ok(())
}
```

### Blocking

```rust
use reloaded_code_models_dev::{CatalogLoadSource, ModelsDevCatalog};

fn load() -> Result<(), Box<dyn std::error::Error>> {
    let result = ModelsDevCatalog::load()?;
    // Same interface as async, but synchronous
    Ok(())
}
```

### Custom cache path

```rust
use reloaded_code_models_dev::ModelsDevCatalog;
use std::path::PathBuf;

let cache_path = PathBuf::from("/tmp/my-cache");
let result = ModelsDevCatalog::load_at(&cache_path).await?;
```

## Cache details

**Location** (platform default):

| Platform | Path                                                         |
| -------- | ------------------------------------------------------------ |
| Linux    | `~/.cache/reloaded-code/models.dev.catalog.v1.cache`         |
| macOS    | `~/Library/Caches/reloaded-code/models.dev.catalog.v1.cache` |
| Windows  | `%LOCALAPPDATA%\reloaded-code\models.dev.catalog.v1.cache`   |

Override with the `RELOADED_CODE_MODELS_DEV_CACHE_PATH` environment variable.

The cache uses [zstd] level 3 to reduce CPU and memory use during refreshes.
Existing level 17 caches remain readable.

Example sizes for a snapshot with 10,743 models across 330 providers:

| Format             | Size     |
| ------------------ | -------- |
| Raw JSON           | 7.07 MiB |
| Serialized payload | 358 KiB  |
| Compressed cache   | ~93 KiB  |

## Feature flags

| Flag       | Default | Description                 |
| ---------- | ------- | --------------------------- |
| `tokio`    | yes     | Async runtime support       |
| `blocking` | no      | Synchronous runtime support |

Exactly one must be enabled.

Catalog entries describe models independently of the runtime.
To run a model, select a [supported API].

## Custom providers

Use YAML files to add providers to the models.dev catalog.
See [Custom Providers] for the full schema and API reference.

[models.dev]: https://models.dev
[tokio]: https://tokio.rs
[zstd]: https://facebook.github.io/zstd/
[Custom Providers]: guides/custom-providers.md
[supported API]: feature-flags.md#reloaded-code-runtime
