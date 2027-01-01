use super::*;
use codex_extension_api::ModelProposalCall;
use codex_extension_api::ModelProposalError;
use codex_tools::ResponsesApiTool;
use futures::stream;
use pretty_assertions::assert_eq;

const CLAUDE: Program = Program {
    name: "Claude Code",
    plan: "a Claude plan",
    transport: "claude_code_session",
};

fn request(history: Vec<ChatMessage>) -> (ChatRequest, Catalog) {
    let schema = JsonSchema::object(
        BTreeMap::from([("path".into(), JsonSchema::string(None))]),
        Some(vec!["path".into()]),
        Some(false.into()),
    );
    let specs = [ToolSpec::Function(ResponsesApiTool {
        name: "read".into(),
        description: "Read a file".into(),
        parameters: schema,
        defer_loading: None,
        strict: false,
        output_schema: None,
    })];
    let (tools, catalog) = tools(&specs, /*examples*/ false).unwrap();
    (ChatRequest::streaming("m".into(), history, tools), catalog)
}

fn call(id: &str, name: &str, arguments: Value) -> ModelProposalCall {
    ModelProposalCall {
        id: id.into(),
        name: name.into(),
        arguments,
    }
}

fn done(text: &str, calls: Vec<ModelProposalCall>) -> ModelProposalEvent {
    ModelProposalEvent::Done(ModelProposal {
        text: text.into(),
        calls,
        usage: None,
        rate_limits: None,
    })
}

async fn play(
    steps: Vec<std::result::Result<ModelProposalEvent, ModelProposalError>>,
) -> Vec<std::result::Result<ResponseEvent, ApiError>> {
    let (request, catalog) = request(vec![ChatMessage::Tool {
        tool_call_id: "old".into(),
        content: "x".into(),
    }]);
    events(CLAUDE, Box::pin(stream::iter(steps)), &request, catalog)
        .collect()
        .await
}

fn text(part: &str) -> std::result::Result<ModelProposalEvent, ModelProposalError> {
    Ok(ModelProposalEvent::Text(part.into()))
}

