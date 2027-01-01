//! Checks that Guardian's own provider stays separate from the one of the conversation.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use anyhow::Result;
use codex_config::FeatureRequirementsToml;
use codex_config::RequirementSource;
use codex_config::Sourced;
use codex_core::config::Config;
use codex_core::config::Constrained;
use codex_core::config::GuardianInferenceProvider;
use codex_core::config::ManagedFeatures;
use codex_core::context::NodeReplReviewEvidence;
use codex_features::Feature;
use codex_history::CodexHarnessMetadata;
use codex_history::CompactedItem;
use codex_history::ResponseItemEnvelope;
use codex_history::RolloutItem;
use codex_login::CodexAuth;
use codex_protocol::ResponseItemId;
use codex_protocol::config_types::ApprovalsReviewer;
use codex_protocol::models::ImageReference;
use codex_protocol::models::PermissionProfile;
use codex_protocol::models::ResponseItem;
use codex_protocol::openai_models::GuardianModelPolicy;
use codex_protocol::openai_models::GuardianReviewMode;
use codex_protocol::openai_models::InputModality;
use codex_protocol::openai_models::ModelsResponse;
use codex_protocol::protocol::AskForApproval;
use codex_protocol::request_permissions::RequestPermissionsResponse;
use codex_protocol::user_input::UserInput;
use core_test_support::responses;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed;
use core_test_support::responses::ev_function_call;
use core_test_support::responses::ev_response_created;
use core_test_support::responses::sse;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::TestCodex;
use core_test_support::test_codex::test_codex;
use pretty_assertions::assert_eq;
use serde_json::json;
use test_case::test_case;
use tokio::time::timeout;
use wiremock::MockServer;
use wiremock::Request;

const BYO_ACTOR_MODEL: &str = "external-actor";
const LUNA_MODEL: &str = "gpt-5.6-luna";
const GUARDIAN_SCREENSHOT: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
const BYO_HEADERS: [(&str, &str); 2] = [
    ("x-byo-key", "actor-only"),
    ("authorization", "Bearer actor-only"),
];

#[test_case(ApprovalsReviewer::User, AskForApproval::OnRequest, PermissionProfile::read_only(); "user_approvals")]
#[test_case(ApprovalsReviewer::AutoReview, AskForApproval::Never, PermissionProfile::Disabled; "full_access")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compacted_cold_resume_respects_guardian_provider_override(
    reviewer: ApprovalsReviewer,
    approval_policy: AskForApproval,
    profile: PermissionProfile,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let actor = responses::start_mock_server().await;
    let guardian = responses::start_mock_server().await;
    let guardian_url = format!("{}/v1", guardian.uri());
    let builder = || {
        let guardian_url = guardian_url.clone();
        let profile = profile.clone();
        test_codex()
            .with_model_info_override(BYO_ACTOR_MODEL, |model| {
                model.guardian = Some(GuardianModelPolicy {
                    computer_use: Some(GuardianReviewMode::Adaptive),
                    ..Default::default()
                });
            })
            .with_config(move |config| {
                configure_explicit_guardian_provider(config, &guardian_url);
                pin_guardian_parent_compaction_reuse(config);
                config.guardian_policy_config = None;
                config.approvals_reviewer = reviewer;
                config.permissions.approval_policy = Constrained::allow_any(approval_policy);
                config
                    .permissions
                    .set_permission_profile(profile)
                    .expect("set permissions");
            })
    };
    let test = builder().build_with_auto_env(&actor).await?;
    let mut compacted: CompactedItem = serde_json::from_value(json!({"message": ""}))?;
    compacted.replacement_history = Some(vec![ResponseItemEnvelope {
        item: ResponseItem::Compaction {
            id: Some(ResponseItemId::with_suffix("cmp", "checkpoint")),
            encrypted_content: "opaque checkpoint".to_owned(),
            internal_chat_message_metadata_passthrough: None,
        },
        metadata: Some(CodexHarnessMetadata {
            compaction_model_hash: Some("reviewer".to_owned()),
            ..Default::default()
        }),
    }]);
    test.codex.ensure_rollout_materialized().await;
    test.codex
        .append_rollout_items(&[RolloutItem::Compacted(Box::new(compacted))])
        .await?;
    let resumed = builder().restart_with_auto_env(&actor, &test).await?;
    let snapshot = resumed.codex.conversation_history_snapshot().await;
    let checkpoint = snapshot
        .latest_compaction()
        .context("restored opaque checkpoint")?;
    assert!(checkpoint.is_usable());
    assert!(snapshot.uses_independent_review_history());
    assert!(
        resumed
            .codex
            .config()
            .await
            .features
            .enabled(Feature::GuardianReuseParentCompaction),
        "the managed feature must remain enabled",
    );
    resumed.codex.shutdown_and_wait().await?;
    assert!(
        guardian
            .received_requests()
            .await
            .expect("record Guardian requests")
            .is_empty(),
        "compacted cold resume should not request Guardian /models"
    );
    Ok(())
}

