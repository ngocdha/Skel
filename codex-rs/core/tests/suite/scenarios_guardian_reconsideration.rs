//! Denial resampling repeats the last request and publishes only the final decision.

use anyhow::Result;
use core_test_support::context_snapshot;
use core_test_support::context_snapshot::ContextSnapshotOptions;
use core_test_support::responses;

pub(super) fn format_guardian_exec_history(
    scenario: &str,
    requests: &[responses::ResponsesRequest],
    test: &super::TestCodex,
) -> Result<String> {
    let mut snapshot = context_snapshot::format_request_history_snapshot(
        scenario,
        requests,
        &ContextSnapshotOptions::default().rewrite_known_segments(),
    );
    let environment_id = &test.executor_environment().selection().environment_id;
    snapshot = snapshot.replace(&format!("{environment_id:?}"), "\"<ENVIRONMENT>\"");
    for (pattern, replacement) in [
        (r"Chunk ID: [a-z0-9]+", "Chunk ID: <CHUNK_ID>"),
        (
            r"Wall time: [0-9]+(?:\.[0-9]+)? seconds",
            "Wall time: <DURATION> seconds",
        ),
        (r#"(?m)^(\s*"cwd": )"[^"]*""#, "$1\"<CWD>\""),
        (
            r#""command": \[\s*(?:"[^"]*",\s*)*"(echo [^"]*)"\s*\]"#,
            r#""command": ["<SHELL>", "$1"]"#,
        ),
    ] {
        snapshot = regex_lite::Regex::new(pattern)?
            .replace_all(&snapshot, replacement)
            .into_owned();
    }
    Ok(snapshot)
}
