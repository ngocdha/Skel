use super::*;
use crate::unified_exec::output::CapturedStream;
use codex_protocol::models::DEFAULT_IMAGE_DETAIL;
use codex_protocol::models::ImageReference;
use codex_protocol::models::SearchToolCallParams;
use codex_utils_head_tail_buffer::format_output_omission_marker;
use core_test_support::assert_regex_match;
use pretty_assertions::assert_eq;
use serde_json::json;

#[test]
fn custom_tool_calls_should_roundtrip_as_custom_outputs() {
    let payload = ToolPayload::Custom {
        input: "patch".to_string(),
    };
    let response = FunctionToolOutput::from_text("patched".to_string(), Some(true))
        .to_response_item("call-42", &payload);

    match response {
        ResponseInputItem::CustomToolCallOutput {
            call_id, output, ..
        } => {
            assert_eq!(call_id, "call-42");
            assert_eq!(output.content_items(), None);
            assert_eq!(output.body.to_text().as_deref(), Some("patched"));
            assert_eq!(output.success, Some(true));
        }
        other => panic!("expected CustomToolCallOutput, got {other:?}"),
    }
}

#[test]
fn function_payloads_remain_function_outputs() {
    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let response = FunctionToolOutput::from_text("ok".to_string(), Some(true))
        .to_response_item("fn-1", &payload);

    match response {
        ResponseInputItem::FunctionCallOutput { call_id, output } => {
            assert_eq!(call_id, "fn-1");
            assert_eq!(output.content_items(), None);
            assert_eq!(output.body.to_text().as_deref(), Some("ok"));
            assert_eq!(output.success, Some(true));
        }
        other => panic!("expected FunctionCallOutput, got {other:?}"),
    }
}

#[test]
fn mcp_code_mode_result_omits_private_metadata() {
    let output = CallToolResult {
        content: vec![serde_json::json!({
            "type": "text",
            "text": "ignored",
        })],
        structured_content: Some(serde_json::json!({
            "threadId": "thread_123",
            "content": "done",
        })),
        is_error: Some(false),
        meta: Some(serde_json::json!({
            "source": "mcp",
        })),
    };

    let result = output.code_mode_result(&ToolPayload::Function {
        arguments: "{}".to_string(),
    });

    assert_eq!(
        result,
        CodeModeToolResult::McpCallToolResult(serde_json::json!({
            "content": [{
                "type": "text",
                "text": "ignored",
            }],
            "structuredContent": {
                "threadId": "thread_123",
                "content": "done",
            },
            "isError": false,
        }))
    );
    assert_eq!(output.meta, Some(serde_json::json!({ "source": "mcp" })));
}

#[test]
fn mcp_tool_output_response_item_includes_wall_time() {
    let output = McpToolOutput {
        result: CallToolResult {
            content: vec![serde_json::json!({
                "type": "text",
                "text": "done",
            })],
            structured_content: None,
            is_error: Some(false),
            meta: None,
        },
        tool_input: json!({}),
        result_metadata_capture_allowed: false,
        result_capture: Default::default(),
        wall_time: std::time::Duration::from_millis(1250),
        original_image_detail_supported: false,
        truncation_policy: TruncationPolicy::Bytes(1024),
    };

    let response = output.to_response_item(
        "mcp-call-1",
        &ToolPayload::Function {
            arguments: "{}".to_string(),
        },
    );

    assert_eq!(
        response,
        ResponseInputItem::FunctionCallOutput {
            call_id: "mcp-call-1".to_string(),
            output: FunctionCallOutputPayload {
                body: FunctionCallOutputBody::ContentItems(vec![
                    FunctionCallOutputContentItem::InputText {
                        text: "Wall time: 1.2500 seconds\nOutput:".to_string(),
                    },
                    FunctionCallOutputContentItem::InputText {
                        text: "done".to_string(),
                    },
                ]),
                success: Some(true),
            },
        }
    );
}

#[test]
fn mcp_tool_output_response_item_truncates_large_structured_content() {
    let output = McpToolOutput {
        result: CallToolResult {
            content: vec![serde_json::json!({
                "type": "text",
                "text": "ignored when structured content is present",
            })],
            structured_content: Some(serde_json::json!({
                "items": "large structured value ".repeat(1_000),
            })),
            is_error: Some(false),
            meta: None,
        },
        tool_input: json!({}),
        result_metadata_capture_allowed: false,
        result_capture: Default::default(),
        wall_time: std::time::Duration::from_millis(1250),
        original_image_detail_supported: false,
        truncation_policy: TruncationPolicy::Bytes(128),
    };

    assert_eq!(
        output.log_output(),
        format!(
            "Wall time: 1.2500 seconds\nOutput:\n{}",
            json!({"items": "large structured value ".repeat(1_000)})
        )
    );
    let response = output.to_response_item(
        "mcp-call-large",
        &ToolPayload::Function {
            arguments: "{}".to_string(),
        },
    );

    match response {
        ResponseInputItem::FunctionCallOutput { call_id, output } => {
            assert_eq!(call_id, "mcp-call-large");
            assert_eq!(output.success, Some(true));
            let text = output
                .body
                .to_text()
                .expect("MCP output should serialize as text");
            assert!(text.starts_with("Wall time: 1.2500 seconds\nOutput:\n"));
            assert!(text.contains("chars truncated"));
            assert!(!text.contains("ignored when structured content is present"));
        }
        other => panic!("expected FunctionCallOutput, got {other:?}"),
    }
}

