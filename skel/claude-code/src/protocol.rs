//! Wire protocol definitions, model metadata, and JSON validation for Claude Code.
//!
//! Pins the supported Claude Code version (`VERSION`), validates full model names and reasoning
//! efforts, computes effective context windows (reserving 24k tokens and capping 200k/unknown
//! models to 176k), and provides duplicate-key-rejecting JSON parsing (`unique_json`).

use crate::team::Policy;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use serde::de::Error;
use serde::de::MapAccess;
use serde::de::SeqAccess;
use serde::de::Visitor;
use serde_json::Value;
use serde_json::json;

pub const VERSION: &str = "2.1.355";
pub const MODEL: &str = "claude-haiku-5-5";

/// Whether a session may ask for `model`: any of Claude's, by its full name. An alias such as
/// `opus` would not match the name that the answers come with.
pub fn is_model(model: &str) -> bool {
    model.strip_prefix("claude-").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
    })
}

/// The efforts a session may ask for, the least first. Claude Code takes two
/// more, which only some models do.
pub const EFFORTS: [&str; 3] = ["low", "medium", "high"];
pub const EFFORT: &str = "medium";

/// The most characters of a tool result that Claude Code hands to the model
/// as they are. It moves a longer one to a file of its own, which Skel's tools
/// do not serve. Claude Code takes no larger figure than this.
pub const MAX_RESULT_CHARS: usize = 500_000;

/// The tokens of a conversation that Claude Code 2.1.355 takes before it refuses
/// the next prompt as too long: the model's window less the 24,000 it keeps back
/// for the answer. Measured with the real CLI against a model server on the same
/// machine, for Haiku 5.5 and Sonnet 5.6: it took a prompt after 976,000 and
/// refused one after 977,000. With `CLAUDE_CODE_DISABLE_1M_CONTEXT`, which Skel
/// set until 26 December 2026, the same held at 176,000. Opus, Sonnet and Fable
/// from 4.8 on also went on after 800,000. Sonnet 4.6 did not, though it is
/// published with 1,000,000: for the models before that, and for one that Skel
/// does not know, the window is the smaller one.
pub fn window(model: &str, published: Option<i64>) -> i64 {
    let small = published.is_none() || model.starts_with("claude-sonnet-4");
    let most = if small { 200_000 } else { i64::MAX };
    published.unwrap_or(most).min(most) - 24_000
}

// serde_json::Value normally keeps the last copy of a repeated key. Reject
// ambiguous identity, billing, capability and decision fields at every depth.
struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Json;
        impl<'de> Visitor<'de> for Json {
            type Value = Value;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON without duplicate keys")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
                let mut map = serde_json::Map::new();
                while let Some(key) = entries.next_key::<String>()? {
                    if map.contains_key(&key) {
                        return Err(A::Error::custom("duplicate key"));
                    }
                    map.insert(key, entries.next_value::<Unique>()?.0);
                }
                Ok(Value::Object(map))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
                let mut values = Vec::new();
                while let Some(entry) = entries.next_element::<Unique>()? {
                    values.push(entry.0);
                }
                Ok(Value::Array(values))
            }
            fn visit_str<E>(self, v: &str) -> Result<Value, E> {
                Ok(v.into())
            }
            fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
                Ok(v.into())
            }
            fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
                Ok(v.into())
            }
            fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
                Ok(v.into())
            }
            fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
                Ok(v.into())
            }
            fn visit_unit<E>(self) -> Result<Value, E> {
                Ok(Value::Null)
            }
        }
        deserializer.deserialize_any(Json).map(Unique)
    }
}

