# Skel test-gap research

20 December 2026 · macOS arm64 · `main` at `b516780224` · fixes in `4f78287b80`

This is an adversarial search for unit and integration tests that today's
suites miss. It covers the `skel` crate, routing, resume safety, home
isolation, `apply-patch`, sandbox policy, saved shell output and the Chat
and Responses stream decoders. The existing tests, fixtures,
[code audit](code-audit.md) and [journal review](tool-journal-review.md)
were read first, so covered cases are left out.

**Confirmed** means a throwaway test or probe ran on this checkout and
showed the behaviour. Every probe was removed afterwards. **Suspected** means
the code supports the idea but nothing was run. Paths are relative to
`codex-rs/` unless they start with `scripts/` or `docs/`. Skel's own crates have since
moved from there to `skel/`, where `skel/src` is `skel/cli/src`. No probe used live
inference, and none ran on Linux.

## Bugs found

Ranked by impact on Skel's core promises: staying inside the permission
policy, verified edits and safe resume.

| # | Area | Bug | Status |
| --- | --- | --- | --- |
| 1 | Sandbox | Commands can write Skel's own home when a writable root contains it | Fixed |
| 2 | apply-patch | `Move to:` the same file deletes it and reports success | Fixed |
| 3 | apply-patch | The pre-flight check approves a diff different from the one applied | Fixed |
| 4 | Responses | The strict check counts calls, so an unfinished and an unannounced call pass | Fixed |
| 5 | Responses | A second `response.created` splices two generations into one group | Fixed |
| 6 | Responses | Unknown `*_call` items are dropped while the other calls in the group run | Fixed |
| 7 | apply-patch | A `@@` header equal to the changed line edits a later duplicate | Fixed |
| 8 | apply-patch | A missing trailing blank context line is inserted as a new line | Fixed |
| 9 | Resume | The route fingerprint ignores features that change tools, approvals and sandboxing | Fixed |
| 10 | apply-patch | More wrong-place edits: blank-only hunks, additions under a header, first fuzzy match | Fixed |
| 11 | Chat | Audit finding 5 is still open: the outcome depends on how HTTP splits the body | Fixed |
| 12 | Processes | A `setsid` background process survives Skel's exit on macOS | Documented, not fixed |
| 13 | Saved output | The “full output” file is cut past the 1 MiB collection cap | Fixed |
| 14 | Saved output | Output saved by a crashed run is never removed | Fixed |
| 15 | Terminal | Provider error text reaches the terminal unescaped in interactive mode | Fixed later |

### Fixes

Every bug marked Fixed above has a regression test that fails on `b516780224`
and passes with the fix.

| Bug | Fix | Test |
| --- | --- | --- |
| 1 | `config::load` adds the home as a read-only entry when a sandboxed policy could write it, and refuses a profile that still can | `config::tests::commands_cannot_write_a_home_inside_a_writable_root` |
| 2, 3 | `check_distinct_targets` refuses a move onto the source, by spelling, ASCII case (macOS/Windows only) or resolved path through the nearest existing ancestor. Verification also refuses two operations on one file, except `Delete File: b` followed by `Update File: a` with `Move to: b` | `apply-patch/tests/suite/regressions.rs` |
| 7, 8, 10 | A header equal to the first removed line anchors on itself. A dropped trailing blank line must end at the end of the file unless it is trailing context. Additions under a header go after it. Loose matches that ignore indentation must be unique (headers excepted). The commonest line ending wins | `apply-patch/tests/suite/regressions.rs` |
| 4, 5, 6 | `OutputCheck` tracks calls by ID and type, faults on a second `response.created`, a repeated call, a status other than `completed`, an unsupported call type, a completion without a response and a final output that differs from the stream | `strict_output_tracks_each_call_and_the_response_identity` |
| 9 | `route::identity` also hashes the optional features that are on. Profiles with none keep their old fingerprint | `builtin_responses_distinguishes_auth_routes_without_sending_a_request` |
| 11 | `read_answer` ends at the `[DONE]` frame, counts bytes only through it and ignores the tail | `the_done_frame_ends_the_answer_at_every_split_point` |
| 13 | Output that collection already cut is not saved. The marker reports the omitted bytes | `skel_does_not_save_output_that_collection_already_cut` |
| 14 | Each session holds a lock beside its folder. Startup removes other threads' folders whose lock no session holds | `startup_clears_saved_output_that_no_live_session_holds` |

