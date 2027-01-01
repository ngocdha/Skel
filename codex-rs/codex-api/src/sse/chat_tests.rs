use super::*;
use bytes::Bytes;
use futures::stream;
use http::header::TRANSFER_ENCODING;
use serde_json::json;
use std::time::Duration;
use tokio::sync::oneshot;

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

fn release(calls: Vec<ChatCall>, _: &str) -> Result<Vec<ResponseItem>, ApiError> {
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
}

fn shape(item: &ResponseItem) -> String {
    match item {
        ResponseItem::Message { content, .. } => match content.as_slice() {
            [ContentItem::OutputText { text, .. }] => format!("message {text:?}"),
            other => format!("{other:?}"),
        },
        ResponseItem::FunctionCall {
            call_id,
            name,
            arguments,
            ..
        } => format!("call {call_id} {name} {arguments}"),
        ResponseItem::Reasoning {
            id,
            summary,
            content: None,
            encrypted_content: None,
            ..
        } if id.as_ref().is_some_and(|id| id.starts_with("rs_chat_")) => match summary.as_slice() {
            [ReasoningItemReasoningSummary::SummaryText { text }] => format!("thought {text:?}"),
            other => format!("{other:?}"),
        },
        other => format!("{other:?}"),
    }
}

/// The lines of [`told`] that are the answer, and those that are the thought.
fn parted(lines: Vec<String>) -> (Vec<String>, Vec<String>) {
    lines
        .into_iter()
        .partition(|line| !line.contains("thought") && !line.starts_with("thinking"))
}

/// What Core is told, without the IDs that differ from one stream to the next.
/// It must not depend on how the transport split the body.
async fn told(body: &str) -> Vec<String> {
    let mut runs = Vec::new();
    for width in [1, 7, body.len()] {
        let events = spawn_stream(
            response(body.as_bytes(), width),
            Duration::from_secs(2),
            release,
        )
        .collect::<Vec<_>>()
        .await;
        let lines = events
            .iter()
            .map(|event| match event {
                Ok(ResponseEvent::Created { .. }) => "created".to_string(),
                Ok(ResponseEvent::OutputItemAdded(item)) => format!("added {}", shape(item)),
                Ok(ResponseEvent::OutputItemDone(item)) => format!("done {}", shape(item)),
                Ok(ResponseEvent::OutputTextDelta(text)) => format!("text {text:?}"),
                Ok(ResponseEvent::ReasoningSummaryDelta {
                    delta,
                    summary_index: 0,
                }) => format!("thinking {delta:?}"),
                Ok(ResponseEvent::Completed { token_usage, .. }) => format!(
                    "completed {:?}",
                    token_usage.as_ref().map(|u| (
                        u.input_tokens,
                        u.output_tokens,
                        u.total_tokens,
                        u.cached_input_tokens,
                        u.reasoning_output_tokens
                    ))
                ),
                Ok(other) => format!("{other:?}"),
                Err(ApiError::ResponseIncomplete(error)) => format!("failed {}", error.reason),
                Err(other) => format!("failed {other:?}"),
            })
            .collect::<Vec<_>>();
        runs.push(lines);
    }
    assert!(runs.windows(2).all(|pair| pair[0] == pair[1]), "{runs:?}");
    runs.pop().unwrap()
}

/// The same answer as a server without extras would send it.
fn plain(text: &[&str], calls: &[(&str, &str, &str)], usage: Value) -> String {
    let mut body = String::new();
    for part in text {
        body += &event(json!({"content":part}), None);
    }
    for (index, (id, name, arguments)) in calls.iter().enumerate() {
        body += &event(
            json!({"tool_calls":[{"index":index,"id":id,"type":"function",
                "function":{"name":name,"arguments":arguments}}]}),
            None,
        );
    }
    let finish = if calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    body += &event(json!({}), Some(finish));
    format!(
        "{body}data: {}\n\n{DONE}",
        json!({"choices":[],"usage":usage})
    )
}

// The six streams below have the shape each server documents, with made-up
// text. None is a live capture.

/// llama.cpp with a thinking model and its default settings: `content: null`
/// beside the role, `reasoning_content`, a call in fragments, `timings` and a
/// usage chunk.
const LLAMA_CPP: &str = r#"data: {"choices":[{"finish_reason":null,"index":0,"delta":{"role":"assistant","content":null}}],"created":1766800000,"id":"chatcmpl-8Qd0","model":"qwen3.5-4b-q4","system_fingerprint":"b6123-0a1b2c3d","object":"chat.completion.chunk"}

data: {"choices":[{"finish_reason":null,"index":0,"delta":{"reasoning_content":"I should read"}}],"created":1766800000,"id":"chatcmpl-8Qd0","model":"qwen3.5-4b-q4","system_fingerprint":"b6123-0a1b2c3d","object":"chat.completion.chunk"}

data: {"choices":[{"finish_reason":null,"index":0,"delta":{"reasoning_content":" the file first."}}],"created":1766800000,"id":"chatcmpl-8Qd0","model":"qwen3.5-4b-q4","system_fingerprint":"b6123-0a1b2c3d","object":"chat.completion.chunk"}

data: {"choices":[{"finish_reason":null,"index":0,"delta":{"tool_calls":[{"index":0,"id":"Zx81kq0MPTbGvqVfT2CZ7aJ0wLaPnSkG","type":"function","function":{"name":"read","arguments":""}}]}}],"created":1766800000,"id":"chatcmpl-8Qd0","model":"qwen3.5-4b-q4","system_fingerprint":"b6123-0a1b2c3d","object":"chat.completion.chunk"}

data: {"choices":[{"finish_reason":null,"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"path\":"}}]}}],"created":1766800000,"id":"chatcmpl-8Qd0","model":"qwen3.5-4b-q4","system_fingerprint":"b6123-0a1b2c3d","object":"chat.completion.chunk"}

data: {"choices":[{"finish_reason":null,"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"a.txt\"}"}}]}}],"created":1766800000,"id":"chatcmpl-8Qd0","model":"qwen3.5-4b-q4","system_fingerprint":"b6123-0a1b2c3d","object":"chat.completion.chunk"}

data: {"choices":[{"finish_reason":"tool_calls","index":0,"delta":{}}],"created":1766800000,"id":"chatcmpl-8Qd0","model":"qwen3.5-4b-q4","system_fingerprint":"b6123-0a1b2c3d","object":"chat.completion.chunk","timings":{"cache_n":0,"prompt_n":812,"prompt_ms":96.4,"prompt_per_token_ms":0.119,"prompt_per_second":8423.2,"predicted_n":41,"predicted_ms":512.7,"predicted_per_token_ms":12.5,"predicted_per_second":79.97}}

data: {"choices":[],"created":1766800000,"id":"chatcmpl-8Qd0","model":"qwen3.5-4b-q4","system_fingerprint":"b6123-0a1b2c3d","object":"chat.completion.chunk","usage":{"completion_tokens":41,"prompt_tokens":812,"total_tokens":853,"prompt_tokens_details":{"cached_tokens":0}},"timings":{"cache_n":0,"prompt_n":812,"prompt_ms":96.4,"prompt_per_token_ms":0.119,"prompt_per_second":8423.2,"predicted_n":41,"predicted_ms":512.7,"predicted_per_token_ms":12.5,"predicted_per_second":79.97}}

data: [DONE]

"#;

/// Ollama: `reasoning`, and the role with empty content on every chunk.
const OLLAMA: &str = r#"data: {"id":"chatcmpl-411","object":"chat.completion.chunk","created":1766800001,"model":"qwen3:8b","system_fingerprint":"fp_ollama","choices":[{"index":0,"delta":{"role":"assistant","content":"","reasoning":"The answer"},"finish_reason":null}]}

data: {"id":"chatcmpl-411","object":"chat.completion.chunk","created":1766800001,"model":"qwen3:8b","system_fingerprint":"fp_ollama","choices":[{"index":0,"delta":{"role":"assistant","content":"","reasoning":" is short."},"finish_reason":null}]}

data: {"id":"chatcmpl-411","object":"chat.completion.chunk","created":1766800001,"model":"qwen3:8b","system_fingerprint":"fp_ollama","choices":[{"index":0,"delta":{"role":"assistant","content":"It is"},"finish_reason":null}]}

data: {"id":"chatcmpl-411","object":"chat.completion.chunk","created":1766800001,"model":"qwen3:8b","system_fingerprint":"fp_ollama","choices":[{"index":0,"delta":{"role":"assistant","content":" 42."},"finish_reason":null}]}

