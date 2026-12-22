mod common;

use anyhow::{Result, bail};
use image::{Rgba, RgbaImage};
use scubadive::{
    action::{Action, Coordinates, Point, Request, tools},
    agent::{Agent, Options, Outcome, system_prompt},
    approval::{Decision, Person},
    desktop::Desktop,
    elements::Element,
    mcp,
    overlay::{Drawing, Stage},
    policy::Approvals,
    provider::{
        Anthropic, Call, CallResult, ClaudeCode, End, OpenAi, Piece, Provider, Scripted, Turn, View,
    },
    review::Reviewer,
    screen::{Area, Detail, Shot},
    stop::Stop,
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::VecDeque,
    net::TcpListener,
    rc::Rc,
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Clone)]
struct World {
    color: u8,
    focus: &'static str,
    pointer: Point,
    performed: Vec<String>,
    elements: Vec<Element>,
    frozen: bool,
}

type Shared = Rc<RefCell<World>>;

/// Builds a pretend desktop.
/// @return `Shared` - the desktop
fn world() -> Shared {
    Rc::new(RefCell::new(World {
        color: 200,
        focus: "Notes",
        pointer: Point { x: 0.0, y: 0.0 },
        performed: vec![],
        elements: vec![],
        frozen: false,
    }))
}

struct FakeDesktop(Shared);

impl Desktop for FakeDesktop {
    fn look(&mut self) -> Result<Shot> {
        let c = self.0.borrow().color;
        let area = Area {
            x: 100.0,
            y: 0.0,
            width: 400.0,
            height: 300.0,
        };
        Shot::new(
            RgbaImage::from_pixel(800, 600, Rgba([c, c, c, 255])),
            area,
            Detail::Standard,
        )
    }
    fn focus(&mut self) -> Option<String> {
        Some(self.0.borrow().focus.into())
    }
    fn pointer(&mut self) -> Result<Option<Point>> {
        Ok(Some(self.0.borrow().pointer))
    }
    fn elements(&mut self) -> Vec<Element> {
        self.0.borrow().elements.clone()
    }
    fn perform(&mut self, action: &Action) -> Result<()> {
        let mut w = self.0.borrow_mut();
        if let Some(p) = action.points().last() {
            w.pointer = *p;
        }
        w.performed.push(action.describe());
        if !w.frozen {
            w.color ^= 16;
        }
        Ok(())
    }
}

struct FakePerson {
    decision: Decision,
    world: Shared,
    meanwhile: fn(&mut World),
    asked: u32,
    shown: Vec<Vec<u8>>,
    answers: Vec<&'static str>,
    remark: Option<&'static str>,
}

/// Builds a pretend user.
/// @param world `&Shared` - the desktop
/// @param decision `Decision` - answer to every request
/// @return `FakePerson` - the user
fn person(world: &Shared, decision: Decision) -> FakePerson {
    FakePerson {
        decision,
        world: world.clone(),
        meanwhile: |_| {},
        asked: 0,
        shown: vec![],
        answers: vec!["blue"],
        remark: None,
    }
}

impl Person for FakePerson {
    fn approve(&mut self, _: &Request, _: &str, shot: &Shot) -> Decision {
        self.shown.push(shot.jpeg().unwrap());
        self.asked += 1;
        (self.meanwhile)(&mut self.world.borrow_mut());
        self.decision
    }
    fn answer(&mut self, _: &str) -> Option<String> {
        self.answers.pop().map(Into::into)
    }
    fn remark(&mut self) -> Option<String> {
        self.remark.take().map(Into::into)
    }
}

struct Script {
    turns: Vec<Turn>,
    pieces: VecDeque<Piece>,
    results: Vec<CallResult>,
    captions: Vec<String>,
    screens: Vec<Vec<u8>>,
    before_turn: Box<dyn FnMut()>,
}

/// Builds a pretend model.
/// @param turns `Vec<Vec<(&str, Value)>>` - its calls, turn by turn
/// @return `Script` - the model
fn script(turns: Vec<Vec<(&str, Value)>>) -> Script {
    let turn = |calls: Vec<(&str, Value)>| Turn {
        text: String::new(),
        end: End::Complete,
        calls: calls
            .into_iter()
            .map(|(name, input)| Call {
                id: "id".into(),
                name: name.into(),
                input,
            })
            .collect(),
    };
    Script {
        turns: turns.into_iter().rev().map(turn).collect(),
        pieces: VecDeque::new(),
        results: vec![],
        captions: vec![],
        screens: vec![],
        before_turn: Box::new(|| {}),
    }
}

impl Provider for Script {
    fn start(&mut self, view: &View) {
        self.captions.push(view.caption.clone());
        self.screens.push(view.screenshot.clone());
    }
    fn results(&mut self, results: &[CallResult], view: &View) {
        self.captions.push(view.caption.clone());
        self.screens.push(view.screenshot.clone());
        self.results.extend_from_slice(results);
    }
    fn next(&mut self, _: &Stop) -> Result<Piece> {
        if self.pieces.is_empty() {
            (self.before_turn)();
            match self.turns.pop() {
                Some(turn) => self.pieces = turn.into_pieces(),
                None => bail!("the script ran out"),
            }
        }
        Ok(self.pieces.pop_front().unwrap())
    }
}

