use super::*;
use codex_extension_api::ModelProposalCall;
use codex_tools::ResponsesApiTool;
use futures::stream;
use pretty_assertions::assert_eq;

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
    let (tools, catalog) = tools(&specs).unwrap();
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
    })
}

async fn play(
    steps: Vec<std::result::Result<ModelProposalEvent, String>>,
) -> Vec<std::result::Result<ResponseEvent, ApiError>> {
    let (request, catalog) = request(vec![ChatMessage::Tool {
        tool_call_id: "old".into(),
        content: "x".into(),
    }]);
    events(Box::pin(stream::iter(steps)), &request, catalog)
        .collect()
        .await
}

fn text(part: &str) -> std::result::Result<ModelProposalEvent, String> {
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
        ("stopped", vec![text("a"), Err("quota".into())]),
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
    let response = events(Box::pin(steps), &request, catalog);
    tokio::task::yield_now().await;
    drop(response);
    let ended = tokio::time::timeout(std::time::Duration::from_secs(5), stopped).await;
    assert!(ended.expect("still running").is_err());
}