#[test]
fn mcp_tool_output_response_item_preserves_content_items() {
    let image_url = "data:image/png;base64,AAA";
    let output = McpToolOutput {
        result: CallToolResult {
            content: vec![serde_json::json!({
                "type": "image",
                "mimeType": "image/png",
                "data": "AAA",
            })],
            structured_content: None,
            is_error: Some(false),
            meta: None,
        },
        tool_input: json!({}),
        result_metadata_capture_allowed: false,
        result_capture: Default::default(),
        wall_time: std::time::Duration::from_millis(500),
        original_image_detail_supported: false,
        truncation_policy: TruncationPolicy::Bytes(1024),
    };

    let response = output.to_response_item(
        "mcp-call-2",
        &ToolPayload::Function {
            arguments: "{}".to_string(),
        },
    );

    match response {
        ResponseInputItem::FunctionCallOutput { output, .. } => {
            assert_eq!(
                output.content_items(),
                Some(
                    vec![
                        FunctionCallOutputContentItem::InputText {
                            text: "Wall time: 0.5000 seconds\nOutput:".to_string(),
                        },
                        FunctionCallOutputContentItem::InputImage {
                            image: ImageReference::Inline {
                                image_url: image_url.to_string()
                            },
                            detail: Some(DEFAULT_IMAGE_DETAIL),
                        },
                    ]
                    .as_slice()
                )
            );
            assert_eq!(
                output.body.to_text().as_deref(),
                Some("Wall time: 0.5000 seconds\nOutput:")
            );
        }
        other => panic!("expected FunctionCallOutput, got {other:?}"),
    }
}

#[test_case::test_case(TruncationPolicy::Bytes(64); "byte budget")]
#[test_case::test_case(TruncationPolicy::Tokens(1); "token budget")]
fn mcp_tool_output_code_mode_result_preserves_content_without_private_metadata(
    truncation_policy: TruncationPolicy,
) {
    let large_content = "large structured value ".repeat(1_000);
    let output = McpToolOutput {
        result: CallToolResult {
            content: vec![serde_json::json!({
                "type": "text",
                "text": "ignored",
            })],
            structured_content: Some(serde_json::json!({
                "content": large_content,
            })),
            is_error: Some(false),
            meta: Some(serde_json::json!({
                "hive_dispatch_id": "private-dispatch-id",
            })),
        },
        tool_input: json!({}),
        result_metadata_capture_allowed: false,
        result_capture: Default::default(),
        wall_time: std::time::Duration::from_millis(1250),
        original_image_detail_supported: false,
        truncation_policy,
    };

    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let result = output.code_mode_result(&payload);

    assert_eq!(
        result,
        CodeModeToolResult::McpCallToolResult(serde_json::json!({
            "content": [{
                "type": "text",
                "text": "ignored",
            }],
            "structuredContent": {
                "content": "large structured value ".repeat(1_000),
            },
            "isError": false,
        }))
    );
    assert_eq!(
        output.result.meta,
        Some(serde_json::json!({ "hive_dispatch_id": "private-dispatch-id" }))
    );
}

#[test]
fn custom_tool_calls_can_derive_text_from_content_items() {
    let payload = ToolPayload::Custom {
        input: "patch".to_string(),
    };
    let response = FunctionToolOutput::from_content(
        vec![
            FunctionCallOutputContentItem::InputText {
                text: "line 1".to_string(),
            },
            FunctionCallOutputContentItem::InputImage {
                image: ImageReference::Inline {
                    image_url: "data:image/png;base64,AAA".to_string(),
                },
                detail: Some(DEFAULT_IMAGE_DETAIL),
            },
            FunctionCallOutputContentItem::InputText {
                text: "line 2".to_string(),
            },
        ],
        Some(true),
    )
    .to_response_item("call-99", &payload);

    match response {
        ResponseInputItem::CustomToolCallOutput {
            call_id, output, ..
        } => {
            let expected = vec![
                FunctionCallOutputContentItem::InputText {
                    text: "line 1".to_string(),
                },
                FunctionCallOutputContentItem::InputImage {
                    image: ImageReference::Inline {
                        image_url: "data:image/png;base64,AAA".to_string(),
                    },
                    detail: Some(DEFAULT_IMAGE_DETAIL),
                },
                FunctionCallOutputContentItem::InputText {
                    text: "line 2".to_string(),
                },
            ];
            assert_eq!(call_id, "call-99");
            assert_eq!(output.content_items(), Some(expected.as_slice()));
            assert_eq!(output.body.to_text().as_deref(), Some("line 1\nline 2"));
            assert_eq!(output.success, Some(true));
        }
        other => panic!("expected CustomToolCallOutput, got {other:?}"),
    }
}

