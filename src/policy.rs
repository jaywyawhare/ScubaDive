use crate::action::{Action, Chord, MainKey, Modifier, Request};

const LONG_TEXT: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Approvals {
    /// Ask before every click, drag, keystroke and typed text.
    Each,
    /// Ask when the model or a local rule says the action may be hard to undo.
    Risky,
    /// Never ask. Only for a disposable machine.
    Auto,
}

/// Returns why approval is needed, or `None`.
pub fn needs_approval(mode: Approvals, request: &Request) -> Option<&'static str> {
    if !request.action.changes_state() {
        return None;
    }
    match mode {
        Approvals::Auto => None,
        Approvals::Each => Some("you asked to approve every action"),
        Approvals::Risky if request.consequential => Some("the model marked this as consequential"),
        Approvals::Risky => local_rule(request),
    }
}

/// Applies whatever the model claims.
fn local_rule(request: &Request) -> Option<&'static str> {
    match &request.action {
        Action::Click { .. } if request.target.as_deref().is_some_and(sounds_final) => {
            Some("the name of the control suggests that it is hard to undo")
        }
        Action::TypeText { text } if text.contains(|c: char| c.is_control() && c != '\t') => {
            Some("the text contains a line break or control character, which can submit it")
        }
        Action::TypeText { text } if text.chars().count() > LONG_TEXT => Some("the text is long"),
        Action::PressKeys { keys } => match Chord::parse(keys) {
            Ok(chord) if harmless(&chord) => None,
            _ => Some("this key or shortcut may submit, delete or close something"),
        },
        _ => None,
    }
}

/// Matches English words only.
fn sounds_final(target: &str) -> bool {
    const WORDS: [&str; 34] = [
        "accept",
        "agree",
        "allow",
        "apply",
        "approve",
        "authorize",
        "book",
        "buy",
        "confirm",
        "delete",
        "deploy",
        "discard",
        "donate",
        "erase",
        "install",
        "merge",
        "order",
        "pay",
        "post",
        "publish",
        "purchase",
        "remove",
        "reply",
        "reset",
        "send",
        "share",
        "sign",
        "submit",
        "subscribe",
        "transfer",
        "trash",
        "uninstall",
        "unsubscribe",
        "checkout",
    ];
    target
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| WORDS.contains(&word))
}

/// Allowlists shortcuts; all others ask.
fn harmless(chord: &Chord) -> bool {
    use MainKey::*;
    let navigation = matches!(
        chord.key,
        Some(Tab | Escape | Home | End | PageUp | PageDown | Up | Down | Left | Right)
    );
    let only_shift = chord.modifiers.iter().all(|m| *m == Modifier::Shift);
    let main = if cfg!(target_os = "macos") {
        Modifier::Meta
    } else {
        Modifier::Ctrl
    };
    let shortcut = chord.modifiers == [main]
        && matches!(chord.key, Some(Char('a' | 'c' | 'f' | 'l' | 't' | 'z')));
    (navigation && only_shift) || shortcut
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(name: &str, input: serde_json::Value) -> Request {
        Request::parse(name, &input).unwrap()
    }

    fn asks(mode: Approvals, r: &Request) -> bool {
        needs_approval(mode, r).is_some()
    }

    #[test]
    fn model_cannot_talk_its_way_past_local_rules() {
        for keys in [
            "enter",
            "mod+q",
            "mod+w",
            "delete",
            "alt+f4",
            "meta",
            "x",
            "ctrl+alt+delete",
        ] {
            let r = request("press_keys", json!({"keys": keys, "consequential": false}));
            assert!(asks(Approvals::Risky, &r), "{keys}");
        }
        for text in ["rm -rf x\n", "a\rb", &"x".repeat(201)] {
            let r = request("type_text", json!({"text": text, "consequential": false}));
            assert!(asks(Approvals::Risky, &r), "{text:?}");
        }
    }

    #[test]
    fn harmless_actions_pass_in_risky_mode() {
        for keys in ["tab", "shift+tab", "down", "mod+c", "escape"] {
            let r = request("press_keys", json!({"keys": keys, "consequential": false}));
            assert!(!asks(Approvals::Risky, &r), "{keys}");
        }
        let r = request(
            "type_text",
            json!({"text": "hello", "consequential": false}),
        );
        assert!(!asks(Approvals::Risky, &r));
        assert!(asks(Approvals::Each, &r));
    }

    #[test]
    fn control_names_count_whatever_the_model_claims() {
        let click = json!({"x": 1, "y": 1, "button": "left", "count": 1, "consequential": false});
        let mut r = request("click", click);
        for (target, expected) in [
            ("button \"Send\"", true),
            ("button \"Delete account…\"", true),
            ("text field \"Sender\"", false),
            ("tab \"Inbox\"", false),
        ] {
            r.target = Some(target.into());
            assert_eq!(asks(Approvals::Risky, &r), expected, "{target}");
        }
    }

    #[test]
    fn model_claim_can_only_tighten() {
        let click = json!({"x": 1, "y": 1, "button": "left", "count": 1, "consequential": true});
        assert!(asks(Approvals::Risky, &request("click", click)));
        let look = request("look", json!({}));
        assert!(!asks(Approvals::Each, &look));
    }
}
