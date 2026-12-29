//! What is wrong with the arguments of a call, in words for the model.
//!
//! Core checks every call again and has the last word. This check runs earlier,
//! while Claude Code still waits for the result, so that Claude can be told and
//! send the call again.
use serde_json::Value;
use serde_json::json;

/// More that the host knows about a tool's arguments, such as how a patch is written.
pub type Check<'a> = &'a dyn Fn(&str, &Value) -> Result<(), String>;

/// Covers what Core allows in a tool's schema: `type`, `enum`, `properties`,
/// `required`, `additionalProperties`, `items` and `minItems`. `at` names the
/// value, and is empty for the arguments as a whole.
pub(crate) fn mismatch(schema: &Value, value: &Value, at: &str) -> Option<String> {
    let name = if at.is_empty() {
        "the arguments".to_owned()
    } else {
        format!("`{at}`")
    };
    if let Some(allowed) = schema["enum"].as_array()
        && !allowed.contains(value)
    {
        return Some(format!("{name} must be one of {}", json!(allowed)));
    }
    let (fits, kind) = match schema["type"].as_str()? {
        "string" => (value.is_string(), "a string"),
        "number" => (value.is_number(), "a number"),
        "integer" => (value.is_i64() || value.is_u64(), "an integer"),
        "boolean" => (value.is_boolean(), "true or false"),
        "null" => (value.is_null(), "null"),
        "array" => (value.is_array(), "an array"),
        "object" => (value.is_object(), "an object"),
        _ => return None,
    };
    if !fits {
        return Some(format!("{name} must be {kind}"));
    }
    if let Some(items) = value.as_array() {
        let least = schema["minItems"].as_u64().unwrap_or_default();
        if (items.len() as u64) < least {
            return Some(format!("{name} needs at least {least} items"));
        }
        return items
            .iter()
            .enumerate()
            .find_map(|(n, item)| mismatch(&schema["items"], item, &format!("{at}[{n}]")));
    }
    let fields = value.as_object()?;
    let inside = |key: &str| {
        if at.is_empty() {
            key.to_owned()
        } else {
            format!("{at}.{key}")
        }
    };
    for key in schema["required"].as_array().into_iter().flatten() {
        if let Some(key) = key.as_str()
            && !fields.contains_key(key)
        {
            return Some(format!("`{}` is missing", inside(key)));
        }
    }
    let known = schema["properties"].as_object();
    for (key, field) in fields {
        match known.and_then(|known| known.get(key)) {
            Some(schema) => {
                if let Some(wrong) = mismatch(schema, field, &inside(key)) {
                    return Some(wrong);
                }
            }
            None if schema["additionalProperties"] == false => {
                let known: Vec<_> = known
                    .into_iter()
                    .flatten()
                    .map(|(key, _)| format!("`{}`", inside(key)))
                    .collect();
                return Some(format!(
                    "`{}` is not an argument. The tool takes {}",
                    inside(key),
                    if known.is_empty() {
                        "none".to_owned()
                    } else {
                        known.join(", ")
                    }
                ));
            }
            None => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn says_what_is_wrong_with_the_arguments() {
        let schema = json!({
            "type": "object",
            "properties": {
                "cmd": {"type": "string"},
                "timeout_ms": {"type": "integer"},
                "mode": {"type": "string", "enum": ["fast", "slow"]},
                "paths": {"type": "array", "items": {"type": "string"}, "minItems": 1},
                "env": {"type": "object", "properties": {"tty": {"type": "boolean"}},
                    "required": ["tty"], "additionalProperties": false},
                "free": {"type": "object"},
            },
            "required": ["cmd"],
            "additionalProperties": false,
        });
        for (value, wrong) in [
            (json!({"cmd": "ls"}), None),
            (
                json!({"cmd": "ls", "timeout_ms": 5, "mode": "fast", "paths": ["a"]}),
                None,
            ),
            (
                json!({"cmd": "ls", "env": {"tty": true}, "free": {"any": [1]}}),
                None,
            ),
            (json!([]), Some("the arguments must be an object")),
            (json!({}), Some("`cmd` is missing")),
            (json!({"cmd": 7}), Some("`cmd` must be a string")),
            (
                json!({"cmd": "ls", "timeout_ms": 1.5}),
                Some("`timeout_ms` must be an integer"),
            ),
            (
                json!({"cmd": "ls", "timeout_ms": "5"}),
                Some("`timeout_ms` must be an integer"),
            ),
            (
                json!({"cmd": "ls", "mode": "other"}),
                Some("`mode` must be one of [\"fast\",\"slow\"]"),
            ),
            (
                json!({"cmd": "ls", "paths": []}),
                Some("`paths` needs at least 1 items"),
            ),
            (
                json!({"cmd": "ls", "paths": ["a", 2]}),
                Some("`paths[1]` must be a string"),
            ),
            (
                json!({"cmd": "ls", "env": {}}),
                Some("`env.tty` is missing"),
            ),
            (
                json!({"cmd": "ls", "env": {"tty": 1}}),
                Some("`env.tty` must be true or false"),
            ),
            (
                json!({"cmd": "ls", "env": {"tty": true, "x": 1}}),
                Some("`env.x` is not an argument. The tool takes `env.tty`"),
            ),
            (
                json!({"command": "ls", "cmd": "ls"}),
                Some(
                    "`command` is not an argument. The tool takes `cmd`, `env`, `free`, `mode`, `paths`, `timeout_ms`",
                ),
            ),
        ] {
            assert_eq!(mismatch(&schema, &value, "").as_deref(), wrong, "{value}");
        }
    }

    #[test]
    fn leaves_what_it_does_not_know_to_core() {
        let open = json!({"type": "object", "properties": {"a": {}}});
        for value in [json!({"a": 1}), json!({"b": [1]}), json!({})] {
            assert_eq!(mismatch(&open, &value, ""), None, "{value}");
        }
        assert_eq!(mismatch(&json!({}), &json!(7), ""), None);
        assert_eq!(mismatch(&json!({"type": "tuple"}), &json!(7), ""), None);
        let none = json!({"type": "object", "additionalProperties": false});
        assert_eq!(
            mismatch(&none, &json!({"a": 1}), "").as_deref(),
            Some("`a` is not an argument. The tool takes none")
        );
    }
}