#[test]
fn tool_search_payloads_roundtrip_as_tool_search_outputs() {
    let payload = ToolPayload::ToolSearch {
        arguments: SearchToolCallParams {
            query: "calendar".to_string(),
            limit: None,
        },
    };
    let response = ToolSearchOutput {
        tools: vec![LoadableToolSpec::Function(codex_tools::ResponsesApiTool {
            name: "create_event".to_string(),
            description: String::new(),
            strict: false,
            defer_loading: Some(true),
            parameters: codex_tools::JsonSchema::object(
                /*properties*/ Default::default(),
                /*required*/ None,
                /*additional_properties*/ None,
            ),
            output_schema: None,
        })],
    }
    .to_response_item("search-1", &payload);

    match response {
        ResponseInputItem::ToolSearchOutput {
            call_id,
            status,
            execution,
            tools,
        } => {
            assert_eq!(call_id, "search-1");
            assert_eq!(status, "completed");
            assert_eq!(execution, "client");
            assert_eq!(
                tools,
                vec![json!({
                    "type": "function",
                    "name": "create_event",
                    "description": "",
                    "strict": false,
                    "defer_loading": true,
                    "parameters": {
                        "type": "object",
                        "properties": {}
                    }
                })]
            );
        }
        other => panic!("expected ToolSearchOutput, got {other:?}"),
    }
}

#[test]
fn log_preview_uses_content_items_when_plain_text_is_missing() {
    let output = FunctionToolOutput::from_content(
        vec![FunctionCallOutputContentItem::InputText {
            text: "preview".to_string(),
        }],
        Some(true),
    );

    assert_eq!(output.log_output(), "preview");
    assert_eq!(
        function_call_output_content_items_to_text(&output.body),
        Some("preview".to_string())
    );
}

#[test]
fn exec_command_tool_output_formats_truncated_response() {
    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let output = ExecCommandToolOutput {
        event_call_id: "call-42".to_string(),
        chunk_id: "abc123".to_string(),
        wall_time: std::time::Duration::from_millis(1250),
        raw_output: "token one token two token three token four token five".into(),
        truncation_policy: TruncationPolicy::Tokens(10_000),
        max_output_tokens: Some(4),
        process_id: None,
        exit_code: Some(0),
        original_token_count: Some(10),
        hook_command: None,
        tool_cwd: None,
        skel_tools: false,
        complete_output: true,
        full_output_path: None,
        exit_note: None,
        twin: None,
        kept_from: Vec::new(),
    };
    assert_eq!(
        output.log_output(),
        "Chunk ID: abc123\nWall time: 1.2500 seconds\nProcess exited with code 0\nOriginal token count: 10\nOutput:\ntoken one token two token three token four token five"
    );
    let response = output.to_response_item("call-42", &payload);

    match response {
        ResponseInputItem::FunctionCallOutput { call_id, output } => {
            assert_eq!(call_id, "call-42");
            assert_eq!(output.success, Some(true));
            let text = output
                .body
                .to_text()
                .expect("exec output should serialize as text");
            assert_regex_match(
                r#"(?sx)
                    ^Chunk\ ID:\ abc123
                    \nWall\ time:\ \d+\.\d{4}\ seconds
                    \nProcess\ exited\ with\ code\ 0
                    \nOriginal\ token\ count:\ 10
                    \nOutput:
                    \n.*tokens\ truncated.*
                    $"#,
                &text,
            );
        }
        other => panic!("expected FunctionCallOutput, got {other:?}"),
    }
}

#[test]
fn exec_command_tool_output_reserves_metadata_budget_and_preserves_policy_units() {
    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let raw_output = (1..=150)
        .map(|line| format!("{line}\n"))
        .collect::<String>();

    for (policy, marker) in [
        (TruncationPolicy::Bytes(200), "chars truncated"),
        (TruncationPolicy::Tokens(50), "tokens truncated"),
    ] {
        let response = ExecCommandToolOutput {
            event_call_id: "call-42".to_string(),
            chunk_id: "abc123".to_string(),
            wall_time: std::time::Duration::from_millis(/*millis*/ 1250),
            raw_output: raw_output.as_str().into(),
            truncation_policy: policy,
            max_output_tokens: None,
            process_id: None,
            exit_code: Some(0),
            original_token_count: Some(123),
            hook_command: None,
            tool_cwd: None,
            skel_tools: false,
            complete_output: true,
            full_output_path: None,
            exit_note: None,
            twin: None,
            kept_from: Vec::new(),
        }
        .to_response_item("call-42", &payload);

        let ResponseInputItem::FunctionCallOutput { output, .. } = response else {
            panic!("expected FunctionCallOutput");
        };
        let text = output
            .body
            .to_text()
            .expect("exec output should serialize as text");

        assert!(text.len() <= (policy * 1.2).byte_budget());
        assert_eq!(text.matches(marker).count(), 1);
        assert!(text.contains("Original token count: 123"));
        assert!(text.contains("Total output lines: 150"));
        assert!(text.contains("\n1\n2\n3\n"));
        assert!(text.ends_with("149\n150\n"));
    }
}