data: {"id":"chatcmpl-411","object":"chat.completion.chunk","created":1766800001,"model":"qwen3:8b","system_fingerprint":"fp_ollama","choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":"stop"}]}

data: {"id":"chatcmpl-411","object":"chat.completion.chunk","created":1766800001,"model":"qwen3:8b","system_fingerprint":"fp_ollama","choices":[],"usage":{"prompt_tokens":26,"completion_tokens":58,"total_tokens":84}}

data: [DONE]

"#;

/// vLLM with `continuous_usage_stats`: `reasoning`, and usage on every chunk.
const VLLM: &str = r#"data: {"id":"chatcmpl-9f2e","object":"chat.completion.chunk","created":1766800002,"model":"Qwen/Qwen3-8B","choices":[{"index":0,"delta":{"role":"assistant","content":""},"logprobs":null,"finish_reason":null}],"usage":{"prompt_tokens":19,"total_tokens":19,"completion_tokens":0}}

data: {"id":"chatcmpl-9f2e","object":"chat.completion.chunk","created":1766800002,"model":"Qwen/Qwen3-8B","choices":[{"index":0,"delta":{"reasoning":"Simple sum."},"logprobs":null,"finish_reason":null}],"usage":{"prompt_tokens":19,"total_tokens":23,"completion_tokens":4}}

data: {"id":"chatcmpl-9f2e","object":"chat.completion.chunk","created":1766800002,"model":"Qwen/Qwen3-8B","choices":[{"index":0,"delta":{"content":"4"},"logprobs":null,"finish_reason":null}],"usage":{"prompt_tokens":19,"total_tokens":25,"completion_tokens":6}}

data: {"id":"chatcmpl-9f2e","object":"chat.completion.chunk","created":1766800002,"model":"Qwen/Qwen3-8B","choices":[{"index":0,"delta":{"content":""},"logprobs":null,"finish_reason":"stop","stop_reason":null}],"usage":{"prompt_tokens":19,"total_tokens":26,"completion_tokens":7}}

data: {"id":"chatcmpl-9f2e","object":"chat.completion.chunk","created":1766800002,"model":"Qwen/Qwen3-8B","choices":[],"usage":{"prompt_tokens":19,"total_tokens":26,"completion_tokens":7}}

data: [DONE]

"#;

/// LM Studio since 0.3.23: `reasoning` in the delta.
const LM_STUDIO: &str = r#"data: {"id":"chatcmpl-k2v7","object":"chat.completion.chunk","created":1766800003,"model":"openai/gpt-oss-20b","system_fingerprint":"openai/gpt-oss-20b","choices":[{"index":0,"delta":{"role":"assistant","reasoning":"Greet"},"logprobs":null,"finish_reason":null}]}

data: {"id":"chatcmpl-k2v7","object":"chat.completion.chunk","created":1766800003,"model":"openai/gpt-oss-20b","system_fingerprint":"openai/gpt-oss-20b","choices":[{"index":0,"delta":{"reasoning":" back."},"logprobs":null,"finish_reason":null}]}

data: {"id":"chatcmpl-k2v7","object":"chat.completion.chunk","created":1766800003,"model":"openai/gpt-oss-20b","system_fingerprint":"openai/gpt-oss-20b","choices":[{"index":0,"delta":{"content":"Hello."},"logprobs":null,"finish_reason":null}]}

data: {"id":"chatcmpl-k2v7","object":"chat.completion.chunk","created":1766800003,"model":"openai/gpt-oss-20b","system_fingerprint":"openai/gpt-oss-20b","choices":[{"index":0,"delta":{},"logprobs":null,"finish_reason":"stop"}]}

data: {"id":"chatcmpl-k2v7","object":"chat.completion.chunk","created":1766800003,"model":"openai/gpt-oss-20b","system_fingerprint":"openai/gpt-oss-20b","choices":[],"usage":{"prompt_tokens":70,"completion_tokens":14,"total_tokens":84}}

data: [DONE]

"#;

/// OpenRouter: a comment while it waits, `reasoning` with `reasoning_details`,
/// text before two calls, and a usage chunk whose one choice repeats the
/// finish reason.
const OPENROUTER: &str = r#": OPENROUTER PROCESSING

data: {"id":"gen-1766800004-aB3x","provider":"Example","model":"vendor/model","object":"chat.completion.chunk","created":1766800004,"choices":[{"index":0,"delta":{"role":"assistant","content":"","reasoning":"Two files.","reasoning_details":[{"type":"reasoning.text","text":"Two files.","format":"unknown","index":0}]},"finish_reason":null,"native_finish_reason":null,"logprobs":null}]}

data: {"id":"gen-1766800004-aB3x","provider":"Example","model":"vendor/model","object":"chat.completion.chunk","created":1766800004,"choices":[{"index":0,"delta":{"role":"assistant","content":"Reading.","reasoning":null,"reasoning_details":[]},"finish_reason":null,"native_finish_reason":null,"logprobs":null}]}

data: {"id":"gen-1766800004-aB3x","provider":"Example","model":"vendor/model","object":"chat.completion.chunk","created":1766800004,"choices":[{"index":0,"delta":{"role":"assistant","content":null,"tool_calls":[{"index":0,"id":"call_a1","type":"function","function":{"name":"read","arguments":"{\"path\":\"a.txt\"}"}}]},"finish_reason":null,"native_finish_reason":null,"logprobs":null}]}

data: {"id":"gen-1766800004-aB3x","provider":"Example","model":"vendor/model","object":"chat.completion.chunk","created":1766800004,"choices":[{"index":0,"delta":{"role":"assistant","content":null,"tool_calls":[{"index":1,"id":"call_b2","type":"function","function":{"name":"read","arguments":"{\"path\":\"b.txt\"}"}}]},"finish_reason":null,"native_finish_reason":null,"logprobs":null}]}

data: {"id":"gen-1766800004-aB3x","provider":"Example","model":"vendor/model","object":"chat.completion.chunk","created":1766800004,"choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":"tool_calls","native_finish_reason":"tool_calls","logprobs":null}]}

data: {"id":"gen-1766800004-aB3x","provider":"Example","model":"vendor/model","object":"chat.completion.chunk","created":1766800004,"choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":"tool_calls","native_finish_reason":"tool_calls","logprobs":null}],"usage":{"prompt_tokens":140,"completion_tokens":35,"total_tokens":175,"cost":0.000123,"is_byok":false,"prompt_tokens_details":{"cached_tokens":64,"audio_tokens":0},"cost_details":{"upstream_inference_cost":null},"completion_tokens_details":{"reasoning_tokens":12,"image_tokens":0}}}

data: [DONE]

"#;

/// DeepSeek in thinking mode: `reasoning_content` and `content` take turns
/// being null, and the usage comes on the finish chunk.
const DEEPSEEK: &str = r#"data: {"id":"3f0c61a2","object":"chat.completion.chunk","created":1766800005,"model":"deepseek-reasoner","system_fingerprint":"fp_8a1c","choices":[{"index":0,"delta":{"role":"assistant","content":null,"reasoning_content":""},"logprobs":null,"finish_reason":null}],"usage":null}

data: {"id":"3f0c61a2","object":"chat.completion.chunk","created":1766800005,"model":"deepseek-reasoner","system_fingerprint":"fp_8a1c","choices":[{"index":0,"delta":{"content":null,"reasoning_content":"Check the sign."},"logprobs":null,"finish_reason":null}],"usage":null}

data: {"id":"3f0c61a2","object":"chat.completion.chunk","created":1766800005,"model":"deepseek-reasoner","system_fingerprint":"fp_8a1c","choices":[{"index":0,"delta":{"content":"Negative.","reasoning_content":null},"logprobs":null,"finish_reason":null}],"usage":null}

data: {"id":"3f0c61a2","object":"chat.completion.chunk","created":1766800005,"model":"deepseek-reasoner","system_fingerprint":"fp_8a1c","choices":[{"index":0,"delta":{"content":"","reasoning_content":null},"logprobs":null,"finish_reason":"stop"}],"usage":{"prompt_tokens":15,"completion_tokens":40,"total_tokens":55,"prompt_tokens_details":{"cached_tokens":0},"completion_tokens_details":{"reasoning_tokens":30},"prompt_cache_hit_tokens":0,"prompt_cache_miss_tokens":15}}

data: [DONE]

"#;

