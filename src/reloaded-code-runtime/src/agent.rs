//! Runs an agent until it answers or reaches its request limit.

use crate::{
    AgentBuildContext, Prompt, RunEvent, RunOutput,
    prompt::Input,
    provider::{Call, Model, Request, Turn, invalid},
    tools::Tool,
};
use core::{
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering},
};
use futures_util::{Stream, StreamExt};
use reloaded_code_agents::ResolvedModel;
use reloaded_code_core::hooks::*;
use reloaded_code_core::{CustomToolDefinition, ToolError, ToolResult};

const MAX_REQUESTS: u32 = 50;
static NEXT_RUN: AtomicU64 = AtomicU64::new(1);

enum Frame {
    Event(RunEvent),
    Answer(RunOutput),
}

struct Run<'a> {
    agent: &'a Agent,
    prompt: Prompt,
    id: String,
}

/// Events from one run.
/// Dropping the stream stops further requests.
pub type RunStream<'a> = Pin<Box<dyn Stream<Item = ToolResult<RunEvent>> + Send + 'a>>;

/// Reusable agent built by [`AgentBuildContext`].
pub struct Agent {
    pub(crate) context: AgentBuildContext,
    pub(crate) name: Box<str>,
    pub(crate) depth: u8,
    pub(crate) selection: ResolvedModel,
    pub(crate) model: Model,
    pub(crate) tools: Vec<Tool>,
    pub(crate) system: String,

    #[cfg(any(
        feature = "openai-completions",
        feature = "openai-responses",
        feature = "anthropic"
    ))]
    pub(crate) temperature: Option<f32>,

    #[cfg(any(
        feature = "openai-completions",
        feature = "openai-responses",
        feature = "anthropic"
    ))]
    pub(crate) top_p: Option<f32>,
}

impl<'a> Run<'a> {
    fn new(agent: &'a Agent, prompt: Prompt) -> Self {
        Self {
            agent,
            prompt,
            id: NEXT_RUN.fetch_add(1, Ordering::Relaxed).to_string(),
        }
    }

    fn context(&self) -> HookRunContext<'_> {
        HookRunContext {
            agent_name: &self.agent.name,
            model_name: self.agent.selection.model(),
            run_id: &self.id,
        }
    }

    fn drive(
        &self,
        config: RunConfig,
        streaming: bool,
    ) -> impl Stream<Item = ToolResult<Frame>> + Send {
        async_stream::try_stream! {
            let agent = self.agent;
            let prompt = self.prompt.configured(&config);
            let mut history = Vec::new();
            let mut remaining = agent.context.max_tool_bytes;
            let mut usage = RunUsage::default();
            if streaming {
                yield Frame::Event(RunEvent::RunStart { run_id: self.id.clone() });
            }

            for step in 0..MAX_REQUESTS {
                if streaming {
                    yield Frame::Event(RunEvent::StepStart { step });
                }

                let mut turn = Turn::new(streaming);
                {
                    let request = Request { agent, prompt: &prompt, history: &history, config: &config };
                    let mut source = request.send().await?;
                    while let Some(event) = source.next(&mut turn).await? {
                        if streaming {
                            yield Frame::Event(event);
                        }
                    }
                }

                let arguments = turn.validate()?;
                usage.prompt_tokens = usage.prompt_tokens.saturating_add(turn.usage.prompt_tokens);
                usage.completion_tokens = usage.completion_tokens
                    .saturating_add(turn.usage.completion_tokens);
                if streaming {
                    for call in &turn.calls {
                        yield Frame::Event(RunEvent::ToolCallStart {
                            tool_name: call.name.clone(),
                            tool_call_id: Some(call.id.clone()),
                        });
                        yield Frame::Event(RunEvent::ToolCallDelta {
                            delta: call.arguments.clone(),
                            tool_call_id: Some(call.id.clone()),
                        });
                        yield Frame::Event(RunEvent::ToolCallComplete {
                            tool_name: call.name.clone(),
                            tool_call_id: Some(call.id.clone()),
                        });
                    }

                    yield Frame::Event(RunEvent::StepEnd { step });
                }

                if turn.calls.is_empty() {
                    if streaming {
                        yield Frame::Event(RunEvent::OutputReady);
                        history.push(turn);
                        let messages = transcript(&agent.system, &prompt, history);
                        yield Frame::Event(RunEvent::RunComplete { run_id: self.id.clone(), messages });
                    } else {
                        yield Frame::Answer(RunOutput {
                            content: turn.text,
                            usage,
                            reason: EndReason::Completed,
                        });
                    }

                    return;
                }

                // Leave one request for the model to read the tool results.
                if step + 1 == MAX_REQUESTS {
                    break;
                }

                for (call, args) in turn.calls.iter_mut().zip(arguments) {
                    if remaining == 0 {
                        Err(invalid("tool output limit reached"))?;
                    }

                    self.execute_tool(call, args).await;
                    let left = remaining.checked_sub(call.output.len());

                    // The tool has already run, even if its result won't fit.
                    if streaming {
                        yield Frame::Event(RunEvent::ToolExecuted {
                            tool_name: call.name.clone(),
                            tool_call_id: Some(call.id.clone()),
                            success: !call.failed,
                            error: (call.failed && left.is_some()).then(|| call.output.clone()),
                        });
                    }

                    remaining = left.ok_or_else(|| invalid("tool output limit exceeded"))?;
                    if agent.context.max_tool_bytes != usize::MAX {
                        compact_output(&mut call.output);
                    }
                }

                history.push(turn);
            }

            Err(invalid("model request limit reached"))?;
        }
    }

    async fn execute_tool(&self, call: &mut Call, args: serde_json::Value) {
        let result = match self.agent.tools.iter().find(|t| t.name == call.name) {
            Some(tool) => tool.invoke(self.agent, &self.id, &call.id, args).await,
            None => Err(ToolError::validation(format!(
                "unavailable tool `{}`",
                call.name
            ))),
        };

        call.output = match result {
            Ok(output) if output.truncated => {
                serde_json::to_string(&output).expect("text is serializable")
            }
            Ok(output) => output.content,
            Err(error) => {
                call.failed = true;
                error.to_string()
            }
        };
    }
}

