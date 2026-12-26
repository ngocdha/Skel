use anyhow::Result;
use codex_core::TurnInputRequest;
use codex_core::config::Config;
use codex_features::Feature;
use codex_history::RolloutItem;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::openai_models::MultiAgentMessages;
use codex_protocol::openai_models::MultiAgentModeMessages;
use codex_protocol::openai_models::MultiAgentRoleMessages;
use codex_protocol::openai_models::ReasoningEffort;
use codex_protocol::openai_models::ReasoningEffortPreset;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::MULTI_AGENT_MODE_OPEN_TAG;
use codex_protocol::protocol::MultiAgentVersion;
use codex_protocol::protocol::ThreadSettingsOverrides;
use codex_protocol::user_input::UserInput;
use core_test_support::responses::ResponsesRequest;
use core_test_support::responses::ev_completed;
use core_test_support::responses::ev_response_created;
use core_test_support::responses::mount_sse_once;
use core_test_support::responses::mount_sse_sequence;
use core_test_support::responses::sse;
use core_test_support::responses::start_mock_server;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use test_case::test_case;

const NO_SPAWN_TEXT: &str = "Any earlier instruction enabling proactive multi-agent delegation no longer applies. Do not spawn sub-agents unless the user or applicable AGENTS.md/skill instructions explicitly ask for sub-agents, delegation, or parallel agent work.";
const PROACTIVE_TEXT: &str = "Proactive multi-agent delegation is active.";
const CUSTOM_MODE_HINT_TEXT: &str = "Use the configured delegation policy.";
const CATALOG_MODE_HINT_TEXT: &str = "Use the model catalog delegation policy.";
const CATALOG_EXPLICIT_TEXT: &str = "Use explicit delegation from the model catalog.";
const CATALOG_PROACTIVE_TEXT: &str = "Use proactive delegation from the model catalog.";
const SECOND_MODEL_EXPLICIT_TEXT: &str = "Second model explicit mode.";
const SECOND_MODEL_PROACTIVE_TEXT: &str = "Second model proactive mode.";
const FIRST_MODEL_ROOT_ROLE_TEXT: &str = "First model root role.";
const SECOND_MODEL_ROOT_ROLE_TEXT: &str = "Second model root role.";
const ROOT_USAGE_HINT_TEXT: &str = "Root usage hint.";

#[derive(Clone, Copy, Debug)]
enum ModeHintSource {
    ConfiguredHint,
    CatalogHint,
}

fn set_multi_agent_mode(
    model_info: &mut ModelInfo,
    explicit: &str,
    proactive: Option<&str>,
    hint_text: Option<&str>,
    root_role: Option<&str>,
) {
    if let Some(model_messages) = model_info.model_messages.as_mut() {
        model_messages.multi_agent = Some(MultiAgentMessages {
            role: root_role.map(|root| MultiAgentRoleMessages {
                root: Some(root.into()),
                subagent: None,
            }),
            mode: Some(MultiAgentModeMessages {
                explicit: Some(explicit.into()),
                proactive: proactive.map(Into::into),
                hint_text: hint_text.map(Into::into),
            }),
        });
    }
}

fn add_ultra_reasoning(model_info: &mut ModelInfo) {
    model_info
        .supported_reasoning_levels
        .push(ReasoningEffortPreset {
            effort: ReasoningEffort::Ultra,
            description: "Ultra".to_string(),
        });
}

fn configure_multi_agent_v2(config: &mut Config) {
    config
        .features
        .enable(Feature::MultiAgentV2)
        .expect("test config should allow feature update");
}

// Configuring a custom mode hint also enables multi-agent V2 for the test.
fn configure_custom_mode_hint(config: &mut Config) {
    configure_multi_agent_v2(config);
    config.multi_agent_v2.multi_agent_mode_hint_text = Some(CUSTOM_MODE_HINT_TEXT.to_string());
}

fn configure_ultra(config: &mut Config) {
    configure_multi_agent_v2(config);
    config.model_reasoning_effort = Some(ReasoningEffort::Ultra);
}

fn developer_texts(input: &[Value]) -> Vec<&str> {
    input
        .iter()
        .filter(|item| item.get("role").and_then(Value::as_str) == Some("developer"))
        .filter_map(|item| item.get("content")?.as_array())
        .flatten()
        .filter_map(|content| content.get("text")?.as_str())
        .collect()
}

fn count_containing(texts: &[&str], target: &str) -> usize {
    texts.iter().filter(|text| text.contains(target)).count()
}

