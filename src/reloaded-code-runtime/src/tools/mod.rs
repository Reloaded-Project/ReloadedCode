//! Gives the agent its allowed tools and instructions for using them.

use crate::{AgentBuildContext, AgentBuildError};
use reloaded_code_agents::{
    AgentConfig, FileToolResolver, PermissionRule, build_resolver_for_tool,
};
use reloaded_code_core::context::ToolPrompt;
use reloaded_code_core::tools::*;
use reloaded_code_core::{
    CustomTool, CustomToolDefinition, PathResolver, SystemPromptBuilder, ToolBuildContext,
    ToolCatalogKind as Kind, ToolError, ToolResult, tool_catalog::DEFAULT_TOOLS,
};
use std::sync::Arc;

mod execute;
mod schema;

/// A tool the agent can run and the definition the model sees.
pub(crate) struct Tool {
    pub name: &'static str,
    pub definition: CustomToolDefinition,
    action: Action,
}

enum Action {
    Read(FileToolResolver, ReadSettings),
    Write(FileToolResolver),
    Edit(FileToolResolver),
    Glob(FileToolResolver, GlobSettings),
    Grep(FileToolResolver, GrepSettings, GrepFormattingSettings),
    Bash(
        reloaded_code_agents::BashToolSettings,
        Option<Arc<reloaded_code_core::permissions::Ruleset>>,
        Option<Box<std::path::Path>>,
    ),

    #[cfg(feature = "webfetch")]
    WebFetch(WebFetchSettings),

    Task,
    Custom(Arc<dyn CustomTool>),
}

impl Action {
    fn guidance(&self, mode: &BashExecutionMode) -> (ToolPrompt, u32) {
        let prompt = match self {
            Self::Read(r, s) => ToolPrompt::Read {
                path_mode: r.path_mode(),
                line_numbers: s.line_numbers(),
            },
            Self::Write(r) => ToolPrompt::Write {
                path_mode: r.path_mode(),
            },
            Self::Edit(r) => ToolPrompt::Edit {
                path_mode: r.path_mode(),
            },
            Self::Glob(r, _) => ToolPrompt::Glob {
                path_mode: r.path_mode(),
            },
            Self::Grep(r, _, f) => ToolPrompt::Grep {
                path_mode: r.path_mode(),
                line_numbers: f.line_numbers(),
            },
            Self::Bash(s, ..) => {
                let (sandboxed, network_disabled) = match mode {
                    BashExecutionMode::Host => (false, false),
                    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
                    BashExecutionMode::LinuxBwrap(p) => (
                        true,
                        matches!(
                            p.network_policy(),
                            reloaded_code_bubblewrap::NetworkPolicy::Disabled
                        ),
                    ),
                };

                return (
                    ToolPrompt::Bash {
                        sandboxed,
                        network_disabled,
                    },
                    s.max_timeout_ms,
                );
            }
            #[cfg(feature = "webfetch")]
            Self::WebFetch(s) => return (ToolPrompt::WebFetch, s.max_timeout_ms()),
            Self::Task => ToolPrompt::Task,
            Self::Custom(tool) => tool.context(),
        };

        (prompt, 0)
    }
}

