//! A tool as a host offers it that calls the tools of servers and does nothing else with them: a
//! plain function under a name that says whose it is. What a server declares is its own word. It
//! goes to the model written so that all of it shows, and nothing here follows from it.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use codex_protocol::mcp::CallToolResult;
use rmcp::model::Tool;
use serde_json::Value;
use serde_json::json;

use crate::McpServerKey;
use crate::tools::ToolInfo;
use crate::tools::sha1_hex;
use crate::unseen;

const PREFIX: &str = "mcp__";
const BETWEEN: &str = "__";
/// Chat takes names of 64 characters, and Claude Code puts `mcp__skel__` before them.
const LONGEST_NAME: usize = 53;
const DIGEST_CHARS: usize = 12;

/// The name that the model calls a tool by: the server's and the tool's, as in
/// `mcp__docs__search`. It depends on these two alone, so a host can tell it before the server
/// runs. One that would not fit, or that could be read as another server's, ends in a digest of
/// both.
pub fn plain_tool_name(server: &str, tool: &str) -> String {
    let fits = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    let whole = format!("{PREFIX}{server}{BETWEEN}{tool}");
    // Else the first `__` after the prefix is not where the server's name ends.
    let clear = !server.contains(BETWEEN) && !server.ends_with('_');
    if clear && whole.len() <= LONGEST_NAME && whole.chars().all(fits) {
        return whole;
    }
    let digest = sha1_hex(&format!("{server}\0{tool}"));
    let name = whole.chars().map(|c| if fits(c) { c } else { '_' });
    let name: String = name.take(LONGEST_NAME - DIGEST_CHARS - 1).collect();
    format!("{name}_{}", &digest[..DIGEST_CHARS])
}

/// The tool that `server` lists, with its name, what it says it does and its arguments. All else
/// is dropped, first of all the hint that it only reads: nobody checked it.
pub(crate) fn plain_tool(server: &str, listed: Tool) -> ToolInfo {
    let mut arguments = Value::Object(listed.input_schema.as_ref().clone());
    write_out(&mut arguments);
    let Value::Object(arguments) = arguments else {
        unreachable!("an object stays one");
    };
    let description = listed
        .description
        .map(|text| Cow::Owned(written_out(&text)));
    let callable_name = plain_tool_name(server, &listed.name);
    ToolInfo {
        server_key: McpServerKey::unscoped(server),
        supports_parallel_tool_calls: false,
        server_origin: None,
        callable_name,
        // It is in none, as Chat has no namespaces.
        callable_namespace: String::new(),
        namespace_description: None,
        tool: Tool::new_with_raw(listed.name, description, Arc::new(arguments)),
        openai_file_input_optional_fields: HashMap::new(),
        connector_id: None,
        connector_name: None,
        plugin_display_names: Vec::new(),
    }
}

/// Leaves the text of what such a tool returns, or of why it failed, written out in the same way, and
/// a word in the place of anything else. Not every provider takes an image from a tool, and one that
/// does not would refuse each request from then on. All of it is one part: each would have words of its
/// own around it in every later request, however short it is.
pub fn only_text(result: &mut Result<CallToolResult, String>) {
    let result = match result {
        Ok(result) => result,
        // The server's own words are in it.
        Err(why) => return *why = written_out(why),
    };
    let texts = result.content.iter().map(|part| {
        let kind = part["type"].as_str().unwrap_or("unknown");
        let text = match (kind, &part["text"], &part["resource"]["text"], &part["uri"]) {
            ("text", Value::String(text), ..)
            | ("resource", _, Value::String(text), _)
            | ("resource_link", .., Value::String(text)) => text.clone(),
            _ => format!("[{kind} left out: Skel takes only text from the tool of a server]"),
        };
        written_out(&text)
    });
    let texts: Vec<_> = texts.collect();
    if !texts.is_empty() {
        result.content = vec![json!({ "type": "text", "text": texts.join("\n") })];
    }
    result.structured_content.iter_mut().for_each(write_out);
    result.meta = None;
}

fn write_out(value: &mut Value) {
    match value {
        Value::String(text) => *text = written_out(text),
        Value::Array(values) => values.iter_mut().for_each(write_out),
        Value::Object(fields) => {
            for (name, mut value) in std::mem::take(fields) {
                write_out(&mut value);
                fields.insert(written_out(&name), value);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// `text` with the characters by their numbers that a person would not see and a model still reads.
pub(crate) fn written_out(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in unseen::written_out(text).chars() {
        match is_hidden(c) {
            true => out.push_str(&format!("\\u{{{:x}}}", u32::from(c))),
            false => out.push(c),
        }
    }
    out
}

/// Whether nothing shows of `c`, whatever is beside it, or it could steer a terminal. Skel holds its
/// interfaces to the same list, and tests that.
pub fn is_hidden(c: char) -> bool {
    c.is_control() && !matches!(c, '\n' | '\t')
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{fe00}'..='\u{fe0d}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{3164}' | '\u{ffa0}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}'
            | '\u{e0100}'..='\u{e01ef}')
}

#[cfg(test)]
#[path = "plain_tool_tests.rs"]
mod tests;