impl Agent {
    /// Lists tool definitions in prompt order.
    ///
    /// # Returns
    ///
    /// The definitions this agent can call.
    pub fn tools(&self) -> impl ExactSizeIterator<Item = &CustomToolDefinition> {
        self.tools.iter().map(|tool| &tool.definition)
    }

    /// Runs a prompt through the config, run and tool hooks.
    ///
    /// # Arguments
    ///
    /// - `prompt`: text or a mix of text and images.
    ///
    /// # Returns
    ///
    /// Final answer, end reason and reported usage across model requests.
    ///
    /// # Errors
    ///
    /// A config hook, run hook or model fails, the reply ends early, or the run
    /// hits a limit.
    ///
    /// # Remarks
    ///
    /// Tool and tool hook errors go back to the model as tool results.
    /// The model can try another call.
    ///
    /// Each run allows up to 50 requests.
    /// See [`AgentBuildContext::with_byte_limits`] for optional size limits.
    pub async fn run(&self, prompt: impl Into<Prompt>) -> ToolResult<RunOutput> {
        let run = Run::new(self, prompt.into());
        self.context
            .runtime
            .hooks()
            .dispatch_run(&run.context(), RunConfig::default(), &run)
            .await
    }

    /// Streams a run through config, event and tool hooks.
    ///
    /// # Arguments
    ///
    /// - `prompt`: text or a mix of text and images.
    ///
    /// # Returns
    ///
    /// Events ending with [`RunEvent::RunComplete`] unless a hook suppresses it.
    /// Wait for the stream to finish before treating the answer as complete.
    ///
    /// # Errors
    ///
    /// - A config hook can stop the run before it starts.
    /// - A model error or a limit ends the stream with an error.
    /// - An event hook error ends the stream with [`ToolError::Execution`].
    ///
    /// # Remarks
    ///
    /// As in [`Self::run`], the model receives tool and tool hook errors.
    /// Hiding an event doesn't cancel the tool call.
    pub async fn run_stream(&self, prompt: impl Into<Prompt>) -> ToolResult<RunStream<'_>> {
        let run = Run::new(self, prompt.into());
        let hooks = self.context.runtime.hooks();
        let config = hooks
            .dispatch_run_config(&run.context(), RunConfig::default())
            .await?;
        let ctx = RunEventContext {
            agent_name: &self.name,
            model_name: self.selection.model(),
        };
        Ok(Box::pin(async_stream::stream! {
            let mut frames = core::pin::pin!(run.drive(config, true));
            while let Some(frame) = frames.next().await {
                let (event, failure) = match frame {
                    Ok(Frame::Answer(_)) => break,
                    Err(error) => (RunEvent::Error { message: error.to_string() }, Some(error)),
                    Ok(Frame::Event(event)) => (event, None),
                };
                match hooks.dispatch_run_event(&ctx, event) {
                    Ok(Some(event)) => yield Ok(event),
                    Ok(None) => (),
                    Err(e) => {
                        yield Err(invalid(format!("run event hook error: {e}")));
                        break;
                    }
                }

                if let Some(error) = failure {
                    yield Err(error);
                    break;
                }
            }
        }))
    }
}