async fn submit_turn(
    codex: &codex_core::CodexThread,
    prompt: &str,
    effort: Option<ReasoningEffort>,
) -> Result<()> {
    codex
        .start_or_steer_turn(
            TurnInputRequest::user_input(vec![UserInput::Text {
                text: prompt.to_string(),
                text_elements: Vec::new(),
            }])
            .with_thread_settings(ThreadSettingsOverrides {
                effort: effort.map(Some),
                ..Default::default()
            }),
        )
        .await?;
    wait_for_event(codex, |event| matches!(event, EventMsg::TurnComplete(_))).await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ultra_reasoning_uses_highest_non_ultra_and_proactive_mode() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let response = mount_sse_once(
        &server,
        sse(vec![ev_response_created("resp-1"), ev_completed("resp-1")]),
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.4", add_ultra_reasoning)
        .with_config(configure_ultra)
        .build(&server)
        .await?;

    submit_turn(&test.codex, "hello", /*effort*/ None).await?;

    let request = response.single_request();
    assert_eq!(
        request.body_json()["reasoning"]["effort"].as_str(),
        Some("xhigh")
    );
    let input = request.input();
    let texts = developer_texts(&input);
    assert_eq!(
        (
            count_containing(&texts, NO_SPAWN_TEXT),
            count_containing(&texts, PROACTIVE_TEXT),
        ),
        (0, 1)
    );

    Ok(())
}

#[test_case(ModeHintSource::ConfiguredHint, false; "configured hint overrides catalog")]
#[test_case(ModeHintSource::ConfiguredHint, true; "configured hint overrides hosted default")]
#[test_case(ModeHintSource::CatalogHint, false; "catalog hint overrides reasoning effort")]
#[test_case(ModeHintSource::CatalogHint, true; "hosted default overrides catalog")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mode_hints_override_reasoning_effort(
    source: ModeHintSource,
    disable_native_tools: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        (1..=2)
            .map(|index| {
                sse(vec![
                    ev_response_created(&format!("resp-{index}")),
                    ev_completed(&format!("resp-{index}")),
                ])
            })
            .collect(),
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.4", |model_info| {
            add_ultra_reasoning(model_info);
            set_multi_agent_mode(
                model_info,
                CATALOG_EXPLICIT_TEXT,
                Some(CATALOG_PROACTIVE_TEXT),
                Some(CATALOG_MODE_HINT_TEXT),
                /*root_role*/ None,
            );
        })
        .with_config(move |config| {
            match source {
                ModeHintSource::ConfiguredHint => configure_custom_mode_hint(config),
                ModeHintSource::CatalogHint => configure_multi_agent_v2(config),
            }
            config.multi_agent_v2.disable_native_tools = disable_native_tools;
        })
        .build(&server)
        .await?;
    submit_turn(&test.codex, "explicit", Some(ReasoningEffort::High)).await?;
    submit_turn(&test.codex, "proactive", Some(ReasoningEffort::Ultra)).await?;

    let requests = responses.requests();
    let first_input = requests[0].input();
    let first_texts = developer_texts(&first_input);
    let second_input = requests[1].input();
    let second_texts = developer_texts(&second_input);
    let (expected_hint, suppressed_hint) = match source {
        ModeHintSource::ConfiguredHint => (CUSTOM_MODE_HINT_TEXT, CATALOG_MODE_HINT_TEXT),
        ModeHintSource::CatalogHint if disable_native_tools => (
            "read the full multi-agent skill using its listed package locator",
            CATALOG_MODE_HINT_TEXT,
        ),
        ModeHintSource::CatalogHint => (CATALOG_MODE_HINT_TEXT, CATALOG_EXPLICIT_TEXT),
    };
    let hosted_default = disable_native_tools && matches!(source, ModeHintSource::CatalogHint);
    for (index, texts) in [&first_texts, &second_texts].into_iter().enumerate() {
        let proactive = usize::from(hosted_default && index == 1);
        assert_eq!(
            (
                count_containing(texts, expected_hint),
                count_containing(texts, "read the full multi-agent skill"),
                count_containing(texts, NO_SPAWN_TEXT),
                count_containing(texts, PROACTIVE_TEXT),
                count_containing(texts, "using multi-agent tools"),
                count_containing(texts, "using collaboration tools"),
                count_containing(texts, CATALOG_PROACTIVE_TEXT),
            ),
            (
                1 + proactive,
                usize::from(disable_native_tools) + proactive,
                usize::from(hosted_default),
                proactive,
                proactive,
                0,
                0
            )
        );
        assert_eq!(count_containing(texts, suppressed_hint), 0);
    }

    Ok(())
}

