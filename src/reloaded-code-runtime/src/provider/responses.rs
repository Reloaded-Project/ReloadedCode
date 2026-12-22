//! Reads OpenAI Responses events and sends prior replies with each new request.

use super::{
    Api, Call, MAX_CALLS, Request, Turn, invalid,
    sse::{Progress, Text},
    transport::{Content, Sampling},
};
use reloaded_code_core::ToolResult;
use serde::{
    Deserialize, Serialize,
    de::{SeqAccess, Visitor},
};
use serde_json::Value;

// Allow room for reasoning and messages alongside each tool call. Use the
// same overall limit as Anthropic's content blocks.
const MAX_ITEMS: usize = 1024;

#[derive(Serialize)]
struct Body<'a> {
    model: &'a str,
    instructions: &'a str,
    input: Vec<Input<'a>>,

    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<Function<'a>>,

    #[serde(flatten)]
    sampling: Sampling,

    stream: bool,
    store: bool,
    include: [&'static str; 1],
}

/// Reads streamed text and checks it against the final answer.
#[derive(Default)]
pub(super) struct Decoder;

#[derive(Deserialize)]
struct Event<'a> {
    r#type: &'a str,

    #[serde(borrow)]
    delta: Option<Text<'a>>,

    response: Option<Response>,
}

#[derive(Serialize)]
struct Function<'a> {
    r#type: &'static str,
    name: &'a str,
    description: &'a str,
    parameters: &'a Value,
    strict: bool,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Input<'a> {
    User {
        role: &'static str,
        content: Content<'a>,
    },
    Item(&'a Value),
    Output {
        r#type: &'static str,
        call_id: &'a str,
        output: &'a str,
    },
}

#[derive(Deserialize)]
struct Response {
    status: String,

    #[serde(default)]
    output: Items,

    usage: Option<Usage>,
    error: Option<Value>,
}

#[derive(Default)]
struct Items {
    items: Vec<Value>,
    calls: Vec<Call>,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: u64,
    output_tokens: u64,
}

impl Decoder {
    /// Streams text but waits for the full reply before accepting tool calls.
    pub(super) fn decode(&mut self, data: &[u8], turn: &mut Turn) -> ToolResult<Progress> {
        let event: Event = serde_json::from_slice(data)?;
        match event.r#type {
            "response.output_text.delta" => {
                let text = event
                    .delta
                    .ok_or_else(|| invalid("missing Responses text"))?;
                Ok(turn.append_text(text))
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                let text = event
                    .delta
                    .ok_or_else(|| invalid("missing reasoning text"))?;
                Ok(turn.thinking(text))
            }
            "response.completed" => {
                let response = event
                    .response
                    .ok_or_else(|| invalid("missing completed response"))?;
                response.finish(turn)?;
                Ok(Progress::Done)
            }
            "error"
            | "response.failed"
            | "response.incomplete"
            | "response.refusal.done"
            | "response.cancelled" => Err(invalid(event.r#type)),
            _ => Ok(Progress::Continue),
        }
    }
}

impl Response {
    fn finish(self, turn: &mut Turn) -> ToolResult<()> {
        if self.status != "completed" || self.error.is_some() {
            return Err(invalid("Responses request did not complete successfully"));
        }

        if let Some(usage) = self.usage {
            turn.usage.prompt_tokens = usage.input_tokens;
            turn.usage.completion_tokens = usage.output_tokens;
        }

        // Match the text in order without making another copy of the answer.
        let mut remaining = turn.text.as_str();
        for item in &self.output.items {
            // Progress updates can include unfinished items. Only the final
            // response needs every item to be complete.
            if item
                .get("status")
                .is_some_and(|status| status != "completed")
            {
                return Err(invalid("incomplete Responses output item"));
            }

            if item["type"] != "message" {
                continue;
            }

            for part in message_parts(item)? {
                remaining = remaining
                    .strip_prefix(field(part, "text")?)
                    .ok_or_else(|| invalid("final answer differs from streamed text"))?;
            }
        }

        if !remaining.is_empty() {
            return Err(invalid("final answer is missing streamed text"));
        }

        turn.items = self.output.items;
        turn.calls = self.output.calls;
        Ok(())
    }
}

impl Items {
    fn push(&mut self, item: Value) -> ToolResult<()> {
        if self.items.len() == MAX_ITEMS {
            return Err(invalid("too many Responses output items"));
        }

        match field(&item, "type")? {
            "function_call" => {
                if self.calls.len() == MAX_CALLS {
                    return Err(invalid("too many calls in one response"));
                }

                self.calls.push(Call {
                    id: field(&item, "call_id")?.to_owned(),
                    name: field(&item, "name")?.to_owned(),
                    arguments: field(&item, "arguments")?.to_owned(),
                    ..Default::default()
                });
            }
            "reasoning" => (),
            "message" => {
                if field(&item, "role")? != "assistant" {
                    return Err(invalid("expected an assistant message"));
                }

                for part in message_parts(&item)? {
                    if field(part, "type")? != "output_text" {
                        return Err(invalid("unexpected Responses message or refusal"));
                    }

                    field(part, "text")?;
                }
            }
            _ => return Err(invalid("unexpected Responses output item")),
        }

        self.items.push(item);
        Ok(())
    }
}

impl<'de> Deserialize<'de> for Items {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Output;
        impl<'de> Visitor<'de> for Output {
            type Value = Items;

            fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str("a list of Responses output items")
            }

            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Items, S::Error> {
                let mut items = Items::default();
                while let Some(item) = seq.next_element::<Value>()? {
                    items.push(item).map_err(serde::de::Error::custom)?;
                }

                Ok(items)
            }
        }

        input.deserialize_seq(Output)
    }
}

/// Sends each reply's output items before the results of its tool calls.
pub(super) fn encode(request: &Request<'_>) -> ToolResult<Vec<u8>> {
    let mut input = vec![Input::User {
        role: "user",
        content: request.input(Api::Responses)?,
    }];
    for turn in request.history {
        input.extend(turn.items.iter().map(Input::Item));
        for call in &turn.calls {
            input.push(Input::Output {
                r#type: "function_call_output",
                call_id: &call.id,
                output: &call.output,
            });
        }
    }

    let tools = request
        .agent
        .tools()
        .map(|tool| Function {
            r#type: "function",
            name: &tool.name,
            description: &tool.description,
            parameters: &tool.parameters_json_schema,
            strict: tool.strict.unwrap_or(false),
        })
        .collect();
    let body = Body {
        model: request.agent.selection.model(),
        instructions: &request.agent.system,
        input,
        tools,
        sampling: request.sampling(),
        stream: true,
        store: false,
        include: ["reasoning.encrypted_content"],
    };
    request.encode(&body)
}

fn field<'a>(item: &'a Value, name: &str) -> ToolResult<&'a str> {
    item[name]
        .as_str()
        .ok_or_else(|| invalid(format!("Responses output lacks {name}")))
}

fn message_parts(item: &Value) -> ToolResult<&[Value]> {
    item["content"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| invalid("missing message content"))
}

#[cfg(test)]
mod tests {
    use crate::test_helpers::http::{Fixture, stream};
    use reloaded_code_core::models::ProviderType;
    use serde_json::{Value, json};