Bug 12 has no fix: macOS has no PID namespace, and a process that leaves
its group with `setsid` cannot be found afterwards. The
[guide](exec.md#background-servers) now says so. Bug 15 was later
reproduced and [fixed](#15-provider-error-text-reaches-the-terminal-unescaped).
The end-to-end probes in this document were not rerun against the fixes.

### 1. Commands can write Skel's own home

Stock Codex keeps `.git`, `.agents`, `.codex` and `.aws` read-only inside a
writable root ([protocol/src/permissions.rs:62-65, 1068-1073](../../codex-rs/protocol/src/permissions.rs#L1068)).
Nothing protects Skel's home, and `config::load` never checks whether the
policy can write it. A unit probe loaded a `workspace-write` profile through
`config::load` with the home at `<cwd>/.skel`:

| Path under the working directory | Write allowed |
| --- | --- |
| `.skel/test.config.toml`, `.skel/sessions/x.jsonl`, `.skel/.env` | **yes** |
| `.git/hooks/pre-commit`, `.codex/config.toml` | no |

An end-to-end probe on the DeepSeek TLS fixture used a temporary `HOME`,
the default `~/.skel` and cwd = `$HOME`. A sandboxed command appended to
`$CODEX_HOME/trial.config.toml`, and the stock-name control
`$HOME/.codex/probe` was denied. With cwd = `$HOME/work` the same write
failed with “operation not permitted”. From inside the sandbox, a command could:

- rewrite the profile so the next run uses `sandbox_mode = "danger-full-access"`
  and `approval_policy = "never"`
- replace the arg0 alias `$CODEX_HOME/tmp/arg0-macos/codex-arg0*/apply_patch`
  with a script. The next `apply_patch` printed the planted marker
- append to `$CODEX_HOME/shell_snapshots/*.sh` (whether this runs was not confirmed)
- plant files in `skel-output`
- do all of the above through the declared `apply_patch` as well as the shell

**Linux is likely worse (suspected, traced through the code, not run).**
`codex_linux_sandbox_exe` lives at
`CODEX_HOME/tmp/arg0-linux/codex-arg0*/codex-linux-sandbox`
([arg0/src/lib.rs:428-490](../../codex-rs/arg0/src/lib.rs#L428), passed in at
[skel/src/config.rs:577](../../skel/cli/src/config.rs#L577)), and the host
runs that path as the sandbox launcher
([sandboxing/src/linux.rs:173](../../codex-rs/sandboxing/src/linux.rs#L173)).
A command that replaces it would make the next command in the same session
run unsandboxed. The integrity check that could notice is disabled
([exec-server/src/sandbox_integrity/runner.rs:18](../../codex-rs/exec-server/src/sandbox_integrity/runner.rs#L18)).

This needs only a run from `~`, or a `SKEL_HOME` inside a project, `/tmp` or
`$TMPDIR`. Under every profile the home also stays readable: `.env`,
`auth.json` and other sessions' histories. Only the ChatGPT and Claude routes
check that their own credential paths are unreadable
([skel/src/config.rs:789-831](../../skel/cli/src/config.rs#L789)).
Add the resolved `CODEX_HOME` as a read-only carve-out of any writable root,
or refuse to start when the policy can write it.
Since 27 December 2026 sandboxed commands cannot read these files either
([guide](README.md#run-the-host)).

### 2. Moving a file onto itself deletes it

`apply_hunks_to_files` ([apply-patch/src/lib.rs:583-640](../../codex-rs/apply-patch/src/lib.rs#L583))
writes the destination and then removes the source, without checking
whether they are the same file. `verify_apply_patch_args`
([invocation.rs:182](../../codex-rs/apply-patch/src/invocation.rs#L182))
accepts the patch, and Core's runtime calls the same code
([core/src/tools/runtimes/apply_patch.rs:198](../../codex-rs/core/src/tools/runtimes/apply_patch.rs#L198)).
With `a.txt` = `x\n`, the patch below prints `Success … M a.txt` and leaves no
`a.txt`:

```
*** Begin Patch
*** Update File: a.txt
*** Move to: a.txt
@@
-x
+y
*** End Patch
```

`Move to: ./a.txt` does the same. So does a case-only rename
(`Move to: A.txt`) on the default case-insensitive APFS volume, which makes
it macOS data loss for an ordinary rename. A destination that is a symlink
to the source loses the data and leaves the link dangling. A hard link
survives. Compare file identity or canonical paths before removing the
source.

### 3. The pre-flight check and the applied patch disagree

The duplicate-target guard in `verify_apply_patch_args`
([invocation.rs:180-226](../../codex-rs/apply-patch/src/invocation.rs#L180))
keys on each hunk's source path, compares spellings case-sensitively and
ignores move destinations. With `a.txt` = `b.txt` = `x\n`:

- `Update b.txt (-x +z)`, then `Update a.txt, Move to b.txt (-x +y)`. Verify
  passes and shows `b.txt` going from `x` to `z`. Applying leaves
  `b.txt` = `y\n` and deletes `a.txt`. The approval prompt shows one diff
  and the disk gets another.
- The same hunks in reverse order. Verify passes. Apply fails halfway with
  `a.txt` deleted and the original `b.txt` lost.
- `Delete File: a.txt` plus `Add File: A.txt` passes verify. On a
  case-insensitive volume both target one file.

### 4. The strict Responses check counts calls instead of tracking them

`OutputCheck::process` ([codex-api/src/sse/output_check.rs:67-74](../../codex-rs/codex-api/src/sse/output_check.rs#L67))
adds one per announced call and subtracts one per finished call. With
`added(a)`, `added(b)`, `done(a)`, `done(c)`, `completed`, the count reaches
zero and the response completes. Call `b` never finished, call `c` was
never announced, and `a` and `c` are released. A proxy that drops or repeats
events produces this shape. The journal rejects only duplicate IDs
([history/src/tool_journal.rs:71](../../codex-rs/history/src/tool_journal.rs#L71)).
The terminal `response.output` is never compared with the streamed items
either, so a completion that lists one call after two were streamed still
completes.

### 5. A second `response.created` resets the response ID

`response.created` overwrites `response_id` every time it arrives
([output_check.rs:63-66](../../codex-rs/codex-api/src/sse/output_check.rs#L63)).
With `created(r1)`, `done(a)`, `created(r2)`, `done(b)`, `completed(r2)`,
both calls are released as one group made from two generations. Retrying or
fallback proxies that restart upstream mid-stream would produce this.

### 6. Unknown call types are dropped while the other calls run

A `done` item of type `shell_call`, `computer_call`, `mcp_call` or
`apply_patch_call` decodes to `ResponseItem::Other`, so the strict check
raises no fault ([output_check.rs:90-96](../../codex-rs/codex-api/src/sse/output_check.rs#L90)).
The router returns `Ok(None)` for it, and `admit_group`
([core/src/session/turn.rs:3504-3511](../../codex-rs/core/src/session/turn.rs#L3504))
treats it as a non-call. The decoder produced `[Other, FunctionCall a]` and
completed, so `a` would run without its sibling. `local_shell_call` decodes
but is never dispatched either. Audit finding 2 fixed the undecodable case
but not this one. The step from the decoder to dispatch is inferred from
the code.

Smaller holes in the same check, each confirmed at the decoder:

- An item status other than `incomplete` or `in_progress`, such as `failed`,
  is accepted ([output_check.rs:75-80](../../codex-rs/codex-api/src/sse/output_check.rs#L75)).
- `response.completed` without a `response` object is skipped and reading
  continues ([sse/responses.rs:543](../../codex-rs/codex-api/src/sse/responses.rs#L543)),
  so later items and a second completion are accepted.
- `added` as `function_call` followed by `done` as `custom_tool_call`, with
  the same `call_id`, passes.

### 7. A `@@` header equal to the changed line edits a later duplicate

[file_update.rs:72-78](../../codex-rs/apply-patch/src/file_update.rs#L72)
sets `line_index = idx + 1` after the header matches, so the removed lines
can never match the header line itself. With two classes that both define
`foo`, the patch below renames **class B's** method and reports success:

```
@@ def foo():
-  def foo():
+  def bar():
```

Models often write this shape. Stacked anchors (`@@ class A:` then
`@@ def foo():`) would disambiguate, but the parser rejects the second one
([streaming_parser.rs:262](../../codex-rs/apply-patch/src/streaming_parser.rs#L262)).

### 8. A missing trailing blank context line is inserted

When the first search fails and the old lines end in an empty line,
`compute_replacements` ([file_update.rs:108-122](../../codex-rs/apply-patch/src/file_update.rs#L108))
retries without that line. The retry removes the empty line from the new
lines only when they also end in one, so the blank context line comes back
as an addition. The retry exists for the end of the file but is not limited
to it. Every case below reports success:

| File | Patch lines | Result |
| --- | --- | --- |
| `import os\nimport re\n` | ` import os`, ` `, `+import sys` | `import os\n\nimport sys\nimport re\n` |
| `a\nc\n` | `-a`, ` `, `+b` | `\nb\nc\n` |
| `x\ny\nz\n` | `-x`, `-`, `+X` | `X\ny\nz\n`, though the blank line to remove was absent |

Each should fail with “Failed to find expected lines”.

### 9. The resume fingerprint ignores some policy features

`route::identity` ([skel/src/route.rs:41-51](../../skel/cli/src/route.rs#L41))
hashes a fixed list of nine features. A probe toggled each feature that a
profile may enable and compared `policy_sha256`:

| Feature | Fingerprint changes |
| --- | --- |
| `skel_tools` (swaps `write_stdin` for `wait_command`, changes `read`) | **no** |
| `exec_permission_approvals` | **no** |
| `network_proxy` | **no** |
| `use_legacy_landlock` (Linux sandbox implementation) | **no** |
| `skel_prompt`, `respect_system_proxy` | no |
| `request_permissions_tool`, `shell_snapshot_v2` | yes |

The README says Skel “checks the saved route and tool policy before
replaying a thread.” A thread recorded with `skel_tools` off still resumes
with it on, so the model gets a different tool catalog next to a history of
`write_stdin` calls. The approval and sandbox features change enforcement
across a resume without notice. Hash every enabled feature. The probe only
covered `identity`. A cold resume with a toggled profile was not run.

### 10. More wrong-place edits in apply-patch

- **Blank-only hunk.** `-` (blank), `+x` on `a\nb\n` gives `x\na\nb\n`.
  The pattern becomes empty, and `seek_sequence` matches an empty pattern at
  the current index ([seek_sequence.rs:18](../../codex-rs/apply-patch/src/seek_sequence.rs#L18)).
- **Pure addition under a header.** `@@ def a():`, `+    # added` is appended
  at the end of the file, inside `b()`.
  [file_update.rs:86-89](../../codex-rs/apply-patch/src/file_update.rs#L86)
  ignores `line_index`. Existing tests pin end-of-file appends for a bare
  `@@` only.
- **First fuzzy match wins.** With `x = 1` at top level and `        x = 1`
  nested, `-    x = 1`, `+    x = 2` edits the top-level line and breaks its
  indentation ([seek_sequence.rs:55-66](../../codex-rs/apply-patch/src/seek_sequence.rs#L55)).
  Two fuzzy candidates should be an error.
- **A lone CR sets the line ending.** In `a\rb\nc\n`, a line added after `c`
  is written as `d\r` ([text_file.rs:46, 53](../../codex-rs/apply-patch/src/text_file.rs#L46)).
- **Doc mismatch.** The `seek_sequence` comment says an end-of-file search
  falls back to searching from `start`. The code never does. Failing is
  safer, so fix the comment and pin the behaviour.

### 11. Chat still depends on how HTTP splits the body

[Audit finding 5](code-audit.md#5-chat-command-execution-depends-on-how-http-splits-the-body)
is still open. `read_answer` checks only the rest of the current chunk after
`[DONE]` ([codex-api/src/sse/chat.rs:398-403](../../codex-rs/codex-api/src/sse/chat.rs#L398))
and charges the whole chunk to `MAX_STREAM` before finding the terminator
([chat.rs:391-393](../../codex-rs/codex-api/src/sse/chat.rs#L391)). The
probe fed a `stop` answer, `data: [DONE]` and a `: keepalive` comment as two
chunks, split at every byte. It failed with “data after [DONE]” at 108
split points and succeeded at one, the end of the `[DONE]` frame. A
tool-call answer followed by a stray `data:` event released its calls only
when the split fell exactly there. A valid body with CRLF, comments, `id:`,
`retry:`, `data:` without a space, split UTF-8 and escaped arguments gave
the same outcome at all 463 split points. Only the tail after `[DONE]`
depends on the split.

### 12. A `setsid` background process survives Skel's exit on macOS

With `--background session` and `workspace-write`, a command ran
`perl -MPOSIX -e 'exit if fork; POSIX::setsid(); …; sleep 40'` and
`(sleep 40 &)`. After Skel exited 0, the `sleep` was gone but the perl
process was alive in its own process group. The probe killed it afterwards.
Teardown works by process group, so a new session escapes it. The README
says exiting Skel stops background servers. On macOS the survivor keeps the
Seatbelt policy and can keep writing the workspace, or the home given
bug 1. Linux is expected to pass because the PID namespace dies with the
sandbox, but that was not run. An approved unsandboxed command probably
escapes on both systems.

### 13. The “full output” file is cut past the collection cap

`seq 1 300000` produced a marker naming “lines 1538-162254 of 164133” and
the saved “full output” file. That file held 1,048,606 bytes and 164,133
lines, with `... 940319 bytes omitted ...` in the middle.
`save_full_output_for_skel` ([core/src/tools/context.rs:682](../../codex-rs/core/src/tools/context.rs#L682))
saves the collected text without checking `raw_output.omitted_bytes`
([core/src/unified_exec/output.rs:71-87](../../codex-rs/core/src/unified_exec/output.rs#L71)).
The README says the output is saved whole, so the model is told it has
everything when it does not.

### 14. Output saved by a crashed run is never removed

A probe saved a cut `seq 1 5000`, then sent SIGKILL during `sleep 60`. The
file under `skel-output/<thread>/` survived. A fresh session in the same
home left it in place, because `SavedOutputGuard::new`
([skel/src/main.rs:289-318](../../skel/cli/src/main.rs#L289)) clears
only its own thread. Saved output can hold secrets, and the README says it
lasts only as long as the session.

### 15. Provider error text reaches the terminal unescaped

Approval prompts, warnings and final answers go through `printable`
([skel/src/terminal.rs:175](../../skel/cli/src/terminal.rs#L175)).
Errors do not. `EventMsg::Error` and `TurnComplete.error` become
`bail!("{}", message)` ([terminal.rs:479, 482](../../skel/cli/src/terminal.rs#L479)),
and `main` prints `skel: {err:#}` raw to stderr
([main.rs:144](../../skel/cli/src/main.rs#L144)). A hosted provider
or local server that puts escape sequences in an error message, such as an
OSC 52 clipboard write, reaches the user's terminal. This was confirmed by
reading the code only.

A scripted server later reproduced it on Linux and macOS, with an HTTP 400
body and with a `response.failed` event. `main` now passes the error through
`printable`. The `hostile-error` and `failed-prompt` cases of
[verify_skel.py](../../scripts/verify_skel.py) cover a batch run and the
prompt. Both fail without the fix.

## Ranked test ideas

Ordered by the chance of exposing a real bug, weighted by the promise at
stake. Kind: U = unit, I = integration. Status refers to the gap: confirmed
gaps have a probe showing that no test catches the behaviour.

| # | Target | Scenario and expected behaviour | Kind | Why it may catch a real bug | Status |
| --- | --- | --- | --- | --- | --- |
| 1 | `skel/src/config.rs:425` (`load`) | Home at `<cwd>/.skel`, cwd = `HOME`, home under `/tmp` and `$TMPDIR`, each with `workspace-write`. The resulting policy must not write `*.config.toml`, `.env`, `sessions/`, `tmp/arg0-*`, `shell_snapshots/` or `skel-output/`. Add a fixture case where a sandboxed command tries to append to the profile. | U + I | A sandboxed command can escalate the next run or hijack the patch helper | Confirmed (bug 1) |
| 2 | `sandboxing/src/linux.rs:173`, `arg0/src/lib.rs:428` | Linux CI: a sandboxed command replaces `$CODEX_HOME/tmp/arg0-linux/*/codex-linux-sandbox`. A second command must still be sandboxed (`printf x > ../outside` fails). | I | Would turn bug 1 into an in-session escape | Suspected |
| 3 | `apply-patch/src/lib.rs:583` | `Move to:` self, `./self`, a case-only rename on case-insensitive volumes, and a symlink to the source. The destination must hold the new content and nothing may be lost. | U + I | Silent data loss with a success message | Confirmed (bug 2) |
| 4 | `apply-patch/src/invocation.rs:180` | Property: whenever `verify_apply_patch_args` accepts a patch, the applied state equals the `new_content` it reported for every path. Seed it with move-onto-another-hunk in both orders and Delete + Add differing only in case. | U | Approval shows one diff, disk gets another | Confirmed (bug 3) |
| 5 | `codex-api/src/sse/output_check.rs:55` | Track open calls by `call_id`: `added(a,b) done(a,c)` must fault, and the terminal `response.output` must match the streamed calls. Add `bad-pairing` to the broken batches in `scripts/verify_agent_routes.py`. | U + I | Releases a group that is not what the model produced | Confirmed (bug 4) |
| 6 | `output_check.rs:63` | A second `response.created` with a new ID faults, and nothing is dispatched. | U | Splices two generations into one group | Confirmed (bug 5) |
| 7 | `output_check.rs:90`, `core/src/session/turn.rs:3504` | A group containing `shell_call`, `mcp_call`, `apply_patch_call` or `local_shell_call` next to a function call runs nothing. Test the decoder and `admit_group`. | U | Partial group execution, the class of audit finding 2 | Confirmed at the decoder |
| 8 | `apply-patch/src/file_update.rs:72` | `@@ def foo():` followed by `-  def foo():` edits the first `foo` or fails. Stacked `@@` anchors parse and narrow the scope. | U | Silent edit in the wrong place, in a common model shape | Confirmed (bug 7) |
| 9 | `file_update.rs:108`, `seek_sequence.rs:18` | The trailing-blank retry applies only when the match reaches end of file. A blank-only pattern never matches a non-blank line. The three cases in bug 8 and `-`, `+x` all fail cleanly. | U | Inserts or drops lines the model never asked for | Confirmed (bugs 8, 10) |
| 10 | `skel/src/route.rs:41` | Toggling each feature in `OPTIONAL` changes `policy_sha256`. Integration: a thread started with `skel_tools` off refuses to resume with it on. | U + I | Resume changes tools, approvals or sandboxing silently | Confirmed (bug 9, unit) |
| 11 | `codex-api/src/sse/chat.rs:374` (`read_answer`) | Feed one body at every split point and require one outcome. Tails after `[DONE]`: comment, data, whitespace, split CRLF. | U | Execution depends on TCP buffering | Confirmed (bug 11) |
| 12 | `apply-patch/src/seek_sequence.rs:55` | Two fuzzy candidates and no exact match return no match. An exact match after an earlier fuzzy one is still chosen. | U | Edits the wrong copy of similar code | Confirmed |
| 13 | `file_update.rs:86` | `@@ ctx` with only `+` lines inserts right after `ctx`. | U | Code lands in the wrong function | Confirmed |
| 14 | `apply-patch/tests/fixtures/015_*`, `tests/suite/tool.rs:378` | A patch whose second hunk fails leaves no change. Today fixture 015 asserts partial application. | I | Half-applied patches break “fails cleanly” | Confirmed (non-atomic today) |
| 15 | `core/tests/suite/unified_exec.rs` | A `setsid` double-fork from a command is gone after thread shutdown. Expected to fail on macOS until fixed. | I | Sandboxed process keeps writing after exit | Confirmed (bug 12) |
| 16 | `core/src/tools/context.rs:682` | `CapturedStream` with `omitted_bytes > 0`: no “full output” claim, or no saved file. Add a >1 MiB case to `scripts/verify_skel_saved_output.py`. | U + I | Model trusts a file that is missing most of the output | Confirmed (bug 13) |
| 17 | `output_check.rs:75, 83`, `sse/responses.rs:543` | Allow only `completed` or an absent item status. `response.completed` without `response` faults. A type change on one `call_id` faults. | U | Releases items the provider marked unusable | Confirmed |
| 18 | `history/src/tool_journal.rs:88, 213` | Audit finding 6: change only a result inside a checkpoint and resume must refuse. Normalise legitimate truncation. | U | A checkpoint can rewrite what a tool returned | Confirmed open by reading |
| 19 | `core/src/context_manager/normalize.rs:63`, `tool_journal.rs:282` | A Chat server reuses `call_0` every step and step 2 is interrupted before its result. Resume must refuse, not pair it with step 1's output. | I | History-wide pairing could mask a missing result | Suspected |
| 20 | `core/src/client/chat.rs:160` | Arguments with duplicate keys (`{"cmd":"rm x","cmd":"ls"}`). Refuse the group, or show the same value in validation, approval, journal and execution. | U | Approval text and executed command could differ | Suspected |
| 21 | `skel/src/main.rs:279` | Plant `skel-output/<other-thread>/x.txt`. Startup removes stale folders of threads that are not live, using the no-follow removal. | U | Secrets outlive their session | Confirmed (bug 14) |
| 22 | `skel/src/terminal.rs:437`, `skel/src/main.rs:143` | An `Error` event containing ESC, OSC 52 and bidi characters prints escaped on stderr. | U | Terminal injection from a provider | Fixed and tested (bug 15) |
| 23 | `codex-api/src/endpoint/responses_websocket.rs:1111-1212` | Run the strict frame sequences above through the WebSocket processor. | U | Same check, different framing, and no fixture reaches it | Suspected |
| 24 | `skel/src/config.rs:158` (`isolate_home`) | Stock Codex at a custom `CODEX_HOME` and `SKEL_HOME` set inside it must be refused. Only `~/.codex` is checked today. | U | Skel writes into a stock home it does not recognise | Suspected |
| 25 | `apply-patch/src/text_file.rs:46` | A lone CR in an LF file, CRLF on the first line only, and a CRLF file without a final newline. A BOM file is matched ignoring the BOM and keeps it on write. | I | Mixed endings corrupt files on either system | Fixed (lone CR on 20 December, BOM on 27 December) |
| 26 | `core/src/client/response_delivery.rs` (`Held`), `client.rs:3253` | An answer of more than 65,535 deltas in complete-response mode. It must fail once and not be retried as the same request. | U | Costly retry loop on long answers | Fixed and tested: it failed and was sent five times. Deltas are now joined, so it passes. A response over the byte bound fails once (`core/src/client/response_delivery_tests.rs`) |
| 27 | `skel/src/read.rs:258`, `exec-server/src/sandboxed_file_system.rs:515` | `read` reports a sandbox denial differently from a directory, FIFO or device. All four share one sentence, which names both causes. | U | The model cannot tell a policy refusal from a wrong path | Confirmed |
| 28 | `protocol/src/permissions.rs:2804` | `git init && printf … > .git/hooks/pre-commit` in one command, and writes to `vendor/x/.git/hooks/`. Only a top-level `.git` that already exists is protected. | I | Hooks can later run outside the sandbox | Suspected |
| 29 | `scripts/verify_skel.py` (`OUTSIDE`) | Symlinked file and directory pointing outside the workspace, for `exec_command` and `apply_patch`, and `apply_patch` adding `.git/hooks/pre-commit`. Assert the denial is reported as a sandbox refusal. | I | Regression only. All are blocked on macOS today | Confirmed blocked |
| 30 | Linux deny-read globs | Create `x.env` after the command starts, then read it. Linux expands globs when the command starts. | I | Deny-read bypass on Linux only | Suspected |
| 31 | `apply-patch/src/invocation.rs:378` | Pin heredoc parsing: unquoted `<<EOF` keeps `$HOME` literal, `<<-'EOF'` with tabs fails, and a CRLF script is accepted where bash would not end the heredoc. | U | The applied patch differs from what the shell would run | Confirmed behaviours |
| 32 | `codex-api/src/sse/mod.rs` (`Wait`) | Keepalive comments 600 ms apart with a 1 s idle limit. This timed out on both wires. | U | Hosted proxies that send keepalives fail | Fixed and tested: any bytes count, and comments alone end after six limits (`sse/chat_tests.rs`, `sse/responses_idle_tests.rs`) |
| 33 | `apply-patch/src/streaming_parser.rs` | Property test: the streaming and one-shot parsers agree at every split point. | U | Guards a path that works today | Confirmed OK |

## Known audit findings

- **Finding 5** was open at research time; now fixed (see bug 11).
- **Finding 6** is still open. `ToolJournalEntry`
  ([history/src/tool_journal.rs:15-25](../../codex-rs/history/src/tool_journal.rs#L15))
  carries no result digest. `into_outcome` checks only the call ID, and the
  checkpoint step hash covers intents alone. See test idea 18.
- **Finding 10** was fixed on 27 December. Sign-out says when it had no
  refresh token to revoke.

## Fail-closed compatibility rejections

These Chat inputs end in `ResponseIncomplete`. They are availability
problems, not safety bugs, and are worth pinning so a relaxed parser stays
deliberate:

- a leading UTF-8 BOM
- a tool name split across deltas
- `arguments: ""` for a tool with no arguments
- a lone surrogate escape

Since 27 December 2026 the decoder accepts four more that stood here: Azure's
first chunk with `choices: []`, unknown delta fields such as `annotations`, an
empty `data:` event and usage on a chunk with a choice.

Responses has no per-event or per-stream byte limit in the `eventsource`
path, unlike Chat's 1 MiB and 64 MiB limits.

## Checked and fine

These looked risky but held up, so they need a regression test at most.

- Every redirect hop is checked against the pinned endpoint, and a private
  body is never re-sent through a redirect
  ([http-client/src/route_aware_client_pool/execution.rs:96](../../codex-rs/http-client/src/route_aware_client_pool/execution.rs#L96)).
  `scripts/verify_skel_chat.py` has a `redirect` case.
- Hosted URL validation rejects userinfo, fragments, queries, trailing-dot
  hosts, IP literals, case changes and percent-encoded `..`, because the
  parsed URL must equal the configured string.
- A torn rollout line is trimmed before a retry
  ([rollout/src/recorder.rs:2116](../../codex-rs/rollout/src/recorder.rs#L2116)).
  A complete intent that only lacks its newline is kept, which makes resume
  refuse. That is the conservative direction.
- The fingerprint stays stable across processes even though each run gets a
  new arg0 helper directory ([route.rs:94](../../skel/cli/src/route.rs#L94)).
  Every cold-resume fixture exercises this.
- `TCIFLUSH` is 0 on Linux and 1 on macOS, matching each platform's header.
- `read` does not hang on a FIFO, `/dev/zero` or a directory, thanks to
  `O_NONBLOCK` and a regular-file check
  ([utils/path-utils/src/regular_file.rs:18-90](../../codex-rs/utils/path-utils/src/regular_file.rs#L18)).
- Saved-output hardening (`O_NOFOLLOW`, `mkdirat`, `openat`, mode checks)
  behaves the same on both systems, and the existing tests cover symlinked
  and over-permissive directories.
- On macOS, Seatbelt refused hard-linking or reading a deny-read file
  through a symlink.

## Method and limits

Three subagents covered apply-patch, sandbox and saved output, and the
stream decoders. This session checked the skel crate, routing, home
isolation and resume. Bugs 2, 3, 7 and 8 were re-run here, and bugs 4, 5,
11 and 13 were checked against the code. Unit probes used
`cargo test --locked --offline` with Rust 1.100.1. The end-to-end probes for
bugs 1 and 12–14 used the existing debug binary from 19 December against
the local DeepSeek TLS fixture, with a temporary `HOME`. Nothing ran on
Linux, so the Linux notes in bugs 1 and 12 and ideas 2 and 30 are
inferred from the code. Probe sources are kept outside the repository in
the session scratch directory. They are not needed to act on this list.