#[test]
fn exec_command_tool_output_preserves_omission_metadata_when_truncated() {
    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let marker = format_output_omission_marker(/*omitted_bytes*/ 123_456);
    let raw_output = format!(
        "HEAD-{}\n{marker}\nTAIL-{}",
        "a".repeat(/*n*/ 100),
        "z".repeat(/*n*/ 100)
    );
    let mut output = ExecCommandToolOutput {
        event_call_id: "call-omitted".to_string(),
        chunk_id: "abc123".to_string(),
        wall_time: std::time::Duration::from_millis(/*millis*/ 1250),
        raw_output: CapturedStream {
            text: raw_output.clone(),
            omitted_bytes: 123_456,
        },
        truncation_policy: TruncationPolicy::Tokens(10_000),
        max_output_tokens: Some(4),
        process_id: None,
        exit_code: Some(0),
        original_token_count: Some(42_000),
        hook_command: None,
        tool_cwd: None,
        skel_tools: false,
        complete_output: true,
        full_output_path: None,
        exit_note: None,
        twin: None,
        kept_from: Vec::new(),
    };
    let expected_header = "Chunk ID: abc123\nWall time: 1.2500 seconds\nProcess exited with code 0\nOriginal token count: 42000\nOutput:\n";
    assert_eq!(
        output.log_output(),
        format!("{expected_header}{raw_output}")
    );
    let response = output.to_response_item("call-omitted", &payload);

    // Collection may report omitted bytes without including the marker in its text.
    output.raw_output.text = "remaining output".to_string();
    assert_eq!(
        output.log_output(),
        format!("{expected_header}{marker}\nremaining output")
    );

    let ResponseInputItem::FunctionCallOutput { output, .. } = response else {
        panic!("expected FunctionCallOutput");
    };
    let text = output
        .body
        .to_text()
        .expect("exec output should serialize as text");
    assert!(text.contains("Original token count: 42000"));
    assert!(text.contains("Warning: truncated output (original token count: 42000)"));
    assert_eq!(text.matches(&marker).count(), 1);
}

fn skel_exec_output(
    raw_output: CapturedStream,
    truncation_policy: TruncationPolicy,
    exit_code: Option<i32>,
    skel_tools: bool,
) -> ExecCommandToolOutput {
    ExecCommandToolOutput {
        event_call_id: "call-skel".to_string(),
        chunk_id: "abc123".to_string(),
        wall_time: std::time::Duration::from_millis(/*millis*/ 1250),
        raw_output,
        truncation_policy,
        max_output_tokens: None,
        process_id: None,
        exit_code,
        original_token_count: Some(7),
        hook_command: None,
        tool_cwd: None,
        skel_tools,
        complete_output: true,
        full_output_path: None,
        exit_note: None,
        twin: None,
        kept_from: Vec::new(),
    }
}

fn exec_response_text(output: &ExecCommandToolOutput) -> String {
    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let ResponseInputItem::FunctionCallOutput { output, .. } =
        output.to_response_item("call-skel", &payload)
    else {
        panic!("expected FunctionCallOutput");
    };
    output
        .body
        .to_text()
        .expect("exec output should serialize as text")
}

#[test]
fn skel_exec_output_cuts_on_lines_within_the_serialization_budget() {
    let raw_output = (1..=400)
        .map(|line| format!("line {line:03}\n"))
        .collect::<String>();

    for policy in [TruncationPolicy::Bytes(600), TruncationPolicy::Tokens(150)] {
        let output = skel_exec_output(
            raw_output.as_str().into(),
            policy,
            Some(1),
            /*skel_tools*/ true,
        );
        let text = exec_response_text(&output);

        assert!(text.len() <= (policy * 1.2).byte_budget());
        assert!(!text.contains("Warning: truncated output"));
        assert!(!text.contains("truncated…"));
        assert_regex_match(
            r"(?s)^Chunk ID: abc123\nWall time: 1\.2500 seconds\nProcess exited with code 1\nOriginal token count: 7\nOutput:\nline 001\n.*\n\[… lines \d+-\d+ of 400 omitted …\]\n.*line 400\n$",
            &text,
        );
        // Every kept line is whole.
        for line in text.lines().skip(5) {
            assert!(
                line.starts_with("[… lines ") || (line.starts_with("line ") && line.len() == 8),
                "{line}"
            );
        }
        // The log keeps the raw output.
        assert_eq!(output.log_output().matches("line ").count(), 400);
    }
}