#[test_case(ReasoningEffort::Ultra, Some(CATALOG_PROACTIVE_TEXT), Some(CATALOG_PROACTIVE_TEXT); "ultra uses proactive override")]
#[test_case(ReasoningEffort::High, Some(CATALOG_PROACTIVE_TEXT), Some(CATALOG_EXPLICIT_TEXT); "non ultra ignores proactive override")]
#[test_case(ReasoningEffort::Ultra, None, Some(PROACTIVE_TEXT); "ultra falls back to built in")]
#[test_case(ReasoningEffort::Ultra, Some(""), None; "empty proactive suppresses ultra mode")]
#[test_case(ReasoningEffort::High, Some(""), Some(CATALOG_EXPLICIT_TEXT); "empty proactive leaves non ultra unchanged")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_proactive_mode_is_ultra_only(
    effort: ReasoningEffort,
    proactive: Option<&'static str>,
    expected_hint: Option<&str>,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let response = mount_sse_once(
        &server,
        sse(vec![ev_response_created("resp-1"), ev_completed("resp-1")]),
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.4", move |model_info| {
            add_ultra_reasoning(model_info);
            set_multi_agent_mode(
                model_info,
                CATALOG_EXPLICIT_TEXT,
                proactive,
                /*hint_text*/ None,
                /*root_role*/ None,
            );
        })
        .with_config(configure_multi_agent_v2)
        .build_with_auto_env(&server)
        .await?;

    submit_turn(&test.codex, "hello", Some(effort)).await?;

    let input = response.single_request().input();
    let texts = developer_texts(&input);
    assert_eq!(
        count_containing(&texts, MULTI_AGENT_MODE_OPEN_TAG),
        usize::from(expected_hint.is_some())
    );
    if let Some(expected_hint) = expected_hint {
        assert_eq!(count_containing(&texts, expected_hint), 1);
    }
    assert_eq!(
        count_containing(&texts, CATALOG_PROACTIVE_TEXT),
        usize::from(expected_hint == Some(CATALOG_PROACTIVE_TEXT))
    );

    Ok(())
}

#[test_case(ReasoningEffort::High, [CATALOG_EXPLICIT_TEXT, SECOND_MODEL_EXPLICIT_TEXT]; "explicit mode")]
#[test_case(ReasoningEffort::Ultra, [CATALOG_PROACTIVE_TEXT, SECOND_MODEL_PROACTIVE_TEXT]; "proactive mode")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_switch_refreshes_catalog_role_and_mode(
    effort: ReasoningEffort,
    expected_hints: [&str; 2],
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        (1..=2)
            .map(|index| {
                sse(vec![
                    ev_response_created(&format!("resp-{index}")),
                    ev_completed(&format!("resp-{index}")),
                ])
            })
            .collect(),
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.2", |model_info| {
            add_ultra_reasoning(model_info);
            set_multi_agent_mode(
                model_info,
                SECOND_MODEL_EXPLICIT_TEXT,
                Some(SECOND_MODEL_PROACTIVE_TEXT),
                /*hint_text*/ None,
                Some(SECOND_MODEL_ROOT_ROLE_TEXT),
            );
        })
        .with_model_info_override("gpt-5.4", |model_info| {
            add_ultra_reasoning(model_info);
            set_multi_agent_mode(
                model_info,
                CATALOG_EXPLICIT_TEXT,
                Some(CATALOG_PROACTIVE_TEXT),
                /*hint_text*/ None,
                Some(FIRST_MODEL_ROOT_ROLE_TEXT),
            );
        })
        .with_config(configure_multi_agent_v2)
        .build_with_auto_env(&server)
        .await?;
    submit_turn(&test.codex, "first model", Some(effort.clone())).await?;
    core_test_support::submit_thread_settings(
        &test.codex,
        ThreadSettingsOverrides {
            model: Some("gpt-5.2".to_string()),
            ..Default::default()
        },
    )
    .await?;
    submit_turn(&test.codex, "second model", Some(effort)).await?;

    let requests = responses.requests();
    for (index, request) in requests.iter().enumerate() {
        let input = request.input();
        let texts = developer_texts(&input);
        assert_eq!(
            (
                count_containing(&texts, expected_hints[0]),
                count_containing(&texts, expected_hints[1]),
                count_containing(&texts, NO_SPAWN_TEXT),
                count_containing(&texts, PROACTIVE_TEXT),
            ),
            (1, usize::from(index == 1), 0, 0)
        );
    }

    let developer_messages = requests[1].message_input_text_groups("developer");
    let [first_role_position, second_role_position] =
        [FIRST_MODEL_ROOT_ROLE_TEXT, SECOND_MODEL_ROOT_ROLE_TEXT].map(|role| {
            developer_messages
                .iter()
                .position(|group| {
                    matches!(
                        group.as_slice(),
                        [text] if text.starts_with("<multi_agent_role>")
                            && text.ends_with("</multi_agent_role>")
                            && text.contains(role)
                    )
                })
                .expect("catalog root role should be a standalone marked developer message")
        });
    let active_mode_position = developer_messages
        .iter()
        .rposition(|group| {
            group
                .iter()
                .any(|text| text.contains(MULTI_AGENT_MODE_OPEN_TAG))
        })
        .expect("active multi-agent mode should be present");
    assert!(
        first_role_position < second_role_position && second_role_position < active_mode_position,
        "catalog root roles should remain ordered before the active mode: {developer_messages:?}"
    );

    Ok(())
}

