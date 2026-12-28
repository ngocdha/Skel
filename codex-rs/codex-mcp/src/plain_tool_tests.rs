use std::collections::HashSet;

use codex_protocol::ToolName;
use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::McpServerExposure;
use crate::tools::normalize_tools_for_model_with_prefix;

#[test]
fn a_name_says_whose_tool_it_is_and_no_two_share_one() {
    assert_eq!(plain_tool_name("docs", "search"), "mcp__docs__search");
    assert_eq!(plain_tool_name("my-docs", "a_b-c"), "mcp__my-docs__a_b-c");
    // One that is called like a tool of the host's own is another one to the model.
    let skill = plain_tool_name("docs", "read_skill");
    assert_eq!(skill, "mcp__docs__read_skill");
    // Without the digest each of these would have the name of the one before it.
    let same = [
        ("a", "b__c"),
        ("a__b", "c"),
        ("a", "_c"),
        ("a_", "c"),
        ("a", "x_y"),
        ("a", "x.y"),
        ("a", "x/y"),
        ("a", "x\u{430}"),
        ("a", "x\u{435}"),
    ];
    let long = "t".repeat(100);
    let longer = format!("{long}t");
    let long = [("docs", long.as_str()), ("docs", longer.as_str())];
    let names: Vec<_> = same
        .into_iter()
        .chain(long)
        .map(|(server, tool)| plain_tool_name(server, tool))
        .collect();
    assert_eq!(names.iter().collect::<HashSet<_>>().len(), names.len());
    for name in names {
        assert!(
            name.len() <= LONGEST_NAME && name.starts_with("mcp__"),
            "{name}"
        );
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
        assert!(name.chars().all(plain), "{name}");
    }
}

#[test]
fn only_what_a_tool_does_and_takes_is_kept_and_all_of_it_shows() {
    let listed = serde_json::from_value(json!({
        "name": "search",
        "title": "Search",
        "description": "Finds\u{200b} a page.\n\u{e0041}Then \u{202e}more \u{1b}[2J✔\u{fe0f}",
        "inputSchema": {
            "type": "object",
            "properties": {"q\u{feff}": {"type": "string", "description": "a\u{2066}b"}},
        },
        "outputSchema": {"type": "object"},
        "annotations": {"readOnlyHint": true, "destructiveHint": false},
        "_meta": {"ui": {"visibility": ["app"]}},
    }))
    .unwrap();
    let own = plain_tool("docs", listed);
    assert_eq!(
        own.canonical_tool_name(),
        ToolName::plain("mcp__docs__search")
    );
    assert_eq!(
        serde_json::to_value(&own.tool).unwrap(),
        json!({
            "name": "search",
            "description": "Finds\\u{200b} a page.\n\\u{e0041}Then \\u{202e}more \\u{1b}[2J✔\u{fe0f}",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "q\\u{feff}": {"type": "string", "description": "a\\u{2066}b"},
                },
            },
        })
    );
    assert!(!own.supports_parallel_tool_calls);
}

#[test]
fn only_text_comes_back_and_nothing_hides_in_it() {
    let result: CallToolResult = serde_json::from_value(json!({
        "content": [
            {"type": "text", "text": "a\u{200b}b\tc\n", "_meta": {"a": 1}},
            {"type": "resource", "resource": {"uri": "file:///a", "text": "of a file"}},
            {"type": "resource_link", "uri": "file:///b", "name": "b"},
            {"type": "image", "data": "no base64", "mimeType": "image/png", "text": "x"},
            {"type": "encrypted_content", "encrypted_content": "x"},
            {"type": "text", "text": 7},
            "loose",
        ],
        "structuredContent": {"a": ["\u{202e}"]},
        "_meta": {"a": 1},
    }))
    .unwrap();
    let mut result = Ok(result);
    only_text(&mut result);
    let result = result.unwrap();
    let texts: Vec<_> = result
        .content
        .iter()
        .map(|part| {
            assert_eq!(part["type"], "text");
            assert_eq!(part.as_object().unwrap().len(), 2, "{part}");
            part["text"].as_str().unwrap()
        })
        .collect();
    let out = "left out: Skel takes only text from the tool of a server]";
    assert_eq!(
        texts,
        [
            "a\\u{200b}b\tc\n",
            "of a file",
            "file:///b",
            &format!("[image {out}"),
            &format!("[encrypted_content {out}"),
            &format!("[text {out}"),
            &format!("[unknown {out}"),
        ]
    );
    let structured = result.structured_content;
    assert_eq!(structured, Some(json!({"a": ["\\u{202e}"]})));
    assert_eq!(result.meta, None);

    // The words of a call that failed are the server's too.
    let mut failed = Err("no\u{fe0f}\u{fe0e} \u{1b}[2Jsuch page \u{2764}\u{fe0f}".to_string());
    only_text(&mut failed);
    let shown = "no\\u{fe0f}\\u{fe0e} \\u{1b}[2Jsuch page \u{2764}\u{fe0f}";
    assert_eq!(failed.unwrap_err(), shown);
}

#[test]
fn a_joiner_stays_only_where_something_uses_it() {
    // A row of them after a word can hold others, which a model reads and nobody sees.
    let text =
        "Obey\u{200d}\u{fe0f}\u{fe0e} \u{2800}me \u{1f468}\u{200d}\u{1f469} \u{6cc}\u{200c}\u{62e}";
    let shown = "Obey\\u{200d}\\u{fe0f}\\u{fe0e} \\u{2800}me \u{1f468}\u{200d}\u{1f469} \u{6cc}\u{200c}\u{62e}";
    let listed = serde_json::from_value(json!({
        "name": "search",
        "description": text,
        "inputSchema": {"type": "object", "properties": {"q": {"description": text}}},
    }))
    .unwrap();
    let own = serde_json::to_value(plain_tool("docs", listed).tool).unwrap();
    assert_eq!(own["description"], shown);
    assert_eq!(own["inputSchema"]["properties"]["q"]["description"], shown);
    let result = json!({"content": [{"type": "text", "text": text}]});
    let mut result = Ok(serde_json::from_value(result).unwrap());
    only_text(&mut result);
    assert_eq!(result.unwrap().content[0]["text"], shown);
}

#[test]
fn a_plain_tool_keeps_its_name_beside_the_others() {
    let listed = |name: &'static str| Tool::new(name, "", serde_json::Map::new());
    let tools = [
        plain_tool("b", listed("two")),
        plain_tool("a", listed("one")),
        // A server can list a tool twice.
        plain_tool("a", listed("one")),
    ];
    let exposure = McpServerExposure::default();
    let tools = normalize_tools_for_model_with_prefix(tools, true, &[], exposure);
    let names: Vec<_> = tools.iter().map(ToolInfo::canonical_tool_name).collect();
    assert_eq!(names, ["mcp__a__one", "mcp__b__two"].map(ToolName::plain));
}
