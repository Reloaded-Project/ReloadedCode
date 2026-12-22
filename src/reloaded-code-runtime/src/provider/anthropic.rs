//! Sends Anthropic Messages requests and reads the reply one block at a time.

use super::{
    Api, Call, MAX_CALLS, Request, Turn, invalid,
    sse::{Progress, Text},
    transport::{Content, Sampling},
};
use reloaded_code_core::{RunUsage, ToolResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize)]
struct Body<'a> {
    model: &'a str,
    system: &'a str,
    messages: Vec<Message<'a>>,

    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<Function<'a>>,

    #[serde(flatten)]
    sampling: Sampling,

    max_tokens: u32,
    stream: bool,
}

/// Tracks ordered content blocks and the Messages stop reason.
#[derive(Default)]
pub(super) struct Decoder {
    started: bool,
    reason: Option<String>,
    blocks: Vec<Block>,
}

#[derive(Deserialize)]
struct Event<'a> {
    r#type: &'a str,
    index: Option<usize>,
    message: Option<Start>,
    content_block: Option<Value>,

    #[serde(borrow)]
    delta: Option<Delta<'a>>,

    usage: Option<Usage>,
}

#[derive(Default)]
struct Block {
    value: Value,
    content: String,
    signature: String,
    closed: bool,
}

#[derive(Deserialize)]
struct Delta<'a> {
    r#type: Option<&'a str>,

    #[serde(borrow)]
    text: Option<Text<'a>>,

    #[serde(borrow)]
    thinking: Option<Text<'a>>,

    signature: Option<String>,
    partial_json: Option<String>,
    stop_reason: Option<String>,
}

#[derive(Serialize)]
struct Function<'a> {
    name: &'a str,
    description: &'a str,
    input_schema: &'a Value,

    #[serde(skip_serializing_if = "Option::is_none")]
    strict: Option<bool>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Message<'a> {
    User {
        role: &'static str,
        content: Content<'a>,
    },
    Assistant {
        role: &'static str,
        content: &'a [Value],
    },
    Results {
        role: &'static str,
        content: Vec<ResultBlock<'a>>,
    },
}

#[derive(Deserialize)]
struct Start {
    usage: Option<Usage>,
}

#[derive(Serialize)]
struct ResultBlock<'a> {
    r#type: &'static str,
    tool_use_id: &'a str,
    content: &'a str,
    is_error: bool,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

impl Decoder {
    /// Uses the event's index to find the block it updates.
    pub(super) fn decode(&mut self, data: &[u8], turn: &mut Turn) -> ToolResult<Progress> {
        let event: Event = serde_json::from_slice(data)?;
        let index = event.index.unwrap_or(usize::MAX);
        match event.r#type {
            "ping" => (),
            "error" => return Err(invalid("Anthropic stream reported an error")),
            "message_start" if !self.started => {
                self.started = true;
                if let Some(usage) = event.message.and_then(|m| m.usage) {
                    usage.update(&mut turn.usage);
                }
            }
            "message_start" => return Err(invalid("duplicate Anthropic message start")),
            _ if !self.started => return Err(invalid("missing Anthropic message start")),
            "message_stop" => {
                self.finish(turn)?;
                return Ok(Progress::Done);
            }
            "message_delta" => {
                if let Some(reason) = event.delta.and_then(|d| d.stop_reason) {
                    if self
                        .reason
                        .as_ref()
                        .is_some_and(|previous| previous != &reason)
                    {
                        return Err(invalid("Anthropic sent two different stop reasons"));
                    }

                    self.reason = Some(reason);
                }

                if let Some(usage) = event.usage {
                    usage.update(&mut turn.usage);
                }
            }
            _ if self.reason.is_some() => {
                return Err(invalid("content after Anthropic stop reason"));
            }
            "content_block_start" => {
                if index != self.blocks.len() || index >= 1024 {
                    return Err(invalid("unexpected Anthropic block index"));
                }

                let value = event
                    .content_block
                    .ok_or_else(|| invalid("missing Anthropic block"))?;
                self.blocks.push(Block {
                    value,
                    ..Default::default()
                });
            }
            "content_block_delta" => {
                let delta = event
                    .delta
                    .ok_or_else(|| invalid("missing Anthropic delta"))?;
                return self.open(index)?.append(delta, turn);
            }
            "content_block_stop" => self.open(index)?.closed = true,
            _ => (),
        }

