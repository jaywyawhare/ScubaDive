use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MAX_TEXT_CHARS: usize = 4_000;
pub const MAX_WAIT_MS: u64 = 10_000;
pub const MAX_SCROLL: i32 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Arrow,
    Circle,
    Highlight,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Click {
        #[serde(flatten)]
        at: Point,
        button: MouseButton,
        count: u8,
    },
    ClickElement {
        id: usize,
        button: MouseButton,
        count: u8,
    },
    MovePointer {
        #[serde(flatten)]
        to: Point,
    },
    Drag {
        from: Point,
        to: Point,
    },
    Scroll {
        #[serde(flatten)]
        at: Point,
        direction: Direction,
        amount: i32,
    },
    TypeText {
        text: String,
    },
    PressKeys {
        keys: String,
    },
    Wait {
        ms: u64,
    },
    Look {},
    OpenApp {
        name: String,
    },
    OpenUrl {
        url: String,
    },
    Draw {
        shape: Shape,
        from: Point,
        to: Point,
        label: String,
    },
    AskUser {
        question: String,
    },
    Finish {
        success: bool,
        summary: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub action: Action,
    pub why: String,
    pub consequential: bool,
    pub target: Option<String>,
}

impl Request {
    /// Describes the action and its target.
    /// @return `String` - the sentence
    pub fn describe(&self) -> String {
        self.on_target(self.action.describe())
    }

    /// Describes the request without revealing typed text.
    /// @return `String` - the sentence to speak
    pub fn describe_aloud(&self) -> String {
        self.on_target(self.action.describe_aloud())
    }

    /// Adds the target to a description.
    /// @param action `String` - what is done
    /// @return `String` - the description
    fn on_target(&self, action: String) -> String {
        match &self.target {
            Some(target) => format!("{action} on {target}"),
            None => action,
        }
    }

    /// Reads and checks a tool call.
    /// @param name `&str` - tool name
    /// @param input `&Value` - tool arguments
    /// @return `Result<Self>` - the request, or why it is invalid
    pub fn parse(name: &str, input: &Value) -> Result<Self> {
        let action: Action = serde_json::from_value(json!({ name: input }))
            .map_err(|e| anyhow::anyhow!("invalid `{name}` call: {e}"))?;
        action.validate()?;
        Ok(Self {
            action,
            why: input["why"].as_str().unwrap_or_default().to_owned(),
            consequential: input["consequential"].as_bool().unwrap_or(true),
            target: None,
        })
    }
}

impl Action {
    /// Checks the limits of every field.
    /// @return `Result<()>` - an error that names the bad field
    fn validate(&self) -> Result<()> {
        for p in self.points() {
            ensure!(
                p.x.is_finite() && p.y.is_finite(),
                "coordinates must be finite"
            );
        }
        match self {
            Action::Click { count, .. } | Action::ClickElement { count, .. } => {
                ensure!((1..=3).contains(count), "count must be 1 to 3");
            }
            Action::Scroll { amount, .. } => ensure!(
                (1..=MAX_SCROLL).contains(amount),
                "amount must be 1 to {MAX_SCROLL}"
            ),
            Action::TypeText { text } => {
                ensure!(!text.is_empty(), "text is empty");
                ensure!(
                    text.chars().count() <= MAX_TEXT_CHARS,
                    "text is longer than {MAX_TEXT_CHARS} characters; split it"
                );
            }
            Action::PressKeys { keys } => {
                Chord::parse(keys)?;
            }
            Action::OpenApp { name } => ensure!(
                !name.trim().is_empty()
                    && !name.starts_with('-')
                    && !name.contains(['/', '\\', '\0']),
                "give the name of an app, not a path"
            ),
            Action::OpenUrl { url } => {
                web_host(url)?;
            }
            Action::Wait { ms } => ensure!(*ms <= MAX_WAIT_MS, "ms must be at most {MAX_WAIT_MS}"),
            _ => {}
        }
        Ok(())
    }

    /// Lists the positions the action uses.
    /// @return `Vec<Point>` - the positions, in order
    pub fn points(&self) -> Vec<Point> {
        match self {
            Action::Click { at, .. } | Action::Scroll { at, .. } => vec![*at],
            Action::MovePointer { to } => vec![*to],
            Action::Drag { from, to } | Action::Draw { from, to, .. } => vec![*from, *to],
            _ => vec![],
        }
    }

    /// Converts every position of the action.
    /// @param f `impl Fn(Point) -> Result<Point>` - the conversion
    /// @return `Result<Action>` - the converted action
    pub fn map_points(&self, f: impl Fn(Point) -> Result<Point>) -> Result<Action> {
        let mut out = self.clone();
        match &mut out {
            Action::Click { at, .. } | Action::Scroll { at, .. } => *at = f(*at)?,
            Action::MovePointer { to } => *to = f(*to)?,
            Action::Drag { from, to } | Action::Draw { from, to, .. } => {
                *from = f(*from)?;
                *to = f(*to)?;
            }
            _ => {}
        }
        Ok(out)
    }