#[test]
fn skel_exec_output_collapses_progress_lines_but_logs_raw() {
    let raw_output = "fetch\r\n 10%\r 60%\r100%\ndone\r\n";
    let output = skel_exec_output(
        raw_output.into(),
        TruncationPolicy::Tokens(10_000),
        Some(0),
        /*skel_tools*/ true,
    );

    assert_eq!(
        exec_response_text(&output),
        "Chunk ID: abc123\nWall time: 1.2500 seconds\nProcess exited with code 0\nOriginal token count: 7\nOutput:\nfetch\n100%\ndone\n"
    );
    assert!(output.log_output().ends_with(raw_output));
}

#[test]
fn skel_exec_output_names_empty_successful_output() {
    let expected = "Chunk ID: abc123\nWall time: 1.2500 seconds\nProcess exited with code 0\nOriginal token count: 7\nOutput: (none, the command succeeded without printing anything)";
    for raw_output in ["", "\n", "  \r\n"] {
        let output = skel_exec_output(
            raw_output.into(),
            TruncationPolicy::Tokens(10_000),
            Some(0),
            /*skel_tools*/ true,
        );
        assert_eq!(exec_response_text(&output), expected);
    }

    // A failed or still-running command keeps the bare output line.
    for exit_code in [Some(1), None] {
        let output = skel_exec_output(
            "".into(),
            TruncationPolicy::Tokens(10_000),
            exit_code,
            /*skel_tools*/ true,
        );
        assert!(exec_response_text(&output).ends_with("\nOutput:\n"));
    }
}

#[test]
fn skel_exec_output_names_retained_background_processes() {
    let mut output = skel_exec_output(
        "serving\n".into(),
        TruncationPolicy::Tokens(10_000),
        Some(0),
        /*skel_tools*/ true,
    );
    output.process_id = Some(1000);
    assert_eq!(
        exec_response_text(&output),
        "Chunk ID: abc123\nWall time: 1.2500 seconds\nProcess exited with code 0\nBackground processes still running with session ID 1000\nOriginal token count: 7\nOutput:\nserving\n"
    );

    // A command that is still running keeps the stock wording, and so does
    // stock Codex.
    output.exit_code = None;
    assert!(exec_response_text(&output).contains("\nProcess running with session ID 1000\n"));
    output.exit_code = Some(0);
    output.skel_tools = false;
    assert!(exec_response_text(&output).contains("\nProcess running with session ID 1000\n"));
}

#[test]
fn exec_output_without_skel_tools_is_unchanged() {
    let empty = skel_exec_output(
        "".into(),
        TruncationPolicy::Tokens(10_000),
        Some(0),
        /*skel_tools*/ false,
    );
    assert_eq!(
        exec_response_text(&empty),
        "Chunk ID: abc123\nWall time: 1.2500 seconds\nProcess exited with code 0\nOriginal token count: 7\nOutput:\n"
    );

    let progress = skel_exec_output(
        "a\rb\r\n".into(),
        TruncationPolicy::Tokens(10_000),
        Some(0),
        /*skel_tools*/ false,
    );
    assert!(exec_response_text(&progress).ends_with("\nOutput:\na\rb\r\n"));

    let raw_output = (1..=400)
        .map(|line| format!("line {line:03}\n"))
        .collect::<String>();
    let long = skel_exec_output(
        raw_output.as_str().into(),
        TruncationPolicy::Bytes(600),
        Some(0),
        /*skel_tools*/ false,
    );
    let text = exec_response_text(&long);
    assert!(text.contains("Warning: truncated output"));
    assert!(text.contains("chars truncated"));
    assert!(!text.contains("[… lines "));
}

#[test]
fn skel_exec_output_keeps_collection_omission_notice() {
    let marker = format_output_omission_marker(/*omitted_bytes*/ 123_456);
    let raw_output = format!("HEAD\n{marker}\nTAIL\n");
    let output = skel_exec_output(
        CapturedStream {
            text: raw_output,
            omitted_bytes: 123_456,
        },
        TruncationPolicy::Tokens(10_000),
        Some(0),
        /*skel_tools*/ true,
    );
    let text = exec_response_text(&output);
    assert!(text.ends_with(&format!("Output:\nHEAD\n{marker}\nTAIL\n")));

    let output = skel_exec_output(
        CapturedStream {
            text: "remaining\n".to_string(),
            omitted_bytes: 123_456,
        },
        TruncationPolicy::Tokens(10_000),
        Some(0),
        /*skel_tools*/ true,
    );
    assert!(exec_response_text(&output).ends_with(&format!("Output:\n{marker}\nremaining\n")));
}

