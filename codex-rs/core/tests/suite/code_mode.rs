#![allow(clippy::unwrap_used)]

use anyhow::Result;
use base64::Engine;
use codex_analytics::AnalyticsEventsClient;
use codex_config::types::McpServerConfig;
use codex_config::types::McpServerTransportConfig;
use codex_core::StartThreadOptions;
use codex_core::TurnInputRequest;
use codex_core::config::Config;
use codex_extension_api::ExtensionFuture;
use codex_extension_api::ExtensionRegistryBuilder;
use codex_extension_api::McpServerContribution;
use codex_extension_api::McpServerContributionContext;
use codex_extension_api::McpServerContributor;
use codex_extension_api::ToolFinishInput;
use codex_extension_api::ToolLifecycleContributor;
use codex_extension_api::ToolLifecycleFuture;
use codex_features::Feature;
use codex_login::AuthHeaders;
use codex_login::CodexAuth;
use codex_mcp::CODEX_APPS_MCP_SERVER_NAME;
use codex_mcp::codex_apps_mcp_server_config;
use codex_protocol::auth::AuthMode;
use codex_protocol::dynamic_tools::DynamicToolFunctionSpec;
use codex_protocol::dynamic_tools::DynamicToolSpec;
use codex_protocol::models::ResponseItem;
use codex_protocol::openai_models::ToolMode;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::Op;
use codex_protocol::user_input::UserInput;
use core_test_support::apps_test_server::AppsTestServer;
use core_test_support::apps_test_server::recorded_apps_tool_calls;
use core_test_support::apps_test_server::search_capable_apps_builder;
#[cfg(unix)]
use core_test_support::responses;
use core_test_support::responses::ResponseMock;
use core_test_support::responses::ResponsesRequest;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed;
use core_test_support::responses::ev_custom_tool_call;
use core_test_support::responses::ev_response_created;
use core_test_support::responses::namespace_child_tool;
use core_test_support::responses::sse;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::TestCodex;
use core_test_support::test_codex::TestCodexBuilder;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event;
use core_test_support::wait_for_mcp_server;
use pretty_assertions::assert_eq;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use test_case::test_case;
use tokio::sync::oneshot;
use wiremock::Mock;
use wiremock::MockServer;
use wiremock::Request;
use wiremock::ResponseTemplate;
use wiremock::matchers::body_partial_json;
use wiremock::matchers::method;
use wiremock::matchers::path;

use super::rmcp_client::remote_aware_environment_id;
use super::rmcp_client::remote_aware_stdio_server_bin;

fn custom_tool_output_items(req: &ResponsesRequest, call_id: &str) -> Vec<Value> {
    match req.custom_tool_call_output(call_id).get("output") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::String(text)) => {
            vec![serde_json::json!({ "type": "input_text", "text": text })]
        }
        _ => panic!("custom tool output should be serialized as text or content items"),
    }
}

fn tool_names(body: &Value) -> Vec<String> {
    body.get("tools")
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| {
                    tool.get("name")
                        .or_else(|| tool.get("type"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn text_item(items: &[Value], index: usize) -> &str {
    items[index]
        .get("text")
        .and_then(Value::as_str)
        .expect("content item should be input_text")
}

fn extract_running_cell_id(text: &str) -> String {
    text.strip_prefix("Script running with cell ID ")
        .and_then(|rest| rest.split('\n').next())
        .expect("running header should contain a cell ID")
        .to_string()
}

fn custom_tool_output_body_and_success(
    req: &ResponsesRequest,
    call_id: &str,
) -> (String, Option<bool>) {
    let (content, success) = req
        .custom_tool_call_output_content_and_success(call_id)
        .expect("custom tool output should be present");
    let items = custom_tool_output_items(req, call_id);
    let text_items = items
        .iter()
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>();
    let output = match text_items.as_slice() {
        [] => content.unwrap_or_default(),
        [only] => (*only).to_string(),
        [_, rest @ ..] => rest.concat(),
    };
    (output, success)
}

async fn run_code_mode_turn_with_config(
    server: &MockServer,
    prompt: &str,
    code: &str,
    configure: impl FnOnce(&mut Config) + Send + 'static,
) -> Result<(TestCodex, ResponseMock)> {
    run_code_mode_turn_with_model_and_config(server, prompt, code, "test-gpt-5.1-codex", configure)
        .await
}

async fn run_code_mode_turn_with_model_and_config(
    server: &MockServer,
    prompt: &str,
    code: &str,
    model: &'static str,
    configure: impl FnOnce(&mut Config) + Send + 'static,
) -> Result<(TestCodex, ResponseMock)> {
    let builder = test_codex().with_model(model).with_config(move |config| {
        let _ = config.features.enable(Feature::CodeMode);
        let _ = config.features.enable(Feature::ExecutedToolCallMetadata);
        configure(config);
    });
    run_code_mode_turn_with_builder(server, prompt, code, builder).await
}

async fn run_code_mode_turn_with_builder(
    server: &MockServer,
    prompt: &str,
    code: &str,
    mut builder: TestCodexBuilder,
) -> Result<(TestCodex, ResponseMock)> {
    let test = builder.build(server).await?;

    responses::mount_sse_once(
        server,
        sse(vec![
            ev_response_created("resp-1"),
            ev_custom_tool_call("call-1", "exec", code),
            ev_completed("resp-1"),
        ]),
    )
    .await;

    let second_mock = responses::mount_sse_once(
        server,
        sse(vec![
            ev_assistant_message("msg-1", "done"),
            ev_completed("resp-2"),
        ]),
    )
    .await;

    test.submit_turn(prompt).await?;
    Ok((test, second_mock))
}

async fn run_unavailable_code_mode_turn(
    server: &MockServer,
    test: &TestCodex,
) -> Result<(Value, Vec<String>)> {
    let response_mock = responses::mount_sse_once(
        server,
        sse(vec![
            ev_response_created("resp-1"),
            ev_assistant_message("msg-1", "done"),
            ev_completed("resp-1"),
        ]),
    )
    .await;

    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "list available tools".to_string(),
            text_elements: Vec::new(),
        }]))
        .await?;

    let mut warnings = Vec::new();
    loop {
        match wait_for_event(&test.codex, |_| true).await {
            EventMsg::Warning(warning) => warnings.push(warning.message),
            EventMsg::TurnComplete(_) => break,
            _ => {}
        }
    }

    Ok((response_mock.single_request().body_json(), warnings))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_process_host_falls_back_to_direct_tools_and_warns_once() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = responses::start_mock_server().await;
    let mut builder = test_codex()
        .with_model("test-gpt-5.1-codex")
        .with_config(|config| {
            config
                .features
                .enable(Feature::CodeMode)
                .expect("code mode should be enabled");
        });
    let test = builder.build_with_auto_env(&server).await?;
    let (first_body, first_warnings) = run_unavailable_code_mode_turn(&server, &test).await?;
    let first_tools = tool_names(&first_body);
    assert!(
        first_tools
            .iter()
            .all(|name| name != "exec" && name != "wait"),
        "unavailable code mode must not expose code-mode tools: {first_tools:?}"
    );
    assert!(
        first_warnings.iter().any(|warning| {
            warning.contains("Code Mode is unavailable")
                && warning.contains("code-mode host is disabled")
        }),
        "missing host should produce an actionable warning: {first_warnings:?}"
    );

    let (_, second_warnings) = run_unavailable_code_mode_turn(&server, &test).await?;
    assert!(
        second_warnings
            .iter()
            .all(|warning| !warning.contains("Code Mode is unavailable")),
        "host availability warning should be emitted once per thread: {second_warnings:?}"
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_process_host_keeps_code_mode_only_and_fails_closed() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = responses::start_mock_server().await;
    let builder = test_codex()
        .with_model("test-gpt-5.1-codex")
        .with_config(|config| {
            config
                .features
                .enable(Feature::CodeModeOnly)
                .expect("code mode should be enabled");
        });
    let (_test, follow_up_mock) = run_code_mode_turn_with_builder(
        &server,
        "Run required code mode",
        "text('unreachable')",
        builder,
    )
    .await?;
    let request = follow_up_mock.single_request();
    let tools = tool_names(&request.body_json());
    assert!(
        tools.iter().any(|name| name == "exec") && tools.iter().any(|name| name == "wait"),
        "code-mode-only must retain code-mode tools: {tools:?}"
    );
    assert!(
        tools
            .iter()
            .all(|name| !matches!(name.as_str(), "shell" | "exec_command")),
        "code-mode-only must never expose direct shell tools: {tools:?}"
    );
    let (output, _) = custom_tool_output_body_and_success(&request, "call-1");
    assert!(
        output.contains("code-mode host is disabled"),
        "code-mode-only must report the host failure: {output}"
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_process_host_fails_closed_when_direct_fallback_is_disabled() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = responses::start_mock_server().await;
    let builder = test_codex()
        .with_model("test-gpt-5.1-codex")
        .with_config(|config| {
            config
                .features
                .enable(Feature::CodeMode)
                .expect("code mode should be enabled");
            config.code_mode.disable_in_process_fallback = true;
        });
    let (_test, follow_up_mock) = run_code_mode_turn_with_builder(
        &server,
        "Run required code mode",
        "text('unreachable')",
        builder,
    )
    .await?;
    let request = follow_up_mock.single_request();
    let tools = tool_names(&request.body_json());
    assert!(
        tools.iter().any(|name| name == "exec") && tools.iter().any(|name| name == "wait"),
        "disabled fallback must retain code-mode tools: {tools:?}"
    );
    let (output, _) = custom_tool_output_body_and_success(&request, "call-1");
    assert!(
        output.contains("code-mode host is disabled"),
        "disabled fallback must report the host failure: {output}"
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn code_mode_only_restricts_prompt_tools() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = responses::start_mock_server().await;
    let resp_mock = responses::mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-1"),
            ev_assistant_message("msg-1", "done"),
            ev_completed("resp-1"),
        ]),
    )
    .await;

    let mut builder = test_codex().with_config(|config| {
        let _ = config.features.enable(Feature::CodeModeOnly);
    });
    let test = builder.build(&server).await?;
    test.submit_turn("list tools in code mode only").await?;

    let first_body = resp_mock.single_request().body_json();
    assert_eq!(
        tool_names(&first_body),
        vec![
            "exec".to_string(),
            "wait".to_string(),
            "web_search".to_string()
        ]
    );

    Ok(())
}