    // A progress update can show a tool call that the final reply leaves out.
    #[tokio::test]
    async fn run_should_replay_reasoning_and_use_call_id_for_output() {
        // Arrange
        let progress = json!({
            "type": "response.in_progress",
            "response": {"status": "in_progress", "output": [
                {"type":"message", "role":"assistant", "status":"in_progress", "content":[]},
                unfinished_write(),
            ]}
        });
        let reasoning =
            json!({"type":"reasoning", "id":"opaque", "summary":[], "encrypted_content":"keep"});
        let call = json!({"type":"function_call", "status":"completed", "id":"item_7", "call_id":"call_9", "name":"read", "arguments":r#"{"file_path":"source"}"#});
        let completed = |items: Value| json!({"type":"response.completed", "response":{"status":"completed", "output":items, "usage":{"input_tokens":12,"output_tokens":4}}});
        let answer = json!({"type":"message", "role":"assistant", "content":[{"type":"output_text","text":"answer"}]});
        let fixture = Fixture::new(
            ProviderType::OpenAiResponses,
            vec![
                stream(&[progress, completed(json!([reasoning, call]))]),
                stream(&[
                    json!({"type":"response.output_text.delta", "delta":"answer"}),
                    completed(json!([answer])),
                ]),
            ],
        );

        // Act
        let result = fixture.agent.run("read").await.unwrap();

        // Assert
        assert_eq!(result.content, "answer");
        assert_eq!(result.usage.completion_tokens, 8);
        assert!(!fixture.root.path().join("draft").exists());
        let first = fixture.request("responses");
        assert_eq!(first["store"], false);
        assert_eq!(first["tools"][0]["name"], "read");
        let second = fixture.request("responses");
        let input = &second["input"];
        assert_eq!(input.as_array().unwrap().len(), 4);
        assert_eq!(input[1], reasoning);
        assert_eq!(input[2], call);
        assert_eq!(input[3]["type"], "function_call_output");
        assert_eq!(input[3]["call_id"], "call_9");
        assert!(
            input[3]["output"]
                .as_str()
                .unwrap()
                .contains("resolve_entry")
        );
    }

    // Even valid arguments must wait for the provider to finish the call.
    #[rstest::rstest]
    #[case::incomplete("incomplete", "response.incomplete")] // <- unfinished reply
    #[case::unfinished_call("completed", "incomplete Responses output item")] // <- unfinished call
    #[tokio::test]
    async fn run_should_reject_an_unfinished_write(#[case] status: &str, #[case] expected: &str) {
        // Arrange
        let reply = stream(&[json!({
            "type": format!("response.{status}"),
            "response": {"status":status, "output":[unfinished_write()]}, // <- unfinished
        })]);
        let fixture = Fixture::new(ProviderType::OpenAiResponses, vec![reply]);

        // Act
        let error = fixture.agent.run("write").await.unwrap_err(); // <- rejected

        // Assert
        assert!(error.to_string().contains(expected), "{error}"); // <- reason
        assert!(!fixture.root.path().join("draft").exists());
    }

    fn unfinished_write() -> Value {
        json!({
            "type":"function_call", "status":"in_progress", "call_id":"pending",
            "name":"write", "arguments":r#"{"file_path":"draft","content":"test"}"#,
        })
    }

    // The transcript and the next model request must agree about the answer.
    #[rstest::rstest]
    #[case::changed(Some("revised"))] // <- differs from the streamed text
    #[case::missing(None)] // <- no final message
    #[tokio::test]
    async fn run_should_reject_a_different_final_answer(#[case] text: Option<&str>) {
        // Arrange
        let args = json!({"file_path":"created", "content":"test"});
        let mut output = vec![
            json!({"type":"function_call","call_id":"c","name":"write", "arguments":args.to_string()}),
        ];
        if let Some(text) = text {
            output.push(json!({"type":"message", "role":"assistant", "content":[{"type":"output_text", "text":text}]}));
        }

        let reply = stream(&[
            json!({"type":"response.output_text.delta", "delta":"answer"}),
            json!({"type":"response.completed", "response":{"status":"completed", "output":output}}), // <- mismatch
        ]);
        let fixture = Fixture::new(ProviderType::OpenAiResponses, vec![reply]);

        // Act
        let error = fixture.agent.run("write").await.unwrap_err(); // <- reject the turn

        // Assert
        assert!(error.to_string().contains("streamed text")); // <- no final answer
        assert!(!fixture.root.path().join("created").exists());
    }

    // Reject the whole batch before running the first tool.
    #[tokio::test]
    async fn run_should_reject_too_many_calls() {
        // Arrange
        let args = json!({"file_path":"created", "content":"test"}).to_string();
        let calls: Vec<_> = (0..=super::MAX_CALLS).map(|i|json!({"type":"function_call", "name":"write", "call_id":i.to_string(), "arguments":args})).collect(); // <- one too many
        let reply = stream(&[
            json!({"type":"response.completed", "response":{"status":"completed", "output":calls}}),
        ]);
        let fixture = Fixture::new(ProviderType::OpenAiResponses, vec![reply]);

        // Act
        let error = fixture.agent.run("write").await.unwrap_err(); // <- rejected

        // Assert
        assert!(error.to_string().contains("too many calls")); // <- call limit
        assert!(!fixture.root.path().join("created").exists());
    }

    // A bad first item must fail before we try to read the rest of the array.
    #[test]
    fn decode_should_stop_at_the_first_bad_message() {
        // Arrange
        let input = r#"[{"type":"message"}, broken]"#; // <- missing role

        // Act
        let error = serde_json::from_str::<super::Items>(input).err().unwrap(); // <- missing role

        // Assert
        assert!(error.to_string().contains("lacks role")); // <- not a syntax error at `broken`
    }

    // Reasoning items count towards the overall limit, not the tool call limit.
    #[tokio::test]
    async fn run_should_limit_the_total_number_of_items() {
        // Arrange
        let mut items = vec![json!({"type":"reasoning"}); super::MAX_ITEMS - 1];
        let args = json!({"file_path":"created", "content":"test"});
        items.push(json!({"type":"function_call", "call_id":"id", "name":"write", "arguments":args.to_string()}));
        let at_limit = serde_json::to_vec(&items).unwrap();
        items.push(json!({"type":"reasoning"})); // <- one more than allowed
        let reply = stream(&[
            json!({"type":"response.completed", "response":{"status":"completed", "output":items}}),
        ]);
        let fixture = Fixture::new(ProviderType::OpenAiResponses, vec![reply]);

        // Act
        let accepted = serde_json::from_slice::<super::Items>(&at_limit).unwrap();
        let error = fixture.agent.run("write").await.unwrap_err();

        // Assert
        assert_eq!(accepted.calls.len(), 1);
        assert!(
            error
                .to_string()
                .contains("too many Responses output items")
        );
        assert!(!fixture.root.path().join("created").exists());
    }
}
