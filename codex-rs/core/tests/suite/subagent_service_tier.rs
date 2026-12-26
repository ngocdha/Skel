//! Workers follow the root's service tier in active, idle and reloaded turns.

use super::agent_control::HostRuntime;
use super::critical_path_runtime::GatedTool;
use anyhow::Context;
use anyhow::Result;
use codex_core::CodexThread;
use codex_core::ThreadEvictionOutcome;
use codex_core::TurnStartOptions;
use codex_extension_api::ExtensionRegistryBuilder;
use codex_features::Feature;
use codex_protocol::config_types::SERVICE_TIER_DEFAULT_REQUEST_VALUE;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::Op;
use codex_protocol::protocol::ThreadSettingsOverrides;
use core_test_support::ThreadIdle;
use core_test_support::responses::ResponseMock;
use core_test_support::responses::ev_completed;
use core_test_support::responses::ev_function_call;
use core_test_support::responses::mount_sse_once;
use core_test_support::responses::sse;
use core_test_support::responses::start_mock_server;
use core_test_support::submit_thread_settings;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event;
use core_test_support::workers::add_worker;
use core_test_support::workers::send_task;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use test_case::test_case;

fn assert_request_service_tier(request: &ResponseMock, expected: Option<&str>) {
    assert_eq!(
        request
            .single_request()
            .body_json()
            .get("service_tier")
            .and_then(serde_json::Value::as_str),
        expected
    );
}

async fn wait_for_turn_complete(thread: &CodexThread) {
    wait_for_event(thread, |event| matches!(event, EventMsg::TurnComplete(_))).await;
    ThreadIdle::wait(thread).await;
}

#[test_case(Some("priority"), None; "disabling fast mode")]
#[test_case(Some("priority"), Some("default"); "explicit default")]
#[test_case(None, Some("priority"); "enabling fast mode")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn root_service_tier_change_updates_existing_worker(
    initial_service_tier: Option<&str>,
    updated_service_tier: Option<&str>,
) -> Result<()> {
    let server = start_mock_server().await;
    let initial_service_tier_owned = initial_service_tier.map(str::to_string);
    let updated_request_service_tier = updated_service_tier
        .filter(|service_tier| *service_tier != SERVICE_TIER_DEFAULT_REQUEST_VALUE);
    let (gate, mut entries) = GatedTool::serial();
    let mut extensions = ExtensionRegistryBuilder::new();
    extensions.thread_lifecycle_contributor(Arc::new(ThreadIdle));
    extensions.tool_contributor(Arc::new(gate.clone()));
    let test = test_codex()
        .with_model("gpt-5.6-sol")
        .with_extensions(Arc::new(extensions.build()))
        .with_config(move |config| {
            config.service_tier = initial_service_tier_owned;
            config
                .features
                .enable(Feature::MultiAgentV2)
                .expect("enable workers");
        })
        .build_with_auto_env(&server)
        .await?;
    assert!(!test.config.features.enabled(Feature::StepModelSwitching));
    let worker = add_worker(&test, &test.codex, "worker").await?;
    let original_service_tier = worker.config_snapshot().await.service_tier;
    assert_eq!(original_service_tier.as_deref(), initial_service_tier);

    // Change the root's tier while the worker's turn is between two requests.
    let paused_request = mount_sse_once(
        &server,
        sse(vec![
            ev_function_call("pause", "timing_gate", "{}"),
            ev_completed("paused"),
        ]),
    )
    .await;
    let continued_request = mount_sse_once(&server, sse(vec![ev_completed("continued")])).await;
    send_task(
        &worker,
        "Pause, then continue.",
        TurnStartOptions::default(),
    )
    .await?;
    tokio::time::timeout(Duration::from_secs(10), entries.recv())
        .await?
        .context("the worker should pause")?;
    assert_request_service_tier(&paused_request, initial_service_tier);
    let set_root_tier = async |tier: Option<&str>| {
        submit_thread_settings(
            &test.codex,
            ThreadSettingsOverrides {
                service_tier: Some(tier.map(str::to_string)),
                ..Default::default()
            },
        )
        .await
    };
    set_root_tier(updated_service_tier).await?;
    assert_eq!(
        worker.config_snapshot().await.service_tier,
        original_service_tier,
        "the root routing policy must not rewrite worker-owned settings"
    );
    gate.release.add_permits(/* n */ 1);
    wait_for_turn_complete(&worker).await;
    assert_request_service_tier(&continued_request, updated_request_service_tier);

    let compaction_request = mount_sse_once(
        &server,
        sse(vec![
            json!({
                "type": "response.output_item.done",
                "item": {
                    "type": "compaction",
                    "encrypted_content": "compacted worker history",
                },
            }),
            ev_completed("compaction"),
        ]),
    )
    .await;
    worker.submit(Op::Compact).await?;
    wait_for_turn_complete(&worker).await;
    assert_request_service_tier(&compaction_request, updated_request_service_tier);

    let later_request = mount_sse_once(&server, sse(vec![ev_completed("later")])).await;
    send_task(&worker, "Continue later.", TurnStartOptions::default()).await?;
    wait_for_turn_complete(&worker).await;
    assert_request_service_tier(&later_request, updated_request_service_tier);

    // An evicted worker reloads with the tier that the root has by then.
    let worker_id = worker.startup_metadata().thread_id;
    assert_eq!(
        test.thread_manager.try_evict_v2_thread(worker).await?,
        ThreadEvictionOutcome::Evicted,
    );
    assert!(test.thread_manager.get_thread(worker_id).await.is_err());
    set_root_tier(initial_service_tier).await?;
    test.thread_manager
        .ensure_multi_agent_v2_child_loaded(worker_id)
        .await?;
    let reloaded = test.thread_manager.get_thread(worker_id).await?;
    let reloaded_request = mount_sse_once(&server, sse(vec![ev_completed("reloaded")])).await;
    send_task(&reloaded, "Finish the work.", TurnStartOptions::default()).await?;
    wait_for_turn_complete(&reloaded).await;
    assert_request_service_tier(&reloaded_request, initial_service_tier);
    Ok(())
}

