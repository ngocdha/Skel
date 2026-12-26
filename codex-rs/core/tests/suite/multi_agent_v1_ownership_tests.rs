//! Saved V1 children keep their root's session.

use anyhow::Result;
use codex_protocol::protocol::ThreadHistoryMode;
use core_test_support::responses::start_mock_server;
use core_test_support::test_codex::test_codex;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;

/// Children saved before session IDs were recorded take their parent's, even with agents off.
#[tokio::test]
async fn saved_v1_child_without_a_session_id_resumes_in_its_parents_session() -> Result<()> {
    let server = start_mock_server().await;
    let test = test_codex().build_with_auto_env(&server).await?;
    let manager = &test.thread_manager;
    let mut options = test.start_thread_options().await;
    options.history_mode = Some(ThreadHistoryMode::Legacy);
    options.config.agents_enabled = false;
    let resume_config = options.config.clone();
    let child = manager.start_thread(options).await?;
    let id = child.thread_id;
    child.thread.ensure_rollout_materialized().await;
    child.thread.shutdown_and_wait().await?;
    manager.remove_thread(&id).await;

    let path = child.thread.rollout_path().expect("saved rollout");
    let saved = std::fs::read_to_string(&path)?;
    let (header, history) = saved.split_once('\n').expect("session header");
    let mut header: Value = serde_json::from_str(header)?;
    let meta = &mut header["payload"];
    let parent = test.session_configured.thread_id;
    meta.as_object_mut().unwrap().remove("session_id");
    meta["multi_agent_version"] = json!("v1");
    meta["source"] =
        json!({"subagent": {"thread_spawn": {"parent_thread_id": parent, "depth": 1}}});

    let external = tempfile::tempdir()?;
    let path = external.path().join(path.file_name().unwrap());
    std::fs::write(&path, format!("{header}\n{history}"))?;
    let resumed = manager
        .resume_legacy_thread_from_rollout(
            resume_config,
            path,
            manager.auth_manager(),
            /*parent_trace*/ None,
            Default::default(),
        )
        .await?;
    let session_id = resumed.session_configured.session_id;
    assert_eq!(session_id, test.session_configured.session_id);
    Ok(())
}
