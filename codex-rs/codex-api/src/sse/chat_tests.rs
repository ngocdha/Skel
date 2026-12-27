use super::*;
use bytes::Bytes;
use futures::stream;
use serde_json::json;

fn response(body: &[u8], width: usize) -> StreamResponse {
    let chunks = body
        .chunks(width)
        .map(|part| Ok(Bytes::copy_from_slice(part)))
        .collect::<Vec<_>>();
    StreamResponse {
        status: http::StatusCode::OK,
        headers: Default::default(),
        bytes: Box::pin(stream::iter(chunks)),
    }
}

fn event(delta: Value, finish: Option<&str>) -> String {
    let chunk = json!({"choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
    format!("data: {chunk}\r\n\r\n")
}

const DONE: &str = "data: [DONE]\r\n\r\n";

#[tokio::test]
async fn split_utf8_text_and_usage_complete_once() {
    let text = event(
        json!({"role":"assistant","content":"héllo 🦀"}),
        Some("stop"),
    );
    let usage = json!({"choices":[], "usage":{
        "prompt_tokens":8,"completion_tokens":5,"total_tokens":13,
        "prompt_tokens_details":{"cached_tokens":3},
        "completion_tokens_details":{"reasoning_tokens":2}
    }});
    let body = format!(": ping\r\n\r\n{text}data: {usage}\n\n{DONE}");
    for width in [1, 2, 7, body.len()] {
        let stream = spawn_stream(
            response(body.as_bytes(), width),
            Duration::from_secs(2),
            |calls, _| {
                assert!(calls.is_empty());
                Ok(vec![])
            },
        );
        let events = stream.collect::<Vec<_>>().await;
        assert!(
            matches!(events.as_slice(), [
            Ok(ResponseEvent::Created { .. }),
            Ok(ResponseEvent::OutputItemAdded(_)),
            Ok(ResponseEvent::OutputTextDelta(s)),
            Ok(ResponseEvent::OutputItemDone(_)),
            Ok(ResponseEvent::Completed { token_usage: Some(u), response_id, .. })
        ] if s == "héllo 🦀" && !response_id.is_empty() && u.total_tokens == 13
            && u.input_tokens == 8 && u.output_tokens == 5 && u.cached_input_tokens == 3
            && u.reasoning_output_tokens == 2),
            "{events:?}"
        );
    }
}

#[tokio::test]
async fn interleaved_arguments_are_ordered_by_index() {
    let first = event(
        json!({"tool_calls":[
            {"index":1,"id":"b","type":"function","function":{"name":"two","arguments":"{\"n\":"}},
            {"index":0,"id":"a","function":{"name":"one","arguments":"{\"a\":"}}
        ]}),
        None,
    );
    let last = event(
        json!({"tool_calls":[
            {"index":0,"function":{"name":"","arguments":"1}"}},
            {"index":1,"function":{"arguments":"2}"}}
        ]}),
        Some("tool_calls"),
    );
    let body = format!("{first}{last}{DONE}");
    let stream = spawn_stream(
        response(body.as_bytes(), 1),
        Duration::from_secs(2),
        |calls, _| {
            assert_eq!(calls.len(), 2);
            assert_eq!(calls[0].id, "a");
            assert_eq!(calls[0].function.name, "one");
            assert_eq!(calls[0].function.arguments, "{\"a\":1}");
            assert_eq!(calls[1].id, "b");
            assert_eq!(calls[1].function.arguments, "{\"n\":2}");
            Ok(vec![])
        },
    );
    let events = stream.collect::<Vec<_>>().await;
    assert!(
        matches!(
            events.as_slice(),
            [
                Ok(ResponseEvent::Created { .. }),
                Ok(ResponseEvent::Completed {
                    token_usage: None,
                    ..
                })
            ]
        ),
        "{events:?}"
    );
}

async fn assert_reasoning_content_rejected(value: Value) {
    let reasoning = event(
        json!({"role":"assistant","content":null,"reasoning_content":value}),
        None,
    );
    let calls = event(
        json!({"tool_calls":[
            {"index":0,"id":"a","type":"function","function":{"name":"one","arguments":"{}"}}
        ]}),
        Some("tool_calls"),
    );
    let body = format!("{reasoning}{calls}{DONE}");
    let events = spawn_stream(
        response(body.as_bytes(), 7),
        Duration::from_secs(2),
        |_, _| panic!("unsupported reasoning reached batch validation"),
    )
    .collect::<Vec<_>>()
    .await;
    assert!(
        matches!(events.as_slice(), [Err(ApiError::ResponseIncomplete(error))]
            if error.reason == "Chat Completions: malformed or unsupported chunk"),
        "{events:?}"
    );
}

#[tokio::test]
async fn reasoning_content_before_tool_calls_is_rejected_until_supported() {
    assert_reasoning_content_rejected(json!("Checking the available tools.")).await;
}

#[tokio::test]
async fn null_reasoning_content_is_rejected_until_supported() {
    assert_reasoning_content_rejected(Value::Null).await;
}

#[tokio::test]
async fn ten_interleaved_calls_are_released_once_in_index_order_after_done() {
    let mut body = String::new();
    for i in [6, 3, 0, 9, 4, 2, 8, 7, 5, 1] {
        body += &event(
            json!({"tool_calls":[{
                "index":i, "id":format!("call_{i}"), "type":"function",
                "function":{"name":"read","arguments":format!("{{\"path\":\"file_{i}")}
            }]}),
            None,
        );
    }
    for i in [5, 1, 7, 9, 0, 6, 4, 8, 2, 3] {
        body += &event(
            json!({"tool_calls":[{
                "index":i, "function":{"arguments":format!("_{i}\"}}")}
            }]}),
            None,
        );
    }
    body += &event(json!({}), Some("tool_calls"));

    // A finish reason alone must not release even a fully assembled batch.
    let incomplete = spawn_stream(
        response(body.as_bytes(), 13),
        Duration::from_secs(2),
        |_, _| panic!("released tool calls before [DONE]"),
    )
    .collect::<Vec<_>>()
    .await;
    assert!(matches!(
        incomplete.as_slice(),
        [Ok(ResponseEvent::Created { .. }), Err(ApiError::ResponseIncomplete(error))]
            if error.reason.ends_with("EOF before [DONE]")
    ));

    body += DONE;
    let mut events = spawn_stream(
        response(body.as_bytes(), 13),
        Duration::from_secs(2),
        |calls, _| {
            assert_eq!(calls.len(), 10);
            Ok(calls
                .into_iter()
                .map(|call| ResponseItem::FunctionCall {
                    id: None,
                    status: None,
                    call_id: call.id,
                    name: call.function.name,
                    arguments: call.function.arguments,
                    namespace: None,
                    encrypted_content: None,
                    encrypted_function_args: None,
                    internal_chat_message_metadata_passthrough: None,
                })
                .collect())
        },
    );
    assert!(matches!(
        events.next().await,
        Some(Ok(ResponseEvent::Created { .. }))
    ));
    for i in 0..10 {
        let Some(Ok(ResponseEvent::OutputItemAdded(item))) = events.next().await else {
            panic!("missing call {i}");
        };
        assert!(
            matches!(&item, ResponseItem::FunctionCall { call_id, name, arguments, .. }
            if call_id == &format!("call_{i}") && name == "read"
                && arguments == &format!(r#"{{"path":"file_{i}_{i}"}}"#))
        );
        assert!(
            matches!(events.next().await, Some(Ok(ResponseEvent::OutputItemDone(done))) if done == item)
        );
    }
    assert!(matches!(
        events.next().await,
        Some(Ok(ResponseEvent::Completed { .. }))
    ));
    assert!(events.next().await.is_none());
}

#[tokio::test]
async fn malformed_or_unfinished_input_never_releases_a_batch() {
    let call = json!({"index":0,"id":"a","function":{"name":"one","arguments":"{}"}});
    let delta = json!({"tool_calls":[call.clone()]});
    let finish = event(delta.clone(), Some("tool_calls"));
    let start = event(delta.clone(), None);
    let stop = event(json!({"content":"ok"}), Some("stop"));
    let mut duplicate = call.clone();
    duplicate["index"] = json!(1);
    let mut missing = call.clone();
    missing.as_object_mut().unwrap().remove("id");
    for body in [
        DONE.to_string(),
        finish.clone(),
        format!("{start}{DONE}"),
        format!("{finish}{stop}{DONE}"),
        format!("{start}{stop}{DONE}"),
        format!(
            "{start}data: {{\"error\":{{\"code\":\"context_length_exceeded\"}},\"choices\":[{{\"index\":0,\"finish_reason\":\"tool_calls\"}}]}}\n\n{DONE}"
        ),
        format!(
            "{start}data: {{\"choices\":[{{\"index\":0,\"message\":{{\"refusal\":\"no\"}},\"finish_reason\":\"tool_calls\"}}]}}\n\n{DONE}"
        ),
        format!("{stop}data: bad\n\n{DONE}"),
        format!("data: {{\"choices\":[{{\"index\":1}}]}}\n\n{stop}{DONE}"),
        format!("data: {{\"choices\":[{{\"index\":0}},{{\"index\":1}}]}}\n\n{stop}{DONE}"),
        format!(
            "{}{DONE}",
            event(json!({"tool_calls":[missing]}), Some("tool_calls"))
        ),
        format!(
            "{}{DONE}",
            event(json!({"tool_calls":[call, duplicate]}), Some("tool_calls"))
        ),
        format!(
            "{start}{}{DONE}",
            event(
                json!({"tool_calls":[{"index":0,"id":"b"}]}),
                Some("tool_calls")
            )
        ),
        format!(
            "{}{DONE}",
            event(json!({"refusal":"no","content":"bad"}), Some("stop"))
        ),
        format!("{}{DONE}", event(delta.clone(), Some("length"))),
        format!("{}{DONE}", event(delta, Some("content_filter"))),
        format!("data: {}", "x".repeat(MAX_EVENT)),
    ] {
        let events = spawn_stream(
            response(body.as_bytes(), 47),
            Duration::from_secs(2),
            |_, _| panic!("invalid stream reached batch validation"),
        )
        .collect::<Vec<_>>()
        .await;
        assert!(
            matches!(
                events.last(),
                Some(Err(
                    ApiError::ResponseIncomplete(_) | ApiError::ContentFilter
                ))
            ),
            "{events:?}"
        );
        assert!(!events.iter().any(|e| matches!(
            e,
            Ok(ResponseEvent::OutputItemDone(_) | ResponseEvent::Completed { .. })
        )));
    }
}

#[test]
fn context_error_only_allows_recovery_before_output() {
    let error = r#"{"error":{"code":"context_length_exceeded"}}"#;
    let mut answer = Answer::default();
    assert!(matches!(
        answer.push(error),
        Err(ApiError::ContextWindowExceeded)
    ));
    answer
        .push(r#"{"choices":[{"index":0,"delta":{"content":"partial"}}]}"#)
        .unwrap();
    assert!(matches!(
        answer.push(error),
        Err(ApiError::ResponseIncomplete(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn silent_stream_times_out() {
    let mut pending = response(b"", 1);
    pending.bytes = Box::pin(stream::pending());
    let mut events = spawn_stream(pending, Duration::from_secs(1), |_, _| unreachable!());
    assert!(matches!(
        events.next().await,
        Some(Err(ApiError::ResponseIncomplete(_)))
    ));
    assert!(events.next().await.is_none());
}

#[test]
fn enforce_argument_and_call_limits_before_completion() {
    let mut answer = Answer::default();
    let excessive_index =
        json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":MAX_CALLS}]}}]});
    assert!(answer.push(&excessive_index.to_string()).is_err());
    let fragment = json!({"choices":[{"index":0,"delta":{"tool_calls":[{
        "index":0, "function":{"arguments":"x".repeat(MAX_ARGUMENTS / 4)}
    }]}}]})
    .to_string();
    for _ in 0..4 {
        answer.push(&fragment).unwrap();
    }
    assert!(answer.push(&fragment).is_err());
}

#[test]
fn a_spent_balance_before_any_output_is_a_quota_error() {
    let quota = |error: &Value| {
        let told = Answer::default().push(&json!({ "error": error }).to_string());
        matches!(told, Err(ApiError::QuotaExceeded))
    };
    for error in [
        json!({"message":"Insufficient balance, please recharge","code":429}),
        json!({"message":"m","type":"exceeded_current_quota_error","code":429}),
        json!({"message":"You exceeded your current quota, please check your plan and billing details. For more information on this error, read the docs: https://platform.openai.com/docs/guides/error-codes/api-errors.","code":"quota_exceeded"}),
    ] {
        assert!(quota(&error), "{error}");
    }
    for error in [
        json!({"message":"Quota exceeded for requests per minute","code":"quota_exceeded"}),
        json!({"message":"You exceeded your current quota, please check your plan and billing details.","code":"Throttling.AllocationQuota"}),
        json!({"message":"Rate limit reached. Add credit at /account/billing","code":429}),
    ] {
        assert!(!quota(&error), "{error}");
    }
}

#[test]
fn malformed_counts_and_conflicting_response_ids_are_terminal() {
    let finish = json!({"id":"answer","choices":[{"index":0,"delta":{"content":"text"},"finish_reason":"stop"}]});
    for usage in [
        json!({"prompt_tokens":2,"completion_tokens":3,"total_tokens":6}),
        json!({"prompt_tokens":2,"completion_tokens":3,"total_tokens":5,"prompt_tokens_details":{"cached_tokens":3}}),
        json!({"prompt_tokens":2,"completion_tokens":3,"total_tokens":5,"completion_tokens_details":{"reasoning_tokens":4}}),
    ] {
        let mut answer = Answer::default();
        answer.push(&finish.to_string()).unwrap();
        assert!(
            answer
                .push(&json!({"choices":[],"usage":usage}).to_string())
                .is_err()
        );
    }
    let mut answer = Answer::default();
    answer.push(&finish.to_string()).unwrap();
    assert!(answer.push(&json!({"id":"other","choices":[],"usage":{"prompt_tokens":2,"completion_tokens":3,"total_tokens":5}}).to_string()).is_err());
}

fn usage_chunk(id: Option<&str>) -> String {
    let mut chunk = json!({"choices":[], "usage":{
        "prompt_tokens":8,"completion_tokens":5,"total_tokens":13
    }});
    if let Some(id) = id {
        chunk["id"] = json!(id);
    }
    format!("data: {chunk}\n\n")
}

async fn final_error(body: &str) -> Vec<Result<ResponseEvent, ApiError>> {
    let mut events = Vec::new();
    for width in [1, 7, body.len()] {
        events = spawn_stream(
            response(body.as_bytes(), width),
            Duration::from_secs(2),
            |_, _| panic!("a cut-off stream reached batch validation"),
        )
        .collect::<Vec<_>>()
        .await;
        assert!(
            !events.iter().any(|e| matches!(
                e,
                Ok(ResponseEvent::OutputItemDone(_) | ResponseEvent::Completed { .. })
            )),
            "{events:?}"
        );
    }
    events
}

#[tokio::test]
async fn length_finish_reports_the_usage_that_follows() {
    let finish = json!({"id":"chatcmpl-1","choices":[{"index":0,
        "delta":{"content":"partial"},"finish_reason":"length"}]});
    let body = format!(
        "data: {finish}\n\n{}{DONE}",
        usage_chunk(Some("chatcmpl-1"))
    );
    let events = final_error(&body).await;
    assert!(
        matches!(events.last(), Some(Err(ApiError::ResponseIncomplete(error)))
            if error.reason == "Chat Completions: length"
                && error.response_id.as_deref() == Some("chatcmpl-1")
                && error.token_usage.as_ref().is_some_and(|u| u.total_tokens == 13
                    && u.input_tokens == 8 && u.output_tokens == 5)),
        "{events:?}"
    );
}

#[tokio::test]
async fn length_finish_with_inline_usage_and_no_id_names_the_group() {
    let finish = json!({"choices":[{"index":0,"delta":{"content":"partial"},
        "finish_reason":"length"}],
        "usage":{"prompt_tokens":8,"completion_tokens":5,"total_tokens":13}});
    let events = final_error(&format!("data: {finish}\n\n{DONE}")).await;
    assert!(
        matches!(events.last(), Some(Err(ApiError::ResponseIncomplete(error)))
            if error.reason == "Chat Completions: length"
                && error.response_id.as_deref().is_some_and(|id| id.starts_with("chat_"))
                && error.token_usage.as_ref().is_some_and(|u| u.total_tokens == 13)),
        "{events:?}"
    );
}

#[tokio::test]
async fn cut_off_reason_survives_a_broken_tail() {
    let length = event(json!({"content":"partial"}), Some("length"));
    let more = event(json!({"content":"more"}), None);
    for body in [
        length.clone(),
        format!("{length}{}", usage_chunk(None)),
        format!("{length}{more}{DONE}"),
        format!("{length}data: bad\n\n{DONE}"),
    ] {
        let events = final_error(&body).await;
        assert!(
            matches!(events.last(), Some(Err(ApiError::ResponseIncomplete(error)))
                if error.reason == "Chat Completions: length"),
            "{events:?}"
        );
    }
    let filtered = event(json!({"content":"partial"}), Some("content_filter"));
    for body in [
        format!("{filtered}{}{DONE}", usage_chunk(None)),
        format!("{filtered}{more}{DONE}"),
        filtered,
    ] {
        let events = final_error(&body).await;
        assert!(
            matches!(events.last(), Some(Err(ApiError::ContentFilter))),
            "{events:?}"
        );
    }
}

#[tokio::test]
async fn invalid_call_batch_after_done_reports_usage() {
    let nameless = json!({"index":0,"id":"a","function":{"arguments":"{}"}});
    let finish = event(json!({"tool_calls":[nameless]}), Some("tool_calls"));
    let body = format!("{finish}{}{DONE}", usage_chunk(Some("chatcmpl-2")));
    let events = spawn_stream(
        response(body.as_bytes(), 13),
        Duration::from_secs(2),
        |_, _| panic!("an invalid batch reached batch validation"),
    )
    .collect::<Vec<_>>()
    .await;
    assert!(
        matches!(events.last(), Some(Err(ApiError::ResponseIncomplete(error)))
            if error.reason == "Chat Completions: missing tool name"
                && error.response_id.as_deref() == Some("chatcmpl-2")
                && error.token_usage.as_ref().is_some_and(|u| u.total_tokens == 13)),
        "{events:?}"
    );
}

fn split_at(body: &[u8], at: usize) -> StreamResponse {
    let chunks = [&body[..at], &body[at..]]
        .into_iter()
        .filter(|part| !part.is_empty())
        .map(|part| Ok(Bytes::copy_from_slice(part)))
        .collect::<Vec<_>>();
    StreamResponse {
        status: http::StatusCode::OK,
        headers: Default::default(),
        bytes: Box::pin(stream::iter(chunks)),
    }
}

#[tokio::test]
async fn every_line_ending_gives_the_same_answer_at_every_split_point() {
    let stop = event(json!({"content":"ok"}), Some("stop"));
    let call = json!({"index":0,"id":"a","function":{"name":"one","arguments":"{}"}});
    let calls = event(json!({"tool_calls":[call]}), Some("tool_calls"));
    for (answer, expected_calls) in [(stop, 0), (calls, 1)] {
        // A line may end with CR and LF, with LF, or with CR alone.
        for ending in ["\r\n", "\n", "\r"] {
            let body = format!(": ping\r\n\r\n{answer}{DONE}").replace("\r\n", ending);
            for at in 0..=body.len() {
                let events = spawn_stream(
                    split_at(body.as_bytes(), at),
                    Duration::from_secs(2),
                    move |calls, _| {
                        assert_eq!(calls.len(), expected_calls);
                        Ok(vec![])
                    },
                )
                .collect::<Vec<_>>()
                .await;
                assert!(
                    matches!(events.last(), Some(Ok(ResponseEvent::Completed { .. }))),
                    "split at {at} of {body:?}: {events:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_done_frame_ends_the_answer_at_every_split_point() {
    let stop = event(json!({"content":"ok"}), Some("stop"));
    let call = json!({"index":0,"id":"a","function":{"name":"one","arguments":"{}"}});
    let calls = event(json!({"tool_calls":[call]}), Some("tool_calls"));
    for (answer, expected_calls) in [(stop, 0), (calls, 1)] {
        for tail in [": keepalive\r\n\r\n", "data: stray\n\n", "  \r\n", "\r"] {
            let body = format!("{answer}{DONE}{tail}");
            for at in 0..=body.len() {
                let events = spawn_stream(
                    split_at(body.as_bytes(), at),
                    Duration::from_secs(2),
                    move |calls, _| {
                        assert_eq!(calls.len(), expected_calls);
                        Ok(vec![])
                    },
                )
                .collect::<Vec<_>>()
                .await;
                assert!(
                    matches!(events.last(), Some(Ok(ResponseEvent::Completed { .. }))),
                    "split at {at} of {body:?}: {events:?}"
                );
            }
        }
    }
}
