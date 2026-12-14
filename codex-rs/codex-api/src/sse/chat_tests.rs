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
