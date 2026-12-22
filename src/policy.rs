use crate::action::{Action, Chord, MainKey, Modifier, Request, web_host};

const LONG_TEXT: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Approvals {
    #[value(help = "Ask before every click, drag, keystroke and typed text")]
    Each,
    #[value(help = "Ask when the model or a local rule says the action may be hard to undo")]
    Risky,
    #[value(help = "Never ask. Only for a disposable machine")]
    Auto,
}

/// Decides whether the user is asked.
/// @param mode `Approvals` - when to ask
/// @param request `&Request` - the action
/// @return `Option<&'static str>` - why, or none if not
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

/// Refuses shortcuts that lock the computer, log out, force-quit or switch consoles.
/// @param request `&Request` - the action
/// @return `Option<&'static str>` - why it is never sent, or none
pub fn never(request: &Request) -> Option<&'static str> {
    const WHY: &str = "Not run: ScubaDive never sends shortcuts that lock the computer, log out, \
                       force-quit apps or switch consoles.";
    let Action::PressKeys { keys } = &request.action else {
        return None;
    };
    let chord = Chord::parse(keys).ok()?;
    let has = |m: &[Modifier]| {
        m.len() == chord.modifiers.len() && m.iter().all(|m| chord.modifiers.contains(m))
    };
    use MainKey::*;
    use Modifier::*;
    let banned = if cfg!(target_os = "macos") {
        match chord.key {
            Some(Char('q')) => {
                has(&[Ctrl, Meta]) || has(&[Meta, Shift]) || has(&[Meta, Alt, Shift])
            }
            Some(Escape) => has(&[Meta, Alt]) || has(&[Meta, Alt, Shift]),
            _ => false,
        }
    } else {
        match chord.key {
            Some(Char('l')) => has(&[Meta]) || has(&[Ctrl, Alt]),
            Some(Delete | Backspace | Function(_)) => has(&[Ctrl, Alt]),
            _ => false,
        }
    };
    banned.then_some(WHY)
}

/// Applies whatever the model claims.
/// @param request `&Request` - the action
/// @return `Option<&'static str>` - why it needs approval, or none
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
        Action::OpenUrl { url } if !web_host(url).is_ok_and(|host| only(url, host)) => {
            Some("the address is more than a site's name, so it can carry information out")
        }
        _ => None,
    }
}

/// Tells whether an address is just `host`.
/// @param url `&str` - the address
/// @param host `&str` - its host
/// @return `bool` - true if it is
fn only(url: &str, host: &str) -> bool {
    url.trim_end_matches('/').ends_with(&format!("://{host}"))
}

/// Tells whether a control sounds hard to undo, in English.
/// @param target `&str` - name of the control
/// @return `bool` - true if it does
fn sounds_final(target: &str) -> bool {
    const WORDS: [&str; 39] = [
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
        "deleted",
        "deploy",
        "discard",
        "donate",
        "erase",
        "install",
        "merge",
        "order",
        "overwrite",
        "pay",
        "permanently",
        "post",
        "publish",
        "purchase",
        "remove",
        "replace",
        "reply",
        "reset",
        "send",
        "share",
        "sign",
        "submit",
        "subscribe",
        "transfer",
        "trash",
        "undone",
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
/// @param chord `&Chord` - the shortcut
/// @return `bool` - true if it is on the list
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

    /// Builds a request.
    /// @param name `&str` - tool name
    /// @param input `serde_json::Value` - tool arguments
    /// @return `Request` - the request
    fn request(name: &str, input: serde_json::Value) -> Request {
        Request::parse(name, &input).unwrap()
    }

    /// Tells whether a request needs approval.
    /// @param mode `Approvals` - when to ask
    /// @param r `&Request` - the request
    /// @return `bool` - true if it does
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
            ("button \"OK\" in the dialog \"Delete 3 items?\"", true),
            ("button \"OK\" in the dialog \"Saved.\"", false),
        ] {
            r.target = Some(target.into());
            assert_eq!(asks(Approvals::Risky, &r), expected, "{target}");
        }
    }

    #[test]
    fn addresses_that_can_carry_data_ask() {
        for (url, expected) in [
            ("https://example.com", false),
            ("https://example.com/", false),
            ("https://example.com/482913", true),
            ("https://example.com?q=secret", true),
        ] {
            let r = request("open_url", json!({"url": url, "consequential": false}));
            assert_eq!(asks(Approvals::Risky, &r), expected, "{url}");
        }
    }

    #[test]
    fn locking_and_logging_out_are_never_sent() {
        let keys = |keys: &str| request("press_keys", json!({"keys": keys}));
        let banned: &[&str] = if cfg!(target_os = "macos") {
            &["ctrl+cmd+q", "cmd+shift+q", "cmd+option+escape"]
        } else {
            &["win+l", "ctrl+alt+delete", "ctrl+alt+f2"]
        };
        for k in banned {
            assert!(never(&keys(k)).is_some(), "{k}");
        }
        for k in ["mod+q", "mod+l", "ctrl+alt+t", "escape", "shift+delete"] {
            assert!(never(&keys(k)).is_none(), "{k}");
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
