//! Sends OpenAI Chat Completions requests and reads one answer per request.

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

#[derive(Serialize)]
struct Body<'a> {
    model: &'a str,
    messages: Vec<Message<'a>>,

    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<FunctionTool<'a>>,

    #[serde(flatten)]
    sampling: Sampling,

    stream: bool,
    stream_options: StreamOptions,
}

// Parse only the fields we use. Model names and IDs repeat on every token.
#[derive(Deserialize)]
struct Chunk<'a> {
    #[serde(default, borrow, deserialize_with = "single_choice")]
    choices: Option<Choice<'a>>,

    usage: Option<Usage>,
    error: Option<Value>,
}

/// Tracks the finish reason until Chat sends `[DONE]`.
#[derive(Default)]
pub(super) struct Decoder {
    finished: bool,
}

#[derive(Deserialize)]
struct Fragment {
    index: usize,
    id: Option<String>,
    function: Option<FunctionDelta>,
}

#[derive(Deserialize)]
struct Choice<'a> {
    #[serde(default)]
    index: usize,

    #[serde(borrow)]
    delta: Delta<'a>,

    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct FunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Serialize)]
struct FunctionTool<'a> {
    r#type: &'static str,
    function: Schema<'a>,
}

#[derive(Serialize)]
#[serde(tag = "role", rename_all = "lowercase")]
enum Message<'a> {
    System {
        content: &'a str,
    },
    User {
        content: Content<'a>,
    },
    Assistant {
        content: &'a str,
        tool_calls: Vec<ToolCall<'a>>,
    },
    Tool {
        tool_call_id: &'a str,
        content: &'a str,
    },
}

#[derive(Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Deserialize)]
struct Usage {
    prompt_tokens: u64,
    completion_tokens: u64,
}

#[derive(Deserialize)]
struct Delta<'a> {
    #[serde(borrow)]
    content: Option<Text<'a>>,

    #[serde(borrow, alias = "reasoning")]
    reasoning_content: Option<Text<'a>>,

    tool_calls: Option<Fragments>,
    refusal: Option<String>,
}

#[derive(Serialize)]
struct Schema<'a> {
    name: &'a str,
    description: &'a str,
    parameters: &'a Value,

    #[serde(skip_serializing_if = "Option::is_none")]
    strict: Option<bool>,
}

#[derive(Serialize)]
struct ToolCall<'a> {
    id: &'a str,
    r#type: &'static str,
    function: Function<'a>,
}

// A single call may arrive in many pieces. Keep one entry per index rather
// than allocating a new slot for every fragment in the JSON array.
struct Fragments(Vec<(usize, Call)>);

#[derive(Serialize)]
struct Function<'a> {
    name: &'a str,
    arguments: &'a str,
}

impl Decoder {
    /// Reads the next part of the reply or checks for `[DONE]`.
    pub(super) fn decode(&mut self, data: &[u8], turn: &mut Turn) -> ToolResult<Progress> {
        if data == b"[DONE]" {
            if !self.finished {
                return Err(invalid("Chat stream ended without a finish reason"));
            }

            return Ok(Progress::Done);
        }

        let chunk: Chunk = serde_json::from_slice(data)?;
        if chunk.error.is_some() {
            return Err(invalid("Chat stream reported an error"));
        }

        if let Some(usage) = chunk.usage {
            turn.usage.prompt_tokens = usage.prompt_tokens;
            turn.usage.completion_tokens = usage.completion_tokens;
        }

        let choice = match chunk.choices {
            None => return Ok(Progress::Continue),
            Some(item) if item.index == 0 && !self.finished => item,
            _ => return Err(invalid("unexpected Chat choice")),
        };

        if choice.delta.refusal.is_some() {
            return Err(invalid("Chat request refused"));
        }

        if let Some(fragments) = choice.delta.tool_calls {
            for (index, part) in fragments.0 {
                if index == turn.calls.len() {
                    turn.calls.push(part);
                    continue;
                }

                let call = turn
                    .calls
                    .get_mut(index)
                    .ok_or_else(|| invalid("invalid Chat tool index"))?;
                call.id.push_str(&part.id);
                call.name.push_str(&part.name);
                call.arguments.push_str(&part.arguments);
            }
        }

        if let Some(reason) = choice.finish_reason {
            let expected = if turn.calls.is_empty() {
                "stop"
            } else {
                "tool_calls"
            };

            if reason != expected {
                return Err(invalid(format!("unexpected Chat finish reason: {reason}")));
            }

            self.finished = true;
        }

        if let Some(text) = choice.delta.content.filter(|s| !s.0.is_empty()) {
            return Ok(turn.append_text(text));
        }

        if let Some(text) = choice.delta.reasoning_content.filter(|s| !s.0.is_empty()) {
            return Ok(turn.thinking(text));
        }

        Ok(Progress::Continue)
    }
}