/// Returns options without waiting.
/// @param approvals `Approvals` - when to ask
/// @return `Options` - the options
fn options(approvals: Approvals) -> Options {
    Options {
        approvals,
        coordinates: Coordinates::Pixels,
        elements: true,
        max_turns: 5,
        settle: Duration::ZERO,
        refocus: Duration::ZERO,
        guide: false,
        chat: false,
        verify: true,
    }
}

/// Builds an agent from pretend parts.
/// @param desktop `&'a mut FakeDesktop` - the desktop
/// @param provider `&'a mut dyn Provider` - the model
/// @param person `&'a mut dyn Person` - the user
/// @param approvals `Approvals` - when to ask
/// @return `Agent<'a>` - the agent
fn agent<'a>(
    desktop: &'a mut FakeDesktop,
    provider: &'a mut dyn Provider,
    person: &'a mut dyn Person,
    approvals: Approvals,
) -> Agent<'a> {
    Agent {
        desktop,
        provider,
        person,
        stop: Stop::default(),
        options: options(approvals),
        log: None,
        narrate: None,
        stage: None,
        video: None,
    }
}

/// Runs a task.
/// @param world `&Shared` - the desktop
/// @param provider `&mut dyn Provider` - the model
/// @param approvals `Approvals` - when to ask
/// @param decision `Decision` - answer to every request
/// @param meanwhile `fn(&mut World)` - what changes while the user decides
/// @return `(Result<Outcome>, u32)` - the outcome and the number of requests
fn run(
    world: &Shared,
    provider: &mut dyn Provider,
    approvals: Approvals,
    decision: Decision,
    meanwhile: fn(&mut World),
) -> (Result<Outcome>, u32) {
    let mut person = person(world, decision);
    person.meanwhile = meanwhile;
    let mut desktop = FakeDesktop(world.clone());
    let outcome = agent(&mut desktop, provider, &mut person, approvals).run("test");
    (outcome, person.asked)
}

/// Builds a click in the middle.
/// @return `(&'static str, Value)` - the call
fn click() -> (&'static str, Value) {
    (
        "click",
        json!({"x": 400, "y": 300, "button": "left", "count": 1, "consequential": false}),
    )
}
/// Builds a call that types "hi".
/// @return `(&'static str, Value)` - the call
fn type_hi() -> (&'static str, Value) {
    ("type_text", json!({"text": "hi", "consequential": false}))
}
/// Builds a successful end.
/// @return `(&'static str, Value)` - the call
fn finish() -> (&'static str, Value) {
    ("finish", json!({"success": true, "summary": "ok"}))
}
/// Returns the outcome of `finish`.
/// @return `Outcome` - the outcome
fn finished() -> Outcome {
    Outcome::Finished {
        success: true,
        summary: "ok".into(),
    }
}

