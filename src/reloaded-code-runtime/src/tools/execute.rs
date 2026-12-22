//! Runs the tools an agent can use and applies its tool hooks.

use super::{Action, Tool};
use crate::Agent;
use reloaded_code_core::tools::*;
use reloaded_code_core::{
    ToolCallContext, ToolError, ToolExecutor, ToolHookFuture, ToolOutput, ToolRequest, ToolResult,
    ToolRunContext,
};
use serde::Serialize;
use serde_json::Value;
use std::sync::OnceLock;
use tokio::sync::Semaphore;

// A search can outlive its caller. Count it until it finishes.
static SEARCH_SLOTS: Semaphore = Semaphore::const_new(4);

struct Invocation<'a> {
    partial: Option<OnceLock<PartialSearch>>,
    agent: &'a Agent,
    action: &'a Action,
    call_id: &'a str,
}

enum SearchOutput {
    Complete(ToolOutput),
    Partial(PartialSearch),
}

#[derive(Serialize)]
struct PartialSearch {
    content: String,
    truncated: bool,
    partial: bool,
    errors: Vec<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    match_count: Option<usize>,
}

impl Invocation<'_> {
    async fn execute_inner(
        &self,
        ctx: &ToolCallContext<'_>,
        args: Value,
    ) -> ToolResult<ToolOutput> {
        let context = &self.agent.context;
        Ok(match self.action {
            Action::Read(r, s) => read_file(r, ReadRequest::parse(args)?, s).await?,
            Action::Write(r) => write_file(r, WriteRequest::parse(args)?, &WriteSettings::new())
                .await?
                .into(),
            Action::Edit(r) => edit_file(r, EditRequest::parse(args)?, &EditSettings::new())
                .await?
                .into(),
            Action::Glob(r, s) => {
                let request = GlobRequest::parse(args)?;
                let (resolver, settings) = (r.clone(), s.clone());
                let result = search(move || {
                    let output = glob_files(&resolver, request, &settings)?;
                    Ok(glob_output(output))
                })
                .await?;
                self.search_output(result)?
            }
            Action::Grep(r, s, f) => {
                let request = GrepRequest::parse(args)?;
                let (resolver, settings, format) = (r.clone(), s.clone(), *f);
                let result = search(move || {
                    let output = grep_for_display(&resolver, request, &settings, format)?;
                    Ok(grep_output(output, format))
                })
                .await?;
                self.search_output(result)?
            }
            Action::Bash(s, permission, workdir) => {
                let settings = BashSettings {
                    default_timeout_ms: s.timeout_ms,
                    max_timeout_ms: s.max_timeout_ms,
                    default_workdir: workdir.as_deref(),
                    permission: permission.as_deref(),
                };
                execute_command(&context.bash, BashRequest::parse(args)?, settings)
                    .await?
                    .into()
            }
            #[cfg(feature = "webfetch")]
            Action::WebFetch(s) => {
                let request = WebFetchRequest::parse(args)?;
                let client = context
                    .web
                    .get_or_init(|| reqwest::Client::builder().build())
                    .as_ref()
                    .map_err(|e| ToolError::Http(format!("webfetch client setup failed: {e}")))?;
                fetch_url(client, request, *s).await?.into()
            }
            Action::Task => self.delegate(serde_json::from_value(args)?).await?,
            Action::Custom(tool) => {
                let run = ToolRunContext::new()
                    .with_run_id(ctx.run_id)
                    .with_model_name(self.agent.selection.model())
                    .with_tool_call_id(self.call_id);
                tool.call(run, args).await?
            }
        })
    }

    fn search_output(&self, result: SearchOutput) -> ToolResult<ToolOutput> {
        let partial = match result {
            SearchOutput::Complete(output) => return Ok(output),
            SearchOutput::Partial(partial) => partial,
        };

        // A file may appear only in the errors. Let hooks see it too.
        let saved = match &self.partial {
            Some(saved) if partial.truncated => saved,
            _ => return Ok(serde_json::to_string(&partial)?.into()),
        };

        // For truncated results, hooks get the text and the truncation flag.
        let output = ToolOutput {
            content: partial.content.clone(),
            truncated: partial.truncated,
        };
        let _ = saved.set(partial);
        Ok(output)
    }

    async fn delegate(&self, input: TaskInput) -> ToolResult<ToolOutput> {
        let agent = self.agent;
        let runtime = &agent.context.runtime;
        if !runtime.task_settings().allows_delegation(agent.depth)
            || !runtime.can_delegate_to(&agent.name, &input.subagent_type)
        {
            return Err(ToolError::PermissionDenied {
                tool: "task",
                subject: input.subagent_type,
            });
        }

        let child = agent
            .context
            .build_at_depth(&input.subagent_type, agent.depth + 1)
            .map_err(|e| ToolError::Execution(format!("failed to build delegated agent: {e}")))?;
        let answer = child.run(input.prompt).await?;
        Ok(ToolOutput::new(serde_json::to_string(&TaskOutput::new(
            answer.content,
        ))?))
    }
}

