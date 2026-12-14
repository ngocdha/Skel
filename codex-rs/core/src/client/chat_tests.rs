use super::*;
use crate::tools::handlers::apply_patch_spec::create_apply_patch_freeform_tool;
use codex_tools::ResponsesApiTool;
use pretty_assertions::assert_eq;

fn sample() -> Prompt {
    let mut prompt = Prompt::default();
    prompt.base_instructions.text = "base".into();
    prompt.tools = vec![
        ToolSpec::Function(ResponsesApiTool {
            name: "read".into(),
            description: "Read a file".into(),
            parameters: JsonSchema::object(
                BTreeMap::from([("path".into(), JsonSchema::string(None))]),
                Some(vec!["path".into()]),
                Some(false.into()),
            ),
            defer_loading: None,
            strict: false,
            output_schema: None,
        }),
        create_apply_patch_freeform_tool(false),
    ]
    .into();
    prompt
}

fn item(value: Value) -> ResponseItem {
    serde_json::from_value(value).unwrap()
}

#[test]
fn golden_request_and_grouped_history_survive_serialization() {
    let mut prompt = sample();
    let (_, catalog) = project(&prompt, "fixture").unwrap();
    let patch = "*** Begin Patch\r\n*** Add File: a.txt\r\n+\"Café\"\r\n*** End Patch\r\n";
    let calls = vec![
        ChatCall::new("a".into(), "read".into(), r#"{"path":"a.txt"}"#.into()),
        ChatCall::new(
            "b".into(),
            "apply_patch".into(),
            json!({"patch":patch}).to_string(),
        ),
    ];
    let items = validate_batch(&catalog, calls, "answer").unwrap();
    assert!(matches!(&items[1], ResponseItem::CustomToolCall { input, .. } if input == patch));
    prompt.input = vec![
        item(
            json!({"type":"message","role":"developer","content":[{"type":"input_text","text":"rules"}]}),
        ),
        item(
            json!({"type":"message","role":"user","content":[{"type":"input_text","text":"request"}]}),
        ),
        item(
            json!({"type":"message","id":"msg_chat_answer","role":"assistant","content":[{"type":"output_text","text":"checking"}]}),
        ),
    ];
    prompt.input.extend(items);
    prompt.input.push(item(
        json!({"type":"custom_tool_call_output","call_id":"b","output":"denied"}),
    ));
    prompt.input.push(item(
        json!({"type":"function_call_output","call_id":"a","output":"ü\nok"}),
    ));
    prompt.input = serde_json::from_value(serde_json::to_value(&prompt.input).unwrap()).unwrap();
    let (wire, _) = project(&prompt, "fixture").unwrap();
    let wire = serde_json::to_value(wire).unwrap();
    assert_eq!(
        wire,
        json!({
            "model":"fixture", "stream":true, "n":1,
            "messages":[
                {"role":"system","content":"base"},
                {"role":"system","content":"rules"},
                {"role":"user","content":"request"},
                {"role":"assistant","content":"checking","tool_calls":[
                    {"type":"function","id":"a","function":{"name":"read","arguments":"{\"path\":\"a.txt\"}"}},
                    {"type":"function","id":"b","function":{"name":"apply_patch","arguments":json!({"patch":patch}).to_string()}}
                ]},
                {"role":"tool","tool_call_id":"a","content":"ü\nok"},
                {"role":"tool","tool_call_id":"b","content":"denied"}
            ],
            "tools":[
                {"type":"function","function":{"name":"read","description":"Read a file",
                    "parameters":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}}},
                {"type":"function","function":{"name":"apply_patch","description":wire["tools"][1]["function"]["description"],
                    "parameters":{"type":"object","properties":{"patch":{"type":"string"}},"required":["patch"],"additionalProperties":false}}}
            ]
        })
    );
    prompt.input.pop();
    assert!(project(&prompt, "fixture").is_err());
}

#[test]
fn reject_whole_batch_if_last_call_is_invalid() {
    let (_, catalog) = project(&sample(), "fixture").unwrap();
    for (name, args) in [
        ("missing", "{}"),
        ("read", "[]"),
        ("read", "{}"),
        ("read", "{\"path\":true}"),
        ("read", "{\"path\":\"x\",\"extra\":true}"),
        ("apply_patch", "{\"patch\":\"not a patch\"}"),
        ("apply_patch", "{\"patch\":\"x\",\"extra\":true}"),
    ] {
        let calls = vec![
            ChatCall::new("a".into(), "read".into(), r#"{"path":"a"}"#.into()),
            ChatCall::new("b".into(), name.into(), args.into()),
        ];
        assert!(validate_batch(&catalog, calls, "answer").is_err());
    }
}
