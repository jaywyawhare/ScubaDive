use serde_json::{Value, json};

pub type Calls = Vec<(&'static str, Value)>;

const BACK: &str = if cfg!(target_os = "macos") {
    "mod+["
} else {
    "alt+left"
};
const FORWARD: &str = if cfg!(target_os = "macos") {
    "mod+]"
} else {
    "alt+right"
};

/// Turns a simple command into steps that need no model, on a 0 to 1000 scale.
pub fn parse(task: &str) -> Option<Calls> {
    let said = task.trim().trim_end_matches(['.', '!']);
    let lower = said.to_lowercase();
    let lower = lower.strip_prefix("please ").unwrap_or(&lower);
    let rest = |verb: &str| said.get(said.len() - lower.strip_prefix(verb)?.len()..);
    if let Some(way) = lower.strip_prefix("scroll ") {
        let (way, amount) = match way.split_once(' ') {
            None => (way, 8),
            Some((way, "a little" | "a bit")) => (way, 3),
            Some((way, "a lot" | "more")) => (way, 20),
            _ => return None,
        };
        let known = ["up", "down", "left", "right"].contains(&way);
        return known.then(|| {
            let at = json!({"x": 500, "y": 500, "direction": way, "amount": amount});
            vec![("scroll", at)]
        });
    }
    let keys = match lower {
        "next tab" => "ctrl+tab",
        "previous tab" | "last tab" => "ctrl+shift+tab",
        "new tab" => "mod+t",
        "go back" => BACK,
        "go forward" => FORWARD,
        "reload" | "refresh" => "mod+r",
        "undo" => "mod+z",
        "copy" | "copy that" => "mod+c",
        "paste" => "mod+v",
        "select all" => "mod+a",
        "zoom in" => "mod+plus",
        "zoom out" => "mod+-",
        _ => "",
    };
    if !keys.is_empty() {
        return Some(press(keys));
    }
    if let Some(keys) = rest("press ") {
        crate::action::Chord::parse(keys).ok()?;
        return Some(press(keys));
    }
    if let Some(text) = rest("type ") {
        let text = text.strip_prefix('"')?.strip_suffix('"')?;
        if text.is_empty() || text.contains('"') {
            return None;
        }
        return Some(vec![(
            "type_text",
            json!({"text": text, "consequential": false}),
        )]);
    }
    let app = rest("open ")?;
    let app = app.strip_suffix(" app").unwrap_or(app);
    let simple = app.split(' ').count() <= 2
        && app.starts_with(char::is_uppercase)
        && app.chars().all(|c| c.is_alphanumeric() || c == ' ');
    simple.then(|| vec![("open_app", json!({"name": app, "consequential": false}))])
}

fn press(keys: &str) -> Calls {
    vec![("press_keys", json!({"keys": keys, "consequential": false}))]
}

/// Steps that show what a run looks like, meant for a dry run.
pub fn demo() -> Calls {
    let click = |x, y, why| {
        let place = json!({"x": x, "y": y, "button": "left", "count": 1,
                           "why": why, "consequential": false});
        ("click", place)
    };
    vec![
        (
            "wait",
            json!({"ms": 1500, "why": "First I look at your screen"}),
        ),
        click(500, 500, "Then I show where I would click"),
        (
            "wait",
            json!({"ms": 2000, "why": "You can stop me any time: hold Escape"}),
        ),
        click(300, 300, "With a real model, I would ask you before this"),
        (
            "wait",
            json!({"ms": 2500, "why": "This was a demo. Nothing was clicked"}),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_commands_need_no_model() {
        let first = |task: &str| parse(task).unwrap_or_else(|| panic!("{task}")).remove(0);
        assert_eq!(first("Scroll down").1["amount"], 8);
        assert_eq!(first("scroll up a little.").1["direction"], "up");
        assert_eq!(first("Next tab").1["keys"], "ctrl+tab");
        assert_eq!(first("press mod+shift+T").1["keys"], "mod+shift+T");
        assert_eq!(
            first("Please type \"Hello There\"").1["text"],
            "Hello There"
        );
        assert_eq!(first("open Visual Studio").1["name"], "Visual Studio");
        for (name, input) in ["scroll down", "next tab", "type \"a\"", "open Notes"].map(first) {
            crate::action::Request::parse(name, &input).unwrap();
        }
    }

    #[test]
    fn everything_else_goes_to_the_model() {
        for task in [
            "scroll down to the comments",
            "open the door",
            "open my last email",
            "Open Safari and find flights",
            "press the red button",
            "undo the last three edits",
            "copy the second paragraph",
            "type a reply to Sam",
            "type \"hi\" and press \"Send\"",
            "",
        ] {
            assert!(parse(task).is_none(), "{task}");
        }
    }

    #[test]
    fn demo_steps_are_valid() {
        for (name, input) in demo() {
            crate::action::Request::parse(name, &input).unwrap();
        }
    }
}