impl<'de> Deserialize<'de> for Fragments {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Pieces;
        impl<'de> Visitor<'de> for Pieces {
            type Value = Fragments;

            fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str("a list of tool call fragments")
            }

            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Fragments, S::Error> {
                let mut pieces: Vec<(usize, Call)> = Vec::new();
                while let Some(piece) = seq.next_element::<Fragment>()? {
                    if piece.index >= MAX_CALLS {
                        return Err(serde::de::Error::custom("invalid Chat tool index"));
                    }

                    let function = piece.function.unwrap_or_default();
                    let id = piece.id.unwrap_or_default();
                    let name = function.name.unwrap_or_default();
                    let arguments = function.arguments.unwrap_or_default();
                    match pieces.iter_mut().find(|(index, _)| *index == piece.index) {
                        None => pieces.push((
                            piece.index,
                            Call {
                                id,
                                name,
                                arguments,
                                ..Default::default()
                            },
                        )),
                        Some((_, call)) => {
                            call.id.push_str(&id);
                            call.name.push_str(&name);
                            call.arguments.push_str(&arguments);
                        }
                    }
                }

                Ok(Fragments(pieces))
            }
        }

        input.deserialize_seq(Pieces)
    }
}

/// Borrows Chat messages, tool results and schemas during encoding.
pub(super) fn encode(request: &Request<'_>) -> ToolResult<Vec<u8>> {
    let mut messages = Vec::with_capacity(2 + 2 * request.history.len());
    if !request.agent.system.is_empty() {
        messages.push(Message::System {
            content: &request.agent.system,
        });
    }

    messages.push(Message::User {
        content: request.input(Api::Chat)?,
    });
    for turn in request.history {
        let mut calls = Vec::with_capacity(turn.calls.len());
        for call in &turn.calls {
            calls.push(ToolCall {
                id: &call.id,
                r#type: "function",
                function: Function {
                    name: &call.name,
                    arguments: &call.arguments,
                },
            });
        }

        messages.push(Message::Assistant {
            content: &turn.text,
            tool_calls: calls,
        });
        for call in &turn.calls {
            messages.push(Message::Tool {
                tool_call_id: &call.id,
                content: &call.output,
            });
        }
    }

    let tools = request
        .agent
        .tools()
        .map(|tool| FunctionTool {
            r#type: "function",
            function: Schema {
                name: &tool.name,
                description: &tool.description,
                parameters: &tool.parameters_json_schema,
                strict: tool.strict,
            },
        })
        .collect();
    let body = Body {
        model: request.agent.selection.model(),
        messages,
        tools,
        sampling: request.sampling(),
        stream: true,
        stream_options: StreamOptions {
            include_usage: true,
        },
    };
    request.encode(&body)
}

// We request one completion. Decode [choice] or the final usage-only []
// directly instead of allocating a vector for every streamed token.
fn single_choice<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<Choice<'de>>, D::Error> {
    struct Single;

    impl<'de> Visitor<'de> for Single {
        type Value = Option<Choice<'de>>;

        fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str("at most one Chat choice")
        }

        fn visit_seq<S: SeqAccess<'de>>(self, mut choices: S) -> Result<Self::Value, S::Error> {
            let first = choices.next_element()?;
            if first.is_some() && choices.next_element::<serde::de::IgnoredAny>()?.is_some() {
                return Err(serde::de::Error::custom("unexpected extra Chat choice"));
            }

            Ok(first)
        }
    }

    input.deserialize_seq(Single)
}

#[cfg(test)]
mod tests {
    use crate::test_helpers::http::{Fixture, stream};
    use crate::test_helpers::{context, runtime, server::Server};
    use crate::{Part, Prompt};
    use core::time::Duration;
    use futures_util::StreamExt;
    use reloaded_code_core::hooks::*;
    use reloaded_code_core::models::ProviderType;
    use rstest::rstest;
    use serde_json::{Value, json};
    const DONE: &str = "data: [DONE]\n\n";

    fn delta(delta: Value, finish: Option<&str>) -> Value {
        json!({"choices":[{"index":0, "delta":delta, "finish_reason":finish}]})
    }

