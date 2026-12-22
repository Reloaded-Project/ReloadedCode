//! Reads server-sent events (SSE) even when a read splits a UTF-8 character.

use super::{Api, Turn, invalid, transport::http_error};
use bytes::{Buf, Bytes};
use reloaded_code_core::{RunEvent, ToolResult};
use serde::Deserialize;
use std::borrow::Cow;

const MAX_EVENT_BYTES: usize = 8 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// Result of decoding a single protocol event.
pub(super) enum Progress {
    Event(RunEvent),
    Continue,
    Done,
}

/// Reads one event at a time without a background task.
pub(crate) struct Reader {
    response: reqwest::Response,
    chunk: Bytes,
    bytes: usize,
    frame: Frame,
    decoder: Decoder,
    done: bool,
}

/// Plain JSON text borrows the event buffer.
/// Escaped text needs its own buffer.
#[derive(Deserialize)]
#[serde(transparent)]
pub(super) struct Text<'a>(#[serde(borrow)] pub Cow<'a, str>);

enum Decoder {
    #[cfg(feature = "openai-completions")]
    Chat(super::chat::Decoder),

    #[cfg(feature = "openai-responses")]
    Responses(super::responses::Decoder),

    #[cfg(feature = "anthropic")]
    Anthropic(super::anthropic::Decoder),
}

#[derive(Default)]
struct Frame {
    line: Vec<u8>,
    data: Vec<u8>,
    skip_lf: bool,
}

impl Reader {
    /// Starts reading a response with the matching protocol decoder.
    pub(super) fn new(response: reqwest::Response, api: Api) -> Self {
        let decoder = match api {
            #[cfg(feature = "openai-completions")]
            Api::Chat => Decoder::Chat(Default::default()),
            #[cfg(feature = "openai-responses")]
            Api::Responses => Decoder::Responses(Default::default()),
            #[cfg(feature = "anthropic")]
            Api::Anthropic => Decoder::Anthropic(Default::default()),
        };

        Self {
            response,
            decoder,
            frame: Frame::default(),
            bytes: 0,
            chunk: Bytes::new(),
            done: false,
        }
    }

    /// Reads until the next event, the end of the reply or an error.
    pub(super) async fn next(&mut self, turn: &mut Turn) -> ToolResult<Option<RunEvent>> {
        while !self.done {
            if !self.frame.read(&mut self.chunk)? {
                self.chunk = self
                    .response
                    .chunk()
                    .await
                    .map_err(http_error)?
                    .ok_or_else(|| invalid("incomplete model event stream"))?;
                self.bytes = self.bytes.saturating_add(self.chunk.len());
                if self.bytes > MAX_RESPONSE_BYTES {
                    return Err(invalid("model response exceeds 64 MiB"));
                }

                continue;
            }

            let data = &self.frame.data;
            let progress = match &mut self.decoder {
                #[cfg(feature = "openai-completions")]
                Decoder::Chat(chat) => chat.decode(data, turn)?,
                #[cfg(feature = "openai-responses")]
                Decoder::Responses(responses) => responses.decode(data, turn)?,
                #[cfg(feature = "anthropic")]
                Decoder::Anthropic(anthropic) => anthropic.decode(data, turn)?,
            };

            self.frame.data.clear();
            match progress {
                Progress::Event(event) => return Ok(Some(event)),
                Progress::Continue => (),
                Progress::Done => self.done = true,
            }
        }

        Ok(None)
    }
}

impl Frame {
    // Consume only the next event. Advancing Bytes leaves unread data in place.
    fn read(&mut self, chunk: &mut Bytes) -> ToolResult<bool> {
        while !chunk.is_empty() {
            if self.skip_lf {
                self.skip_lf = false;
                if chunk[0] == b'\n' {
                    chunk.advance(1);
                    continue;
                }
            }

            let end = memchr::memchr2(b'\r', b'\n', chunk).unwrap_or(chunk.len());
            if self.line.len() + self.data.len() + end > MAX_EVENT_BYTES {
                return Err(invalid("model event exceeds 8 MiB"));
            }

            if end == chunk.len() {
                self.line.extend_from_slice(chunk);
                chunk.advance(end);
                return Ok(false);
            }

            let line = if self.line.is_empty() {
                &chunk[..end]
            } else {
                self.line.extend_from_slice(&chunk[..end]);
                self.line.as_slice()
            };

            let complete = line.is_empty() && !self.data.is_empty();
            if let Some(data) = line.strip_prefix(b"data:") {
                if !self.data.is_empty() {
                    self.data.push(b'\n');
                }

                self.data
                    .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
            }

            self.line.clear();
            self.skip_lf = chunk[end] == b'\r';
            chunk.advance(end + 1);
            if complete {
                return Ok(true);
            }
        }

        Ok(false)
    }
}

impl Turn {
    /// Always collect the answer, but only build events for a stream.
    pub(super) fn append_text(&mut self, text: Text<'_>) -> Progress {
        self.text.push_str(&text.0);
        if self.publish {
            return Progress::Event(RunEvent::TextDelta {
                text: text.0.into_owned(),
            });
        }

        Progress::Continue
    }

    /// Only streams show reasoning as it arrives.
    pub(super) fn thinking(&self, text: Text<'_>) -> Progress {
        if self.publish {
            return Progress::Event(RunEvent::ThinkingDelta {
                text: text.0.into_owned(),
            });
        }

        Progress::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_should_join_data_when_every_byte_is_split() {
        // Arrange
        let bytes = ": ping\r\nevent: reply\r\ndata: {\r\ndata: \"text\":\"💡\"}\r\n\r\n";
        let mut frame = Frame::default();
        let mut events = Vec::new();

        // Act
        for byte in bytes.as_bytes() {
            if frame.read(&mut Bytes::copy_from_slice(&[*byte])).unwrap() {
                events.push(core::mem::take(&mut frame.data));
            }
        }

        // Assert
        assert_eq!(events, ["{\n\"text\":\"💡\"}".as_bytes()]);
    }
}