// Give each independent MCP/session setup its own test identity and timeout budget.
#[test_case::test_matrix(
    [
        &["code_mode"][..],
        &["deferred"][..],
        &["direct"][..],
        &["code_mode", "deferred"][..],
        &["code_mode", "direct"][..],
        &["deferred", "direct"][..],
        &["code_mode", "deferred", "direct"][..],
        &[][..],
    ],
    [false, true],
    [false, true],
    [false, true]
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_code_mode_exclusion_does_not_change_direct_mode_tool_exposure(
    omit_tools_from: &'static [&'static str],
    supports_search_tool: bool,
    non_prefixed_mcp_tool_names: bool,
    direct_only_namespace: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let namespace = if non_prefixed_mcp_tool_names {
        "rmcp"
    } else {
        "mcp__rmcp"
    };
    let visible_directly = !omit_tools_from.contains(&"direct")
        && (!supports_search_tool
            || omit_tools_from.contains(&"deferred")
            || direct_only_namespace);
    let server = responses::start_mock_server().await;
    let response = responses::mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-1"),
            if visible_directly {
                responses::ev_function_call_with_namespace(
                    "call-1",
                    namespace,
                    "echo",
                    r#"{"message":"ping"}"#,
                )
            } else {
                ev_assistant_message("msg-1", "done")
            },
            ev_completed("resp-1"),
        ]),
    )
    .await;
    let follow_up_response = if visible_directly {
        Some(
            responses::mount_sse_once(
                &server,
                sse(vec![
                    ev_assistant_message("msg-1", "done"),
                    ev_completed("resp-2"),
                ]),
            )
            .await,
        )
    } else {
        None
    };
    let rmcp_test_server_bin = remote_aware_stdio_server_bin()?;
    let environment_id = remote_aware_environment_id();
    let mut builder = test_codex()
        .with_model_info_override("gpt-5.4", move |model| {
            model.supports_search_tool = supports_search_tool;
        })
        .with_config(move |config| {
            if non_prefixed_mcp_tool_names {
                config
                    .features
                    .enable(Feature::NonPrefixedMcpToolNames)
                    .expect("test config should allow unprefixed MCP tools");
            }
            if direct_only_namespace {
                config.code_mode.direct_only_tool_namespaces = vec![
                    if non_prefixed_mcp_tool_names {
                        "rmcp"
                    } else {
                        "mcp__rmcp"
                    }
                    .to_string(),
                ];
            }

            let mut servers = config.mcp_servers.get().clone();
            servers.insert(
                "rmcp".to_string(),
                serde_json::from_value(serde_json::json!({
                    "command": rmcp_test_server_bin,
                    "environment_id": environment_id,
                    "cwd": config.cwd,
                    "omit_tools_from": omit_tools_from,
                }))
                .expect("test MCP server config should be valid"),
            );
            config
                .mcp_servers
                .set(servers)
                .expect("test config should allow MCP servers");
        });
    let test = builder.build_with_auto_env(&server).await?;
    wait_for_mcp_server(&test.codex, "rmcp").await?;
    test.submit_turn("inspect ordinary direct-mode MCP tool exposure")
        .await?;

    let body = response.single_request().body_json();
    assert_eq!(
        namespace_child_tool(&body, namespace, "echo").is_some(),
        visible_directly,
        "MCP omissions must determine direct-mode tool exposure; \
     omit_tools_from={omit_tools_from:?}, \
     supports_search_tool={supports_search_tool}, \
     direct_only_namespace={direct_only_namespace}, namespace={namespace}, tools={:?}",
        tool_names(&body)
    );
    assert_eq!(
        tool_names(&body).iter().any(|name| name == "tool_search"),
        supports_search_tool,
        "MCP omissions must not disable tool search for other tools; \
     omit_tools_from={omit_tools_from:?}, \
     supports_search_tool={supports_search_tool}, \
     direct_only_namespace={direct_only_namespace}, namespace={namespace}, tools={:?}",
        tool_names(&body)
    );
    if let Some(follow_up_response) = follow_up_response {
        let output = follow_up_response
            .single_request()
            .function_call_output("call-1");
        assert!(
            output["output"]
                .as_str()
                .is_some_and(|output| output.contains("ECHOING: ping")),
            "the advertised MCP tool must remain callable; \
             omit_tools_from={omit_tools_from:?}, \
             supports_search_tool={supports_search_tool}, \
             direct_only_namespace={direct_only_namespace}, \
             namespace={namespace}, output={output:?}"
        );
    }

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[test_case(false, false, false; "disabled")]
async fn code_mode_tool_call_completeness_is_private_and_opt_in(
    metadata_enabled: bool,
    yielded: bool,
    oversized: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = responses::start_mock_server().await;
    let code = if oversized {
        r#"
const args = { barrier: { id: "", participants: 1 } };
args.barrier.id = "x".repeat(9000 - JSON.stringify(args).length);
for (let index = 0; index < 17; index++) await tools.test_sync_tool(args);
text("done");
yield_control();
await new Promise(() => {});
"#
    } else if yielded {
        r#"await tools.test_sync_tool({}); text("done"); yield_control(); await new Promise(() => {});"#
    } else {
        r#"await tools.test_sync_tool({}); text("done");"#
    };
    // run_code_mode_turn_with_config enables this feature; production keeps it off by default.
    let (test, follow_up) =
        run_code_mode_turn_with_config(&server, "Record a nested tool call", code, move |config| {
            if !metadata_enabled {
                config
                    .features
                    .disable(Feature::ExecutedToolCallMetadata)
                    .expect("tool call metadata should be disabled");
            }
        })
        .await?;

    let request = follow_up.single_request();
    let first_output = request.custom_tool_call_output("call-1");
    let metadata = &first_output["internal_chat_message_metadata_passthrough"];
    let calls = serde_json::json!([{ "name": "test_sync_tool", "arguments": {} }]);
    let complete = Value::Bool(true);
    if oversized {
        let mut arguments = serde_json::json!({ "barrier": { "id": "", "participants": 1 } });
        arguments["barrier"]["id"] =
            serde_json::json!("x".repeat(9000 - arguments.to_string().len()));
        assert_eq!(
            metadata["executed_tool_calls"],
            serde_json::json!(vec![
                serde_json::json!({
                    "name": "test_sync_tool", "arguments": arguments,
                });
                17
            ]),
        );
    } else {
        assert_eq!(
            metadata.get("executed_tool_calls"),
            metadata_enabled.then_some(&calls),
        );
    }
    assert_eq!(
        metadata.get("tool_calls_complete"),
        (metadata_enabled && !yielded && !oversized).then_some(&complete),
    );
    assert_eq!(
        metadata.get("cell_id").and_then(Value::as_str),
        metadata_enabled.then_some("call-1"),
    );
    if yielded || oversized {
        let first_items = custom_tool_output_items(&request, "call-1");
        let cell_id = extract_running_cell_id(text_item(&first_items, /*index*/ 0));

        if oversized {
            let compact = responses::mount_sse_once(
                &server,
                responses::sse(vec![
                    serde_json::json!({
                        "type": "response.output_item.done",
                        "item": {
                            "type": "compaction",
                            "encrypted_content": "compacted history",
                        },
                    }),
                    responses::ev_completed("resp-compact"),
                ]),
            )
            .await;
            test.codex.submit(Op::Compact).await?;
            wait_for_event(&test.codex, |event| {
                matches!(event, EventMsg::TurnComplete(_))
            })
            .await;

            assert_eq!(
                compact
                    .single_request()
                    .inputs_of_type("compaction_trigger")
                    .len(),
                1
            );
            assert_eq!(
                compact.single_request().custom_tool_call_output("call-1")["internal_chat_message_metadata_passthrough"],
                *metadata,
            );

            let wait = responses::mount_function_call_agent_response(
                &server,
                "call-2",
                &serde_json::to_string(&serde_json::json!({
                    "cell_id": cell_id,
                    "terminate": true,
                }))?,
                "wait",
            )
            .await;
            test.submit_turn("Finish the compacted cell").await?;
            let final_request = wait.completion.single_request();
            assert!(
                final_request
                    .input()
                    .iter()
                    .all(|item| item["call_id"] != "call-1")
            );
            assert_eq!(
                final_request.function_call_output("call-2")["internal_chat_message_metadata_passthrough"]
                    ["tool_calls_complete"],
                true
            );
        }
    }

    Ok(())
}