    #[tokio::test]
    async fn run_should_correlate_interleaved_function_fragments() {
        // Arrange
        let calls = stream(&[
            delta(
                json!({"tool_calls":[
                    {"index":0, "id":"call_", "function":{"name":"re", "arguments":"{\"file_path\":"}},
                    {"index":1, "id":"call_b", "function":{"name":"read", "arguments":"{"}}
                ]}),
                None,
            ),
            delta(
                json!({"tool_calls":[
                    {"index":1, "function":{"arguments":"\"file_path\":\"missing\"}"}},
                    {"index":0, "id":"a", "function":{"name":"ad", "arguments":"\"source\"}"}}
                ]}),
                Some("tool_calls"),
            ),
        ]) + DONE;
        let answer = stream(&[
            delta(json!({"content":"answer"}), Some("stop")),
            json!({"choices":[], "usage":{"prompt_tokens":11, "completion_tokens":3}}),
        ]) + DONE;
        let fixture = Fixture::new(ProviderType::OpenAiCompletions, vec![calls, answer]);

        // Act
        let result = fixture.agent.run("read").await.unwrap();

        // Assert
        assert_eq!(result.content, "answer");
        assert_eq!(result.usage.prompt_tokens, 11);
        let first = fixture.request("chat/completions");
        assert_eq!(first["tools"][0]["function"]["name"], "read");
        let second = fixture.request("chat/completions");
        let messages = &second["messages"];
        assert_eq!(messages[2]["tool_calls"][0]["function"]["name"], "read");
        assert_eq!(messages[3]["role"], "tool");
        assert_eq!(messages[3]["tool_call_id"], "call_a");
        assert!(
            messages[3]["content"]
                .as_str()
                .unwrap()
                .contains("resolve_entry")
        );
        assert_eq!(messages[4]["tool_call_id"], "call_b");
        assert!(
            !messages[4]["content"]
                .as_str()
                .unwrap()
                .contains("resolve_entry")
        );
    }

    #[rstest]
    #[case::unexpected_eof(Some("tool_calls"), "")] // <- missing terminal marker
    #[case::no_finish_reason(None, DONE)] // <- missing reason
    #[case::truncated(Some("length"), DONE)] // <- length limit
    #[case::error(Some("tool_calls"), "data: {\"error\":{}}\n\ndata: [DONE]\n\n")] // <- stream failure
    #[case::bad_json(Some("tool_calls"), "data: {\n\ndata: [DONE]\n\n")] // <- malformed event
    #[tokio::test]
    async fn run_should_not_write_when_stream_fails(
        #[case] finish: Option<&str>,
        #[case] end: &str,
    ) {
        // Arrange
        let call = json!({"index":0, "id":"c", "function":{"name":"write", "arguments":json!({"file_path":"created", "content":"test"}).to_string()}});
        let reply = stream(&[delta(json!({"tool_calls":[call]}), finish)]) + end; // <- incomplete turn
        let fixture = Fixture::new(ProviderType::OpenAiCompletions, vec![reply]);

        // Act
        let result = fixture.agent.run("write").await; // <- reject before execution

        // Assert
        assert!(result.is_err()); // <- no final answer
        assert!(!fixture.root.path().join("created").exists());
    }

    #[cfg(feature = "webfetch")]
    #[tokio::test]
    async fn webfetch_should_not_send_the_model_key() {
        // Arrange
        let web = crate::test_helpers::server::Server::start(vec!["page contents".into()]);
        let args = json!({"url":web.url});
        let call =
            json!({"index":0,"id":"c","function":{"name":"webfetch","arguments":args.to_string()}});
        let replies = vec![
            stream(&[delta(json!({"tool_calls":[call]}), Some("tool_calls"))]) + DONE,
            stream(&[delta(json!({"content":"done"}), Some("stop"))]) + DONE,
        ];
        let fixture = Fixture::with_permissions(
            ProviderType::OpenAiCompletions,
            replies,
            "  webfetch: allow",
        );
        assert!(fixture.agent.context.web.get().is_none());

        // Act
        let result = fixture.agent.run("fetch").await.unwrap();

        // Assert
        assert_eq!(result.content, "done");
        fixture.request("chat/completions");
        let (headers, _) = web.request();
        assert!(!headers.to_ascii_lowercase().contains("authorization:"));
        let next = fixture.request("chat/completions");
        assert!(
            next["messages"][3]["content"]
                .as_str()
                .unwrap()
                .ends_with("page contents")
        );
    }