#[test]
fn performs_approved_actions_at_desktop_coordinates() {
    let w = world();
    let mut p = script(vec![vec![click(), type_hi()], vec![finish()]]);
    let (outcome, asked) = run(&w, &mut p, Approvals::Each, Decision::Allow, |_| {});
    assert_eq!(outcome.unwrap(), finished());
    assert_eq!(asked, 2);
    assert_eq!(
        w.borrow().performed,
        ["click left at (300, 150)", r#"type "hi""#]
    );
}

#[test]
fn denial_blocks_the_rest_of_the_batch() {
    let w = world();
    let mut p = script(vec![vec![click(), type_hi(), finish()], vec![finish()]]);
    let (outcome, asked) = run(&w, &mut p, Approvals::Each, Decision::Deny, |_| {});
    assert_eq!(outcome.unwrap(), finished());
    assert_eq!(asked, 1);
    assert!(w.borrow().performed.is_empty());
    assert_eq!(p.results.len(), 3, "every call needs a result");
    assert!(p.results.iter().all(|r| r.failed));
}

#[test]
fn stop_in_the_dialog_ends_the_task() {
    let w = world();
    let mut p = script(vec![vec![click()]]);
    let (outcome, _) = run(&w, &mut p, Approvals::Each, Decision::Stop, |_| {});
    assert_eq!(outcome.unwrap(), Outcome::Stopped);
    assert!(w.borrow().performed.is_empty());
}

#[test]
fn refuses_when_the_screen_changed_during_approval() {
    let w = world();
    let mut p = script(vec![vec![click()], vec![finish()]]);
    let (outcome, _) = run(&w, &mut p, Approvals::Each, Decision::Allow, |w| {
        w.color = 20;
    });
    outcome.unwrap();
    assert!(w.borrow().performed.is_empty());
    assert!(p.results[0].text.contains("changed around the target"));
}

#[test]
fn refuses_to_type_into_another_app() {
    let w = world();
    let mut p = script(vec![vec![type_hi()], vec![finish()]]);
    let (outcome, _) = run(&w, &mut p, Approvals::Each, Decision::Allow, |w| {
        w.focus = "Mail";
    });
    outcome.unwrap();
    assert!(w.borrow().performed.is_empty());
    assert!(p.results[0].text.contains("keyboard focus"));
}

#[test]
fn yields_when_the_user_moves_the_pointer() {
    let w = world();
    let mut p = script(vec![vec![click()], vec![finish()]]);
    let moved = w.clone();
    p.before_turn = Box::new(move || moved.borrow_mut().pointer.x += 50.0);
    let (outcome, _) = run(&w, &mut p, Approvals::Auto, Decision::Deny, |_| {});
    outcome.unwrap();
    assert!(w.borrow().performed.is_empty());
    assert!(p.results[0].text.contains("moved the pointer"));
}

/// Runs a "Send" click past a reviewer.
/// @param calls `Vec<(&'static str, Value)>` - the reviewer's calls
/// @return `Vec<String>` - what was performed
fn reviewed(calls: Vec<(&'static str, Value)>) -> Vec<String> {
    let w = world();
    w.borrow_mut().elements = vec![send_under_click()];
    let mut p = script(vec![vec![click()], vec![finish()]]);
    let connect = move || Ok(Box::new(script(vec![calls.clone()])) as Box<dyn Provider>);
    let mut reviewer = Reviewer {
        task: "test".into(),
        stop: Stop::default(),
        connect: &connect,
    };
    let mut desktop = FakeDesktop(w.clone());
    let outcome = agent(&mut desktop, &mut p, &mut reviewer, Approvals::Risky).run("test");
    assert_eq!(outcome.unwrap(), finished());
    w.borrow().performed.clone()
}

#[test]
fn reviewer_allows_only_with_a_clear_yes() {
    let decide = |allow: Value| ("decide", json!({"allow": allow, "why": "x"}));
    assert_eq!(reviewed(vec![decide(json!(true))]).len(), 1);
    for calls in [
        vec![decide(json!(false))],
        vec![decide(json!("true"))],
        vec![decide(json!(true)), decide(json!(false))],
        vec![("allow", json!({"allow": true}))],
        vec![],
    ] {
        assert!(reviewed(calls.clone()).is_empty(), "{calls:?}");
    }
}

#[test]
fn failed_review_and_absent_person_mean_no() {
    let w = world();
    let key = (
        "press_keys",
        json!({"keys": "enter", "consequential": false}),
    );
    let ask = ("ask_user", json!({"question": "Which one?"}));
    let mut p = script(vec![vec![key], vec![ask], vec![finish()]]);
    let connect = || bail!("offline");
    let mut reviewer = Reviewer {
        task: "test".into(),
        stop: Stop::default(),
        connect: &connect,
    };
    let mut desktop = FakeDesktop(w.clone());
    let outcome = agent(&mut desktop, &mut p, &mut reviewer, Approvals::Risky).run("test");
    assert_eq!(outcome.unwrap(), finished());
    assert!(w.borrow().performed.is_empty());
    assert!(p.results[0].text.contains("not approved"));
    assert!(p.results[1].text.contains("Nobody answered"));
}

#[test]
fn approval_is_based_on_the_current_screen() {
    let w = world();
    let mut p = script(vec![vec![type_hi(), type_hi()], vec![finish()]]);
    let mut person = person(&w, Decision::Allow);
    person.meanwhile = |w| w.color -= 40;
    let mut desktop = FakeDesktop(w);
    agent(&mut desktop, &mut p, &mut person, Approvals::Each)
        .run("test")
        .unwrap();
    assert_ne!(person.shown[0], person.shown[1]);
}

#[test]
fn remark_replaces_what_was_about_to_happen() {
    let w = world();
    let mut p = script(vec![vec![click(), type_hi()], vec![finish()]]);
    let mut person = person(&w, Decision::Allow);
    person.remark = Some("the other one");
    let mut desktop = FakeDesktop(w.clone());
    let outcome = agent(&mut desktop, &mut p, &mut person, Approvals::Each).run("test");
    assert_eq!(outcome.unwrap(), finished());
    assert!(w.borrow().performed.is_empty());
    assert!(p.results[0].text.contains("The user says: the other one"));
    assert_eq!(p.results.len(), 2);
}

#[test]
fn chat_goes_on_with_the_next_task() {
    let w = world();
    let mut p = script(vec![vec![finish()], vec![click()], vec![finish()]]);
    let mut person = person(&w, Decision::Allow);
    person.answers = vec!["", "click it"];
    let mut desktop = FakeDesktop(w.clone());
    let mut agent = agent(&mut desktop, &mut p, &mut person, Approvals::Auto);
    agent.options.chat = true;
    assert_eq!(agent.run("test").unwrap(), finished());
    assert_eq!(w.borrow().performed.len(), 1);
    assert!(p.results[0].text.contains("The user says: click it"));
}

#[test]
fn show_me_frames_the_target_until_the_user_acted() {
    let w = world();
    let mut p = script(vec![vec![click()], vec![finish()]]);
    let moved = w.clone();
    p.before_turn = Box::new(move || moved.borrow_mut().pointer.x += 50.0);
    let mut person = person(&w, Decision::Deny);
    let mut stage = FakeStage::default();
    let mut desktop = FakeDesktop(w.clone());
    let mut agent = agent(&mut desktop, &mut p, &mut person, Approvals::Auto);
    agent.stage = Some(&mut stage);
    agent.options.guide = true;
    agent.run("test").unwrap();
    assert_eq!(w.borrow().performed.len(), 1);
    assert_eq!(stage.events[4..6], ["mark", "unmark"]);
}

#[test]
fn risky_mode_asks_only_when_needed() {
    let w = world();
    let enter = (
        "press_keys",
        json!({"keys": "enter", "consequential": false}),
    );
    let mut p = script(vec![vec![click(), enter], vec![finish()]]);
    let (outcome, asked) = run(&w, &mut p, Approvals::Risky, Decision::Deny, |_| {});
    outcome.unwrap();
    assert_eq!((asked, w.borrow().performed.len()), (1, 1));
}

#[test]
fn never_runs_calls_from_a_cut_off_or_refused_reply() {
    for end in [End::Truncated, End::Refused("x".into())] {
        let w = world();
        let mut p = script(vec![vec![click()]]);
        p.turns[0].end = end;
        let (outcome, _) = run(&w, &mut p, Approvals::Auto, Decision::Allow, |_| {});
        assert!(outcome.is_err());
        assert!(w.borrow().performed.is_empty());
    }
}

#[test]
fn ending_without_finish_is_not_success() {
    let mut p = script(vec![vec![]]);
    let (outcome, _) = run(&world(), &mut p, Approvals::Auto, Decision::Allow, |_| {});
    assert!(matches!(
        outcome.unwrap(),
        Outcome::Finished { success: false, .. }
    ));
}

#[test]
fn turn_limit_holds() {
    let mut p = script(vec![vec![("look", json!({}))]; 9]);
    let (outcome, _) = run(&world(), &mut p, Approvals::Auto, Decision::Allow, |_| {});
    assert!(matches!(
        outcome.unwrap(),
        Outcome::Finished { success: false, .. }
    ));
    assert_eq!(p.results.len(), 5);
}

/// Writes a Claude reply the way it is streamed.
/// @param content `&Value` - its blocks
/// @return `Value` - the stream
fn streamed(content: &Value) -> Value {
    let mut events = vec![json!({"type": "message_start", "message": {}})];
    for block in content.as_array().unwrap() {
        let mut start = block.clone();
        if block["type"] == "tool_use" {
            start["input"] = json!({});
        }
        events.push(json!({"type": "content_block_start", "content_block": start}));
        if block["type"] == "tool_use" {
            let input = block["input"].to_string();
            let (a, b) = input.split_at(input.len() / 2);
            for part in [a, b] {
                let delta = json!({"type": "input_json_delta", "partial_json": part});
                events.push(json!({"type": "content_block_delta", "delta": delta}));
            }
        }
        events.push(json!({"type": "content_block_stop"}));
    }
    events.push(json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}}));
    events.push(json!({"type": "message_stop"}));
    let line = |e: &Value| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap());
    Value::String(events.iter().map(line).collect())
}

