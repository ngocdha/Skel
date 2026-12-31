# Phase 6 preparation

17 December 2026 · source `e434de07e2`, whose `codex-rs` matches the
`skel-phase4` tag. This is the rehearsal. The
[Phase 6 record](phase-6.md) covers the deletion itself and replaces the
suggestions below where they differ. Neither is kept up to date: see
[Testing](testing.md) for how it is now.

This covers steps 1–5 of [Phase 6](../skel-history.md#phase-6-remove-unused-applications).
The deletion was rehearsed on macOS arm64 and then on
[x86-64 Linux](#linux-results), in throwaway copies under the ignored
`.local-control` directory.

| Step | State |
| --- | --- |
| 1. Save the stock control | Done, [without link-time optimization](#stock-control). The [event mapping](#stock-exec-events) is recorded. |
| 2. Record Core's test results | Done on macOS and Linux, for every kept crate. [Code Mode tests](#test-results) could not be judged. |
| 3. Establish the retained set | Done. 137 crates stay, identical to the Phase 4 freeze. |
| 4. Find dependencies Cargo cannot see | Done. The reduced copy builds and its tests confirm the search. |
| 5. Account for Core's tests | The [72 affected tests](#tests-the-deletion-breaks) are known. The helper is tried out but not written. |

## What goes

**46 crates, not 44.** The earlier trial counted the entries in the workspace
`members` list. `codex-chatgpt` and `codex-message-history` are members only
because the old applications depend on them by path, so deleting the listed
crates would leave both directories behind.

| Commit | Crates | Locked packages after it |
| --- | ---: | ---: |
| Before | 183 in the workspace | 1,533 |
| 1. Outer applications | 39 removed | 1,357 |
| 2. Optional runtimes | 7 removed | 1,228 |

About 1.09 million lines of Rust go.

Paths are relative to `codex-rs`. `app-server` goes except for `tests/common`.

- **Commit 1, outer applications, 39:** `ansi-escape`, `app-server`,
  `app-server-client`, `app-server-daemon`, `app-server-test-client`,
  `app-server-transport`, `chatgpt`, `cli`, `cloud-client`, `exec`,
  `exec-server-cli`, `external-agent-migration`, `ext/git-attribution`,
  `ext/goal`, `ext/guardian-v3`, `ext/history-notes`, `lmstudio`,
  `ext/memories`, `memories/write`, `mermaid`, `message-history`,
  `ext/multi-env-copy-file`, `ollama`, `ext/queue`, `responses-api-proxy`,
  `tcp-tunnel`, `thread-manager-sample`, `tui`, `user-verification`,
  `utils/approval-presets`, `utils/cli`, `utils/elapsed`, `utils/fuzzy-match`,
  `utils/json-to-toml`, `utils/oss`, `utils/sandbox-summary`,
  `utils/sleep-inhibitor`, `windows-sandbox-service`, `worktree`.
- **Commit 2, optional runtimes, 7:** `code-mode-host`, `code-mode-runtime`,
  `otel-trace-websocket`, `plugin-host`, `realtime-webrtc`, `v8-poc`,
  `voice-host`.

| Rehearsal check | Result |
| --- | --- |
| Lockfile | 305 packages removed, none added |
| `cargo tree` with features for `skel` and `codex-core`, macOS | Identical after commit 1 and after both |
| Local crates reached on macOS and Linux, from manifests | Identical after both |
| `cargo tree` with features for `skel` and `codex-core`, Linux | Identical after commit 1 and after both, with and without test dependencies |
| Build every kept crate and its tests in the reduced copy, macOS and Linux | Passed |
| Tests before and after | 72 change on each system, of 15,763 on macOS and 15,975 on Linux, all because an old program is gone |

## What breaks that Cargo does not report

- **`just test` stops working.** Nextest rejects its whole
  [configuration](../../codex-rs/.config/nextest.toml) when an override names a
  missing package. In commit 1, remove the five overrides that only name
  `codex-cli`, `codex-exec` or `codex-app-server`, and drop `codex-app-server`
  from the two it shares with `codex-plugin-archive-verification`. The
  configuration then loads.
- **One script test fails.** `just test-github-scripts`, which is gone now, passed then. After both
  commits `test_consumer_selectors_track_resolved_crate_version` errors, because
  it looks up the V8 version. Retire it with V8.
- **The `crossterm` patch is unused after commit 1.** The plan removed it in
  commit 2.
- **25 external entries in `workspace.dependencies` have no user left**,
  including `ratatui`, `crossterm` and `v8`. Cargo does not warn about them.
- **14 links break** in `skel-plan.md`, `codex-dependency-assessment.md` and
  `freehand-assessment.md`. Point them at the base revision.

No embedded file, `#[path]` module or runtime path in a kept crate leads into a
deleted one. [`agent_dependency_graph.py`](../../scripts/agent_dependency_graph.py)
still runs and leaves out the deleted roots.

## Test results

The same 15,763 tests from the 137 kept crates ran twice on macOS with Rust
1.100.1, `dev-small` builds and four tests at a time.

| | Old programs built | 46 crates deleted |
| --- | ---: | ---: |
| Passed | 15,467 | 15,395 |
| Failed | 296 | 368 |

- **72 tests stop passing and none starts passing.** In a repeat of just those,
  all 72 passed with the old programs and all 72 failed without them.
- **296 fail in both runs.** About 265 are tied to Code Mode, judged by their
  name or error, and its host was not available. Nobody has investigated the
  other 31. All of them are in Core except one in `codex-app-server-protocol`.
- **Code Mode tests are unjudged.** They would need a host build to show whether
  they pass today. Skel refuses Code Mode, and the host is deleted in commit 2.

**Core's integration tests cannot find other crates' programs with this
toolchain.** Cargo 1.100 stores test executables in a new folder layout, and the
lookup in `assert_cmd` 2.1.2 still expects the old one. Without a workaround 580
tests fail before anything is deleted. Set `CARGO_BIN_EXE_<name>` to the full
path of each built program first, as `suite.sh` in the prep directory does.

The copy with the old programs needed two changes so that Nextest could load it
offline. Six optional crates were left out: `code-mode-host`,
`code-mode-runtime`, `otel-trace-websocket`, `plugin-host`, `v8-poc` and
`voice-host`. The old applications lost their test-only dependencies. The
dependency tree of all 137 kept crates, tests included, stayed identical to the
repository's.

## Linux results

Run on 17 December 2026 on CachyOS x86-64 with Rust 1.100.1 and `dev-small`
builds. **The deletion breaks 72 tests here too**, with the same count in every
group of the [table below](#tests-the-deletion-breaks).

| | Old programs built | 46 crates deleted |
| --- | ---: | ---: |
| Passed | 15,671 | 15,599 |
| Failed | 304 | 376 |

- **None starts passing.** In two repeats of those 72, all passed with the old
  programs and all failed without them.
- **304 fail in both runs.** 256 mention Code Mode in their name or error, and
  its host was not built. The other 48 are unexplained. 42 are Core integration
  tests.
- **The other six also fail when run directly through Cargo.** Four are shell
  snapshot tests in `codex-exec-server`. One is
  `path_search_stops_at_invalid_candidates` in `codex-utils-pty`. One is a schema
  fixture test in `codex-app-server-protocol`.
- **The stand-in helper gives the same split.** It restores 37 of the 72. The
  four that copy the program into a package folder still fail.
- **The Skel suite passes with all 46 crates gone.** `test_skel.py --offline`
  passed all 12 checks with no old program on `PATH`.

These runs did not use Nextest, which was not installed. A script ran each test
in its own process with one retry, a 60-second limit (240 for `rmcp_client`) and
12 tests at a time. It set `CARGO_BIN_EXE_<name>` as described above. Totals
count distinct names. 143 names appear twice in their test binary.

The Nextest configuration was edited but not loaded here. The state after commit
1 alone was not built or tested, only its dependency trees were compared.

## Tests the deletion breaks

The plan estimated at most 685 tests, all in Core. The run found 63 in Core and
nine in three other crates.

| Tests | Count | Needs | Suggestion |
| --- | ---: | --- | --- |
| Core: remote executors, hooks, plugins and scenarios | 38 | `codex exec-server` | Keep with the [helper](#the-helper-binary) |
| `codex-rmcp-client`: `streamable_http_remote.rs` | 3 | `codex exec-server` | Keep with the helper |
| Core: `cli_stream.rs` | 8 | `codex exec` | Retire. They test the old command line. |
| Core: MCP sandbox cases in `rmcp_client` | 17 | `codex sandbox` | Retire, or add that command to the helper |
| `codex-mcp`: `sandbox_executable_requires_local_stdio_and_a_full_cli` | 1 | `codex sandbox` | Same choice |
| `codex-plugin-archive-verification`: `app_server.rs` and `cli.rs` | 5 | `codex-app-server`, `codex` | Retire both files |

`codex-guardian-v2` also has one test that starts the Code Mode host. It fails
in both runs.

Retiring the last row removes the only use of `app_test_support`, the package in
`app-server/tests/common`. The plan keeps that directory. Dropping it leaves 136
crates and no `app-server` folder.

## The helper binary

A test-only program needs two things, and both crates behind them stay:

- Re-running itself as a sandbox or patch helper, from `codex-arg0`.
- `exec-server --listen`, from `codex_exec_server::run_main`.

**A stand-in limited to those two restored 37 of the 72 tests.** Four more should
pass with a real program. They copy it into a package folder, which a wrapper
script cannot imitate, and they pass there with the old `codex`. That would keep
41 and leave 31 to retire. The helper itself has not been written.

## Stock exec events

Recorded from [`exec_events.rs`](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/exec/src/exec_events.rs)
and its JSONL writer, for the [Phase 5 comparison](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#measurements-and-release-rule).
The table shows both as they were then. [Scripts](exec.md) has the present records.
Skel wraps each event as `{"version":1,"type":…,"data":…}`.

| Meaning | `codex exec --json` | `skel exec --json` |
| --- | --- | --- |
| Session | `thread.started` | `thread.started`, with the temperature if set |
| Turn begins | `turn.started`, empty | `turn.started` with `turn_id` |
| Command begins | `item.started`, `command_execution` | `command.started` |
| Command ends | `item.completed` with output, exit code and status | `command.finished` with exit code and status, no output |
| Patch ends | `item.completed`, `file_change`. A declined patch is reported as `failed`. | `patch.finished`, which keeps `declined` separate |
| Model text | `item.completed`, `agent_message`, for each message | `message`, final answer only |
| Reasoning summary | `item.completed`, `reasoning` | None |
| Approval denied | No event of its own | `approval.denied`, then `turn.denied` |
| Success | `turn.completed` with `usage` | `turn.completed` with `turn_id` |
| Failure | `turn.failed` | `turn.failed`, with a `denied` flag |
| Interrupted | No final event | `turn.cancelled` |
| Warning | `item.completed`, `error`, severity `warning` | Standard error only |

**Skel reported no token usage here then.** It does now. Stock gives input, cached input, cache
write, output and reasoning tokens for each successful turn. Neither
program reported a compaction.

## Stock control

| | |
| --- | --- |
| Source | `e783d554bf`, original lockfile, Rust 1.99.1 |
| Machine | macOS arm64, Apple M4, 16 GB |
| Profile | `release` with `CARGO_PROFILE_RELEASE_LTO=false` and `CARGO_PROFILE_RELEASE_DEBUG=0` |
| SHA-256 | `03efe0faa77f0f05576c65eb1d09b224d9a415f20859b09ed81e5eb467f67f4a` |
| Size | 393,608,824 bytes |
| Check | `verify_skel.py --cli stock` passed offline. It has not contacted DeepSeek. |
| Location | `.local-control/cited-binaries/codex-stock-e783d554bf`, ignored by Git |

**Do not compare its speed with Skel's release build.** The normal profile uses
link-time optimization. That link reached a 30 GB footprint on this 16 GB Mac
and was stopped. Tokens, spend and pass rate are still comparable. It has no
Code Mode host.

## Still open at the time

The [Phase 6 record](phase-6.md) settles the first two. No helper was written,
and `app-server/tests/common` is gone.

1. Write the helper and decide about the 18 `codex sandbox` tests.
2. Decide whether to drop `app-server/tests/common`.
3. Build stock Codex on the Phase 5 machine if that is not this Mac.
4. Building the Code Mode host needs `bindgen` and a prebuilt V8 archive, which
   are not cached. It matters only if the Code Mode tests must be judged.
