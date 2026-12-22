//! Chooses the model API and reads one reply.

use crate::{Agent, AgentBuildError, RunEvent, prompt::Input};
use reloaded_code_core::{RunConfig, RunUsage, ToolError, ToolResult, models::ProviderType};
use serde_json::Value;
#[cfg(any(
    feature = "openai-completions",
    feature = "openai-responses",
    feature = "anthropic"
))]
pub(crate) use transport::{Endpoint, Pool};

#[cfg(feature = "anthropic")]
mod anthropic;
#[cfg(feature = "openai-completions")]
mod chat;
#[cfg(feature = "openai-responses")]
mod responses;
#[cfg(any(
    feature = "openai-completions",
    feature = "openai-responses",
    feature = "anthropic"
))]
mod sse;
#[cfg(any(
    feature = "openai-completions",
    feature = "openai-responses",
    feature = "anthropic"
))]
mod transport;

/// Maximum number of client tool calls in one assistant response.
pub(crate) const MAX_CALLS: usize = 128;

/// Model APIs enabled in this build.
#[derive(Clone, Copy)]
pub(crate) enum Api {
    #[cfg(feature = "openai-completions")]
    Chat,

    #[cfg(feature = "openai-responses")]
    Responses,

    #[cfg(feature = "anthropic")]
    Anthropic,
}

/// Source of model responses for a built agent.
pub(crate) enum Model {
    #[cfg(any(
        feature = "openai-completions",
        feature = "openai-responses",
        feature = "anthropic"
    ))]
    Http(Endpoint),

    #[cfg(any(test, feature = "mock"))]
    Script(std::sync::Arc<crate::mock::MockModel>),
}

/// History and settings for one request to the model.
#[cfg_attr(
    not(any(
        feature = "openai-completions",
        feature = "openai-responses",
        feature = "anthropic"
    )),
    allow(dead_code)
)]
pub(crate) struct Request<'a> {
    pub agent: &'a Agent,
    pub prompt: &'a Input<'a>,
    pub history: &'a [Turn],
    pub config: &'a RunConfig,
}

/// The reply the agent is reading.
pub(crate) enum Source {
    #[cfg(any(
        feature = "openai-completions",
        feature = "openai-responses",
        feature = "anthropic"
    ))]
    Http(sse::Reader),

    #[cfg(any(test, feature = "mock"))]
    Script(crate::mock::Reply),
}

/// One assistant response and the results of its tool calls.
#[derive(Default)]
pub(crate) struct Turn {
    pub text: String,
    pub calls: Vec<Call>,
    pub usage: RunUsage,

    #[cfg(any(
        feature = "openai-completions",
        feature = "openai-responses",
        feature = "anthropic"
    ))]
    publish: bool,

    // The next request must send these items back in the order we received them.
    #[cfg(any(feature = "openai-responses", feature = "anthropic"))]
    items: Vec<Value>,
}

/// A tool call and its result.
#[derive(Default)]
pub(crate) struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
    pub output: String,
    pub failed: bool,
}

impl Api {
    /// Checks API availability before looking up credentials.
    pub(crate) fn select(kind: ProviderType) -> Result<Self, AgentBuildError> {
        match kind {
            #[cfg(feature = "openai-completions")]
            ProviderType::OpenAiCompletions => Ok(Self::Chat),
            #[cfg(not(feature = "openai-completions"))]
            ProviderType::OpenAiCompletions => Err(AgentBuildError::ModelInit(
                "enable the `openai-completions` feature".into(),
            )),
            #[cfg(feature = "openai-responses")]
            ProviderType::OpenAiResponses => Ok(Self::Responses),
            #[cfg(not(feature = "openai-responses"))]
            ProviderType::OpenAiResponses => Err(AgentBuildError::ModelInit(
                "enable the `openai-responses` feature".into(),
            )),
            #[cfg(feature = "anthropic")]
            ProviderType::Anthropic => Ok(Self::Anthropic),
            #[cfg(not(feature = "anthropic"))]
            ProviderType::Anthropic => Err(AgentBuildError::ModelInit(
                "enable the `anthropic` feature".into(),
            )),
            _ => Err(AgentBuildError::ModelInit(format!(
                "unsupported provider type: {kind:?}"
            ))),
        }
    }
}

impl Request<'_> {
    /// Starts a single model request using the configured source.
    pub(crate) async fn send(&self) -> ToolResult<Source> {
        match &self.agent.model {
            #[cfg(any(
                feature = "openai-completions",
                feature = "openai-responses",
                feature = "anthropic"
            ))]
            Model::Http(endpoint) => Ok(Source::Http(endpoint.send(self).await?)),
            #[cfg(any(test, feature = "mock"))]
            Model::Script(model) => Ok(Source::Script(model.reply(self))),
            #[cfg(not(any(
                test,
                feature = "openai-completions",
                feature = "openai-responses",
                feature = "anthropic",
                feature = "mock"
            )))]
            _ => Err(invalid("no model API enabled")),
        }
    }
}

impl Source {
    /// Reads until the next event or the end of the reply.
    pub(crate) async fn next(&mut self, turn: &mut Turn) -> ToolResult<Option<RunEvent>> {
        match self {
            #[cfg(any(
                feature = "openai-completions",
                feature = "openai-responses",
                feature = "anthropic"
            ))]
            Self::Http(reader) => reader.next(turn).await,
            #[cfg(any(test, feature = "mock"))]
            Self::Script(reply) => Ok(reply.next(turn)),
            #[cfg(not(any(
                test,
                feature = "openai-completions",
                feature = "openai-responses",
                feature = "anthropic",
                feature = "mock"
            )))]
            _ => {
                let _ = turn;
                Err(invalid("no model API enabled"))
            }
        }
    }
}

impl Turn {
    /// Collects the reply and optionally sends each piece to the caller.
    pub(crate) fn new(_streaming: bool) -> Self {
        Self {
            #[cfg(any(
                feature = "openai-completions",
                feature = "openai-responses",
                feature = "anthropic"
            ))]
            publish: _streaming,
            ..Default::default()
        }
    }

    /// Checks all call IDs and parses arguments before executing any tools.
    pub(crate) fn validate(&self) -> ToolResult<Vec<Value>> {
        if self.calls.len() > MAX_CALLS {
            return Err(invalid("too many tool calls"));
        }

        if self.calls.is_empty() && self.text.is_empty() {
            return Err(invalid("empty assistant response"));
        }

        // Check every call's ID, name and JSON object before running any tools.
        // Each tool checks its own arguments when it runs.
        let mut arguments = Vec::with_capacity(self.calls.len());
        for (index, call) in self.calls.iter().enumerate() {
            if call.id.is_empty()
                || call.name.is_empty()
                || self.calls[..index].iter().any(|c| c.id == call.id)
            {
                return Err(invalid("missing or duplicate tool call identity"));
            }

            let args: Value = serde_json::from_str(&call.arguments)?;
            if !args.is_object() {
                return Err(invalid("tool arguments must be a JSON object"));
            }

            arguments.push(args);
        }

        Ok(arguments)
    }
}

/// Reports a failure while running the agent.
pub(crate) fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::Execution(message.into())
}