        Ok(Progress::Continue)
    }

    fn open(&mut self, index: usize) -> ToolResult<&mut Block> {
        self.blocks
            .get_mut(index)
            .filter(|b| !b.closed)
            .ok_or_else(|| invalid("Anthropic block is not open"))
    }

    fn finish(&mut self, turn: &mut Turn) -> ToolResult<()> {
        // A complete JSON object doesn't mean the provider finished the call.
        if self.blocks.iter().any(|block| !block.closed) {
            return Err(invalid(
                "Anthropic ended the message with an unfinished block",
            ));
        }

        for block in self.blocks.drain(..) {
            block.finish(turn)?;
        }

        match self.reason.as_deref() {
            Some("tool_use") if !turn.calls.is_empty() => Ok(()),
            Some("end_turn" | "stop_sequence") if turn.calls.is_empty() => Ok(()),
            reason => Err(invalid(format!(
                "unexpected Anthropic stop reason: {reason:?}"
            ))),
        }
    }
}

impl Block {
    fn append(&mut self, delta: Delta<'_>, turn: &mut Turn) -> ToolResult<Progress> {
        match (self.value["type"].as_str(), delta.r#type) {
            (Some("text"), Some("text_delta")) => {
                let text = delta
                    .text
                    .ok_or_else(|| invalid("missing Anthropic text"))?;
                self.content.push_str(&text.0);
                return Ok(turn.append_text(text));
            }
            (Some("tool_use"), Some("input_json_delta")) => self.content.push_str(
                &delta
                    .partial_json
                    .ok_or_else(|| invalid("missing Anthropic tool input"))?,
            ),
            (Some("thinking"), Some("thinking_delta")) => {
                let text = delta
                    .thinking
                    .ok_or_else(|| invalid("missing Anthropic thinking"))?;
                self.content.push_str(&text.0);
                return Ok(turn.thinking(text));
            }
            (Some("thinking"), Some("signature_delta")) => self.signature.push_str(
                &delta
                    .signature
                    .ok_or_else(|| invalid("missing Anthropic signature"))?,
            ),
            _ => return Err(invalid("unexpected Anthropic content delta")),
        }

        Ok(Progress::Continue)
    }

    fn finish(mut self, turn: &mut Turn) -> ToolResult<()> {
        match self.value["type"].as_str() {
            Some("tool_use") if turn.calls.len() < MAX_CALLS => {
                if !self.content.is_empty() {
                    self.value["input"] = serde_json::from_str(&self.content)?;
                }

                turn.calls.push(Call {
                    id: self.value["id"].as_str().unwrap_or_default().to_owned(),
                    name: self.value["name"].as_str().unwrap_or_default().to_owned(),
                    arguments: self.value["input"].to_string(),
                    ..Default::default()
                });
            }
            Some("text") => self.value["text"] = self.content.into(),
            Some("thinking") => {
                self.value["thinking"] = self.content.into();
                self.value["signature"] = self.signature.into();
            }
            Some("redacted_thinking") => (),
            _ => return Err(invalid("unexpected Anthropic block")),
        }

        turn.items.push(self.value);
        Ok(())
    }
}

impl Usage {
    fn update(self, usage: &mut RunUsage) {
        // Counts are cumulative. The final delta may omit input counts.
        if let Some(input) = self.input_tokens {
            usage.prompt_tokens = input
                .saturating_add(self.cache_creation_input_tokens.unwrap_or(0))
                .saturating_add(self.cache_read_input_tokens.unwrap_or(0));
        }

        if let Some(output) = self.output_tokens {
            usage.completion_tokens = output;
        }
    }
}

/// Groups tool results into the user turn after each assistant turn.
pub(super) fn encode(request: &Request<'_>, max_output: u32) -> ToolResult<Vec<u8>> {
    let mut messages = Vec::with_capacity(1 + 2 * request.history.len());
    messages.push(Message::User {
        role: "user",
        content: request.input(Api::Anthropic)?,
    });
    for turn in request.history {
        messages.push(Message::Assistant {
            role: "assistant",
            content: &turn.items,
        });
        let content = turn
            .calls
            .iter()
            .map(|call| ResultBlock {
                r#type: "tool_result",
                tool_use_id: &call.id,
                content: &call.output,
                is_error: call.failed,
            })
            .collect();
        messages.push(Message::Results {
            role: "user",
            content,
        });
    }

    let tools = request
        .agent
        .tools()
        .map(|tool| Function {
            name: &tool.name,
            description: &tool.description,
            input_schema: &tool.parameters_json_schema,
            strict: tool.strict,
        })
        .collect();
    let max_tokens = if max_output == 0 { 4096 } else { max_output };
    let body = Body {
        model: request.agent.selection.model(),
        system: &request.agent.system,
        messages,
        tools,
        sampling: request.sampling(),
        stream: true,
        max_tokens,
    };
    request.encode(&body)
}