#[test_case(ReasoningEffort::High, false; "explicit mode")]
#[test_case(ReasoningEffort::Ultra, false; "proactive mode")]
#[test_case(ReasoningEffort::Ultra, true; "hosted skill guidance only")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn empty_configured_mode_hint_suppresses_delegation_policy(
    effort: ReasoningEffort,
    hosted: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let response = mount_sse_once(
        &server,
        sse(vec![ev_response_created("resp-1"), ev_completed("resp-1")]),
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.4", |model_info| {
            add_ultra_reasoning(model_info);
            set_multi_agent_mode(
                model_info,
                CATALOG_EXPLICIT_TEXT,
                Some(CATALOG_PROACTIVE_TEXT),
                Some(CATALOG_MODE_HINT_TEXT),
                /*root_role*/ None,
            );
        })
        .with_config(move |config| {
            configure_multi_agent_v2(config);
            config.multi_agent_v2.disable_native_tools = hosted;
            config.multi_agent_v2.multi_agent_mode_hint_text = Some(String::new());
        })
        .build_with_auto_env(&server)
        .await?;

    submit_turn(&test.codex, "hello", Some(effort)).await?;

    let input = response.single_request().input();
    let texts = developer_texts(&input);
    assert_eq!(
        (
            count_containing(&texts, MULTI_AGENT_MODE_OPEN_TAG),
            count_containing(&texts, "read the full multi-agent skill"),
            count_containing(&texts, NO_SPAWN_TEXT),
            count_containing(&texts, PROACTIVE_TEXT),
        ),
        (usize::from(hosted), usize::from(hosted), 0, 0)
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changing_configured_mode_hint_to_empty_emits_no_update() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        (1..=2)
            .map(|index| {
                sse(vec![
                    ev_response_created(&format!("resp-{index}")),
                    ev_completed(&format!("resp-{index}")),
                ])
            })
            .collect(),
    )
    .await;
    let initial = test_codex()
        .with_config(configure_custom_mode_hint)
        .build(&server)
        .await?;

    submit_turn(&initial.codex, "before resume", /*effort*/ None).await?;

    let mut resume_builder = test_codex().with_config(|config| {
        configure_multi_agent_v2(config);
        config.multi_agent_v2.multi_agent_mode_hint_text = Some(String::new());
    });
    let resumed = resume_builder.restart(&server, &initial).await?;
    drop(initial);
    submit_turn(&resumed.codex, "after resume", /*effort*/ None).await?;

    let requests = responses.requests();
    let first_input = requests[0].input();
    let first_texts = developer_texts(&first_input);
    let resumed_input = requests[1].input();
    let resumed_texts = developer_texts(&resumed_input);
    assert_eq!(
        (
            count_containing(&first_texts, MULTI_AGENT_MODE_OPEN_TAG),
            count_containing(&resumed_texts, MULTI_AGENT_MODE_OPEN_TAG),
            count_containing(&resumed_texts, CUSTOM_MODE_HINT_TEXT),
        ),
        (1, 1, 1)
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_mode_change_appends_mode_without_reappending_usage_hint() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        (1..=2)
            .map(|index| {
                sse(vec![
                    ev_response_created(&format!("resp-{index}")),
                    ev_completed(&format!("resp-{index}")),
                ])
            })
            .collect(),
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.4", add_ultra_reasoning)
        .with_config(|config| {
            configure_ultra(config);
            config.multi_agent_v2.root_agent_usage_hint_text =
                Some(ROOT_USAGE_HINT_TEXT.to_string());
        })
        .build_with_auto_env(&server)
        .await?;
    let rollout_path = test
        .session_configured
        .rollout_path
        .clone()
        .expect("rollout path");

    submit_turn(&test.codex, "proactive", /*effort*/ None).await?;
    submit_turn(&test.codex, "explicit", Some(ReasoningEffort::High)).await?;

    let requests = responses.requests();
    let first_input = requests[0].input();
    let first_texts = developer_texts(&first_input);
    let hint_index = first_texts
        .iter()
        .position(|text| text.contains(ROOT_USAGE_HINT_TEXT))
        .expect("initial usage hint");
    let mode_index = first_texts
        .iter()
        .position(|text| text.contains(PROACTIVE_TEXT))
        .expect("initial proactive mode");
    assert!(hint_index < mode_index);

    let second_input = requests[1].input();
    let second_texts = developer_texts(&second_input);
    assert_eq!(
        (
            count_containing(&second_texts, ROOT_USAGE_HINT_TEXT),
            count_containing(&second_texts, PROACTIVE_TEXT),
            count_containing(&second_texts, NO_SPAWN_TEXT),
        ),
        (1, 1, 1),
    );
    test.codex.ensure_rollout_materialized().await;
    test.codex.flush_rollout().await?;
    let rollout_values = std::fs::read_to_string(rollout_path)?
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<serde_json::Result<Vec<_>>>()?;
    let recorded_modes = rollout_values
        .iter()
        .filter(|value| value.get("type").and_then(Value::as_str) == Some("world_state"))
        .filter_map(|value| {
            value
                .pointer("/payload/state/multi_agent_mode/mode")
                .cloned()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        recorded_modes,
        [json!("proactive"), json!("explicitRequestOnly")]
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leaving_ultra_after_cold_resume_emits_explicit_mode() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        (1..=2)
            .map(|index| {
                sse(vec![
                    ev_response_created(&format!("resp-{index}")),
                    ev_completed(&format!("resp-{index}")),
                ])
            })
            .collect(),
    )
    .await;
    let initial = test_codex()
        .with_model_info_override("gpt-5.4", add_ultra_reasoning)
        .with_config(configure_ultra)
        .build(&server)
        .await?;

    submit_turn(&initial.codex, "before resume", /*effort*/ None).await?;

    let mut resume_builder = test_codex()
        .with_model_info_override("gpt-5.4", add_ultra_reasoning)
        .with_config(configure_ultra);
    let resumed = resume_builder.restart(&server, &initial).await?;
    drop(initial);
    submit_turn(&resumed.codex, "after resume", Some(ReasoningEffort::High)).await?;

    let requests = responses.requests();
    assert_eq!(
        (
            requests[0].body_json()["reasoning"]["effort"]
                .as_str()
                .map(str::to_string),
            requests[1].body_json()["reasoning"]["effort"]
                .as_str()
                .map(str::to_string),
        ),
        (Some("xhigh".to_string()), Some("high".to_string()))
    );
    let resumed_input = requests[1].input();
    let texts = developer_texts(&resumed_input);
    assert_eq!(
        (
            count_containing(&texts, MULTI_AGENT_MODE_OPEN_TAG),
            count_containing(&texts, NO_SPAWN_TEXT),
            count_containing(&texts, PROACTIVE_TEXT),
        ),
        (2, 1, 1)
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disabling_hosted_multi_agent_after_cold_resume_resets_proactive_mode() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        (1..=2)
            .map(|index| {
                sse(vec![
                    ev_response_created(&format!("resp-{index}")),
                    ev_completed(&format!("resp-{index}")),
                ])
            })
            .collect(),
    )
    .await;
    let initial = test_codex()
        .with_model_info_override("gpt-5.4", add_ultra_reasoning)
        .with_config(|config| {
            configure_ultra(config);
            config.multi_agent_v2.disable_native_tools = true;
        })
        .build_with_auto_env(&server)
        .await?;
    submit_turn(&initial.codex, "before resume", /*effort*/ None).await?;

    let mut resume_builder = test_codex()
        .with_model_info_override("gpt-5.4", add_ultra_reasoning)
        .with_config(|config| {
            config.model_reasoning_effort = Some(ReasoningEffort::Ultra);
            config.multi_agent_v2.disable_native_tools = true;
            config.agents_enabled = false;
            config
                .features
                .disable(Feature::MultiAgentV2)
                .expect("test config should allow feature update");
        });
    let resumed = resume_builder
        .restart_with_auto_env(&server, &initial)
        .await?;
    drop(initial);
    submit_turn(&resumed.codex, "after resume", /*effort*/ None).await?;

    let requests = responses.requests();
    let first_input = requests[0].input();
    let first_texts = developer_texts(&first_input);
    assert_eq!(count_containing(&first_texts, PROACTIVE_TEXT), 1);
    assert_eq!(count_containing(&first_texts, "using multi-agent tools"), 1);

    let resumed_input = requests[1].input();
    let resumed_texts = developer_texts(&resumed_input);
    let mut modes = resumed_texts
        .into_iter()
        .filter(|text| text.contains(MULTI_AGENT_MODE_OPEN_TAG));
    assert!(
        modes
            .next()
            .expect("retained mode")
            .contains(PROACTIVE_TEXT)
    );
    assert!(modes.next().expect("reset mode").contains(NO_SPAWN_TEXT));
    assert_eq!(modes.next(), None);

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ultra_on_multi_agent_v1_uses_highest_non_ultra_without_mode_instructions() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let response = mount_sse_once(
        &server,
        sse(vec![ev_response_created("resp-1"), ev_completed("resp-1")]),
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.4", add_ultra_reasoning)
        .with_config(|config| {
            config.agents_enabled = true;
            config.model_reasoning_effort = Some(ReasoningEffort::Ultra);
        })
        .build(&server)
        .await?;

    submit_turn(&test.codex, "hello", /*effort*/ None).await?;
    assert_eq!(
        test.codex.multi_agent_version(),
        Some(MultiAgentVersion::V1)
    );

    let request = response.single_request();
    assert_eq!(
        request.body_json()["reasoning"]["effort"].as_str(),
        Some("xhigh")
    );
    let input = request.input();
    let texts = developer_texts(&input);
    assert_eq!(count_containing(&texts, MULTI_AGENT_MODE_OPEN_TAG), 0);

    Ok(())
}

fn resolved_root_usage_hint(config: &Config, request: &ResponsesRequest) -> String {
    if let Some(configured) = config.multi_agent_v2.root_agent_usage_hint_text.as_deref() {
        return format!("<multi_agent_role>{configured}</multi_agent_role>");
    }

    request
        .message_input_text_groups("developer")
        .into_iter()
        .rev()
        .find_map(|group| {
            (group.len() == 1 && group[0].contains("available concurrency slots"))
                .then(|| group[0].clone())
        })
        .expect("resolved root usage hint should be a standalone developer message")
}

/// Wait guidance belongs to overridable developer instructions.
#[test_case(None, true; "default developer instructions include wait guidance")]
#[test_case(Some("Custom root instructions."), false; "custom developer instructions replace wait guidance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_agent_v2_wait_guidance_uses_overridable_developer_instructions(
    root_agent_usage_hint_text: Option<&str>,
    expected_wait_guidance: bool,
) -> Result<()> {
    let root_agent_usage_hint_text = root_agent_usage_hint_text.map(str::to_string);
    let server = start_mock_server().await;
    let response = mount_sse_once(
        &server,
        sse(vec![ev_response_created("resp1"), ev_completed("resp1")]),
    )
    .await;
    let test = test_codex()
        .with_config(move |config| {
            config
                .features
                .enable(Feature::MultiAgentV2)
                .expect("test config should allow feature update");
            if let Some(root_agent_usage_hint_text) = root_agent_usage_hint_text {
                config.multi_agent_v2.root_agent_usage_hint_text = Some(root_agent_usage_hint_text);
            }
        })
        .build_with_auto_env(&server)
        .await?;

    test.submit_turn("hello").await?;

    let request = response.single_request();
    let developer_messages = request.message_input_texts("developer");
    let has_wait_guidance = developer_messages.iter().any(|message| {
        message.contains(
            "When calling `wait_agent`, prefer longer waits (minutes) to avoid busy polling.",
        )
    });
    assert_eq!(has_wait_guidance, expected_wait_guidance);

    Ok(())
}

/// Resumed legacy threads receive current usage hints once, before their active mode.
/// Configured hint overrides and disabled wait tools must retain their existing semantics.
#[test_case(true, None, true; "legacy resume restores default wait guidance")]
#[test_case(true, Some("Custom root instructions."), false; "legacy resume preserves custom usage hints")]
#[test_case(true, Some("Legacy root instructions."), false; "legacy resume preserves unchanged custom usage hints")]
#[test_case(false, None, false; "legacy resume omits disabled wait guidance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_agent_v2_cold_resume_refreshes_legacy_usage_hints_once(
    wait_agent_enabled: bool,
    resumed_root_agent_usage_hint_text: Option<&str>,
    expected_wait_guidance: bool,
) -> Result<()> {
    let resumed_root_agent_usage_hint_text = resumed_root_agent_usage_hint_text.map(str::to_string);
    let legacy_root_agent_usage_hint_text = "Legacy root instructions.";
    let wait_guidance =
        "When calling `wait_agent`, prefer longer waits (minutes) to avoid busy polling.";
    let config_toml = format!(
        "[features.multi_agent_v2]\nenabled = true\nwait_agent_enabled = {wait_agent_enabled}\n"
    );
    let server = start_mock_server().await;
    let initial_response = mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-initial"),
            ev_completed("resp-initial"),
        ]),
    )
    .await;
    let initial = test_codex()
        .with_pre_build_hook(move |home| {
            std::fs::write(home.join("config.toml"), &config_toml)
                .expect("write multi-agent configuration");
        })
        .with_config(move |config| {
            config.multi_agent_v2.root_agent_usage_hint_text =
                Some(legacy_root_agent_usage_hint_text.to_string());
        })
        .build_with_auto_env(&server)
        .await?;

    initial.submit_turn("before upgrading").await?;

    let initial_request = initial_response.single_request();
    let tagged_legacy_hint = resolved_root_usage_hint(&initial.config, &initial_request);
    assert!(
        initial_request
            .message_input_text_groups("developer")
            .iter()
            .any(|group| group.len() == 1 && group[0] == tagged_legacy_hint),
        "legacy usage hint should be its own developer message"
    );
    assert!(
        !initial_request
            .message_input_texts("developer")
            .iter()
            .any(|message| message.contains(wait_guidance)),
        "legacy rollout should not already contain wait guidance"
    );

    let home = initial.home.clone();
    let rollout_path = initial
        .session_configured
        .rollout_path
        .clone()
        .expect("initial session should have a rollout path");
    initial.codex.shutdown_and_wait().await?;

    let mut removed_recorded_usage_hint = false;
    let mut removed_usage_hint_presence = false;
    let legacy_rollout = std::fs::read_to_string(&rollout_path)?
        .replace(&tagged_legacy_hint, legacy_root_agent_usage_hint_text)
        .lines()
        .map(codex_rollout::parse_rollout_line)
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .map(|mut line| {
            if let RolloutItem::WorldState(world_state) = &mut line.item {
                let state = &mut world_state.state;
                removed_recorded_usage_hint |= state.remove("multi_agent_usage_hint").is_some();
                if let Some(mode) = state
                    .get_mut("multi_agent_mode")
                    .and_then(Value::as_object_mut)
                {
                    removed_usage_hint_presence |= mode.remove("usage_hint_hash").is_some();
                }
            }
            serde_json::to_string(&line)
        })
        .collect::<std::result::Result<Vec<_>, _>>()?
        .join("\n");
    assert!(
        removed_recorded_usage_hint,
        "initial rollout should contain a usage-hint world-state section"
    );
    assert!(
        removed_usage_hint_presence,
        "initial rollout should record usage-hint presence on its active mode"
    );
    std::fs::write(&rollout_path, format!("{legacy_rollout}\n"))?;

    let resumed_responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-resumed-first"),
                ev_completed("resp-resumed-first"),
            ]),
            sse(vec![
                ev_response_created("resp-resumed-second"),
                ev_completed("resp-resumed-second"),
            ]),
        ],
    )
    .await;
    let mut resumed_builder = test_codex().with_config(move |config| {
        if let Some(root_agent_usage_hint_text) = resumed_root_agent_usage_hint_text {
            config.multi_agent_v2.root_agent_usage_hint_text = Some(root_agent_usage_hint_text);
        }
    });
    let resumed = resumed_builder.resume(&server, home, rollout_path).await?;

    resumed.submit_turn("first turn after upgrading").await?;
    resumed.submit_turn("second turn after upgrading").await?;

    let requests = resumed_responses.requests();
    assert_eq!(requests.len(), 2);
    let current_usage_hint = resolved_root_usage_hint(&resumed.config, &requests[0]);
    for request in &requests {
        let developer_messages = request.message_input_text_groups("developer");
        let current_usage_hint_positions = developer_messages
            .iter()
            .enumerate()
            .filter_map(|(index, group)| {
                (group.len() == 1 && group[0] == current_usage_hint).then_some(index)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            current_usage_hint_positions.len(),
            1,
            "current usage hint should appear exactly once as a standalone developer message: \
             {developer_messages:?}"
        );
        let active_mode_position = developer_messages
            .iter()
            .rposition(|group| {
                group
                    .iter()
                    .any(|message| message.contains(MULTI_AGENT_MODE_OPEN_TAG))
            })
            .expect("resumed context should include an active multi-agent mode");
        assert!(
            current_usage_hint_positions[0] < active_mode_position,
            "active mode must follow the current usage hint: {developer_messages:?}"
        );
        let wait_guidance_count = developer_messages
            .iter()
            .flatten()
            .filter(|message| message.contains(wait_guidance))
            .count();
        assert_eq!(
            wait_guidance_count,
            usize::from(expected_wait_guidance),
            "wait guidance must follow configured tool availability and usage-hint overrides"
        );
    }

    Ok(())
}

