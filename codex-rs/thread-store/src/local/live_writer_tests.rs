use std::sync::Arc;

use codex_protocol::ThreadId;
use codex_protocol::protocol::SessionRoute;
use codex_protocol::protocol::ThreadHistoryMode;
use codex_protocol::protocol::ThreadMemoryMode;
use codex_rollout::RolloutItem;
use tempfile::TempDir;
use uuid::Uuid;

use super::check_tool_journal;
use super::is_retried_copy;
use crate::ResumeThreadParams;
use crate::ThreadPersistenceMetadata;
use crate::ThreadStore;
use crate::local::LocalThreadStore;
use crate::local::test_support::test_config;
use crate::local::test_support::write_session_file_with_history_mode;

// sha256 of `["custom",null,"apply_patch","x"]`, the journal identity of the
// call below.
const DIGEST: &str = "7fb43921a33369a54308d5cb7b4b7c2dc959425c90f6b45cb22cfe7bf60a5982";

fn record(stamp: &str, payload: serde_json::Value, metadata: Option<serde_json::Value>) -> String {
    // Field order as the rollout writer produces it.
    let mut line = format!(r#"{{"timestamp":"{stamp}","type":"response_item","payload":{payload}"#);
    if let Some(metadata) = metadata {
        line.push_str(&format!(r#","metadata":{metadata}"#));
    }
    line.push('}');
    codex_rollout::parse_rollout_line(&line).expect("valid rollout line");
    line
}

fn message(stamp: &str, text: &str) -> String {
    let payload = serde_json::json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": text}],
    });
    record(stamp, payload, None)
}

fn journal(stamp: &str, outcome: bool) -> String {
    let payload = if outcome {
        serde_json::json!({"type": "custom_tool_call_output", "call_id": "c1", "output": "ok"})
    } else {
        serde_json::json!({
            "type": "custom_tool_call", "call_id": "c1", "name": "apply_patch", "input": "x",
        })
    };
    let entry = serde_json::json!({
        "version": 1, "turn": "t", "step": "s", "index": 0, "count": 1,
        "call_id": "c1", "digest": DIGEST, "outcome": outcome,
    });
    record(
        stamp,
        payload,
        Some(serde_json::json!({"tool_journal": entry})),
    )
}

const T0: &str = "2026-12-19T00:00:00.000Z";
const T1: &str = "2026-12-19T00:00:01.250Z";

async fn check(home: &TempDir, lines: &[&str]) -> Result<(), String> {
    let path = home.path().join("rollout.jsonl");
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    check_tool_journal(&path)
        .await
        .map_err(|err| err.to_string())
}

#[track_caller]
fn assert_refused(result: Result<(), String>, reason: &str) {
    assert!(
        result.as_ref().is_err_and(|err| err.contains(reason)),
        "expected {reason:?}, got {result:?}"
    );
}

#[test]
fn retried_copy_differs_only_in_its_timestamp() {
    let first = message(T0, "hello");
    assert!(is_retried_copy(&first, &message(T1, "hello")));
    assert!(is_retried_copy(&first, &first));
    assert!(!is_retried_copy(&first, &message(T1, "help!")));
    assert!(!is_retried_copy(&first, &first[..first.len() - 1]));
    assert!(!is_retried_copy("{}", "{}"));
}

#[tokio::test]
async fn torn_writes_are_skipped_because_they_were_never_acknowledged() {
    let home = TempDir::new().expect("temp dir");
    let (intent, result) = (journal(T0, false), journal(T1, true));
    let (intent, result) = (intent.as_str(), result.as_str());
    let hello = message(T0, "hello");
    // Cuts before and after the journal key.
    let torn_message = &hello[..hello.len() - 5];
    let torn_intent = &intent[..40];
    let torn_intent_key = &intent[..intent.len() - 5];
    assert!(torn_intent_key.contains("tool_journal"));

    check(&home, &[intent, result]).await.unwrap();
    for lines in [
        // An older writer's retry after the fragment.
        vec![torn_intent_key, intent, result],
        vec![torn_intent, torn_intent_key, intent, result],
        // A fragment with no retry: its call never started.
        vec![torn_intent_key, &hello],
        vec![intent, result, torn_intent_key],
        vec![torn_message, intent, result],
        vec![""],
    ] {
        check(&home, &lines).await.unwrap();
    }
    // A write can also stop inside a character.
    let path = home.path().join("rollout.jsonl");
    let torn = [
        intent.as_bytes(),
        b"\n",
        result.as_bytes(),
        b"\n{\"type\":\"\xc3",
    ]
    .concat();
    std::fs::write(&path, torn).unwrap();
    check_tool_journal(&path).await.unwrap();

    // Without its torn result the group stays open.
    let torn_result = &result[..result.len() - 5];
    assert_refused(
        check(&home, &[intent, torn_result]).await,
        "uncertain tool outcome",
    );
    assert_refused(
        check(&home, &[torn_intent_key, intent]).await,
        "uncertain tool outcome",
    );
}

#[tokio::test]
async fn a_refused_resume_names_the_call_that_has_no_result() {
    let home = TempDir::new().expect("temp dir");
    let (intent, result) = (journal(T0, false), journal(T1, true));
    check(&home, &[&intent, &result]).await.unwrap();
    assert_eq!(
        check(&home, &[&intent]).await,
        Err(
            "invalid thread-store request: cannot safely resume: uncertain tool outcome: inspect \
             the working tree and resolve outstanding changes before starting a new thread. No \
             result was recorded for apply_patch. A leftover `.skel-*.tmp` file beside a patched \
             file is a write that did not finish. Delete it."
                .to_owned()
        )
    );
}

#[tokio::test]
async fn complete_unreadable_lines_are_skipped_unless_they_may_be_journal_records() {
    let home = TempDir::new().expect("temp dir");
    let (intent, result) = (journal(T0, false), journal(T1, true));
    let (intent, result) = (intent.as_str(), result.as_str());
    let unknown = r#"{"timestamp":"2026-12-19T00:00:00.000Z","type":"future_kind","payload":{}}"#;
    for damaged in ["{}", "not json", "{\"a\":1}}", unknown] {
        check(&home, &[damaged, intent, result]).await.unwrap();
    }

    // A damaged durable intent may belong to a call that ran.
    let damaged_intent = intent.replacen(r#""payload":{"#, r#""payload";{"#, 1);
    let future_intent = intent.replacen("response_item", "future_kind", 1);
    for damaged in [damaged_intent.as_str(), future_intent.as_str()] {
        assert!(codex_rollout::parse_rollout_line(damaged).is_err());
        assert_refused(
            check(&home, &[damaged]).await,
            "damaged tool journal record",
        );
        assert_refused(
            check(&home, &[intent, result, damaged]).await,
            "damaged tool journal record",
        );
    }
}

#[tokio::test]
async fn a_record_written_again_after_a_failed_newline_is_read_once() {
    let home = TempDir::new().expect("temp dir");
    let intent = journal(T0, false);
    let intent_again = journal(T1, false);
    let result = journal(T0, true);
    let result_again = journal(T1, true);
    let torn_again = &intent_again[..intent_again.len() - 5];

    check(&home, &[&intent, &intent_again, &result])
        .await
        .unwrap();
    check(&home, &[&intent, torn_again, &intent_again, &result])
        .await
        .unwrap();
    check(&home, &[&intent, &result, &result_again])
        .await
        .unwrap();
    // A copy alone does not close the group.
    assert_refused(
        check(&home, &[&intent, &intent_again]).await,
        "uncertain tool outcome",
    );
    // Only the immediately preceding record can be repeated.
    assert_refused(
        check(&home, &[&intent, &result, &intent_again]).await,
        "duplicate tool step",
    );
}

/// A process killed after writing a result, before syncing it, leaves a line
/// that a power loss can still drop. Resume accepts the line, so it syncs it.
#[cfg(unix)]
#[tokio::test]
async fn resuming_a_journaled_thread_syncs_what_it_accepted() {
    let home = TempDir::new().unwrap();
    let uuid = Uuid::from_u128(4040);
    let path = write_session_file_with_history_mode(
        home.path(),
        "2025-01-03T13-00-09",
        uuid,
        ThreadHistoryMode::Legacy,
    )
    .unwrap();
    let route = SessionRoute {
        version: 1,
        profile: "device".into(),
        provider: "fixture".into(),
        model: "fixture-model".into(),
        wire_api: "responses".into(),
        base_url: "http://127.0.0.1:9000/v1".into(),
        credential_source: "none".into(),
        policy_sha256: "a".repeat(64),
        policy: None,
    };
    let text = std::fs::read_to_string(&path).unwrap();
    let mut header = codex_rollout::parse_rollout_line(text.lines().next().unwrap()).unwrap();
    let RolloutItem::SessionMeta(meta) = &mut header.item else {
        panic!("missing session metadata");
    };
    meta.meta.route = Some(Box::new(route.clone()));
    let header = serde_json::to_string(&header).unwrap();
    let lines = [header, journal(T0, false), journal(T1, true)];
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();

    let thread_id = ThreadId::from_u128(uuid.as_u128());
    let store = LocalThreadStore::new(test_config(home.path()), /*state_db*/ None)
        .with_session_route(
            route,
            Arc::new(|_: &SessionRoute| Err("another route".into())),
            /*allow_legacy*/ false,
        );
    store
        .resume_thread(ResumeThreadParams {
            thread_id,
            rollout_path: Some(path.clone()),
            history: None,
            history_revision: None,
            include_archived: false,
            metadata: ThreadPersistenceMetadata {
                cwd: Some(home.path().to_path_buf()),
                model_provider: "fixture".into(),
                memory_mode: ThreadMemoryMode::Disabled,
            },
        })
        .await
        .unwrap();

    // A sync that is still pending would fail here: it opens the directory.
    let day = path.parent().unwrap();
    let moved = home.path().join("moved");
    std::fs::rename(day, &moved).unwrap();
    let flushed = store.flush_thread(thread_id).await;
    std::fs::rename(moved, day).unwrap();
    flushed.unwrap();
}
