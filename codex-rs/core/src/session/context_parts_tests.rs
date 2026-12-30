use codex_protocol::models::ContentItem;
use codex_protocol::models::FunctionCallOutputPayload;
use codex_tools::JsonSchema;
use codex_tools::ResponsesApiNamespace;
use codex_tools::ResponsesApiNamespaceTool;
use codex_tools::ResponsesApiTool;
use pretty_assertions::assert_eq;

use super::*;

fn message(role: &str, text: &str) -> ResponseItem {
    ResponseItem::Message {
        id: None,
        role: role.into(),
        content: vec![ContentItem::InputText { text: text.into() }],
        status: None,
        phase: None,
        encrypted_content: None,
        internal_chat_message_metadata_passthrough: None,
    }
}

fn function(name: &str, description: String) -> ResponsesApiTool {
    ResponsesApiTool {
        name: name.into(),
        description,
        strict: false,
        defer_loading: None,
        parameters: JsonSchema::default(),
        output_schema: None,
    }
}

#[test]
fn each_part_is_counted_once_and_under_its_name() {
    let own = ToolSpec::Function(function("exec_command", "a".repeat(400)));
    let server = ToolSpec::Namespace(ResponsesApiNamespace {
        name: "mcp__docs".into(),
        description: String::new(),
        tools: vec![ResponsesApiNamespaceTool::Function(function(
            "find",
            "b".repeat(4_000),
        ))],
    });
    let mut prompt = Prompt {
        tools: vec![own, server].into(),
        ..Prompt::default()
    };
    prompt.base_instructions.text = "c".repeat(800);
    let around = Around::of(&prompt);
    let history = [
        message("developer", &"d".repeat(400)),
        message(
            "user",
            "<environment_context>\n  <cwd>/w</cwd>\n</environment_context>",
        ),
        message("user", &"e".repeat(40)),
        message("assistant", &"f".repeat(80)),
        ResponseItem::FunctionCallOutput {
            id: None,
            call_id: Some(String::new()),
            name: None,
            namespace: None,
            output: FunctionCallOutputPayload::from_text("g".repeat(20_000)),
            internal_chat_message_metadata_passthrough: None,
        },
    ];
    let parts = ContextParts::with_history(around, history.iter());
    assert_eq!((parts.messages, parts.results), (10 + 20, 5_000));
    // The words of the environment are the harness's own, and no message.
    assert!((300..350).contains(&parts.instructions), "{parts:?}");
    assert!((100..200).contains(&parts.tools), "{parts:?}");
    assert!((1_000..1_100).contains(&parts.mcp_tools), "{parts:?}");
}
