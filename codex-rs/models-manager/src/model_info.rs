use codex_protocol::config_types::Personality;
use codex_protocol::config_types::ReasoningSummary;
use codex_protocol::openai_models::ApplyPatchToolType;
use codex_protocol::openai_models::ConfigShellToolType;
use codex_protocol::openai_models::InputModality;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::openai_models::ModelMessages;
use codex_protocol::openai_models::ModelVisibility;
use codex_protocol::openai_models::ToolMode;
use codex_protocol::openai_models::TruncationMode;
use codex_protocol::openai_models::TruncationPolicyConfig;
use codex_protocol::openai_models::WebSearchToolType;
use codex_protocol::openai_models::default_input_modalities;
use codex_utils_cached_str::CodexCachedStr;

use crate::config::ModelsManagerConfig;
use codex_utils_output_truncation::approx_bytes_for_tokens;
use tracing::warn;

pub const BASE_INSTRUCTIONS: &str = include_str!("../prompt.md");
const PERSONALITY_SECTION_HEADER: &str = "# Personality";
const DIRECT_BATCH_GUIDANCE: &str = "- Send independent tool calls together in one response. Keep dependencies, edits, approvals, waits, and adaptive follow-ups sequential. Avoid unnecessary output.\n";
// The fallback prompt names a tool that models without a patch binding never receive.
const PATCH_TOOL_GUIDANCE: &str = r#"- Use the `apply_patch` tool to edit files (NEVER try `applypatch` or `apply-patch`, only `apply_patch`): {"command":["apply_patch","*** Begin Patch\\n*** Update File: path/to/file.py\\n@@ def example():\\n- pass\\n+ return 123\\n*** End Patch"]}"#;
const PATCH_COMMAND_GUIDANCE: &str = r#"- Edit files by running `apply_patch` through `exec_command`. It is a command, not a separate tool (NEVER try `applypatch` or `apply-patch`). For example, set `cmd` to:
```
apply_patch <<'EOF'
*** Begin Patch
*** Update File: path/to/file.py
@@ def example():
-    pass
+    return 123
*** End Patch
EOF
```"#;

// Skel: how much output one tool call returns when neither the profile nor the
// model's catalog entry says. `read` gives this much as one page. A shell result
// stops at 10,000 tokens by default, since its full output is saved and can be
// read back.
//
// A model whose window is a guess gets a fixed figure, twice upstream's 10,000
// bytes. Until 27 December 2026 every model that Skel ran got it.
const UNKNOWN_WINDOW_OUTPUT_BYTES: i64 = 20_000;
// A known window gives one eighth of itself, at four bytes a token. Compaction
// keeps that share of its trigger when it cuts the newest results, and the
// device profiles had set this share by hand (1,024 tokens for 8,192).
const WINDOW_TOKENS_PER_OUTPUT_BYTE: i64 = 2;
// About a hundred lines of code, under which a page is of little use.
const LEAST_WINDOW_OUTPUT_BYTES: i64 = 4_096;
// A judgment, not a measurement of models: about 25,000 tokens, which is what
// Claude Code gives one read. Of this repository's 4,110 Rust, Python and
// Markdown files, 2% then need a second read. At 51,200 bytes, the page of Pi
// and OpenCode, 6% do, and at 20,000 bytes 21%.
const MOST_WINDOW_OUTPUT_BYTES: i64 = 100_000;

/// The output budget of a model whose context window is known to be `window` tokens.
pub fn output_policy_for_window(window: i64) -> TruncationPolicyConfig {
    let bytes = window / WINDOW_TOKENS_PER_OUTPUT_BYTE;
    TruncationPolicyConfig::bytes(bytes.clamp(LEAST_WINDOW_OUTPUT_BYTES, MOST_WINDOW_OUTPUT_BYTES))
}

/// Size the output budget from the window, for a model whose window is known and whose entry
/// still has the figure that unknown models get. An entry that states its own budget keeps it,
/// as upstream's GPT entries do. The caller checks that the profile sets no limit of its own.
pub(crate) fn follow_window(model: &mut ModelInfo) {
    let unset = TruncationPolicyConfig::bytes(UNKNOWN_WINDOW_OUTPUT_BYTES);
    if model.truncation_policy == unset
        && let Some(window) = model.context_window
    {
        model.truncation_policy = output_policy_for_window(window);
    }
}

pub fn with_config_overrides(mut model: ModelInfo, config: &ModelsManagerConfig) -> ModelInfo {
    if let Some(context_window) = config.model_context_window {
        model.context_window = Some(
            model
                .max_context_window
                .map_or(context_window, |max_context_window| {
                    context_window.min(max_context_window)
                }),
        );
    }
    if let Some(auto_compact_token_limit) = config.model_auto_compact_token_limit {
        model.auto_compact_token_limit = Some(auto_compact_token_limit);
    }
    if let Some(token_limit) = config.tool_output_token_limit {
        model.truncation_policy = match model.truncation_policy.mode {
            TruncationMode::Bytes => {
                let byte_limit =
                    i64::try_from(approx_bytes_for_tokens(token_limit)).unwrap_or(i64::MAX);
                TruncationPolicyConfig::bytes(byte_limit)
            }
            TruncationMode::Tokens => {
                let limit = i64::try_from(token_limit).unwrap_or(i64::MAX);
                TruncationPolicyConfig::tokens(limit)
            }
        };
    }

    if let Some(images) = config.images {
        model
            .input_modalities
            .retain(|own| *own != InputModality::Image);
        if images {
            model.input_modalities.push(InputModality::Image);
        }
    }

    if config.declare_apply_patch && model.apply_patch_tool_type.is_none() {
        model.apply_patch_tool_type = Some(ApplyPatchToolType::Freeform);
    }

    if config.direct_tools {
        // Leave an unset mode alone. It already resolves to direct tools.
        if model.tool_mode.is_some() {
            model.tool_mode = Some(ToolMode::Direct);
        }
        model.use_responses_lite = false;
        model.experimental_supported_tools.clear();
        if let Some(template) = model
            .model_messages
            .as_mut()
            .and_then(|messages| messages.instructions_template.as_mut())
        {
            replace_code_mode_guidance(template);
            if model.apply_patch_tool_type.is_none() {
                *template = template
                    .replace(PATCH_TOOL_GUIDANCE, PATCH_COMMAND_GUIDANCE)
                    .into();
            }
        }
    }

    if let Some(base_instructions) = &config.base_instructions {
        let model_messages = model.model_messages.get_or_insert_default();
        model_messages.instructions_template = Some(base_instructions.as_str().into());
    } else if config.personality == Some(Personality::None)
        && let Some(instructions_template) = model
            .model_messages
            .as_mut()
            .and_then(|messages| messages.instructions_template.as_mut())
    {
        strip_personality_section(instructions_template);
    }

    model
}