/// Answers requests in order.
/// @param replies `Vec<(u16, Value)>` - status and content
/// @return `(String, JoinHandle<Vec<(String, Value)>>)` - the address and the requests
fn serve(replies: Vec<(u16, Value)>) -> (String, JoinHandle<Vec<(String, Value)>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let answer = |(status, reply): (u16, Value)| {
            let reply = match reply {
                Value::String(events) => events,
                reply => reply.to_string(),
            };
            let (head, body) = common::answer(&listener, status, reply.as_bytes());
            (head, serde_json::from_slice(&body).unwrap())
        };
        replies.into_iter().map(answer).collect()
    });
    (url, handle)
}

#[test]
fn claude_end_to_end() {
    unsafe { std::env::set_var("ANTHROPIC_API_KEY", "test-key") };
    let first = json!([
        {"type": "thinking", "thinking": "", "signature": "sig"},
        {"type": "tool_use", "id": "t1", "name": "click", "input": click().1},
        {"type": "tool_use", "id": "t2", "name": "type_text", "input": type_hi().1}]);
    let last = json!([{"type": "tool_use", "id": "t3", "name": "finish", "input": finish().1}]);
    let (url, server) = serve(vec![
        (529, json!({"error": "overloaded"})),
        (200, streamed(&first)),
        (200, streamed(&last)),
    ]);
    let w = world();
    let mut p = Anthropic::new(
        &url,
        "claude-opus-5-5",
        None,
        true,
        true,
        "sys",
        &tools(true, false),
    )
    .unwrap();
    let (outcome, _) = run(&w, &mut p, Approvals::Auto, Decision::Deny, |_| {});
    assert_eq!(outcome.unwrap(), finished());
    assert_eq!(w.borrow().performed.len(), 2);

    let seen = server.join().unwrap();
    let (head, body) = &seen[2];
    assert!(head.starts_with("post /v1/messages "));
    assert!(head.contains("x-api-key: test-key"));
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(
        messages[0], seen[1].1["messages"][0],
        "history is append-only"
    );
    assert_eq!(messages[1]["content"], first, "replies go back unchanged");
    let kinds: Vec<_> = messages[2]["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| &b["type"])
        .collect();
    assert_eq!(kinds, ["tool_result", "tool_result", "text", "image"]);
}

#[cfg(unix)]
#[test]
fn claude_code_end_to_end() {
    use scubadive::provider::Service;
    use std::{env, fs, os::unix::fs::PermissionsExt};
    let reply = |(name, input): (&str, Value)| {
        let said = json!({"calls": [{"name": name, "input": input}]}).to_string();
        let (a, b) = said.split_at(said.len() / 2);
        let part = |text: &str| {
            json!({"type": "stream_event", "event": {"type": "content_block_delta",
                   "delta": {"type": "text_delta", "text": text}}})
        };
        let result = json!({"type": "result", "is_error": false, "result": said});
        format!("{}\n{}\n{result}", part(a), part(b))
    };
    let start = json!({"type": "system", "subtype": "init", "tools": [], "mcp_servers": []});
    let folder = tempfile::tempdir().unwrap();
    let seen = folder.path().join("seen");
    let claude = folder.path().join("claude");
    let script = format!(
        "#!/bin/sh\nfor reply in '{}' '{}'; do\nread -r line\nprintf '%s\\n' \"$line\" >> '{}'\n\
         echo '{start}'\nprintf '%s\\n' \"$reply\"\ndone\n",
        reply(click()),
        reply(finish()),
        seen.display()
    );
    fs::write(&claude, script).unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    let path = env::var("PATH").unwrap();
    unsafe { env::set_var("PATH", format!("{}:{path}", folder.path().display())) };
    assert_eq!(Service::detect(), Service::ClaudeCode);

    let w = world();
    let mut p = ClaudeCode::new(None, None, "sys", &tools(true, false)).unwrap();
    let (outcome, _) = run(&w, &mut p, Approvals::Auto, Decision::Deny, |_| {});
    unsafe { env::set_var("PATH", path) };
    assert_eq!(outcome.unwrap(), finished());
    assert_eq!(w.borrow().performed.len(), 1);
    let seen = fs::read_to_string(seen).unwrap();
    let seen: Vec<Value> = seen
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(seen.len(), 2, "one session answers every turn");
    let second = &seen[1]["message"]["content"];
    assert!(
        second[0]["text"]
            .as_str()
            .unwrap()
            .starts_with("Result of call 1")
    );
    assert_eq!(second[2]["type"], "image");
}

#[test]
#[ignore = "uses the signed-in `claude` command on a desktop in memory"]
fn claude_code_live() {
    let w = world();
    let system = system_prompt(Coordinates::Pixels, true, false, false, None);
    let mut p = ClaudeCode::new(None, None, &system, &tools(true, false)).unwrap();
    let outcome = agent(
        &mut FakeDesktop(w.clone()),
        &mut p,
        &mut person(&w, Decision::Deny),
        Approvals::Auto,
    )
    .run("Press the Tab key once and then finish. The screen will not change, which is fine.");
    let outcome = outcome.unwrap();
    assert!(
        matches!(outcome, Outcome::Finished { success: true, .. }),
        "{outcome:?}"
    );
    assert_eq!(w.borrow().performed, ["press tab"]);
}

#[test]
fn openai_compatible_end_to_end() {
    let call = |id: &str, (name, input): (&str, Value)| {
        json!({"id": id, "type": "function",
               "function": {"name": name, "arguments": input.to_string()}})
    };
    let reply = |calls: Value| {
        json!({"choices": [{"finish_reason": "tool_calls", "message":
            {"role": "assistant", "content": null, "tool_calls": calls, "extra": "signature"}}]})
    };
    let center = json!({"x": 500, "y": 500, "button": "left", "count": 1});
    let (url, server) = serve(vec![
        (200, reply(json!([call("a", ("click", center))]))),
        (200, reply(json!([call("b", finish())]))),
    ]);
    let w = world();
    let key = Some("k".to_owned());
    let mut p = OpenAi::new(
        Some(&url),
        key,
        "some-model",
        None,
        "sys",
        &tools(true, false),
        false,
    )
    .unwrap();
    let mut person = person(&w, Decision::Allow);
    let mut desktop = FakeDesktop(w.clone());
    let mut agent = agent(&mut desktop, &mut p, &mut person, Approvals::Each);
    agent.options.coordinates = Coordinates::Norm1000;
    let outcome = agent.run("test");
    assert_eq!(outcome.unwrap(), finished());
    assert_eq!(w.borrow().performed, ["click left at (300, 150)"]);

    let seen = server.join().unwrap();
    let (head, body) = &seen[1];
    assert!(head.starts_with("post /chat/completions "));
    assert!(head.contains("authorization: bearer k"));
    let messages = body["messages"].as_array().unwrap();
    let roles: Vec<_> = messages.iter().map(|m| &m["role"]).collect();
    assert_eq!(roles, ["system", "user", "assistant", "tool", "user"]);
    assert_eq!(messages[2]["extra"], "signature", "replies go back whole");
}

#[test]
fn narrates_only_actions_that_did_not_need_approval() {
    let mut save = click();
    save.1["why"] = json!("Open the file menu");
    let mut enter = ("press_keys", json!({"keys": "enter", "why": "Submit"}));
    enter.1["consequential"] = json!(true);
    let mut p = script(vec![vec![save, enter], vec![finish()]]);
    let w = world();
    let spoken = RefCell::new(vec![]);
    let mut person = person(&w, Decision::Allow);
    let mut desktop = FakeDesktop(w.clone());
    let mut agent = agent(&mut desktop, &mut p, &mut person, Approvals::Risky);
    let narrate = |text: &str| spoken.borrow_mut().push(text.to_owned());
    agent.narrate = Some(&narrate);
    let outcome = agent.run("test");
    assert_eq!(outcome.unwrap(), finished());
    assert_eq!(w.borrow().performed.len(), 2);
    assert_eq!(*spoken.borrow(), ["Open the file menu"]);
}

/// Builds a button.
/// @param name `&str` - its name
/// @param x `f64` - its left edge
/// @return `Element` - the button
fn button(name: &str, x: f64) -> Element {
    Element {
        role: "button".into(),
        name: name.into(),
        value: String::new(),
        area: Area {
            x,
            y: 100.0,
            width: 60.0,
            height: 20.0,
        },
        focused: false,
        password: false,
        dialog: String::new(),
    }
}

/// Builds a "Send" button where `click` lands.
/// @return `Element` - the button
fn send_under_click() -> Element {
    let mut send = button("Send", 270.0);
    send.area.y = 140.0;
    send
}

/// Builds a click on control 1.
/// @return `(&'static str, Value)` - the call
fn click_second() -> (&'static str, Value) {
    let input = json!({"id": 1, "button": "left", "count": 1, "consequential": false});
    ("click_element", input)
}

#[test]
fn clicks_a_control_by_number() {
    let w = world();
    w.borrow_mut().elements = vec![button("Open", 150.0), button("Close", 250.0)];
    let mut p = script(vec![vec![click_second()], vec![finish()]]);
    let (outcome, _) = run(&w, &mut p, Approvals::Each, Decision::Allow, |_| {});
    assert_eq!(outcome.unwrap(), finished());
    assert_eq!(w.borrow().performed, ["click left at (280, 110)"]);
    assert!(
        p.captions[0].contains("1: button \"Close\" at (360, 220)"),
        "{}",
        p.captions[0]
    );
}

#[test]
fn refuses_a_control_that_moved_or_does_not_exist() {
    let w = world();
    w.borrow_mut().elements = vec![button("Open", 150.0), button("Close", 250.0)];
    let mut p = script(vec![vec![click_second()], vec![finish()]]);
    let moved = |w: &mut World| w.elements[1].area.x += 40.0;
    run(&w, &mut p, Approvals::Each, Decision::Allow, moved)
        .0
        .unwrap();
    assert!(p.results[0].text.contains("moved"));
    w.borrow_mut().elements.clear();
    let mut p = script(vec![vec![click_second()], vec![finish()]]);
    run(&w, &mut p, Approvals::Each, Decision::Allow, |_| {})
        .0
        .unwrap();
    assert!(p.results[0].text.contains("no control 1"));
    assert!(w.borrow().performed.is_empty());
}

#[test]
fn control_under_a_plain_click_decides_approval() {
    let w = world();
    w.borrow_mut().elements = vec![send_under_click()];
    let mut p = script(vec![vec![click()], vec![finish()]]);
    let (outcome, asked) = run(&w, &mut p, Approvals::Risky, Decision::Deny, |_| {});
    outcome.unwrap();
    assert_eq!((asked, w.borrow().performed.len()), (1, 0));
}

#[test]
fn never_types_into_a_password_field() {
    let w = world();
    let mut field = button("Password", 150.0);
    (field.focused, field.password, field.value) = (true, true, "hunter2".into());
    w.borrow_mut().elements = vec![field];
    let mut p = script(vec![vec![type_hi()], vec![finish()]]);
    run(&w, &mut p, Approvals::Auto, Decision::Allow, |_| {})
        .0
        .unwrap();
    assert!(w.borrow().performed.is_empty());
    assert!(p.results[0].text.contains("password field"));
    assert!(p.captions.iter().all(|c| !c.contains("hunter2")));
    for jpeg in &p.screens {
        let image = image::load_from_memory(jpeg).unwrap().into_luma8();
        assert!(image.get_pixel(160, 220).0[0] < 30, "the field is black");
        assert!(image.get_pixel(400, 400).0[0] > 150, "the rest is kept");
    }
}

#[test]
fn types_in_pieces_so_a_stop_lands_in_between() {
    let w = world();
    let text = "abcdefghijklmnopqrstuvwxyz";
    let call = ("type_text", json!({"text": text, "consequential": false}));
    let mut p = script(vec![vec![call], vec![finish()]]);
    run(&w, &mut p, Approvals::Auto, Decision::Allow, |_| {})
        .0
        .unwrap();
    let typed: String = w
        .borrow()
        .performed
        .iter()
        .map(|d| d.trim_start_matches("type \"").trim_end_matches('"'))
        .collect();
    assert_eq!((w.borrow().performed.len(), typed.as_str()), (3, text));
}

#[test]
fn never_sends_a_shortcut_that_locks_or_logs_out() {
    let w = world();
    let keys = if cfg!(target_os = "macos") {
        "ctrl+cmd+q"
    } else {
        "ctrl+alt+delete"
    };
    let call = ("press_keys", json!({"keys": keys, "consequential": false}));
    let mut p = script(vec![vec![call], vec![finish()]]);
    run(&w, &mut p, Approvals::Auto, Decision::Allow, |_| {})
        .0
        .unwrap();
    assert!(w.borrow().performed.is_empty());
    assert!(p.results[0].text.contains("never sends"));
}

#[test]
fn recovers_from_a_reply_in_the_wrong_format() {
    let w = world();
    let mut p = script(vec![vec![], vec![finish()]]);
    p.turns[1].end = End::Malformed("it has no JSON".into());
    let (outcome, _) = run(&w, &mut p, Approvals::Auto, Decision::Allow, |_| {});
    assert_eq!(outcome.unwrap(), finished());
    assert!(p.captions[1].contains("it has no JSON"));
}

#[derive(Default)]
struct FakeStage {
    marked: bool,
    events: Vec<&'static str>,
}

impl Stage for FakeStage {
    fn status(&mut self, _: &str) {}
    fn mark(&mut self, area: Option<Area>) {
        if self.marked != area.is_some() {
            self.marked = area.is_some();
            self.events
                .push(if self.marked { "mark" } else { "unmark" });
        }
    }
    fn draw(&mut self, _: Option<Drawing>) {}
    fn clear_for_capture(&mut self) {
        self.events.push("clear");
    }
    fn restore(&mut self) {
        self.events.push("restore");
    }
}

#[test]
fn overlay_is_never_in_the_way_of_a_screenshot() {
    let w = world();
    let mut p = script(vec![vec![click()], vec![finish()]]);
    let mut person = person(&w, Decision::Allow);
    let mut stage = FakeStage::default();
    let mut desktop = FakeDesktop(w);
    let mut agent = agent(&mut desktop, &mut p, &mut person, Approvals::Each);
    agent.stage = Some(&mut stage);
    let outcome = agent.run("test");
    outcome.unwrap();
    let look = ["clear", "restore"];
    let expected = [
        &look[..],
        &look,
        &["mark", "unmark"],
        &look,
        &["mark"],
        &look,
        &["unmark"],
        &look,
    ];
    assert_eq!(stage.events, expected.concat());
}

#[test]
fn models_without_tool_use_act_through_text() {
    let reply = |text: &str| {
        json!({"choices": [{"finish_reason": "stop", "message":
            {"role": "assistant", "content": text}}]})
    };
    let call = |(name, input): (&str, Value)| {
        json!({"calls": [{"name": name, "input": input}]}).to_string()
    };
    let (url, server) = serve(vec![
        (200, reply("I will click the middle.")),
        (
            200,
            reply(&format!("Clicking.\n```json\n{}\n```", call(click()))),
        ),
        (200, reply(&call(finish()))),
    ]);
    let w = world();
    let mut p = OpenAi::new(
        Some(&url),
        None,
        "m",
        None,
        "sys",
        &tools(true, false),
        true,
    )
    .unwrap();
    let (outcome, _) = run(&w, &mut p, Approvals::Auto, Decision::Deny, |_| {});
    assert_eq!(outcome.unwrap(), finished());
    assert_eq!(w.borrow().performed, ["click left at (300, 150)"]);

    let seen = server.join().unwrap();
    assert!(seen.iter().all(|(_, body)| body.get("tools").is_none()));
    let system = seen[0].1["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("click_element"));
    let messages = seen[2].1["messages"].as_array().unwrap();
    let roles: Vec<_> = messages
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(
        roles,
        ["system", "user", "assistant", "user", "assistant", "user"]
    );
    let last = messages[5]["content"][0]["text"].as_str().unwrap();
    assert!(last.contains("Result of call 1: Done"), "{last}");
}

/// Sends requests to the MCP server.
/// @param world `&Shared` - the desktop
/// @param decision `Decision` - answer to every request
/// @param requests `&[Value]` - the requests
/// @return `(Vec<Value>, u32)` - the replies and the number of approvals
fn mcp_replies(world: &Shared, decision: Decision, requests: &[Value]) -> (Vec<Value>, u32) {
    let (mut desktop, mut provider) = (FakeDesktop(world.clone()), Scripted::new(vec![]));
    let mut person = person(world, decision);
    let mut agent = agent(&mut desktop, &mut provider, &mut person, Approvals::Each);
    let lines: Vec<_> = requests.iter().map(Value::to_string).collect();
    let mut output = vec![];
    let input = lines.join("\n");
    mcp::serve(
        &mut agent,
        &mcp::tools(true, true),
        input.as_bytes(),
        &mut output,
    )
    .unwrap();
    let replies = String::from_utf8(output).unwrap();
    let replies = replies.lines().map(|l| serde_json::from_str(l).unwrap());
    (replies.collect(), person.asked)
}

/// Builds an MCP tool call.
/// @param (name, arguments) `(&str, Value)` - tool name and arguments
/// @return `Value` - the request
fn tool((name, arguments): (&str, Value)) -> Value {
    json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
           "params": {"name": name, "arguments": arguments}})
}

