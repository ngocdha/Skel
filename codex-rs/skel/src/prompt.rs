//! Skel's one short prompt. With `skel_prompt` on, it replaces the catalog's
//! prompt for every model, unless the user supplied their own instructions.
use codex_core_api::Config;
use codex_core_api::Feature;
use codex_protocol::models::BaseInstructionsProvenance;

const TEMPLATE: &str = include_str!("prompt.md");
const POLLER: &str = "{{POLLER}}";
const WAIT_COMMAND: &str = "`wait_command` waits for a running command by its session ID. It can also send the command input or stop it. A command that exits but leaves processes running, such as a server started with `&`, also gives a session ID; stop it with `wait_command` when you no longer need it.";
const WRITE_STDIN: &str = "`write_stdin` polls a running command by its session ID. It can also send the command input, or interrupt it with `\\u0003` in `chars`.";
const UNATTENDED: &str = "No one will answer questions during this run. Do not ask; finish the task, verify it and summarize.";

/// The prompt for these settings. Under `skel_tools` the poller is
/// `wait_command`. An unattended run, with no one at a terminal, gets one
/// more line.
pub(crate) fn render(skel_tools: bool, unattended: bool) -> String {
    let poller = if skel_tools {
        WAIT_COMMAND
    } else {
        WRITE_STDIN
    };
    let mut text = TEMPLATE.replace(POLLER, poller);
    if unattended {
        text.push('\n');
        text.push_str(UNATTENDED);
        text.push('\n');
    }
    text
}

/// Installs the prompt as custom instructions. Core then uses it for every
/// resolved model, after a catalog refresh and on resume, and records it in
/// the rollout. A user's `model_instructions_file` or `instructions` wins.
pub(crate) fn apply(config: &mut Config, unattended: bool) {
    if !config.features.enabled(Feature::SkelPrompt) || config.base_instructions.is_some() {
        return;
    }
    let skel_tools = config.features.enabled(Feature::SkelTools);
    config.base_instructions = Some(render(skel_tools, unattended));
    config.base_instructions_provenance = Some(BaseInstructionsProvenance::Custom);
}

#[cfg(test)]
mod tests {
    use super::*;
    use codex_core_api::AbsolutePathBuf;
    use codex_core_api::Arg0DispatchPaths;

    async fn load(profile: &str) -> anyhow::Result<Config> {
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        std::fs::write(
            home.join("config.toml"),
            "[model_providers.fixture]\nname = \"fixture\"\nbase_url = \"http://127.0.0.1:9999/v1\"\n",
        )?;
        std::fs::write(home.join("mine.md"), "My own instructions.")?;
        let profile = profile.replace("MINE", &home.join("mine.md").display().to_string());
        std::fs::write(
            home.join("test.config.toml"),
            format!("model = 'fixture'\nmodel_provider = 'fixture'\n{profile}"),
        )?;
        let mut config = Box::pin(crate::config::load(
            home,
            "test".parse()?,
            Arg0DispatchPaths::default(),
            true,
            None,
        ))
        .await?;
        apply(&mut config, /*unattended*/ true);
        Ok(config)
    }

    #[tokio::test]
    async fn the_setting_installs_the_prompt_and_a_users_file_still_wins() -> anyhow::Result<()> {
        let config = load("").await?;
        assert_eq!(config.base_instructions, None);

        let config = load("[features]\nskel_prompt = true\n").await?;
        assert_eq!(config.base_instructions, Some(render(false, true)));
        assert_eq!(
            config.base_instructions_provenance,
            Some(BaseInstructionsProvenance::Custom)
        );

        let config = load("[features]\nskel_prompt = true\nskel_tools = true\n").await?;
        assert_eq!(config.base_instructions, Some(render(true, true)));

        let config =
            load("model_instructions_file = 'MINE'\n[features]\nskel_prompt = true\n").await?;
        assert_eq!(
            config.base_instructions.as_deref(),
            Some("My own instructions.")
        );
        Ok(())
    }

    #[test]
    fn the_prompt_names_exactly_the_four_tools() {
        for (skel_tools, poller, other) in [
            (true, "`wait_command`", "write_stdin"),
            (false, "`write_stdin`", "wait_command"),
        ] {
            let text = render(skel_tools, false);
            for tool in ["`exec_command`", poller, "`read`", "`apply_patch`"] {
                assert!(text.contains(tool), "{tool} missing");
            }
            for missing in [
                other,
                "update_plan",
                "functions.exec",
                "request_permissions",
                "view_image",
                "{{",
            ] {
                assert!(!text.contains(missing), "{missing} named");
            }
        }
    }

    #[test]
    fn only_an_unattended_run_is_told_no_one_will_answer() {
        assert!(render(true, true).contains(UNATTENDED));
        assert!(!render(true, false).contains("No one will answer"));
    }

    #[test]
    fn the_prompt_keeps_the_obligations_the_plan_requires() {
        let text = render(false, false);
        for obligation in [
            "AGENTS.md",
            "Never revert, overwrite or delete the user's changes",
            "sandbox and approval rules",
            "dates, versions and paths",
            "Verify your work",
            "Never say a check passed unless you ran it",
        ] {
            assert!(text.contains(obligation), "{obligation} missing");
        }
    }

    #[test]
    fn the_prompt_stays_short() {
        // About four bytes a token. oppi's prompt and tools come to about 820
        // tokens; this is the prompt alone, a reference rather than a gate.
        let bytes = render(true, true).len();
        assert!(bytes < 3_200, "{bytes} bytes");
    }
}
