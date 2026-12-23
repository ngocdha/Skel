use super::*;
use crate::ModelsManagerConfig;
use codex_prompts::render_model_instructions;
use codex_protocol::config_types::Personality;
use codex_protocol::openai_models::ApprovalMessages;
use codex_protocol::openai_models::AppsMessages;
use codex_protocol::openai_models::AutoReviewMessages;
use codex_protocol::openai_models::CollaborationModeMessages;
use codex_protocol::openai_models::ConfirmationPolicies;
use codex_protocol::openai_models::GranularApprovalMessages;
use codex_protocol::openai_models::GuardianV2ModelConfig;
use codex_protocol::openai_models::InputModality;
use codex_protocol::openai_models::ModelTokenBudgetConfig;
use codex_protocol::openai_models::MultiAgentMessages;
use codex_protocol::openai_models::MultiAgentModeMessages;
use codex_protocol::openai_models::MultiAgentRoleMessages;
use codex_protocol::openai_models::MultiAgentToolMessages;
use codex_protocol::openai_models::PermissionMessages;
use codex_protocol::openai_models::ToolMessage;
use codex_protocol::openai_models::ToolMessages;
use pretty_assertions::assert_eq;

fn config_with_personality(personality: Option<Personality>) -> ModelsManagerConfig {
    ModelsManagerConfig {
        personality,
        ..Default::default()
    }
}

