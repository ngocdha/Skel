//! Mends the arguments of a call that are no JSON object, where they can mean only one thing.
//!
//! Small models make three slips: a line break or a tab stands in a string as it is, the backslash of
//! an expression such as `\d`, `\.` or `\1` is not doubled, or the whole object is sent as a string.
//!
//! A slip also says that the model may not have escaped anything. `C:\Work\temp` is a folder to
//! whoever wrote it, and `C:\Work`, a tab and `emp` to JSON. With only the first backslash mended, a
//! command would remove another folder. So every escape beside a slip is in doubt but `\"`, as a
//! string can hold a quote in no other way. Arguments with such an escape stay as they came.
//!
//! So do those with a backslash before anything else. It may take away what a sign means to a shell, or
//! be one too many as in `\'`, and these are two commands. Or a model takes it for an escape that JSON
//! does not have, but C, Python or a shell does: `\x03`, `\033` and `\e` are most likely keys to press,
//! and would be typed out.
use serde_json::Map;
use serde_json::Value;

/// Mends `arguments` in place, if that makes them an object. What the tool gets, what is asked about
/// and saved and what goes back to the model is then this text alone.
pub(super) fn mend(arguments: &mut String) {
    if is_object(arguments) {
        return;
    }
    let mended = match serde_json::from_str::<String>(arguments) {
        Ok(object) => Some(object),
        Err(_) => escaped(arguments),
    };
    // One that was cut off is still none.
    if let Some(mended) = mended.filter(|own| is_object(own)) {
        *arguments = mended;
    }
}

fn is_object(text: &str) -> bool {
    serde_json::from_str::<Map<String, Value>>(text).is_ok()
}

/// Whether a backslash before `next` can only belong to a regular expression. A digit is a group of it,
/// but two can be the number of a character.
fn is_expression(next: char, then: Option<char>) -> bool {
    match next {
        '.' | 'd' | 'D' | 's' | 'S' | 'w' | 'W' => true,
        '1'..='9' => !then.is_some_and(|then| then.is_ascii_digit()),
        _ => false,
    }
}

/// `text` with each slip in its strings escaped, or `None` if anything in them is in doubt.
fn escaped(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len() + 16);
    let mut in_string = false;
    let mut rest = text.chars();
    while let Some(sign) = rest.next() {
        match sign {
            '\\' if in_string => match rest.next()? {
                '"' => out.push_str("\\\""),
                next if is_expression(next, rest.clone().next()) => out.extend(['\\', '\\', next]),
                _ => return None,
            },
            '\0'..' ' if in_string => {
                let quoted = Value::from(sign.to_string()).to_string();
                out.push_str(quoted.trim_matches('"'));
            }
            _ => {
                in_string ^= sign == '"';
                out.push(sign);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
#[path = "arguments_tests.rs"]
mod tests;