#[test]
fn skel_exec_output_names_empty_poll_without_claiming_silence() {
    // A write_stdin poll holds only what arrived since the previous call, so
    // an empty exit-0 poll must not say the command printed nothing.
    let mut output = skel_exec_output(
        "".into(),
        TruncationPolicy::Tokens(10_000),
        Some(0),
        /*skel_tools*/ true,
    );
    output.complete_output = false;
    assert_eq!(
        exec_response_text(&output),
        "Chunk ID: abc123\nWall time: 1.2500 seconds\nProcess exited with code 0\nOriginal token count: 7\nOutput: (no new output since the last call)"
    );

    // Without the setting the poll keeps the bare output line.
    output.skel_tools = false;
    assert!(exec_response_text(&output).ends_with("\nOutput:\n"));
}

#[test]
fn skel_exec_code_mode_result_collapses_progress_without_a_limit() {
    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let raw_output = "fetch\r\n 10%\r100%\ndone\n";
    let code_mode_output = |skel_tools| {
        skel_exec_output(
            raw_output.into(),
            TruncationPolicy::Tokens(10_000),
            Some(0),
            skel_tools,
        )
        .code_mode_result(&payload)
        .into_json()["output"]
            .clone()
    };

    assert_eq!(
        code_mode_output(/*skel_tools*/ true),
        json!("fetch\n100%\ndone\n")
    );
    assert_eq!(code_mode_output(/*skel_tools*/ false), json!(raw_output));
}

#[test]
fn skel_exec_output_passes_the_default_only_with_a_limit_from_the_profile() {
    // 5,000 lines of 20 bytes.
    let raw_output = (1..=5_000)
        .map(|line| format!("line {line:04} of output\n"))
        .collect::<String>();
    assert_eq!(raw_output.len(), 100_000);
    let shown = |policy, max_output_tokens| {
        let mut output = skel_exec_output(
            raw_output.as_str().into(),
            policy,
            Some(0),
            /*skel_tools*/ true,
        );
        output.max_output_tokens = max_output_tokens;
        let text = exec_response_text(&output);
        let (_header, shown) = text.split_once("Output:\n").expect("a header");
        shown.to_string()
    };

    // A model with a large budget and a silent profile: 10,000 tokens, with a marker.
    for policy in [
        TruncationPolicy::Bytes(100_000),
        TruncationPolicy::Tokens(25_000),
    ] {
        let cut = shown(policy, None);
        assert!(cut.len() <= 40_000 && cut.len() > 39_000, "{}", cut.len());
        assert!(cut.contains(" of 5000 omitted …]\n"), "{policy:?}");
    }
    // The profile sets 25,000 tokens, which holds the output, and 50,000.
    for (policy, limit) in [
        (TruncationPolicy::Bytes(100_000), 25_000),
        (TruncationPolicy::Tokens(25_000), 25_000),
        (TruncationPolicy::Bytes(200_000), 50_000),
    ] {
        assert_eq!(shown(policy, Some(limit)), raw_output, "{policy:?}");
    }
    // A limit under the default still lowers it.
    let cut = shown(TruncationPolicy::Bytes(4_096), Some(1_024));
    assert!(cut.len() <= 4_096 && cut.len() > 3_900, "{}", cut.len());
}

fn saved_output_case(text: &str, skel_tools: bool) -> ExecCommandToolOutput {
    ExecCommandToolOutput {
        event_call_id: "call-7".to_string(),
        chunk_id: String::new(),
        wall_time: std::time::Duration::from_millis(10),
        raw_output: text.into(),
        truncation_policy: TruncationPolicy::Bytes(2_000),
        max_output_tokens: None,
        process_id: None,
        exit_code: Some(1),
        original_token_count: None,
        hook_command: None,
        tool_cwd: None,
        skel_tools,
        complete_output: true,
        full_output_path: None,
        exit_note: None,
        twin: None,
        kept_from: Vec::new(),
    }
}

fn long_progress_output() -> String {
    // Each line carries a progress frame that only the collapsed text drops.
    (1..=400)
        .map(|n| format!("10%\r100% line {n}\n"))
        .collect::<String>()
}

#[tokio::test]
async fn skel_does_not_save_output_that_collection_already_cut() {
    let dir = tempfile::tempdir().expect("tempdir");
    let saved_dir = skel_output_dir(dir.path(), &ThreadId::new());
    let used = Arc::new(AtomicU64::new(0));
    let mut output = saved_output_case(&long_progress_output(), true);
    output.raw_output.omitted_bytes = 940_319;
    output
        .save_full_output_for_skel(saved_dir.clone(), "call-7", Arc::clone(&used), |_| true)
        .await;
    assert_eq!(output.full_output_path, None);
    assert!(!saved_dir.exists());
    assert_eq!(used.load(Ordering::Relaxed), 0);
    // The model is told how much is missing rather than offered a partial file.
    let shown = output.truncated_output(/*max_tokens*/ 200);
    assert!(shown.contains("940319 bytes omitted"), "{shown}");
    assert!(!shown.contains("full output"), "{shown}");
}

