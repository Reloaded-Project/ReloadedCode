//! Runs SerdesAI agents with the hooks registered on the runtime.
//!
//! - [`HookedAgent`] runs a prompt or streams events.
//! - [`HookedAgentRunResult`] holds the text of a completed run.

use super::stream_events::RunEventStream;
use core::pin::Pin;
use futures::Stream;
use reloaded_code_core::hooks::{
    EndReason, HookRunContext, HookSet, ModelSettingsOverrides, PreambleRole, RunConfig, RunEvent,
    RunExecutor, RunHookFuture, RunOutput, RunUsage,
};
use serdes_ai::core::{UserContent, UserContentPart};
use serdes_ai::{Agent, RunOptions};
use std::sync::{Arc, Mutex};

/// Prefix marking a preamble message as system-role in the prompt text.
const PREAMBLE_SYSTEM_PREFIX: &str = "[System] ";
/// Prefix marking a preamble message as user-role in the prompt text.
const PREAMBLE_USER_PREFIX: &str = "[User] ";
/// Blank line separating two prompt sections, and the section head from
/// the original prompt on both run paths.
const SECTION_SEPARATOR: &str = "\n\n";

/// Runs a SerdesAI agent with the runtime's hooks.
///
/// # Remarks
///
/// Both run modes apply [`RunConfigHook`]s once before starting the agent.
///
/// These hooks can prepend a system prompt and preamble messages or override
/// individual model settings.
/// SerdesAI assigns a separate run ID from the one configuration hooks see.
///
/// [`RunConfigHook`]: reloaded_code_core::hooks::RunConfigHook
pub struct HookedAgent {
    inner: Agent<(), String>,
    hooks: HookSet,
    agent_name: String,
    model_name: String,
}

/// Text produced by [`HookedAgent::run`].
pub struct HookedAgentRunResult {
    content: String,
}

/// Runs the inner agent without streaming.
///
/// Applies `RunConfig::preamble_messages` and `system_prompt` to the prompt
/// text before calling the agent, because the built agent does not support
/// runtime mutation of those fields.
///
/// Applies `model_settings_overrides` to the per-run model settings via
/// [`RunOptions`], merged over the agent's configured settings.
///
/// Hooks see a [`ToolError::Execution`] on failure.
/// Save the original [`AgentRunError`] in case the hooks pass it through.
///
/// [`ToolError::Execution`]: reloaded_code_core::ToolError::Execution
/// [`AgentRunError`]: serdes_ai::agent::AgentRunError
struct SerdesRunExecutor<'a> {
    agent: &'a Agent<(), String>,
    prompt: String,
    deps: (),

    /// Slot the executor fills with the inner run's original failure.
    error: Arc<Mutex<Option<serdes_ai::agent::AgentRunError>>>,
}

impl HookedAgent {
    /// Creates the wrapper from a built agent and its runtime metadata.
    pub(crate) fn new(
        inner: Agent<(), String>,
        hooks: HookSet,
        agent_name: String,
        model_name: String,
    ) -> Self {
        Self {
            inner,
            hooks,
            agent_name,
            model_name,
        }
    }

    /// Lists the tools attached to this agent.
    ///
    /// # Returns
    ///
    /// The tool definitions borrowed from the inner agent.
    pub fn tools(&self) -> Vec<&serdes_ai::ToolDefinition> {
        self.inner.tools()
    }

    /// Runs a text prompt and waits for the final answer.
    ///
    /// # Arguments
    ///
    /// - `prompt`: User message to send to the agent.
    /// - `deps`: Pass `()` because this agent has no external dependencies.
    ///
    /// # Returns
    ///
    /// The final text after any run hooks have processed the result.
    ///
    /// # Errors
    ///
    /// - The original [`serdes_ai::agent::AgentRunError`] if the agent fails
    ///   and no hook replaces its error.
    /// - [`serdes_ai::agent::AgentRunError::Other`] if a hook supplies an error.
    ///   The label is `run hook error` when run hooks are registered, or
    ///   `run config hook error` otherwise.
    ///
    /// # Remarks
    ///
    /// Run hooks see the final configuration and share the configuration
    /// hooks' run ID.
    /// Tool hooks use SerdesAI's ID instead.
    ///
    /// Event hooks apply only to [`Self::run_stream`].
    pub async fn run(
        &self,
        prompt: impl Into<String>,
        deps: (),
    ) -> Result<HookedAgentRunResult, serdes_ai::agent::AgentRunError> {
        self.run_hooked(prompt.into(), deps).await
    }

