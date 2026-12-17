# Phase 6 record

17 December 2026 · branch `refactor/phase-6-remove-apps` · base `b5821fcbb3`

**The 46 unused crates are deleted.** Linux passes. The macOS run is
[still needed](#still-open) before Phase 6 is complete. The
[preparation](phase-6-prep.md) lists the crates and the rehearsal.

| | Before | Commit 1, applications | Commit 2, runtimes |
| --- | ---: | ---: | ---: |
| Crates | 183 | 143 | 136 |
| Locked packages | 1,533 | 1,356 | 1,227 |

That is one crate fewer than the preparation counted. `app_test_support`, the
package in `app-server/tests/common`, went too, because only retired tests used
it. No package was added or changed version.

## Linux results

CachyOS x86-64, Rust 1.100.1, from a clean clone of each commit.

| Check | Commit 1 | Commit 2 |
| --- | --- | --- |
| Build every kept crate and its tests | Passed | Passed |
| Kept tests | 15,895, with 303 failures | 15,895, with 303 failures |
| Tests that passed before and now fail | None | None |
| `test_skel.py --offline` | 12 of 12 | 12 of 12 |
| Release build, then `test_skel.py --binary` | Not run | 7 of 7 |
| Skel's release tests | Not run | 25 passed |

All 303 failures also [failed before the deletion](phase-6-prep.md#linux-results).
There were 304 then. The other one is retired. The release binary has SHA-256
`d32800fdb0af7053676bac16ac0d90d6e2352f7e00571ec862a2906862e590f7`.

`cargo tree` with features is identical to before for `skel`, with and without
test dependencies, and for `codex-core`. Core's test tree lost one repeated
`assert_cmd` entry, which its test support no longer needs.

## Retired tests

**73 tests are gone from the kept crates.** 72 started a deleted program. Each
was read first, and none covers something Skel uses. No helper binary was
written. Git restores any of them if Skel takes up the feature.

| Reason | Count | Tests |
| --- | ---: | --- |
| Need a remote executor. Skel refuses remote environments. | 41 | See below |
| Need `codex sandbox` for MCP servers. Skel clears every MCP server. | 18 | `stdio_mcp_tool_call_includes_sandbox_state_meta` (16 cases), `mcp_server_enforces_sandbox_state_with_codex_sandbox`, and `sandbox_executable_requires_local_stdio_and_a_full_cli` in `codex-mcp` |
| Test `codex exec`. Skel has its own. | 8 | All of `cli_stream.rs` except `integration_git_info_unit_test`, which stays |
| Test plugin installs through the old app server or CLI. Skel turns plugins off. | 5 | `app_server.rs` and `cli.rs` in `codex-plugin-archive-verification` |
| Already failed without the Code Mode host, and also started `codex` | 1 | `nested_command_metadata_considers_other_selected_environments` |

The 41 remote executor tests:

| Area | Count | Tests |
| --- | ---: | --- |
| Hooks | 13 | `intercepted_patch_header_matches_selected_environment` (5), `pre_tool_use_preserves_request_permissions_environment` (3), `mcp_resource_hooks_follow_server_ownership` (2), `pre_tool_use_hook_runs_only_on_the_executor_that_owns_the_command` (2), `mcp_hooks_preserve_ownership_with_same_named_servers` |
| Plugins | 5 | `remote_command_approval_skips_attribution_for_a_read_denied_script` (2), `remote_plugin_measurements_are_separate_from_verified_labels` (2), the remote case of `plugin_metrics_stdin_works_with_sandbox_approval_disabled` |
| Credential masking | 5 | `remote_credential_masking_request_history`. The unit tests in `codex-network-proxy` stay. |
| Skills | 5 | `executor_discovery_uses_current_environment_grants` (2 of 10), `host_skill_discovery_reports_unsupported_remote_sandbox`, `frozen_cloud_skills_with_named_executor_request_history`, `skill_read_recovers_omitted_installation_and_reads_selected_environment` |
| MCP | 8 | 3 in `streamable_http_remote.rs`, `trusted_server_without_policy_support_keeps_caller_metadata`, `local_stdio_server_uses_runtime_fallback_cwd_when_config_omits_cwd`, `same_named_executor_mcps_keep_calls_and_approvals_separate`, `live_and_recorded_mcp_reviews_use_the_server_owners_denied_paths`, the remote case of `daybreak_metadata_follows_the_actual_plugin_call` |
| Environments | 5 | `two_exec_servers_isolate_workspace_write_roots`, `unchanged_next_turn_recovers_from_transient_environment_startup_failure`, `astra_switches_environments_for_the_rest_of_the_active_turn`, the remote cases of `extension_owned_apps_cannot_attest_connector_to_guardian` and `sampling_is_ready_for_daemon_recovery` |

Two tests that lost their remote case no longer carry a case name. The seven
self-tests inside `app_test_support` went with it. One script test that looked up
the V8 version is also gone.

## Known limits

- **Core's Code Mode tests fail, as they did before.** They need a host that is
  now deleted, so they can no longer pass here. They stay because
  [Core stays whole](../../skel-plan.md#keep-core-whole). CI does not run them.
- **Core's Windows sandbox tests cannot run.** `windows_sandbox.rs` starts the old
  `codex`. They compile only on Windows, where Skel is not tested.
- **Bazel is expected to fail.** Its files still name deleted crates. Nobody has
  tried it, and Skel does not use it.

## Left for Phase 7

Bazel files, `sdk`, `codex-cli`, `third_party`, the npm workspace, the release
scripts in `.github` and `scripts/codex_package` still refer to deleted crates.
So do a few ignore and size lists. `scripts/mcp_conformance` and
`codex-rs/windows-sandbox-rs/sandbox_smoketests.py` test the `codex` program, so
neither can run here.

## Still open

Phase 6 is complete when these pass on Apple Silicon:

1. `python3 scripts/test_skel.py`, then the fixtures against a release build.
2. Core's tests, compared with the
   [macOS record](phase-6-prep.md#test-results). Expect the same failures.
3. `just test -p skel`, to confirm that Nextest loads its edited configuration. It is
   not installed on the Linux machine.