#[test]
fn mcp_clients_work_like_a_model() {
    let world = world();
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                       "params": {"protocolVersion": "2025-06-18"}});
    let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
    let requests = [
        hello,
        ready,
        list,
        tool(click()),
        tool(click()),
        tool(("finish", json!({}))),
    ];
    let (replies, asked) = mcp_replies(&world, Decision::Allow, &requests);
    assert_eq!(replies.len(), 5);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().all(|t| t["inputSchema"]["type"] == "object"));
    assert!(
        tools
            .iter()
            .all(|t| t["name"] != "finish" && t["name"] != "ask_user")
    );
    assert!(tools.iter().any(|t| t["name"] == "draw"));
    assert_eq!(
        replies[2]["result"]["isError"], true,
        "a click before any look"
    );
    assert_eq!(replies[3]["result"]["isError"], false);
    assert_eq!(replies[3]["result"]["content"][1]["type"], "image");
    assert_eq!(replies[4]["error"]["code"], -32602);
    assert_eq!((world.borrow().performed.len(), asked), (1, 1));
}

#[test]
fn mcp_calls_end_when_the_user_stops() {
    let world = world();
    let look = || tool(("look", json!({"why": "x"})));
    let requests = [look(), tool(click()), look()];
    let (replies, _) = mcp_replies(&world, Decision::Stop, &requests);
    assert_eq!(replies[0]["result"]["isError"], false);
    for reply in &replies[1..] {
        let text = reply["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("stopped"), "{text}");
        assert!(reply["result"]["content"][1].is_null());
    }
    assert!(world.borrow().performed.is_empty());
}

#[test]
fn mcp_speaks_both_protocols() {
    let world = world();
    let meta = |v: &str| json!({"_meta": {"io.modelcontextprotocol/protocolVersion": v}});
    let discover = |v: &str| json!({"jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": meta(v)});
    let requests = [discover("2026-07-28"), discover("1999-01-01")];
    let (replies, _) = mcp_replies(&world, Decision::Allow, &requests);
    assert_eq!(replies[0]["result"]["resultType"], "complete");
    assert_eq!(replies[1]["error"]["code"], -32022);
}

#[test]
fn simple_commands_run_without_a_model() {
    let world = world();
    let mut desktop = FakeDesktop(world.clone());
    let mut provider = Scripted::new(scubadive::instant::parse("next tab").unwrap());
    let mut person = person(&world, Decision::Deny);
    let mut agent = agent(&mut desktop, &mut provider, &mut person, Approvals::Auto);
    let outcome = agent.run("next tab").unwrap();
    assert!(matches!(outcome, Outcome::Finished { success: true, .. }));
    assert_eq!(world.borrow().performed.len(), 1);
}

#[test]
fn questions_success_once_when_nothing_changed() {
    let w = world();
    w.borrow_mut().frozen = true;
    let mut p = script(vec![vec![click()], vec![finish()], vec![finish()]]);
    let (outcome, _) = run(&w, &mut p, Approvals::Auto, Decision::Deny, |_| {});
    assert_eq!(outcome.unwrap(), finished());
    assert!(p.results[0].text.contains("nothing on the screen changed"));
    assert!(p.results[1].failed && p.results[1].text.contains("Not finished"));
}

#[test]
fn believes_success_once_a_slow_screen_changed() {
    let w = world();
    w.borrow_mut().frozen = true;
    let mut p = script(vec![vec![click()], vec![finish()]]);
    let later = w.clone();
    let mut turns = 0;
    p.before_turn = Box::new(move || {
        turns += 1;
        if turns == 2 {
            later.borrow_mut().color = 20;
        }
    });
    let (outcome, _) = run(&w, &mut p, Approvals::Auto, Decision::Deny, |_| {});
    assert_eq!(outcome.unwrap(), finished());
}

#[test]
fn a_neutral_button_is_judged_by_its_dialog() {
    for (name, text, expected) in [
        ("OK", "Delete 3 items?", 1),
        ("Cancel", "Delete 3 items?", 0),
        ("OK", "Saved.", 0),
    ] {
        let w = world();
        let mut button = send_under_click();
        (button.name, button.dialog) = (name.into(), text.into());
        w.borrow_mut().elements = vec![button];
        let mut p = script(vec![vec![click()], vec![finish()]]);
        let (outcome, asked) = run(&w, &mut p, Approvals::Risky, Decision::Allow, |_| {});
        assert_eq!(outcome.unwrap(), finished());
        assert_eq!(asked, expected, "{name}: {text}");
        assert!(p.captions[0].contains(&format!("A dialog is open: \"{text}\"")));
    }
}
