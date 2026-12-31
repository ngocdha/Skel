# Phase 6 record

17 December 2026 · branch `refactor/phase-6-remove-apps` · base `b5821fcbb3`

This is a record. It is not kept up to date: see [Testing](testing.md) for how the suite is now.

**Phase 6 is complete.** The 46 unused crates are deleted, and the checks pass on
[Linux](#linux-results) and [macOS](#macos-results). The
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

## macOS results

macOS arm64, Apple M4, Rust 1.100.1, from a clean export of commit 2,
`300c77007d`. Commit 1 was not tested on its own here.

| Check | Commit 2 |
| --- | --- |
| Build every kept crate and its tests | Passed, with no new warnings |
| Kept tests | 15,683, with 295 failures |
| Tests that passed before and now fail | None |
| `test_skel.py --offline` | 13 of 13, with 5,848 Rust tests |
| Release build, then `test_skel.py --binary` | 8 of 8, with 154 recovery cases |
| Skel's release tests | 23 passed |

All 295 failures also [failed before the deletion](phase-6-prep.md#test-results).
There were 296 then, and the other one is retired. The Skel suite and release
counts match the [Phase 4 control](phase-4.md#phase-4-control).

The release binary has SHA-256
`7d6685cb9b9cb6050f946124664bd1b9905637019186a0d9e49c32cbfba0f28c`. At 207,578,776
bytes it is 0.1% larger than the control, for a reason nobody has looked into.
Startup time and memory were not measured. `cargo tree` with features is
identical to before for `skel` and `codex-core`, without test dependencies.

Two more checks ran on `6e9750ed8f`, which fixed leftovers in the test code:

- `just test -p skel` passed 23 of 23, so Nextest loads its edited configuration.
- Of 507 tests in `codex-rmcp-client` and Core's `network_approval` group, one
  fails. It is a Code Mode case that also failed before the deletion.

## Retired tests

**73 tests are gone from the kept crates.** 72 started a deleted program. Each
was read first, and none covers something Skel uses. No helper binary was
written. Git restores any of them if Skel takes up the feature.

| Reason | Count | Tests |
| --- | ---: | --- |
| Need a remote executor. Skel refused remote environments then. It can [use one](routes.md#run-commands-on-another-machine) now. | 41 | See below |
| Need `codex sandbox` for MCP servers. Skel cleared every MCP server then. It starts [those you approve](mcp.md) now. | 18 | `stdio_mcp_tool_call_includes_sandbox_state_meta` (16 cases), `mcp_server_enforces_sandbox_state_with_codex_sandbox`, and `sandbox_executable_requires_local_stdio_and_a_full_cli` in `codex-mcp` |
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

- **Core's Code Mode tests cannot run.** They need a host that is now deleted.
  They stay because [Code Mode stays in Core](decisions.md#keep-core-whole).
  Since 18 December 2026 they are ignored, each naming the host.
- **Some tests were ignored by mistake until 23 December 2026.** The change of
  18 December also ignored the tests that start `test_stdio_server` or
  `codex-message-board-mcp`, as if Skel had removed them. Both were still
  built, but not by `cargo test -p codex-core`. 221 integration tests ran
  again, some of which named the Code Mode host without needing it. Run them
  with `python3 scripts/test_skel.py --integration`, which builds
  `test_stdio_server` first. On macOS arm64, 3,461 passed and 365 were ignored.
  The message board and its tests were deleted on 26 December 2026.
- **Do not judge an ignored case by forcing it to run.** A `test_case` written
  as `=> ignore["..."]` drops the test's result, so an error counts as a pass.
  21 Code Mode cases pass that way without the host. Remove the ignore first.
- **Core's Windows sandbox tests cannot run.** `windows_sandbox.rs` starts the old
  `codex`. They compile only on Windows, where Skel is not tested.
- **Bazel was expected to fail.** Its files still named deleted crates. Nobody
  tried it, and Phase 7 removed it on 24 December 2026.

## Left for Phase 7

Bazel files, `sdk`, `codex-cli`, `third_party`, the npm workspace, the release
scripts in `.github` and `scripts/codex_package` still referred to deleted crates.
So did a few ignore and size lists. `scripts/mcp_conformance` and
`codex-rs/windows-sandbox-rs/sandbox_smoketests.py` tested the `codex` program, so
neither could run here.

**All of it was removed on 24 December 2026**, and the lists were trimmed.
`third_party` keeps the WezTerm license. The
[plan](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#phase-7-simplify-the-remaining-repository) lists
what went and what stayed.
