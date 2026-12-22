use super::Service;
use crate::stop::Stop;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    process::Stdio,
    time::Duration,
};

const OFF: [&str; 14] = [
    "shell_tool",
    "unified_exec",
    "apps",
    "browser_use",
    "browser_use_external",
    "computer_use",
    "hooks",
    "image_generation",
    "in_app_browser",
    "memories",
    "multi_agent",
    "plugins",
    "skill_mcp_dependency_install",
    "tool_suggest",
];

/// Answers a chat request with the `codex` command.
/// @param body `&Value` - the request
/// @param stop `&Stop` - ends the wait early
/// @return `Result<Value>` - the reply, as from a chat service
pub(super) fn reply(body: &Value, stop: &Stop) -> Result<Value> {
    let folder = tempfile::tempdir()?;
    let mut prompt = String::new();
    let mut command = Service::Codex.command()?;
    command
        .args([
            "exec",
            "--ephemeral",
            "--ignore-user-config",
            "--ignore-rules",
        ])
        .args(["--skip-git-repo-check", "--sandbox", "read-only", "--json"])
        .args(["-c", "web_search=\"disabled\""]);
    for feature in OFF {
        command.args(["--disable", feature]);
    }
    if let Some(model) = body["model"].as_str().filter(|m| !m.is_empty()) {
        command.args(["--model", model]);
    }
    if let Some(effort) = body["reasoning_effort"].as_str() {
        command.args(["-c", &format!("model_reasoning_effort={}", json!(effort))]);
    }
    let mut images = 0;
    for message in body["messages"].as_array().into_iter().flatten() {
        let speaker = match message["role"].as_str() {
            Some("system") => "Instructions",
            Some("assistant") => "Your earlier reply",
            _ => "ScubaDive",
        };
        prompt.push_str(&format!("\n\n## {speaker}\n"));
        if let Some(text) = message["content"].as_str() {
            prompt.push_str(text);
        }
        for part in message["content"].as_array().into_iter().flatten() {
            if let Some(text) = part["text"].as_str() {
                prompt.push_str(&format!("\n{text}"));
            }
            let url = part["image_url"]["url"].as_str();
            if let Some((_, data)) = url.and_then(|u| u.split_once(";base64,")) {
                images += 1;
                let file = folder.path().join(format!("{images}.jpg"));
                fs::write(&file, BASE64_STANDARD.decode(data)?)?;
                command.arg("--image").arg(&file);
                prompt.push_str(&format!("\n[attached image {images}]"));
            }
        }
    }
    prompt.push_str("\n\nWrite only your next reply, in the format above. Use no tools.");
    let (input, output) = (folder.path().join("in"), folder.path().join("out"));
    let problems = folder.path().join("problems");
    fs::write(&input, prompt)?;
    let mut child = command
        .arg("-")
        .current_dir(folder.path())
        .stdin(File::open(&input)?)
        .stdout(Stdio::from(File::create(&output)?))
        .stderr(Stdio::from(File::create(&problems)?))
        .spawn()
        .context("could not run `codex`")?;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if stop.requested() {
            let _ = child.kill();
            let _ = child.wait();
            bail!("stopped");
        }
        stop.sleep(Duration::from_millis(50));
    };
    let events = fs::read_to_string(&output)?;
    let text = answer(&events)?;
    ensure!(
        status.success() && text.is_some(),
        "codex failed: {}",
        problem(&events, &fs::read_to_string(&problems)?)
    );
    Ok(json!({"choices": [{"finish_reason": "stop",
        "message": {"role": "assistant", "content": text}}]}))
}

/// Reads the events, and refuses any act of its own.
/// @param events `&str` - JSON lines
/// @return `Result<Option<String>>` - the last message
fn answer(events: &str) -> Result<Option<String>> {
    let mut text = None;
    for event in events
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let item = &event["item"];
        match item["type"].as_str() {
            None | Some("reasoning" | "error" | "todo_list") => {}
            Some("agent_message") => text = item["text"].as_str().map(str::to_owned),
            Some(other) => bail!("codex tried to act by itself ({other})"),
        }
    }
    Ok(text)
}

/// Finds what went wrong.
/// @param events `&str` - JSON lines
/// @param errors `&str` - what it printed
/// @return `String` - the message
fn problem(events: &str, errors: &str) -> String {
    let last = events.lines().rev().find(|l| l.contains("\"message\""));
    let text = last.unwrap_or(errors.trim());
    text.chars().take(400).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_an_answer() {
        let said = r#"{"type":"item.completed","item":{"type":"agent_message","text":"hi"}}"#;
        let thought = r#"{"type":"item.completed","item":{"type":"reasoning","text":"x"}}"#;
        let ran = r#"{"type":"item.started","item":{"type":"command_execution","command":"ls"}}"#;
        assert_eq!(answer(&[thought, said].join("\n")).unwrap().unwrap(), "hi");
        assert!(answer(&[ran, said].join("\n")).is_err());
        assert!(answer("").unwrap().is_none());
    }
}
