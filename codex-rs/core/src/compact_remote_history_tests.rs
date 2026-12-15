use super::*;
use codex_history::CodexHarnessMetadata;

#[test]
fn rewriting_preserves_metadata_and_skips_journaled_results() {
    let mut envelope = ResponseItemEnvelope {
        item: ResponseItem::FunctionCallOutput {
            id: None,
            call_id: Some("call-1".to_string()),
            name: None,
            namespace: None,
            output: FunctionCallOutputPayload {
                body: FunctionCallOutputBody::Text("large output".repeat(100)),
                success: Some(true),
            },
            internal_chat_message_metadata_passthrough: None,
        },
        metadata: Some(CodexHarnessMetadata::default()),
    };

    let rewritten = rewritten_output_for_context_window(&envelope)
        .expect("function output should be rewritten");

    assert_eq!(rewritten.metadata, envelope.metadata);
    assert_ne!(rewritten.item, envelope.item);

    // The same result, once journaled, must survive the summary request intact.
    let call = serde_json::from_value(serde_json::json!({
        "type": "function_call", "call_id": "call-1", "name": "read", "arguments": "{}"
    }))
    .unwrap();
    let intent = codex_history::ToolJournalEntry::group("turn", "step", [&call].into_iter())
        .unwrap()
        .remove(0);
    let outcome = intent.into_outcome(&envelope.item).unwrap();
    envelope.metadata.get_or_insert_default().tool_journal = Some(Box::new(outcome));
    assert!(rewritten_output_for_context_window(&envelope).is_none());
}