#[test_case(false; "disabled")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn code_mode_compaction_request_preserves_tool_inventory(
    metadata_enabled: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let mut builder = test_codex()
        .with_model("test-gpt-5.1-codex")
        .with_config(move |config| {
            config.features.enable(Feature::CodeMode).unwrap();
            config.features.enable(Feature::CodeModeHost).unwrap();
            config.code_mode.disable_in_process_fallback = true;
            config
                .features
                .set_enabled(Feature::ExecutedToolCallMetadata, metadata_enabled)
                .unwrap();
        });
    let test = builder.build_with_auto_env(&server).await?;
    responses::mount_sse_once(
        &server,
        sse(vec![
            ev_custom_tool_call(
                "call-exec",
                "exec",
                r#"await tools.test_sync_tool({}); text("done");"#,
            ),
            ev_completed("resp-exec"),
        ]),
    )
    .await;
    let follow_up = responses::mount_sse_once(
        &server,
        sse(vec![
            ev_assistant_message("msg-done", "done"),
            ev_completed("resp-done"),
        ]),
    )
    .await;
    test.submit_turn("Run a nested tool").await?;
    let original = follow_up
        .single_request()
        .custom_tool_call_output("call-exec");
    assert_eq!(
        original["internal_chat_message_metadata_passthrough"]["tool_calls_complete"],
        if metadata_enabled {
            Value::Bool(true)
        } else {
            Value::Null
        },
    );
    if metadata_enabled {
        assert_eq!(
            original["internal_chat_message_metadata_passthrough"]["executed_tool_calls"],
            serde_json::json!([{ "name": "test_sync_tool", "arguments": {} }]),
        );
    }

    let summary = serde_json::json!({
        "type": "response.output_item.done",
        "item": {"type": "compaction", "encrypted_content": "compacted history"},
    });
    let compact =
        responses::mount_sse_once(&server, sse(vec![summary, ev_completed("resp-compact")])).await;
    test.codex.submit(Op::Compact).await?;
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    let request = compact.single_request();
    assert_eq!(request.inputs_of_type("compaction_trigger").len(), 1);
    assert_eq!(request.custom_tool_call_output("call-exec"), original);
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

const RESULT_METADATA_TOOL: &str = "message_search";
const RESULT_METADATA_PRIVATE_RESULT: &str = "connector result text is not result metadata";

struct ResultMetadataTestControl {
    server: Mutex<McpServerContribution>,
    gate: Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
}

impl McpServerContributor<Config> for ResultMetadataTestControl {
    fn id(&self) -> &'static str {
        "result_metadata_apps"
    }

    fn contribute<'a>(
        &'a self,
        _context: McpServerContributionContext<'a, Config>,
    ) -> ExtensionFuture<'a, Vec<McpServerContribution>> {
        let server = self.server.lock().unwrap().clone();
        Box::pin(async move { vec![server] })
    }
}

impl ToolLifecycleContributor for ResultMetadataTestControl {
    fn on_tool_finish<'a>(&'a self, input: ToolFinishInput<'a>) -> ToolLifecycleFuture<'a> {
        Box::pin(async move {
            if !input.tool_name.name.ends_with(RESULT_METADATA_TOOL) {
                return;
            }
            let gate = self.gate.lock().unwrap().take();
            if let Some((reached, release)) = gate {
                reached.send(()).unwrap();
                // Finish notification precedes accepted-result metadata capture.
                release
                    .await
                    .expect("test should release the accepted result");
            }
        })
    }
}

