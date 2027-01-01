use super::*;
use pretty_assertions::assert_eq;

fn payload(arguments: serde_json::Value) -> ToolPayload {
    ToolPayload::Function {
        arguments: arguments.to_string(),
    }
}

fn wait_command() -> WriteStdinHandler {
    WriteStdinHandler {
        direct_tools: true,
        skel_tools: true,
    }
}

fn mapped(arguments: serde_json::Value) -> (String, Option<u64>) {
    let args = wait_command()
        .parse_args(&payload(arguments))
        .expect("valid wait_command arguments");
    assert_eq!(args.max_output_tokens, None);
    (args.chars, args.yield_time_ms)
}

fn error(handler: &WriteStdinHandler, arguments: serde_json::Value) -> String {
    match handler.check_arguments(&payload(arguments)) {
        Err(FunctionCallError::RespondToModel(message)) => message,
        other => panic!("expected an argument error, got {other:?}"),
    }
}

#[test]
fn the_tool_setting_renames_the_handler() {
    assert_eq!(
        WriteStdinHandler::default().tool_name(),
        ToolName::plain("write_stdin")
    );
    assert_eq!(wait_command().tool_name(), ToolName::plain("wait_command"));
    let ToolSpec::Function(spec) = wait_command().spec() else {
        panic!("expected a function tool");
    };
    assert_eq!(spec.name, "wait_command");
}

#[test]
fn wait_command_fields_map_to_the_write_stdin_request() {
    assert_eq!(
        mapped(serde_json::json!({"session_id": 7})),
        (String::new(), None)
    );
    assert_eq!(
        mapped(serde_json::json!({"session_id": 7, "wait": 12_000})),
        (String::new(), Some(12_000))
    );
    assert_eq!(
        mapped(serde_json::json!({"session_id": 7, "input": "y\n", "wait": 900})),
        ("y\n".to_string(), Some(900))
    );
    assert_eq!(
        mapped(serde_json::json!({"session_id": 7, "stop": true})),
        ("\u{3}".to_string(), None)
    );
    assert_eq!(
        mapped(serde_json::json!({"session_id": 7, "stop": false, "input": "q"})),
        ("q".to_string(), None)
    );
    assert_eq!(
        error(
            &wait_command(),
            serde_json::json!({"session_id": 7, "stop": true, "input": "q"})
        ),
        "wait_command: pass `input` or `stop`, not both"
    );
}

#[test]
fn wait_command_treats_null_optional_fields_as_omitted() {
    assert_eq!(
        mapped(serde_json::json!({"session_id": 7, "wait": null, "input": null, "stop": null})),
        (String::new(), None)
    );
    assert_eq!(
        mapped(serde_json::json!({"session_id": 7, "input": null, "stop": true})),
        ("\u{3}".to_string(), None)
    );
    assert_eq!(
        mapped(serde_json::json!({"session_id": 7, "input": "y\n", "stop": null})),
        ("y\n".to_string(), None)
    );
}

/// A command that runs is waited for as long as `exec_command` does. What it left running when it ended,
/// such as a server, can run for days. The manager makes at least 5000 ms of the time for that.
#[test]
fn a_wait_without_a_time_is_long_only_for_a_command_that_runs() {
    let stock = WriteStdinHandler::default();
    for (handler, chars, runs, expected) in [
        (&wait_command(), "", true, 30_000),
        (&wait_command(), "", false, 250),
        (&wait_command(), "y\n", true, 250),
        (&wait_command(), INTERRUPT, true, 250),
        (&stock, "", true, 250),
    ] {
        assert_eq!(handler.default_yield_time_ms(chars, runs), expected);
    }
}

#[test]
fn wait_command_names_every_parameter_and_takes_no_aliases() {
    let parameters = "parameters: session_id (required), wait, input, stop";
    assert_eq!(
        error(&wait_command(), serde_json::json!({"wait": 10})),
        format!("wait_command: missing parameter `session_id`; {parameters}")
    );
    for alias in ["chars", "yield_time_ms", "max_output_tokens"] {
        assert_eq!(
            error(
                &wait_command(),
                serde_json::json!({"session_id": 7, alias: 1})
            ),
            format!("wait_command: unknown parameter `{alias}`; {parameters}")
        );
    }
    assert_eq!(
        error(&wait_command(), serde_json::json!({"id": 7, "timeout": 5})),
        format!(
            "wait_command: missing parameter `session_id`; unknown parameters `id`, `timeout`; {parameters}"
        )
    );
}

#[test]
fn write_stdin_keeps_its_arguments_without_the_tool_setting() {
    let stock = WriteStdinHandler::default();
    stock
        .check_arguments(&payload(serde_json::json!({
            "session_id": 7,
            "chars": "\u{3}",
            "yield_time_ms": 500,
            "max_output_tokens": 100,
        })))
        .expect("stock write_stdin arguments");
    // Unknown fields stay ignored and a missing field keeps serde's message.
    stock
        .check_arguments(&payload(serde_json::json!({"session_id": 7, "extra": 1})))
        .expect("unknown fields are ignored");
    let message = error(&stock, serde_json::json!({"chars": "x"}));
    assert!(
        message.starts_with("failed to parse function arguments: missing field `session_id`"),
        "{message}"
    );
}
