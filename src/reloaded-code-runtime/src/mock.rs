//! Scripted replies for testing agents without a network connection.
//!
//! - [`MockModel`] answers directly or echoes the configured input.
//! - [`tool_then_text`] and [`two_tools_then_text`] exercise real tools.

use crate::{
    RunEvent,
    provider::{Call, Request, Turn},
};
use serde_json::Value;

/// Reusable script. Each run starts at the first call.
pub struct MockModel {
    calls: Vec<(String, Value)>,
    answer: Option<String>,
}

/// Pending tool call or position in a scripted text response.
pub(crate) enum Reply {
    Text(String, usize),
    Call(Option<Call>),
}

impl MockModel {
    /// Answers with fixed text.
    ///
    /// # Arguments
    ///
    /// - `text`: assistant message.
    ///
    /// # Returns
    ///
    /// A script with no tool calls.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            calls: Vec::new(),
            answer: Some(text.into()),
        }
    }

    /// Echoes the configured user prompt, replacing binary images with metadata.
    ///
    /// # Returns
    ///
    /// A script for inspecting config hook changes.
    pub fn echo() -> Self {
        Self {
            calls: Vec::new(),
            answer: None,
        }
    }

    /// Chooses the next reply from the number of completed tool turns.
    pub(crate) fn reply(&self, request: &Request<'_>) -> Reply {
        let index = request.history.len();
        if let Some((name, args)) = self.calls.get(index) {
            return Reply::Call(Some(Call {
                id: format!("call_mock_{}", index + 1),
                name: name.clone(),
                arguments: args.to_string(),
                ..Default::default()
            }));
        }

        let mut text = self
            .answer
            .clone()
            .unwrap_or_else(|| request.prompt.audit_text());
        let mut separator = "\n\n";
        for turn in request.history {
            for call in &turn.calls {
                text.push_str(separator);
                text.push_str(&call.output);
                separator = "\n";
            }
        }

        Reply::Text(text, 0)
    }
}

impl Reply {
    /// Emits one scripted call or up to 16 characters of text.
    pub(crate) fn next(&mut self, turn: &mut Turn) -> Option<RunEvent> {
        match self {
            Self::Text(text, start) if *start < text.len() => {
                let remaining = &text[*start..];
                let end = remaining
                    .char_indices()
                    .nth(16)
                    .map_or(remaining.len(), |(i, _)| i);
                *start += end;
                turn.text.push_str(&remaining[..end]);
                Some(RunEvent::TextDelta {
                    text: remaining[..end].to_owned(),
                })
            }
            Self::Call(call) => {
                turn.calls.extend(call.take());
                None
            }
            _ => None,
        }
    }
}

/// Calls one tool and appends its output to the answer.
///
/// # Arguments
///
/// - `name`: tool to call.
/// - `args`: JSON object passed to the tool.
/// - `answer`: text before the tool output.
///
/// # Returns
///
/// A script for [`crate::AgentBuildContext::with_model_override`].
pub fn tool_then_text(
    name: impl Into<String>,
    args: Value,
    answer: impl Into<String>,
) -> MockModel {
    MockModel {
        calls: vec![(name.into(), args)],
        answer: Some(answer.into()),
    }
}

/// Calls two tools in separate turns and appends their outputs to the answer.
///
/// # Arguments
///
/// - `first`: first tool name and JSON arguments.
/// - `second`: next tool name and JSON arguments.
/// - `answer`: text before the tool outputs.
///
/// # Returns
///
/// A script for [`crate::AgentBuildContext::with_model_override`].
pub fn two_tools_then_text(
    first: (impl Into<String>, Value),
    second: (impl Into<String>, Value),
    answer: impl Into<String>,
) -> MockModel {
    MockModel {
        calls: vec![(first.0.into(), first.1), (second.0.into(), second.1)],
        answer: Some(answer.into()),
    }
}
