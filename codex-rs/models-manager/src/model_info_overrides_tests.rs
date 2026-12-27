use crate::ModelsManagerConfig;
use crate::manager::ModelsManager;
use codex_protocol::openai_models::ModelOrigin;
use codex_protocol::openai_models::ModelsResponse;
use codex_protocol::openai_models::TruncationPolicyConfig;
use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::TestModelsEndpoint;
use super::openai_manager_for_tests;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_model_info_without_tool_output_override() {
    let codex_home = TempDir::new().expect("create temp dir");
    let config = ModelsManagerConfig::default();
    let manager = openai_manager_for_tests(
        codex_home.path().to_path_buf(),
        TestModelsEndpoint::new(Vec::new()),
    );

    let model_info = manager.get_model_info("unknown-model", &config).await;

    assert_eq!(
        model_info.truncation_policy,
        TruncationPolicyConfig::bytes(/*limit*/ 20_000)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_model_info_with_tool_output_override() {
    let codex_home = TempDir::new().expect("create temp dir");
    let config = ModelsManagerConfig {
        tool_output_token_limit: Some(123),
        ..Default::default()
    };
    let manager = openai_manager_for_tests(
        codex_home.path().to_path_buf(),
        TestModelsEndpoint::new(Vec::new()),
    );

    let model_info = manager.get_model_info("gpt-5.5", &config).await;

    assert_eq!(
        model_info.truncation_policy,
        TruncationPolicyConfig::tokens(/*limit*/ 123)
    );
}

async fn bundled_output(slug: &str, config: &ModelsManagerConfig) -> TruncationPolicyConfig {
    let model = crate::manager::StaticModelsManager::bundled()
        .get_model_info(slug, config)
        .await;
    model.truncation_policy
}

fn window(tokens: i64) -> ModelsManagerConfig {
    ModelsManagerConfig {
        model_context_window: Some(tokens),
        ..Default::default()
    }
}

#[test]
fn tool_output_is_an_eighth_of_the_window_within_its_bounds() {
    use crate::model_info::output_policy_for_window;
    for (tokens, bytes) in [
        (2_048, 4_096),
        (8_192, 4_096),
        (16_384, 8_192),
        (65_536, 32_768),
        (176_000, 88_000),
        (200_000, 100_000),
        (1_048_576, 100_000),
    ] {
        let policy = TruncationPolicyConfig::bytes(bytes);
        assert_eq!(output_policy_for_window(tokens), policy, "{tokens}");
    }
}

#[tokio::test]
async fn tool_output_follows_a_window_that_is_known() {
    let unset = ModelsManagerConfig::default();
    // Listed in models.json, and among the popular models.
    for (slug, bytes) in [
        ("deepseek-flash", 100_000),
        ("RecursiveSI/flint", 100_000),
        ("openai/gpt-oss-120b", 65_536),
    ] {
        let policy = TruncationPolicyConfig::bytes(bytes);
        assert_eq!(bundled_output(slug, &unset).await, policy, "{slug}");
    }
    // A listed model on a server that the profile says runs it with less.
    let policy = TruncationPolicyConfig::bytes(/*limit*/ 4_096);
    assert_eq!(
        bundled_output("deepseek-flash", &window(8_192)).await,
        policy
    );

    // A window that the profile states is known, whatever the model.
    for (tokens, bytes) in [(8_192, 4_096), (16_384, 8_192), (1_000_000, 100_000)] {
        let policy = TruncationPolicyConfig::bytes(bytes);
        let found = bundled_output("unknown-model", &window(tokens)).await;
        assert_eq!(found, policy, "{tokens}");
    }
}

#[tokio::test]
async fn tool_output_stays_fixed_when_the_window_is_a_guess() {
    let model = crate::manager::StaticModelsManager::bundled()
        .get_model_info("unknown-model", &ModelsManagerConfig::default())
        .await;
    assert_eq!(model.origin, ModelOrigin::Synthetic);
    assert_eq!(model.context_window, Some(272_000));
    assert_eq!(
        model.truncation_policy,
        TruncationPolicyConfig::bytes(/*limit*/ 20_000)
    );
}

#[tokio::test]
async fn a_tool_output_limit_in_the_profile_stands_whatever_the_window() {
    // 5,000 tokens are the 20,000 bytes of an unset entry, and are still the profile's word.
    for (tokens, bytes) in [(5_000, 20_000), (1_024, 4_096), (50_000, 200_000)] {
        let config = ModelsManagerConfig {
            tool_output_token_limit: Some(tokens),
            ..window(1_000_000)
        };
        let policy = TruncationPolicyConfig::bytes(bytes);
        for slug in ["deepseek-flash", "unknown-model"] {
            assert_eq!(bundled_output(slug, &config).await, policy, "{slug}");
        }
    }
}

#[tokio::test]
async fn an_entry_with_its_own_tool_output_keeps_it() {
    // Upstream's GPT entries state 10,000 tokens.
    let unset = ModelsManagerConfig::default();
    let policy = TruncationPolicyConfig::tokens(/*limit*/ 10_000);
    assert_eq!(bundled_output("gpt-5.5", &unset).await, policy);
    assert_eq!(bundled_output("gpt-5.5", &window(100_000)).await, policy);

    // A catalog that the profile selects is complete as it stands.
    let mut entry = crate::model_info::model_info_from_slug("own-model");
    entry.context_window = Some(1_000_000);
    let catalog = ModelsResponse {
        models: vec![entry],
    };
    let own = super::static_manager_for_tests(catalog);
    let model = own.get_model_info("own-model", &window(500_000)).await;
    assert_eq!(model.origin, ModelOrigin::ExplicitConfig);
    assert_eq!(model.context_window, Some(500_000));
    assert_eq!(
        model.truncation_policy,
        TruncationPolicyConfig::bytes(/*limit*/ 20_000)
    );
}