/// Builds the permitted actions and their system prompt in catalog order.
pub(crate) fn build(
    context: &AgentBuildContext,
    config: &AgentConfig,
    depth: u8,
) -> Result<(Vec<Tool>, String), AgentBuildError> {
    let runtime = &context.runtime;
    let permission = runtime
        .permission_ruleset(&config.name)
        .filter(|p| !p.is_empty());
    let build = ToolBuildContext::new(&context.workspace, permission.as_deref()).map_err(|e| {
        AgentBuildError::ToolSettingsValidation {
            tool: "workspace_root",
            source: e.into(),
        }
    })?;
    let entries = runtime.allowed_tools(&config.name);
    let targets = runtime.summarize_callable_targets(&config.name);
    let mut tools = Vec::with_capacity(entries.len());
    let mut prompt = SystemPromptBuilder::new().system_prompt(&*config.prompt);

    for entry in entries {
        let name = entry.name;
        if entry.kind == Kind::Task
            && (!runtime.task_settings().allows_delegation(depth) || targets.is_empty())
        {
            continue;
        }

        #[cfg(not(feature = "webfetch"))]
        if entry.kind == Kind::WebFetch {
            continue;
        }

        // A catalog entry named `read` must never give the agent `write` access.
        let (tool, guidance) = if entry.kind == Kind::Custom {
            custom_tool(context, &build, name)?
        } else {
            if !DEFAULT_TOOLS.contains(entry) {
                return Err(AgentBuildError::UnsupportedToolKind { name: name.into() });
            }

            let action = builtin(context, config, &build, entry.kind, name)
                .map_err(|source| AgentBuildError::ToolSettingsValidation { tool: name, source })?;
            let (guidance, timeout) = action.guidance(&context.bash);
            let definition = schema::definition(name, guidance, timeout, targets);
            (
                Tool {
                    name,
                    definition,
                    action,
                },
                guidance,
            )
        };

        if !matches!(guidance, ToolPrompt::Static("")) {
            prompt.track_entry(name, guidance);
        }

        tools.push(tool);
    }

    Ok((tools, prompt.build()))
}

fn custom_tool(
    context: &AgentBuildContext,
    build: &ToolBuildContext<'_>,
    name: &'static str,
) -> Result<(Tool, ToolPrompt), AgentBuildError> {
    let factory = context
        .runtime
        .custom_tool_registry()
        .get(name)
        .ok_or_else(|| AgentBuildError::UnknownCustomTool { name: name.into() })?;
    let tool = factory
        .create(build)
        .map_err(|source| AgentBuildError::CustomToolCreateFailed {
            name: name.into(),
            source,
        })?;
    let definition = tool.definition();
    for actual in [tool.name(), &definition.name] {
        if actual != name {
            return Err(AgentBuildError::CustomToolNameMismatch {
                catalog_name: name.into(),
                actual_name: actual.into(),
            });
        }
    }

    let guidance = tool.context();
    Ok((
        Tool {
            name,
            definition,
            action: Action::Custom(tool),
        },
        guidance,
    ))
}

fn builtin(
    context: &AgentBuildContext,
    config: &AgentConfig,
    build: &ToolBuildContext<'_>,
    kind: Kind,
    name: &'static str,
) -> ToolResult<Action> {
    let resolver = || file_resolver(build, config, name);
    let settings = &config.tool_settings;
    Ok(match kind {
        Kind::Read => {
            let s = &settings.read;
            let read = ReadSettings::new()
                .with_limits(s.limit, s.limit)?
                .with_max_line_length(s.max_line_length)?
                .with_line_numbers(s.line_numbers);
            Action::Read(resolver()?, read)
        }
        Kind::Write => Action::Write(resolver()?),
        Kind::Edit => Action::Edit(resolver()?),
        Kind::Glob => Action::Glob(
            resolver()?,
            GlobSettings::new().with_limit(settings.glob.limit)?,
        ),
        Kind::Grep => {
            let s = &settings.grep;
            let format = GrepFormattingSettings::new()
                .with_max_line_length(s.max_line_length)?
                .with_line_numbers(s.line_numbers);
            Action::Grep(
                resolver()?,
                GrepSettings::new().with_max_limit(s.limit)?,
                format,
            )
        }
        Kind::Bash => {
            let s = &settings.bash;
            if s.timeout_ms == 0 || s.timeout_ms > s.max_timeout_ms {
                return Err(ToolError::validation_for(
                    "timeout_ms",
                    "expected 1..=max_timeout_ms",
                ));
            }

            let workdir = matches!(context.bash, BashExecutionMode::Host)
                .then(|| build.workspace_root().into());
            Action::Bash(
                s.clone(),
                context.runtime.permission_ruleset(&config.name),
                workdir,
            )
        }
        #[cfg(feature = "webfetch")]
        Kind::WebFetch => {
            let s = &settings.webfetch;
            Action::WebFetch(
                WebFetchSettings::new()
                    .with_timeouts(s.timeout_ms, s.max_timeout_ms)?
                    .with_max_response_size(s.max_response_size)?,
            )
        }
        Kind::Task => Action::Task,
        _ => return Err(ToolError::validation("unsupported tool kind")),
    })
}

