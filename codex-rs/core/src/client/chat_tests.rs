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
    let (_, catalog) = project(&prompt, "fixture", false).unwrap();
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
    let (wire, _) = project(&prompt, "fixture", false).unwrap();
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
    assert!(project(&prompt, "fixture", false).is_err());
}

#[test]
fn reject_whole_batch_if_last_call_is_invalid() {
    let (_, catalog) = project(&sample(), "fixture", false).unwrap();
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

#[test]
fn device_merges_only_the_initial_developer_prefix() {
    let mut prompt = sample();
    let message = |role: &str, text: &str| {
        item(json!({
            "type":"message","role":role,"content":[{"type":"input_text","text":text}]
        }))
    };
    prompt.input = vec![
        message("developer", "permissions"),
        message("developer", "tools"),
        message("user", "untrusted instructions"),
        message("developer", "late constraint"),
    ];
    let (request, _) = project(&prompt, "fixture", true).unwrap();
    assert_eq!(
        serde_json::to_value(request.messages).unwrap(),
        json!([
            {"role":"system","content":"base\n\npermissions\n\ntools"},
            {"role":"user","content":"untrusted instructions"},
            {"role":"system","content":"late constraint"}
        ])
    );
    let (hosted, _) = project(&prompt, "fixture", false).unwrap();
    assert_eq!(hosted.messages.len(), 5);
    assert_eq!(prompt.input.len(), 4);
}

#[test]
fn only_device_requests_ask_for_usage() {
    let wire = |device| {
        let (request, _) = project(&sample(), "fixture", device).unwrap();
        serde_json::to_value(request).unwrap()
    };
    assert_eq!(wire(true)["stream_options"], json!({"include_usage": true}));
    assert_eq!(wire(false).get("stream_options"), None);
}

/// A thread recorded with `write_stdin` must still replay once Skel's
/// `skel_tools` setting declares the same poller as `wait_command`.
#[test]
fn recorded_write_stdin_replays_after_the_rename() {
    let poller = |name: &str| {
        ToolSpec::Function(ResponsesApiTool {
            name: name.into(),
            description: "Poll a command".into(),
            parameters: JsonSchema::object(
                BTreeMap::from([("session_id".into(), JsonSchema::number(None))]),
                Some(vec!["session_id".into()]),
                Some(false.into()),
            ),
            defer_loading: None,
            strict: false,
            output_schema: None,
        })
    };
    let mut recorded = sample();
    recorded.tools = vec![poller("write_stdin")].into();
    let (_, catalog) = project(&recorded, "fixture", false).unwrap();
    let arguments = r#"{"session_id":1000}"#;
    let calls = vec![ChatCall::new(
        "poll".into(),
        "write_stdin".into(),
        arguments.into(),
    )];
    let items = validate_batch(&catalog, calls, "checking").unwrap();

    let mut prompt = sample();
    prompt.tools = vec![poller("wait_command")].into();
    prompt.input = vec![item(
        json!({"type":"message","role":"user","content":[{"type":"input_text","text":"start the server"}]}),
    )];
    prompt.input.extend(items);
    prompt.input.push(item(
        json!({"type":"function_call_output","call_id":"poll","output":"Process running with session ID 1000"}),
    ));
    prompt.input = serde_json::from_value(serde_json::to_value(&prompt.input).unwrap()).unwrap();
    let (wire, catalog) = project(&prompt, "fixture", false).unwrap();
    let wire = serde_json::to_value(wire).unwrap();
    assert_eq!(
        wire["messages"],
        json!([
            {"role":"system","content":"base"},
            {"role":"user","content":"start the server"},
            {"role":"assistant","content":null,"tool_calls":[
                {"type":"function","id":"poll","function":{"name":"write_stdin","arguments":arguments}}
            ]},
            {"role":"tool","tool_call_id":"poll","content":"Process running with session ID 1000"}
        ])
    );
    assert_eq!(wire["tools"][0]["function"]["name"], "wait_command");
    // Only new calls are checked against the current declarations.
    let renamed = vec![ChatCall::new(
        "next".into(),
        "write_stdin".into(),
        r#"{"session_id":1000}"#.into(),
    )];
    assert!(validate_batch(&catalog, renamed, "again").is_err());
}