/// Resuming after wait-tool availability changes must refresh stale usage guidance once.
/// The active multi-agent mode must remain after the updated instructions.
#[test_case(true, false; "disabled wait agent invalidates prior guidance")]
#[test_case(false, true; "enabled wait agent adds current guidance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_agent_v2_resume_refreshes_changed_wait_guidance(
    initial_wait_agent_enabled: bool,
    resumed_wait_agent_enabled: bool,
) -> Result<()> {
    let wait_guidance =
        "When calling `wait_agent`, prefer longer waits (minutes) to avoid busy polling.";
    let initial_config_toml = format!(
        "[features.multi_agent_v2]\nenabled = true\nwait_agent_enabled = {initial_wait_agent_enabled}\n"
    );
    let server = start_mock_server().await;
    let initial_response = mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-initial"),
            ev_completed("resp-initial"),
        ]),
    )
    .await;
    let initial = test_codex()
        .with_pre_build_hook(move |home| {
            std::fs::write(home.join("config.toml"), &initial_config_toml)
                .expect("write initial multi-agent configuration");
        })
        .build_with_auto_env(&server)
        .await?;

    initial
        .submit_turn("before changing wait-agent availability")
        .await?;

    assert_eq!(
        initial_response
            .single_request()
            .message_input_texts("developer")
            .iter()
            .any(|text| text.contains(wait_guidance)),
        initial_wait_agent_enabled
    );

    let home = initial.home.clone();
    let rollout_path = initial
        .session_configured
        .rollout_path
        .clone()
        .expect("initial session should have a rollout path");
    initial.codex.shutdown_and_wait().await?;
    std::fs::write(
        home.path().join("config.toml"),
        format!(
            "[features.multi_agent_v2]\nenabled = true\nwait_agent_enabled = {resumed_wait_agent_enabled}\n"
        ),
    )?;

    let resumed_responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-resumed-first"),
                ev_completed("resp-resumed-first"),
            ]),
            sse(vec![
                ev_response_created("resp-resumed-second"),
                ev_completed("resp-resumed-second"),
            ]),
        ],
    )
    .await;
    let resumed = test_codex().resume(&server, home, rollout_path).await?;

    resumed
        .submit_turn("first turn with updated wait-agent availability")
        .await?;
    resumed
        .submit_turn("second turn with updated wait-agent availability")
        .await?;

    let requests = resumed_responses.requests();
    assert_eq!(requests.len(), 2);
    let current_usage_hint = resolved_root_usage_hint(&resumed.config, &requests[0]);
    for request in &requests {
        let developer_messages = request.message_input_text_groups("developer");
        let current_usage_hint_positions = developer_messages
            .iter()
            .enumerate()
            .filter_map(|(index, group)| {
                (group.len() == 1 && group[0] == current_usage_hint).then_some(index)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            current_usage_hint_positions.len(),
            1,
            "current usage hint should refresh earlier guidance exactly once: \
             {developer_messages:?}"
        );
        let current_usage_hint_position = current_usage_hint_positions[0];
        let current_usage_message = &developer_messages[current_usage_hint_position][0];
        assert_eq!(
            current_usage_message.contains(wait_guidance),
            resumed_wait_agent_enabled
        );
        let active_mode_position = developer_messages
            .iter()
            .rposition(|group| {
                group
                    .iter()
                    .any(|message| message.contains(MULTI_AGENT_MODE_OPEN_TAG))
            })
            .expect("resumed context should include an active multi-agent mode");
        assert!(
            current_usage_hint_position < active_mode_position,
            "active mode must follow updated usage instructions: {developer_messages:?}"
        );
    }

    Ok(())
}
