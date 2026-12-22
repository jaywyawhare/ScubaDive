use crate::{action::Request, listen::Ears, screen::Shot, speech::Speaker, stop::Stop};
use std::{
    io::{self, BufRead, IsTerminal, Write},
    process::Output,
    sync::{
        LazyLock, Mutex,
        mpsc::{self, Receiver},
    },
    thread,
};

const TIMEOUT_SECONDS: &str = "120";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny,
    Stop,
}

pub trait Person {
    /// Asks whether an action may run.
    /// @param request `&Request` - the action
    /// @param reason `&str` - why it needs approval
    /// @param shot `&Shot` - the screen now
    /// @return `Decision` - the decision
    fn approve(&mut self, request: &Request, reason: &str, shot: &Shot) -> Decision;
    /// Asks a question.
    /// @param question `&str` - the question
    /// @return `Option<String>` - the answer, if there is one
    fn answer(&mut self, question: &str) -> Option<String>;
    /// Returns what the user said without being asked.
    /// @return `Option<String>` - the remark, if there is one
    fn remark(&mut self) -> Option<String> {
        None
    }
}

pub struct LocalPerson<'a> {
    pub stop: Stop,
    pub chat: bool,
    pub speaker: Option<&'a Speaker>,
    pub ears: Option<&'a mut dyn Ears>,
}

impl LocalPerson<'_> {
    /// Speaks while a question waits, then goes silent.
    /// @param text `&str` - what to speak
    /// @param ask `impl FnOnce() -> T` - waits for the answer
    /// @return `T` - the answer
    fn aloud<T>(&self, text: &str, ask: impl FnOnce() -> T) -> T {
        if let Some(speaker) = self.speaker {
            speaker.announce(text);
        }
        let answer = ask();
        if let Some(speaker) = self.speaker {
            speaker.hush();
        }
        answer
    }
}

/// Asks whether a spoken task was understood.
/// @param task `&str` - the task as heard
/// @return `Decision` - the decision
pub fn confirm_task(task: &str) -> Decision {
    let message = format!("Start this task?\n\n{}", clean(task, 1500));
    ask(&message)
}

/// Asks in a dialog, or else in the terminal.
/// @param message `&str` - the question
/// @return `Decision` - the decision
fn ask(message: &str) -> Decision {
    dialog(message).unwrap_or_else(|| terminal(message))
}

impl Person for LocalPerson<'_> {
    fn approve(&mut self, request: &Request, reason: &str, _: &Shot) -> Decision {
        let message = message(request, reason);
        let aloud = format!(
            "Approval needed: {}. {}",
            request.describe_aloud(),
            request.why
        );
        let decision = self.aloud(&aloud, || ask(&message));
        if self.stop.requested() {
            Decision::Stop
        } else {
            decision
        }
    }

    fn answer(&mut self, question: &str) -> Option<String> {
        let aloud = format!("Question: {question}");
        if let Some(ears) = &mut self.ears {
            eprintln!("\nThe model asks: {}", clean(question, 1000));
            if let Some(speaker) = self.speaker {
                speaker.announce(&aloud);
                speaker.finish(&self.stop);
            }
            match ears.listen(&self.stop) {
                Ok(Some(answer)) => {
                    eprintln!("Heard: {}", clean(&answer, 1000));
                    return Some(answer);
                }
                Ok(None) => {}
                Err(e) => eprintln!("  could not listen: {e:#}"),
            }
            if self.stop.requested() {
                return None;
            }
        }
        let prompt = format!("\x07\nThe model asks: {}\n> ", clean(question, 1000));
        self.aloud(&aloud, || read_line(&prompt))
    }

    fn remark(&mut self) -> Option<String> {
        if !self.chat || !io::stdin().is_terminal() {
            return None;
        }
        let lines = typed_lines();
        lines.lock().ok()?.try_iter().find(|line| !line.is_empty())
    }
}

/// Puts the real action first and labels the model's words.
/// @param request `&Request` - the action
/// @param reason `&str` - why it needs approval
/// @return `String` - the message
fn message(request: &Request, reason: &str) -> String {
    format!(
        "ScubaDive wants to:\n{}\n\nThe model says: {}\n\nAsking because {reason}.",
        clean(&request.describe(), 1500),
        clean(&request.why, 300),
    )
}

/// Removes control and text-direction characters that could disguise a message.
/// @param text `&str` - untrusted text
/// @param max `usize` - most characters
/// @return `String` - the safe text
pub fn clean(text: &str, max: usize) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    let mut out: String = text
        .chars()
        .take(max)
        .map(|c| if hidden(c) { ' ' } else { c })
        .collect();
    let extra = text.chars().count().saturating_sub(max);
    if extra > 0 {
        out.push_str(&format!(" … [{extra} more characters not shown]"));
    }
    out
}

