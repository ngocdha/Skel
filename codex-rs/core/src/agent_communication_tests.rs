//! The log of messages between agents must never hold a message's plain text.

use super::*;
use codex_protocol::AgentPath;
use tracing_test::internal::MockWriter;

#[test]
fn the_log_names_both_threads_and_hides_plain_text() {
    let buffer: &'static Mutex<Vec<u8>> = Box::leak(Box::default());
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(MockWriter::new(buffer))
        .finish();
    // Avoid tracing-core's single-dispatch path caching no interest when another
    // test first reaches these shared callsites without a subscriber.
    let _interest_cache_guard =
        tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _subscriber_guard = tracing::subscriber::set_default(subscriber);

    let worker = AgentPath::root().join("worker").expect("agent path");
    let (sender, receiver) = (ThreadId::new(), ThreadId::new());
    let context = AgentCommunicationContext::new(AgentCommunicationKind::Message, sender);
    for (id, message, logged) in [
        (
            "plain-id",
            InterAgentCommunication::new(
                AgentPath::root(),
                worker.clone(),
                Vec::new(),
                "a private note".to_string(),
                /*trigger_turn*/ true,
            ),
            "[plaintext]",
        ),
        (
            "encrypted-id",
            InterAgentCommunication::new_encrypted(
                AgentPath::root(),
                worker,
                Vec::new(),
                "ciphertext".to_string(),
                /*trigger_turn*/ true,
            ),
            "ciphertext",
        ),
    ] {
        buffer.lock().unwrap().clear();
        let content = send_log_content(&message);
        emit_agent_communication_send(id, &context, content.as_deref(), receiver);
        emit_agent_communication_receive(id);

        let logs = String::from_utf8(buffer.lock().unwrap().clone()).unwrap();
        let [sent, received] = logs.lines().collect::<Vec<_>>()[..] else {
            panic!("expected one send and one receive event: {logs}");
        };
        for part in [
            format!("communication_id=\"{id}\""),
            "state=\"send\"".to_string(),
            format!("sender_thread_id={sender}"),
            format!("receiver_thread_id={receiver}"),
            format!("content=\"{logged}\""),
        ] {
            assert!(sent.contains(&part), "{part} is missing: {sent}");
        }
        assert!(received.contains(&format!("communication_id=\"{id}\"")));
        assert!(received.contains("state=\"receive\""));
        assert!(!logs.contains("a private note"), "{logs}");
    }
}
