//! Checks that a child starts from its parent's live turn before its role and model apply.

use super::*;
use crate::agent::api::AgentConfigUpdate;
use crate::config::AgentRoleConfig;
use crate::config::PermissionProfileSnapshot;
use crate::environment_selection::TurnEnvironmentState;
use crate::session::tests::make_session_and_context;
use crate::session::tests::make_session_and_context_with_auth_config_home_and_rx;
use crate::session::tests::update_selected_settings_for_test;
use crate::session::tests::update_turn_settings_for_test;
use codex_login::CodexAuth;
use codex_models_manager::manager::StaticModelsManager;
use codex_protocol::config_types::ApprovalsReviewer;
use codex_protocol::config_types::ReasoningSummary;
use codex_protocol::config_types::ServiceTier;
use codex_protocol::config_types::ShellEnvironmentPolicy;
use codex_protocol::models::BaseInstructionsProvenance;
use codex_protocol::models::PermissionProfile;
use codex_protocol::protocol::AskForApproval;
use core_test_support::TempDirExt;
use pretty_assertions::assert_eq;
use std::path::PathBuf;
use std::sync::Arc;

const ROLE: &str = "test-role";

fn add_role(turn: &mut TurnContext, toml: &str) {
    let config = Arc::make_mut(&mut turn.config);
    std::fs::create_dir_all(&config.codex_home).expect("create the test home");
    let path = config.codex_home.as_path().join("test-role.toml");
    std::fs::write(&path, toml).expect("write the role");
    config.agent_roles.insert(
        ROLE.to_string(),
        AgentRoleConfig {
            description: None,
            config_file: Some(path),
            nickname_candidates: None,
        },
    );
}

fn child_options<'a>(role_name: Option<&'a str>, model: Option<&'a str>) -> SpawnConfigOptions<'a> {
    SpawnConfigOptions {
        full_history_fork: false,
        role_name,
        model,
        reasoning_effort: None,
        service_tier: None,
    }
}

#[test_case::test_case(false; "fresh child")]
#[test_case::test_case(true; "full history fork")]
#[tokio::test]
async fn a_role_selects_the_model_and_keeps_live_permissions(full_history_fork: bool) {
    let (session, mut turn) = make_session_and_context().await;
    add_role(
        &mut turn,
        "model = \"gpt-5-role-override\"\nmodel_provider = \"ollama\"\nmodel_reasoning_effort = \"minimal\"\napproval_policy = \"never\"\n",
    );
    let config = Arc::make_mut(&mut turn.config);
    config.approvals_reviewer = ApprovalsReviewer::AutoReview;
    config
        .permissions
        .approval_policy
        .set(AskForApproval::OnRequest)
        .expect("set the approval policy");
    config
        .permissions
        .set_permission_profile(PermissionProfile::read_only())
        .expect("set the permission profile");
    let parent = Arc::clone(&turn.config);
    let step = StepContext::for_test(Arc::new(turn));
    let prepared = prepare_agent_spawn_config(
        &session,
        &step,
        SpawnConfigOptions {
            full_history_fork,
            ..child_options(Some(ROLE), /*model*/ None)
        },
    )
    .await
    .expect("prepare the child");
    let child = prepared.config;
    assert_eq!(prepared.role_name.as_deref(), Some(ROLE));
    assert_eq!(
        (child.model.as_deref(), child.model_reasoning_effort),
        (Some("gpt-5-role-override"), Some(ReasoningEffort::Minimal))
    );
    assert_eq!(child.model_provider_id, parent.model_provider_id);
    assert_eq!(
        (
            child.permissions.approval_policy.value(),
            child.approvals_reviewer,
            child.permissions.permission_profile(),
        ),
        (
            AskForApproval::OnRequest,
            ApprovalsReviewer::AutoReview,
            &PermissionProfile::read_only(),
        )
    );
}

#[tokio::test]
async fn a_child_takes_only_a_known_model_and_a_supported_effort() {
    let (session, mut turn) = make_session_and_context().await;
    Arc::make_mut(&mut turn.config).agent_default_subagent_model = Some("gpt-5.5".to_string());
    let step = StepContext::for_test(Arc::new(turn));
    let options = child_options(/*role_name*/ None, /*model*/ None);
    let child = prepare_agent_spawn_config(&session, &step, options)
        .await
        .expect("prepare the child");
    assert_eq!(child.config.model.as_deref(), Some("gpt-5.5"));
    for (model, effort, expected) in [
        (
            Some("no-such-model"),
            None,
            "Unknown model `no-such-model` for spawn_agent. Available models: ",
        ),
        (
            None,
            Some(ReasoningEffort::Custom("no-such-effort".to_string())),
            "Reasoning effort `no-such-effort` is not supported for model `gpt-5.5`.",
        ),
    ] {
        let Err(error) = prepare_agent_spawn_config(
            &session,
            &step,
            SpawnConfigOptions {
                reasoning_effort: effort,
                ..child_options(/*role_name*/ None, model)
            },
        )
        .await
        else {
            panic!("expected: {expected}");
        };
        assert!(error.starts_with(expected), "{error}");
    }
}