#[tokio::test]
async fn each_servers_thinking_stream_gives_the_plain_answer() {
    let a = r#"{"path":"a.txt"}"#;
    let b = r#"{"path":"b.txt"}"#;
    for (server, body, thought, text, calls, usage) in [
        (
            "llama.cpp",
            LLAMA_CPP,
            vec!["I should read", " the file first."],
            vec![],
            vec![("Zx81kq0MPTbGvqVfT2CZ7aJ0wLaPnSkG", "read", a)],
            json!({"prompt_tokens":812,"completion_tokens":41,"total_tokens":853}),
        ),
        (
            "Ollama",
            OLLAMA,
            vec!["The answer", " is short."],
            vec!["It is", " 42."],
            vec![],
            json!({"prompt_tokens":26,"completion_tokens":58,"total_tokens":84}),
        ),
        (
            "vLLM",
            VLLM,
            vec!["Simple sum."],
            vec!["4"],
            vec![],
            json!({"prompt_tokens":19,"completion_tokens":7,"total_tokens":26}),
        ),
        (
            "LM Studio",
            LM_STUDIO,
            vec!["Greet", " back."],
            vec!["Hello."],
            vec![],
            json!({"prompt_tokens":70,"completion_tokens":14,"total_tokens":84}),
        ),
        (
            "OpenRouter",
            OPENROUTER,
            vec!["Two files."],
            vec!["Reading."],
            vec![("call_a1", "read", a), ("call_b2", "read", b)],
            json!({"prompt_tokens":140,"completion_tokens":35,"total_tokens":175,
                "prompt_tokens_details":{"cached_tokens":64},
                "completion_tokens_details":{"reasoning_tokens":12}}),
        ),
        (
            "DeepSeek",
            DEEPSEEK,
            vec!["Check the sign."],
            vec!["Negative."],
            vec![],
            json!({"prompt_tokens":15,"completion_tokens":40,"total_tokens":55,
                "completion_tokens_details":{"reasoning_tokens":30}}),
        ),
    ] {
        let expected = told(&plain(&text, &calls, usage)).await;
        assert!(
            expected
                .last()
                .is_some_and(|l| l.starts_with("completed Some")),
            "{server}: {expected:?}"
        );
        let all = told(body).await;
        let (answer, thinking) = parted(all.clone());
        assert_eq!(answer, expected, "{server}");
        // The thought is one item, shown as it comes and whole before the
        // answer's first item.
        let whole = thought.concat();
        let mut shown = vec![r#"added thought """#.to_string()];
        shown.extend(thought.iter().map(|part| format!("thinking {part:?}")));
        shown.push(format!("done thought {whole:?}"));
        assert_eq!(thinking, shown, "{server}");
        assert_eq!(all[1..=shown.len()], shown, "{server}: {all:?}");
    }
}

#[tokio::test]
async fn the_llama_cpp_stream_is_told_in_this_order() {
    assert_eq!(
        told(LLAMA_CPP).await,
        [
            "created",
            r#"added thought """#,
            r#"thinking "I should read""#,
            r#"thinking " the file first.""#,
            r#"done thought "I should read the file first.""#,
            r#"added call Zx81kq0MPTbGvqVfT2CZ7aJ0wLaPnSkG read {"path":"a.txt"}"#,
            r#"done call Zx81kq0MPTbGvqVfT2CZ7aJ0wLaPnSkG read {"path":"a.txt"}"#,
            "completed Some((812, 41, 853, 0, 0))",
        ]
    );
}

#[tokio::test]
async fn a_thought_ends_where_the_text_starts() {
    assert_eq!(
        told(OLLAMA).await,
        [
            "created",
            r#"added thought """#,
            r#"thinking "The answer""#,
            r#"thinking " is short.""#,
            r#"done thought "The answer is short.""#,
            r#"added message """#,
            r#"text "It is""#,
            r#"text " 42.""#,
            r#"done message "It is 42.""#,
            "completed Some((26, 58, 84, 0, 0))",
        ]
    );
    // Both names in one delta are one thought, as vLLM sent them for a while.
    // One that comes after the text began is neither shown nor kept.
    let body = format!(
        "{}{}{}{}{DONE}",
        event(json!({"reasoning":"Hm.","reasoning_content":"Hm."}), None),
        event(json!({"content":"Yes","reasoning":" More."}), None),
        event(json!({"reasoning_content":"LATE"}), None),
        event(json!({"content":"."}), Some("stop")),
    );
    assert_eq!(
        told(&body).await,
        [
            "created",
            r#"added thought """#,
            r#"thinking "Hm.""#,
            r#"thinking " More.""#,
            r#"done thought "Hm. More.""#,
            r#"added message """#,
            r#"text "Yes""#,
            r#"text ".""#,
            r#"done message "Yes.""#,
            "completed None",
        ]
    );
}

#[tokio::test]
async fn a_saved_thought_is_plain_text_under_the_group_of_its_answer() {
    let body = format!(
        "{}{}{DONE}",
        event(json!({"reasoning":"Hm."}), None),
        event(json!({"content":"Yes."}), Some("stop")),
    );
    let events = spawn_stream(
        response(body.as_bytes(), 9),
        Duration::from_secs(2),
        release,
    )
    .collect::<Vec<_>>()
    .await;
    let done = events
        .iter()
        .filter_map(|event| match event {
            Ok(ResponseEvent::OutputItemDone(item)) => Some(item),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [thought, message] = done.as_slice() else {
        panic!("{events:?}");
    };
    let group = message.id().unwrap().strip_prefix("msg_chat_").unwrap();
    // Its ID has the name of the server's field, for the requests that return it.
    // It reads back from the session file as it was.
    let saved = serde_json::to_value(thought).unwrap();
    assert_eq!(saved["type"], "reasoning");
    assert_eq!(saved["id"], format!("rs_chat_reasoning_{group}"));
    assert_eq!(
        saved["summary"],
        json!([{"type":"summary_text","text":"Hm."}])
    );
    assert!(saved.get("encrypted_content").is_none_or(Value::is_null));
    assert!(saved.get("content").is_none_or(Value::is_null));
    assert_eq!(
        &serde_json::from_value::<ResponseItem>(saved).unwrap(),
        *thought
    );
}

#[tokio::test]
async fn a_thought_of_a_failed_answer_releases_nothing() {
    let thinking = event(json!({"reasoning_content":"Hm."}), None);
    let call = json!({"index":0,"id":"a","function":{"name":"one","arguments":"{}"}});
    let calls = event(json!({"tool_calls":[call]}), Some("tool_calls"));
    // The batch check refused the calls: the thought before them is never whole.
    for width in [1, 7, 4096] {
        let body = format!("{thinking}{calls}{DONE}");
        let events = spawn_stream(
            response(body.as_bytes(), width),
            Duration::from_secs(2),
            |_, _| {
                Err(ApiError::InvalidRequest {
                    message: "refused".into(),
                })
            },
        )
        .collect::<Vec<_>>()
        .await;
        assert!(
            matches!(
                events.as_slice(),
                [
                    Ok(ResponseEvent::Created { .. }),
                    Ok(ResponseEvent::OutputItemAdded(
                        ResponseItem::Reasoning { .. }
                    )),
                    Ok(ResponseEvent::ReasoningSummaryDelta { .. }),
                    Err(ApiError::InvalidRequest { .. })
                ]
            ),
            "{events:?}"
        );
    }
    // The same for a stream that never ends, and for calls without `[DONE]`.
    final_error(&thinking).await;
    final_error(&format!("{thinking}{calls}")).await;
    // Text closed the thought before the stream broke. The thought is whole,
    // and nothing of the answer is: no message, no call, no completion.
    let broken = format!("{thinking}{}", event(json!({"content":"So"}), None));
    assert_eq!(
        told(&broken).await,
        [
            "created",
            r#"added thought """#,
            r#"thinking "Hm.""#,
            r#"done thought "Hm.""#,
            r#"added message """#,
            r#"text "So""#,
            "failed Chat Completions: EOF before [DONE]",
        ]
    );
}

#[test]
fn a_context_error_after_thinking_is_not_retried() {
    // The person has read the thought, so this is an error after output.
    let error = r#"{"error":{"code":"context_length_exceeded"}}"#;
    let mut answer = Answer::default();
    answer
        .push(r#"{"choices":[{"index":0,"delta":{"reasoning":"Hm."}}]}"#)
        .unwrap();
    assert!(matches!(
        answer.push(error),
        Err(ApiError::ResponseIncomplete(_))
    ));
}

#[tokio::test]
async fn a_null_or_unknown_delta_field_changes_nothing() {
    let usage = json!({"prompt_tokens":1,"completion_tokens":1,"total_tokens":2});
    let expected = told(&plain(&["OK"], &[], usage.clone())).await;
    for delta in [
        // DeepSeek without thinking, and OpenAI's own null refusal.
        json!({"role":"assistant","content":"OK","reasoning_content":null,"refusal":null}),
        json!({"content":"OK","reasoning":null,"reasoning_details":null}),
        // Thinking that is no text is not Skel's to read.
        json!({"content":"OK","reasoning":{"summary":"x"},"reasoning_content":["x"]}),
        json!({"content":"OK","annotations":[],"audio":null,"title":"t","server_tool_calls":[]}),
    ] {
        let body = format!(
            "{}{}data: {}\n\n{DONE}",
            event(delta.clone(), None),
            event(json!({}), Some("stop")),
            json!({"choices":[],"usage":usage})
        );
        assert_eq!(told(&body).await, expected, "{delta}");
    }
}

#[tokio::test]
async fn thinking_alone_is_not_an_answer() {
    for (field, finish, reason) in [
        ("reasoning_content", "stop", "the answer was only thinking"),
        ("reasoning", "stop", "the answer was only thinking"),
        (
            "reasoning",
            "tool_calls",
            "finish reason tool_calls without a tool call",
        ),
        ("reasoning", "length", "length"),
        ("ignored", "stop", "empty answer"),
    ] {
        let body = format!(
            "{}{}{}{}{DONE}",
            event(json!({"role":"assistant","content":null}), None),
            event(json!({field:"Thinking it over."}), None),
            event(json!({"content":""}), Some(finish)),
            usage_chunk(None),
        );
        let events = final_error(&body).await;
        let Some(Err(ApiError::ResponseIncomplete(error))) = events.last() else {
            panic!("{field} {finish}: {events:?}");
        };
        assert_eq!(error.reason, format!("Chat Completions: {reason}"));
        // Only a model that was done with nothing said is asked once more, and that answer is paid
        // for like any other.
        let empty = finish == "stop";
        assert_eq!(error.kind == IncompleteKind::Empty, empty, "{reason}");
        let counted = error.token_usage.as_ref().map(|usage| usage.total_tokens);
        assert_eq!(counted, (finish != "tool_calls").then_some(13), "{reason}");
    }
}

#[tokio::test]
async fn thinking_excuses_nothing_that_was_refused_before() {
    let thinking = event(json!({"reasoning_content":"Hm."}), None);
    let call = json!({"index":0,"id":"a","function":{"name":"one","arguments":"{}"}});
    for body in [
        // A refusal, a legacy call or another role beside the thinking.
        format!(
            "{}{DONE}",
            event(
                json!({"reasoning":"Hm.","refusal":"no","content":"x"}),
                Some("stop")
            )
        ),
        format!(
            "{}{DONE}",
            event(
                json!({"reasoning":"Hm.","function_call":{"name":"one"},"content":"x"}),
                Some("stop")
            )
        ),
        format!(
            "{}{DONE}",
            event(
                json!({"reasoning":"Hm.","role":"tool","content":"x"}),
                Some("stop")
            )
        ),
        // `stop` while a call is pending, and a finished call with no `[DONE]`.
        format!(
            "{thinking}{}{DONE}",
            event(json!({"tool_calls":[call.clone()]}), Some("stop"))
        ),
        format!(
            "{thinking}{}",
            event(json!({"tool_calls":[call.clone()]}), Some("tool_calls"))
        ),
        // A call without an ID is still never given one.
        format!(
            "{thinking}{}{DONE}",
            event(
                json!({"tool_calls":[{"index":0,"function":{"name":"one","arguments":"{}"}}]}),
                Some("tool_calls")
            )
        ),
    ] {
        let events = final_error(&body).await;
        assert!(
            matches!(events.last(), Some(Err(ApiError::ResponseIncomplete(_)))),
            "{events:?}"
        );
    }
}

#[test]
fn a_known_field_given_twice_fails_the_chunk() {
    // The last of two would win otherwise, and could hide a refusal or a call.
    for delta in [
        r#"{"refusal":"no","refusal":null,"content":"x"}"#,
        r#"{"content":"x","content":"y"}"#,
        r#"{"role":"tool","role":"assistant","content":"x"}"#,
        r#"{"tool_calls":[{"index":0,"id":"a"}],"tool_calls":null,"content":"x"}"#,
        r#"{"tool_calls":[{"index":0,"index":1,"id":"a"}]}"#,
        r#"{"tool_calls":[{"index":0,"function":{"name":"one","name":"two"}}]}"#,
    ] {
        let data = format!(r#"{{"choices":[{{"index":0,"delta":{delta}}}]}}"#);
        let mut answer = Answer::default();
        let Err(ApiError::ResponseIncomplete(error)) = answer.push(&data) else {
            panic!("{data}");
        };
        assert!(error.reason.contains("duplicate field"), "{}", error.reason);
    }
    // A field Skel does not read may repeat. It is ignored each time.
    let mut answer = Answer::default();
    answer
        .push(r#"{"choices":[{"index":0,"delta":{"content":"x","extra":1,"extra":2}}]}"#)
        .unwrap();
}

#[tokio::test]
async fn harmless_shapes_do_not_change_the_answer() {
    let usage = json!({"prompt_tokens":1,"completion_tokens":1,"total_tokens":2});
    let call = ("call_1", "read", r#"{"path":"a.txt"}"#);
    let tail = format!(
        "data: {}\n\n{DONE}",
        json!({"choices":[],"usage":usage.clone()})
    );
    let text = format!(
        "{}{}{tail}",
        event(json!({"role":"assistant","content":"OK"}), None),
        event(json!({}), Some("stop"))
    );
    // Azure opens with a chunk that has no choice.
    let azure = r#"data: {"choices":[],"created":0,"id":"","model":"","object":"","prompt_filter_results":[{"prompt_index":0,"content_filter_results":{}}]}"#;
    let expected = told(&plain(&["OK"], &[], usage.clone())).await;
    assert_eq!(told(&format!("{azure}\n\n{text}")).await, expected);
    // An event with no data, as some gateways send to keep a stream open.
    for empty in ["data: \n\n", "data:\n\n", "data:\r\ndata:\r\n\r\n"] {
        assert_eq!(told(&format!("{empty}{text}")).await, expected, "{empty:?}");
        let middle = text.replacen("\r\n\r\n", &format!("\r\n\r\n{empty}"), 1);
        assert_eq!(told(&middle).await, expected, "{empty:?}");
    }
    // A field Skel does not know inside a call, such as Gemini's signature.
    let extra = json!({"index":0,"id":"call_1","type":"function",
        "extra_content":{"google":{"thought_signature":"abc"}},
        "function":{"name":"read","arguments":"{\"path\":\"a.txt\"}","parsed":null}});
    let calls = format!(
        "{}{}{tail}",
        event(json!({"tool_calls":[extra]}), None),
        event(json!({}), Some("tool_calls"))
    );
    assert_eq!(told(&calls).await, told(&plain(&[], &[call], usage)).await);
}

#[tokio::test]
async fn model_length_is_a_length_cut_off() {
    let body = format!(
        "{}{}{DONE}",
        event(json!({"content":"partial"}), Some("model_length")),
        usage_chunk(None)
    );
    let events = final_error(&body).await;
    assert!(
        matches!(events.last(), Some(Err(ApiError::ResponseIncomplete(error)))
            if error.reason == "Chat Completions: length"
                && error.token_usage.as_ref().is_some_and(|u| u.total_tokens == 13)),
        "{events:?}"
    );
}

fn reason(data: Value) -> String {
    let mut answer = Answer::default();
    match answer.push(&data.to_string()) {
        Err(ApiError::ResponseIncomplete(error)) => error.reason,
        other => panic!("{data}: {:?}", other.map(|_| ())),
    }
}

#[test]
fn a_reason_names_what_was_wrong_and_stays_short() {
    let chunk = |delta: Value, finish: Value| json!({"choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
    let long = "é\u{1b}[31m\n".repeat(4000);
    for (data, named) in [
        // Mistral can send text as a list of parts.
        (
            chunk(json!({"content":[{"type":"text","text":"x"}]}), Value::Null),
            "choices: delta: content: invalid type: sequence",
        ),
        (
            chunk(
                json!({"tool_calls":[{"id":"a","function":{"name":"one"}}]}),
                Value::Null,
            ),
            "choices: delta: tool_calls: missing field `index`",
        ),
        (
            chunk(
                json!({"tool_calls":[{"index":0,"function":{"arguments":{"a":1}}}]}),
                Value::Null,
            ),
            "choices: delta: tool_calls: function: arguments: invalid type: map",
        ),
        (
            chunk(json!({"tool_calls":[{"index":long}]}), Value::Null),
            "choices: delta: tool_calls: index: invalid type: string",
        ),
        (
            chunk(json!({"tool_calls":[{"index":0,"type":7}]}), Value::Null),
            "choices: delta: tool_calls: type: invalid type: integer",
        ),
        (
            chunk(json!({"content":"x"}), json!(7)),
            "choices: finish_reason: invalid type: integer",
        ),
        (json!({"id":7,"choices":[]}), "id: invalid type: integer"),
        (
            chunk(json!({"content":"x"}), json!("eos")),
            "unsupported finish reason `eos`",
        ),
        (
            chunk(json!({"content":"x"}), json!("error")),
            "unsupported finish reason `error`",
        ),
        (
            chunk(json!({"content":"x"}), json!(long)),
            "unsupported finish reason `",
        ),
        (
            chunk(json!({"tool_calls":[{"index":0,"id":"a"}]}), json!("stop")),
            "finish reason stop with a tool call pending",
        ),
    ] {
        let reason = reason(data);
        assert!(reason.contains(named), "{reason}");
        // Whatever the server put in the chunk, little of it reaches the reason.
        assert!(reason.len() <= 220, "{}", reason.len());
        assert!(
            reason.chars().all(|c| c == ' ' || c.is_ascii_graphic()),
            "{reason:?}"
        );
    }
    // JSON that is broken or cut short.
    for (data, expected) in [
        ("bad", "unreadable chunk: expected value at line 1 column 1"),
        (
            r#"{"choices":[{"index":0,"delta":{"content":"x"}"#,
            "unreadable chunk: choices: EOF while parsing",
        ),
    ] {
        let mut answer = Answer::default();
        let Err(ApiError::ResponseIncomplete(error)) = answer.push(data) else {
            panic!("{data}");
        };
        assert!(error.reason.contains(expected), "{}", error.reason);
    }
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

const RATE_LIMIT: &str = r#"{"error":{"message":"Rate limit reached","type":"rate_limit_error","code":"rate_limit_exceeded"}}"#;

fn limited(data: &str) -> (String, Option<RetryAfter>) {
    match Answer::default().push(data) {
        Err(ApiError::RateLimitExceeded {
            message,
            retry_after,
        }) => (message, retry_after),
        Err(other) => panic!("{data}: {other:?}"),
        Ok(_) => panic!("{data}"),
    }
}

#[test]
fn a_rate_limit_or_overload_before_output_can_be_asked_again() {
    let empty =
        json!([{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":"error"}]);
    for (data, expected) in [
        (
            serde_json::from_str(RATE_LIMIT).unwrap(),
            "Rate limit reached (rate_limit_exceeded)",
        ),
        // OpenRouter's shape: a number for a code, and a choice with nothing in it.
        (
            json!({"id":"g","error":{"code":429,"message":"Slow down"},"choices":empty}),
            "Slow down (429)",
        ),
        (
            json!({"choices":[{"index":0,"delta":{},"error":{"code":429,"message":"Slow down"}}]}),
            "Slow down (429)",
        ),
        (
            json!({"error":{"type":"RateLimitError","code":null,"message":"busy"}}),
            "busy (RateLimitError)",
        ),
        (
            json!({"error":{"code":"too_many_requests"}}),
            "too_many_requests",
        ),
        (
            json!({"error":{"type":"overloaded_error","message":"Overloaded"}}),
            "the server is overloaded: Overloaded (overloaded_error)",
        ),
        (
            json!({"error":{"type":"unavailable_error","code":503,"message":"Loading model"}}),
            "the server is overloaded: Loading model (503)",
        ),
    ] {
        let (message, retry_after) = limited(&data.to_string());
        assert_eq!(message, expected);
        assert!(retry_after.is_none());
    }
    // The server's own wait counts, as on Responses.
    let wait = json!({"error":{"code":"rate_limit_exceeded","message":"Please try again in 20s."}});
    let (_, retry_after) = limited(&wait.to_string());
    let delay = retry_after.unwrap().remaining_delay();
    assert!(delay > Duration::from_secs(15) && delay <= Duration::from_secs(20));
    // A chunk with only a role or a usage report is no output.
    let mut answer = Answer::default();
    for chunk in [
        r#"{"choices":[{"index":0,"delta":{"role":"assistant","content":""}}]}"#,
        r#"{"choices":[],"usage":{"prompt_tokens":1,"completion_tokens":0}}"#,
    ] {
        answer.push(chunk).unwrap();
    }
    assert!(matches!(
        answer.push(RATE_LIMIT),
        Err(ApiError::RateLimitExceeded { .. })
    ));
}

#[test]
fn every_error_after_output_is_final_and_says_what_the_server_said() {
    let call = r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0}]}}]}"#;
    for output in [
        r#"{"choices":[{"index":0,"delta":{"content":" "}}]}"#,
        r#"{"choices":[{"index":0,"delta":{"reasoning_content":"Hm."}}]}"#,
        call,
        r#"{"choices":[{"index":0,"delta":{},"finish_reason":"length"}]}"#,
    ] {
        for (error, told) in [
            (RATE_LIMIT, "Rate limit reached (rate_limit_exceeded)"),
            (
                r#"{"error":{"type":"overloaded_error","message":"Overloaded"}}"#,
                "Overloaded (overloaded_error)",
            ),
            (
                r#"{"error":{"code":"context_length_exceeded","message":"Too long"}}"#,
                "Too long (context_length_exceeded)",
            ),
            (r#"{"error":{"code":503}}"#, "503"),
        ] {
            let mut answer = Answer::default();
            answer.push(output).unwrap();
            let Err(ApiError::ResponseIncomplete(error)) = answer.push(error) else {
                panic!("{output} {error}");
            };
            assert_eq!(
                error.reason,
                format!("Chat Completions: provider reported a stream error: {told}"),
                "{output}"
            );
        }
    }
    // Output in the very chunk that has the error counts as well.
    for delta in [
        json!({"content":"par"}),
        json!({"reasoning":"Hm."}),
        json!({"tool_calls":[{"index":0}]}),
    ] {
        let data = json!({"error":{"code":429},"choices":[{"index":0,"delta":delta}]});
        assert!(reason(data).ends_with("stream error: 429"));
    }
    // So does output of a kind that Skel does not take.
    for choice in [
        json!({"index":0,"message":{"content":"par"}}),
        json!({"index":0,"delta":{"refusal":"No."}}),
        json!({"index":0,"delta":{"function_call":{"name":"read"}}}),
    ] {
        let data = json!({"error":{"code":429},"choices":[choice]});
        assert!(reason(data).ends_with("stream error: 429"));
    }
}

#[test]
fn another_error_is_final_and_what_the_server_said_stays_short() {
    let long = "é\n\u{1b}[31m".repeat(100);
    for (error, told) in [
        (
            json!({"message":"No such thing","code":"bad_request"}),
            "No such thing (bad_request)",
        ),
        (
            json!({"message":"Boom","type":"server_error","code":500}),
            "Boom (500)",
        ),
        // The quota is used up, so waiting does not help.
        (
            json!({"message":"Quota","type":"insufficient_quota","code":429}),
            "Quota (429)",
        ),
        (json!("Boom"), "Boom"),
        (json!({"message":{"text":"x"}}), "no reason given"),
        (json!({}), "no reason given"),
        (json!(7), "no reason given"),
    ] {
        assert_eq!(
            reason(json!({"error":error})),
            format!("Chat Completions: provider reported a stream error: {told}")
        );
    }
    let cleaned = reason(json!({"error":{"message":long,"code":long}}));
    assert!(cleaned.len() <= 300, "{}", cleaned.len());
    assert!(cleaned.chars().all(|c| c == ' ' || c.is_ascii_graphic()));
    let (cleaned, _) = limited(&json!({"error":{"message":long,"code":429}}).to_string());
    assert!(cleaned.len() <= 200 && cleaned.chars().all(|c| c == ' ' || c.is_ascii_graphic()));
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
    within(Duration::from_secs(1), parts, then)
}

fn within(
    limits: impl Into<Silence>,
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
    spawn_stream(response, limits, |calls, _| {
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
            if error.reason == "Chat Completions: idle timeout"
                && error.kind == IncompleteKind::Broken),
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
            if error.reason == "Chat Completions: no event for 6s, only keep-alive bytes"
                && error.kind == IncompleteKind::Final),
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

/// A server of the user's own may take 30 s until it answers, and then 1 s between two parts.
fn own_server() -> Silence {
    Silence::new(Duration::from_secs(1), Some(Duration::from_secs(30)))
}

#[tokio::test(start_paused = true)]
async fn a_server_that_reads_in_silence_is_waited_for_and_not_asked_again() {
    let opening = || (GAP, event(json!({"role":"assistant","content":""}), None));
    let read = Duration::from_secs(20);
    let mut parts = vec![opening()];
    parts.push((read, event(json!({"content":"OK"}), Some("stop"))));
    parts.push((GAP, DONE.to_owned()));
    let (last, took) = end(within(own_server(), parts, stream::pending())).await;
    assert!(
        matches!(&last, Some(Ok(ResponseEvent::Completed { .. }))),
        "{last:?}"
    );
    assert_eq!(took, 20_000 + 2 * 600);

    // Neither an empty chunk nor a comment is a part of the answer.
    for parts in [vec![], vec![opening()], comments(3)] {
        let (last, took) = end(within(own_server(), parts, stream::pending())).await;
        let Some(Err(ApiError::ResponseIncomplete(error))) = last else {
            panic!("{last:?}");
        };
        assert_eq!((error.kind, took), (IncompleteKind::Silent, 30_000));
        assert!(
            error
                .to_string()
                .starts_with("The server did not begin to answer within 30s.")
                && error.reason.contains("`stream_idle_timeout_ms = 1800000`"),
            "{error}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn once_the_server_answers_or_says_how_far_it_has_read_the_idle_limit_counts() {
    let progress = json!({"total": 9, "cache": 0, "processed": 3, "time_ms": 9});
    let choice = json!({"index": 0, "delta": {"role": "assistant", "content": null}});
    let progress = json!({"choices": [choice], "prompt_progress": progress});
    let call = json!({"tool_calls": [{"index": 0, "id": "c", "function": {"name": "read"}}]});
    for sign in [
        event(json!({"content": "O"}), None),
        event(json!({"reasoning_content": "Hm"}), None),
        event(call, None),
        format!("data: {progress}\n\n"),
    ] {
        let parts = vec![(20 * GAP, sign.clone())];
        let (last, took) = end(within(own_server(), parts, stream::pending())).await;
        assert!(
            matches!(&last, Some(Err(ApiError::ResponseIncomplete(error)))
                if error.reason == "Chat Completions: idle timeout"
                    && error.kind == IncompleteKind::Broken),
            "{sign}: {last:?}"
        );
        assert_eq!(took, 12_000 + 1000, "{sign}");
    }
}

/// A closed connection is no silence: it ends at once, and the request can be sent again.
#[tokio::test(start_paused = true)]
async fn a_connection_that_closes_while_the_server_reads_ends_the_wait() {
    for parts in [vec![], comments(3)] {
        let after = parts.len() as u128 * 600;
        let (last, took) = end(within(own_server(), parts, stream::empty())).await;
        assert!(
            matches!(&last, Some(Err(ApiError::ResponseIncomplete(error)))
                if error.kind == IncompleteKind::Broken),
            "{last:?}"
        );
        assert_eq!(took, after);
    }
}

/// What ended later before must not end sooner now: comments without end for six idle limits, where
/// those are more than the wait for the first part.
#[tokio::test(start_paused = true)]
async fn the_wait_for_an_answer_shortens_no_other() {
    let limits = Silence::new(Duration::from_secs(1), Some(Duration::from_secs(1)));
    let forever = stream::repeat((GAP, COMMENT.to_owned()));
    let (last, took) = end(within(limits, vec![], forever)).await;
    assert!(
        matches!(&last, Some(Err(ApiError::ResponseIncomplete(error)))
            if error.kind == IncompleteKind::Silent
                && error.reason.contains("within 6s")),
        "{last:?}"
    );
    assert_eq!(took, 6000);
}

#[tokio::test(start_paused = true)]
async fn a_late_look_at_the_clock_does_not_turn_comments_into_silence() {
    let start = Instant::now();
    let idle = Duration::from_secs(1);
    let mut wait = Wait::new(idle.into(), start, start);
    tokio::time::advance(Duration::from_millis(5900)).await;
    wait.bytes();
    assert_eq!(wait.deadline(), start + 6 * idle);
    // The machine is busy, and both limits have passed before anyone looks.
    tokio::time::advance(Duration::from_secs(60)).await;
    assert!(wait.quiet().is_some());

    let wait = Wait::new(idle.into(), start, start);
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
    // Numbers, since text that repeats is a limit of its own.
    let mut numbers = 0..;
    let mut fragment = || {
        let mut arguments = String::new();
        while arguments.len() < MAX_ARGUMENTS / 4 {
            arguments.extend(numbers.next().map(|n: u32| format!("{n} ")));
        }
        arguments.truncate(MAX_ARGUMENTS / 4);
        json!({"choices":[{"index":0,"delta":{"tool_calls":[{
            "index":0, "function":{"arguments":arguments}
        }]}}]})
        .to_string()
    };
    for _ in 0..4 {
        answer.push(&fragment()).unwrap();
    }
    assert!(answer.push(&fragment()).is_err());
}

#[test]
fn a_reply_that_goes_round_in_a_circle_is_stopped_with_the_reason() {
    for (field, most) in [("reasoning_content", 40_000), ("content", 300_000)] {
        let mut answer = Answer::default();
        let chunk = json!({"choices":[{"index":0,"delta":{field:"Wait, once more. "}}]});
        let chunk = chunk.to_string();
        let error = (0..most / 17).find_map(|_| answer.push(&chunk).err());
        let Some(ApiError::ResponseIncomplete(error)) = error else {
            panic!("{field}: {error:?}");
        };
        assert!(
            error.reason.ends_with(ReplyLoop::REASON),
            "{}",
            error.reason
        );
    }
}

#[test]
fn a_chunk_can_say_how_far_the_prompt_is_read() {
    let mut answer = Answer::default();
    let chunk = r#"{"choices":[{"finish_reason":null,"index":0,"delta":{"role":"assistant","content":null}}],"prompt_progress":{"total":3011,"cache":10,"processed":2048,"time_ms":290}}"#;
    let step = answer.push(chunk).unwrap();
    let expected = PromptProgress {
        total: 3011,
        cache: 10,
        processed: 2048,
        time_ms: 290,
    };
    assert_eq!(step.progress, Some(expected));
    // Something else under that name is no reason to lose the answer.
    let other = r#"{"choices":[{"index":0,"delta":{"content":"a"}}],"prompt_progress":0.5}"#;
    let step = answer.push(other).unwrap();
    assert_eq!((step.progress, step.text.as_deref()), (None, Some("a")));
}

const FINISH: &str =
    r#"{"id":"answer","choices":[{"index":0,"delta":{"content":"text"},"finish_reason":"stop"}]}"#;

fn counts(usage: &TokenUsage) -> (i64, i64, i64, i64, i64) {
    (
        usage.input_tokens,
        usage.output_tokens,
        usage.total_tokens,
        usage.cached_input_tokens,
        usage.reasoning_output_tokens,
    )
}

#[test]
fn usage_that_does_not_add_up_is_settled_toward_the_larger_total() {
    let none = None::<(i64, i64, i64, i64, i64)>;
    for (usage, expected) in [
        (
            json!({"prompt_tokens":2,"completion_tokens":3,"total_tokens":5}),
            Some((2, 3, 5, 0, 0)),
        ),
        // Gemini's compatible endpoint counts thinking in the total alone.
        (
            json!({"prompt_tokens":11,"completion_tokens":2,"total_tokens":45,
                "completion_tokens_details":{"reasoning_tokens":32}}),
            Some((11, 2, 45, 0, 32)),
        ),
        // A total below the sum would start compaction later. The sum stands.
        (
            json!({"prompt_tokens":2,"completion_tokens":3,"total_tokens":4}),
            Some((2, 3, 5, 0, 0)),
        ),
        (
            json!({"prompt_tokens":2,"completion_tokens":3,"total_tokens":-9}),
            Some((2, 3, 5, 0, 0)),
        ),
        (
            json!({"prompt_tokens":11,"completion_tokens":2}),
            Some((11, 2, 13, 0, 0)),
        ),
        (
            json!({"prompt_tokens":i64::MAX,"completion_tokens":3,"total_tokens":5}),
            Some((i64::MAX, 3, i64::MAX, 0, 0)),
        ),
        // No more can come from the cache than was sent.
        (
            json!({"prompt_tokens":2,"completion_tokens":3,"total_tokens":5,
                "prompt_tokens_details":{"cached_tokens":3}}),
            Some((2, 3, 5, 2, 0)),
        ),
        (
            json!({"prompt_tokens":2,"completion_tokens":3,"total_tokens":5,
                "prompt_tokens_details":{"cached_tokens":-1},
                "completion_tokens_details":{"reasoning_tokens":-1}}),
            Some((2, 3, 5, 0, 0)),
        ),
        (
            json!({"prompt_tokens":2,"completion_tokens":3,"total_tokens":5,
                "prompt_tokens_details":null,
                "completion_tokens_details":{"reasoning_tokens":null}}),
            Some((2, 3, 5, 0, 0)),
        ),
        (
            json!({"prompt_tokens":2,"completion_tokens":3,"total_tokens":5,
                "prompt_tokens_details":7,"completion_tokens_details":"none"}),
            Some((2, 3, 5, 0, 0)),
        ),
        // Without both counts the report says nothing Skel can use.
        (
            json!({"prompt_tokens":-2,"completion_tokens":3,"total_tokens":1}),
            none,
        ),
        (
            json!({"prompt_tokens":2,"completion_tokens":-3,"total_tokens":5}),
            none,
        ),
        (json!({"completion_tokens":3,"total_tokens":5}), none),
        (json!({"prompt_tokens":2,"total_tokens":5}), none),
        (
            json!({"prompt_tokens":2.5,"completion_tokens":3,"total_tokens":5}),
            none,
        ),
        (
            json!({"prompt_tokens":"2","completion_tokens":3,"total_tokens":5}),
            none,
        ),
        (
            json!({"prompt_tokens":u64::MAX,"completion_tokens":3}),
            none,
        ),
        (json!({}), none),
        (json!([2, 3, 5]), none),
        (json!("2+3=5"), none),
    ] {
        // On its own chunk after the finish, and on the finish chunk itself.
        let mut answer = Answer::default();
        answer.push(FINISH).unwrap();
        answer
            .push(&json!({"choices":[],"usage":usage}).to_string())
            .unwrap();
        assert_eq!(answer.usage.as_ref().map(counts), expected, "{usage}");
        let mut inline: Value = serde_json::from_str(FINISH).unwrap();
        inline["usage"] = usage.clone();
        let mut answer = Answer::default();
        answer.push(&inline.to_string()).unwrap();
        assert_eq!(answer.usage.as_ref().map(counts), expected, "{usage}");
        assert!(answer.take_calls().unwrap().is_empty());
    }
}

/// Each host has its own name for what its cache had, and some count what they wrote to it.
#[test]
fn cached_tokens_are_read_where_each_host_puts_them() {
    for (report, cached, written) in [
        (
            json!({"prompt_cache_hit_tokens":60,"prompt_cache_miss_tokens":40}),
            60,
            0,
        ),
        (json!({"cached_tokens":60}), 60, 0),
        (
            json!({"cache_read_input_tokens":60,"cache_creation_input_tokens":30}),
            60,
            30,
        ),
        (
            json!({"prompt_tokens_details":{"cached_tokens":60,"cache_write_tokens":30}}),
            60,
            30,
        ),
        // The usual place comes first, also where it says that nothing was cached.
        (
            json!({"prompt_tokens_details":{"cached_tokens":50},"prompt_cache_hit_tokens":60,
                "cached_tokens":70,"cache_read_input_tokens":80}),
            50,
            0,
        ),
        (
            json!({"prompt_tokens_details":{"cached_tokens":0},"prompt_cache_hit_tokens":60}),
            0,
            0,
        ),
        // Without a count there, the others stand.
        (
            json!({"prompt_tokens_details":null,"prompt_cache_hit_tokens":60}),
            60,
            0,
        ),
        (
            json!({"prompt_tokens_details":{"cached_tokens":null},"cached_tokens":60}),
            60,
            0,
        ),
        (
            json!({"prompt_cache_hit_tokens":"60","cached_tokens":60}),
            60,
            0,
        ),
        // More than the whole prompt is no part of it, and the prompt keeps its full price.
        (json!({"cache_read_input_tokens":101}), 0, 0),
        (json!({"cached_tokens":-1}), 0, 0),
        // What was read from the cache was not written to it.
        (
            json!({"prompt_tokens_details":{"cached_tokens":80,"cache_write_tokens":30}}),
            80,
            20,
        ),
    ] {
        let mut whole = json!({"prompt_tokens":100,"completion_tokens":5,"total_tokens":105});
        let own = report.as_object().unwrap().clone();
        whole.as_object_mut().unwrap().extend(own);
        let usage = usage(&whole).unwrap();
        assert_eq!(counts(&usage), (100, 5, 105, cached, 0), "{report}");
        assert_eq!(usage.cache_write_input_tokens, written, "{report}");
    }
}

#[test]
fn the_latest_readable_usage_counts_wherever_it_comes() {
    let usage = |n: i64| json!({"prompt_tokens":10,"completion_tokens":n,"total_tokens":10 + n});
    let text = |part: &str, finish: Option<&str>, usage: Value| {
        json!({"choices":[{"index":0,"delta":{"content":part},"finish_reason":finish}],
            "usage":usage})
        .to_string()
    };
    let alone = |usage: Value| json!({"choices":[],"usage":usage}).to_string();
    let total = |answer: &Answer| answer.usage.as_ref().map(|u| u.total_tokens);

    // Before the finish, on it and after it. A report never ends the answer.
    let mut answer = Answer::default();
    answer.push(&alone(usage(0))).unwrap();
    assert_eq!(total(&answer), Some(10));
    answer.push(&text("a", None, usage(1))).unwrap();
    answer.push(&text("b", None, Value::Null)).unwrap();
    assert_eq!(total(&answer), Some(11));
    assert!(answer.take_calls().is_err());
    answer.push(&text("", Some("stop"), usage(2))).unwrap();
    assert_eq!(total(&answer), Some(12));
    answer.push(&alone(usage(3))).unwrap();
    answer.push(&alone(usage(4))).unwrap();
    assert_eq!(total(&answer), Some(14));
    // One that cannot be read leaves the last good one in place.
    answer.push(&alone(json!({"prompt_tokens":-1}))).unwrap();
    answer.push(&alone(Value::Null)).unwrap();
    answer.push(r#"{"choices":[]}"#).unwrap();
    assert_eq!(total(&answer), Some(14));
    assert_eq!(answer.text, "ab");
    assert!(answer.take_calls().unwrap().is_empty());
}

#[test]
fn only_an_empty_repeat_of_the_finish_may_follow_it() {
    let usage = json!({"prompt_tokens":8,"completion_tokens":5,"total_tokens":13});
    let after = |delta: Value, finish: Value| {
        json!({"id":"answer","choices":[{"index":0,"delta":delta,"finish_reason":finish,
            "native_finish_reason":finish}],"usage":usage})
        .to_string()
    };
    let call = json!({"index":0,"id":"a","function":{"name":"one","arguments":"{}"}});
    // OpenRouter's usage chunk, with the finish reason again or without it.
    for (delta, finish) in [
        (json!({"role":"assistant","content":""}), json!("stop")),
        (json!({"role":"assistant","content":""}), Value::Null),
        (
            json!({"content":null,"tool_calls":[],"reasoning":null}),
            json!("stop"),
        ),
        (json!({}), json!("stop")),
    ] {
        let mut answer = Answer::default();
        answer.push(FINISH).unwrap();
        answer.push(&after(delta.clone(), finish)).unwrap();
        assert_eq!(answer.usage.as_ref().map(counts), Some((8, 5, 13, 0, 0)));
        assert_eq!(answer.text, "text");
        assert!(answer.take_calls().unwrap().is_empty(), "{delta}");
    }
    // Anything more would be a second answer.
    for (delta, finish) in [
        (json!({"content":"more"}), Value::Null),
        (json!({"content":"more"}), json!("stop")),
        (json!({"content":" "}), json!("stop")),
        (json!({"tool_calls":[call]}), Value::Null),
        (
            json!({"tool_calls":[{"index":0,"function":{"arguments":"{}"}}]}),
            json!("stop"),
        ),
        (json!({"tool_calls":[{"index":0}]}), json!("stop")),
        (json!({"reasoning_content":"more"}), json!("stop")),
        (json!({"reasoning":"more"}), Value::Null),
        (json!({"content":""}), json!("tool_calls")),
        (json!({"content":""}), json!("length")),
        (json!({"content":""}), json!("content_filter")),
        (json!({"refusal":"no"}), json!("stop")),
        (json!({"role":"user"}), json!("stop")),
        (json!({"function_call":{"name":"one"}}), json!("stop")),
    ] {
        let mut answer = Answer::default();
        answer.push(FINISH).unwrap();
        assert!(
            answer.push(&after(delta.clone(), finish.clone())).is_err(),
            "{delta} {finish}"
        );
    }
    for chunk in [
        json!({"choices":[{"index":1,"delta":{},"finish_reason":"stop"}]}),
        json!({"choices":[{"index":0,"delta":{}},{"index":0,"delta":{}}]}),
        json!({"choices":[{"index":0,"delta":{},"message":{"content":"x"}}]}),
        json!({"choices":[{"index":0,"delta":{},"error":{"code":"x"}}]}),
        json!({"choices":[],"error":{"code":"x"}}),
        json!({"usage":usage}),
    ] {
        let mut answer = Answer::default();
        answer.push(FINISH).unwrap();
        assert!(answer.push(&chunk.to_string()).is_err(), "{chunk}");
    }
    // A cut-off answer keeps its reason, and a finished call still needs `[DONE]`.
    let mut answer = Answer::default();
    answer
        .push(r#"{"choices":[{"index":0,"delta":{"content":"x"},"finish_reason":"length"}]}"#)
        .unwrap();
    answer.push(&after(json!({}), json!("length"))).unwrap();
    assert!(answer.push(&after(json!({}), json!("stop"))).is_err());
}

#[tokio::test]
async fn text_or_a_call_after_the_finish_still_fails_the_stream() {
    let call = json!({"index":0,"id":"a","function":{"name":"one","arguments":"{}"}});
    let stop = event(json!({"content":"ok"}), Some("stop"));
    let calls = event(json!({"tool_calls":[call.clone()]}), Some("tool_calls"));
    for body in [
        format!("{stop}{}{DONE}", event(json!({"content":"more"}), None)),
        format!(
            "{stop}{}{DONE}",
            event(json!({"content":"more"}), Some("stop"))
        ),
        format!(
            "{stop}{}{DONE}",
            event(json!({"tool_calls":[call.clone()]}), None)
        ),
        format!(
            "{calls}{}{DONE}",
            event(
                json!({"tool_calls":[{"index":0,"function":{"arguments":" "}}]}),
                Some("tool_calls")
            )
        ),
        format!(
            "{calls}{}{DONE}",
            event(
                json!({"tool_calls":[{"index":1,"id":"b","function":{"name":"one","arguments":"{}"}}]}),
                None
            )
        ),
        format!(
            "{calls}{}{DONE}",
            event(json!({"content":"more"}), Some("tool_calls"))
        ),
    ] {
        let events = final_error(&body).await;
        assert!(
            matches!(events.last(), Some(Err(ApiError::ResponseIncomplete(error)))
                if error.reason == "Chat Completions: text, thinking or a call after the finish"),
            "{events:?}"
        );
    }
}

#[test]
fn conflicting_response_ids_are_terminal() {
    let usage = json!({"prompt_tokens":2,"completion_tokens":3,"total_tokens":5});
    for chunk in [
        json!({"id":"other","choices":[],"usage":usage}),
        json!({"id":"other","choices":[{"index":0,"delta":{"content":""},"finish_reason":"stop"}],
            "usage":usage}),
        json!({"id":"other","choices":[]}),
    ] {
        let mut answer = Answer::default();
        answer.push(FINISH).unwrap();
        assert!(answer.push(&chunk.to_string()).is_err(), "{chunk}");
    }
    // The same ID again, or none, is no conflict.
    let mut answer = Answer::default();
    answer.push(FINISH).unwrap();
    for id in [json!("answer"), json!(""), Value::Null] {
        answer
            .push(&json!({"id":id,"choices":[],"usage":usage}).to_string())
            .unwrap();
    }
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

/// Another request can get the whole of an answer that broke off. Once the model was done only the end is
/// missing. A connection that broke there may hold the next time, but a server that ends the body without
/// `[DONE]` does so each time.
#[tokio::test]
async fn an_answer_that_breaks_off_can_be_asked_for_again() {
    use IncompleteKind::Broken;
    use IncompleteKind::Final;
    let text = event(json!({"role":"assistant","content":"Hel"}), None);
    let call = json!({"index":0,"id":"a","function":{"name":"one","arguments":"{"}});
    let called = event(json!({"tool_calls":[call]}), None);
    let counted = json!({"choices":[], "usage":{"prompt_tokens":8,"completion_tokens":5}});
    let stop = event(json!({"content":"lo"}), Some("stop"));
    let length = event(json!({}), Some("length"));
    for (body, ended, broke, used) in [
        (String::new(), Broken, Broken, None),
        (text.clone(), Broken, Broken, None),
        (format!("{text}{called}"), Broken, Broken, None),
        // In the middle of a chunk.
        (format!("{text}{}", &stop[..30]), Broken, Broken, None),
        // What it reported until then counts. Without a report nothing is known.
        (
            format!("{text}data: {counted}\n\n"),
            Broken,
            Broken,
            Some(13),
        ),
        (format!("{text}{stop}"), Final, Broken, None),
        (
            format!("{text}{stop}data: {counted}\n\n"),
            Final,
            Broken,
            Some(13),
        ),
        // These are over, whatever the connection does then.
        (format!("{text}{length}"), Final, Final, None),
        (format!("{text}{DONE}"), Final, Final, None),
        (format!("{text}data: bad\n\n"), Final, Final, None),
    ] {
        for (breaks, kind) in [(false, ended), (true, broke)] {
            let mut answer = response(body.as_bytes(), 7);
            if breaks {
                let lost = codex_client::TransportError::Network("reset".into());
                answer.bytes = Box::pin(answer.bytes.chain(stream::iter([Err(lost)])));
            }
            let idle = Duration::from_secs(2);
            let events = spawn_stream(answer, idle, |_, _| panic!("a call of a broken answer"));
            let last = events.collect::<Vec<_>>().await.pop();
            let Some(Err(ApiError::ResponseIncomplete(error))) = last else {
                panic!("{body}: {last:?}");
            };
            assert_eq!(error.kind, kind, "{body}: {}", error.reason);
            let total = error.token_usage.as_ref().map(|usage| usage.total_tokens);
            assert_eq!(total, used, "{body}");
        }
    }
}

/// The body of a whole answer whose end comes only once the sender is used. The receiver hears when
/// the end was read.
fn late_end(chunked: bool) -> (StreamResponse, oneshot::Sender<()>, oneshot::Receiver<()>) {
    let (finish, finished) = oneshot::channel::<()>();
    let (at_end, ended) = oneshot::channel();
    let end = stream::unfold((finished, at_end), |(finished, at_end)| async move {
        let _ = finished.await;
        let _ = at_end.send(());
        None
    });
    let answer = format!("{}{DONE}", event(json!({"content":"ok"}), Some("stop")));
    let mut body = response(answer.as_bytes(), answer.len());
    body.bytes = Box::pin(body.bytes.chain(end));
    if chunked {
        let chunks = http::HeaderValue::from_static("chunked");
        body.headers.insert(TRANSFER_ENCODING, chunks);
    }
    (body, finish, ended)
}

/// Nobody waits for it, and a server that never ends the body holds nothing open for long.
#[tokio::test(start_paused = true)]
async fn the_end_of_the_body_is_read_after_the_answer_so_that_its_socket_is_free() {
    let answer = async |body| {
        let asked = spawn_stream(body, Duration::from_secs(60), |_, _| Ok(vec![]));
        let (last, took) = end(asked).await;
        assert!(
            matches!(&last, Some(Ok(ResponseEvent::Completed { .. }))),
            "{last:?}"
        );
        assert_eq!(took, 0, "the answer waited for the end of its body");
    };
    let (body, finish, ended) = late_end(/*chunked*/ true);
    answer(body).await;
    finish.send(()).unwrap();
    ended.await.expect("the end was not read");

    let (body, mut finish, _ended) = late_end(/*chunked*/ true);
    answer(body).await;
    assert!(!finish.is_closed());
    tokio::time::timeout(Duration::from_secs(1), finish.closed())
        .await
        .expect("a body without an end was kept open");

    // Where the length is known, nothing is left to read.
    let (body, mut finish, _ended) = late_end(/*chunked*/ false);
    answer(body).await;
    let start = Instant::now();
    finish.closed().await;
    assert_eq!(start.elapsed(), Duration::ZERO);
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
