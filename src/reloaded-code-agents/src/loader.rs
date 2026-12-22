//! # Agent Loader
//!
//! Utilities for loading agent markdown files into an [`AgentCatalog`].
//!
//! ## Supported Sources
//! - Directories (`agent/**/*.md`, `agents/**/*.md`)
//! - Individual markdown files
//! - In-memory markdown (`String`/bytes)
//! - Pre-built [`AgentConfig`] values
//!
//! ## Merge Behavior
//! - Loader instances are stateless and reusable.
//! - Later inserts with the same name overwrite earlier entries.
//!
//! # Example
//!
//! ```no_run
//! use reloaded_code_agents::{AgentLoader, AgentCatalog};
//! use std::path::Path;
//!
//! let loader = AgentLoader::new();
//! let mut catalog = AgentCatalog::new();
//!
//! // Scan directories for agent definitions
//! loader.add_directory(&mut catalog, Path::new("~/.opencode"))?;
//!
//! // Load specific files
//! loader.add_file(&mut catalog, Path::new("custom.md"))?;
//!
//! // Parse from string (useful for embedded configs)
//! loader.add_from_str(&mut catalog, "---\nmode: subagent\n---\nprompt", "agent-name")?;
//! # Ok::<(), reloaded_code_agents::AgentLoadError>(())
//! ```

use crate::catalog::AgentCatalog;
use crate::parser::{parse_agent, AgentParseError};
use crate::types::{AgentConfig, AgentLoadError, AgentLoadResult, RawFrontmatter};
use ignore::WalkBuilder;
use std::fs;
use std::path::{Path, PathBuf};

/// Stateless loader for parsing and inserting agent configs into [`AgentCatalog`].
///
/// Load agents from these sources:
/// - Directories (scanned for `agent/**/*.md` and `agents/**/*.md`)
/// - Individual files (names derived from file names, with optional override)
/// - In-memory [`AgentConfig`] entries
///
/// Later insertions override earlier entries with the same name.
///
/// # Example
///
/// ```no_run
/// use reloaded_code_agents::{AgentLoader, AgentCatalog};
/// use std::path::Path;
///
/// let loader = AgentLoader::new();
/// let mut catalog = AgentCatalog::new();
/// loader.add_directory(&mut catalog, Path::new("~/.opencode"))?;
/// loader.add_file(&mut catalog, Path::new("/path/to/custom_agent.md"))?;
/// # Ok::<(), reloaded_code_agents::AgentLoadError>(())
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct AgentLoader;

impl AgentLoader {
    /// Creates a new stateless loader.
    pub fn new() -> Self {
        Self
    }

    /// Loads agents from `agent/**/*.md` and `agents/**/*.md`.
    ///
    /// # Arguments
    ///
    /// - `catalog`: Destination for loaded agents.
    /// - `directory`: Root directory to scan.
    ///
    /// # Returns
    ///
    /// [`Ok`] after the scan or if the directory does not exist.
    ///
    /// # Errors
    ///
    /// [`AgentLoadError::Io`] if the path exists but is not a directory.
    ///
    /// # Remarks
    ///
    /// Skips inaccessible entries and files that fail to load.
    /// Use [`Self::add_directory_with_errors`] to inspect file errors.
    pub fn add_directory(
        &self,
        catalog: &mut AgentCatalog,
        directory: impl Into<PathBuf>,
    ) -> AgentLoadResult<()> {
        self.add_directory_with_errors(catalog, directory, None::<fn(&Path, &AgentLoadError)>)
    }