    /// Tells whether the action can change something on the computer.
    /// @return `bool` - true for clicks, keys, text, apps and addresses
    pub fn changes_state(&self) -> bool {
        matches!(
            self,
            Action::Click { .. }
                | Action::ClickElement { .. }
                | Action::Drag { .. }
                | Action::TypeText { .. }
                | Action::PressKeys { .. }
                | Action::OpenApp { .. }
                | Action::OpenUrl { .. }
        )
    }

    /// Tells whether success is expected to be visible.
    /// @return `bool` - true if the screen should change
    pub fn shows(&self) -> bool {
        match self {
            Action::PressKeys { keys } => {
                Chord::parse(keys).is_ok_and(|chord| chord.key == Some(MainKey::Enter))
            }
            _ => self.changes_state(),
        }
    }

    /// Describes the action without typed text or positions.
    /// @return `String` - the words to speak
    fn describe_aloud(&self) -> String {
        match self {
            Action::TypeText { .. } => "type some text".into(),
            Action::Click { button, .. } => format!("{button:?} click").to_lowercase(),
            Action::Drag { .. } => "drag".into(),
            other => other.describe(),
        }
    }

    /// Describes the action in full.
    /// @return `String` - the description
    pub fn describe(&self) -> String {
        let p = |p: &Point| format!("({:.0}, {:.0})", p.x, p.y);
        match self {
            Action::Click { at, button, count } => {
                let times = match count {
                    1 => "",
                    2 => "double-",
                    _ => "triple-",
                };
                format!("{times}click {button:?} at {}", p(at)).to_lowercase()
            }
            Action::ClickElement { id, .. } => format!("click control {id}"),
            Action::MovePointer { to } => format!("move pointer to {}", p(to)),
            Action::Drag { from, to } => format!("drag from {} to {}", p(from), p(to)),
            Action::Scroll {
                at,
                direction,
                amount,
            } => format!("scroll {direction:?} by {amount} at {}", p(at)).to_lowercase(),
            Action::TypeText { text } => format!("type {text:?}"),
            Action::PressKeys { keys } => format!("press {keys}"),
            Action::Wait { ms } => format!("wait {ms} ms"),
            Action::Look {} => "look at the screen".into(),
            Action::OpenApp { name } => format!("open the app {name:?}"),
            Action::OpenUrl { url } => format!("open {url}"),
            Action::Draw { label, .. } => format!("draw: {label}"),
            Action::AskUser { question } => format!("ask: {question}"),
            Action::Finish { summary, .. } => format!("finish: {summary}"),
        }
    }
}

