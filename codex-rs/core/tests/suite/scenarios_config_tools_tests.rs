#![cfg(test)]

//! Exercise live settings through the nested Code Mode catalog and real confirmations.

use super::*;
use core_test_support::responses::sse_completed;
use pretty_assertions::assert_eq;

async fn settings_session_with_config(
    config: &str,
    agents_enabled: bool,
) -> Result<(wiremock::MockServer, TestCodex)> {
    let server = start_mock_server().await;
    let home = Arc::new(TempDir::new()?);
    fs::write(home.path().join("config.toml"), config)?;
    let test = test_codex()
        .with_home(home)
        .with_model("gpt-6-astra")
        .with_extensions(skills_extensions())
        .with_config(move |config| {
            configure_scenario_catalog(config);
            config.agents_enabled = agents_enabled;
        })
        .build_with_auto_env(&server)
        .await?;
    Ok((server, test))
}

#[test_case::test_case("", false; "tools off")]
#[test_case::test_case(
    r#"
[features]
config_tools = true
[[skills.config]]
name = "match-settings-to-the-task"
enabled = false
"#, true; "skill disabled"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrency_hint_follows_config_tools_even_when_skill_is_disabled(
    config: &str,
    expect_hint: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    // The hint is about how many agents may run, so it needs agents to be on.
    let (server, test) = settings_session_with_config(config, /*agents_enabled*/ true).await?;
    let mock = core_test_support::responses::mount_sse_once(&server, sse_completed("done")).await;
    test.submit_text_turn("Plan the review.").await?;
    let request = mock.single_request();
    assert!(!request.body_contains_text("- match-settings-to-the-task"));
    assert_eq!(
        request.body_contains_text("including you. This limit is configurable. If the user’s request suggests or the task could benefit from increasing the limit, consult the match-settings-to-the-task skill."),
        expect_hint
    );
    Ok(())
}