fn result_metadata_fixture_calls(input: &[Value]) -> impl Iterator<Item = &Value> {
    input.iter().flat_map(|output| {
        output
            .pointer("/internal_chat_message_metadata_passthrough/executed_tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(move |_| output)
    })
}

async fn mount_result_metadata_app(
    server: &MockServer,
    result_metadata: Option<Value>,
    is_error: bool,
) -> Result<AppsTestServer> {
    let apps_server = AppsTestServer::mount(server).await?;
    let mut tool_result = serde_json::json!({
        "content": [{ "type": "text", "text": RESULT_METADATA_PRIVATE_RESULT }],
        "isError": is_error,
    });
    if let Some(metadata) = result_metadata {
        tool_result["_meta"] = metadata;
    }
    for (method_name, result) in [
        (
            "tools/list",
            serde_json::json!({
                "tools": [{
                    "name": RESULT_METADATA_TOOL,
                    "annotations": { "readOnlyHint": true },
                    "inputSchema": { "type": "object" },
                    "_meta": {
                        "connector_id": "test_connector",
                        "connector_name": "MessageSearch",
                    },
                }],
                "nextCursor": null,
            }),
        ),
        ("tools/call", tool_result),
    ] {
        Mock::given(method("POST"))
            .and(path("/api/codex/ps/mcp"))
            .and(body_partial_json(
                serde_json::json!({ "method": method_name }),
            ))
            .respond_with(move |request: &Request| {
                let request: Value = serde_json::from_slice(&request.body).unwrap();
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": request["id"],
                    "result": result,
                }))
            })
            .with_priority(/*p*/ 1)
            .mount(server)
            .await;
    }
    Ok(apps_server)
}

fn result_metadata_apps_builder(base_url: String, account_email: &str) -> TestCodexBuilder {
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
        serde_json::json!({
            "email": account_email,
            "https://api.openai.com/auth": { "chatgpt_account_id": "account_id" },
        })
        .to_string(),
    );
    let auth = CodexAuth::from_external_chatgpt_tokens(
        &format!("e30.{payload}.signature"),
        "account_id",
        /*chatgpt_plan_type*/ None,
    )
    .unwrap();
    search_capable_apps_builder(base_url)
        .with_auth(auth)
        .with_config(|config| {
            // Keep this mock provider ungranted to cover custom-provider filtering.
            config.model_provider.include_internal_metadata = false;
            for feature in [
                Feature::CodeMode,
                Feature::CodeModeOnly,
                Feature::ExecutedToolCallMetadata,
            ] {
                config.features.enable(feature).unwrap();
            }
        })
}

fn assert_result_metadata_call(
    output: &Value,
    arguments: &Value,
    expected_metadata: Option<Value>,
) {
    let metadata = &output["internal_chat_message_metadata_passthrough"];
    let call_name = metadata["executed_tool_calls"][0]["name"].as_str().unwrap();
    assert!(call_name.ends_with(RESULT_METADATA_TOOL));
    let mut expected_call = serde_json::json!({ "name": call_name, "arguments": arguments });
    if let Some(result_metadata) = expected_metadata {
        expected_call["tool_result_metadata"] = result_metadata;
    }
    assert_eq!(
        metadata["executed_tool_calls"],
        serde_json::json!([expected_call])
    );
    assert!(metadata.get("tool_result_metadata").is_none());
}

