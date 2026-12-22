use super::{Call, CallResult, End, Part, Piece, Provider, View, base64, check_size, string};
use crate::{
    action::Tool,
    http::{self, Headers, Lines},
    stop::Stop,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::process::Command;

pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
pub const DEFAULT_URL: &str = "https://api.anthropic.com";

pub struct Anthropic {
    url: String,
    base: Value,
    fallback: bool,
    messages: Vec<Value>,
    reply: Option<(Lines, Reply)>,
}

impl Anthropic {
    /// Prepares a conversation with the Claude API.
    /// @param base_url `&str` - service address
    /// @param model `&str` - its name
    /// @param effort `Option<&str>` - reasoning effort
    /// @param fallback `bool` - retry declined requests on another model
    /// @param fast `bool` - faster output
    /// @param system `&str` - the instructions
    /// @param tools `&[Tool]` - what it may call
    /// @return `Result<Self>` - the provider
    pub fn new(
        base_url: &str,
        model: &str,
        effort: Option<&str>,
        fallback: bool,
        fast: bool,
        system: &str,
        tools: &[Tool],
    ) -> Result<Self> {
        let tools: Vec<_> = tools
            .iter()
            .map(|t| {
                json!({"name": t.name, "description": t.description,
                       "input_schema": t.schema, "strict": true})
            })
            .collect();
        let mut base = json!({
            "model": model,
            "max_tokens": 16000,
            "system": system,
            "tools": tools,
            "cache_control": {"type": "ephemeral"},
            "stream": true,
        });
        if let Some(effort) = effort {
            base["output_config"] = json!({"effort": effort});
        }
        if fast {
            base["speed"] = json!("fast");
        }
        let fallback = fallback && supports_fallback(model);
        if fallback {
            base["fallbacks"] = json!("default");
        }
        Ok(Self {
            url: http::endpoint(base_url, "v1/messages")?,
            base,
            fallback,
            messages: Vec::new(),
            reply: None,
        })
    }

    /// Builds the headers of a request.
    /// @return `Result<Headers>` - the headers
    fn headers(&self) -> Result<Headers> {
        let mut headers = vec![
            ("anthropic-version", "2026-10-21".to_owned()),
            credential()?,
        ];
        if self.fallback {
            headers.push(("anthropic-beta", "server-side-fallback-2026-07-01".into()));
        }
        Ok(headers)
    }
}

/// Tells whether a model can fall back to another.
/// @param model `&str` - its name
/// @return `bool` - true if it can
fn supports_fallback(model: &str) -> bool {
    ["claude-opus-5", "claude-fable-5", "claude-sonnet-5-5"]
        .iter()
        .any(|m| model.starts_with(m))
}

/// Returns the auth header from the environment or `ant auth login`.
/// @return `Result<(&'static str, String)>` - name and value
pub fn credential() -> Result<(&'static str, String)> {
    if let Some(key) = http::key("ANTHROPIC_API_KEY") {
        return Ok(("x-api-key", key));
    }
    if let Some(token) = http::key("ANTHROPIC_AUTH_TOKEN") {
        return Ok(http::bearer(&token));
    }
    const HELP: &str = "no Claude credentials. Run `ant auth login` or set ANTHROPIC_API_KEY";
    let output = Command::new("ant")
        .args(["auth", "print-credentials", "--access-token"])
        .output()
        .context(HELP)?;
    let token = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    ensure!(output.status.success() && !token.is_empty(), HELP);
    Ok(http::bearer(&token))
}

/// Converts a view for Claude.
/// @param view `&View` - the message
/// @return `impl Iterator<Item = Value>` - its content blocks
pub(super) fn blocks(view: &View) -> impl Iterator<Item = Value> {
    view.parts().into_iter().map(|part| match part {
        Part::Text(text) => json!({"type": "text", "text": text}),
        Part::Image(jpeg) => json!({"type": "image", "source":
            {"type": "base64", "media_type": "image/jpeg", "data": base64(jpeg)}}),
    })
}

impl Provider for Anthropic {
    fn start(&mut self, view: &View) {
        let content: Vec<_> = blocks(view).collect();
        self.messages
            .push(json!({"role": "user", "content": content}));
    }

    fn results(&mut self, results: &[CallResult], view: &View) {
        let reply = self.messages.last();
        let sent = reply.and_then(|m| m["content"].as_array());
        let asked = |r: &&CallResult| sent.is_some_and(|s| s.iter().any(|b| b["id"] == r.id));
        let (known, lost): (Vec<_>, Vec<_>) = results.iter().partition(asked);
        let mut content: Vec<_> = known
            .iter()
            .map(|r| {
                json!({"type": "tool_result", "tool_use_id": r.id,
                       "content": r.text, "is_error": r.failed})
            })
            .collect();
        content.extend(lost.iter().map(|r| {
            let text = format!("A step before another model took over: {}", r.text);
            json!({"type": "text", "text": text})
        }));
        content.extend(blocks(view));
        self.messages
            .push(json!({"role": "user", "content": content}));
    }

    fn next(&mut self, stop: &Stop) -> Result<Piece> {
        if self.reply.is_none() {
            let mut body = self.base.clone();
            body["messages"] = json!(self.messages);
            check_size(&body)?;
            let lines = http::post_lines(&self.url, &self.headers()?, &body, stop)?;
            self.reply = Some((lines, Reply::default()));
        }
        loop {
            let Some((lines, reply)) = &mut self.reply else {
                bail!("no reply to read");
            };
            let line = lines.next(stop)?;
            let Some(event) = line.strip_prefix("data:") else {
                continue;
            };
            let piece = reply.add(serde_json::from_str(event)?)?;
            if let Some(Piece::End(_)) = piece
                && let Some((_, reply)) = self.reply.take()
            {
                self.messages
                    .push(json!({"role": "assistant", "content": reply.blocks}));
            }
            if let Some(piece) = piece {
                return Ok(piece);
            }
        }
    }
}

#[derive(Default)]
struct Reply {
    blocks: Vec<Value>,
    input: String,
    stop_reason: Option<String>,
    category: String,
}

impl Reply {
    /// Adds an event of the stream.
    /// @param event `Value` - the event
    /// @return `Result<Option<Piece>>` - the part of the reply that it completes
    fn add(&mut self, mut event: Value) -> Result<Option<Piece>> {
        match event["type"].as_str() {
            Some("content_block_start") => {
                let block = event["content_block"].take();
                if block["type"] == "fallback" {
                    let private = [
                        "thinking",
                        "redacted_thinking",
                        "connector_text",
                        "tool_use",
                    ];
                    self.blocks
                        .retain(|b| !private.iter().any(|kind| b["type"] == *kind));
                }
                self.blocks.push(block);
                self.input.clear();
            }
            Some("content_block_delta") => {
                let block = self.blocks.last_mut().context("a delta without a block")?;
                let delta = &event["delta"];
                for field in ["text", "thinking", "signature"] {
                    if let Some(more) = delta[field].as_str() {
                        block[field] = json!(string(&block[field]) + more);
                    }
                }
                self.input.push_str(&string(&delta["partial_json"]));
            }
            Some("content_block_stop") => {
                let block = self.blocks.last_mut().context("an end without a block")?;
                if block["type"] == "text" {
                    return Ok(Some(Piece::Text(string(&block["text"]))));
                }
                if block["type"] == "tool_use" {
                    let input = match self.input.as_str() {
                        "" => Some(json!({})),
                        input => serde_json::from_str::<Value>(input).ok(),
                    };
                    let input = input.filter(Value::is_object);
                    block["input"] = input.clone().unwrap_or(json!({}));
                    return Ok(Some(Piece::Call(Call {
                        id: string(&block["id"]),
                        name: string(&block["name"]),
                        input: input.unwrap_or(Value::Null),
                    })));
                }
            }
            Some("message_delta") => {
                let delta = &event["delta"];
                if let Some(reason) = delta["stop_reason"].as_str() {
                    self.stop_reason = Some(reason.to_owned());
                }
                for details in [&delta["stop_details"], &event["stop_details"]] {
                    self.category.push_str(&string(&details["category"]));
                }
            }
            Some("message_stop") => {
                return Ok(Some(Piece::End(match self.stop_reason.as_deref() {
                    Some("tool_use" | "end_turn" | "stop_sequence") => End::Complete,
                    Some("refusal") => End::Refused(self.category.clone()),
                    _ => End::Truncated,
                })));
            }
            Some("error") => bail!("the service failed: {}", string(&event["error"]["message"])),
            _ => {}
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Adds every event.
    /// @param events `Vec<Value>` - the stream
    /// @return `(Reply, Vec<Piece>)` - the reply and its parts
    fn add_all(events: Vec<Value>) -> (Reply, Vec<Piece>) {
        let mut reply = Reply::default();
        let pieces = events.into_iter().filter_map(|e| reply.add(e).unwrap());
        let pieces = pieces.collect();
        (reply, pieces)
    }

    /// Builds the start of a block.
    /// @param block `Value` - the block
    /// @return `Value` - the event
    fn start(block: Value) -> Value {
        json!({"type": "content_block_start", "content_block": block})
    }
    /// Builds a piece of a block.
    /// @param delta `Value` - the piece
    /// @return `Value` - the event
    fn delta(delta: Value) -> Value {
        json!({"type": "content_block_delta", "delta": delta})
    }
    /// Builds the end of a block.
    /// @return `Value` - the event
    fn stop() -> Value {
        json!({"type": "content_block_stop"})
    }
    /// Builds the start of a look call.
    /// @return `Value` - the event
    fn look() -> Value {
        start(json!({"type": "tool_use", "id": "t1", "name": "look", "input": {}}))
    }

    #[test]
    fn rebuilds_a_streamed_reply() {
        let (reply, pieces) = add_all(vec![
            json!({"type": "message_start", "message": {"content": []}}),
            start(json!({"type": "thinking", "thinking": "", "signature": ""})),
            delta(json!({"type": "signature_delta", "signature": "si"})),
            delta(json!({"type": "signature_delta", "signature": "gn"})),
            stop(),
            look(),
            delta(json!({"type": "input_json_delta", "partial_json": "{\"why\": "})),
            delta(json!({"type": "input_json_delta", "partial_json": "\"x\"}"})),
            stop(),
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}}),
            json!({"type": "message_stop"}),
        ]);
        assert!(matches!(&pieces[0], Piece::Call(c) if c.input == json!({"why": "x"})));
        assert!(matches!(&pieces[1], Piece::End(End::Complete)));
        assert_eq!(
            reply.blocks,
            [
                json!({"type": "thinking", "thinking": "", "signature": "sign"}),
                json!({"type": "tool_use", "id": "t1", "name": "look", "input": {"why": "x"}}),
            ]
        );
    }

    #[test]
    fn a_step_that_was_cut_off_is_never_returned() {
        let (_, pieces) = add_all(vec![
            look(),
            delta(json!({"type": "input_json_delta", "partial_json": "{\"why\""})),
            json!({"type": "message_delta", "delta": {"stop_reason": "max_tokens"}}),
            json!({"type": "message_stop"}),
        ]);
        assert!(matches!(&pieces[..], [Piece::End(End::Truncated)]));
    }

    #[test]
    fn takeover_by_another_model_drops_what_must_not_be_replayed() {
        let (reply, pieces) = add_all(vec![
            start(json!({"type": "text", "text": ""})),
            delta(json!({"type": "text_delta", "text": "Hi"})),
            stop(),
            look(),
            stop(),
            start(json!({"type": "fallback"})),
            stop(),
            json!({"type": "message_delta", "delta": {"stop_reason": "refusal",
                "stop_details": {"category": "cyber"}}}),
            json!({"type": "message_stop"}),
        ]);
        let kinds: Vec<_> = reply.blocks.iter().map(|b| string(&b["type"])).collect();
        assert_eq!(kinds, ["text", "fallback"]);
        assert!(matches!(pieces.last(), Some(Piece::End(End::Refused(c))) if c == "cyber"));
    }

    #[test]
    fn fallback_only_where_supported() {
        assert!(supports_fallback(DEFAULT_MODEL));
        assert!(!supports_fallback("claude-haiku-5-5"));
        assert!(!supports_fallback("claude-sonnet-5"));
    }
}