    struct Configure;
    impl RunConfigHook for Configure {
        fn configure<'a>(
            &'a self,
            _: &'a HookRunContext<'a>,
            config: &'a mut RunConfig,
        ) -> RunConfigHookFuture<'a> {
            Box::pin(async move {
                config.system_prompt = Some("prefix".into());
                config.model_settings_overrides = Some(ModelSettingsOverrides {
                    temperature: Some(0.25),
                    top_p: None,
                });
                Ok(())
            })
        }
    }

    // The server waits for the client to read the first word before sending the rest.
    #[tokio::test]
    async fn stream_should_publish_text_before_the_reply_ends() {
        // Arrange
        let first = stream(&[delta(json!({"content":"hello"}), None)]);
        let rest = stream(&[delta(json!({"content":" world"}), Some("stop"))]) + DONE;
        let (server, resume) = Server::paused(first, rest);
        let root = tempfile::tempdir().unwrap();
        let hooks = HookSet::builder().run_config_hook(Configure).build();
        let mut defaults = crate::AgentDefaults::with_model("fixture/team/model");
        defaults.top_p = Some(0.5);
        let build = context(
            root.path(),
            runtime("  read: allow").hooks(hooks).defaults(defaults),
            ProviderType::OpenAiCompletions,
            &server.url,
            &[],
            "",
        );
        let agent = build.build("agent").unwrap();
        let prompt = Prompt::Parts(vec![
            Part::Text("look".into()),
            Part::Image {
                media_type: "image/png".into(),
                data: vec![1, 2, 3],
            },
        ]);

        // Act
        let mut events = agent.run_stream(prompt).await.unwrap();
        let first = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(event) = events.next().await {
                if let RunEvent::TextDelta { text } = event.unwrap() {
                    return text;
                }
            }

            panic!("missing first word");
        })
        .await
        .unwrap();
        resume.send(()).unwrap();
        let mut transcript = Vec::new();
        while let Some(event) = events.next().await {
            if let RunEvent::RunComplete { messages, .. } = event.unwrap() {
                transcript = messages;
            }
        }

        // Assert
        assert_eq!(first, "hello");
        let (headers, body) = server.request();
        assert!(!headers.to_ascii_lowercase().contains("authorization:"));
        let request: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(request["temperature"], 0.25);
        assert_eq!(request["top_p"], 0.5);
        let parts = &request["messages"][1]["content"];
        assert_eq!(parts[0]["text"], "prefix\n\n");
        assert_eq!(parts[1]["text"], "look");
        assert_eq!(parts[2]["image_url"]["url"], "data:image/png;base64,AQID");
        let summary: Value = serde_json::from_str(transcript[1].text.as_ref().unwrap()).unwrap();
        assert_eq!(
            summary[2],
            json!({"type":"image","media_type":"image/png","bytes":3})
        );
        assert_eq!(transcript[2].text.as_deref(), Some("hello world"));
    }

    // Escaping quotes and newlines counts against the limit on the next request.
    #[tokio::test]
    async fn request_limit_should_count_escaped_tool_results() {
        // Arrange
        let read = json!({"index":0,"id":"r","function":{"name":"read","arguments":r#"{"file_path":"source"}"#}});
        let first = stream(&[delta(json!({"tool_calls":[read]}), Some("tool_calls"))]) + DONE;
        let last = stream(&[delta(json!({"content":"done"}), Some("stop"))]) + DONE;
        let server = Server::start(vec![
            first.clone(),
            last.clone(),
            first.clone(),
            last,
            first,
        ]);
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("source"), "\"\n".repeat(12)).unwrap();
        let build = context(
            root.path(),
            runtime("  read: allow"),
            ProviderType::OpenAiCompletions,
            &server.url,
            &[],
            "",
        );
        let prompt = Prompt::Parts(vec![
            Part::Text("read".into()),
            Part::Image {
                media_type: "image/png".into(),
                data: vec![1, 2, 3],
            },
        ]);
        build
            .build("agent")
            .unwrap()
            .run(prompt.clone())
            .await
            .unwrap();
        server.request();
        let (_, body) = server.request();

        // Act
        let exact = build
            .clone()
            .with_byte_limits(usize::MAX, body.len())
            .build("agent")
            .unwrap()
            .run(prompt.clone())
            .await;
        let short = build
            .with_byte_limits(usize::MAX, body.len() - 1)
            .build("agent")
            .unwrap()
            .run(prompt)
            .await; // <- short by one

        // Assert
        assert_eq!(exact.unwrap().content, "done");
        assert!(short.unwrap_err().to_string().contains("request exceeds")); // <- before a sixth request
    }

    #[test]
    fn decode_should_count_calls_instead_of_fragments() {
        // Arrange
        let mut pieces =
            vec![json!({"index":0,"id":"r","function":{"name":"read","arguments":"{"}})];
        pieces.extend((0..256).map(|_| json!({"index":0,"function":{"arguments":" "}})));
        pieces.push(json!({"index":0,"function":{"arguments":"}"}}));
        let data = delta(json!({"tool_calls":pieces}), Some("tool_calls"));
        let mut turn = super::Turn::default();

        // Act
        super::Decoder::default()
            .decode(&serde_json::to_vec(&data).unwrap(), &mut turn)
            .unwrap();

        // Assert
        assert_eq!(turn.validate().unwrap(), [json!({})]);
    }
}
