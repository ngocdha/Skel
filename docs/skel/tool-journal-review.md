# Skel tool journal recovery review

This review covers [Phase 4, step 2](../skel-history.md#phase-4-qualify-both-protocols),
[stream recovery, item 5](../skel-plan.md#stream-completion-and-recovery) and
the [interruption](sessions.md#after-an-interrupted-command) and
[compaction](context.md#when-the-context-fills) guarantees. The initial review at
`48e041cf8d` found two gaps. Compaction silently discarded an invalid group
and resume accepted a checkpoint with all journal tags removed. The fixes
below stop compaction on a validation error and require every checkpoint
after a journaled step to retain the latest complete group.

## Coverage

Rust tests are named by function. Fixture cases refer to
[Routes](../../scripts/verify_agent_routes.py),
[Recovery](../../scripts/verify_skel_recovery.py) and
[Chat](../../scripts/verify_skel_chat.py). “Added” includes stronger assertions
in an existing case.

| Guarantee | Code providing it | Covering test |
| --- | --- | --- |
| Wait for the whole response. Rejected batches leave no calls, journal entries or effects. | [Skel configuration](../../codex-rs/skel/src/config.rs#L767), [ResponseDelivery](../../codex-rs/core/src/client/response_delivery.rs#L205), [handle_output_item_done](../../codex-rs/core/src/stream_events_utils.rs#L407), [completion gate](../../codex-rs/core/src/session/turn.rs#L4426) | Routes `check_broken_batches` and Chat `FAILURES`. Added rollout inspection and a successful retry after disconnect. |
| Scope a versioned group to its thread, turn and step. Capture unique call IDs, positions and count. | [resume_thread](../../codex-rs/thread-store/src/local/live_writer.rs#L151) binds the file to the thread. [ToolJournalEntry::group](../../codex-rs/history/src/tool_journal.rs#L55) and [observe_item](../../codex-rs/history/src/tool_journal.rs#L189) validate the boundaries. | Routes `check_resume`, Chat `batch`, history `canonical_arguments_and_group_validation` and `require_whole_group_and_ordered_results`. Added `reject_invalid_version_and_boundaries`. |
| Bind each call to its tool name and arguments with SHA-256. Reject ID, digest or step conflicts. | [identity](../../codex-rs/history/src/tool_journal.rs#L102) recursively sorts JSON object keys. [observe_item](../../codex-rs/history/src/tool_journal.rs#L189) recomputes the digest, pairs outcomes and rejects reused steps. | Routes `check_resume`. Added history `reject_changed_name_call_id_or_outcome_digest`, `reject_reused_step_even_with_a_self_consistent_new_digest` and independent digest computation in Recovery `check_journal`. |
| Keep the journal local and preserve legacy readability. A missing route requires explicit confirmation. | [Optional metadata](../../codex-rs/history/src/lib.rs#L86), [rollout payload](../../codex-rs/history/src/rollout_payload.rs#L505), [route check](../../codex-rs/thread-store/src/local/live_writer.rs#L151) | Routes `check_resume`, Chat `batch`, Recovery `threshold` and `check_journal`. |
| Sync **all** intents before constructing even the first tool future. Stop on failure. | [run_journaled_group](../../codex-rs/core/src/session/turn.rs#L3391), [record_journal_items](../../codex-rs/core/src/session/inject.rs#L336), [record_prepared_items](../../codex-rs/core/src/session/mod.rs#L4611) | Routes `check_crash`. Added Recovery `fail-intent` injects an I/O error on the second intent and expects no effects. |
| Explicit flush covers deferred creation, directory creation, drained queues and reopened files. | [write_and_project](../../codex-rs/thread-store/src/local/live_writer.rs#L524), [directory selection](../../codex-rs/rollout/src/recorder.rs#L1722), [add_items and flush](../../codex-rs/rollout/src/recorder.rs#L1819), [reopen](../../codex-rs/rollout/src/recorder.rs#L1867) | [Recorder tests](../../codex-rs/rollout/src/recorder_tests.rs#L1056) include `tool_intent_requires_directory_sync_after_ordinary_writes`. Added `deferred_intent_is_materialized_by_flush_without_persist`, `first_intent_requires_sync_of_created_directories` and `recovered_intent_and_each_result_require_separate_file_syncs`. |
| Run in order and sync each result before the next tool or inference. Calls that cannot change anything may overlap, with their results synced in order. Preserve IDs and metadata through preparation. | [Sequential dispatch](../../codex-rs/core/src/session/turn.rs#L3421), [media preparation](../../codex-rs/core/src/session/mod.rs#L4280), [persistence filter](../../codex-rs/rollout/src/policy.rs#L93) and the same flush as intents | Added recorder `recovered_intent_and_each_result_require_separate_file_syncs`, Recovery `fail-result`, `fail-last`, `crash-between`, `crash-complete`, `retry-results` and Core `journal_outcome_survives_resize_but_the_notice_has_no_journal_entry`. Added Core `only_calls_that_change_nothing_run_side_by_side_and_results_keep_their_order` and `only_a_command_that_its_sandbox_holds_changes_nothing`. |
| A retry must never replay the request that produced a dispatched group. Bound opening retries and respect server backoff. | [Skel retry configuration](../../codex-rs/skel/src/config.rs#L678), [sampling loop](../../codex-rs/core/src/session/turn.rs#L2467), [handle_response_stream_error](../../codex-rs/core/src/responses_retry.rs#L110) | Recovery `retry-results`, `disconnect-results`, `mixed-results`, `no-headers` and Routes `check_broken_batches` retry. Chat `rate-limited`, `unavailable`, `no-headers`, `unauthorized`, `unsupported` cover opening failures. |
| An abandoned group blocks further admission within the same session. | [PendingToolGroup](../../codex-rs/core/src/session/turn.rs#L3418) and the [pre-sampling check](../../codex-rs/core/src/session/turn.rs#L3248) | Added Core `journal_owner_drop_during_intent_recording_blocks_a_second_group`. |
| Cancellation resolves admitted calls in order, including aborted and undispatched work. | [dispatch_call](../../codex-rs/core/src/stream_events_utils.rs#L514), [group loop](../../codex-rs/core/src/session/turn.rs#L3426) | Recovery `interrupt`, `cancel`, `deny` and `batch-deny` check cold replay and worktree contents. |
| Scan the canonical file under writer ownership, even with cached history or a checkpoint. Reject damaged records before any request. Until 28 December 2026 a missing result was refused too. | [Lock and scan](../../codex-rs/thread-store/src/local/live_writer.rs#L94), [check_tool_journal](../../codex-rs/thread-store/src/local/live_writer.rs#L408), [finish](../../codex-rs/history/src/tool_journal.rs#L253) | Routes `check_resume` and `check_crash`, Chat `batch`. Added competing lock, Chat `read`, Recovery `crash-between` and `crash-compaction`. |
| Reuse completed pairs on the first cold request without executing them again. | [Resume history](../../codex-rs/thread-store/src/local/live_writer.rs#L128), [Chat projection](../../codex-rs/core/src/client/chat.rs#L257) | Routes `check_resume` trims the file after a result. Added Recovery `crash-complete` checks a real process exit, both recorded outputs and both effects. |
| For local compaction, summarize without tools. Keep the original task, recent constraints, newest complete group, its diff and failing check, and its associated Chat text. | [latest_group](../../codex-rs/history/src/tool_journal.rs#L32), [build_compacted_history_with_limit](../../codex-rs/core/src/compact.rs#L1051), [is_chat_group_message](../../codex-rs/core/src/client/chat.rs#L346) | Recovery `threshold` and `overflow` compare live and cold requests. Added Core `journal_pins_task_and_group_or_stops_compaction` and history `invalid_latest_group_stops_compaction_and_cannot_be_repaired_by_a_checkpoint`. |
| Retain the original task and latest complete group through hosted Responses compaction. Fail before installing an incomplete group. | [Shared group selection](../../codex-rs/core/src/compact.rs#L990), [remote checkpoint](../../codex-rs/core/src/compact_remote_v2.rs#L619), [output trimming](../../codex-rs/core/src/compact_remote_history.rs#L171) | Recovery `--route hosted-responses --case threshold`, Core `remote_checkpoint_rejects_an_unfinished_journal_group` and `rewriting_preserves_metadata_and_skips_journaled_results`. |
| Require the latest group in every checkpoint and compare all retained groups to the original intents. A checkpoint cannot supply a missing canonical result. | [ToolJournalScan::observe](../../codex-rs/history/src/tool_journal.rs#L161) compares ordered intent hashes and the final turn and step of both scans. | History `checkpoint_replays_only_whole_groups_from_the_same_rollout`, Recovery `check_damaged_checkpoint`, Routes `check_resume`. Added `checkpoint_without_journal_metadata_is_only_valid_before_the_first_group` and `every_checkpoint_must_end_with_the_latest_canonical_step`. |
| On stateless routes, compact at most once on overflow before accepted output when previous work exists. Stop on a second overflow or unusable summary. Never trim a group one call at a time. | [Overflow eligibility](../../codex-rs/core/src/session/turn.rs#L2244), [single retry](../../codex-rs/core/src/session/turn.rs#L2492), [summary validation](../../codex-rs/core/src/compact.rs#L1254), [Chat usage](../../codex-rs/core/src/client/chat.rs#L378) and [encoded size check](../../codex-rs/codex-api/src/endpoint/chat.rs#L59) | Recovery `overflow`, `repeated`, `overflow-message`, `full-message`, `summary-overflow`, `invalid-summary`, `estimate`, Chat `check_compaction` and Routes `check_routes` (oversized fresh prompt). |

## Why the UUID is sufficient for this retry loop

The UUID is minted on admission. It does not deduplicate model requests.
The guard is the control flow. [Deferred calls](../../codex-rs/core/src/session/turn.rs#L3955)
belong to one attempt. An error or missing completion bypasses the group.
[In-stream resampling](../../codex-rs/core/src/session/turn.rs#L4245) clears the
vector and resets completion. That branch is a Guardian review mechanism.
[ResponseResampling::filter](../../codex-rs/core/src/guardian/response_resampling.rs#L63)
ends review buffering when it sees a dispatchable call. There is no ordinary
Skel fixture that reaches this branch with a nonempty vector. The disconnect
test exercises the outer retry, with complete-response buffering enabled.

A successful group can only follow an already successful stream outcome.
Afterward, cancellation returns `TurnAborted`,
[ResponseWork::finish](../../codex-rs/core/src/rollout_budget/work_gate.rs#L115)
returns success, and the outer loop immediately returns the result.
A group error is fatal. [PendingToolGroup](../../codex-rs/core/src/session/turn.rs#L3248)
also blocks further sampling in the same session if the task disappears after
admission. The [owner-drop test](../../codex-rs/core/src/session/turn_tests.rs#L23)
drops the group future during intent recording and verifies that a second
group in the same session fails with a fatal error.

## What survives

- The recorder sets the sync flag at enqueue time. Background writes can
  drain the queue without clearing it. An explicit flush reopens and retries
  failed writes, then calls `sync_data` on the file and, on Unix, `sync_all`
  on the tracked directories. A failed barrier leaves the flag set.
- If the intents cannot be written, no call starts. Since 27 December 2026
  each is then answered as not run, behind the intents in the recorder's
  queue, so the step is complete once the writes succeed. Core
  `calls_that_could_not_be_saved_are_not_run_and_do_not_block_the_session`
  covers it. A failed write of a result still blocks the session.
- A resume syncs the rollout once, after the journal check and before any
  turn. A process killed between writing a result and syncing it leaves a
  line the next one accepts. Until 22 December 2026 nothing synced that
  line, so a later power loss could drop it and block the thread.
- Preparation preserves the journal envelope and call ID on Skel's text
  results. Media content can change. When enabled, an image resize can add
  an unmarked notice. [The metadata guard](../../codex-rs/core/src/session/inject.rs#L349)
  rejects that batch before append. Skel [disables view_image](../../codex-rs/skel/src/config.rs#L854).
- Local compaction distinguishes an unmarked window from a failed scan.
  A malformed or unfinished latest group returns a fatal error before
  replacement. A valid group keeps its original task and associated Chat
  text even under a one-token user budget.
- The hosted Responses fixture exposed a separate failure at `5edd314b4b`.
  Native remote compaction received the tool results but omitted the latest
  group from the replacement history. The next process refused that checkpoint.
  Local and remote compaction now use the same group selection and validation.
  Remote compaction builds its checkpoint from the summary request, so the
  request trimmer must also preserve journaled outputs. Replacing a result with
  a truncation notice would lose evidence while keeping a valid call digest.
  An older checkpoint already missing its group still blocks resume.
- At each checkpoint the canonical scan must have no pending calls. The
  replacement must end its journal with the same turn and step, even if
  an older step used identical calls. Earlier complete groups can be
  omitted. A checkpoint never advances the canonical scan. Unmarked legacy
  history remains readable before the first journaled group.
- Recovery `threshold` changes an argument, strips the journal tags, removes
  the metadata sidecar with the original arguments restored, and drops the
  entire group. Each attempt must fail without traffic or a rollout write.
  These checks rely on the canonical records and do not authenticate the file.
- On uncertainty, Skel refuses inference and tells the operator to inspect
  and resolve changes. The plan's inspection step is manual. Skel performs
  no automated reconciliation. Since 28 December 2026 it records the missing
  results itself and [asks before it goes on](sessions.md#after-an-interrupted-command).

## Verification

On 15 December 2026, the working tree based on `34343e8be0` passed 88
recovery cases on macOS 27.2.1 ARM64. The offline locked debug build used
Rust 1.100.1 with debug information and incremental compilation disabled.
Its SHA-256 was
`2cfed70be090ad00ef43a4eff12d0de0eb7ab6fa112e753eb6d6968c98e21fe3`.

Before the fix, device Responses was still waiting for headers after seven
seconds with a one-second idle limit. The SSE reader only started its
timer after headers arrived. [Core](../../codex-rs/core/src/client.rs#L2413)
now applies the timeout while opening HTTP streams on validated Skel
routes. The ordinary Codex path retains its previous behavior.

The table counts attempts to send the two saved results. It excludes
the initial request that produced the writes and the cold resume.

| Route | Cases passed | Missing stream terminator | HTTP 503 then missing terminator | No headers |
| --- | ---: | ---: | ---: | ---: |
| Device Responses | 22 | 2 | 2 | 2 |
| Device Chat | 23 | 1 | 2 | 2 |
| Hosted Chat | 23 | 1 | 2 | 2 |
| Hosted Responses | 20 | 5 | 5 | Core test only |

Chat stops on EOF after the stream opens. Responses can retry the same
request within the remaining budget. All retries carried the same JSON
body. The incomplete proposal for a third write never appeared in history
or a later request. After cold resume, the sentinel still contained `12`
and the journal contained exactly two intents and two outcomes.

The no-headers fixture sets a one-second limit and one retry. The built-in
hosted provider uses a fixed default, so [Core tests](../../codex-rs/core/src/client_tests.rs#L1012)
exercise both validated route markers and a stock control with delayed
headers. All 71 Core client and retry tests and 10 Skel tests passed.
The same binary passed 21 Responses cases, 58 Chat cases, five hosted
Responses TLS cases, route checks and both macOS network checks. The
protocol fixtures used loopback servers only. The 11 new recovery cases
have only run on macOS ARM64.

On 15 December 2026, the working tree based on `5edd314b4b` passed 77 local
recovery cases on macOS 27.2.1 ARM64. These included 19 device Responses,
20 device Chat, 20 hosted Chat and 18 hosted Responses cases. Hosted
Responses stops on the first context error, so it has no repeated-overflow
case. The five hosted Responses TLS cases, route checks, 62 Core compaction
tests, 53 history tests and 10 Skel tests passed. The locked offline debug
build used Rust 1.100.1 with debug information disabled. The binary SHA-256
was `568f4ffd8dbedf920ef01976cc891c55220a7e286d92260bc1b3c49c4b56ea5c`.
The new hosted Responses cases have only run on macOS.

In the earlier run, all 59 recovery cases and the standalone interrupt check passed on both
Debian 12.15 ARM64 and macOS ARM64. The recovery suite ran 19 device
Responses, 20 device Chat and 20 hosted Chat cases against local fixtures.
On Linux, the `LD_PRELOAD` helper injected three write errors and three
abrupt exits on each route. A separate check verified the exact byte prefix
left by each fault and an unmodified control write.

The Linux run used the working tree based on `48e041cf8d`, Rust 1.100.1,
glibc 2.36 and Python 3.11.2 on Docker Desktop's ARM64 Linux 7.0.14-linuxkit
VM. The offline locked debug build used system OpenSSL with debug information
and incremental compilation disabled. The binary's SHA-256 was
`c13d83e33ec12fa7818f954b8688b115d5852570368a54ffbcb2173f3666d11f`.
The test container ran as UID 65534 with no capabilities, external network
or host mounts. Docker's default seccomp filter blocked user namespaces,
so this isolated container ran without that outer filter. Skel used
bubblewrap 0.8.0. Native x86-64 Linux qualification remains open.

The first Linux run exposed a false pass. The shell recorded PIDs 2 and 3
inside bubblewrap, which were unrelated to the verifier's PID namespace.
The [shared verifier](../../scripts/verify_skel.py) now resolves both
markers through `NSpid` in the CLI's descendant tree before sending SIGINT.
A missing or ambiguous match fails the test. The suite passed again with
the corrected checks.

On macOS, the locked build, all 53 history tests, four recorder tests,
32 selected Core tests, route checks and 58 Chat cases also passed. The
Chat suite includes valid and invalid eight-call batches on both routes.

## Reproduction

Run from the repository root. The local recovery verifier uses a C compiler
and a [test-only write fault helper](../../scripts/skel_journal_fault.c) on macOS or
Linux. The helper stops the process inside a real rollout write, after writing
a complete result line or part of a checkpoint. This precedes the recorder's
sync acknowledgement. The tests distinguish process exit from power loss.
The recorder tests separately force sync failures. Resume runs without the helper.

```sh
(cd codex-rs && cargo test --locked -p codex-history)
(cd codex-rs && cargo test --locked -p codex-rollout --lib intent)
(cd codex-rs && cargo test --locked -p codex-core --lib -- compact::tests:: record_initial_history_reconstructs_ journal_)
(cd codex-rs && cargo test --locked -p codex-core --lib -- compact::tests:: compact_remote_v2:: compact_remote_history::)
(cd codex-rs && cargo test --locked -p codex-core --lib -- responses_http_bounds_header_wait_only_on_validated_routes)
(cd codex-rs && cargo test --locked -p skel)
(cd codex-rs && cargo build --locked -p skel)
python3 scripts/verify_skel_hosted_responses.py --binary codex-rs/target/debug/skel
python3 scripts/verify_agent_routes.py --binary codex-rs/target/debug/skel
python3 scripts/verify_skel_chat.py --binary codex-rs/target/debug/skel
python3 scripts/verify_skel_recovery.py --binary codex-rs/target/debug/skel
python3 scripts/verify_skel.py --cli skel --binary codex-rs/target/debug/skel --case interrupt
```

Use `--case threshold` to isolate the checkpoint checks across all five
routes. Add `--route custom-responses` for the DeepSeek loopback fixture,
or `--route hosted-responses` for native remote compaction alone.
The fixture refuses WebSocket upgrades and returns a synthetic compaction
item over loopback HTTPS when it receives a `compaction_trigger`.