/// Code Mode prompts batch work through `functions.exec`, which direct tools lack.
fn replace_code_mode_guidance(instructions: &mut CodexCachedStr) {
    if !instructions.contains("functions.exec") {
        return;
    }
    let mut text = String::with_capacity(instructions.len());
    let mut replaced = false;
    for line in instructions.split_inclusive('\n') {
        let names_exec = line
            .split("functions.exec")
            .skip(1)
            .any(|rest| !rest.starts_with('_'));
        if !names_exec {
            text.push_str(line);
        } else if !replaced {
            text.push_str(DIRECT_BATCH_GUIDANCE);
            replaced = true;
        }
    }
    *instructions = text.into();
}

fn strip_personality_section(instructions: &mut CodexCachedStr) {
    let mut section_start = None;
    let mut section_end = None;
    let mut offset = 0;

    for line_with_ending in instructions.split_inclusive('\n') {
        let line = match line_with_ending.strip_suffix('\n') {
            Some(line) => line.strip_suffix('\r').unwrap_or(line),
            None => line_with_ending,
        };
        if section_start.is_some() {
            if is_h1_heading(line) {
                section_end = Some(offset);
                break;
            }
        } else if line == PERSONALITY_SECTION_HEADER {
            section_start = Some(offset);
        }
        offset += line_with_ending.len();
    }

    if let Some(section_start) = section_start {
        let section_end = section_end.unwrap_or(instructions.len());
        let mut text = String::with_capacity(instructions.len() - (section_end - section_start));
        text.push_str(&instructions[..section_start]);
        text.push_str(&instructions[section_end..]);
        *instructions = text.into();
    }
}

fn is_h1_heading(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('#') else {
        return false;
    };
    rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')
}

/// Build a minimal fallback model descriptor for missing/unknown slugs.
pub fn model_info_from_slug(slug: &str) -> ModelInfo {
    warn!("Unknown model {slug} is used. This will use fallback model metadata.");
    fallback_model_info(slug)
}

pub(crate) fn fallback_model_info(slug: &str) -> ModelInfo {
    ModelInfo {
        slug: slug.to_string(),
        display_name: slug.to_string(),
        description: None,
        default_reasoning_level: None,
        supported_reasoning_levels: Vec::new(),
        shell_type: ConfigShellToolType::UnifiedExec,
        visibility: ModelVisibility::None,
        supported_in_api: true,
        priority: 99,
        additional_speed_tiers: Vec::new(),
        service_tiers: Vec::new(),
        default_service_tier: None,
        available_access_programs: None,
        availability_nux: None,
        upgrade: None,
        model_messages: Some(local_model_messages()),
        skill_catalog_layout: None,
        include_skills_usage_instructions: false,
        include_plugin_usage_instructions: false,
        include_apps_usage_instructions: false,
        supports_reasoning_summary_parameter: true,
        default_reasoning_summary: ReasoningSummary::Auto,
        support_verbosity: false,
        default_verbosity: None,
        apply_patch_tool_type: None,
        web_search_tool_type: WebSearchToolType::Text,
        // Skel: upstream gave unknown models 10,000 bytes, a quarter of the
        // 10,000 tokens (about 40,000 bytes) every catalog model gets. A model
        // whose window is known gets more or less than this: see `follow_window`.
        truncation_policy: TruncationPolicyConfig::bytes(UNKNOWN_WINDOW_OUTPUT_BYTES),
        supports_image_detail_original: false,
        // A guess, and no limit: a profile may set what its server has.
        context_window: Some(272_000),
        max_context_window: None,
        auto_compact_token_limit: None,
        comp_hash: None,
        effective_context_window_percent: 95,
        experimental_supported_tools: Vec::new(),
        input_modalities: default_input_modalities(),
        supports_search_tool: false,
        deferred_message_user_tools: false,
        supports_experimental_context: false,
        use_responses_lite: false,
        supports_reasoning_effort_updates: false,
        guardian: None,
        node_repl_auto_review_required: false,
        node_repl_disabled: false,
        auto_review_model_override: None,
        model_specialty: None,
        tool_mode: None,
        multi_agent_version: None,
        multi_agent_reasoning_effort: None,
        multi_agent_tools_in_code_mode: None,
        code_mode_all_tools_schema: None,
        compress_skill_paths: None,
        pathless_host_skills: None,
    }
}

fn local_model_messages() -> ModelMessages {
    ModelMessages {
        instructions_template: Some(BASE_INSTRUCTIONS.into()),
        ..Default::default()
    }
}

#[cfg(test)]
#[path = "model_info_tests.rs"]
mod tests;