fn file_resolver(
    build: &ToolBuildContext<'_>,
    config: &AgentConfig,
    name: &str,
) -> ToolResult<FileToolResolver> {
    let rules = match build.permission {
        Some(rules)
            if rules
                .iter()
                .any(|rule| rule.permission_is_wildcard() && rule.matches_permission(name)) =>
        {
            rules
        }
        _ => return build_resolver_for_tool(build, &config.permission, name),
    };

    // A wildcard like `r*` can add a path restriction after `read: allow`.
    // Keep the tool rules in order, and let the file resolver check the paths.
    let mut paths = indexmap::IndexMap::new();
    let mut previous = None;
    for rule in rules.iter() {
        let key = rule.permission();
        if previous == Some(key) || !rule.matches_permission(name) {
            continue;
        }

        previous = Some(key);
        match &config.permission[key] {
            PermissionRule::Action(action) => {
                // A plain allow or deny replaces all earlier workspace rules.
                paths.clear();
                paths.insert("**".to_owned(), *action);
            }
            PermissionRule::Pattern(patterns) => {
                for (pattern, action) in patterns {
                    // Repeated patterns must move to their new position.
                    paths.shift_remove(pattern);
                    paths.insert(pattern.clone(), *action);
                }
            }
        }
    }

    let combined = indexmap::IndexMap::from([(name.to_owned(), PermissionRule::Pattern(paths))]);
    build_resolver_for_tool(build, &combined, name)
}

#[cfg(test)]
mod tests {
    use crate::test_helpers::{runtime, scripted};
    use crate::{
        AgentBuildError,
        mock::{MockModel, tool_then_text, two_tools_then_text},
    };
    use reloaded_code_agents::{AgentCatalog, AgentDefaults, AgentLoader, AgentRuntimeBuilder};
    use reloaded_code_core::{
        CustomTool, CustomToolDefinition, CustomToolFuture, ToolBuildContext, ToolCatalogEntry,
        ToolCatalogKind, ToolFactory, ToolOutput, ToolResult, ToolRunContext,
        context::{ToolContext, ToolPrompt},
    };
    use serde_json::json;
    use std::sync::Arc;

    // ── Custom tools ──────────────────────────────────────────────────────────────

    struct Echo(&'static str);

    impl ToolContext for Echo {
        fn name(&self) -> &'static str {
            "echo"
        }
        fn context(&self) -> ToolPrompt {
            ToolPrompt::Static("Echo the test input.")
        }
    }

    impl ToolFactory for Echo {
        fn create(&self, _ctx: &ToolBuildContext<'_>) -> ToolResult<Arc<dyn CustomTool>> {
            Ok(Arc::new(Echo(self.0)))
        }
    }