impl ToolExecutor for Invocation<'_> {
    fn execute<'a>(&'a self, ctx: &'a ToolCallContext<'a>, req: ToolRequest) -> ToolHookFuture<'a> {
        Box::pin(self.execute_inner(ctx, req.args))
    }
}

impl Tool {
    /// Runs the tool and its hooks with the same run ID.
    pub(crate) async fn invoke(
        &self,
        agent: &Agent,
        run_id: &str,
        call_id: &str,
        args: Value,
    ) -> ToolResult<ToolOutput> {
        let ctx = ToolCallContext {
            agent_name: &agent.name,
            tool_name: self.name,
            run_id,
        };
        let hooks = agent.context.runtime.hooks();
        let call = Invocation {
            partial: (!hooks.tool_hooks_is_empty()).then(OnceLock::new),
            agent,
            action: &self.action,
            call_id,
        };
        if hooks.tool_hooks_is_empty() {
            return call.execute_inner(&ctx, args).await;
        }

        let output = hooks
            .dispatch_tool(&ctx, ToolRequest { args }, &call)
            .await?;
        if let Some(partial) = call.partial.and_then(OnceLock::into_inner)
            && output.truncated == partial.truncated
            && output.content == partial.content
        {
            return Ok(serde_json::to_string(&partial)?.into());
        }

        Ok(output)
    }
}

fn glob_output(output: GlobOutput) -> SearchOutput {
    let content = if output.files.is_empty() {
        "No files found matching the pattern.".to_owned()
    } else {
        output.files.join("\n")
    };

    if output.partial {
        return SearchOutput::Partial(PartialSearch {
            content,
            partial: true,
            errors: output.errors,
            truncated: output.truncated,
            match_count: None,
        });
    }

    SearchOutput::Complete(ToolOutput {
        content,
        truncated: output.truncated,
    })
}

fn grep_output(output: GrepOutput, format: GrepFormattingSettings) -> SearchOutput {
    if output.partial {
        return SearchOutput::Partial(PartialSearch {
            content: output.format(format),
            partial: true,
            errors: output.errors,
            truncated: output.truncated,
            match_count: Some(output.match_count),
        });
    }

    if output.files.is_empty() {
        return SearchOutput::Complete("No matches found.".into());
    }

    SearchOutput::Complete(output.format(format).into())
}