#[cfg(test)]
mod tests {
    use crate::test_helpers::http::{Fixture, stream};
    use reloaded_code_core::models::ProviderType;
    use serde_json::{Value, json};
    #[tokio::test]
    async fn run_should_keep_signed_thinking_before_tool_results() {
        // Arrange
        let start = json!({"type":"message_start", "message":{"usage":{"input_tokens":9,"output_tokens":1}}});
        let block = |index: usize, content: Value| json!({"type":"content_block_start", "index":index, "content_block":content});
        let delta = |index: usize, content: Value| json!({"type":"content_block_delta", "index":index, "delta":content});
        let close = json!({"type":"content_block_stop", "index":0});
        let stop = |reason: &str| json!({"type":"message_delta", "delta":{"stop_reason":reason}, "usage":{"output_tokens":5}});
        let end = json!({"type":"message_stop"});
        let calls = stream(&[
            start.clone(),
            block(0, json!({"type":"thinking", "thinking":""})),
            delta(0, json!({"type":"thinking_delta", "thinking":"thought"})),
            delta(0, json!({"type":"signature_delta", "signature":"signed"})),
            close.clone(),
            block(
                1,
                json!({"type":"tool_use", "name":"read", "id":"use_1", "input":{}}),
            ),
            delta(
                1,
                json!({"type":"input_json_delta", "partial_json":r#"{"file_path":"source"}"#}),
            ),
            json!({"type":"content_block_stop", "index":1}),
            stop("tool_use"),
            end.clone(),
        ]);
        let answer = stream(&[
            start,
            block(0, json!({"type":"text", "text":""})),
            delta(0, json!({"type":"text_delta", "text":"answer"})),
            close,
            stop("end_turn"),
            end,
        ]);
        let fixture = Fixture::new(ProviderType::Anthropic, vec![calls, answer]);

        // Act
        let result = fixture.agent.run("read").await.unwrap();

        // Assert
        assert_eq!(result.content, "answer");
        assert_eq!(result.usage.completion_tokens, 10);
        let first = fixture.request("messages");
        assert_eq!(first["max_tokens"], 2048);
        let second = fixture.request("messages");
        let messages = &second["messages"];
        assert_eq!(messages[1]["content"][0]["signature"], "signed");
        assert_eq!(messages[1]["content"][1]["input"]["file_path"], "source");
        assert_eq!(messages[2]["role"], "user");
        assert_eq!(messages[2]["content"][0]["tool_use_id"], "use_1");
        assert!(
            messages[2]["content"][0]["content"]
                .as_str()
                .unwrap()
                .contains("resolve_entry")
        );
    }

    // One unfinished call invalidates the whole message, even with valid arguments.
    #[rstest::rstest]
    #[case::open_block(false, None)] // <- no stop for the last block
    #[case::conflict(true, Some("max_tokens"))] // <- conflicting stop reasons
    #[tokio::test]
    async fn run_should_reject_unfinished_calls(#[case] close: bool, #[case] early: Option<&str>) {
        // Arrange
        let mut events = vec![json!({"type":"message_start"})];
        for (index, path) in ["one", "two"].into_iter().enumerate() {
            let block = json!({"type":"tool_use", "name":"write", "id":path, "input":{"file_path":path,"content":"test"}});
            events
                .push(json!({"type":"content_block_start", "index":index, "content_block":block}));
            if index == 0 || close {
                events.push(json!({"type":"content_block_stop", "index":index}));
            }
        }

        if let Some(reason) = early {
            events.push(json!({"type":"message_delta", "delta":{"stop_reason":reason}}));
        }

        events.push(json!({"type":"message_delta", "delta":{"stop_reason":"tool_use"}}));
        events.push(json!({"type":"message_stop"}));
        let fixture = Fixture::new(ProviderType::Anthropic, vec![stream(&events)]); // <- invalid message

        // Act
        let error = fixture.agent.run("write").await.unwrap_err(); // <- reject before either write

        // Assert
        assert!(error.to_string().contains("Anthropic")); // <- provider error
        assert!(!fixture.root.path().join("one").exists());
        assert!(!fixture.root.path().join("two").exists());
    }
}