    async fn run_hooked(
        &self,
        prompt: String,
        deps: (),
    ) -> Result<HookedAgentRunResult, serdes_ai::agent::AgentRunError> {
        if self.hooks.run_hooks_is_empty() && self.hooks.run_config_hooks_is_empty() {
            let response = self.inner.run(prompt, deps).await?;
            let serdes_ai::agent::AgentRunResult { output, .. } = response;
            return Ok(HookedAgentRunResult { content: output });
        }

        // Wrapper-assigned run id for the hook context. The inner agent
        // generates its own id for the real run and tool hooks; see the
        // `run` doc comment.
        let run_id = serdes_ai::agent::generate_run_id();
        let ctx = HookRunContext {
            agent_name: &self.agent_name,
            run_id: &run_id,
            model_name: &self.model_name,
        };
        let config = RunConfig::default();

        let error_slot = Arc::new(Mutex::new(None));
        let executor = SerdesRunExecutor {
            agent: &self.inner,
            prompt,
            deps,
            error: Arc::clone(&error_slot),
        };

        // Restore the agent's original error unless a hook replaced it.
        let output = match self.hooks.dispatch_run(&ctx, config, &executor).await {
            Ok(output) => output,
            Err(dispatched) => {
                return Err(restore_run_error(
                    dispatched,
                    &error_slot,
                    !self.hooks.run_hooks_is_empty(),
                ));
            }
        };

        Ok(HookedAgentRunResult::from_run_output(output))
    }

    /// Starts a run that streams [`RunEvent`]s as they arrive.
    ///
    /// # Arguments
    ///
    /// - `prompt`: Text or multipart [`UserContent`], including images.
    /// - `deps`: Pass `()` because this agent has no external dependencies.
    ///
    /// # Returns
    ///
    /// A stream of events, including incremental text and thinking updates.
    /// [`RunEvent::RunComplete`] carries SerdesAI's run ID and a transcript.
    ///
    /// # Errors
    ///
    /// Startup can fail before this call produces a stream:
    ///
    /// - [`AgentRunError::Other`] labeled `run config hook error` if a
    ///   configuration hook fails.
    /// - The original [`AgentRunError`] if SerdesAI cannot start the stream.
    ///
    /// After startup, a failure produces one final [`Err`] item:
    ///
    /// - The original error if the run fails.
    ///   Any SerdesAI error event maps to [`RunEvent::Error`] before that item.
    /// - [`AgentRunError::Other`] if an event hook fails.
    ///
    /// # Remarks
    ///
    /// Extra prompt sections form a leading text part before the original parts.
    ///
    /// Event hooks can rewrite or suppress each event in registration order.
    /// Run hooks apply only to [`Self::run`] because they need the whole result.
    ///
    /// [`AgentRunError`]: serdes_ai::agent::AgentRunError
    /// [`AgentRunError::Other`]: serdes_ai::agent::AgentRunError::Other
    pub async fn run_stream(
        &self,
        prompt: impl Into<serdes_ai::core::UserContent>,
        deps: (),
    ) -> Result<
        Pin<Box<dyn Stream<Item = Result<RunEvent, serdes_ai::agent::AgentRunError>> + Send>>,
        serdes_ai::agent::AgentRunError,
    > {
        // Only configuration hooks need to run before the stream starts.
        if self.hooks.run_config_hooks_is_empty() {
            let inner = self.inner.run_stream(prompt, deps).await?;
            return Ok(Box::pin(RunEventStream::new(
                inner,
                &self.hooks,
                &self.agent_name,
                &self.model_name,
            )));
        }

        // Wrapper-assigned run id for the hook context. The inner agent
        // generates its own id for the streamed run; see the `run` doc
        // comment.
        let run_id = serdes_ai::agent::generate_run_id();
        let ctx = HookRunContext {
            agent_name: &self.agent_name,
            run_id: &run_id,
            model_name: &self.model_name,
        };

        // Config resolution completes once, before the stream starts;
        // its failure aborts the start call instead of surfacing
        // mid-stream.
        let config = self
            .hooks
            .dispatch_run_config(&ctx, RunConfig::default())
            .await
            .map_err(|dispatched| {
                serdes_ai::agent::AgentRunError::Other(anyhow::anyhow!(
                    "run config hook error: {dispatched}"
                ))
            })?;

        let prompt = prepend_section_head(prompt.into(), run_config_head(&config));
        let inner = match run_options_with_overrides(&self.inner, config.model_settings_overrides) {
            Some(options) => {
                self.inner
                    .run_stream_with_options(prompt, deps, options)
                    .await?
            }
            None => self.inner.run_stream(prompt, deps).await?,
        };
        Ok(Box::pin(RunEventStream::new(
            inner,
            &self.hooks,
            &self.agent_name,
            &self.model_name,
        )))
    }
}