/// The root's preferred tier wins over a role's, unless the child's model lacks it.
#[tokio::test]
async fn a_child_takes_the_root_service_tier_that_its_model_supports() {
    const SLOW_MODEL: &str = "test-model-without-fast";
    let fast = Some(ServiceTier::Fast.request_value().to_string());
    let mut catalog = codex_models_manager::bundled_models_response().expect("bundled models");
    let mut model = catalog
        .models
        .iter()
        .find(|model| model.slug == "gpt-5.5")
        .expect("current model")
        .clone();
    model.slug = SLOW_MODEL.to_string();
    model.service_tiers.clear();
    model.additional_speed_tiers.clear();
    model.default_service_tier = None;
    catalog.models.push(model);
    let (mut session, turn) = make_session_and_context().await;
    session.services.models_manager = Arc::new(StaticModelsManager::new(
        /*auth_manager*/ None,
        catalog.clone(),
        codex_models_manager::ModelOrigin::ExplicitConfig,
    ));
    let mut turn = turn
        .with_model("gpt-5.5".to_string(), &session.services.models_manager)
        .await;
    Arc::make_mut(&mut turn.config).model_catalog = Some(catalog);
    add_role(&mut turn, "model = \"gpt-5.5\"\nservice_tier = \"flex\"\n");
    // The root keeps its preference even if its own model cannot use it.
    session
        .services
        .agent_control
        .propagate_config_update(AgentConfigUpdate::ServiceTier(fast.clone()));
    let step = StepContext::for_test(Arc::new(turn));
    for (role, model, expected) in [
        (None, None, &fast),
        (Some(ROLE), None, &fast),
        (None, Some(SLOW_MODEL), &None),
    ] {
        let child = prepare_agent_spawn_config(&session, &step, child_options(role, model))
            .await
            .expect("prepare the child");
        assert_eq!(&child.config.service_tier, expected, "{role:?}, {model:?}");
        assert_eq!(child.service_tier, None);
    }
}

#[test_case::test_case(false; "inactive_parent")]
#[test_case::test_case(true; "active_parent")]
#[tokio::test]
async fn build_agent_spawn_config_uses_captured_step_settings_and_turn_context_values(
    parent_enabled: bool,
) {
    let (_session, mut turn) = make_session_and_context().await;
    update_turn_settings_for_test(&mut turn, |settings| {
        update_selected_settings_for_test(settings, |selected| {
            selected.collaboration_mode.settings.model = "stale-turn-model".to_string();
            selected.collaboration_mode.settings.reasoning_effort = Some(ReasoningEffort::Low);
        });
        Arc::make_mut(&mut settings.model_info).slug = "stale-turn-model".to_string();
        settings.reasoning_summary = ReasoningSummary::Concise;
    });
    let base_instructions = BaseInstructions {
        text: "base".to_string(),
        provenance: Some(BaseInstructionsProvenance::Model {
            model: "captured-step-model".to_string(),
        }),
    };
    turn.developer_instructions = Some("dev".to_string());
    let mut config = (*turn.config).clone();
    config.compact_prompt = Some("compact".to_string());
    config.permissions.shell_environment_policy = ShellEnvironmentPolicy {
        use_profile: true,
        ..ShellEnvironmentPolicy::default()
    };
    config.codex_linux_sandbox_exe = Some(PathBuf::from("/bin/echo"));
    turn.config = Arc::new(config);
    let temp_dir = tempfile::tempdir().expect("temp dir");
    #[allow(deprecated)]
    {
        turn.cwd = temp_dir.abs();
    }
    #[allow(deprecated)]
    let turn_cwd = turn.cwd.clone();
    let base_profile = turn.config.permissions.effective_permission_profile();
    let permission_profile = [
        PermissionProfile::read_only(),
        PermissionProfile::workspace_write()
            .materialize_project_roots_with_workspace_roots(&[turn_cwd]),
        PermissionProfile::Disabled,
    ]
    .into_iter()
    .find(|candidate| {
        *candidate != base_profile
            && turn
                .config
                .permissions
                .can_set_permission_profile(candidate)
                .is_ok()
    })
    .unwrap_or(base_profile);
    turn.initial_environments.environments.clear();
    Arc::make_mut(&mut turn.config)
        .permissions
        .set_permission_profile(permission_profile)
        .expect("permission profile set");
    Arc::make_mut(&mut turn.config)
        .permissions
        .approval_policy
        .set(AskForApproval::OnRequest)
        .expect("approval policy set");

    let parent_config = Arc::make_mut(&mut turn.config);
    parent_config
        .prepare_token_budget_for_startup()
        .expect("capture configured token budget");
    parent_config
        .features
        .set_enabled(Feature::TokenBudget, parent_enabled)
        .expect("set parent experimental context");
    parent_config
        .token_budget
        .get_or_insert_default()
        .use_history_notes_extension = parent_enabled;
    let mut expected = parent_config.clone();
    turn.configured_token_budget = expected.token_budget.clone();
    Arc::make_mut(&mut turn.config)
        .token_budget
        .get_or_insert_default()
        .guidance_message = Some("Parent model's resolved guidance.".to_string());

    let mut step_context = StepContext::for_test(Arc::new(turn));
    let settings = Arc::make_mut(
        &mut Arc::get_mut(&mut step_context)
            .expect("step context should not be shared")
            .settings,
    );
    update_selected_settings_for_test(settings, |selected| {
        selected.collaboration_mode.settings.model = "captured-step-model".to_string();
        selected.collaboration_mode.settings.reasoning_effort = None;
    });
    let model_info = Arc::make_mut(&mut settings.model_info);
    model_info.slug = "captured-step-model".to_string();
    model_info.default_reasoning_level = Some(ReasoningEffort::High);
    settings.reasoning_summary = ReasoningSummary::Detailed;

    let turn = step_context.turn.as_ref();
    let config =
        build_agent_spawn_config(&base_instructions, step_context.as_ref()).expect("spawn config");
    expected.base_instructions_provenance = base_instructions.provenance.clone();
    expected.base_instructions = Some(base_instructions.text);
    expected.model = Some("captured-step-model".to_string());
    expected.model_provider = turn.provider.info().clone();
    expected.model_reasoning_effort = Some(ReasoningEffort::High);
    expected.model_reasoning_summary = Some(ReasoningSummary::Detailed);
    expected.developer_instructions = turn.developer_instructions.clone();
    #[allow(deprecated)]
    {
        expected.cwd = turn.cwd.clone();
    }
    expected
        .permissions
        .approval_policy
        .set(AskForApproval::OnRequest)
        .expect("approval policy set");
    assert_eq!(config, expected);
}