#[tokio::test]
async fn skel_saves_cut_output_and_names_it_in_the_marker() {
    let dir = tempfile::tempdir().expect("tempdir");
    let thread_id = ThreadId::new();
    let saved_dir = skel_output_dir(dir.path(), &thread_id);
    let used = Arc::new(AtomicU64::new(0));
    let mut output = saved_output_case(&long_progress_output(), true);
    output
        .save_full_output_for_skel(saved_dir.clone(), "call/7", Arc::clone(&used), |_| true)
        .await;

    let path = std::path::PathBuf::from(output.full_output_path.clone().expect("saved path"));
    assert_eq!(path.parent(), Some(saved_dir.as_path()));
    let file_name = path.file_name().unwrap().to_string_lossy();
    assert!(
        file_name.starts_with("call_7-") && file_name.ends_with(".txt"),
        "{file_name}"
    );
    // The saved text is the collapsed one, so the marker's line numbers match it.
    let saved = std::fs::read_to_string(&path).expect("saved output");
    assert_eq!(
        saved,
        (1..=400)
            .map(|n| format!("100% line {n}\n"))
            .collect::<String>()
    );
    assert_eq!(used.load(Ordering::Relaxed), saved.len() as u64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&saved_dir), 0o700);
        assert_eq!(mode(saved_dir.parent().unwrap()), 0o700);
    }

    // Distinct call IDs that sanitize to the same prefix do not collide.
    let mut second = saved_output_case(&long_progress_output(), true);
    second
        .save_full_output_for_skel(saved_dir, "call:7", Arc::clone(&used), |_| true)
        .await;
    let second_path =
        std::path::PathBuf::from(second.full_output_path.clone().expect("second saved path"));
    assert_ne!(path, second_path);
    assert_eq!(used.load(Ordering::Relaxed), (saved.len() * 2) as u64);

    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let ResponseInputItem::FunctionCallOutput { output: item, .. } =
        output.to_response_item("call/7", &payload)
    else {
        panic!("expected a function call output");
    };
    let text = item.body.to_text().expect("text output");
    let marker = text
        .lines()
        .find(|line| line.starts_with("[… lines "))
        .expect("cut marker");
    let (range, _) = marker["[… lines ".len()..]
        .split_once(" of ")
        .expect("a range");
    let (first, last) = range.split_once('-').expect("first and last");
    let first: usize = first.parse().expect("first omitted line");
    let count = last.parse::<usize>().expect("last omitted line") - first + 1;
    assert!(
        marker.ends_with(&format!(
            "omitted; full output: {}. Read it with offset={first} limit={count} or search it with rg -n …]",
            path.display()
        )),
        "{marker}"
    );
    // Line `first` of the saved file is the first line the model did not see.
    assert_eq!(
        saved.lines().nth(first - 1),
        Some(format!("100% line {first}").as_str())
    );
    assert!(!text.contains(&format!("100% line {first}\n")));
}