#[tokio::test]
async fn text_streams_and_calls_follow_it_as_one_group() {
    let calls = vec![
        call("a", "read", json!({"path":"1"})),
        call("b", "read", json!({"path":"2"})),
    ];
    let events = play(vec![
        text("Look"),
        text("ing."),
        Ok(done("Looking.", calls)),
    ])
    .await;
    let events: Vec<_> = events.into_iter().map(|e| e.unwrap()).collect();
    let [
        ResponseEvent::Created { .. },
        ResponseEvent::OutputItemAdded(_),
        ResponseEvent::OutputTextDelta(one),
        ResponseEvent::OutputTextDelta(two),
        ResponseEvent::OutputItemDone(message),
        ResponseEvent::OutputItemAdded(_),
        ResponseEvent::OutputItemDone(first),
        ResponseEvent::OutputItemAdded(_),
        ResponseEvent::OutputItemDone(second),
        ResponseEvent::Completed { .. },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_eq!((one.as_str(), two.as_str()), ("Look", "ing."));
    assert!(is_chat_group_message(message, first));
    assert_eq!(group_start(first).unwrap().1, 2);
    assert!(matches!(second, ResponseItem::FunctionCall { call_id, .. } if call_id == "b"));
}

fn thought(part: &str) -> std::result::Result<ModelProposalEvent, ModelProposalError> {
    Ok(ModelProposalEvent::Thought(part.into()))
}

fn summary(item: &ResponseItem) -> Option<&str> {
    match item {
        ResponseItem::Reasoning {
            summary,
            encrypted_content: None,
            ..
        } => match summary.as_slice() {
            [ReasoningItemReasoningSummary::SummaryText { text }] => Some(text),
            _ => None,
        },
        _ => None,
    }
}

#[tokio::test]
async fn a_thought_is_an_item_of_its_own_before_the_text() {
    let events = play(vec![
        thought("Hm, "),
        thought("the parser."),
        text("Looking."),
        // The text is Core's open item by now, so this one is left out.
        thought("LATE"),
        Ok(done(
            "Looking.",
            vec![call("a", "read", json!({"path":"1"}))],
        )),
    ])
    .await;
    let events: Vec<_> = events.into_iter().map(|e| e.unwrap()).collect();
    let [
        ResponseEvent::Created { .. },
        ResponseEvent::OutputItemAdded(opened),
        ResponseEvent::ReasoningSummaryDelta { delta: one, .. },
        ResponseEvent::ReasoningSummaryDelta { delta: two, .. },
        ResponseEvent::OutputItemDone(whole),
        ResponseEvent::OutputItemAdded(ResponseItem::Message { .. }),
        ResponseEvent::OutputTextDelta(_),
        ResponseEvent::OutputItemDone(message),
        ResponseEvent::OutputItemAdded(_),
        ResponseEvent::OutputItemDone(first),
        ResponseEvent::Completed { .. },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_eq!((one.as_str(), two.as_str()), ("Hm, ", "the parser."));
    assert_eq!(summary(opened), Some(""));
    assert_eq!(summary(whole), Some("Hm, the parser."));
    assert_eq!(opened.id(), whole.id());
    assert!(is_chat_group_message(message, first));
    assert!(!format!("{events:?}").contains("LATE"));
}

#[tokio::test]
async fn a_thought_without_text_ends_before_the_calls() {
    let events = play(vec![
        thought("Read it."),
        Ok(done("", vec![call("a", "read", json!({"path":"1"}))])),
    ])
    .await;
    let events: Vec<_> = events.into_iter().map(|e| e.unwrap()).collect();
    let [
        ResponseEvent::Created { .. },
        ResponseEvent::OutputItemAdded(_),
        ResponseEvent::ReasoningSummaryDelta { .. },
        ResponseEvent::OutputItemDone(whole),
        ResponseEvent::OutputItemAdded(ResponseItem::FunctionCall { .. }),
        ResponseEvent::OutputItemDone(ResponseItem::FunctionCall { .. }),
        ResponseEvent::Completed { .. },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_eq!(summary(whole), Some("Read it."));
}

#[tokio::test]
async fn a_thought_of_a_rejected_step_is_never_whole() {
    let events = play(vec![thought("Hm."), Ok(done("", vec![]))]).await;
    assert!(matches!(events.last(), Some(Err(_))));
    let whole = |event: &std::result::Result<ResponseEvent, ApiError>| {
        matches!(event, Ok(ResponseEvent::OutputItemDone(_)))
    };
    assert!(!events.iter().any(whole));
}

/// Claude Code calls a conversation too long by its own count of tokens, which
/// can come before the bytes say so. Core shortens it and asks again either way.
#[tokio::test]
async fn a_conversation_too_long_for_the_model_is_an_overflow() {
    let events = play(vec![text("a"), Err(ModelProposalError::TooLong)]).await;
    assert!(matches!(
        events.last(),
        Some(Err(ApiError::ContextWindowExceeded))
    ));
}

#[test]
fn only_the_models_window_limits_a_request() {
    let long = "x".repeat(600 * 1024);
    let said = vec![
        ChatMessage::User {
            content: long.into(),
        },
        ChatMessage::Assistant {
            content: Some("ok".into()),
            thought: None,
            tool_calls: vec![],
        },
    ];
    let (request, _) = request(said);
    // More than the 256 KiB that every request was held to.
    assert!(encode(CLAUDE, &request, None, Some(700 * 1024)).is_ok());
    assert!(encode(CLAUDE, &request, None, None).is_ok());
    let over = encode(CLAUDE, &request, None, Some(500 * 1024)).unwrap_err();
    assert!(matches!(
        over.details(),
        CodexErrorDetails::ContextWindowExceeded
    ));
}

#[test]
fn the_effort_goes_with_the_request_when_there_is_one() {
    let (request, _) = request(vec![]);
    let sent = |effort: Option<ReasoningEffortConfig>| -> Value {
        serde_json::from_slice(&encode(CLAUDE, &request, effort.as_ref(), None).unwrap()).unwrap()
    };
    assert_eq!(sent(Some(ReasoningEffortConfig::High))["effort"], "high");
    assert_eq!(sent(None)["effort"], Value::Null);
}

#[tokio::test]
async fn a_step_without_text_has_no_message() {
    let events = play(vec![Ok(done(
        "",
        vec![call("a", "read", json!({"path":"1"}))],
    ))])
    .await;
    assert_eq!(events.len(), 4);
    assert!(matches!(
        &events[2],
        Ok(ResponseEvent::OutputItemDone(
            ResponseItem::FunctionCall { .. }
        ))
    ));
}

#[tokio::test]
async fn a_rejected_step_releases_no_call() {
    let good = || call("a", "read", json!({"path":"1"}));
    for (name, steps) in [
        ("nothing", vec![]),
        ("empty", vec![Ok(done("", vec![]))]),
        ("blank", vec![text(" "), Ok(done(" ", vec![]))]),
        ("other text", vec![text("a"), Ok(done("b", vec![good()]))]),
        (
            "unknown tool",
            vec![Ok(done("", vec![call("a", "Bash", json!({"path":"1"}))]))],
        ),
        (
            "bad arguments",
            vec![Ok(done("", vec![call("a", "read", json!({"path":1}))]))],
        ),
        (
            "extra argument",
            vec![Ok(done(
                "",
                vec![call("a", "read", json!({"path":"1","x":1}))],
            ))],
        ),
        (
            "one bad call",
            vec![Ok(done("", vec![good(), call("b", "read", json!({}))]))],
        ),
        ("repeated in step", vec![Ok(done("", vec![good(), good()]))]),
        (
            "repeated from history",
            vec![Ok(done("", vec![call("old", "read", json!({"path":"1"}))]))],
        ),
        (
            "odd ID",
            vec![Ok(done("", vec![call("a b", "read", json!({"path":"1"}))]))],
        ),
        (
            "stopped",
            vec![text("a"), Err(ModelProposalError::Failed("quota".into()))],
        ),
    ] {
        let events = play(steps).await;
        assert!(
            matches!(events.last(), Some(Err(ApiError::InvalidRequest { .. }))),
            "{name}"
        );
        assert!(
            !events.iter().any(|e| matches!(
                e,
                Ok(ResponseEvent::OutputItemDone(_) | ResponseEvent::Completed { .. })
            )),
            "{name}"
        );
    }
}

#[tokio::test]
async fn dropping_the_response_drops_the_steps() {
    let (dropped, stopped) = tokio::sync::oneshot::channel::<()>();
    let steps = stream::unfold(dropped, |dropped| async move {
        std::future::pending::<()>().await;
        Some((text("never"), dropped))
    });
    let (request, catalog) = request(vec![]);
    let response = events(CLAUDE, Box::pin(steps), &request, catalog);
    tokio::task::yield_now().await;
    drop(response);
    let ended = tokio::time::timeout(std::time::Duration::from_secs(5), stopped).await;
    assert!(ended.expect("still running").is_err());
}