/// If the host provides no tier, a worker keeps its own, even when it is reloaded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_worker_keeps_its_own_service_tier_after_reload() -> Result<()> {
    let server = start_mock_server().await;
    let mut extensions = ExtensionRegistryBuilder::new();
    extensions.thread_lifecycle_contributor(Arc::new(HostRuntime));
    let test = test_codex()
        .with_model("gpt-5.6-sol")
        .with_extensions(Arc::new(extensions.build()))
        .with_config(|config| {
            config.service_tier = Some("priority".to_string());
            config.multi_agent_v2.disable_native_tools = true;
            config
                .features
                .enable(Feature::MultiAgentV2)
                .expect("enable workers");
        })
        .build_with_auto_env(&server)
        .await?;
    let worker = add_worker(&test, &test.codex, "worker").await?;
    let worker_id = worker.startup_metadata().thread_id;
    let set_tier = async |thread: &CodexThread, tier: Option<&str>| {
        submit_thread_settings(
            thread,
            ThreadSettingsOverrides {
                service_tier: Some(tier.map(str::to_string)),
                ..Default::default()
            },
        )
        .await
    };
    set_tier(&worker, Some("flex")).await?;
    assert_eq!(
        test.thread_manager.try_evict_v2_thread(worker).await?,
        ThreadEvictionOutcome::Evicted,
    );
    set_tier(&test.codex, None).await?;
    test.thread_manager
        .ensure_multi_agent_v2_child_loaded(worker_id)
        .await?;
    let reloaded = test.thread_manager.get_thread(worker_id).await?;
    let request = mount_sse_once(&server, sse(vec![ev_completed("reloaded")])).await;
    send_task(&reloaded, "Finish the work.", TurnStartOptions::default()).await?;
    wait_for_event(&reloaded, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    assert_request_service_tier(&request, Some("flex"));
    Ok(())
}