#[tokio::test]
async fn skel_skips_saving_output_the_sandbox_hides_without_creating_dir() {
    let dir = tempfile::tempdir().expect("tempdir");
    let thread_id = ThreadId::new();
    let saved_dir = skel_output_dir(dir.path(), &thread_id);
    let used = Arc::new(AtomicU64::new(0));
    let mut output = saved_output_case(&long_progress_output(), true);
    output
        .save_full_output_for_skel(saved_dir.clone(), "call-7", Arc::clone(&used), |_| false)
        .await;
    assert_eq!(output.full_output_path, None);
    assert!(!saved_dir.exists());
    assert!(!saved_dir.parent().unwrap().exists());
    assert_eq!(used.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn skel_saves_nothing_when_output_fits_or_the_setting_is_off() {
    let dir = tempfile::tempdir().expect("tempdir");
    let thread_id = ThreadId::new();
    let saved_dir = skel_output_dir(dir.path(), &thread_id);
    let used = Arc::new(AtomicU64::new(0));
    let mut short = saved_output_case("ok\n", true);
    short
        .save_full_output_for_skel(saved_dir.clone(), "a", Arc::clone(&used), |_| true)
        .await;
    assert_eq!(short.full_output_path, None);

    let mut off = saved_output_case(&long_progress_output(), false);
    off.save_full_output_for_skel(saved_dir, "b", used, |_| true)
        .await;
    assert_eq!(off.full_output_path, None);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn skel_output_dir_is_per_thread_under_codex_home() {
    let home = std::path::Path::new("/example/codex-home");
    let thread_id = ThreadId::new();
    assert_eq!(
        skel_output_dir(home, &thread_id),
        home.join("skel-output").join(thread_id.to_string())
    );
}

#[tokio::test]
async fn skel_stops_saving_output_past_the_thread_quota() {
    let dir = tempfile::tempdir().expect("tempdir");
    let thread_id = ThreadId::new();
    let saved_dir = skel_output_dir(dir.path(), &thread_id);
    let used = Arc::new(AtomicU64::new(SKEL_SAVED_OUTPUT_QUOTA - 100));
    let mut output = saved_output_case(&long_progress_output(), true);
    output
        .save_full_output_for_skel(saved_dir.clone(), "late", Arc::clone(&used), |_| true)
        .await;
    assert_eq!(output.full_output_path, None);
    assert!(!saved_dir.exists());
    assert_eq!(used.load(Ordering::Relaxed), SKEL_SAVED_OUTPUT_QUOTA - 100);
}

#[cfg(unix)]
#[tokio::test]
async fn skel_refuses_symlinked_or_world_accessible_output_dirs() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("outside");
    let thread_id = ThreadId::new();
    let used = Arc::new(AtomicU64::new(0));

    // Symlinked `skel-output` parent.
    let base = home.path().join("skel-output");
    std::os::unix::fs::symlink(outside.path(), &base).expect("symlink base");
    let mut output = saved_output_case(&long_progress_output(), true);
    output
        .save_full_output_for_skel(
            skel_output_dir(home.path(), &thread_id),
            "sym-base",
            Arc::clone(&used),
            |_| true,
        )
        .await;
    assert_eq!(output.full_output_path, None);
    assert_eq!(used.load(Ordering::Relaxed), 0);
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    std::fs::remove_file(&base).unwrap();

    // Real `skel-output` with permissive mode 0755 must be rejected.
    std::fs::create_dir(&base).unwrap();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut perm_output = saved_output_case(&long_progress_output(), true);
    perm_output
        .save_full_output_for_skel(
            skel_output_dir(home.path(), &thread_id),
            "bad-mode",
            Arc::clone(&used),
            |_| true,
        )
        .await;
    assert_eq!(perm_output.full_output_path, None);
    assert_eq!(used.load(Ordering::Relaxed), 0);

    // Symlinked thread dir under a valid 0700 `skel-output` must be rejected.
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
    let thread_dir = skel_output_dir(home.path(), &thread_id);
    std::os::unix::fs::symlink(outside.path(), &thread_dir).expect("symlink thread");
    let mut thread_output = saved_output_case(&long_progress_output(), true);
    thread_output
        .save_full_output_for_skel(thread_dir, "sym-thread", Arc::clone(&used), |_| true)
        .await;
    assert_eq!(thread_output.full_output_path, None);
    assert_eq!(used.load(Ordering::Relaxed), 0);
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn skel_saved_output_read_check_honors_glob_denials_and_invalid_globs() {
    use codex_protocol::permissions::FileSystemAccessMode;
    use codex_protocol::permissions::FileSystemPath;
    use codex_protocol::permissions::FileSystemSandboxEntry;
    use codex_protocol::permissions::FileSystemSandboxPolicy;
    use codex_protocol::permissions::FileSystemSpecialPath;

    let home = tempfile::tempdir().expect("home");
    let cwd = tempfile::tempdir().expect("cwd");
    let thread_id = ThreadId::new();
    let saved_dir = skel_output_dir(home.path(), &thread_id);
    let candidate = saved_dir.join("call_1-0000000000000000.txt");

    let root_read = FileSystemSandboxEntry::new(
        FileSystemPath::Special {
            value: FileSystemSpecialPath::Root,
        },
        FileSystemAccessMode::Read,
    );
    let allowed = FileSystemSandboxPolicy::restricted(vec![root_read.clone()]);
    assert!(skel_can_read_saved_output(&allowed, &candidate, cwd.path()));

    let glob_denied = FileSystemSandboxPolicy::restricted(vec![
        root_read.clone(),
        FileSystemSandboxEntry::new(
            FileSystemPath::GlobPattern {
                pattern: format!("{}/**", home.path().display()),
            },
            FileSystemAccessMode::Deny,
        ),
    ]);
    assert!(glob_denied.can_read_local_path_with_cwd(&candidate, cwd.path()));
    assert!(!skel_can_read_saved_output(
        &glob_denied,
        &candidate,
        cwd.path()
    ));

    let used = Arc::new(AtomicU64::new(0));
    let mut output = saved_output_case(&long_progress_output(), true);
    output
        .save_full_output_for_skel(saved_dir.clone(), "call-1", Arc::clone(&used), |path| {
            skel_can_read_saved_output(&glob_denied, path, cwd.path())
        })
        .await;
    assert_eq!(output.full_output_path, None);
    assert!(!saved_dir.exists());
    assert_eq!(used.load(Ordering::Relaxed), 0);

    let malformed_glob = FileSystemSandboxPolicy::restricted(vec![
        root_read,
        FileSystemSandboxEntry::new(
            FileSystemPath::GlobPattern {
                pattern: format!("{}/[z-a]", home.path().display()),
            },
            FileSystemAccessMode::Deny,
        ),
    ]);
    assert!(!skel_can_read_saved_output(
        &malformed_glob,
        &candidate,
        cwd.path()
    ));
}