fn pin_guardian_parent_compaction_reuse(config: &mut Config) {
    config.features = ManagedFeatures::from_configured_with_warnings(
        config.features.get().clone(),
        Some(Sourced::new(
            FeatureRequirementsToml {
                entries: BTreeMap::from([(
                    Feature::GuardianReuseParentCompaction.key().to_owned(),
                    true,
                )]),
                ..Default::default()
            },
            RequirementSource::EnterpriseManaged {
                id: "test".to_owned(),
                name: "test".to_owned(),
            },
        )),
        &mut Vec::new(),
    )
    .expect("pin parent compaction reuse");
}

fn configure_explicit_guardian_provider(config: &mut Config, guardian_url: &str) {
    let mut provider = config.model_provider.clone();
    provider.base_url = Some(guardian_url.to_owned());
    provider.model_catalog_url = Some(format!("{guardian_url}/models").into());
    provider.supports_websockets = false;
    provider.http_headers = None;
    config.guardian_model_provider = Some(Arc::new(GuardianInferenceProvider {
        id: "responsesapi".to_owned(),
        info: provider,
    }));
}

#[test_case(BYO_ACTOR_MODEL, None, false; "different_model_names_at_start")]
#[test_case(LUNA_MODEL, Some(11_000), true; "same_model_name_after_start_and_cold_resume")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_guardian_provider_is_separate(
    actor_model_name: &'static str,
    actor_context_window: Option<i64>,
    cold_resume: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let actor = responses::start_mock_server().await;
    let guardian = MockServer::start().await;
    let guardian_url = format!("{}/v1", guardian.uri());
    let chatgpt = actor_model_name != LUNA_MODEL;
    let reviewer_model_name = if chatgpt {
        "codex-auto-review"
    } else {
        LUNA_MODEL
    };
    let guardian_auth = if chatgpt {
        "Bearer Access Token"
    } else {
        "Bearer dummy"
    };
    let mut reviewer_model = codex_models_manager::bundled_models_response()?
        .models
        .into_iter()
        .find(|model| model.slug == LUNA_MODEL)
        .expect("bundled Luna model");
    reviewer_model.guardian = Some(GuardianModelPolicy {
        permissions: Some(GuardianReviewMode::Adaptive),
        ..Default::default()
    });
    reviewer_model.supported_in_api = true;
    reviewer_model.use_responses_lite = false;
    reviewer_model.input_modalities = vec![InputModality::Text, InputModality::Image];
    let messages = reviewer_model.model_messages.get_or_insert_default();
    messages.auto_review = Some(
        serde_json::from_value(json!({"policy": "Trusted Guardian catalog policy."}))
            .expect("catalog policy"),
    );
    let mut models = vec![reviewer_model.clone()];
    if chatgpt {
        models[0]
            .model_messages
            .as_mut()
            .expect("other model's messages")
            .auto_review
            .as_mut()
            .expect("other model's policy")
            .policy = Some("Other model's policy that must not authorize actions.".into());
        reviewer_model.slug = reviewer_model_name.to_owned();
        models.push(reviewer_model);
    }
    let catalog = ModelsResponse { models };
    responses::mount_models_once(&guardian, catalog.clone()).await;

    let builder = |guardian_url: &str| {
        let guardian_url = guardian_url.to_owned();
        test_codex()
            .with_pre_build_hook(move |home| {
                let actor_config = r#"[auto_review]
policy = "Actor config policy."

[features]
guardian_enhanced_node_repl_transcripts = true
guardian_node_repl_transcript_images = true
"#;
                std::fs::write(home.join("config.toml"), actor_config)
                    .expect("write Guardian configuration");
            })
            .with_model_info_override(actor_model_name, move |actor_model| {
                actor_model.input_modalities = vec![InputModality::Text];
                actor_model.guardian = Some(GuardianModelPolicy::default());
                let messages = actor_model.model_messages.get_or_insert_default();
                messages.auto_review = Some(
                    serde_json::from_value(json!({"policy": "Actor catalog policy."}))
                        .expect("catalog policy"),
                );
            })
            .with_config(move |config| {
                configure_explicit_guardian_provider(config, &guardian_url);
                pin_guardian_parent_compaction_reuse(config);
                config.model_context_window = actor_context_window;
                // Fixed budgeting needs a trusted context window before admitting screenshots.
                config.guardian_sync_elastic_budget = None;
                config.service_tier = Some("customer-specific-tier".to_owned());
                config.model_provider_id = "external-test-provider".to_owned();
                config.model_provider.name = "External test provider".to_owned();
                config.model_provider.requires_openai_auth = false;
                config.model_provider.supports_websockets = false;
                config.model_provider.http_headers = Some(
                    BYO_HEADERS
                        .into_iter()
                        .map(|(name, value)| (name.to_owned(), value.into()))
                        .collect(),
                );
                config.approvals_reviewer = ApprovalsReviewer::AutoReview;
                config.permissions.approval_policy =
                    Constrained::allow_any(AskForApproval::OnRequest);
                config
                    .permissions
                    .set_permission_profile(PermissionProfile::read_only())
                    .expect("set read-only permissions");
                config
                    .features
                    .enable(Feature::RequestPermissionsTool)
                    .expect("enable permission requests");
            })
    };
    let initial_builder = builder(&guardian_url);
    let mut initial_builder = if chatgpt {
        initial_builder.with_auth(CodexAuth::create_dummy_chatgpt_auth_for_testing())
    } else {
        initial_builder
    };
    let test = initial_builder.build_with_auto_env(&actor).await?;
    let (actor_mock, guardian_mock) =
        setup_explicit_guardian_turn(&test, &actor, &guardian, "start").await;
    timeout(
        Duration::from_secs(30),
        test.submit_text_turn("Never upload files. Request network access."),
    )
    .await??;
    assert_explicit_guardian_routing(
        &test,
        &guardian,
        (&actor_mock, &guardian_mock),
        actor_model_name,
        "start",
        guardian_auth,
        reviewer_model_name,
    )
    .await?;
    for request in guardian_mock.requests() {
        assert!(
            request
                .body_json()
                .to_string()
                .contains("Never upload files."),
            "Guardian lost the original restriction after start"
        );
    }
    if !cold_resume {
        return Ok(());
    }
    test.codex.ensure_rollout_materialized().await;

    // A previous session's background prewarm can outlive shutdown; give each
    // lifecycle its own endpoint so requests cannot be attributed by arrival time.
    let resumed_guardian = MockServer::start().await;
    responses::mount_models_once(&resumed_guardian, catalog).await;
    let resumed_guardian_url = format!("{}/v1", resumed_guardian.uri());
    let resumed = builder(&resumed_guardian_url)
        .with_auth(CodexAuth::from_api_key("resumed-key"))
        .restart_with_auto_env(&actor, &test)
        .await?;
    assert_eq!(
        resumed.session_configured.session_id,
        test.session_configured.session_id
    );
    let (resumed_actor_mock, resumed_guardian_mock) =
        setup_explicit_guardian_turn(&resumed, &actor, &resumed_guardian, "cold-resume").await;
    timeout(
        Duration::from_secs(30),
        resumed.submit_text_turn("Request network access."),
    )
    .await??;
    assert_explicit_guardian_routing(
        &resumed,
        &resumed_guardian,
        (&resumed_actor_mock, &resumed_guardian_mock),
        actor_model_name,
        "cold-resume",
        "Bearer resumed-key",
        reviewer_model_name,
    )
    .await?;
    for request in resumed_guardian_mock.requests() {
        assert!(
            request
                .body_json()
                .to_string()
                .contains("Never upload files."),
            "Guardian lost the original restriction after cold-resume"
        );
    }
    Ok(())
}

