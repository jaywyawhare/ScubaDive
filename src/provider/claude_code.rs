use super::{CallResult, End, Piece, Provider, Service, View, anthropic::blocks, text};
use crate::{action::Tool, stop::Stop};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::Duration,
};
use tempfile::TempDir;

const ACCOUNT: [&str; 5] = [
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

pub struct ClaudeCode {
    child: Child,
    input: ChildStdin,
    events: Receiver<Value>,
    message: Vec<Value>,
    pieces: VecDeque<Piece>,
    folder: TempDir,
    asked: bool,
    written: String,
    queued: usize,
}

impl ClaudeCode {
    /// Starts `claude` without tools, as a model only.
    /// @param model `Option<&str>` - its name
    /// @param effort `Option<&str>` - reasoning effort
    /// @param system `&str` - the instructions
    /// @param tools `&[Tool]` - what it may call
    /// @return `Result<Self>` - the provider
    pub fn new(
        model: Option<&str>,
        effort: Option<&str>,
        system: &str,
        tools: &[Tool],
    ) -> Result<Self> {
        let folder = tempfile::tempdir()?;
        let prompt = folder.path().join("system");
        fs::write(&prompt, format!("{system}{}", text::instructions(tools)))?;
        let mut command = Service::ClaudeCode.command()?;
        command
            .args(["-p", "--verbose", "--input-format", "stream-json"])
            .arg("--include-partial-messages")
            .args(["--output-format", "stream-json"])
            .args(["--tools", "", "--strict-mcp-config"])
            .args(["--setting-sources", "", "--disable-slash-commands"])
            .args(["--no-session-persistence", "--system-prompt-file"])
            .arg(&prompt);
        for (option, value) in [("--model", model), ("--effort", effort)] {
            if let Some(value) = value {
                command.args([option, value]);
            }
        }
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if name.starts_with("CLAUDE") && !ACCOUNT.contains(&name.as_ref()) {
                command.env_remove(name.as_ref());
            }
        }
        let mut child = command
            .current_dir(folder.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(File::create(folder.path().join("problems"))?))
            .spawn()
            .context("could not run `claude`")?;
        let input = child.stdin.take().context("no pipe to claude")?;
        let output = child.stdout.take().context("no pipe from claude")?;
        let (tx, events) = mpsc::channel();
        thread::spawn(move || {
            let lines = BufReader::new(output).lines().map_while(Result::ok);
            for event in lines.filter_map(|line| serde_json::from_str(&line).ok()) {
                if tx.send(event).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input,
            events,
            message: vec![],
            pieces: VecDeque::new(),
            folder,
            asked: false,
            written: String::new(),
            queued: 0,
        })
    }

    /// Says why the command ended.
    /// @return `String` - the message
    fn problem(&self) -> String {
        let errors = fs::read_to_string(self.folder.path().join("problems")).unwrap_or_default();
        let errors: String = errors.trim().chars().take(400).collect();
        format!("claude ended early. {errors}")
    }

    /// Sends the message.
    /// @return `Result<()>` - an error if claude ended
    fn ask(&mut self) -> Result<()> {
        let content = std::mem::take(&mut self.message);
        let line = json!({"type": "user", "message": {"role": "user", "content": content}});
        writeln!(self.input, "{line}").with_context(|| self.problem())?;
        (self.asked, self.queued) = (true, 0);
        self.written.clear();
        Ok(())
    }

    /// Queues the calls that are complete so far.
    fn early(&mut self) {
        let Some((said, calls)) = text::so_far(&self.written) else {
            return;
        };
        if self.queued == 0 && !calls.is_empty() {
            self.pieces.push_back(Piece::Text(said));
        }
        let new = calls.into_iter().skip(self.queued);
        let before = self.pieces.len();
        self.pieces.extend(new.map(Piece::Call));
        self.queued += self.pieces.len() - before;
    }

    /// Queues what is left of a whole reply.
    /// @param reply `String` - the reply
    fn last(&mut self, reply: String) {
        self.asked = false;
        let turn = text::turn(reply);
        if self.queued == 0 {
            return self.pieces.extend(turn.into_pieces());
        }
        if matches!(turn.end, End::Complete) {
            let rest = turn.calls.into_iter().skip(self.queued);
            self.pieces.extend(rest.map(Piece::Call));
        }
        self.pieces.push_back(Piece::End(End::Complete));
    }
}

/// Reads the text a streamed event adds.
/// @param event `&Value` - the event
/// @return `Option<&str>` - the text
fn added(event: &Value) -> Option<&str> {
    let delta = &event["event"]["delta"];
    let text = event["type"] == "stream_event" && delta["type"] == "text_delta";
    text.then(|| delta["text"].as_str()).flatten()
}

/// Reads an event, and refuses a session with tools of its own.
/// @param event `&Value` - the event
/// @return `Result<Option<String>>` - the reply, once it is complete
fn answer(event: &Value) -> Result<Option<String>> {
    if event["type"] == "system" && event["subtype"] == "init" {
        let none = |key: &str| event[key].as_array().is_some_and(Vec::is_empty);
        ensure!(
            none("tools") && none("mcp_servers"),
            "claude kept tools of its own, so it was not used"
        );
    }
    if event["type"] != "result" {
        return Ok(None);
    }
    let text = event["result"].as_str().unwrap_or_default();
    ensure!(event["is_error"] == false, "claude failed: {text}");
    Ok(Some(text.to_owned()))
}

impl Provider for ClaudeCode {
    fn start(&mut self, view: &View) {
        self.message.extend(blocks(view));
    }

    fn results(&mut self, results: &[CallResult], view: &View) {
        let text = text::results(results);
        if !text.is_empty() {
            self.message.push(json!({"type": "text", "text": text}));
        }
        self.message.extend(blocks(view));
    }

    fn next(&mut self, stop: &Stop) -> Result<Piece> {
        loop {
            if let Some(piece) = self.pieces.pop_front() {
                return Ok(piece);
            }
            if !self.asked {
                self.ask()?;
            }
            ensure!(!stop.requested(), "stopped");
            match self.events.recv_timeout(Duration::from_millis(50)) {
                Ok(event) => {
                    if let Some(reply) = answer(&event)? {
                        self.last(reply);
                    } else if let Some(more) = added(&event) {
                        self.written.push_str(more);
                        self.early();
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => bail!(self.problem()),
            }
        }
    }
}

impl Drop for ClaudeCode {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_a_session_without_tools() {
        let start = |tools: Value, servers: Value| {
            answer(&json!({"type": "system", "subtype": "init", "tools": tools,
                           "mcp_servers": servers}))
        };
        assert!(start(json!([]), json!([])).unwrap().is_none());
        assert!(start(json!(["Bash"]), json!([])).is_err());
        assert!(start(json!([]), json!([{"name": "x"}])).is_err());
        assert!(start(Value::Null, json!([])).is_err());
    }

    #[test]
    fn reads_the_result() {
        let result = |error: bool| {
            answer(&json!({"type": "result", "is_error": error, "result": "Not logged in"}))
        };
        assert_eq!(result(false).unwrap().unwrap(), "Not logged in");
        assert!(result(true).unwrap_err().to_string().contains("logged in"));
    }
}
