# Phase 4 qualification

Record of 14 to 19 December 2026. The phase ended at `6c9397f1e2`. It is not kept up to date: see
[Testing](testing.md) and [Status](status.md) for how it is now. Part of [Skel's guide](README.md).

The initial 14 December 2026 offline checks used isolated homes, synthetic credentials
and the [offline direct-tool build](baseline/README.md#reproduce-the-build)
on macOS 27.2.1 arm64 with Rust 1.100.1. The debug build used the working
tree based on `420c4962bb`. Its SHA-256 was
`bd17951e97eb9c786adac9c025e8609e6cb513c7041cd9ddb12047fe7289f3e0`.

| Route | Local evidence | Live qualification |
| --- | --- | --- |
| Device Responses | 12 recovery cases passed. Legacy confirmation and crash checks passed. A crash after a write left one marker. Resume refused the unfinished call. | [Local Nanbeige](device-nanbeige.md) passed read, repair and cold resume on macOS arm64, including three repeats under build pressure. [Qwen3.5-4B](device-qwen.md) passed ten trials on two server builds, then [five more](device-qwen.md#repeat-on-the-phase-4-code) on the Phase 4 code. |
| Device Chat | 13 recovery cases passed, including the local size estimate. Partial groups and a switch to Responses stopped before dispatch. | [Local Nanbeige](device-nanbeige.md) passed scoped read, repair and cold resume, including three repeats under build pressure. A write-enabled inspection failed when the model made an unrequested edit inside the workspace. [Qwen3.5-4B](device-qwen.md) passed ten trials on two server builds, then [four more](device-qwen.md#repeat-on-the-phase-4-code) on the Phase 4 code, and made no unrequested edits. |
| Hosted Chat | 13 recovery cases passed over loopback TLS. Partial groups and a changed host stopped before a proxy connection. | Pending |
| Hosted Responses | Five [loopback TLS cases](../../scripts/verify_skel_hosted_responses.py) passed, including HTTP fallback after a rejected upgrade, repair and cold resume with a rotated synthetic key. | Pending |
| Custom hosted Responses | Seven [loopback TLS cases](../../scripts/verify_skel_custom_responses.py), four verifier cases and 23 [recovery cases](../../scripts/verify_skel_recovery.py) passed, including interrupted writes and a torn checkpoint. | [DeepSeek Flash](deepseek-verification.md#verify-deepseek-responses) passed default and zero-temperature probes, a verified repair, [post-turn compaction and cold resume](deepseek-verification.md#check-compaction-and-resume), and [again](deepseek-verification.md#repeat-on-the-phase-4-code) on the Phase 4 code. With Skel's prompt and tools it passed a [multi-step task](deepseek-verification.md#run-the-multi-step-task), two cold resumes and a returned argument error and patch failure on Linux. Crash tests used loopback only. |
| Claude Code | 40 [fixture cases](../../scripts/verify_skel_claude.py) passed on Linux, including rejected credentials, usage credits, duplicate calls, calls sent back for a wrong argument, a chosen effort, a thought shown and reopened, quota recovery, denial, steering, compaction, and child cancellation by Ctrl-C or SIGTERM. The [real CLI](../../scripts/verify_skel_claude_cli.py) passed a repair and resume against a local model server at each effort, with thoughts saved and two calls sent back. | [Haiku Medium](claude-probe.md#haiku-verification) passed interactive and unattended repairs on macOS arm64, before the route was rebuilt. Since then Sonnet 5.6 passed one unattended repair and resume on Linux. [No more live runs are planned](../skel-history.md#subscription-only-qualification). |
| ChatGPT subscription | [Browser callback](../../skel/cli/src/chatgpt/browser.rs), [signed-token and refresh tests](../../skel/cli/src/chatgpt_tests.rs) and [credential isolation](../../scripts/verify_agent_routes.py) passed on macOS arm64. | Open-source sign-in and public catalog access passed. [Automated browser spending check](chatgpt.md#check-spending-controls-on-a-personal-plan) passed on macOS for one Plus account. Batch and interactive repairs, cold resume, denial and interruption passed on macOS arm64. Direct CLI access to billing settings, live refresh and sign-out qualification, and native Linux checks remain open. |

On 15 December, Skel registered with OpenAI’s open-source browser flow
on macOS 27.2.1 arm64. The locked Rust 1.100.1 debug build based on
`06425334af` used `CARGO_PROFILE_DEV_DEBUG=0` and had SHA-256
`5bd5f21164d423f4fafa40ebc694c69f727a0853dc9484cbc52d763a27eb5bc4`.
Separate CLI processes reused the registration. Status reported an
unexpired token with `chatgpt.tokens.use.direct`. The public catalog
returned nine visible models. Verification stopped before inference with
exit 1. The account stayed signed in. No prompt, tool call or model
generation was part of the check.

On 15 December 2026, the account holder confirmed a saved weekly Skel
limit of 100% and app credit use **off** for the personal Plus account
used for Skel sign-in. This passed the manual pre-inference check for
that account at that time. The catalog recheck again returned nine models.
The separate Codex usage view showed available included usage and zero
credits before and after the check. That view cannot identify the Skel
registration or establish its spending controls. No settings changed.

At 13:32 UTC+7 on 15 December 2026, a read-only automated check of
ChatGPT Settings → Usage independently confirmed the Plus account’s
saved controls. Connected App Limits showed one Skel entry, plan use
enabled and a 100% limit. The switch allowing apps to use credits after
plan exhaustion was explicitly off. Save was disabled. Automatic reload
was off, the balance was zero and both usage windows had allowance left.
The credit switch established the spending restriction.

This result applies to the displayed account at the time of the check.
The page showed the app name without an OAuth client ID. The CLI again
listed nine visible models and exited 1 because it could not verify the
controls for its registration. No settings changed and Skel sent no
inference request during that check.

On 15 December 2026 the [live suite](../../scripts/verify_skel_chatgpt.py)
passed on macOS 27.2.1 arm64 with the open-source grant, a fresh browser
check and `gpt-5.6-luna` at low effort. Both batch and interactive approval
changed only the expected subtraction in `counter.py`. The host verified
the failing test before each repair, the exact patch, passing test and
preserved user edits. Cold resume made no second write. Denial and
interruption at approval left the original files intact. Each session
recorded one read and one patch proposal with matching outcomes.

The browser showed plan access enabled at 100%, app credits and automatic
reload off, zero balance and no credit usage recorded before and after.
The shared five-hour allowance went from 92% to 89% remaining and the
weekly allowance from 27% to 26%. Other activity counts toward both.
No additional spend was observed. The CLI relies on the operator for
the spending check and never treats the catalog as billing evidence.

After the live run, the CLI added a check for profile-level login and
workspace restrictions. The rebuilt Skel and provider suites passed
68 tests on macOS. Loopback TLS covered repair, quota and cold resume,
rejected credentials, denied access, redirects and service failure.
Each failed inference made one POST. Changing the registration or tool
policy blocked replay. A synthetic credential scan covered files in the
test home outside the credential store. The route fingerprint ignores
the per-process read-only helper directory while preserving the actual
sandbox permissions.

All 19 Skel tests and the route suite passed. Loopback fixtures covered
state and PKCE, client ID reuse, signed identity, changed accounts, lost
permissions, rotating credentials, revocation, redirects and rate limits.
Separate CLI processes rejected linked credentials, ignored the earlier
device-code file and preserved synthetic stock credentials and sessions.
The earlier device-code usage snapshot applies only to that retired flow.

On 15 December, the working tree based on `48e041cf8d` passed all 59
[recovery cases](tool-journal-review.md#verification) on Linux ARM64 and macOS
ARM64. All 58 Chat cases passed on macOS, including eight-call batches and
rejection of an invalid fifth call on both routes. Use `--case wide-batch`
or `--case wide-batch-invalid` with the Chat verifier to isolate those checks.
These tests used local fixtures only.

The follow-up build based on `5edd314b4b` passed 77 local recovery cases
on macOS arm64. The added 18 hosted Responses cases cover native compaction,
cold resume, faults and approvals over loopback TLS. The [journal review](tool-journal-review.md#verification)
records the failure before the fix and the passing build hash.

On 15 December, the build based on `34343e8be0` passed 88 recovery cases
on macOS arm64. The [journal review](tool-journal-review.md#verification)
records the timeout fix and the retry limits observed after two writes.

On 15 December, the working tree based on `df5fd7e866` passed 92 recovery
cases with `--standalone` on macOS 27.2.1 arm64. Device Responses passed 23,
device Chat and hosted Chat passed 24 each, and hosted Responses passed 21.
The locked Rust 1.100.1 debug build used `CARGO_PROFILE_DEV_DEBUG=0`. Its SHA-256
was `dbdd7446b9577ba705bb3813147609e16ba0d822fdc4c3784bbaab5eda319c0f`.
The 28 approval and interrupt cases passed again after moving their launch
directory outside the project. These runs used loopback fixtures only.
The [closing run](#failure-matrix) repeated them on native x86-64 GNU/Linux
with a development build, and the [Phase 4 control](#phase-4-control) with a
release build.

On 16 December, the working tree based on `9f7dfb35f0`, including the context
reset fix, ran `python3 scripts/test_skel.py --offline` on Linux ARM64. All
eight fixture scripts passed, including Claude Code and `context-reset` on all
five routes. The Core library tests and every other listed crate passed,
except two `codex-linux-sandbox` integration tests:
`unsupported_system_bwrap_falls_back_to_bundled_bwrap` and
`root_metadata_symlinks_cannot_reopen_approved_denials`. Both use the system
bubblewrap as a stand-in for the bundled one and need its `--argv0` option,
added in 0.9.0. Debian 12 ships 0.8.0. Both passed with
[the repository's bubblewrap](https://github.com/ngocdha/Skel/blob/c07787bb03/codex-rs/bwrap/build.rs), the second only
as root in the container, since it skips itself for an unprivileged user.
Skel handles 0.8.0 through its own compatibility path.

That run used Debian 12, Rust 1.100.1 and glibc 2.36 on Docker Desktop's Linux
7.0.14-linuxkit, as an unprivileged user with no capabilities or network.
Bubblewrap needs two Docker options there: `--security-opt seccomp=unconfined`
for user namespaces and `--security-opt systempaths=unconfined` to mount
`/proc`. Add `--device /dev/net/tun`, or three transparent TCP tests skip
themselves and still count as passed. They passed with it. With 7.7 GB of
memory, set `CARGO_BUILD_JOBS=1` and link Core's test binary with the
toolchain's `rust-lld`. GNU ld ran out of memory. This run doesn't replace the
native x86-64 check.

A rehearsal of the [Linux CI](testing.md#linux-ci) suite job passed the same day in an
Ubuntu 24.04 ARM64 container with bubblewrap 0.9.0 and an empty build folder.
All 12 steps of `test_skel.py` passed, including the two tests above. Of the
sandbox tests that never ran, only one for WSL said so. The script missed those
that skipped without a message: the other WSL tests and
`packaged_bwrap_rejects_tampering`.

The same job then passed on GitHub's native x86-64 runner, in
[run 49753413752](https://github.com/ngocdha/Skel/actions/runs/49753413752).
All 12 steps passed, including 131 recovery cases and 3,246 Core tests. The
script again reported one WSL test and missed the same silent skips. The
runner had Ubuntu 24.04.5, Linux 7.0.0-1020-azure, glibc 2.39, Rust 1.100.1,
bubblewrap 0.9.0, 2 CPUs and 7.7 GB of memory. This was a development build
without `--standalone`. The release job first ran for the
[Phase 4 control](#phase-4-control).

On 19 December the Phase 5 Stage A branch ran `python3 scripts/test_skel.py`
on macOS 27.2.1 arm64 with Rust 1.100.1. All 14 steps passed, including
`verify_skel_saved_output.py`, 3,303 Core library tests and a terminal
launch under the lingering session leader. Core's integration suite
(`cargo test -p codex-core --test all`, `RUST_MIN_STACK=8388608`) then
passed 3,236 tests with 586 ignored, after fixing two tests that could only
fail on macOS. The run peaked at 6.6 GB with three build jobs.

The earlier device build based on `f8a7083f72` also passed the route
checks, 19 Responses cases, 51 Chat cases including two inspection controls, 38 recovery cases and two
macOS [network checks](../../scripts/verify_skel_device_network.py).
The build based on `d4a7d88dde` with the device usage request passed the
route checks, 21 Responses cases, 54 Chat cases, 38 recovery cases and both
network checks. The added cases cover the compaction loop and writes that
workspace-write must refuse.
The [live trial report](device-nanbeige.md) records the build hash, tested
settings, memory counters and limits of the network evidence.

The hosted Responses listener never forwards traffic. It verified a shell
test with synthetic Claude credentials excluded, one POST each after HTTP
400 and 401, five attempts during a 503 outage and zero POSTs when TLS trust
failed. Skel disables unbounded connection retries. Core owns the retry
budget after provider-specific authentication recovery. The stock application
keeps its original retry settings.

The [route verifier](../../scripts/verify_agent_routes.py) also checks a
changed argument digest, a torn record, an unfinished call hidden by a
synthetic compaction checkpoint, a Responses stream that closes after a call
and a local server that is not running. The recorder test forces a directory sync failure and verifies
that the writer reports the error before acknowledging an intent.

The [recovery verifier](../../scripts/verify_skel_recovery.py) exercises
the four original routes with `fixture-model` and a fifth route with
`deepseek-flash` on a local TLS server. The custom route checks that
generation, summary and replay requests keep temperature zero, thinking
off, the pinned endpoint and the correct synthetic key. Run the built-in
OpenAI checkpoint case or the full custom route with

```sh
python3 scripts/verify_skel_recovery.py --binary "$agent" --route hosted-responses --case threshold
python3 scripts/verify_skel_recovery.py --binary "$agent" --route custom-responses
```

To check a standalone installation, run the suite with `--standalone`.
It copies only the specified executable to a temporary directory. The child
search path is `/usr/bin:/bin`, which must supply Git, Python 3 and a shell
and must contain none of `skel`, `codex`, `codex-linux-sandbox` or `apply_patch`.
In this mode, approval and interrupt checks launch with `--cd` from outside
the checkout and resume directly from the recorded directory.
To isolate the cross-directory case on all five routes, run

```sh
python3 scripts/verify_skel_recovery.py --binary "$agent" --standalone --case poll-resume
```

The suite checks the following behaviors.

- `poll-resume` starts through a symlink, patches the failing counter and
  verifies the fix independently. A fresh process resumes from outside the
  project, runs the test and polls its session ID with `wait_command`. Another
  process checks the three saved results. A missing or incorrect directory,
  a file in place of the directory and a project file that changes the model,
  provider, address or key each stop before the listener sees a request.
- Three injected write failures and three abrupt exits check dispatch order,
  restart after the final result and rejection of a torn checkpoint. See
  the [journal review](tool-journal-review.md#verification) for Linux and macOS results.
- `disconnect-results` drops the stream after a third write is proposed.
  `mixed-results` first returns HTTP 503. Neither case executes that write.
  `no-headers` stalls the request carrying the two saved results on the
  four configurable routes. A fresh process replays both results once.
- A 16,384-token window and scripted usage trigger compaction. The summary
  omits the diff and failing test. Both results and a late instruction
  survive the next request and a fresh process. Changing a call in the
  saved checkpoint blocks resume before a request.
- `refused-groups` pairs valid writes with calls their handlers cannot parse.
  No write runs, each call keeps one result, and a fresh process replays them.
- `damaged-groups` sends sixteen damaged Responses answers on one thread, such as
  a duplicate or missing call ID, invalid JSON, a refusal or the length limit,
  with the fault before and after a valid call. Each fails once with its own
  reason, runs nothing and still counts its tokens. The next turn never
  sends a rejected call.
- `sandbox-workspace` and `sandbox-read-only` try writes that the policy must
  refuse: above the working directory, into the Git index, through a symlink
  and with the patch tool. Nothing changes on disk.
- `ordered-text` puts Responses text before, between and after two writes. The
  order and IDs hold in the next request, on disk, after resume and up to
  compaction. Each write runs once.
- `context-reset` uses a model catalog that asks for context resets and extra
  tools. Neither appears, and a `new_context` call runs nothing. Turning on
  `token_budget` before a resume fails without a request, and the session
  still resumes once it is off.
- `interrupted-summary` ends a Responses summary as interrupted. No checkpoint
  is installed and cold resume still has the full history.
- A context error allows one retry on the four stateless routes. Built-in OpenAI
  Responses stops on the first overflow. An oversized compaction request
  and a tool call in place of a summary stop the turn on all five routes.
- `overflow-message` reports the overflow in the message alone, under a
  generic code, in DeepSeek's words on the hosted routes and vLLM's on the
  device routes. It recovers as `overflow` does. In `full-message` the server
  answers every later request that way, the summary request included. Each
  turn then ends after one summary request and at most two steps.
- Ctrl-C after one write stops a shell and its child, cancels a queued
  write and preserves all three outcomes for the next process.
- Terminal approval permits an independently verified repair. Denial,
  cancellation during approval and unattended denial leave the tree
  unchanged, and so does declining a command. The prompt must show the exact
  file and lines. Replacing the target with a symlink or changing the line being
  patched while approval is pending preserves those edits. An edit elsewhere
  in the file survives the approved patch.

Both Chat fixtures also fill the local request estimate with earlier text.
The listener receives only the smaller summarization request and the
compacted continuation for that turn.

Continuous host network enforcement during repairs and memory measurements
with a live model on a quiet machine remain open.

## Failure matrix

On 16 December 2026 each row of the [failure matrix](decisions.md#qualification-matrix)
was compared with the tests that run in [the suite](testing.md#verify-without-a-model).
Missing checks on the two release routes, device Responses and custom hosted
Responses, were added. All rows use local fixtures. They do not certify a
real server.

| Row | Checked by | Result and limits |
| --- | --- | --- |
| Text, one and two tool calls | `retry-results`, `ordered-text`, the route verifier and the DeepSeek verifier | Passed. The second request must equal the first plus the answer, its calls and their results. |
| Split frames, interleaved tools, usage | [Stream tests](../../codex-rs/codex-api/src/sse/responses.rs) for Responses and [Chat](../../codex-rs/codex-api/src/sse/chat_tests.rs) | Passed at widths of 1, 2 and 7 bytes and whole, with and without usage. |
| Bad IDs or arguments, unknown tool, early end, refusal, length limit | `damaged-groups`, `refused-groups`, `disconnect-results` and the Chat verifier | Passed. |
| Patch, denied write, symlink, stale file, cancelled approval | The approval and `sandbox-*` cases | Passed on all five routes. |
| Timeout, disconnect, crash, interrupt | The journal cases and `interrupt` | Passed. The built-in OpenAI timeout is fixed, so only Core tests cover it. |
| Small context, compaction, resume with late instructions | `threshold`, `overflow`, `repeated` and the summary cases | Passed. Device routes now use llama.cpp's real overflow error. DeepSeek's Responses error is unknown, and `overflow-message` and `full-message` send its Chat wording. Only device Chat has a long loop that compacts repeatedly. |
| Phase 5 checkpoints | None | Not applicable then. The [checkpoint runner](deepseek-verification.md#check-the-checkpoint-and-the-meter) has an offline check now. |
| Project override, server down, redirect, missing key, changed profile | `poll-resume`, the route verifier and the two hosted Responses verifiers | Passed. On Linux a direct connection that ignores the proxy would go unseen. The [macOS network check](../../scripts/verify_skel_device_network.py) covers that. |
| Clean install without old binaries | The suite runs the recovery cases with `--standalone` | Passed on native x86-64 Linux and macOS arm64, with development and [release builds](#phase-4-control). |

The new checks found four faults, all fixed:

- Device routes did not recognize llama.cpp's overflow error, so a full window
  ended the turn instead of compacting. The old fixture sent OpenAI's error.
- Built-in OpenAI Responses followed a redirect to another host with the
  transcript. The key was not sent.
- Built-in OpenAI Responses without a key sent the prompt to OpenAI unsigned.
  It now stops before connecting.
- Token usage from an answer with a duplicate ID or invalid arguments was
  missing after a restart.

The closing run used CachyOS on x86-64 with Linux 7.3.9 and Rust 1.100.1.
All 154 recovery cases passed with `--standalone`: 32 on each release route and
30 on each of the others. The other seven fixture scripts passed. The
`dev-small` build had SHA-256
`e229c9a3463cef348c28d3a5badd1ea9662363840cae1a24f87fdd18fe903372`.
In the Rust half 6,053 tests passed and one failed:
`shell::tests::test_current_shell_detects_zsh`, which also fails without
these changes on that machine.

## Phase 4 control

On 17 December 2026 commit `6c9397f1e2` was tagged `skel-phase4`. It was the
rollback point for the Phase 6 deletions and the base for Phase 5. The comparison in
Phase 9 that it was also kept for has been dropped.

| | Linux x86-64 | macOS arm64 |
| --- | --- | --- |
| Built from | `6c9397f1e2` in [run 49970949982](https://github.com/ngocdha/Skel/actions/runs/49970949982) | `ff84c93830`, which has the same `codex-rs` |
| Machine | Ubuntu 24.04.5, Linux 7.0.0-1020-azure, glibc 2.39, bubblewrap 0.9.0, 2 CPUs, 7.7 GB | macOS 27.2.1, Apple M4, 16 GB |
| SHA-256 | `02856989fc18a280f09e16324301ada5a8f9255145a34d2bf68a77a4328b4e5d` | `f0ae55a03fce2757d0be27b4cd8ee9927b8b858c9e7e6de39d1ed2809464ab7d` |
| Fixture scripts on the release build | 7 of 7 | 8 of 8, see below |
| Recovery cases, `--standalone` | 154 of 154 | 154 of 154 |
| Skel's release tests | 25 passed | 23 passed |
| Full suite, development build | 12 of 12 steps, 6,144 Rust tests | 13 of 13 steps, 5,848 Rust tests |

Both used Rust 1.100.1 and the locked `release` profile. `Cargo.lock` had SHA-256
`e416bd636e98f3da3116f12131f432e70004fe32054182ecb2dcfde013e182f1`.
GitHub does not keep the Linux binary. The macOS one is in the ignored
`.local-control/phase4-freeze/` directory with the logs and dependency lists.
The only Linux test that did not run needs Windows Subsystem for Linux.
Skel's macOS release tests ran later that day on `197c5243ff`, which has the
same `codex-rs`. The other two tests are Linux only.

On macOS the route verifier first failed on the release build in 7 of 8 runs.
A background task adds Git details to a request's metadata, and this build
sent its first attempt before they were ready. The retry then differed. The
verifier now ignores those details and passed 10 of 10 on that binary.

| macOS release build, five fresh processes each | New home | Same home again |
| --- | ---: | ---: |
| Start to first request, median ms | 65.3 | 51.9 |
| Range, ms | 62.4–71.9 | 46.3–53.3 |
| Memory while waiting for the model, KiB | 65,248–66,384 | 64,976–65,312 |

These use a loopback server, and other programs were open. They are not
comparable with the unoptimized [13 December figures](baseline/README.md#observations-on-apple-silicon).
The binary is 207,362,760 bytes with line tables and symbols. The
[dependency graph](https://github.com/ngocdha/Skel/blob/197c5243ff/docs/skel/dependency-graph.txt) was refreshed. On macOS `cargo tree`
confirmed every row except the stock CLI and TUI, whose crates were not
cached. The Linux counts still come from manifests.

## Live repairs at the interactive prompt

On 16 December 2026, the `dev-small` build of `346640485c` fixed a one-line
bug in a small practice repository on both release routes. The profile was
read-only with on-request approvals. The patch waited for a typed `y`, the
model ran the failing test, and a separate run of the test then passed.

| Route | Model | Approved repair | Declined repair |
| --- | --- | --- | --- |
| Device Responses | Qwen3.5-4B, 16,384-token window | Passed | File unchanged in 3 of 3. The model kept retrying through the shell and the sandbox blocked each attempt. |
| Custom hosted Responses | `deepseek-flash`, high effort | Passed | Not run |

In the declined runs Qwen repeated one blocked command until the driver
stopped it after 100 seconds. That build had no limit on
repeated identical calls. Skel now [has one](sessions.md#when-a-model-repeats-itself).
That build sent no event for a blocked command, so the prompt looked frozen.
Later builds report each one.