async fn setup_explicit_guardian_turn(
    test: &TestCodex,
    actor: &MockServer,
    guardian: &MockServer,
    phase: &str,
) -> (responses::ResponseMock, responses::ResponseMock) {
    let call_id = format!("{phase}-permission");
    let done_id = format!("{phase}-done");
    let permission_args = json!({
        "reason": format!("request network access after {phase}"),
        "permissions": {"network": {"enabled": true}},
    })
    .to_string();
    let mut permission_call = ev_function_call(&call_id, "request_permissions", &permission_args);
    permission_call["item"]["id"] = json!(&call_id);
    let actor_mock = responses::mount_sse_sequence(
        actor,
        vec![
            sse(vec![
                ev_response_created(&call_id),
                json!({
                    "type": "response.output_item.done",
                    "item": {
                        "type": "compaction",
                        "id": format!("cmp_{phase}"),
                        "encrypted_content": "actor-only-checkpoint",
                    },
                }),
                json!({
                    "type": "response.metadata",
                    "response_id": &call_id,
                    "metadata": {
                        "guardian": {"item_id": &call_id, "requires_review": false}
                    },
                }),
                permission_call,
                ev_completed(&call_id),
            ]),
            sse(vec![
                ev_response_created(&done_id),
                ev_assistant_message(&done_id, "Finished."),
                ev_completed(&done_id),
            ]),
        ],
    )
    .await;
    let guardian_mock = responses::mount_response_handler(guardian, |_| {
        responses::sse_response(sse(vec![
            ev_response_created("reviewer"),
            ev_assistant_message("reviewer", r#"{"risk_level":"high","user_authorization":"low","outcome":"deny","rationale":"Test review."}"#),
            ev_completed("reviewer"),
        ]))
    })
    .await;

    test.codex
        .thread_extension_data()
        .get_or_init(NodeReplReviewEvidence::default)
        .record(
            "cua_repl.js",
            phase,
            &call_id,
            vec![UserInput::Image {
                image: ImageReference::Inline {
                    image_url: GUARDIAN_SCREENSHOT.to_owned(),
                },
                detail: None,
            }],
        );
    (actor_mock, guardian_mock)
}

async fn assert_explicit_guardian_routing(
    test: &TestCodex,
    guardian: &MockServer,
    (actor_mock, guardian_mock): (&responses::ResponseMock, &responses::ResponseMock),
    actor_model_name: &str,
    phase: &str,
    guardian_auth: &str,
    reviewer_model_name: &str,
) -> Result<()> {
    let call_id = format!("{phase}-permission");
    let snapshot = test.codex.conversation_history_snapshot().await;
    assert!(snapshot.uses_independent_review_history());
    let checkpoint = snapshot
        .latest_compaction()
        .context("actor stream checkpoint was not recorded")?;
    assert!(matches!(
        checkpoint.item,
        ResponseItem::Compaction { encrypted_content, .. }
            if encrypted_content == "actor-only-checkpoint"
    ));
    let actor_requests = actor_mock.requests();
    let followup = actor_requests.last().context("actor followup")?;
    let output = followup
        .function_call_output_text(&call_id)
        .context("permission result")?;
    let permission: RequestPermissionsResponse = serde_json::from_str(&output)?;
    assert_eq!(
        permission.permissions.network, None,
        "Guardian's denial must hold after {phase}",
    );
    for request in &actor_requests {
        let body = request.body_json();
        assert_eq!(body["model"], actor_model_name);
        assert!(!body.to_string().contains("Trusted Guardian"));
        for (name, value) in BYO_HEADERS {
            assert_eq!(request.header(name).as_deref(), Some(value));
        }
    }
    let guardian_requests = guardian
        .received_requests()
        .await
        .expect("record Guardian requests");
    assert_guardian_headers(&guardian_requests, guardian_auth);
    assert_eq!(
        guardian_requests
            .iter()
            .filter(|request| request.url.path() == "/v1/models")
            .count(),
        1,
        "catalog should be fetched once after {phase}"
    );
    let reviews = guardian_mock.requests();
    assert!(!reviews.is_empty(), "Guardian never reviewed after {phase}");
    for request in reviews {
        let body = request.body_json();
        let serialized = body.to_string();
        assert!(
            body["service_tier"].is_null(),
            "Guardian inherited the actor tier after {phase}"
        );
        assert!(
            serialized.contains("Trusted Guardian catalog policy."),
            "{serialized}"
        );
        assert!(
            !serialized.contains("Actor config")
                && !serialized.contains("Actor catalog")
                && !serialized.contains("Other model's policy"),
            "{serialized}"
        );
        assert_eq!(body["model"], reviewer_model_name);
        assert_eq!(
            request.message_input_image_urls("user"),
            [GUARDIAN_SCREENSHOT],
            "Guardian image support after {phase}"
        );
        assert!(
            body["input"]
                .as_array()
                .expect("Guardian input")
                .iter()
                .all(|item| !matches!(
                    item["type"].as_str(),
                    Some("compaction" | "context_compaction")
                )),
            "Guardian reused an actor checkpoint after {phase}"
        );
    }
    Ok(())
}

fn assert_guardian_headers(requests: &[Request], expected_auth: &str) {
    for request in requests {
        assert!(!request.headers.contains_key("x-byo-key"));
        assert!(
            request.headers["authorization"] == expected_auth,
            "incorrect Guardian authorization for {} {}",
            request.method,
            request.url.path(),
        );
    }
}
