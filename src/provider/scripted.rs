use super::{Call, CallResult, End, Piece, Provider, View};
use crate::stop::Stop;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::VecDeque;

pub struct Scripted {
    pieces: VecDeque<Piece>,
    failed: Option<String>,
}

impl Scripted {
    /// Prepares steps that need no model.
    /// @param steps `Vec<(&str, Value)>` - tool names and arguments
    /// @return `Self` - the provider
    pub fn new(steps: Vec<(&str, Value)>) -> Self {
        let pieces = steps
            .into_iter()
            .flat_map(|(name, input)| turn(name, input));
        Self {
            pieces: pieces.collect(),
            failed: None,
        }
    }
}

/// Builds a reply with one call.
/// @param name `&str` - tool name
/// @param input `Value` - tool arguments
/// @return `[Piece; 2]` - its pieces
fn turn(name: &str, input: Value) -> [Piece; 2] {
    let call = Call {
        id: "1".into(),
        name: name.into(),
        input,
    };
    [Piece::Call(call), Piece::End(End::Complete)]
}

impl Provider for Scripted {
    fn start(&mut self, _: &View) {}

    fn results(&mut self, results: &[CallResult], _: &View) {
        let failed = results.iter().find(|r| r.failed);
        self.failed = self.failed.take().or(failed.map(|r| r.text.clone()));
    }

    fn next(&mut self, _: &Stop) -> Result<Piece> {
        if self.pieces.is_empty() || self.failed.is_some() {
            let summary = self.failed.clone().unwrap_or("Done.".into());
            let input = json!({"success": self.failed.is_none(), "summary": summary});
            self.pieces = turn("finish", input).into();
            self.failed = None;
        }
        self.pieces.pop_front().context("the script ran out")
    }
}
