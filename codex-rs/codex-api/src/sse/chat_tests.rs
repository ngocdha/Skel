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
    for error in [
        r#"{"error":{"code":"context_length_exceeded"}}"#,
        // The same said in the message, as DeepSeek and OpenRouter do.
        r#"{"error":{"code":"invalid_request_error","message":"This model's maximum context length is 131072 tokens. However, you requested 131329 tokens."}}"#,
        r#"{"error":{"code":400,"message":"Provider returned error","metadata":{"error_type":"context_length_exceeded"}}}"#,
    ] {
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
    // Another error in a stream is no reason to summarize.
    let other = r#"{"error":{"code":"invalid_request_error","message":"Unknown parameter: 'context_length'."}}"#;
    assert!(matches!(
        Answer::default().push(other),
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

const GAP: Duration = Duration::from_millis(600);
const COMMENT: &str = ": keep-alive\n\n";

/// `count` comments, each after a wait of [`GAP`].
fn comments(count: usize) -> Vec<(Duration, String)> {
    vec![(GAP, COMMENT.to_owned()); count]
}

/// A stream with a limit of 1 s whose parts each come after a wait, followed by `then`.
fn timed(
    parts: Vec<(Duration, String)>,
    then: impl futures::Stream<Item = (Duration, String)> + Send + 'static,
) -> ResponseStream {
    let sent = stream::iter(parts)
        .chain(then)
        .then(|(wait, part)| async move {
            tokio::time::sleep(wait).await;
            Ok(Bytes::from(part))
        });
    let mut response = response(b"", 1);
    response.bytes = Box::pin(sent);
    spawn_stream(response, Duration::from_secs(1), |calls, _| {
        assert!(calls.is_empty());
        Ok(vec![])
    })
}

/// How the stream ended, and after how many milliseconds.
async fn end(stream: ResponseStream) -> (Option<Result<ResponseEvent, ApiError>>, u128) {
    let start = Instant::now();
    let last = stream.collect::<Vec<_>>().await.pop();
    (last, start.elapsed().as_millis())
}

#[tokio::test(start_paused = true)]
async fn keep_alive_comments_keep_a_waiting_stream_open() {
    // The request waits in a queue for 4.8 s, far past the limit of 1 s, and is then answered.
    let mut parts = comments(8);
    parts.push(first_text());
    // An event starts the count of comments again.
    parts.extend(comments(8));
    parts.push((GAP, event(json!({"content":"K"}), Some("stop"))));
    parts.push((GAP, DONE.to_owned()));
    let (last, took) = end(timed(parts, stream::pending())).await;
    assert!(
        matches!(&last, Some(Ok(ResponseEvent::Completed { .. }))),
        "{last:?}"
    );
    assert_eq!(took, 19 * 600);
}

/// The stream ends as one that went silent, after `at` milliseconds.
async fn assert_silent(parts: Vec<(Duration, String)>, at: u128) {
    let (last, took) = end(timed(parts, stream::pending())).await;
    assert!(
        matches!(&last, Some(Err(ApiError::ResponseIncomplete(error)))
            if error.reason == "Chat Completions: idle timeout"),
        "{last:?}"
    );
    assert_eq!(took, at);
}

fn first_text() -> (Duration, String) {
    (GAP, event(json!({"role":"assistant","content":"O"}), None))
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_falls_silent_times_out_as_before() {
    // A dead connection sends no bytes. It ends one limit after the start or the last event.
    assert_silent(vec![], 1000).await;
    assert_silent(vec![first_text()], 1600).await;
}

#[tokio::test(start_paused = true)]
async fn silence_after_comments_times_out_one_limit_after_the_last_bytes() {
    assert_silent(comments(2), 2200).await;
    assert_silent(
        [comments(2), vec![first_text()], comments(1)].concat(),
        3400,
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn comments_alone_end_at_six_idle_limits() {
    let forever = || stream::repeat((GAP, COMMENT.to_owned()));
    let (last, took) = end(timed(vec![], forever())).await;
    assert!(
        matches!(&last, Some(Err(ApiError::ResponseIncomplete(error)))
            if error.reason == "Chat Completions: no event for 6s, only keep-alive bytes"),
        "{last:?}"
    );
    assert_eq!(took, 6000);

    // 5.4 s of comments, an event, and comments without end: 6 s more, counted from the event.
    let mut parts = comments(9);
    parts.push(first_text());
    let (last, took) = end(timed(parts, forever())).await;
    assert!(
        matches!(&last, Some(Err(ApiError::ResponseIncomplete(_)))),
        "{last:?}"
    );
    assert_eq!(took, 6000 + 6000);
}

#[tokio::test(start_paused = true)]
async fn a_late_look_at_the_clock_does_not_turn_comments_into_silence() {
    let start = Instant::now();
    let idle = Duration::from_secs(1);
    let mut wait = Wait::new(idle, start, start);
    tokio::time::advance(Duration::from_millis(5900)).await;
    wait.bytes();
    assert_eq!(wait.deadline(), start + 6 * idle);
    // The machine is busy, and both limits have passed before anyone looks.
    tokio::time::advance(Duration::from_secs(60)).await;
    assert!(wait.quiet().is_some());

    let wait = Wait::new(idle, start, start);
    assert_eq!(wait.deadline(), start + idle);
    assert!(wait.quiet().is_none());
}

/// One token as llama.cpp and DeepSeek write it, with what they repeat in every chunk.
fn full_chunk(delta: Value, finish: Option<&str>) -> String {
    let chunk = json!({
        "id": "chatcmpl-0123456789abcdef0123456789abcdef",
        "object": "chat.completion.chunk",
        "created": 1766800000,
        "model": "fixture-model",
        "system_fingerprint": "fp_0123456789",
        "choices": [{"index": 0, "delta": delta, "logprobs": null, "finish_reason": finish}],
    });
    format!("data: {chunk}\n\n")
}

#[tokio::test]
async fn an_answer_of_seventy_thousand_chunks_arrives_whole() {
    let mut body = full_chunk(json!({"content":"w "}), None).repeat(70_000);
    body.push_str(&full_chunk(json!({}), Some("stop")));
    body.push_str(DONE);
    let events = spawn_stream(
        response(body.as_bytes(), 64 * 1024),
        Duration::from_secs(60),
        |_, _| Ok(vec![]),
    )
    .collect::<Vec<_>>()
    .await;
    assert!(matches!(
        events.last(),
        Some(Ok(ResponseEvent::Completed { .. }))
    ));
    let whole = message("", "w ".repeat(70_000));
    let ResponseItem::Message { content: whole, .. } = whole else {
        unreachable!()
    };
    assert!(events.iter().any(|event| matches!(
        event,
        Ok(ResponseEvent::OutputItemDone(ResponseItem::Message { content, .. })) if *content == whole
    )));
}

#[tokio::test]
async fn a_stream_over_the_byte_limit_ends_incomplete() {
    // Comments count too.
    let part = Bytes::from(format!(":{}\n\n", "x".repeat(MAX_EVENT / 2)));
    let mut endless = response(b"", 1);
    endless.bytes = Box::pin(stream::repeat_with(move || Ok(part.clone())));
    let events = spawn_stream(endless, Duration::from_secs(600), |_, _| unreachable!())
        .collect::<Vec<_>>()
        .await;
    assert!(
        matches!(events.as_slice(), [Err(ApiError::ResponseIncomplete(error))]
            if error.reason == "Chat Completions: stream too large"),
        "{events:?}"
    );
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
