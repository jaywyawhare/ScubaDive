use super::{Call, CallResult, End, Turn};
use crate::action::Tool;
use serde_json::{Value, json};

/// Describes the tools in the system prompt.
/// @param tools `&[Tool]` - the tools
/// @return `String` - text for the prompt
pub(super) fn instructions(tools: &[Tool]) -> String {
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
/// @param results `&[CallResult]` - one for each call
/// @return `String` - the text
pub(super) fn results(results: &[CallResult]) -> String {
    let line = |r: &CallResult| format!("Result of call {}: {}\n", r.id, r.said());
    results.iter().map(line).collect()
}

/// Reads a whole reply that has its calls in the text.
/// @param reply `String` - the text
/// @return `Turn` - the reply
pub(super) fn turn(reply: String) -> Turn {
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

/// Drops reasoning that a model wrote before its answer.
/// @param reply `&str` - the text
/// @return `Result<&str, String>` - the answer, or an error while it still thinks
fn answer(reply: &str) -> Result<&str, String> {
    match reply.rsplit_once("</think>") {
        Some((_, answer)) => Ok(answer),
        None if reply.contains("<think>") => Err("it ended while still thinking".into()),
        None => Ok(reply),
    }
}

/// Numbers the calls of a reply.
/// @param values `&[Value]` - the calls as written
/// @return `Vec<Call>` - the calls
fn calls(values: &[Value]) -> Vec<Call> {
    let call = |(i, c): (usize, &Value)| Call {
        id: (i + 1).to_string(),
        name: c["name"].as_str().unwrap_or_default().into(),
        input: c.get("input").cloned().unwrap_or(json!({})),
    };
    values.iter().enumerate().map(call).collect()
}

/// Returns the sentence before the object with calls.
/// @param answer `&str` - the answer
/// @param start `usize` - where the object starts
/// @return `String` - the sentence
fn before(answer: &str, start: usize) -> String {
    let text = answer[..start].trim().trim_end_matches("```json");
    text.trim_end_matches("```").trim().into()
}

/// Finds the one object with calls; anything ambiguous is an error.
/// @param reply `&str` - the text
/// @return `Result<(String, Vec<Call>), String>` - the text before it and the calls
fn parse(reply: &str) -> Result<(String, Vec<Call>), String> {
    let answer = answer(reply)?;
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
    let calls = calls(object["calls"].as_array().map_or(&[], Vec::as_slice));
    if calls.is_empty() {
        return Err("\"calls\" is empty; use finish to end the task".into());
    }
    Ok((before(answer, *start), calls))
}

/// Reads the calls that are already complete in a reply still being written.
/// @param reply `&str` - the text so far
/// @return `Option<(String, Vec<Call>)>` - the text before the object and its complete calls
pub(super) fn so_far(reply: &str) -> Option<(String, Vec<Call>)> {
    let answer = answer(reply).ok()?;
    let key = answer.find("\"calls\"")?;
    let start = answer[..key].rfind('{')?;
    let after = answer[key + 7..].trim_start().strip_prefix(':')?;
    let mut rest = after.trim_start().strip_prefix('[')?;
    let mut values = Vec::new();
    loop {
        rest = rest.trim_start().trim_start_matches(',').trim_start();
        let mut next = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        match next.next() {
            Some(Ok(value)) if value.is_object() => {
                rest = &rest[next.byte_offset()..];
                values.push(value);
            }
            _ => break,
        }
    }
    Some((before(answer, start), calls(&values)))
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
    fn complete_calls_are_read_while_the_reply_is_written() {
        let reply = r#"I will type. {"calls": [{"name": "look", "input": {"why": "a"}}, {"name": "type_text", "input": {"text": "hel"#;
        let (text, calls) = so_far(reply).unwrap();
        assert_eq!((text.as_str(), calls.len()), ("I will type.", 1));
        assert_eq!(
            (calls[0].id.as_str(), calls[0].name.as_str()),
            ("1", "look")
        );
        let reply = format!("{reply}lo\", \"why\": \"b\"}}}}]}}");
        let inputs = |calls: Vec<Call>| calls.into_iter().map(|c| c.input).collect::<Vec<_>>();
        assert_eq!(
            inputs(so_far(&reply).unwrap().1),
            inputs(parse(&reply).unwrap().1)
        );
        assert!(so_far("<think>{\"calls\": [{\"name\": \"look\"}]").is_none());
        assert!(so_far("I will look").is_none());
        assert!(
            so_far(r#"{"calls": [{"name": "look", "input": {"why": "#)
                .unwrap()
                .1
                .is_empty()
        );
    }

    #[test]
    fn instructions_describe_every_tool() {
        let tools = crate::action::tools(true, true);
        let text = instructions(&tools);
        assert!(tools.iter().all(|t| text.contains(t.name)));
    }
}