async fn search(
    work: impl FnOnce() -> ToolResult<SearchOutput> + Send + 'static,
) -> ToolResult<SearchOutput> {
    let slot = SEARCH_SLOTS
        .acquire()
        .await
        .expect("search slots stay open");
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        work()
    })
    .await
    .map_err(|e| ToolError::Execution(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use crate::mock::tool_then_text;
    use crate::test_helpers::{runtime, scripted};
    #[cfg(unix)]
    use core::time::Duration;
    #[cfg(unix)]
    use futures_util::StreamExt;
    use reloaded_code_core::{ToolOutput, hooks::*};
    use serde_json::json;

    // Relative workspaces are valid even though the shell needs an absolute path.
    #[tokio::test]
    async fn bash_should_use_the_resolved_workspace() {
        // Arrange
        let dir = tempfile::tempdir_in(".").unwrap();
        let relative = std::path::Path::new(dir.path().file_name().unwrap());
        std::fs::write(dir.path().join("marker"), "inside the workspace").unwrap();
        let command = if cfg!(windows) {
            "type marker"
        } else {
            "cat marker"
        };

        let script = tool_then_text("bash", json!({"command":command}), "test");
        let build = scripted(relative, runtime("  bash: allow"), script);

        // Act
        let result = build.build("agent").unwrap().run("test").await.unwrap();

        // Assert
        assert!(
            result.content.contains("inside the workspace"),
            "{}",
            result.content
        );
    }

    // ── HTTP tool ─────────────────────────────────────────────────────────────────

    #[cfg(feature = "webfetch")]
    #[tokio::test]
    async fn webfetch_should_return_setup_failure_instead_of_panicking() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let script = tool_then_text("webfetch", json!({"url":"http://127.0.0.1:1"}), "test");
        let build = scripted(root.path(), runtime("  webfetch: allow"), script);
        let failure = reqwest::Client::builder().user_agent("\n").build(); // <- invalid header
        assert!(failure.is_err());
        build.web.set(failure).unwrap(); // <- cached setup failure

        // Act
        let result = build.build("agent").unwrap().run("test").await.unwrap(); // <- first use

        // Assert
        assert!(result.content.contains("webfetch client setup failed")); // <- tool feedback
    }

    #[cfg(feature = "webfetch")]
    #[tokio::test]
    async fn webfetch_should_use_supplied_client() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let server = crate::test_helpers::server::Server::start(vec!["example".into()]);
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("x-test", "fixture".parse().unwrap());
        let client = reqwest::Client::builder()
            .default_headers(headers)
            .build()
            .unwrap();
        let script = tool_then_text("webfetch", json!({"url":server.url}), "fetched");
        let build =
            scripted(root.path(), runtime("  webfetch: allow"), script).with_web_client(client);

        // Act
        let result = build.build("agent").unwrap().run("test").await.unwrap();

        // Assert
        assert!(result.content.contains("example"));
        let (headers, _) = server.request();
        assert!(headers.contains("x-test: fixture"));
    }

    // A dropped stream must stop the whole command, including the background writer.
    #[cfg(unix)]
    #[tokio::test]
    async fn stream_should_stop_a_running_command_on_drop() {
        // Arrange
        let root = tempfile::tempdir().unwrap();

        // The marker is due well before the timeout. Only cancellation can stop it.
        let command = "(echo output; echo ready > started; sleep 0.4; echo late > marker) & wait";
        let script = tool_then_text(
            "bash",
            json!({"command":command,"timeout_ms":10000}),
            "done",
        );
        let agent = scripted(root.path(), runtime("  bash: allow"), script)
            .build("agent")
            .unwrap();
        let mut events = agent.run_stream("start").await.unwrap();
        let started = root.path().join("started");
        let drive = async {
            while let Some(event) = events.next().await {
                event.unwrap();
            }
        };

        // Act
        tokio::select! {
            _ = drive => panic!("command ended before cancellation"),
            _ = async {
                while !started.exists() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            } => (),
            _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("command never started"),
        }
        drop(events);
        tokio::time::sleep(Duration::from_millis(800)).await;

        // Assert
        assert!(!root.path().join("marker").exists());
    }

    struct Inspect(bool);

    struct RedactFilename;

    impl ToolHook for RedactFilename {
        fn hook<'a>(
            &'a self,
            ctx: &'a ToolCallContext<'a>,
            req: ToolRequest,
            original: ToolOriginal<'a>,
        ) -> ToolHookFuture<'a> {
            Box::pin(async move {
                let mut output = original.call(ctx, req).await?;
                output.content = output.content.replace("private-name.txt", "[hidden]");
                Ok(output)
            })
        }
    }

    // The invalid line puts the filename in the errors but not in the matches.
    #[tokio::test]
    async fn grep_should_let_hooks_hide_filenames_in_errors() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("private-name.txt"), b"hit\xff\n").unwrap();
        let agent = |hooks| {
            scripted(
                root.path(),
                runtime("  grep: allow").hooks(hooks),
                tool_then_text("grep", json!({"path":".","pattern":"hit"}), "done"),
            )
            .build("agent")
            .unwrap()
        };

        // Act
        let plain = agent(HookSet::default()).run("search").await.unwrap();
        let hooks = HookSet::builder().tool_hook(RedactFilename).build();
        let redacted = agent(hooks).run("search").await.unwrap();

        // Assert
        assert!(plain.content.contains("private-name.txt"));
        assert!(!redacted.content.contains("private-name.txt"));
        let output: serde_json::Value =
            serde_json::from_str(redacted.content.strip_prefix("done\n\n").unwrap()).unwrap();
        assert_eq!(output["match_count"], 0);
        assert_eq!(output["truncated"], false);
        assert!(output["errors"][0].as_str().unwrap().contains("[hidden]"));
    }

    impl ToolHook for Inspect {
        fn hook<'a>(
            &'a self,
            ctx: &'a ToolCallContext<'a>,
            req: ToolRequest,
            original: ToolOriginal<'a>,
        ) -> ToolHookFuture<'a> {
            Box::pin(async move {
                let output = original.call(ctx, req).await?;
                assert!(output.truncated);
                assert!(output.content.starts_with("Found 1 matches"));
                if self.0 {
                    return Ok(ToolOutput::new("replacement"));
                }

                Ok(output)
            })
        }
    }

    // An observing hook must not lose the count or hide file errors.
    #[tokio::test]
    async fn grep_should_keep_partial_results_until_a_hook_rewrites_them() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("source"), b"hit\nhit\nhit\xff\n").unwrap(); // <- invalid UTF-8 after two matches
        let agent = |hooks| {
            scripted(
                root.path(),
                runtime("  grep: allow").hooks(hooks),
                tool_then_text(
                    "grep",
                    json!({"path":".","pattern":"hit","limit":1}),
                    "done",
                ),
            )
            .build("agent")
            .unwrap()
        };

        // Act
        let plain = agent(HookSet::default()).run("search").await.unwrap();
        let observed = agent(HookSet::builder().tool_hook(Inspect(false)).build())
            .run("search")
            .await
            .unwrap();
        let replaced = agent(HookSet::builder().tool_hook(Inspect(true)).build())
            .run("search")
            .await
            .unwrap();

        // Assert
        assert_eq!(plain.content, observed.content);
        let output: serde_json::Value =
            serde_json::from_str(plain.content.strip_prefix("done\n\n").unwrap()).unwrap();
        assert_eq!(output["truncated"], true);
        assert_eq!(output["partial"], true);
        assert_eq!(output["match_count"], 1);
        assert_eq!(output["errors"].as_array().unwrap().len(), 1);
        assert_eq!(replaced.content, "done\n\nreplacement");
    }
}