    /// Scans the same paths as [`Self::add_directory`] and reports file errors.
    ///
    /// # Arguments
    ///
    /// - `catalog`: Destination for loaded agents.
    /// - `directory`: Root directory to scan.
    /// - `on_error`: Optional callback for each file that fails to load.
    ///
    /// # Returns
    ///
    /// [`Ok`] after the scan or if the directory does not exist.
    ///
    /// # Errors
    ///
    /// [`AgentLoadError::Io`] if the path exists but is not a directory.
    ///
    /// # Remarks
    ///
    /// File errors do not stop the scan.
    /// Directory traversal errors are skipped without calling `on_error`.
    pub fn add_directory_with_errors(
        &self,
        catalog: &mut AgentCatalog,
        directory: impl Into<PathBuf>,
        mut on_error: Option<impl FnMut(&Path, &AgentLoadError)>,
    ) -> AgentLoadResult<()> {
        let dir = directory.into();
        load_directory_with(&dir, |path, name| match load_agent_file(path, name) {
            Ok(config) => {
                catalog.insert(config);
            }
            Err(e) => {
                if let Some(ref mut handler) = on_error {
                    handler(path, &e);
                }
            }
        })
    }

    /// Loads one agent, using the file stem if frontmatter omits `name`.
    ///
    /// # Arguments
    ///
    /// - `catalog`: Destination for the agent.
    /// - `path`: Markdown file with YAML frontmatter.
    ///
    /// # Returns
    ///
    /// [`Ok`] when the catalog contains the loaded agent.
    ///
    /// # Errors
    ///
    /// - [`AgentLoadError::Io`]: The file cannot be read.
    /// - [`AgentLoadError::Parse`]: Frontmatter is missing or malformed.
    /// - [`AgentLoadError::SchemaValidation`]: The file stem is missing or
    ///   empty, or the agent fails validation.
    pub fn add_file(
        &self,
        catalog: &mut AgentCatalog,
        path: impl Into<PathBuf>,
    ) -> AgentLoadResult<()> {
        let path = path.into();
        let derived_name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        if derived_name.is_empty() {
            return Err(AgentLoadError::schema_validation(
                Some(path.to_path_buf()),
                "agent file name is empty",
            ));
        }

        let config = load_agent_file(&path, derived_name)?;
        catalog.insert(config);
        Ok(())
    }

    /// Loads one agent under an explicit name.
    ///
    /// # Arguments
    ///
    /// - `catalog`: Destination for the agent.
    /// - `path`: Markdown file with YAML frontmatter.
    /// - `name`: Agent name to use instead of any frontmatter `name`.
    ///
    /// # Returns
    ///
    /// [`Ok`] when the catalog contains the agent under `name`.
    ///
    /// # Errors
    ///
    /// - [`AgentLoadError::Io`]: The file cannot be read.
    /// - [`AgentLoadError::Parse`]: Frontmatter is missing or malformed.
    /// - [`AgentLoadError::SchemaValidation`]: `name` is empty or the agent
    ///   fails validation.
    pub fn add_file_named(
        &self,
        catalog: &mut AgentCatalog,
        path: impl Into<PathBuf>,
        name: impl Into<Box<str>>,
    ) -> AgentLoadResult<()> {
        let path = path.into();
        let override_name = name.into();
        if override_name.is_empty() {
            return Err(AgentLoadError::schema_validation(
                Some(path.to_path_buf()),
                "agent name is empty",
            ));
        }

        let mut config = load_agent_file(&path, Box::default())?;
        config.name = override_name;
        catalog.insert(config);
        Ok(())
    }

    /// Adds an in-memory [`AgentConfig`] to the catalog.
    ///
    /// # Arguments
    ///
    /// - `catalog`: Destination for the agent.
    /// - `config`: Fully constructed agent configuration.
    ///
    /// # Returns
    ///
    /// Always [`Ok`].
    /// The catalog stores `config` without validation.
    pub fn add_config(
        &self,
        catalog: &mut AgentCatalog,
        config: AgentConfig,
    ) -> AgentLoadResult<()> {
        catalog.insert(config);
        Ok(())
    }

