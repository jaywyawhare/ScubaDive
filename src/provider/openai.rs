use super::{
    Call, CallResult, End, Part, Piece, Provider, Turn, View, base64, check_size, codex, string,
    text,
};
use crate::{action::Tool, http, stop::Stop};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::VecDeque;

const KEEP_VIEWS: usize = 3;

pub struct OpenAi {
    url: Option<String>,
    key: Option<String>,
    base: Value,
    text_calls: bool,
    messages: Vec<Value>,
    pieces: VecDeque<Piece>,
}

impl OpenAi {
    /// Prepares a conversation with an OpenAI-compatible service.
    /// @param base_url `Option<&str>` - service address, or none for `codex`
    /// @param key `Option<String>` - its key
    /// @param model `&str` - its name
    /// @param effort `Option<&str>` - reasoning effort
    /// @param system `&str` - the instructions
    /// @param tools `&[Tool]` - what it may call
    /// @param text_calls `bool` - read calls from the text
    /// @return `Result<Self>` - the provider
    pub fn new(
        base_url: Option<&str>,
        key: Option<String>,
        model: &str,
        effort: Option<&str>,
        system: &str,
        tools: &[Tool],
        text_calls: bool,
    ) -> Result<Self> {
        let mut system = system.to_owned();
        if text_calls {
            system.push_str(&text::instructions(tools));
        }
        let tools: Vec<_> = tools
            .iter()
            .map(|t| {
                json!({"type": "function", "function": {"name": t.name,
                       "description": t.description, "parameters": t.schema}})
            })
            .collect();
        let mut base = json!({"model": model});
        if !text_calls {
            base["tools"] = json!(tools);
        }
        if let Some(effort) = effort {
            base["reasoning_effort"] = json!(effort);
        }
        Ok(Self {
            url: base_url
                .map(|url| http::endpoint(url, "chat/completions"))
                .transpose()?,
            key,
            base,
            text_calls,
            messages: vec![json!({"role": "system", "content": system})],
            pieces: VecDeque::new(),
        })
    }

    /// Sends the conversation and waits for the reply.
    /// @param stop `&Stop` - ends the wait early
    /// @return `Result<Turn>` - the reply
    fn reply(&mut self, stop: &Stop) -> Result<Turn> {
        let mut body = self.base.clone();
        body["messages"] = json!(self.messages);
        check_size(&body)?;
        let headers = http::authorization(self.key.as_deref());
        let mut reply = match &self.url {
            Some(url) => http::post(url, &headers, &body, stop)?,
            None => codex::reply(&body, stop)?,
        };
        let mut turn = parse(&reply)?;
        if self.text_calls && turn.end == End::Complete {
            turn = text::turn(turn.text);
        }
        self.messages.push(reply["choices"][0]["message"].take());
        Ok(turn)
    }

    /// Adds a message and drops older images.
    /// @param intro `&str` - text before it
    /// @param view `&View` - the message
    fn push_view(&mut self, intro: &str, view: &View) {
        let mut content: Vec<_> = view
            .parts()
            .into_iter()
            .map(|part| match part {
                Part::Text(text) => json!({"type": "text", "text": text}),
                Part::Image(jpeg) => json!({"type": "image_url", "image_url":
                    {"url": format!("data:image/jpeg;base64,{}", base64(jpeg))}}),
            })
            .collect();
        if !intro.is_empty() {
            content.insert(0, json!({"type": "text", "text": intro}));
        }
        self.messages
            .push(json!({"role": "user", "content": content}));
        let views = self.messages.iter_mut().rev();
        let views = views.filter_map(|m| match m["role"].as_str() {
            Some("user") => m["content"].as_array_mut(),
            _ => None,
        });
        for old in views.skip(KEEP_VIEWS).flatten() {
            if old["type"] == "image_url" {
                *old = json!({"type": "text", "text": "[older image removed]"});
            }
        }
    }
}

impl Provider for OpenAi {
    fn start(&mut self, view: &View) {
        self.push_view("", view);
    }

    fn results(&mut self, results: &[CallResult], view: &View) {
        if self.text_calls {
            return self.push_view(&text::results(results), view);
        }
        self.messages.extend(
            results
                .iter()
                .map(|r| json!({"role": "tool", "tool_call_id": r.id, "content": r.said()})),
        );
        self.push_view("", view);
    }

    fn next(&mut self, stop: &Stop) -> Result<Piece> {
        if self.pieces.is_empty() {
            self.pieces = self.reply(stop)?.into_pieces();
        }
        self.pieces.pop_front().context("empty reply")
    }
}

/// Reads a reply.
/// @param reply `&Value` - JSON from the service
/// @return `Result<Turn>` - the reply
fn parse(reply: &Value) -> Result<Turn> {
    let choice = reply["choices"].get(0).context("reply has no choices")?;
    let message = &choice["message"];
    let calls: Vec<_> = message["tool_calls"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let arguments = &c["function"]["arguments"];
            Call {
                id: string(&c["id"]),
                name: string(&c["function"]["name"]),
                input: match arguments.as_str() {
                    Some(text) => serde_json::from_str(text).unwrap_or(Value::Null),
                    None => arguments.clone(),
                },
            }
        })
        .collect();
    let end = match (
        choice["finish_reason"].as_str(),
        message["refusal"].as_str(),
    ) {
        (_, Some(refusal)) if !refusal.is_empty() => End::Refused(refusal.to_owned()),
        (Some("content_filter"), _) => End::Refused("content filter".into()),
        (Some("length"), _) => End::Truncated,
        _ => End::Complete,
    };
    Ok(Turn {
        text: string(&message["content"]),
        calls,
        end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_string_and_broken_arguments() {
        let turn = parse(
            &json!({"choices": [{"finish_reason": "tool_calls", "message": {
            "role": "assistant", "content": null, "tool_calls": [
                {"id": "a", "function": {"name": "wait", "arguments": "{\"ms\": 5}"}},
                {"id": "b", "function": {"name": "wait", "arguments": "{\"ms\": "}}]}}]}),
        )
        .unwrap();
        assert_eq!(turn.calls[0].input, json!({"ms": 5}));
        assert_eq!(turn.calls[1].input, Value::Null);
        assert_eq!(turn.end, End::Complete);
    }

    #[test]
    fn keeps_only_recent_images() {
        let mut p =
            OpenAi::new(Some("http://localhost:1"), None, "m", None, "s", &[], false).unwrap();
        for _ in 0..6 {
            p.push_view("", &View::default());
        }
        let images = |m: &Value| m["content"][1]["type"] == "image_url";
        assert_eq!(p.messages.iter().filter(|m| images(m)).count(), KEEP_VIEWS);
        assert!(images(&p.messages[6]) && !images(&p.messages[1]));
    }
}
