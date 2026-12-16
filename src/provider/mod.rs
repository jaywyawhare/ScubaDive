mod anthropic;
mod claude_code;
mod codex;
mod openai;
mod scripted;
mod text;

pub use anthropic::{Anthropic, DEFAULT_MODEL, DEFAULT_URL, credential};
pub use claude_code::ClaudeCode;
pub use openai::OpenAi;
pub use scripted::Scripted;

use crate::{stop::Stop, video::Frame};
use anyhow::{Context, Result, ensure};
use base64::{Engine, prelude::BASE64_STANDARD};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::VecDeque,
    env::{self, consts::EXE_SUFFIX},
    process::{Command, Stdio},
};

const MAX_REQUEST_BYTES: usize = 28_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
pub enum Service {
    /// Your Claude Code, through the signed-in `claude` command.
    ClaudeCode,
    /// Your Codex, through the signed-in `codex` command.
    Codex,
    /// The Claude API.
    Anthropic,
    Openai,
    Gemini,
    Openrouter,
    Ollama,
    /// A short show without a model; nothing is clicked.
    Demo,
    /// Any other OpenAI-compatible server. Key: SCUBADIVE_API_KEY.
    Custom,
}

/// A coding agent that people already have and are signed in to.
struct Harness {
    command: &'static str,
    status: &'static [&'static str],
    login: &'static str,
}

impl Service {
    pub const HARNESSES: [Self; 2] = [Self::ClaudeCode, Self::Codex];

    fn harness(self) -> Option<Harness> {
        match self {
            Self::ClaudeCode => Some(Harness {
                command: "claude",
                status: &["auth", "status"],
                login: "claude auth login",
            }),
            Self::Codex => Some(Harness {
                command: "codex",
                status: &["login", "status"],
                login: "codex login",
            }),
            _ => None,
        }
    }

    /// Returns the first coding agent on this computer, or else the Claude API.
    pub fn detect() -> Self {
        let mut found = Self::HARNESSES.into_iter().filter(|s| s.command().is_ok());
        found.next().unwrap_or(Self::Anthropic)
    }

    /// Finds the command of a coding agent.
    pub fn command(self) -> Result<Command> {
        let name = self
            .harness()
            .context("this provider has no command")?
            .command;
        let folders = env::var_os("PATH").unwrap_or_default();
        let names = [format!("{name}{EXE_SUFFIX}"), format!("{name}.cmd")];
        let names = &names[..if cfg!(windows) { 2 } else { 1 }];
        let mut files =
            env::split_paths(&folders).flat_map(|f| names.iter().map(move |n| f.join(n)));
        let file = files.find(|f| f.is_file());
        Ok(Command::new(
            file.with_context(|| format!("no `{name}` command found"))?,
        ))
    }

    /// Checks that a coding agent is installed and signed in.
    pub fn check(self) -> Result<()> {
        let harness = self.harness().context("this provider has no command")?;
        let status = self
            .command()?
            .args(harness.status)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        ensure!(status.success(), "not signed in; run `{}`", harness.login);
        Ok(())
    }

    /// Returns the default address and the key variable.
    pub fn preset(self) -> (Option<&'static str>, Option<&'static str>) {
        match self {
            Self::Anthropic => (Some(DEFAULT_URL), Some("ANTHROPIC_API_KEY")),
            Self::Openai => (Some("https://api.openai.com/v1"), Some("OPENAI_API_KEY")),
            Self::Gemini => (
                Some("https://generativelanguage.googleapis.com/v1beta/openai"),
                Some("GEMINI_API_KEY"),
            ),
            Self::Openrouter => (
                Some("https://openrouter.ai/api/v1"),
                Some("OPENROUTER_API_KEY"),
            ),
            Self::Ollama => (Some("http://localhost:11434/v1"), None),
            Self::ClaudeCode | Self::Codex | Self::Demo => (None, None),
            Self::Custom => (None, Some("SCUBADIVE_API_KEY")),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Anthropic => "Claude API",
            Self::Openai => "OpenAI",
            Self::Gemini => "Gemini",
            Self::Openrouter => "OpenRouter",
            Self::Ollama => "Ollama",
            Self::Demo => "Demo",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub input: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    Complete,
    Truncated,
    Malformed(String),
    Refused(String),
}

#[derive(Debug, Clone)]
pub struct Turn {
    pub text: String,
    pub calls: Vec<Call>,
    pub end: End,
}

/// Part of a reply, as soon as it is complete.
#[derive(Debug, Clone)]
pub enum Piece {
    Text(String),
    Call(Call),
    End(End),
}

impl Turn {
    /// Splits a whole reply; one that did not complete has no usable calls.
    pub fn into_pieces(self) -> VecDeque<Piece> {
        let calls = match self.end {
            End::Complete => self.calls,
            _ => vec![],
        };
        let mut pieces = VecDeque::from([Piece::Text(self.text)]);
        pieces.extend(calls.into_iter().map(Piece::Call));
        pieces.push_back(Piece::End(self.end));
        pieces
    }
}

#[derive(Debug, Clone)]
pub struct CallResult {
    pub id: String,
    pub text: String,
    pub failed: bool,
}

impl CallResult {
    fn said(&self) -> String {
        let status = if self.failed { "Error: " } else { "" };
        format!("{status}{}", self.text)
    }
}

#[derive(Debug, Clone, Default)]
pub struct View {
    pub caption: String,
    pub frames: Vec<Frame>,
    pub screenshot: Vec<u8>,
}

enum Part<'a> {
    Text(String),
    Image(&'a [u8]),
}

impl View {
    fn parts(&self) -> Vec<Part<'_>> {
        let mut parts = Vec::new();
        for f in &self.frames {
            let age = f.age.as_secs_f32();
            parts.push(Part::Text(format!("Video frame from {age:.1} s ago:")));
            parts.push(Part::Image(&f.jpeg));
        }
        parts.push(Part::Text(self.caption.clone()));
        parts.push(Part::Image(&self.screenshot));
        parts
    }
}

pub trait Provider {
    /// Adds the first message, with the task in its caption.
    fn start(&mut self, view: &View);
    /// Answers every call of the last turn and shows the new state.
    fn results(&mut self, results: &[CallResult], view: &View);
    /// Returns the next part of the model's reply, asking for one if needed.
    fn next(&mut self, stop: &Stop) -> Result<Piece>;
    /// Returns a whole reply.
    fn turn(&mut self, stop: &Stop) -> Result<Turn> {
        let (mut text, mut calls) = (String::new(), vec![]);
        loop {
            match self.next(stop)? {
                Piece::Text(more) => text.push_str(&more),
                Piece::Call(call) => calls.push(call),
                Piece::End(end) => return Ok(Turn { text, calls, end }),
            }
        }
    }
}

fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

pub fn base64(jpeg: &[u8]) -> String {
    BASE64_STANDARD.encode(jpeg)
}

fn check_size(body: &Value) -> Result<()> {
    let size = serde_json::to_string(body)?.len();
    ensure!(
        size <= MAX_REQUEST_BYTES,
        "the conversation is too large to continue; start a new task for the rest"
    );
    Ok(())
}