pub fn unique_json(bytes: &[u8]) -> serde_json::Result<Value> {
    serde_json::from_slice::<Unique>(bytes).map(|v| v.0)
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Decision {
    Read {
        id: String,
        path: String,
    },
    Replace {
        id: String,
        path: String,
        old: String,
        new: String,
    },
    Final {
        answer: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    sentinel: String,
    decision: Value,
}

pub fn system_prompt(sentinel: &str) -> String {
    format!(
        r#"You supply one decision. Only the host acts. Return one JSON object without markdown:
{{"sentinel":"{sentinel}","decision":D}}
D must be exactly one of
{{"action":"read","id":"unique","path":"calc.py"}}
{{"action":"replace","id":"unique","path":"calc.py","old":"exact expression","new":"correct expression"}}
{{"action":"final","answer":"text"}}
Use a fresh id for each call. History is a JSON array. Read first. Once you have the file, propose a replacement. Both old and new must contain only the arithmetic expression, without indentation, return keyword or newline. Keep spaces around the operator. Use final only after the host reports independent tests passed. Apply the latest answer constraint inside final."#
    )
}

// Server-side tools can leave counters even without a local tool event.
pub(crate) fn check_tool_usage(usage: &Value) -> Result<()> {
    if let Some(counts) = usage.get("server_tool_use") {
        ensure!(
            counts
                .as_object()
                .is_some_and(|fields| fields.values().all(|n| n.as_u64() == Some(0))),
            "unexpected server tool usage"
        );
    }
    Ok(())
}

/// Whether the plan's own allowance paid. Claude Code can report credits in use
/// while `isUsingOverage` is still false, so any sign of them counts.
pub(crate) fn included(info: &Value) -> bool {
    let off = |key: &str| info[key].is_null() || info[key] == false;
    let refused = info["overageStatus"] == "rejected";
    let quiet = info["status"] == "allowed"
        || (info["status"] == "allowed_warning" && (info["overageEnabled"] == false || refused));
    quiet
        && info["isUsingOverage"] == false
        && off("overageEnabled")
        && off("overageInUse")
        && (info["overageStatus"].is_null() || refused)
        && info["errorCode"].is_null()
}

// Haiku can send separate adaptive thinking events before the single answer.
// Never retain or pass thinking through to the host.
// Check every record (including the tail) before returning an actionable value.
pub fn parse(bytes: &[u8], sentinel: &str, policy: Policy) -> Result<(Decision, Value)> {
    let (decision, usage) = parse_envelope(bytes, sentinel, policy)?;
    Ok((
        serde_json::from_value(decision).map_err(|_| anyhow::anyhow!("invalid probe decision"))?,
        usage,
    ))
}

pub fn parse_envelope(bytes: &[u8], sentinel: &str, policy: Policy) -> Result<(Value, Value)> {
    let mut initialized = false;
    let mut included = false;
    let mut text = None;
    let mut result = None;
    for line in std::str::from_utf8(bytes)?.lines() {
        ensure!(result.is_none(), "trailing event");
        let event: Value =
            unique_json(line.as_bytes()).map_err(|_| anyhow::anyhow!("bad event"))?;
        let e = &event;
        ensure!(
            e["parent_tool_use_id"].is_null() && e["error"].is_null(),
            "independent activity or error"
        );
        match e["type"].as_str() {
            Some("system") if !initialized && e["subtype"] == "init" => {
                ensure!(
                    e["model"] == MODEL && e["claude_code_version"] == VERSION,
                    "identity mismatch"
                );
                ensure!(e["apiKeySource"] == "none", "unexpected key source");
                ensure!(
                    policy.matches_init(&e["plugins"]),
                    "plugin preflight mismatch"
                );
                for field in ["tools", "mcp_servers", "skills"] {
                    ensure!(e[field] == json!([]), "unexpected capabilities");
                }
                for field in ["hooks", "lsp_servers"] {
                    ensure!(
                        e.get(field).is_none_or(|items| items == &json!([])),
                        "unexpected capabilities"
                    );
                }
                initialized = true;
            }
            Some("system")
                if initialized && text.is_none() && e["subtype"] == "thinking_tokens" =>
            {
                ensure!(
                    e["estimated_tokens"].is_u64() && e["estimated_tokens_delta"].is_u64(),
                    "invalid thinking counter"
                );
            }
            Some("rate_limit_event") if initialized => {
                ensure!(
                    self::included(&e["rate_limit_info"]),
                    "quota, overage or unknown billing"
                );
                included = true;
            }
            Some("assistant") if initialized && text.is_none() => {
                let message = &e["message"];
                check_tool_usage(&message["usage"])?;
                ensure!(
                    message["model"] == MODEL
                        && (message["stop_reason"].is_null()
                            || message["stop_reason"] == "end_turn")
                        && message["error"].is_null(),
                    "assistant error"
                );
                let blocks = message["content"]
                    .as_array()
                    .ok_or_else(|| anyhow::anyhow!("missing content"))?;
                if blocks.len() == 1
                    && matches!(
                        blocks[0]["type"].as_str(),
                        Some("thinking" | "redacted_thinking")
                    )
                {
                    ensure!(message["stop_reason"].is_null(), "unexpected thinking stop");
                    continue;
                }
                ensure!(
                    blocks.len() == 1 && blocks[0]["type"] == "text",
                    "unexpected content"
                );
                text = Some(
                    blocks[0]["text"]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("missing text"))?
                        .to_owned(),
                );
            }
            Some("result") if text.is_some() => {
                ensure!(included, "missing included usage event");
                ensure!(
                    e["subtype"] == "success"
                        && e["is_error"] == false
                        && e["num_turns"] == 1
                        && e["stop_reason"] == "end_turn"
                        && e["permission_denials"] == json!([])
                        && e["result"].as_str() == text.as_deref(),
                    "unsuccessful or inconsistent result"
                );
                let usage = &e["usage"];
                check_tool_usage(usage)?;
                result = Some(json!({
                    "input_tokens":usage["input_tokens"].as_u64(),
                    "output_tokens":usage["output_tokens"].as_u64(),
                    "cache_read_input_tokens":usage["cache_read_input_tokens"].as_u64(),
                    "cache_creation_input_tokens":usage["cache_creation_input_tokens"].as_u64(),
                }));
            }
            _ => bail!("unexpected event"),
        }
    }
    let usage = result.ok_or_else(|| anyhow::anyhow!("missing result"))?;
    let text = text.ok_or_else(|| anyhow::anyhow!("missing assistant"))?;
    let reply: Reply = unique_json(text.as_bytes())
        .and_then(serde_json::from_value)
        .map_err(|_| anyhow::anyhow!("invalid decision"))?;
    ensure!(reply.sentinel == sentinel, "sentinel mismatch");
    Ok((reply.decision, usage))
}

// Never persist messages, workspace paths, session IDs, or raw CLI diagnostics.
pub fn evidence(bytes: &[u8]) -> Value {
    let mut events = Vec::new();
    for line in bytes
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .take(12)
    {
        let e: Value = unique_json(line).unwrap_or_default();
        events.push(match e["type"].as_str() {
            Some("system") if e["subtype"] == "init" => json!({
                "init":true,"version_match":e["claude_code_version"]==VERSION,"model_match":e["model"]==MODEL,
                "no_api_key":e["apiKeySource"]=="none","tools":e["tools"].as_array().map(Vec::len),
                "mcp":e["mcp_servers"].as_array().map(Vec::len),"plugins":e["plugins"].as_array().map(Vec::len),
                "skills":e["skills"].as_array().map(Vec::len), "policy_only":Policy::ManagedSecurity.matches_init(&e["plugins"])
            }),
            Some("rate_limit_event") => json!({"allowed":e["rate_limit_info"]["status"]=="allowed",
                "warning":e["rate_limit_info"]["status"]=="allowed_warning",
                "rejected":e["rate_limit_info"]["status"]=="rejected",
                "overage_enabled":e["rate_limit_info"]["overageEnabled"].as_bool(),
                "overage":e["rate_limit_info"]["isUsingOverage"].as_bool()}),
            Some("assistant") => json!({"assistant":true, "model_match":e["message"]["model"]==MODEL,
                "thinking":matches!(e["message"]["content"][0]["type"].as_str(),Some("thinking" | "redacted_thinking")),
                "blocks":e["message"]["content"].as_array().map(Vec::len),"text":e["message"]["content"][0]["type"]=="text"}),
            Some("result") => json!({"success":e["subtype"]=="success","turns":e["num_turns"].as_u64(),
                "end_turn":e["stop_reason"]=="end_turn","denials":e["permission_denials"].as_array().map(Vec::len)}),
            Some("system") if e["subtype"]=="thinking_tokens" => json!("thinking_counter"),
            Some("system") => json!("other_system"),
            _ => json!("other"),
        });
    }
    json!(events)
}