    /// Loads an agent from a Markdown string.
    ///
    /// # Arguments
    ///
    /// - `catalog`: Destination for the agent.
    /// - `markdown`: YAML frontmatter between `---` lines, then the prompt.
    /// - `default_name`: Agent name if frontmatter omits `name`.
    ///
    /// # Returns
    ///
    /// [`Ok`] when the catalog contains the parsed agent.
    ///
    /// # Errors
    ///
    /// - [`AgentLoadError::Parse`]: Frontmatter is missing or malformed.
    /// - [`AgentLoadError::SchemaValidation`]: The resolved name is empty
    ///   or the agent fails validation.
    pub fn add_from_str(
        &self,
        catalog: &mut AgentCatalog,
        markdown: impl Into<String>,
        default_name: impl Into<Box<str>>,
    ) -> AgentLoadResult<()> {
        let config = config_from_str_strict(markdown, default_name)?;
        catalog.insert(config);
        Ok(())
    }

    /// Loads an agent from UTF-8 Markdown bytes.
    ///
    /// # Arguments
    ///
    /// - `catalog`: Destination for the agent.
    /// - `bytes`: Markdown in the format accepted by [`Self::add_from_str`].
    /// - `default_name`: Agent name if frontmatter omits `name`.
    ///
    /// # Returns
    ///
    /// [`Ok`] when the catalog contains the parsed agent.
    ///
    /// # Errors
    ///
    /// - [`AgentLoadError::Parse`]: Frontmatter is missing or malformed.
    /// - [`AgentLoadError::SchemaValidation`]: Invalid UTF-8, an empty
    ///   resolved name, or an agent that fails validation.
    pub fn add_from_bytes(
        &self,
        catalog: &mut AgentCatalog,
        bytes: impl AsRef<[u8]>,
        default_name: impl Into<Box<str>>,
    ) -> AgentLoadResult<()> {
        let content = core::str::from_utf8(bytes.as_ref()).map_err(|err| {
            AgentLoadError::schema_validation(None, format!("invalid UTF-8: {err}"))
        })?;
        let config = config_from_str_strict(content, default_name)?;
        catalog.insert(config);
        Ok(())
    }
}

/// Strict parser for catalog-only string loading (validates non-empty name).
fn config_from_str_strict(
    markdown: impl Into<String>,
    default_name: impl Into<Box<str>>,
) -> AgentLoadResult<AgentConfig> {
    let config = parse_agent_config(markdown.into(), default_name)
        .map_err(|err| map_parse_error(None, err))?;
    if config.name.is_empty() {
        return Err(AgentLoadError::schema_validation(
            None,
            "agent name is empty",
        ));
    }

    Ok(config)
}

/// Loads a single agent configuration from a file.
fn load_agent_file(path: &Path, name: impl Into<Box<str>>) -> AgentLoadResult<AgentConfig> {
    let content =
        fs::read_to_string(path).map_err(|e| AgentLoadError::io(Some(path.to_path_buf()), e))?;
    parse_agent_config(content, name).map_err(|err| map_parse_error(Some(path.to_path_buf()), err))
}

/// Shared parse helper that reuses existing loader parsing.
fn parse_agent_config(
    content: String,
    default_name: impl Into<Box<str>>,
) -> Result<AgentConfig, AgentParseError> {
    let result = parse_agent::<RawFrontmatter>(content)?;
    Ok(AgentConfig::from_raw(
        default_name,
        result.data,
        result.content,
    ))
}

fn map_parse_error(path: Option<PathBuf>, err: AgentParseError) -> AgentLoadError {
    match err {
        AgentParseError::SchemaValidation { message } => {
            AgentLoadError::schema_validation(path, message)
        }
        other => AgentLoadError::parse(path, other),
    }
}

/// Shared directory scan helper used by catalog loading.
fn load_directory_with(dir: &Path, mut on_match: impl FnMut(&Path, &str)) -> AgentLoadResult<()> {
    if !dir.is_dir() {
        if dir.exists() {
            return Err(AgentLoadError::io(
                Some(dir.to_path_buf()),
                std::io::Error::new(std::io::ErrorKind::NotADirectory, "path is not a directory"),
            ));
        }

        // Non-existent directories are allowed (nothing to load)
        return Ok(());
    }

    let walker = WalkBuilder::new(dir)
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .follow_links(true)
        .build();

    for entry_result in walker {
        let entry = match entry_result {
            Ok(e) => e,
            Err(_) => continue, // skip unreadable entries
        };

        if entry.file_type().is_none_or(|ft| ft.is_dir()) {
            continue;
        }

        let path = entry.path();
        let rel_path = match path.strip_prefix(dir) {
            Ok(p) => p.to_string_lossy(),
            Err(_) => continue,
        };

        #[cfg(windows)]
        let rel_path = rel_path.replace('\\', "/");

        if let Some(name) = agent_name(&rel_path) {
            on_match(path, name);
        }
    }

    Ok(())
}