/// Checks a plain web address.
/// @param url `&str` - http or https address
/// @return `Result<&str>` - its host
pub fn web_host(url: &str) -> Result<&str> {
    let rest = url.strip_prefix("https://");
    let rest = rest.or_else(|| url.strip_prefix("http://"));
    let host = rest.and_then(|r| r.split(['/', '?', '#']).next());
    let named = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | ':');
    match host {
        Some(host)
            if !host.is_empty()
                && host.chars().all(named)
                && !url.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"') =>
        {
            Ok(host)
        }
        _ => bail!("give a full web address that starts with https:// or http://"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Ctrl,
    Alt,
    Shift,
    Meta,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainKey {
    Char(char),
    Function(u8),
    Enter,
    Tab,
    Escape,
    Space,
    Backspace,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chord {
    pub modifiers: Vec<Modifier>,
    pub key: Option<MainKey>,
}

impl Chord {
    /// Reads a shortcut such as `mod+shift+t`.
    /// @param spec `&str` - keys joined by +
    /// @return `Result<Self>` - the shortcut
    pub fn parse(spec: &str) -> Result<Self> {
        let (mut modifiers, mut key) = (Vec::new(), None);
        for part in spec.split('+').map(|p| p.trim().to_lowercase()) {
            let modifier = match part.as_str() {
                "mod" if cfg!(target_os = "macos") => Some(Modifier::Meta),
                "mod" | "ctrl" | "control" => Some(Modifier::Ctrl),
                "alt" | "option" => Some(Modifier::Alt),
                "shift" => Some(Modifier::Shift),
                "meta" | "cmd" | "command" | "win" | "super" => Some(Modifier::Meta),
                _ => None,
            };
            if let Some(m) = modifier {
                if !modifiers.contains(&m) {
                    modifiers.push(m);
                }
                continue;
            }
            ensure!(key.is_none(), "`{spec}` has more than one main key");
            key = Some(MainKey::parse(&part)?);
        }
        Ok(Self { modifiers, key })
    }
}

impl MainKey {
    /// Reads the name of one key.
    /// @param s `&str` - lowercase name
    /// @return `Result<Self>` - the key
    fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "enter" | "return" => Self::Enter,
            "tab" => Self::Tab,
            "escape" | "esc" => Self::Escape,
            "space" => Self::Space,
            "backspace" => Self::Backspace,
            "delete" | "del" => Self::Delete,
            "home" => Self::Home,
            "end" => Self::End,
            "pageup" | "page_up" => Self::PageUp,
            "pagedown" | "page_down" => Self::PageDown,
            "up" => Self::Up,
            "down" => Self::Down,
            "left" => Self::Left,
            "right" => Self::Right,
            "plus" => Self::Char('+'),
            _ => {
                let mut chars = s.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) if !c.is_control() => Self::Char(c),
                    (Some('f'), Some(_)) => match s[1..].parse::<u8>() {
                        Ok(n @ 1..=12) => Self::Function(n),
                        _ => bail!("unknown key `{s}`"),
                    },
                    _ => bail!("unknown key `{s}`"),
                }
            }
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Coordinates {
    #[value(help = "Pixels in the screenshot that was sent")]
    Pixels,
    #[value(help = "0 to 1000 on each axis, which some vision models are trained on")]
    Norm1000,
}

impl Coordinates {
    /// Tells a model how to give positions.
    /// @return `&'static str` - text for the prompt
    pub fn explain(self) -> &'static str {
        match self {
            Self::Pixels => {
                "Positions are pixels in the latest screenshot, with (0, 0) at its top left."
            }
            Self::Norm1000 => {
                "Positions are 0 to 1000 on each axis of the latest screenshot, whatever its \
                 size, with (0, 0) at its top left and (1000, 1000) at its bottom right."
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

impl Tool {
    /// Builds a tool whose every field is required.
    /// @param name `&'static str` - tool name
    /// @param description `&'static str` - what it does
    /// @param fields `Value` - JSON Schema of each field
    /// @return `Self` - the tool
    pub fn new(name: &'static str, description: &'static str, fields: Value) -> Self {
        let required: Vec<_> = fields.as_object().unwrap().keys().cloned().collect();
        Self {
            name,
            description,
            schema: json!({"type": "object", "properties": fields,
                           "required": required, "additionalProperties": false}),
        }
    }
}

/// Builds the tool definitions in a fixed order.
/// @param elements `bool` - offer click_element
/// @param guide `bool` - offer draw
/// @return `Vec<Tool>` - the tools
pub fn tools(elements: bool, guide: bool) -> Vec<Tool> {
    let num = || json!({"type": "number"});
    let point = || {
        json!({"type": "object", "properties": {"x": num(), "y": num()},
               "required": ["x", "y"], "additionalProperties": false})
    };
    let button = || json!({"type": "string", "enum": ["left", "right", "middle"]});
    let why = || json!({"type": "string", "description": "One short sentence for the user: what this does."});
    let consequential = || {
        json!({"type": "boolean", "description":
            "True if this sends, buys, deletes, submits, publishes, installs, signs in, \
             changes settings, or is otherwise hard to undo. When unsure, true."})
    };
    let tool = Tool::new;
    let mut tools = vec![
        tool(
            "click",
            "Click at a position in the latest screenshot. count is 1, 2 or 3.",
            json!({
                "x": num(), "y": num(),
                "button": button(),
                "count": {"type": "integer"},
                "why": why(), "consequential": consequential()
            }),
        ),
        tool(
            "move_pointer",
            "Move the pointer without clicking, for example to reveal a tooltip.",
            json!({"x": num(), "y": num(), "why": why()}),
        ),
        tool(
            "drag",
            "Press the left button at one position, move, and release at another.",
            json!({"from": point(), "to": point(), "why": why(), "consequential": consequential()}),
        ),
        tool(
            "scroll",
            "Scroll at a position. amount is wheel notches, 1 to 30.",
            json!({
                "x": num(), "y": num(),
                "direction": {"type": "string", "enum": ["up", "down", "left", "right"]},
                "amount": {"type": "integer"}, "why": why()
            }),
        ),
        tool(
            "type_text",
            "Type literal text into whatever has keyboard focus.",
            json!({"text": {"type": "string"}, "why": why(), "consequential": consequential()}),
        ),
        tool(
            "press_keys",
            "Press one key or shortcut, such as `enter` or `mod+shift+t`. `mod` is Command \
             on macOS and Control elsewhere.",
            json!({"keys": {"type": "string"}, "why": why(), "consequential": consequential()}),
        ),
        tool(
            "wait",
            "Wait for the screen to settle. ms is at most 10000.",
            json!({"ms": {"type": "integer"}, "why": why()}),
        ),
        tool(
            "open_app",
            "Open an app, or bring it to the front, by its name.",
            json!({"name": {"type": "string"}, "why": why(), "consequential": consequential()}),
        ),
        tool(
            "open_url",
            "Open a web address in the default browser.",
            json!({"url": {"type": "string"}, "why": why(), "consequential": consequential()}),
        ),
        tool(
            "look",
            "Get a fresh screenshot without doing anything.",
            json!({"why": why()}),
        ),
        tool(
            "ask_user",
            "Ask the user a question when you cannot continue without their answer.",
            json!({"question": {"type": "string"}}),
        ),
        tool(
            "finish",
            "End the task. Say plainly what was and was not done.",
            json!({"success": {"type": "boolean"}, "summary": {"type": "string"}}),
        ),
    ];
    if guide {
        tools.push(tool(
            "draw",
            "Draw on the screen to explain something, then wait until the user clicks or presses a \
             key. An arrow points at `to`. A circle or highlight fills the box between the corners \
             `from` and `to`.",
            json!({
                "shape": {"type": "string", "enum": ["arrow", "circle", "highlight"]},
                "from": point(), "to": point(),
                "label": {"type": "string", "description": "At most 60 characters, shown there."}
            }),
        ));
    }
    if elements {
        tools.push(tool(
            "click_element",
            "Click a control from the latest list by its number. More precise than click, so \
             prefer it when the control is listed. count is 1, 2 or 3.",
            json!({
                "id": {"type": "integer"},
                "button": button(),
                "count": {"type": "integer"},
                "why": why(), "consequential": consequential()
            }),
        ));
    }
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_tool_shape() {
        let cases = [
            (
                "click",
                json!({"x": 1, "y": 2.5, "button": "left", "count": 2}),
            ),
            ("move_pointer", json!({"x": 1, "y": 2})),
            (
                "drag",
                json!({"from": {"x": 1, "y": 2}, "to": {"x": 3, "y": 4}}),
            ),
            (
                "scroll",
                json!({"x": 1, "y": 2, "direction": "down", "amount": 3}),
            ),
            ("type_text", json!({"text": "hi"})),
            ("press_keys", json!({"keys": "mod+s"})),
            ("wait", json!({"ms": 10})),
            ("open_app", json!({"name": "Notes"})),
            ("open_url", json!({"url": "https://example.com/a?b=c"})),
            ("look", json!({"why": "check"})),
            ("ask_user", json!({"question": "?"})),
            ("finish", json!({"success": true, "summary": "ok"})),
            (
                "draw",
                json!({"shape": "arrow", "from": {"x": 1, "y": 2}, "to": {"x": 3, "y": 4}, "label": "x"}),
            ),
            (
                "click_element",
                json!({"id": 3, "button": "left", "count": 1}),
            ),
        ];
        for (name, input) in &cases {
            Request::parse(name, input).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        let names: Vec<_> = tools(true, true).iter().map(|t| t.name).collect();
        assert_eq!(names, cases.iter().map(|c| c.0).collect::<Vec<_>>());
    }

    #[test]
    fn rejects_bad_input() {
        for (name, input) in [
            (
                "click",
                json!({"x": 1, "y": 2, "button": "left", "count": 9}),
            ),
            ("click", json!({"x": 1, "button": "left", "count": 1})),
            ("type_text", json!({"text": ""})),
            ("press_keys", json!({"keys": "a+b"})),
            ("press_keys", json!({"keys": "f99"})),
            ("wait", json!({"ms": 999_999})),
            ("format_disk", json!({})),
            ("click", Value::Null),
        ] {
            assert!(Request::parse(name, &input).is_err(), "{name} {input}");
        }
    }

    #[test]
    fn missing_consequential_claim_is_treated_as_true() {
        let r = Request::parse("type_text", &json!({"text": "x"})).unwrap();
        assert!(r.consequential);
    }

    #[test]
    fn typed_text_is_never_said_aloud() {
        let r = Request::parse("type_text", &json!({"text": "secret"})).unwrap();
        assert!(!r.describe_aloud().contains("secret"));
    }

    #[test]
    fn chords() {
        let c = Chord::parse("Ctrl+Shift+T").unwrap();
        assert_eq!(c.modifiers, [Modifier::Ctrl, Modifier::Shift]);
        assert_eq!(c.key, Some(MainKey::Char('t')));
        assert_eq!(Chord::parse("f5").unwrap().key, Some(MainKey::Function(5)));
        assert_eq!(Chord::parse("meta").unwrap().key, None);
        assert!(Chord::parse("ctrl+").is_err());
        assert!(Chord::parse("é").is_ok());
    }
}