impl RunExecutor for Run<'_> {
    fn execute<'a>(&'a self, _ctx: &'a HookRunContext<'a>, config: RunConfig) -> RunHookFuture<'a> {
        Box::pin(async move {
            let mut frames = core::pin::pin!(self.drive(config, false));
            while let Some(frame) = frames.next().await {
                if let Frame::Answer(answer) = frame? {
                    return Ok(answer);
                }
            }

            Err(invalid("run ended without an answer"))
        })
    }
}

// A hook can shorten a large result without releasing its original buffer.
fn compact_output(output: &mut String) {
    if output.capacity() > output.len().saturating_mul(2) {
        output.shrink_to_fit();
    }
}

fn transcript(system: &str, prompt: &Input<'_>, history: Vec<Turn>) -> Vec<RunMessage> {
    let mut messages = Vec::with_capacity(history.len() * 2 + 2);
    let message = |role, text| RunMessage {
        role,
        text,
        tool_calls: Vec::new(),
        tool_result: None,
    };
    if !system.is_empty() {
        messages.push(message(RunMessageRole::System, Some(system.to_owned())));
    }

    messages.push(message(RunMessageRole::User, Some(prompt.audit_text())));
    for turn in history {
        let index = messages.len();
        let text = (!turn.text.is_empty()).then_some(turn.text);
        messages.push(message(RunMessageRole::Assistant, text));
        for call in turn.calls {
            messages[index].tool_calls.push(RunToolCallSummary {
                tool_name: call.name,
                tool_call_id: Some(call.id.clone()),
                arguments_json: Some(call.arguments),
            });
            let mut result = message(RunMessageRole::Tool, None);
            result.tool_result = Some(RunToolResultSummary {
                tool_call_id: Some(call.id),
                output: call.output,
            });
            messages.push(result);
        }
    }

    messages
}

#[cfg(test)]
mod tests {
    use super::Agent;
    use crate::test_helpers::{runtime, scripted};
    use crate::{
        Part, Prompt,
        mock::{MockModel, tool_then_text},
    };
    use futures_util::{StreamExt, TryStreamExt};
    use reloaded_code_core::{ToolError, hooks::*};
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    struct Fail;

    struct Replace;

    struct Trace(Arc<Mutex<String>>);

    impl RunEventHook for Fail {
        fn hook(&self, _ctx: &RunEventContext<'_>, event: RunEvent) -> RunEventHookResult {
            match event {
                RunEvent::ToolCallComplete { .. } => Err(ToolError::Execution("blocked".into())),
                _ => Ok(Some(event)),
            }
        }
    }

