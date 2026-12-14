use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const VERSION: &str = "2.1.346";
pub const MODEL: &str = "claude-sonnet-4-6";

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
    decision: Decision,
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

// Accept a single plain-text assistant message and its matching terminal result.
// Check every record (including the tail) before returning an actionable value.
pub fn parse(bytes: &[u8], sentinel: &str, managed: bool) -> Result<(Decision, Value)> {
    let mut initialized = false;
    let mut included = false;
    let mut text = None;
    let mut result = None;
    for line in std::str::from_utf8(bytes)?.lines() {
        ensure!(result.is_none(), "trailing event");
        let event: Value = serde_json::from_str(line).map_err(|_| anyhow::anyhow!("bad event"))?;
        let e = &event;
        match e["type"].as_str() {
            Some("system") if !initialized && e["subtype"] == "init" => {
                ensure!(
                    e["model"] == MODEL && e["claude_code_version"] == VERSION,
                    "identity mismatch"
                );
                ensure!(e["apiKeySource"] == "none", "unexpected key source");
                let plugins = e["plugins"]
                    .as_array()
                    .ok_or_else(|| anyhow::anyhow!("missing plugin record"))?;
                ensure!(
                    (!managed && plugins.is_empty())
                        || (managed
                            && plugins.len() == 1
                            && matches!(
                                plugins[0]["name"].as_str(),
                                Some("cc-plugin-sec-default" | "cc-plugin-sec-default@builtin")
                            )),
                    "unexpected plugin"
                );
                for field in ["tools", "mcp_servers", "skills"] {
                    ensure!(e[field] == json!([]), "unexpected capabilities");
                }
                initialized = true;
            }
            Some("rate_limit_event") if initialized => {
                let info = &e["rate_limit_info"];
                ensure!(
                    info["status"] == "allowed" && info["isUsingOverage"] == false,
                    "quota, overage or unknown billing"
                );
                included = true;
            }
            Some("assistant") if initialized && text.is_none() => {
                let message = &e["message"];
                ensure!(
                    message["model"] == MODEL && e["error"].is_null(),
                    "assistant error"
                );
                let blocks = message["content"]
                    .as_array()
                    .ok_or_else(|| anyhow::anyhow!("missing content"))?;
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
    let reply: Reply =
        serde_json::from_str(&text.unwrap()).map_err(|_| anyhow::anyhow!("invalid decision"))?;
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
        let e: Value = serde_json::from_slice(line).unwrap_or_default();
        events.push(match e["type"].as_str() {
            Some("system") if e["subtype"] == "init" => json!({
                "init":true,"version_match":e["claude_code_version"]==VERSION,"model_match":e["model"]==MODEL,
                "no_api_key":e["apiKeySource"]=="none","tools":e["tools"].as_array().map(Vec::len),
                "mcp":e["mcp_servers"].as_array().map(Vec::len),"plugins":e["plugins"].as_array().map(Vec::len),
                "skills":e["skills"].as_array().map(Vec::len), "policy_only":e["plugins"][0]["name"]=="cc-plugin-sec-default"
            }),
            Some("rate_limit_event") => json!({"allowed":e["rate_limit_info"]["status"]=="allowed",
                "overage":e["rate_limit_info"]["isUsingOverage"].as_bool()}),
            Some("assistant") => json!({"assistant":true, "model_match":e["message"]["model"]==MODEL,
                "blocks":e["message"]["content"].as_array().map(Vec::len),"text":e["message"]["content"][0]["type"]=="text"}),
            Some("result") => json!({"success":e["subtype"]=="success","turns":e["num_turns"].as_u64(),
                "end_turn":e["stop_reason"]=="end_turn","denials":e["permission_denials"].as_array().map(Vec::len)}),
            Some("system") => json!("other_system"),
            _ => json!("other"),
        });
    }
    json!(events)
}
