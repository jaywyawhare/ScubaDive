use super::{Call, CallResult, End, Turn};
use crate::action::Tool;
use serde_json::{Value, json};

/// Describes the tools in the system prompt.
pub fn instructions(tools: &[Tool]) -> String {
    let mut out = String::from(
        "\n\nYou act by writing JSON. Every reply must contain exactly one JSON object of this \
         form, and may have a short sentence before it:\n\
         {\"calls\": [{\"name\": \"press_keys\", \"input\": {\"keys\": \"tab\", \"why\": \"Go to \
         the next field\", \"consequential\": false}}]}\n\n\
         These are the possible calls. Every input field is required:\n",
    );
    for t in tools {
        let fields = &t.schema["properties"];
        out.push_str(&format!(
            "\n{}: {}\n  input: {fields}\n",
            t.name, t.description
        ));
    }
    out
}

/// Describes what the calls of the last reply did.
pub fn results(results: &[CallResult]) -> String {
    let line = |r: &CallResult| format!("Result of call {}: {}\n", r.id, r.said());
    results.iter().map(line).collect()
}

/// Reads a whole reply that has its calls in the text.
pub fn turn(reply: String) -> Turn {
    match parse(&reply) {
        Ok((text, calls)) => Turn {
            text,
            calls,
            end: End::Complete,
        },
        Err(why) => Turn {
            text: reply,
            calls: vec![],
            end: End::Malformed(why),
        },
    }
}

/// Finds the one object with calls; anything ambiguous is an error.
fn parse(reply: &str) -> Result<(String, Vec<Call>), String> {
    let answer = match reply.rsplit_once("</think>") {
        Some((_, answer)) => answer,
        None if reply.contains("<think>") => return Err("it ended while still thinking".into()),
        None => reply,
    };
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = answer[at..].find('{').map(|i| at + i) {
        let mut values = serde_json::Deserializer::from_str(&answer[start..]).into_iter::<Value>();
        match values.next() {
            Some(Ok(value)) => {
                at = start + values.byte_offset();
                if value["calls"].is_array() {
                    found.push((start, value));
                }
            }
            _ => at = start + 1,
        }
    }
    let [(start, object)] = found.as_slice() else {
        return Err(match found.len() {
            0 => "it has no valid JSON object with \"calls\"".into(),
            n => format!("it has {n} JSON objects with \"calls\", but only one is allowed"),
        });
    };
    let calls: Vec<_> = object["calls"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, c)| Call {
            id: (i + 1).to_string(),
            name: c["name"].as_str().unwrap_or_default().into(),
            input: c.get("input").cloned().unwrap_or(json!({})),
        })
        .collect();
    if calls.is_empty() {
        return Err("\"calls\" is empty; use finish to end the task".into());
    }
    let before = answer[..*start].trim().trim_end_matches("```json");
    Ok((before.trim_end_matches("```").trim().into(), calls))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOK: &str = r#"{"calls": [{"name": "look", "input": {"why": "{see}"}}]}"#;

    #[test]
    fn finds_calls_in_common_reply_styles() {
        for reply in [
            LOOK.to_owned(),
            format!("I will look.\n```json\n{LOOK}\n```\nDone."),
            format!("<think>maybe {LOOK}</think>\nI will look. {LOOK}"),
            format!("Set {{x}} aside. {LOOK}"),
        ] {
            let (_, calls) = parse(&reply).unwrap_or_else(|e| panic!("{reply}: {e}"));
            assert_eq!((calls.len(), calls[0].name.as_str()), (1, "look"));
            assert_eq!(calls[0].input["why"], "{see}");
        }
        let (text, _) = parse(&format!("I will look.\n```json\n{LOOK}\n```")).unwrap();
        assert_eq!(text, "I will look.");
    }

    #[test]
    fn refuses_to_guess() {
        for reply in [
            "I clicked it.".to_owned(),
            format!("{LOOK} or {LOOK}"),
            format!("<think>{LOOK}"),
            LOOK[..40].to_owned(),
            r#"{"calls": []}"#.to_owned(),
        ] {
            assert!(parse(&reply).is_err(), "{reply}");
        }
    }

    #[test]
    fn instructions_describe_every_tool() {
        let tools = crate::action::tools(true, true);
        let text = instructions(&tools);
        assert!(tools.iter().all(|t| text.contains(t.name)));
    }
}