    impl RunHook for Replace {
        fn hook<'a>(
            &'a self,
            _ctx: &'a HookRunContext<'a>,
            config: &'a RunConfig,
            _original: RunOriginal<'a>,
        ) -> RunHookFuture<'a> {
            Box::pin(async move {
                assert_eq!(config.system_prompt.as_deref(), Some("config"));
                Ok(RunOutput {
                    content: "blocked".into(),
                    reason: EndReason::Stopped,
                    usage: RunUsage::default(),
                })
            })
        }
    }

    impl RunEventHook for Replace {
        fn hook(&self, ctx: &RunEventContext<'_>, event: RunEvent) -> RunEventHookResult {
            assert_eq!(ctx.model_name, "team/model");
            match event {
                RunEvent::TextDelta { text } => Ok(Some(RunEvent::TextDelta {
                    text: text.to_uppercase(),
                })),
                RunEvent::OutputReady => Ok(None),
                _ => Ok(Some(event)),
            }
        }
    }

    impl RunConfigHook for Trace {
        fn configure<'a>(
            &'a self,
            ctx: &'a HookRunContext<'a>,
            config: &'a mut RunConfig,
        ) -> RunConfigHookFuture<'a> {
            Box::pin(async move {
                assert_eq!(ctx.agent_name, "agent");
                assert_eq!(ctx.model_name, "team/model");
                *self.0.lock().unwrap() = ctx.run_id.into();
                config.system_prompt = Some("config".into());
                config.preamble_messages.push(PreambleMessage {
                    role: PreambleRole::User,
                    content: "extra".into(),
                });
                Ok(())
            })
        }
    }

    impl ToolHook for Trace {
        fn hook<'a>(
            &'a self,
            ctx: &'a ToolCallContext<'a>,
            mut req: ToolRequest,
            original: ToolOriginal<'a>,
        ) -> ToolHookFuture<'a> {
            Box::pin(async move {
                assert_eq!(ctx.run_id, *self.0.lock().unwrap());
                req.args["file_path"] = "allowed".into();
                let mut out = original.call(ctx, req).await?;
                out.content = out.content.replace("secret", "redacted");
                Ok(out)
            })
        }
    }

    // ── Run and event hooks ───────────────────────────────────────────────────────

    #[tokio::test]
    async fn hooks_should_respect_run_modes_and_keep_the_original_transcript() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let hooks = HookSet::builder()
            .run_config_hook(Trace(Arc::default()))
            .run_hook(Replace)
            .run_event_hook(Replace)
            .build();
        let agent = scripted(
            root.path(),
            runtime("  read: allow").hooks(hooks),
            MockModel::echo(),
        )
        .build("agent")
        .unwrap();

        // Act
        let answer = agent.run("hello").await.unwrap();
        let events = successful_run(&agent, "hello").await;

        // Assert
        assert_eq!(answer.content, "blocked");
        assert_eq!(answer.reason, EndReason::Stopped);
        assert!(!events.contains(&RunEvent::OutputReady));
        let text: String = events
            .iter()
            .filter_map(|event| match event {
                RunEvent::TextDelta { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "CONFIG\n\n[USER] EXTRA\n\nHELLO");
        let (_, messages) = completion(&events);

        assert_eq!(
            messages.last().unwrap().text.as_deref(),
            Some("config\n\n[User] extra\n\nhello")
        );
    }

    #[tokio::test]
    async fn stream_should_stop_before_write_when_event_hook_fails() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let hooks = HookSet::builder().run_event_hook(Fail).build(); // <- arguments ready, before execution
        let script = tool_then_text(
            "write",
            json!({"file_path":"new", "content":"test"}),
            "done",
        );
        let agent = scripted(root.path(), runtime("  write: allow").hooks(hooks), script)
            .build("agent")
            .unwrap();

        // Act
        let events: Vec<_> = agent.run_stream("write").await.unwrap().collect().await; // <- hook failure

        // Assert
        assert!(
            events
                .last()
                .unwrap()
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("run event hook error")
        ); // <- terminal
        assert!(!root.path().join("new").exists());
    }

    // ── Tool hooks ────────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn tool_should_share_run_id_and_record_rewritten_output() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("allowed"), "secret").unwrap();
        let id = Arc::new(Mutex::new(String::new()));
        let hooks = HookSet::builder()
            .run_config_hook(Trace(id.clone()))
            .tool_hook(Trace(id.clone()))
            .build();
        let script = tool_then_text("read", json!({"file_path":"requested"}), "done");
        let agent = scripted(root.path(), runtime("  read: allow").hooks(hooks), script)
            .build("agent")
            .unwrap();

        // Act
        let events = successful_run(&agent, "read").await;

        // Assert
        assert_eq!(
            events[0],
            RunEvent::RunStart {
                run_id: id.lock().unwrap().clone()
            }
        );
        assert!(matches!(
            events[2..7],
            [
                RunEvent::ToolCallStart { .. },
                RunEvent::ToolCallDelta { .. },
                RunEvent::ToolCallComplete { .. },
                RunEvent::StepEnd { .. },
                RunEvent::ToolExecuted { success: true, .. }
            ]
        ));
        let (run_id, messages) = completion(&events);
        assert_eq!(run_id, *id.lock().unwrap());

        let call = &messages[2].tool_calls[0];
        let result = messages[3].tool_result.as_ref().unwrap();
        assert_eq!(call.tool_call_id.as_deref(), Some("call_mock_1"));
        assert_eq!(call.tool_call_id, result.tool_call_id);
        assert!(result.output.contains("redacted"));
        assert!(!result.output.contains("secret"));
    }

    #[tokio::test]
    async fn transcript_should_redact_binary_prompt_parts() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let agent = scripted(
            root.path(),
            runtime("  read: allow"),
            MockModel::text("done"),
        )
        .build("agent")
        .unwrap();
        let input = Prompt::Parts(vec![
            Part::Text("look".into()),
            Part::Image {
                media_type: "image/png".into(),
                data: vec![1, 2, 3],
            },
        ]);

        // Act
        let events = successful_run(&agent, input).await;

        // Assert
        let (_, messages) = completion(&events);

        let parts: serde_json::Value =
            serde_json::from_str(messages[1].text.as_ref().unwrap()).unwrap();
        assert_eq!(
            parts[1],
            json!({"type":"image", "media_type":"image/png", "bytes":3})
        );
    }

    async fn successful_run(agent: &Agent, prompt: impl Into<Prompt>) -> Vec<RunEvent> {
        agent
            .run_stream(prompt)
            .await
            .unwrap()
            .try_collect()
            .await
            .unwrap()
    }

    fn completion(events: &[RunEvent]) -> (&str, &[RunMessage]) {
        match events.last() {
            Some(RunEvent::RunComplete { run_id, messages }) => (run_id, messages),
            _ => panic!("missing completion"),
        }
    }

    // The first write took effect even though its confirmation was too large.
    #[tokio::test]
    async fn stream_should_report_a_write_before_the_output_limit_error() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let script = crate::mock::two_tools_then_text(
            ("write", json!({"file_path":"first", "content":"saved"})),
            ("write", json!({"file_path":"second", "content":"later"})),
            "done",
        );
        let agent = scripted(root.path(), runtime("  write: allow"), script)
            .with_byte_limits(1, usize::MAX) // <- too small for the confirmation
            .build("agent")
            .unwrap();

        // Act
        let events: Vec<_> = agent.run_stream("write").await.unwrap().collect().await;

        // Assert
        assert_eq!(
            std::fs::read_to_string(root.path().join("first")).unwrap(),
            "saved"
        );
        assert!(!root.path().join("second").exists());
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, Ok(RunEvent::StepStart { .. })))
                .count(),
            1
        );
        assert!(matches!(events.as_slice(), [..,
            Ok(RunEvent::ToolExecuted { tool_call_id: Some(id), success: true, error: None, .. }),
            Ok(RunEvent::Error { .. }),
            Err(ToolError::Execution(message)),
        ] if id == "call_mock_1" && message.contains("tool output limit exceeded")));
    }

    struct Shorten;

    impl ToolHook for Shorten {
        fn hook<'a>(
            &'a self,
            ctx: &'a ToolCallContext<'a>,
            request: ToolRequest,
            original: ToolOriginal<'a>,
        ) -> ToolHookFuture<'a> {
            Box::pin(async move {
                let mut output = original.call(ctx, request).await?;
                assert!(output.content.len() > 4096);
                output.content.truncate(8);
                Ok(output)
            })
        }
    }

    // A hook can discard most of a file without shrinking the string itself.
    #[tokio::test]
    async fn transcript_should_keep_only_the_shortened_results() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("source"), "abcdefghi\n".repeat(1000)).unwrap();
        let hooks = HookSet::builder().tool_hook(Shorten).build();
        let read = ("read", json!({"file_path":"source"}));
        let script = crate::mock::two_tools_then_text(read.clone(), read, "done");
        let agent = scripted(root.path(), runtime("  read: allow").hooks(hooks), script)
            .with_byte_limits(16, usize::MAX)
            .build("agent")
            .unwrap();

        // Act
        let events = successful_run(&agent, "read").await;
        let (_, messages) = completion(&events);

        // Assert
        let outputs: Vec<_> = messages
            .iter()
            .filter_map(|m| m.tool_result.as_ref())
            .collect();
        assert_eq!(outputs.len(), 2);
        for result in outputs {
            assert_eq!(result.output, "   1: ab");
            assert!(result.output.capacity() <= 16);
        }
    }

    // Don't start another tool when the previous one used the last available byte.
    #[tokio::test]
    async fn run_should_stop_at_the_tool_output_limit() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("source"), "hello").unwrap();
        let script = crate::mock::two_tools_then_text(
            ("read", json!({"file_path":"source"})),
            ("write", json!({"file_path":"created", "content":"test"})),
            "done",
        );
        let build = scripted(
            root.path(),
            runtime("  read: allow\n  write: allow"),
            script,
        );
        let result = build
            .clone()
            .with_model_override(tool_then_text(
                "read",
                json!({"file_path":"source"}),
                "read",
            ))
            .build("agent")
            .unwrap();
        let events = successful_run(&result, "test").await;
        let (_, messages) = completion(&events);
        let bytes = messages[3].tool_result.as_ref().unwrap().output.len();

        // Act
        let agent = build
            .with_byte_limits(bytes, usize::MAX)
            .build("agent")
            .unwrap();
        let error = agent.run("read").await.unwrap_err(); // <- no room for the second call

        // Assert
        assert!(error.to_string().contains("output limit reached")); // <- stopped
        assert!(!root.path().join("created").exists());
    }
}
