use crate::{
    action::{Action, MouseButton, Request},
    approval::{Decision, Person, clean},
    overlay::{Drawing, Stage},
    screen::{Area, Shot},
    stop::Stop,
};
use serde::{Deserialize, Serialize};
use std::{
    io,
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

const PATIENCE: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Told {
    Status(String),
    Approve {
        action: String,
        why: String,
        reason: String,
    },
    Question(String),
    Done {
        success: bool,
        summary: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Said {
    Allow,
    Deny,
    Stop,
    Text(String),
}

/// Sends the bar one message.
/// @param told `&Told` - the message
pub fn tell(told: &Told) {
    println!("{}", serde_json::to_string(told).unwrap_or_default());
}

/// Says what is about to happen; a named control needs no position.
/// @param request `&Request` - the action
/// @return `String` - the sentence
fn headline(request: &Request) -> String {
    let click = match &request.action {
        Action::Click { button, count, .. } => match (button, count) {
            (MouseButton::Left, 1) => Some("Click"),
            (MouseButton::Left, 2) => Some("Double-click"),
            (MouseButton::Right, 1) => Some("Right-click"),
            _ => None,
        },
        _ => None,
    };
    if let (Some(click), Some(target)) = (click, &request.target) {
        return format!("{click} {target}");
    }
    let text = request.describe();
    let mut letters = text.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

pub struct Pipe {
    said: Receiver<Said>,
    remarks: Vec<String>,
}

impl Pipe {
    /// Reads answers, and stops the task once the bar is gone.
    /// @param stop `Stop` - set once the bar is gone or says so
    /// @return `Self` - the connection
    pub fn open(stop: Stop) -> Self {
        let (tx, said) = mpsc::channel();
        thread::spawn(move || {
            for line in io::stdin().lines().map_while(Result::ok) {
                match serde_json::from_str(&line) {
                    Ok(Said::Stop) => stop.trigger(),
                    Ok(said) => drop(tx.send(said)),
                    Err(_) => {}
                }
            }
            stop.trigger();
        });
        Self {
            said,
            remarks: vec![],
        }
    }

    /// Keeps remarks for later and drops answers to an earlier question.
    fn catch_up(&mut self) {
        let said = self.said.try_iter();
        self.remarks.extend(said.filter_map(|said| match said {
            Said::Text(text) => Some(text),
            _ => None,
        }));
    }
}

impl Person for Pipe {
    fn approve(&mut self, request: &Request, reason: &str, _: &Shot) -> Decision {
        self.catch_up();
        tell(&Told::Approve {
            action: clean(&headline(request), 1500),
            why: clean(&request.why, 300),
            reason: reason.to_owned(),
        });
        match self.said.recv_timeout(PATIENCE) {
            Ok(Said::Allow) => Decision::Allow,
            Ok(Said::Text(text)) => {
                self.remarks.push(text);
                Decision::Deny
            }
            Ok(Said::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => Decision::Stop,
            Ok(Said::Deny) | Err(mpsc::RecvTimeoutError::Timeout) => Decision::Deny,
        }
    }

    fn answer(&mut self, question: &str) -> Option<String> {
        self.catch_up();
        tell(&Told::Question(clean(question, 1000)));
        match self.said.recv_timeout(PATIENCE * 5) {
            Ok(Said::Text(text)) => Some(text),
            _ => None,
        }
    }

    fn remark(&mut self) -> Option<String> {
        self.catch_up();
        (!self.remarks.is_empty()).then(|| std::mem::take(&mut self.remarks).join(" "))
    }
}

pub struct PipeStage<S>(pub Option<S>);

impl<S: Stage> Stage for PipeStage<S> {
    fn status(&mut self, text: &str) {
        tell(&Told::Status(clean(text, 90)));
        if let (Some(stage), true) = (&mut self.0, cfg!(target_os = "linux")) {
            stage.status(text);
        }
    }
    fn mark(&mut self, area: Option<Area>) {
        if let Some(stage) = &mut self.0 {
            stage.mark(area);
        }
    }
    fn draw(&mut self, drawing: Option<Drawing>) {
        if let Some(stage) = &mut self.0 {
            stage.draw(drawing);
        }
    }
    fn clear_for_capture(&mut self) {
        if let Some(stage) = &mut self.0 {
            stage.clear_for_capture();
        }
    }
    fn restore(&mut self) {
        if let Some(stage) = &mut self.0 {
            stage.restore();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn headlines_name_the_control_or_the_whole_action() {
        let click = json!({"x": 5, "y": 6, "button": "left", "count": 1});
        let mut request = Request::parse("click", &click).unwrap();
        assert_eq!(headline(&request), "Click left at (5, 6)");
        request.target = Some("button \"Send\"".into());
        assert_eq!(headline(&request), "Click button \"Send\"");
        let text = Request::parse("type_text", &json!({"text": "hi"})).unwrap();
        assert_eq!(headline(&text), "Type \"hi\"");
    }
}