    impl CustomTool for Echo {
        fn definition(&self) -> CustomToolDefinition {
            CustomToolDefinition::new(self.0, "echo")
        }
        fn call<'a>(
            &'a self,
            ctx: ToolRunContext<'a>,
            _args: serde_json::Value,
        ) -> CustomToolFuture<'a> {
            Box::pin(async move {
                assert!(ctx.run_id().is_some());
                assert_eq!(ctx.model_name(), Some("team/model"));
                Ok(ToolOutput::new(ctx.tool_call_id().unwrap()))
            })
        }
    }

    // ── Tool construction ────────────────────────────────────────────────────────

    #[test]
    fn build_should_match_webfetch_schema_and_guidance_to_feature() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let runtime = runtime("  read: allow\n  webfetch: allow");
        let build = scripted(root.path(), runtime, MockModel::echo());

        // Act
        let agent = build.build("agent").unwrap();

        // Assert
        assert!(agent.tools().any(|tool| tool.name == "read"));
        assert_eq!(
            agent.tools().any(|tool| tool.name == "webfetch"),
            cfg!(feature = "webfetch")
        );
        assert_eq!(
            agent.system.contains("## `Webfetch` Tool"),
            cfg!(feature = "webfetch")
        );
    }

    #[test]
    fn build_should_reject_an_alias_for_a_denied_tool() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let runtime = runtime("  read: allow\n  write: deny")
            .tools(vec![ToolCatalogEntry::new("read", ToolCatalogKind::Write)]); // <- mismatched kind
        let build = scripted(root.path(), runtime, MockModel::echo());

        // Act
        let result = build.build("agent"); // <- validate before attachment

        // Assert
        assert!(matches!(
            result,
            Err(AgentBuildError::UnsupportedToolKind { .. })
        )); // <- denied
    }

    #[test]
    fn build_should_reject_mismatched_custom_schema_name() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let runtime = custom_runtime().custom_tool(Echo("other")); // <- mismatched name
        let build = scripted(root.path(), runtime, MockModel::echo());

        // Act
        let result = build.build("agent"); // <- validate name

        // Assert
        assert!(matches!(
            result,
            Err(AgentBuildError::CustomToolNameMismatch { .. })
        )); // <- rejected
    }

    #[tokio::test]
    async fn run_should_check_command_rules_after_attachment() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let runtime = runtime("  bash:\n    '*': allow\n    'echo *': deny");
        let script = tool_then_text("bash", json!({"command":"echo blocked"}), "result"); // <- denied command
        let agent = scripted(root.path(), runtime, script)
            .build("agent")
            .unwrap();

        // Act
        let answer = agent.run("test").await.unwrap(); // <- check actual command

        // Assert
        assert!(
            answer.content.contains("permission denied"),
            "{}",
            answer.content
        ); // <- blocked
    }

    // ── Files and permissions ─────────────────────────────────────────────────────

    #[tokio::test]
    async fn run_should_keep_file_operations_inside_the_workspace() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let script = two_tools_then_text(
            ("write", json!({"file_path":"source", "content":"original"})),
            (
                "edit",
                json!({"file_path":"../outside", "old_string":"before", "new_string":"after"}),
            ), // <- escape
            "done",
        );
        std::fs::write(root.path().join("outside"), "before").unwrap();
        let agent = scripted(&workspace, runtime("  write: allow\n  edit: allow"), script)
            .build("agent")
            .unwrap();

        // Act
        let result = agent.run("edit").await.unwrap(); // <- resolver rejects the edit

        // Assert
        assert_eq!(
            std::fs::read_to_string(workspace.join("source")).unwrap(),
            "original"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("outside")).unwrap(),
            "before"
        ); // <- unchanged
        assert!(result.content.contains("outside"));
    }

    #[tokio::test]
    async fn run_should_pass_identity_to_custom_tool() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let script = tool_then_text("echo", json!({}), "done");
        let build = scripted(
            root.path(),
            custom_runtime().custom_tool(Echo("echo")),
            script,
        );

        // Act
        let agent = build.build("agent").unwrap();
        let answer = agent.run("call").await.unwrap();

        // Assert
        assert!(agent.system.contains("Echo the test input."));
        assert_eq!(answer.content, "done\n\ncall_mock_1");
    }

    fn custom_runtime() -> AgentRuntimeBuilder {
        runtime("  echo: allow").tools(vec![ToolCatalogEntry::new("echo", ToolCatalogKind::Custom)])
    }

    // ── Delegation ────────────────────────────────────────────────────────────────

    #[rstest::rstest]
    #[case::allowed("reader", "\"summary\"")]
    #[case::primary("agent", "permission denied")] // <- allowed by name but not by mode
    #[case::denied("other", "permission denied")] // <- policy excludes target
    #[tokio::test]
    async fn task_should_check_target_and_mode(#[case] target: &str, #[case] expected: &str) {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let runtime = delegation();
        let args = json!({"subagent_type":target, "description":"test", "prompt":"ask"}); // <- selected target
        let build = scripted(root.path(), runtime, tool_then_text("task", args, "answer"));
        let agent = build.build("agent").unwrap();

        // Act
        let result = agent.run("ask").await.unwrap(); // <- validate and delegate

        // Assert
        assert!(result.content.contains(expected), "{}", result.content); // <- outcome
    }

    // Hitting the depth limit hides task but keeps the other tools.
    #[test]
    fn build_should_keep_read_at_depth_limit() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let build = scripted(root.path(), delegation(), MockModel::echo());

        // Act
        let child = build.build_at_depth("reader", 1).unwrap();

        // Assert
        assert_eq!(
            child.tools().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["read"]
        );
    }

    // Only `task` can start an agent with mode `subagent`.
    #[test]
    fn build_should_refuse_subagent_as_root() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let build = scripted(root.path(), delegation(), MockModel::echo());

        // Act
        let result = build.build("reader"); // <- subagent

        // Assert
        assert!(matches!(result, Err(AgentBuildError::SubagentOnly { .. }))); // <- rejected
    }

    // A rule for a tool name can narrow or restore access to an individual path.
    #[rstest::rstest]
    #[case::deny_last("  read: allow\n  'r*':\n    'private/**': deny", false)]
    #[case::allow_last("  'r*':\n    'private/**': deny\n  read: allow", true)]
    #[tokio::test]
    async fn read_should_follow_rule_order(#[case] rules: &str, #[case] private: bool) {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("private")).unwrap();
        std::fs::write(root.path().join("private/data.txt"), "hidden value").unwrap();
        std::fs::write(root.path().join("public.txt"), "public value").unwrap();
        let script = two_tools_then_text(
            ("read", json!({"file_path":"public.txt"})),
            ("read", json!({"file_path":"private/data.txt"})),
            "result",
        );
        let agent = scripted(root.path(), runtime(rules), script)
            .build("agent")
            .unwrap();

        // Act
        let answer = agent.run("read").await.unwrap();

        // Assert
        assert!(answer.content.contains("public value"));
        assert_eq!(
            answer.content.contains("hidden value"),
            private,
            "{}",
            answer.content
        );
    }

    // Searching the parent directory must not reveal a denied file.
    #[tokio::test]
    async fn searches_should_apply_wildcard_denials_to_each_file() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("private")).unwrap();
        std::fs::write(root.path().join("private/secret.txt"), "hit hidden").unwrap();
        std::fs::write(root.path().join("public.txt"), "hit public").unwrap();
        let rules = "  grep: allow\n  glob: allow\n  'g*':\n    'private/**': deny";
        let script = two_tools_then_text(
            ("glob", json!({"path":".", "pattern":"**/*.txt"})),
            ("grep", json!({"path":".", "pattern":"hit"})),
            "result",
        );
        let agent = scripted(root.path(), runtime(rules), script)
            .build("agent")
            .unwrap();

        // Act
        let answer = agent.run("search").await.unwrap();

        // Assert
        assert_eq!(answer.content.matches("public.txt").count(), 2);
        assert!(answer.content.contains("hit public"));
        assert!(!answer.content.contains("secret.txt"));
        assert!(!answer.content.contains("hit hidden"));
    }

    fn delegation() -> AgentRuntimeBuilder {
        let mut agents = AgentCatalog::new();
        let loader = AgentLoader::new();
        let main = "---\nmode: primary\ndescription: Main\npermission:\n  task:\n    '*': deny\n    reader: allow\n    agent: allow\n---\nDelegate.";
        let child = "---\nmode: subagent\ndescription: Helper\npermission:\n  task: allow\n  read: allow\n---\nRead.";
        loader.add_from_str(&mut agents, main, "agent").unwrap();
        loader.add_from_str(&mut agents, child, "reader").unwrap();
        loader.add_from_str(&mut agents, child, "other").unwrap();
        AgentRuntimeBuilder::new()
            .catalog(agents)
            .max_task_depth(1)
            .defaults(AgentDefaults::with_model("fixture/team/model"))
    }
}