enum ResultMetadataAnalytics {
    Config(Option<bool>),
    HostDisabled(Option<bool>),
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_result_metadata_retained_budget_preserves_resource_access() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let arguments = serde_json::json!({ "search": "retained-budget" });
    let resource_access = serde_json::json!({
        "schema_version": 1,
        "resource_coverage": "complete",
        "resources": [],
    });
    let resource_only = serde_json::json!({ "openai/resource_access": resource_access });
    let result_metadata = serde_json::json!({
        "payload": "x".repeat(31 * 1024),
        "openai/resource_access": resource_access,
    });
    let metadata_bytes = serde_json::to_vec(&result_metadata)?.len();
    assert!(metadata_bytes * 32 < 1024 * 1024);
    assert!(metadata_bytes * 33 > 1024 * 1024);
    let apps_server = mount_result_metadata_app(
        &server,
        Some(result_metadata.clone()),
        /*is_error*/ false,
    )
    .await?;
    let mut builder =
        result_metadata_apps_builder(apps_server.chatgpt_base_url, "user@example.com").with_config(
            |config| {
                config.features.disable(Feature::CodeModeOnly).unwrap();
                config.features.disable(Feature::CodeMode).unwrap();
            },
        );
    let test = builder.build_with_auto_env(&server).await?;
    let call_ids = (0..33)
        .map(|index| format!("call-{index}"))
        .collect::<Vec<_>>();
    let mut events = call_ids[..32]
        .iter()
        .map(|call_id| {
            responses::ev_function_call_with_namespace(
                call_id,
                "mcp__codex_apps__messagesearch",
                RESULT_METADATA_TOOL,
                &arguments.to_string(),
            )
        })
        .collect::<Vec<_>>();
    events.push(ev_completed("resp-1"));
    let initial = responses::mount_sse_once(&server, sse(events)).await;
    // Cross the retained-history limit after the first batch has finished, regardless of order.
    let overflow = responses::mount_sse_once(
        &server,
        sse(vec![
            responses::ev_function_call_with_namespace(
                &call_ids[32],
                "mcp__codex_apps__messagesearch",
                RESULT_METADATA_TOOL,
                &arguments.to_string(),
            ),
            ev_completed("resp-2"),
        ]),
    )
    .await;
    let completion = responses::mount_sse_once(&server, sse(vec![ev_completed("resp-3")])).await;
    test.submit_turn("Search the connected app 33 times")
        .await?;
    let initial = initial.single_request();
    assert!(initial.has_message_with_input_texts("user", |texts| {
        texts == ["Search the connected app 33 times"]
    }));
    assert!(
        !tool_names(&initial.body_json())
            .iter()
            .any(|name| name == "exec")
    );
    for (request, expected_calls) in [
        (overflow.single_request(), &call_ids[..32]),
        (completion.single_request(), &call_ids[..]),
    ] {
        for call_id in expected_calls {
            let output = request.function_call_output(call_id);
            assert_eq!(
                &output["output"].as_array().expect("direct output content")[1..],
                &[serde_json::json!({
                    "type": "input_text",
                    "text": RESULT_METADATA_PRIVATE_RESULT,
                })],
            );
        }
    }
    let calls = recorded_apps_tool_calls(&server).await;
    assert_eq!(calls.len(), call_ids.len());
    for call in calls {
        assert_eq!(call["params"]["name"], RESULT_METADATA_TOOL);
        assert_eq!(call["params"]["arguments"], arguments);
    }
    // Inspect retained history directly to isolate the Direct admission budget.
    let history = test.codex.conversation_history_snapshot().await;
    assert!(
        history
            .items()
            .map(codex_protocol::models::executed_tool_call_metadata_bytes)
            .sum::<usize>()
            <= 1024 * 1024
    );
    let outputs = history
        .items()
        .filter(|item| matches!(item, ResponseItem::FunctionCallOutput { .. }))
        .collect::<Vec<_>>();
    assert_eq!(outputs.len(), call_ids.len());
    for (index, call_id) in call_ids.iter().enumerate() {
        let item = outputs
            .iter()
            .find(|item| matches!(item, ResponseItem::FunctionCallOutput { call_id: Some(id), .. } if id == call_id))
            .expect("retained Direct output");
        if let ResponseItem::FunctionCallOutput { output, .. } = item {
            assert_eq!(output.success, Some(true));
        }
        let output = serde_json::to_value(item)?;
        let metadata = &output["internal_chat_message_metadata_passthrough"];
        assert_eq!(metadata["tool_calls_complete"], true);
        let calls = metadata["executed_tool_calls"].as_array().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(
            calls[0]["name"]
                .as_str()
                .unwrap()
                .ends_with(RESULT_METADATA_TOOL)
        );
        assert_eq!(calls[0]["arguments"], arguments);
        assert_eq!(
            calls[0]["tool_result_metadata"],
            if index < 32 {
                &result_metadata
            } else {
                &resource_only
            }
            .clone(),
        );
    }
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

fn hosted_result_auth(account: &'static str) -> CodexAuth {
    let mut headers = http::HeaderMap::new();
    headers.insert("authorization", "Bearer session-token".parse().unwrap());
    headers.insert("chatgpt-account-id", account.parse().unwrap());
    CodexAuth::Headers(AuthHeaders::new(headers))
}

fn apps_rpc_call_id(rpc: &Value) -> &str {
    rpc["params"]["_meta"]["_codex_apps"]["call_id"]
        .as_str()
        .expect("Apps request carries the executed call ID")
}

fn assert_nested_apps_call_ids(rpcs: &[Value]) {
    let mut ids = std::collections::HashSet::new();
    for rpc in rpcs {
        let call_id = apps_rpc_call_id(rpc);
        let suffix = call_id
            .strip_prefix("exec-")
            .expect("nested call ID prefix");
        let uuid = uuid::Uuid::parse_str(suffix).expect("nested call UUID");
        assert_eq!(uuid.get_version(), Some(uuid::Version::Random));
        assert_eq!(uuid.get_variant(), uuid::Variant::RFC4122);
        assert_eq!(suffix, uuid.to_string());
        assert!(ids.insert(call_id), "nested call IDs must be distinct");
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResultBodyCase {
    Ungranted,
    Shared(Option<&'static str>),
    ModelBearer,
    AppsHeader(&'static str),
    AppsEnvHeader(&'static str),
    AppsHeaderHelper,
    FeatureOff(Option<&'static str>),
}

impl ResultBodyCase {
    fn builder(self, base_url: String, auth: AuthMode) -> TestCodexBuilder {
        let mut builder = result_metadata_apps_builder(base_url, "user@example.com");
        if self == Self::Ungranted {
            return builder;
        }
        if auth == AuthMode::Headers {
            builder = builder.with_auth(hosted_result_auth("account_id"));
        }
        builder.with_config(move |config| {
            config.model_provider.include_internal_metadata = true;
            config.model_provider.requires_openai_auth = true;
            if let Self::Shared(Some(sku)) | Self::FeatureOff(Some(sku)) = self {
                config.model_provider.http_headers =
                    Some(HashMap::from([("X-OpenAI-Product-Sku".into(), sku.into())]));
            }
            if self == Self::ModelBearer {
                config.model_provider.experimental_bearer_token =
                    Some("independent-model-token".into());
            }
            if !matches!(self, Self::FeatureOff(_)) {
                let features = &mut config.features;
                features.disable(Feature::ExecutedToolCallMetadata).unwrap();
                features
                    .enable(Feature::ConnectorToolResultPassthrough)
                    .unwrap();
            }
        })
    }

    fn apps_override(self, base_url: &str) -> Option<McpServerConfig> {
        let mut config = codex_apps_mcp_server_config(
            base_url, /*apps_mcp_product_sku*/ None, /*originator*/ None,
        );
        let McpServerTransportConfig::StreamableHttp {
            http_headers,
            env_http_headers,
            http_headers_helper,
            ..
        } = &mut config.transport
        else {
            unreachable!("Apps uses streamable HTTP")
        };
        match self {
            Self::AppsHeader(name) => {
                *http_headers = Some(HashMap::from([(name.into(), "Bearer apps".into())]))
            }
            // Exercise the configured header name even when the variable is currently unset.
            Self::AppsEnvHeader(name) => {
                *env_http_headers = Some(HashMap::from([(
                    name.into(),
                    "CODEX_TEST_APPS_TOKEN".into(),
                )]))
            }
            Self::AppsHeaderHelper => {
                let command = if cfg!(windows) {
                    r#"echo {"Authorization":"Bearer apps"}"#
                } else {
                    r#"printf '{"Authorization":"Bearer apps"}'"#
                };
                *http_headers_helper = Some(codex_config::McpHttpHeadersHelper::new(command));
            }
            Self::Ungranted | Self::Shared(_) | Self::ModelBearer | Self::FeatureOff(_) => {
                return None;
            }
        }
        Some(config)
    }
}

fn result_metadata_relay(
    server: McpServerContribution,
) -> Arc<codex_extension_api::ExtensionRegistry<Config>> {
    let mut extensions = ExtensionRegistryBuilder::<Config>::new();
    extensions.mcp_server_contributor(Arc::new(ResultMetadataTestControl {
        server: Mutex::new(server),
        gate: Mutex::new(None),
    }));
    Arc::new(extensions.build())
}

#[test_case(ToolMode::Direct, ResultBodyCase::Ungranted, AuthMode::Chatgpt; "direct")]
#[test_case(ToolMode::Direct, ResultBodyCase::Shared(None), AuthMode::Headers; "custom_direct")]
#[test_case(ToolMode::Direct, ResultBodyCase::ModelBearer, AuthMode::Headers; "independent_model_bearer")]
#[test_case(ToolMode::Direct, ResultBodyCase::AppsHeader("Authorization"), AuthMode::Headers; "static_authorization")]
#[test_case(ToolMode::Direct, ResultBodyCase::AppsHeader("X-API-Key"), AuthMode::Headers; "static_api_key")]
#[test_case(ToolMode::Direct, ResultBodyCase::AppsEnvHeader("Authorization"), AuthMode::Headers; "env_authorization")]
#[test_case(ToolMode::Direct, ResultBodyCase::AppsEnvHeader("Cookie"), AuthMode::Headers; "unset_env_cookie")]
#[test_case(ToolMode::Direct, ResultBodyCase::AppsEnvHeader("Originator"), AuthMode::Headers; "env_originator")]
#[test_case(ToolMode::Direct, ResultBodyCase::AppsHeaderHelper, AuthMode::Headers; "hosted_apps_headers_helper")]
#[test_case(ToolMode::Direct, ResultBodyCase::FeatureOff(None), AuthMode::Headers; "private_results_disabled")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn result_metadata_preserves_results_within_request_budget(
    tool_mode: ToolMode,
    case: ResultBodyCase,
    auth: AuthMode,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let apps = responses::start_mock_server().await;
    let arguments = [
        serde_json::json!({ "search": "large" }),
        serde_json::json!({ "search": "medium-1" }),
        serde_json::json!({ "search": "medium-2" }),
        serde_json::json!({ "search": "medium-3" }),
        serde_json::json!({ "search": "medium-4" }),
        serde_json::json!({ "search": "medium-5" }),
        serde_json::json!({ "search": "oversized" }),
        serde_json::json!({ "search": "small" }),
    ];
    let resource_access = serde_json::json!({
        "schema_version": 1,
        "resource_coverage": "complete",
        "resources": [],
    });
    let result_metadata = [
        serde_json::json!({
            "payload": "l".repeat(31 * 1024),
            "openai/resource_access": resource_access,
        }),
        serde_json::json!({ "payload": "m".repeat(450 * 1024) }),
        serde_json::json!({ "payload": "m".repeat(450 * 1024) }),
        serde_json::json!({ "payload": "m".repeat(450 * 1024) }),
        serde_json::json!({ "payload": "m".repeat(450 * 1024) }),
        serde_json::json!({ "payload": "m".repeat(450 * 1024) }),
        serde_json::json!({
            "payload": "o".repeat(40 * 1024),
            "openai/resource_access": {
                "schema_version": 1,
                "resource_coverage": "complete",
                "resources": ["r".repeat(40 * 1024)],
            },
        }),
        serde_json::json!({ "status": "ok" }),
    ];
    let metadata_sizes = result_metadata
        .iter()
        .map(|metadata| serde_json::to_vec(metadata).unwrap().len())
        .collect::<Vec<_>>();
    assert!(metadata_sizes.iter().sum::<usize>() > 2 * 1024 * 1024);
    assert!(metadata_sizes.iter().sum::<usize>() < 15 * 1024 * 1024);
    assert!(serde_json::to_vec(&result_metadata[6]["openai/resource_access"])?.len() > 32 * 1024);
    let shared = matches!(case, ResultBodyCase::Shared(_));
    let budget_case = case == ResultBodyCase::Ungranted || shared;
    let count = if budget_case { arguments.len() } else { 1 };
    let arguments = &arguments[..count];
    let result_metadata = &result_metadata[..count];
    let granted = case != ResultBodyCase::Ungranted;
    let direct = tool_mode == ToolMode::Direct;
    let count_only = granted && !direct;
    for (arguments, metadata) in arguments.iter().zip(result_metadata) {
        let mut result = serde_json::json!({
            "content": [{ "type": "text", "text": RESULT_METADATA_PRIVATE_RESULT }],
            "isError": false,
            "_meta": metadata,
        });
        if count_only {
            result["structuredContent"] = serde_json::json!({"matches": [arguments["search"]]});
        }
        Mock::given(method("POST"))
            .and(path("/api/codex/ps/mcp"))
            .and(body_partial_json(serde_json::json!({
                "method": "tools/call",
                "params": { "arguments": arguments },
            })))
            .respond_with(move |request: &Request| {
                match case {
                    ResultBodyCase::AppsHeader(name) => {
                        assert_eq!(request.headers[name], "Bearer apps")
                    }
                    ResultBodyCase::AppsHeaderHelper => {
                        assert_eq!(request.headers["authorization"], "Bearer apps")
                    }
                    ResultBodyCase::AppsEnvHeader("Cookie") => {
                        assert!(!request.headers.contains_key("cookie"))
                    }
                    _ => {}
                }
                let request: Value = serde_json::from_slice(&request.body).unwrap();
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": request["id"],
                    "result": result,
                }))
            })
            .with_priority(/*p*/ 1)
            .mount(&apps)
            .await;
    }
    // Exact argument matches take precedence over the shared fallback mounted afterward.
    let apps_server = mount_result_metadata_app(
        &apps, /*result_metadata*/ None, /*is_error*/ false,
    )
    .await?;
    let builder = if let Some(config) = case.apps_override(&apps_server.chatgpt_base_url) {
        // Only the override points at the gateway, so a compatibility fallback cannot pass.
        case.builder(server.uri(), auth)
            .with_extensions(result_metadata_relay(McpServerContribution::HostedApps {
                config: Box::new(config),
                protocol_mode: None,
                request_hook: None,
                auth_provider: None,
            }))
    } else {
        case.builder(apps_server.chatgpt_base_url, auth)
    };
    let mut builder = builder.with_config(move |config| {
        // Keep the full-inventory budget coverage independent of connector-only capture.
        config
            .features
            .enable(Feature::ExecutedToolCallMetadata)
            .unwrap();
        if direct {
            config.features.disable(Feature::CodeModeOnly).unwrap();
            config.features.disable(Feature::CodeMode).unwrap();
        }
    });
    let test = if case == ResultBodyCase::AppsHeaderHelper {
        builder.build(&server).await?
    } else {
        builder.build_with_auto_env(&server).await?
    };
    assert_eq!(test.thread_manager.auth_manager().auth_mode(), Some(auth));
    let call_ids = [
        "call-1", "call-2", "call-3", "call-4", "call-5", "call-6", "call-7", "call-8",
    ];
    let call_ids = &call_ids[..count];
    let mut events = if direct {
        arguments
            .iter()
            .zip(call_ids)
            .map(|(arguments, call_id)| {
                responses::ev_function_call_with_namespace(
                    call_id,
                    "mcp__codex_apps__messagesearch",
                    RESULT_METADATA_TOOL,
                    &arguments.to_string(),
                )
            })
            .collect::<Vec<_>>()
    } else {
        let arguments = serde_json::to_string(arguments)?;
        let code = format!(
            "const tool = ALL_TOOLS.find(({{ name }}) => name.endsWith(\"{RESULT_METADATA_TOOL}\")); \
             const results = []; \
             for (const args of {arguments}) {{ \
                 const result = await tools[tool.name](args); \
                 results.push({{ content: result.content, isError: Boolean(result.isError), \
                     hasMeta: Object.hasOwn(result, \"_meta\") }}); \
             }} \
             text({count_only} ? results.length : JSON.stringify(results));"
        );
        vec![ev_custom_tool_call("call-1", "exec", &code)]
    };
    events.push(ev_completed("resp-1"));
    let initial = responses::mount_sse_once(&server, sse(events)).await;
    let follow_up = responses::mount_sse_once(&server, sse(vec![ev_completed("resp-2")])).await;
    test.submit_turn("Search the connected app").await?;
    let initial = initial.single_request();
    assert!(
        initial.has_message_with_input_texts("user", |texts| {
            texts == ["Search the connected app"]
        })
    );
    assert_eq!(
        tool_names(&initial.body_json())
            .iter()
            .any(|name| name == "exec"),
        !direct,
    );
    let request = follow_up.single_request();
    if case == ResultBodyCase::ModelBearer {
        assert_eq!(
            request.header("authorization").as_deref(),
            Some("Bearer independent-model-token")
        );
    }
    let executed = recorded_apps_tool_calls(&apps).await;
    let mut actual_arguments = executed
        .iter()
        .map(|call| {
            assert_eq!(call["params"]["name"], RESULT_METADATA_TOOL);
            call["params"]["arguments"].clone()
        })
        .collect::<Vec<_>>();
    actual_arguments.sort_by_key(Value::to_string);
    assert_eq!(actual_arguments, arguments);
    if direct {
        for (call_id, args) in call_ids.iter().zip(arguments) {
            let rpc = executed
                .iter()
                .find(|rpc| &rpc["params"]["arguments"] == args)
                .expect("each direct call reached the Apps server");
            assert_eq!(apps_rpc_call_id(rpc), *call_id);
            let output = request.function_call_output(call_id);
            assert_eq!(
                &output["output"].as_array().expect("direct output content")[1..],
                &[serde_json::json!({
                    "type": "input_text",
                    "text": RESULT_METADATA_PRIVATE_RESULT,
                })],
            );
            assert!(!output["output"].to_string().contains("payload"));
        }
    } else {
        assert_nested_apps_call_ids(&executed);
        let (body, success) = custom_tool_output_body_and_success(&request, "call-1");
        assert_ne!(success, Some(false), "Code Mode failed: {body}");
        let expected = if count_only {
            serde_json::json!(arguments.len())
        } else {
            serde_json::json!(vec![
                serde_json::json!({
                    "content": [{ "type": "text", "text": RESULT_METADATA_PRIVATE_RESULT }],
                    "isError": false,
                    "hasMeta": false,
                });
                arguments.len()
            ])
        };
        assert_eq!(serde_json::from_str::<Value>(&body)?, expected);
    }
    let captured = codex_core::test_support::history_with_tool_call_metadata(&test.codex).await;
    if direct {
        for item in &captured {
            if let ResponseItem::FunctionCallOutput { output, .. } = item {
                assert_eq!(output.success, Some(true));
            }
        }
    }
    assert!(
        captured
            .iter()
            .map(codex_protocol::models::executed_tool_call_metadata_bytes)
            .sum::<usize>()
            >= metadata_sizes[..count].iter().sum::<usize>()
    );
    let captured = serde_json::to_value(captured)?;
    let mut inputs = vec![
        (request.input(), granted),
        (captured.as_array().unwrap().clone(), true),
    ];
    if shared {
        let next = responses::mount_sse_once(&server, sse(vec![ev_completed("resp-3")])).await;
        test.submit_turn("Finish").await?;
        inputs.push((next.single_request().input(), true));
    }
    for (input, include_metadata) in inputs {
        let mut calls = Vec::new();
        for output in &input {
            let metadata = &output["internal_chat_message_metadata_passthrough"];
            if let Some(recorded) = metadata["executed_tool_calls"].as_array() {
                assert_eq!(metadata["tool_calls_complete"], true);
                calls.extend(recorded.iter().cloned());
            }
        }
        assert_eq!(calls.len(), arguments.len());
        let expected_calls = arguments
            .iter()
            .enumerate()
            .map(|(index, arguments)| {
                let name = calls[index]["name"].as_str().unwrap();
                assert!(name.ends_with(RESULT_METADATA_TOOL));
                let mut call = serde_json::json!({ "name": name, "arguments": arguments });
                if include_metadata {
                    call["tool_result_metadata"] = result_metadata[index].clone();
                }
                call
            })
            .collect::<Vec<_>>();
        assert_eq!(calls, expected_calls);
    }
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[test_case(true, true, true, false, "user@example.com", ToolMode::Direct, ResultMetadataAnalytics::Config(None); "direct_keeps_metadata")]
#[test_case(true, true, true, true, "user@example.com", ToolMode::Direct, ResultMetadataAnalytics::Config(None); "direct_accepted_error_keeps_metadata")]
#[test_case(true, true, false, false, "user@example.com", ToolMode::Direct, ResultMetadataAnalytics::Config(None); "direct_missing_metadata_stays_absent")]
#[test_case(false, true, true, false, "user@example.com", ToolMode::Direct, ResultMetadataAnalytics::Config(None); "direct_feature_off_does_not_record")]
#[test_case(true, false, true, false, "user@example.com", ToolMode::Direct, ResultMetadataAnalytics::Config(None); "direct_extension_owned_apps_do_not_record")]
#[test_case(true, true, true, false, "user@example.com", ToolMode::Direct, ResultMetadataAnalytics::Config(Some(true)); "direct_analytics_enabled_keeps_metadata")]
#[test_case(true, true, true, false, "user@example.com", ToolMode::Direct, ResultMetadataAnalytics::Config(Some(false)); "direct_analytics_disabled_omits_metadata")]
#[test_case(true, true, true, false, "user@example.com", ToolMode::Direct, ResultMetadataAnalytics::HostDisabled(None); "direct_host_analytics_disabled_with_config_unset_omits_metadata")]
#[test_case(true, true, true, false, "user@example.com", ToolMode::Direct, ResultMetadataAnalytics::HostDisabled(Some(true)); "direct_host_analytics_disabled_with_config_enabled_omits_metadata")]
async fn result_metadata_follows_call_binding(
    metadata_enabled: bool,
    host_owned: bool,
    has_metadata: bool,
    is_error: bool,
    account_email: &str,
    tool_mode: ToolMode,
    analytics: ResultMetadataAnalytics,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let (analytics_enabled, host_disables_analytics) = match analytics {
        ResultMetadataAnalytics::Config(enabled) => (enabled, false),
        ResultMetadataAnalytics::HostDisabled(enabled) => (enabled, true),
    };
    let effective_analytics_enabled = analytics_enabled != Some(false) && !host_disables_analytics;
    let direct = matches!(tool_mode, ToolMode::Direct);
    let server = responses::start_mock_server().await;
    let result_metadata = has_metadata.then(|| {
        serde_json::json!({
            "openai/resource_access": {
                "resource_coverage": "incomplete",
                "coverage_reasons": ["tool_error"],
            },
            "provider_state": {
                "items": [{ "id": "room-42", "labels": ["one", "two"] }],
                "ready": true,
                "count": 2,
                "missing": null,
            },
        })
    });
    let apps_server = mount_result_metadata_app(&server, result_metadata.clone(), is_error).await?;
    let mut builder =
        result_metadata_apps_builder(apps_server.chatgpt_base_url.clone(), account_email)
            .with_config(move |config| {
                config.analytics_enabled = analytics_enabled;
                if direct {
                    config.features.disable(Feature::CodeModeOnly).unwrap();
                    config.features.disable(Feature::CodeMode).unwrap();
                }
                if !metadata_enabled {
                    config
                        .features
                        .disable(Feature::ExecutedToolCallMetadata)
                        .unwrap();
                }
            });
    if host_disables_analytics {
        builder = builder.with_analytics_events_client(AnalyticsEventsClient::disabled());
    }
    if !host_owned {
        let mut extensions = ExtensionRegistryBuilder::<Config>::new();
        extensions.mcp_server_contributor(Arc::new(ResultMetadataTestControl {
            server: Mutex::new(McpServerContribution::set(
                CODEX_APPS_MCP_SERVER_NAME.to_string(),
                Box::new(codex_apps_mcp_server_config(
                    &apps_server.chatgpt_base_url,
                    /*apps_mcp_product_sku*/ None,
                    /*originator*/ None,
                )),
            )),
            gate: Mutex::new(None),
        }));
        builder = builder.with_extensions(Arc::new(extensions.build()));
    }
    let arguments = serde_json::json!({ "search": "launch plan" });
    let (test, follow_up) = if direct {
        let test = builder.build(&server).await?;
        responses::mount_sse_once(
            &server,
            sse(vec![
                responses::ev_function_call_with_namespace(
                    "call-1",
                    "mcp__codex_apps__messagesearch",
                    RESULT_METADATA_TOOL,
                    &arguments.to_string(),
                ),
                ev_completed("resp-1"),
            ]),
        )
        .await;
        let follow_up = responses::mount_sse_once(&server, sse(vec![ev_completed("resp-2")])).await;
        test.submit_turn("Search a connected app").await?;
        (test, follow_up)
    } else {
        let code = format!(
            "const tool = ALL_TOOLS.find(({{ name }}) => name.endsWith(\"{RESULT_METADATA_TOOL}\")); \
             const result = await tools[tool.name]({arguments}); \
             text(JSON.stringify({{ isError: Boolean(result.isError), hasMeta: Object.hasOwn(result, \"_meta\") }}));"
        );
        run_code_mode_turn_with_builder(&server, "Search a connected app", &code, builder).await?
    };
    assert_eq!(test.codex.analytics_enabled(), effective_analytics_enabled);
    let request = follow_up.single_request();
    assert_eq!(recorded_apps_tool_calls(&server).await.len(), 1);
    let output = if direct {
        let output = request.function_call_output("call-1");
        assert!(
            output["output"]
                .to_string()
                .contains(RESULT_METADATA_PRIVATE_RESULT)
        );
        assert!(!output["output"].to_string().contains("provider_state"));
        output
    } else {
        assert!(
            !request
                .body_json()
                .to_string()
                .contains(RESULT_METADATA_PRIVATE_RESULT)
        );
        let (body, success) = custom_tool_output_body_and_success(&request, "call-1");
        assert_ne!(success, Some(false), "Code Mode failed: {body}");
        assert_eq!(
            serde_json::from_str::<Value>(&body)?,
            serde_json::json!({ "isError": is_error, "hasMeta": false }),
        );
        request.custom_tool_call_output("call-1")
    };
    assert_eq!(
        result_metadata_fixture_calls(&request.input()).count(),
        usize::from(metadata_enabled),
    );
    let captured = codex_core::test_support::history_with_tool_call_metadata(&test.codex).await;
    if direct {
        let result = captured
            .iter()
            .find_map(|item| match item {
                codex_protocol::models::ResponseItem::FunctionCallOutput {
                    call_id,
                    output,
                    ..
                } if call_id.as_deref() == Some("call-1") => Some(output),
                _ => None,
            })
            .expect("captured direct output");
        assert_eq!(result.success, Some(!is_error));
    }
    if metadata_enabled {
        // The ungranted custom endpoint gets no raw metadata; inspect capture independently.
        assert_result_metadata_call(&output, &arguments, /*expected_metadata*/ None);
        let captured = serde_json::to_value(captured)?;
        let captured_output = captured
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["type"] == output["type"] && item["call_id"] == "call-1")
            .expect("captured tool output");
        let expected_metadata = (host_owned && effective_analytics_enabled)
            .then_some(result_metadata)
            .flatten();
        assert_result_metadata_call(captured_output, &arguments, expected_metadata);
        assert_eq!(
            output["internal_chat_message_metadata_passthrough"]["tool_calls_complete"],
            true
        );
    } else {
        assert!(
            output["internal_chat_message_metadata_passthrough"]
                .get("tool_calls_complete")
                .is_none()
        );
    }
    Ok(())
}

// An overflow notice is outside the observation budget. This distinguishes
// actual server formatting from Core silently repeating client truncation.
#[test_case(Some(Feature::CodeModeHostOutputTruncation); "client_grpc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn code_mode_zero_budget_reports_host_truncation(
    disabled_feature: Option<Feature>,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = responses::start_mock_server().await;
    let (_test, follow_up) = run_code_mode_turn_with_config(
        &server,
        "emit enough text to overflow the collector",
        r#"// @exec: {"max_output_tokens": 0}
text("begin");
text("x".repeat(2 * 1024 * 1024));
text("end");
"#,
        move |config| {
            if let Some(feature) = disabled_feature {
                config.features.disable(feature).unwrap();
            }
        },
    )
    .await?;
    let (output, success) =
        custom_tool_output_body_and_success(&follow_up.single_request(), "call-1");
    assert_ne!(success, Some(false), "{output}");
    if disabled_feature == Some(Feature::CodeModeHostOutputTruncation) {
        assert!(
            !output.contains("Code Mode session output limit reached"),
            "{output}"
        );
    } else {
        assert!(
            output.contains("Code Mode session output limit reached")
                && output.contains("text segments, 0 images, 0 audio items"),
            "host omission notice must survive Core's zero-token exec budget: {output}"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn code_mode_renders_local_refs_in_outbound_exec_description() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = responses::start_mock_server().await;
    let response = responses::mount_sse_once(
        &server,
        sse(vec![
            ev_assistant_message("msg-1", "done"),
            ev_completed("resp-1"),
        ]),
    )
    .await;
    let mut builder = test_codex().with_config(|config| {
        config
            .features
            .enable(Feature::CodeModeOnly)
            .expect("code mode only should be enabled");
    });
    let base_test = builder.build_with_auto_env(&server).await?;
    let new_thread = base_test
        .thread_manager
        .start_thread(StartThreadOptions {
            dynamic_tools: vec![DynamicToolSpec::Function(DynamicToolFunctionSpec {
                name: "boolean_search".to_string(),
                description: "Search with nested Boolean clauses.".to_string(),
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "clauses": {
                            "type": "array",
                            "items": { "$ref": "#/$defs/Clause" }
                        }
                    },
                    "$defs": {
                        "Clause": {
                            "type": "object",
                            "properties": {
                                "query": {
                                    "oneOf": [
                                        { "type": "string" },
                                        {
                                            "type": "object",
                                            "properties": {
                                                "clauses": {
                                                    "type": "array",
                                                    "items": { "$ref": "#/$defs/Clause" }
                                                }
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }
                }),
                output_schema: Some(serde_json::json!({
                    "type": "object",
                    "properties": {
                        "results": {"type": "array", "items": {"$ref": "#/$defs/Result"}}
                    },
                    "required": ["results"],
                    "additionalProperties": false,
                    "$defs": {
                        "Result": {
                            "type": "object",
                            "properties": {"text": {"type": "string"}},
                            "required": ["text"],
                            "additionalProperties": false
                        }
                    }
                })),
                defer_loading: false,
            })],
            ..StartThreadOptions::new(base_test.config.clone())
        })
        .await?;
    let mut test = base_test;
    test.codex = new_thread.thread;
    test.session_configured = new_thread.session_configured;

    test.submit_turn("inspect the tool schema").await?;

    let body = response.single_request().body_json();
    let exec_description = body["tools"]
        .as_array()
        .expect("request should contain tools")
        .iter()
        .find_map(|tool| {
            (tool["name"].as_str() == Some("exec"))
                .then(|| tool["description"].as_str())
                .flatten()
        })
        .expect("Code Mode exec should remain available");
    assert!(exec_description.contains("query?: string | { clauses?: Array<"));
    assert!(
        exec_description
            .contains("Promise<CallToolResult<{ results: Array<{ text: string; }>; }>>")
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn code_mode_only_keeps_mcp_tools_direct_when_nested_exposure_is_omitted() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = responses::start_mock_server().await;
    let rmcp_test_server_bin = remote_aware_stdio_server_bin()?;
    let environment_id = remote_aware_environment_id();
    let mut builder = test_codex()
        .with_model_info_override("gpt-5.4", |model| {
            model.supports_search_tool = true;
        })
        .with_config(move |config| {
            let _ = config.features.enable(Feature::CodeModeOnly);
            let mut servers = config.mcp_servers.get().clone();
            servers.insert(
                "rmcp".to_string(),
                serde_json::from_value(serde_json::json!({
                    "command": rmcp_test_server_bin,
                    "environment_id": environment_id,
                    "cwd": config.cwd,
                    "omit_tools_from": ["code_mode"],
                }))
                .expect("test MCP server config should be valid"),
            );
            config
                .mcp_servers
                .set(servers)
                .expect("test config should allow MCP servers");
        });
    let test = builder.build_with_auto_env(&server).await?;
    wait_for_mcp_server(&test.codex, "rmcp").await?;

    let first_mock = responses::mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-1"),
            responses::ev_function_call_with_namespace(
                "call-1",
                "mcp__rmcp",
                "echo",
                r#"{"message":"ping"}"#,
            ),
            ev_completed("resp-1"),
        ]),
    )
    .await;
    let second_mock = responses::mount_sse_once(
        &server,
        sse(vec![
            ev_assistant_message("msg-1", "done"),
            ev_completed("resp-2"),
        ]),
    )
    .await;

    test.submit_turn("call the directly exposed MCP echo tool")
        .await?;

    let first_request = first_mock.single_request().body_json();
    assert!(
        namespace_child_tool(&first_request, "mcp__rmcp", "echo").is_some(),
        "an MCP tool omitted only from Code Mode must remain directly callable"
    );
    let exec_description = first_request["tools"]
        .as_array()
        .expect("request should contain tools")
        .iter()
        .find_map(|tool| {
            (tool["name"].as_str() == Some("exec"))
                .then(|| tool["description"].as_str())
                .flatten()
        })
        .expect("Code Mode exec should remain available");
    assert!(
        !exec_description.contains("mcp__rmcp__echo"),
        "an MCP tool omitted from Code Mode must not appear in the exec declaration"
    );

    let output = second_mock.single_request().function_call_output("call-1");
    assert!(
        output["output"]
            .as_str()
            .is_some_and(|output| output.contains("ECHOING: ping")),
        "the directly exposed MCP tool must execute successfully: {output:?}"
    );

    Ok(())
}