/// Derives agent name from relative path.
///
/// Strips leading `agent/` or `agents/` segment and `.md` extension.
///
/// Examples:
/// - `agent/test.md` -> `"test"`
/// - `agents/nested/deep.md` -> `"nested/deep"`
/// - `agent/.md` -> `None` (empty name)
fn agent_name(rel_path: &str) -> Option<&str> {
    let name = rel_path
        .strip_prefix("agent/")
        .or_else(|| rel_path.strip_prefix("agents/"))?
        .strip_suffix(".md")?;
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::agent;
    use crate::types::AgentMode;
    use indexmap::IndexMap;
    use indoc::{formatdoc, indoc};
    use rstest::rstest;
    use std::fs::{self, File};
    use std::io::Write;
    use tempfile::TempDir;

    fn create_agent_file(dir: &Path, rel_path: &str, content: &str) {
        let full_path = dir.join(rel_path);
        if let Some(parent) = full_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }

        let mut file = File::create(full_path).unwrap();
        write!(file, "{}", content).unwrap();
    }

    // ── Agent discovery ───────────────────────────────────────────────────────

    #[rstest]
    #[case::agent_directory("agent/test.md", Some("test"))] // strips agent/ prefix
    #[case::agents_directory("agents/test.md", Some("test"))] // strips agents/ prefix
    #[case::nested_agent("agent/nested/deep.md", Some("nested/deep"))] // preserves nested path
    #[case::deep_nested("agents/foo/bar/baz.md", Some("foo/bar/baz"))] // deep nesting under agents/
    #[case::empty_name_agent("agent/.md", None)] // empty stem → no name
    #[case::empty_name_agents("agents/.md", None)] // empty stem → no name
    #[case::wrong_directory("other/test.md", None)]
    #[case::wrong_extension("agent/test.txt", None)]
    #[case::wrong_prefix("notagen/test.md", None)]
    fn discovery_should_recognize_agent_paths(
        #[case] rel_path: &str,
        #[case] expected: Option<&str>,
    ) {
        // Arrange
        // Paths are relative to the search root.

        // Act
        let name = agent_name(rel_path);

        // Assert
        assert_eq!(name, expected);
    }

    #[test]
    fn load_agents_derives_name_from_rel_path_not_absolute() {
        // Even if base path contains /agent/, name is derived from rel_path
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "agent/test-agent.md",
            indoc! {"
                ---
                mode: subagent
                description: Test
                ---
                Prompt"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir.path()).unwrap();

        // Name should be "test-agent", not something derived from absolute path
        assert!(catalog.by_name("test-agent").is_some());
    }

    #[test]
    fn load_agents_finds_files_in_agent_dir() {
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "agent/test-agent.md",
            indoc! {"
                ---
                mode: subagent
                description: Test
                ---
                Prompt"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir.path()).unwrap();

        assert!(catalog.by_name("test-agent").is_some());
        assert_eq!(&*catalog.by_name("test-agent").unwrap().description, "Test");
        assert_eq!(&*catalog.by_name("test-agent").unwrap().prompt, "Prompt");
    }

    #[test]
    fn load_agents_finds_files_in_agents_dir() {
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "agents/nested/deep.md",
            indoc! {"
                ---
                mode: primary
                description: Test
                ---
                Body"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir.path()).unwrap();

        assert!(catalog.by_name("nested/deep").is_some());
    }

    #[test]
    fn load_agents_ignores_non_md_files() {
        let dir = TempDir::new().unwrap();
        create_agent_file(dir.path(), "agent/readme.txt", "not an agent");
        create_agent_file(
            dir.path(),
            "agent/real.md",
            indoc! {"
                ---
                mode: subagent
                description: Test
                ---
                Real"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir.path()).unwrap();

        assert!(catalog.by_name("real").is_some());
    }

    #[test]
    fn load_agents_ignores_files_outside_agent_dirs() {
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "other/file.md",
            indoc! {"
                ---
                mode: subagent
                ---
                Body"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir.path()).unwrap();

        assert!(catalog.iter().count() == 0);
    }

    #[test]
    fn load_agents_scans_multiple_directories() {
        let dir1 = TempDir::new().unwrap();
        let dir2 = TempDir::new().unwrap();
        create_agent_file(
            dir1.path(),
            "agent/first.md",
            indoc! {"
                ---
                mode: subagent
                description: First
                ---"
            },
        );
        create_agent_file(
            dir2.path(),
            "agent/second.md",
            indoc! {"
                ---
                mode: primary
                description: Second
                ---"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir1.path()).unwrap();
        loader.add_directory(&mut catalog, dir2.path()).unwrap();

        assert!(catalog.by_name("first").is_some());
        assert!(catalog.by_name("second").is_some());
    }

    #[test]
    fn load_agents_handles_model_with_colons() {
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "agent/test.md",
            indoc! {"
                ---
                model: provider/model:tag
                mode: subagent
                description: Test
                ---
                Body"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir.path()).unwrap();

        assert_eq!(
            catalog.by_name("test").unwrap().model.as_deref(),
            Some("provider/model:tag")
        );
    }

    #[test]
    fn load_agents_parses_permissions() {
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "agent/perms.md",
            indoc! {"
                ---
                mode: subagent
                description: Test
                permission:
                  bash: allow
                  task: deny
                ---"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir.path()).unwrap();
        let perms = &catalog.by_name("perms").unwrap().permission;

        assert_eq!(perms.len(), 2);
    }

    #[test]
    fn load_agents_handles_flow_permission_syntax() {
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "agent/flow.md",
            indoc! {r#"
                ---
                mode: subagent
                description: Test
                permission:
                  task: { "*": "deny" }
                ---"#
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir.path()).unwrap();

        // Should parse without error (flow syntax preserved)
        assert!(catalog.by_name("flow").is_some());
    }

    fn make_agent(name: &str, description: &str) -> AgentConfig {
        agent(name, AgentMode::Subagent, description, IndexMap::new())
    }

    #[test]
    fn agent_loader_file_name_cases() {
        let cases = [
            (
                "custom/example.md",
                indoc! {"
                    ---
                    mode: subagent
                    description: Test
                    ---
                    Body"
                },
                None,
                "example",
            ),
            (
                "custom/agent.md",
                indoc! {"
                    ---
                    mode: subagent
                    description: Test
                    ---
                    Body"
                },
                Some("override/name"),
                "override/name",
            ),
            (
                "custom/agent.md",
                indoc! {"
                    ---
                    name: frontmatter-name
                    mode: subagent
                    description: Test
                    ---
                    Body            "},
                Some("override/name"),
                "override/name",
            ),
        ];

        for (rel_path, content, override_name, expected) in cases {
            let dir = TempDir::new().unwrap();
            create_agent_file(dir.path(), rel_path, content);

            let loader = AgentLoader::new();
            let mut catalog = AgentCatalog::new();
            let full_path = dir.path().join(rel_path);
            match override_name {
                Some(name) => {
                    loader
                        .add_file_named(&mut catalog, full_path, name)
                        .unwrap();
                }
                None => {
                    loader.add_file(&mut catalog, full_path).unwrap();
                }
            }

            assert!(catalog.by_name(expected).is_some());
        }
    }

    #[test]
    fn agent_loader_allows_in_memory_config_and_overrides() {
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "custom/agent.md",
            indoc! {"
                ---
                mode: subagent
                description: First
                ---
                Body"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader
            .add_file(&mut catalog, dir.path().join("custom/agent.md"))
            .unwrap();
        loader
            .add_config(&mut catalog, make_agent("agent", "Second"))
            .unwrap();

        assert_eq!(&*catalog.by_name("agent").unwrap().description, "Second");
    }

    #[test]
    fn agent_loader_loads_into_existing_catalog() {
        let mut catalog = AgentCatalog::new();
        catalog.insert(make_agent("existing", "keep"));

        let loader = AgentLoader::new();
        loader
            .add_config(&mut catalog, make_agent("new", "added"))
            .unwrap();

        assert!(catalog.by_name("existing").is_some());
        assert!(catalog.by_name("new").is_some());
    }

    #[test]
    fn agent_loader_loads_explicit_file_without_agent_prefix() {
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "custom/explicit.md",
            indoc! {"
                ---
                mode: subagent
                description: Explicit
                ---
                Body"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader
            .add_file(&mut catalog, dir.path().join("custom/explicit.md"))
            .unwrap();

        let agent = catalog.by_name("explicit").unwrap();
        assert_eq!(&*agent.description, "Explicit");
    }

    #[test]
    fn agent_loader_scans_directories_with_agent_patterns() {
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "agent/one.md",
            indoc! {"
                ---
                mode: subagent
                description: First agent
                ---
                One"
            },
        );
        create_agent_file(
            dir.path(),
            "agents/nested/two.md",
            indoc! {"
                ---
                mode: primary
                description: Second agent
                ---
                Two"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir.path()).unwrap();

        assert!(catalog.by_name("one").is_some());
        assert!(catalog.by_name("nested/two").is_some());
    }

    #[test]
    fn agent_loader_overrides_existing_catalog_entries() {
        // Later insertions (from the loader) override earlier catalog
        // entries with the same name.
        let mut catalog = AgentCatalog::new();
        catalog.insert(make_agent("override", "old"));

        let loader = AgentLoader::new();
        loader
            .add_config(&mut catalog, make_agent("override", "new"))
            .unwrap();

        assert_eq!(&*catalog.by_name("override").unwrap().description, "new");
    }

    // ========== String/Bytes Tests ==========

    #[test]
    fn catalog_add_from_str_uses_default_name_when_missing() {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let markdown = indoc! {"
            ---
            mode: subagent
            description: From string
            ---
            Body"
        };

        loader
            .add_from_str(&mut catalog, markdown, "string-agent")
            .unwrap();

        let agent = catalog.by_name("string-agent").unwrap();
        assert_eq!(&*agent.description, "From string");
    }

    #[test]
    fn catalog_add_from_str_uses_frontmatter_name() {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let markdown = indoc! {"
            ---
            name: frontmatter-name
            mode: subagent
            description: Test
            ---
            Body"
        };

        loader
            .add_from_str(&mut catalog, markdown, "default-name")
            .unwrap();

        assert!(catalog.by_name("frontmatter-name").is_some());
        assert!(catalog.by_name("default-name").is_none());
    }

    #[test]
    fn catalog_add_from_str_errors_on_empty_name() {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let markdown = indoc! {"
            ---
            mode: subagent
            description: Test
            ---
            Body"
        };
        let result = loader.add_from_str(&mut catalog, markdown, "");

        assert!(matches!(
            result,
            Err(AgentLoadError::SchemaValidation { .. })
        ));
    }

    #[test]
    fn catalog_add_from_bytes_validates_utf8() {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let bytes = indoc! {b"
            ---
            name: test
            mode: subagent
            description: Test
            ---
            Body"};

        loader.add_from_bytes(&mut catalog, bytes, "test").unwrap();

        assert!(catalog.by_name("test").is_some());
    }

    #[test]
    fn catalog_add_from_bytes_errors_on_invalid_utf8() {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let bytes: &[u8] = &[0xFF, 0xFE, 0xFD]; // Invalid UTF-8

        let result = loader.add_from_bytes(&mut catalog, bytes, "test");

        assert!(matches!(
            result,
            Err(AgentLoadError::SchemaValidation { .. })
        ));
    }

    #[test]
    fn load_agents_skips_files_with_missing_description() {
        // Directory loading skips files missing required description field
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "agent/no-desc.md",
            indoc! {"
                ---
                mode: subagent
                ---
                Prompt without description"
            },
        );

        // Add a valid file to ensure directory load succeeds
        create_agent_file(
            dir.path(),
            "agent/valid.md",
            indoc! {"
                ---
                mode: subagent
                description: Valid agent
                ---
                Valid prompt"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir.path()).unwrap();

        // Invalid file should be skipped
        assert!(catalog.by_name("no-desc").is_none());

        // Valid file should be loaded
        assert!(catalog.by_name("valid").is_some());
    }

    #[test]
    fn load_agents_succeeds_with_missing_mode() {
        // Mode defaults to All when not provided
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "agent/no-mode.md",
            indoc! {"
                ---
                description: Test agent
                ---
                Prompt without mode"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir.path()).unwrap();

        let agent = catalog.by_name("no-mode").unwrap();
        assert_eq!(agent.mode, AgentMode::All);
        assert_eq!(&*agent.description, "Test agent");
    }

    #[test]
    fn load_agents_skips_files_with_invalid_mode() {
        // Directory loading skips files with invalid mode values
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "agent/invalid-mode.md",
            indoc! {"
                ---
                mode: invalid_mode
                description: Test agent
                ---
                Prompt with invalid mode"
            },
        );

        // Add a valid file to ensure directory load succeeds
        create_agent_file(
            dir.path(),
            "agent/valid.md",
            indoc! {"
                ---
                mode: subagent
                description: Valid agent
                ---
                Valid prompt"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        loader.add_directory(&mut catalog, dir.path()).unwrap();

        // Invalid file should be skipped
        assert!(catalog.by_name("invalid-mode").is_none());

        // Valid file should be loaded
        assert!(catalog.by_name("valid").is_some());
    }

    #[test]
    fn add_file_errors_on_missing_description() {
        // Single file loading fails when description is missing
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "agent/no-desc.md",
            indoc! {"
                ---
                mode: subagent
                ---
                Prompt without description"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let result = loader.add_file(&mut catalog, dir.path().join("agent/no-desc.md"));

        assert!(result.is_err());
        assert!(catalog.by_name("no-desc").is_none());
    }

    #[test]
    fn add_file_errors_on_invalid_mode() {
        // Single file loading fails with invalid mode
        let dir = TempDir::new().unwrap();
        create_agent_file(
            dir.path(),
            "agent/invalid-mode.md",
            indoc! {"
                ---
                mode: invalid_mode
                description: Test agent
                ---
                Prompt with invalid mode"
            },
        );

        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let result = loader.add_file(&mut catalog, dir.path().join("agent/invalid-mode.md"));

        assert!(result.is_err());
        assert!(catalog.by_name("invalid-mode").is_none());
    }

    #[test]
    fn add_file_rejects_permission_task_ask_scalar() {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let markdown = indoc! {"
            ---
            description: Ask scalar
            permission:
              task: ask
            ---
            Prompt"
        };

        let result = loader.add_from_str(&mut catalog, markdown, "ask-scalar");
        assert!(matches!(
            result,
            Err(AgentLoadError::SchemaValidation { message, .. })
                if message.contains("permission.task: ask is unsupported")
        ));
    }

    #[test]
    fn add_file_rejects_permission_task_ask_pattern_map() {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let markdown = indoc! {r#"
            ---
            description: Ask map
            permission:
              task:
                "*": ask
            ---
            Prompt"#
        };

        let result = loader.add_from_str(&mut catalog, markdown, "ask-map");
        assert!(matches!(
            result,
            Err(AgentLoadError::SchemaValidation { message, .. })
                if message.contains("permission.task: ask is unsupported")
        ));
    }

    #[test]
    fn add_from_str_accepts_hidden_true() {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let markdown = indoc! {"
            ---
            description: Hidden agent
            hidden: true
            ---
            Prompt"
        };

        loader
            .add_from_str(&mut catalog, markdown, "hidden-agent")
            .unwrap();
        let agent = catalog.by_name("hidden-agent").unwrap();
        assert!(agent.hidden);
        assert_eq!(&*agent.description, "Hidden agent");
    }

    /// Tests tool_settings line_numbers configuration with various per-tool settings.
    #[rstest]
    #[case::read_false(
        indoc! {"
            ---
            description: Test agent
            tool_settings:
              read:
                line_numbers: false
            ---
            Prompt"
        },
        false, // read.line_numbers=false
        true   // grep.line_numbers defaults to true
    )]
    #[case::grep_false(
        indoc! {"
            ---
            description: Test agent
            tool_settings:
              grep:
                line_numbers: false
            ---
            Prompt"
        },
        true,  // read.line_numbers defaults to true
        false  // grep.line_numbers=false
    )]
    #[case::both_false(
        indoc! {"
            ---
            description: Test agent
            tool_settings:
              read:
                line_numbers: false
              grep:
                line_numbers: false
            ---
            Prompt"
        },
        false, // read.line_numbers=false
        false  // grep.line_numbers=false
    )]
    fn parse_tool_settings_line_numbers(
        #[case] markdown: &str,
        #[case] expect_read: bool,
        #[case] expect_grep: bool,
    ) {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();

        loader.add_from_str(&mut catalog, markdown, "test").unwrap();
        let agent = catalog.by_name("test").unwrap();
        assert_eq!(agent.tool_settings.read.line_numbers, expect_read);
        assert_eq!(agent.tool_settings.grep.line_numbers, expect_grep);
    }

    #[test]
    fn parse_tool_settings_empty_object_uses_defaults() {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let markdown = indoc! {r#"
            ---
            description: Test agent
            tool_settings: {}
            ---
            Prompt"#
        };

        loader.add_from_str(&mut catalog, markdown, "test").unwrap();
        let agent = catalog.by_name("test").unwrap();
        assert!(agent.tool_settings.read.line_numbers);
        assert!(agent.tool_settings.grep.line_numbers);
    }

    #[test]
    fn parse_tool_settings_rejects_null() {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let markdown = indoc! {r#"
            ---
            description: Test agent
            tool_settings: null
            ---
            Prompt"#
        };

        let result = loader.add_from_str(&mut catalog, markdown, "test");
        assert!(matches!(
            result,
            Err(AgentLoadError::SchemaValidation { message, .. })
                if message.contains("tool_settings")
        ));
    }

    #[test]
    fn parse_tool_settings_rejects_unknown_tool_key() {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let markdown = indoc! {r#"
            ---
            description: Test agent
            tool_settings:
              not_a_real_tool:
                line_numbers: false
            ---
            Prompt"#
        };

        let result = loader.add_from_str(&mut catalog, markdown, "test");
        assert!(matches!(
            result,
            Err(AgentLoadError::SchemaValidation { message, .. })
                if message.contains("not_a_real_tool")
        ));
    }

    #[test]
    fn parse_tool_settings_rejects_unknown_nested_key() {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();
        let markdown = indoc! {r#"
            ---
            description: Test agent
            tool_settings:
              read:
                invalid_field_name_xyz: false
            ---
            Prompt"#
        };

        let result = loader.add_from_str(&mut catalog, markdown, "test");
        assert!(matches!(
            result,
            Err(AgentLoadError::SchemaValidation { message, .. })
                if message.contains("invalid_field_name_xyz")
        ));
    }

    #[rstest]
    #[case("read")]
    #[case("grep")]
    fn parse_tool_settings_rejects_max_line_length_below_minimum(#[case] tool: &str) {
        let loader = AgentLoader::new();
        let mut catalog = AgentCatalog::new();

        let markdown = formatdoc! {
            r#"
            ---
            description: Test agent
            tool_settings:
              {tool}:
                max_line_length: 3
            ---
            Prompt"#
        };

        let result = loader.add_from_str(&mut catalog, &markdown, "test");
        assert!(matches!(
            result,
            Err(AgentLoadError::SchemaValidation { message, .. })
                if message.contains(&format!("{tool}.max_line_length"))
                    && message.contains(">= 4")
        ));
    }
}