#[test]
fn base_instruction_override_is_literal_and_preserves_catalog_messages() {
    let override_instructions = "override {{ personality }}\n# Personality\nKeep me";
    let persistent_instructions = "Follow up on the active task.";
    let async_message_description = "Catalog async message description.";
    let mut model = model_info_from_slug("unknown-model");
    let approvals = ApprovalMessages {
        on_request: Some("user approvals".into()),
        on_request_auto_review: Some("auto approvals".into()),
        never: Some("never approvals".into()),
        unless_trusted: Some("unless-trusted approvals".into()),
        granular: Some(GranularApprovalMessages {
            intro: Some("Catalog: {{ policy }}".into()),
            prompted_categories: Some("Allowed: {{ categories }}".into()),
            rejected_categories: Some("Denied: {{ categories }}".into()),
        }),
        ..Default::default()
    };
    let collaboration_modes = CollaborationModeMessages {
        initial: Some("initial instructions".into()),
        default: Some("default instructions".into()),
        plan: Some("plan instructions".into()),
    };
    let auto_review = AutoReviewMessages {
        deny_threshold_basis_points: None,
        policy: Some("review policy".into()),
        policy_template: Some("review policy template".into()),
        node_repl_policy: None,
        rejection_instructions: Some("rejection instructions".into()),
        timeout_instructions: Some("".into()),
    };
    let permissions = PermissionMessages {
        danger_full_access: Some("danger".into()),
        workspace_write: Some("".into()),
        read_only: None,
        approved_prefixes: None,
        ..PermissionMessages::default()
    };
    let multi_agent = MultiAgentMessages {
        role: Some(MultiAgentRoleMessages {
            root: Some("root base".into()),
            subagent: Some("subagent base".into()),
        }),
        mode: Some(MultiAgentModeMessages {
            explicit: Some("explicit mode".into()),
            proactive: Some("proactive mode".into()),
            hint_text: Some("mode hint".into()),
        }),
    };
    let token_budget = ModelTokenBudgetConfig {
        enabled: false,
        use_history_notes_extension: false,
        reminder_threshold_tokens: 128,
        reminder_message_template: "budget reminder".into(),
        guidance_message: "budget guidance".into(),
        auto_compact_fallback_prompt: "compact prompt".into(),
        auto_compact_fallback_buffer_tokens: 64,
    };
    let guardian_v2 = GuardianV2ModelConfig {
        classifier_instructions: Some("Guardian experiment".into()),
        ..Default::default()
    };
    let confirmation_policies = ConfirmationPolicies {
        browser_use: Some("# Browser policy\n\n{{literal_markdown}}\n".into()),
        computer_use: Some("  # Native policy\r\n\n${native_markdown}\n".into()),
    };
    let mut messages = ModelMessages {
        apps: Some(AppsMessages {
            usage_instructions: Some("Catalog Apps instructions.".into()),
        }),
        plugins: None,
        content_filter_guidance: None,
        persistent_instructions: Some(persistent_instructions.into()),
        persistent_turn_budget: None,
        tools: Some(ToolMessages {
            send_user_message_async: Some(ToolMessage {
                description: Some(async_message_description.into()),
                ..Default::default()
            }),
            multi_agent: Some(MultiAgentToolMessages {
                spawn_agent: Some(ToolMessage {
                    description: Some("Catalog spawn description.".into()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }),
        instructions_template: Some("template".into()),
        approvals: Some(approvals),
        collaboration_modes: Some(collaboration_modes),
        auto_review: Some(auto_review),
        permissions: Some(permissions),
        multi_agent: Some(multi_agent),
        token_budget: Some(token_budget),
        confirmation_policies: Some(confirmation_policies),
        guardian_v2: Some(guardian_v2),
    };
    model.model_messages = Some(messages.clone());
    let config = ModelsManagerConfig {
        base_instructions: Some(override_instructions.to_string()),
        personality: Some(Personality::None),
        ..Default::default()
    };

    let updated = with_config_overrides(model, &config);

    messages.instructions_template = Some(override_instructions.into());
    assert_eq!(updated.model_messages, Some(messages));
    assert_eq!(render_model_instructions(&updated), override_instructions);
}

#[test]
fn personality_none_strips_catalog_instruction_sources_through_the_next_h1() {
    let config = config_with_personality(Some(Personality::None));
    for (instructions, expected) in [
        (
            "Intro\n\n# Personality\n\nRemove me\n\n## Writing Style\n\nRemove me too\n\n# Safety\n\nKeep me",
            "Intro\n\n# Safety\n\nKeep me",
        ),
        ("Intro\n\n# Personality\n\nRemove me", "Intro\n\n"),
        (
            "Intro\n\n## Personality\n\nKeep me",
            "Intro\n\n## Personality\n\nKeep me",
        ),
        (
            "Intro\n\n# Personality \n\nKeep me",
            "Intro\n\n# Personality \n\nKeep me",
        ),
        (
            "Intro\r\n\r\n# Personality\r\n\r\nRemove me\r\n\r\n## Writing Style\r\n\r\nRemove me too\r\n\r\n# General\r\n\r\nKeep me",
            "Intro\r\n\r\n# General\r\n\r\nKeep me",
        ),
    ] {
        let mut messages = ModelMessages {
            instructions_template: Some(instructions.into()),
            persistent_instructions: Some("".into()),
            tools: Some(ToolMessages {
                send_user_message_async: Some(ToolMessage {
                    description: Some("".into()),
                    ..Default::default()
                }),
                multi_agent: Some(MultiAgentToolMessages {
                    spawn_agent: Some(ToolMessage {
                        description: Some("".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            approvals: Some(ApprovalMessages {
                on_request: Some("user approvals".into()),
                on_request_auto_review: None,
                never: None,
                unless_trusted: None,
                granular: None,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut model = model_info_from_slug("unknown-model");
        model.model_messages = Some(messages.clone());

        let updated = with_config_overrides(model, &config);

        messages.instructions_template = Some(expected.into());
        assert_eq!(updated.model_messages, Some(messages));
    }
}

#[test]
fn baked_personality_section_is_preserved_without_explicit_none() {
    let instructions = "Intro\n# Personality\nKeep me\n# General\nKeep me too";
    let configs = [
        config_with_personality(/*personality*/ None),
        config_with_personality(Some(Personality::Friendly)),
        config_with_personality(Some(Personality::Pragmatic)),
    ];

    for config in configs {
        let mut model = model_info_from_slug("unknown-model");
        model
            .model_messages
            .as_mut()
            .expect("fallback model messages")
            .instructions_template = Some(instructions.into());

        assert_eq!(
            render_model_instructions(&with_config_overrides(model, &config)),
            instructions
        );
    }
}

#[test]
fn explicit_empty_base_instructions_stay_empty_with_personality_none() {
    let mut model = model_info_from_slug("unknown-model");
    model
        .model_messages
        .as_mut()
        .expect("fallback model messages")
        .instructions_template = Some("Intro\n# Personality\nRemove me".into());
    let config = ModelsManagerConfig {
        base_instructions: Some(String::new()),
        personality: Some(Personality::None),
        ..Default::default()
    };

    let updated = with_config_overrides(model, &config);

    assert_eq!(
        updated
            .model_messages
            .as_ref()
            .and_then(|messages| messages.instructions_template.as_deref()),
        Some("")
    );
    assert_eq!(render_model_instructions(&updated), "");
}

#[test]
fn unknown_model_uses_builtin_instruction_template() {
    let model = model_info_from_slug("unknown-model");

    assert_eq!(render_model_instructions(&model), BASE_INSTRUCTIONS);
}

#[test]
fn model_context_window_override_clamps_to_max_context_window() {
    let mut model = model_info_from_slug("unknown-model");
    model.context_window = Some(273_000);
    model.max_context_window = Some(400_000);
    let config = ModelsManagerConfig {
        model_context_window: Some(500_000),
        ..Default::default()
    };

    let updated = with_config_overrides(model.clone(), &config);
    let mut expected = model;
    expected.context_window = Some(400_000);

    assert_eq!(updated, expected);
}

#[test]
fn model_context_window_uses_model_value_without_override() {
    let mut model = model_info_from_slug("unknown-model");
    model.context_window = Some(273_000);
    model.max_context_window = Some(400_000);
    let config = ModelsManagerConfig::default();

    let updated = with_config_overrides(model.clone(), &config);

    assert_eq!(updated, model);
}

#[test]
fn direct_tools_removes_code_mode_from_every_bundled_model() {
    let config = ModelsManagerConfig {
        direct_tools: true,
        ..Default::default()
    };
    let models = crate::bundled_models_response()
        .expect("bundled catalog")
        .models;
    let code_mode = |model: &ModelInfo| !matches!(model.tool_mode, None | Some(ToolMode::Direct));
    assert!(models.iter().any(code_mode));
    for model in models {
        let unchanged = with_config_overrides(model.clone(), &ModelsManagerConfig::default());
        assert_eq!(unchanged, model);

        let direct = with_config_overrides(model.clone(), &config);
        assert!(!code_mode(&direct), "{}", model.slug);
        assert!(!direct.use_responses_lite, "{}", model.slug);
        assert!(
            direct.experimental_supported_tools.is_empty(),
            "{}",
            model.slug
        );
        let expected = if model.apply_patch_tool_type.is_some() {
            BASE_INSTRUCTIONS.to_string()
        } else {
            BASE_INSTRUCTIONS.replace(PATCH_TOOL_GUIDANCE, PATCH_COMMAND_GUIDANCE)
        };
        assert_eq!(render_model_instructions(&direct), expected);
        // Saved threads hash the tool mode, so an unset one must stay unset.
        assert_eq!(direct.tool_mode.is_none(), model.tool_mode.is_none());
    }
}

#[test]
fn bundled_catalog_holds_metadata_and_no_message_text() {
    let file: serde_json::Value =
        serde_json::from_str(include_str!("../models.json")).expect("models.json");
    let entries = file["models"].as_array().expect("models");
    let models = crate::bundled_models_response()
        .expect("bundled catalog")
        .models;
    // Callers treat a catalog that fails to load as an empty one.
    assert!(!models.is_empty());
    assert_eq!(models.len(), entries.len());
    for (entry, model) in entries.iter().zip(models) {
        let slug = &model.slug;
        assert!(entry.get("base_instructions").is_none(), "{slug}");
        // An empty string silences one of Core's messages. Anything longer is text.
        let mut kept: Vec<_> = entry.get("model_messages").into_iter().collect();
        while let Some(value) = kept.pop() {
            match value {
                serde_json::Value::Object(fields) => kept.extend(fields.values()),
                value => assert_eq!(value, "", "{slug} has message text"),
            }
        }
        // Every bundled model gets the prompt an unknown model gets.
        assert_eq!(render_model_instructions(&model), BASE_INSTRUCTIONS);

        // Without these a model falls back to the limits for unknown models.
        assert_eq!(
            entry["context_window"].as_i64(),
            model.context_window,
            "{slug}"
        );
        assert!(model.context_window.is_some(), "{slug}");
        assert!(model.max_context_window >= model.context_window, "{slug}");
        // Open-weight models are listed below with their own limits.
        if model.visibility == ModelVisibility::None {
            continue;
        }
        assert!(model.context_window >= Some(272_000), "{slug}");
        assert_eq!(
            model.truncation_policy,
            TruncationPolicyConfig::tokens(/*limit*/ 10_000),
            "{slug}"
        );
        assert_eq!(
            model.apply_patch_tool_type,
            Some(ApplyPatchToolType::Freeform),
            "{slug}"
        );
        assert!(
            model.input_modalities.contains(&InputModality::Image),
            "{slug}"
        );
        assert!(!model.supported_reasoning_levels.is_empty(), "{slug}");
    }
}

/// Every model on the Harness Leaderboard has an entry. Each differs from the
/// metadata for an unknown model only in what the model itself supports, so
/// adding one changes neither its tools nor when it compacts by default.
#[test]
fn bundled_catalog_covers_leaderboard_models() {
    const MILLION: i64 = 1_048_576;
    let models = crate::bundled_models_response()
        .expect("bundled catalog")
        .models;
    let expected = [
        ("deepseek-flash", 272_000, MILLION, true),
        ("deepseek-ai/DeepSeek-V4.1-Flash", 272_000, MILLION, true),
        ("zai-org/GLM-5.3-Flash", 272_000, MILLION, true),
        ("RecursiveSI/flint", 262_144, 262_144, false),
        ("ricursiveAI/Ripple-65B-Preview", 262_144, MILLION, false),
        ("thinkingmachines/Inkling-2-Small", 272_000, MILLION, true),
        ("thinkingmachines/Inkling-2-Mini", 272_000, MILLION, true),
        ("Qwen/Qwen4-35B-A3B-FP8", 272_000, MILLION, true),
        (
            "mistralai/NemoChonk-Nano-95B-A7B-Preview",
            272_000,
            MILLION,
            true,
        ),
    ];
    let open_weight = models
        .iter()
        .filter(|model| model.visibility == ModelVisibility::None)
        .count();
    assert_eq!(open_weight, expected.len());
    for (slug, window, max_window, images) in expected {
        let model = models
            .iter()
            .find(|model| model.slug == slug)
            .unwrap_or_else(|| panic!("{slug} has no entry"));
        let mut unknown = model_info_from_slug(slug);
        unknown.context_window = Some(window);
        unknown.max_context_window = Some(max_window);
        if !images {
            unknown.input_modalities = vec![InputModality::Text];
        }
        unknown.display_name = model.display_name.clone();
        unknown.supported_reasoning_levels = model.supported_reasoning_levels.clone();
        assert_eq!(model, &unknown, "{slug}");
    }
}

#[test]
fn direct_tools_keeps_other_tool_names_and_explicit_instructions() {
    let mut model = model_info_from_slug("fixture");
    model
        .model_messages
        .get_or_insert_default()
        .instructions_template = Some(
        "Use functions.exec_command.\nUse `functions.exec`.\nUse functions.exec\nDone.".into(),
    );
    let mut config = ModelsManagerConfig {
        direct_tools: true,
        ..Default::default()
    };
    assert_eq!(
        render_model_instructions(&with_config_overrides(model.clone(), &config)),
        format!("Use functions.exec_command.\n{DIRECT_BATCH_GUIDANCE}Done.")
    );
    config.base_instructions = Some("Mention functions.exec.".into());
    assert_eq!(
        render_model_instructions(&with_config_overrides(model, &config)),
        "Mention functions.exec."
    );
}

#[test]
fn direct_tools_describes_apply_patch_as_a_command_without_a_patch_binding() {
    let direct = ModelsManagerConfig {
        direct_tools: true,
        ..Default::default()
    };
    let mut model = model_info_from_slug("fixture");
    let stock = render_model_instructions(&model);
    assert_eq!(stock.matches(PATCH_TOOL_GUIDANCE).count(), 1);
    assert_eq!(
        render_model_instructions(&with_config_overrides(model.clone(), &direct)),
        stock.replace(PATCH_TOOL_GUIDANCE, PATCH_COMMAND_GUIDANCE)
    );
    model.apply_patch_tool_type = Some(codex_protocol::openai_models::ApplyPatchToolType::Freeform);
    assert_eq!(
        render_model_instructions(&with_config_overrides(model, &direct)),
        stock
    );
}

#[test]
fn declare_apply_patch_declares_the_tool_and_keeps_its_guidance() {
    let model = model_info_from_slug("fixture");
    assert_eq!(model.apply_patch_tool_type, None);
    let stock = render_model_instructions(&model);
    let off = ModelsManagerConfig {
        direct_tools: true,
        ..Default::default()
    };
    let on = ModelsManagerConfig {
        declare_apply_patch: true,
        ..off.clone()
    };

    let undeclared = with_config_overrides(model.clone(), &off);
    assert_eq!(undeclared.apply_patch_tool_type, None);
    assert_eq!(
        render_model_instructions(&undeclared),
        stock.replace(PATCH_TOOL_GUIDANCE, PATCH_COMMAND_GUIDANCE)
    );

    let declared = with_config_overrides(model.clone(), &on);
    assert_eq!(
        declared.apply_patch_tool_type,
        Some(ApplyPatchToolType::Freeform)
    );
    assert_eq!(render_model_instructions(&declared), stock);
    // The same as a catalog entry that declares the tool itself.
    let mut catalog_declared = model;
    catalog_declared.apply_patch_tool_type = Some(ApplyPatchToolType::Freeform);
    assert_eq!(declared, with_config_overrides(catalog_declared, &off));
}

#[test]
fn declare_apply_patch_leaves_declared_models_and_the_default_alone() {
    let declare = ModelsManagerConfig {
        declare_apply_patch: true,
        ..Default::default()
    };
    // GPT entries declare the tool. Open-weight entries do not.
    let models = crate::bundled_models_response()
        .expect("bundled catalog")
        .models;
    let mut filled = 0;
    for model in models {
        assert_eq!(
            with_config_overrides(model.clone(), &ModelsManagerConfig::default()),
            model
        );
        let declared = with_config_overrides(model.clone(), &declare);
        if model.apply_patch_tool_type.is_some() {
            assert_eq!(declared, model, "{}", model.slug);
        } else {
            filled += 1;
            assert_eq!(
                declared,
                ModelInfo {
                    apply_patch_tool_type: Some(ApplyPatchToolType::Freeform),
                    ..model
                }
            );
        }
    }
    assert!(filled > 0);
}