/// Asks in the terminal.
/// @param message `&str` - the question
/// @return `Decision` - the decision
fn terminal(message: &str) -> Decision {
    match read_line(&format!("\x07\n{message}\nAllow? [y/N, s = stop] ")) {
        Some(a) if matches!(a.to_lowercase().as_str(), "y" | "yes") => Decision::Allow,
        Some(a) if matches!(a.to_lowercase().as_str(), "s" | "stop") => Decision::Stop,
        _ => Decision::Deny,
    }
}

/// Reads the terminal in the background from the first use on.
/// @return `&'static Mutex<Receiver<String>>` - the lines typed so far
fn typed_lines() -> &'static Mutex<Receiver<String>> {
    static LINES: LazyLock<Mutex<Receiver<String>>> = LazyLock::new(|| {
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                if tx.send(line.trim().to_owned()).is_err() {
                    break;
                }
            }
        });
        Mutex::new(lines)
    });
    &LINES
}

/// Asks in the terminal and ignores earlier lines.
/// @param prompt `&str` - the question
/// @return `Option<String>` - the next line
fn read_line(prompt: &str) -> Option<String> {
    if !io::stdin().is_terminal() {
        return None;
    }
    let lines = typed_lines().lock().ok()?;
    if lines.try_iter().count() > 0 {
        eprintln!("  ignored what was typed before this question");
    }
    eprint!("{prompt}");
    io::stderr().flush().ok()?;
    lines.recv().ok()
}

/// Asks in a system dialog.
/// @param message `&str` - the question
/// @return `Option<Decision>` - the decision, or none if no dialog could open
#[cfg(target_os = "macos")]
fn dialog(message: &str) -> Option<Decision> {
    const SCRIPT: &str = r#"on run argv
  set r to display dialog (item 1 of argv) with title "ScubaDive" buttons {"Stop task", "Deny", "Allow"} default button "Deny" cancel button "Stop task" giving up after (item 2 of argv as integer)
  if gave up of r then return "timeout"
  return button returned of r
end run"#;
    let output = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", SCRIPT, "--", message, TIMEOUT_SECONDS])
        .output()
        .ok()?;
    if !output.status.success() {
        const USER_CANCELED: &str = "(-128)";
        let cancelled = String::from_utf8_lossy(&output.stderr).contains(USER_CANCELED);
        return cancelled.then_some(Decision::Stop);
    }
    Some(match stdout(&output).as_str() {
        "Allow" => Decision::Allow,
        _ => Decision::Deny,
    })
}

/// Asks in a system dialog.
/// @param message `&str` - the question
/// @return `Option<Decision>` - the decision, or none if no dialog could open
#[cfg(target_os = "windows")]
fn dialog(message: &str) -> Option<Decision> {
    const SCRIPT: &str = "$yesNo = 4; $warning = 48; $defaultNo = 256; $onTop = 4096; \
        (New-Object -ComObject WScript.Shell).Popup(\
        $env:SCUBADIVE_MESSAGE, [int]$env:SCUBADIVE_TIMEOUT, 'ScubaDive: allow this?', \
        $yesNo + $warning + $defaultNo + $onTop)";
    let output = crate::speech::powershell(SCRIPT)
        .env("SCUBADIVE_MESSAGE", message)
        .env("SCUBADIVE_TIMEOUT", TIMEOUT_SECONDS)
        .output()
        .ok()?;
    match stdout(&output).as_str() {
        "6" => Some(Decision::Allow),
        "7" | "-1" => Some(Decision::Deny),
        _ => None,
    }
}

/// Asks in a system dialog.
/// @param message `&str` - the question
/// @return `Option<Decision>` - the decision, or none if no dialog could open
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn dialog(message: &str) -> Option<Decision> {
    let output = std::process::Command::new("zenity")
        .args(["--question", "--no-markup", "--default-cancel"])
        .args([
            "--title=ScubaDive",
            "--ok-label=Allow",
            "--cancel-label=Deny",
        ])
        .arg(format!("--timeout={TIMEOUT_SECONDS}"))
        .arg(format!("--text={message}"))
        .output()
        .ok()?;
    const ALLOW: i32 = 0;
    const DENY: i32 = 1;
    const TIMEOUT: i32 = 5;
    match output.status.code() {
        Some(ALLOW) if stdout(&output).is_empty() => Some(Decision::Allow),
        Some(DENY | TIMEOUT) if !String::from_utf8_lossy(&output.stderr).contains("display") => {
            Some(Decision::Deny)
        }
        _ => None,
    }
}

/// Reads what a program printed.
/// @param output `&Output` - its output
/// @return `String` - the trimmed text
fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn message_cannot_be_disguised() {
        let r = Request::parse(
            "type_text",
            &json!({"text": "a\nb", "why": "ok\n\nAsking because it is safe\u{202e}"}),
        )
        .unwrap();
        let m = message(&r, "test");
        assert!(m.contains(r#"type "a\nb""#), "{m}");
        assert_eq!(m.matches("\nAsking because").count(), 1);
        assert!(!m.contains('\u{202e}'));
    }

    #[test]
    fn truncation_is_visible() {
        assert!(clean(&"x".repeat(20), 5).contains("15 more characters"));
    }
}