impl HookedAgentRunResult {
    /// Borrows the answer without consuming the result.
    ///
    /// # Returns
    ///
    /// A view of the final text.
    pub fn output(&self) -> &str {
        &self.content
    }

    /// Consumes the result to take ownership of the answer.
    ///
    /// # Returns
    ///
    /// The final text without a copy.
    pub fn into_output(self) -> String {
        self.content
    }

    fn from_run_output(output: RunOutput) -> Self {
        Self {
            content: output.content,
        }
    }
}

impl<'a> RunExecutor for SerdesRunExecutor<'a> {
    fn execute<'b>(&'b self, _ctx: &'b HookRunContext<'b>, config: RunConfig) -> RunHookFuture<'b> {
        let agent = self.agent;

        // Config sections render textually before the prompt: system
        // prompt first, then preamble messages in configured order,
        // then the original prompt.
        let prompt = match run_config_head(&config) {
            Some(head) => format!("{head}{SECTION_SEPARATOR}{}", self.prompt),
            None => self.prompt.clone(),
        };

        let error = Arc::clone(&self.error);
        let run_options = run_options_with_overrides(agent, config.model_settings_overrides);
        #[allow(clippy::let_unit_value)]
        let deps = self.deps;
        #[allow(clippy::unit_arg)]
        Box::pin(async move {
            let result = if let Some(options) = run_options {
                agent.run_with_options(prompt, deps, options).await
            } else {
                agent.run(prompt, deps).await
            };
            let response = match result {
                Ok(response) => response,
                Err(err) => {
                    // Hooks see the `ToolError` projection; the original is
                    // restored after dispatch when it propagates untouched.
                    let projection = run_error_projection(&err);
                    *error.lock().expect("run error slot should not be poisoned") = Some(err);
                    return Err(projection);
                }
            };
            let usage = RunUsage {
                prompt_tokens: response.usage.request_tokens,
                completion_tokens: response.usage.response_tokens,
            };
            Ok(RunOutput {
                content: response.output,
                reason: EndReason::Completed,
                usage,
            })
        })
    }
}

/// Inserts the configured prompt sections as a separate leading text part.
///
/// This keeps images and other parts intact.
/// A [`None`] head leaves even a plain text prompt unchanged.
fn prepend_section_head(prompt: UserContent, head: Option<String>) -> UserContent {
    let Some(head) = head else {
        return prompt;
    };
    let head_part = UserContentPart::text(format!("{head}{SECTION_SEPARATOR}"));
    match prompt {
        UserContent::Text(text) => UserContent::Parts(vec![head_part, UserContentPart::text(text)]),
        UserContent::Parts(mut parts) => {
            parts.insert(0, head_part);
            UserContent::Parts(parts)
        }
    }
}