#[tokio::test]
async fn child_agents_inherit_thread_routing_when_parent_overrides_it_for_one_turn() {
    let home = tempfile::tempdir().expect("create test home");
    let (session, _, _events) = make_session_and_context_with_auth_config_home_and_rx(
        CodexAuth::from_api_key("test"),
        Vec::new(),
        home.path(),
        |config| config.code_mode.direct_only_tool_namespaces = vec!["thread_tools".into()],
    )
    .await;
    let turn = session
        .new_turn_with_default_settings(
            "parent-turn".into(),
            crate::session::turn_context::NewTurnContextOptions {
                direct_only_tool_namespaces: Some(vec!["user_message".into()]),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        turn.config.code_mode.direct_only_tool_namespaces,
        ["user_message"]
    );
    let resumed = build_agent_resume_config(&turn).expect("resume config");
    let step = StepContext::for_test(turn);
    let spawned =
        build_agent_spawn_config(&BaseInstructions::default(), &step).expect("spawn config");
    for config in [spawned, resumed] {
        assert_eq!(
            config.code_mode.direct_only_tool_namespaces,
            ["thread_tools"]
        );
    }
}

#[tokio::test]
async fn build_agent_resume_config_clears_base_instructions() {
    let (_session, mut turn) = make_session_and_context().await;
    let mut base_config = (*turn.config).clone();
    base_config.base_instructions = Some("caller-base".to_string());
    base_config.base_instructions_provenance = Some(BaseInstructionsProvenance::Model {
        model: turn.model_info().slug.clone(),
    });
    turn.config = Arc::new(base_config);
    Arc::make_mut(&mut turn.config)
        .permissions
        .approval_policy
        .set(AskForApproval::OnRequest)
        .expect("approval policy set");
    let environment_permission_profile =
        if turn.permission_profile() == PermissionProfile::read_only() {
            PermissionProfile::workspace_write()
        } else {
            PermissionProfile::read_only()
        };
    let TurnEnvironmentState::Ready(environment) = turn
        .initial_environments
        .environments
        .first_mut()
        .expect("parent environment should exist")
    else {
        panic!("parent environment should be ready");
    };
    environment.config_mut().permission_profile =
        PermissionProfileSnapshot::legacy(environment_permission_profile);

    let config = build_agent_resume_config(&turn).expect("resume config");

    let mut expected = (*turn.config).clone();
    expected.base_instructions = None;
    expected.base_instructions_provenance = None;
    expected.model = Some(turn.model_info().slug.clone());
    expected.model_provider = turn.provider.info().clone();
    expected.model_reasoning_effort = turn.reasoning_effort().cloned();
    expected.model_reasoning_summary = Some(turn.reasoning_summary());
    expected.developer_instructions = turn.developer_instructions.clone();
    #[allow(deprecated)]
    {
        expected.cwd = turn.cwd.clone();
    }
    expected
        .permissions
        .approval_policy
        .set(AskForApproval::OnRequest)
        .expect("approval policy set");
    assert_eq!(config, expected);
}