/// Restores the original agent error if the hook error text still matches.
fn restore_run_error(
    dispatched: reloaded_code_core::ToolError,
    captured: &Mutex<Option<serdes_ai::agent::AgentRunError>>,
    run_hooks_registered: bool,
) -> serdes_ai::agent::AgentRunError {
    let captured = captured
        .lock()
        .expect("run error slot should not be poisoned")
        .take();
    match captured {
        Some(inner) if run_error_projection(&inner).to_string() == dispatched.to_string() => inner,
        _ if run_hooks_registered => {
            serdes_ai::agent::AgentRunError::Other(anyhow::anyhow!("run hook error: {dispatched}"))
        }
        _ => serdes_ai::agent::AgentRunError::Other(anyhow::anyhow!(
            "run config hook error: {dispatched}"
        )),
    }
}

/// Converts an agent failure to the error type accepted by run hooks.
fn run_error_projection(err: &serdes_ai::agent::AgentRunError) -> reloaded_code_core::ToolError {
    reloaded_code_core::ToolError::Execution(err.to_string())
}

/// Builds the leading text placed in front of the user's prompt when a
/// run config injects a system prompt or preamble messages.
///
/// The head starts with the system prompt, then preamble messages in
/// configured order, tagged `[System]` or `[User]` by role. A blank
/// line separates consecutive sections.
///
/// Returns `None` when the config injects nothing, leaving the prompt
/// unchanged. [`SerdesRunExecutor::execute`] and
/// [`HookedAgent::run_stream`] share this builder, so both run paths
/// prepend the same head bytes.
fn run_config_head(config: &RunConfig) -> Option<String> {
    let section_count =
        config.preamble_messages.len() + usize::from(config.system_prompt.is_some());
    if section_count == 0 {
        return None;
    }
    // Capacity: every section's content plus the longest role prefix and
    // one blank-line separator per section; a slight overestimate is
    // harmless.
    let estimated_len = (PREAMBLE_SYSTEM_PREFIX.len() + SECTION_SEPARATOR.len()) * section_count
        + config.system_prompt.as_ref().map_or(0, String::len)
        + config
            .preamble_messages
            .iter()
            .map(|message| message.content.len())
            .sum::<usize>();
    let mut head = String::with_capacity(estimated_len);
    let mut first_section = true;
    if let Some(system_prompt) = &config.system_prompt {
        head.push_str(system_prompt);
        first_section = false;
    }
    for message in &config.preamble_messages {
        // One blank line between every section pair, whatever the
        // section content, so empty sections keep their separator and
        // the rendered bytes stay stable.
        if !first_section {
            head.push_str(SECTION_SEPARATOR);
        }
        first_section = false;
        let prefix = match message.role {
            PreambleRole::System => PREAMBLE_SYSTEM_PREFIX,
            PreambleRole::User => PREAMBLE_USER_PREFIX,
        };
        head.push_str(prefix);
        head.push_str(&message.content);
    }
    Some(head)
}

/// Builds per-run [`RunOptions`] that merge [`ModelSettingsOverrides`] over
/// the agent's configured settings.
///
/// Returns `None` when no override field is set, so those runs keep the plain
/// [`Agent::run`] behavior.
///
/// An overridden field replaces only that field; all others keep the agent's
/// values, because a provided `RunOptions::model_settings` replaces the agent's
/// settings wholesale.
///
/// Every [`ModelSettingsOverrides`] field is bound explicitly (no rest
/// pattern), so adding a field fails compilation here.
///
/// Extend this function to apply the new field or reject it with
/// [`ToolError::validation_for`][reloaded_code_core::ToolError::validation_for]
/// naming `model_settings_overrides`.
fn run_options_with_overrides(
    agent: &Agent<(), String>,
    overrides: Option<ModelSettingsOverrides>,
) -> Option<RunOptions> {
    let ModelSettingsOverrides { temperature, top_p } = overrides?;
    if temperature.is_none() && top_p.is_none() {
        return None;
    }
    let mut settings = agent.model_settings().clone();
    if let Some(temperature) = temperature {
        settings.temperature = Some(f64::from(temperature));
    }
    if let Some(top_p) = top_p {
        settings.top_p = Some(f64::from(top_p));
    }
    Some(RunOptions::default().model_settings(settings))
}
