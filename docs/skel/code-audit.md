# Skel code audit

15 December 2026 · Linux x86-64 · Source baseline `4e3ce68b6c`

> **Findings 1–4, 7–9 and 11 were fixed on 16 December 2026.** Skel now
> [rejects unfinished, inconsistent or unreadable Responses output](routes.md#check-a-response-before-acting-on-it),
> checks every call in a group before starting one and keeps text in order
> around calls. It reports empty answers and denials, and validates its home
> before creating it. Qualification compares file types and executable bits.
> The text and [results](code-audit-results.txt) below describe the original
> baseline. Finding 5 was [fixed](test-gap-research.md#fixes) on 20 December, finding 10 on
> 27 December and [finding 6](#6-a-checkpoint-can-disagree-with-the-original-tool-result) on
> 28 December.

**Pause unattended writes on device Responses and Chat until findings 1–3 are fixed.** A persistent
Responses session executed a command after the provider explicitly reported
an interrupted generation. A persistent Chat session executed the first
command in a batch whose second call failed argument parsing. Both left a file
behind and returned success after the fixture answered `OK`. These are
host decisions about when work may start. The sandbox allowed the test write
inside the disposable checkout.

I reproduced **three high, six medium and two low severity findings**.
High means a command can start on incomplete or invalid input, or incomplete
output can replace durable history. Medium covers incorrect replay, inconsistent
dispatch, misleading batch outcomes and gaps in verification. Low covers
local setup or status defects. Severity reflects impact. Live incident rates are unknown.

| Priority | Affected code | Fix first |
| --- | --- | --- |
| High · 1–2 | Responses decoding, tool dispatch and local compaction | Preserve the actual terminal state. Reject damaged output before releasing any calls or installing a summary. |
| High · 3 | Chat and Responses tool dispatch | Parse every call against the current tool catalog and handler constraints before starting the first one. |
| Medium · 4–6 | History, Chat streaming and restart | Preserve item order, define the end of a Chat stream consistently and compare retained results with the journal. |
| Medium · 7–9 | CLI and qualification scripts | Distinguish empty answers and refusals in JSONL. Verify file identity as well as contents. |
| Low · 10–11 | Sign-out and startup | Report uncertain revocation and validate the home path before creating it. |

The [probe](code-audit-repro.py) and [observed results](code-audit-results.txt)
cover 37 fresh sessions, four cold resumes and separate offline checks.
The existing threshold recovery test passed on **all five simulated routes**.
The probe produced identical output on two runs. This audit excludes the
product and roadmap issues covered by the earlier design critique.

## High severity

### 1. Responses can commit an interrupted generation

In `interrupted`, the fixture emitted a function call and then
`response.incomplete` with reason `interrupted`. Skel ran the command, sent its
result upstream and exited 0. Changing only the reason to `max_output_tokens`
stopped the turn before execution. Three more variants ran the command
independently of one another.

- The function call itself had `status = incomplete`.
- The terminal event was named `response.completed` but carried
  `response.status = incomplete`.
- The response ID changed between creation and completion.

The same issue affects compaction. At the compaction threshold, a tool-free summary
ending with the interrupted event became the next request's summary and
survived cold resume. A message explicitly marked incomplete was also
accepted as a summary. No manual rollout edits were involved in these cases.

The [inherited Responses decoder](../../codex-rs/codex-api/src/sse/responses.rs#L488)
converts that interruption reason to `Completed` with `end_turn = false`.
The [completion structure](../../codex-rs/codex-api/src/sse/responses.rs#L111)
omits status. [Core](../../codex-rs/core/src/session/turn.rs#L4158)
records completion, [requests another step](../../codex-rs/core/src/session/turn.rs#L4262)
and [releases deferred calls](../../codex-rs/core/src/session/turn.rs#L4426).
The [summary consumer](../../codex-rs/core/src/compact.rs#L1320) ignores the
terminal distinction and [checks role and text](../../codex-rs/core/src/compact.rs#L1254).

Carry interruption separately from a legitimate request to
continue. On Skel routes, require a consistent completed response and
finished items before committing anything. Compare IDs when supplied, allow
omitted optional fields on compatible servers, and preserve usage accounting.
For each variant assert zero new tool intents, zero effects and no checkpoint.
After a failed summary, cold resume must retain the last complete history.
Keep a positive test for normal multi-step continuation.

### 2. Responses silently drops a broken item and executes the rest

The fixture sent a valid marker command followed by a second call with a
missing `call_id`. Skel executed the command, sent just its result and
completed successfully. A null tool name and a malformed JSON event produced
the same outcome. A duplicate ID or malformed argument string
inside a decodable call stopped the group before any write.

The [SSE reader](../../codex-rs/codex-api/src/sse/responses.rs#L670) skips
unparseable events. The [item decoder](../../codex-rs/codex-api/src/sse/responses.rs#L423)
logs a failed conversion and returns no item. By the time the
[journal determines the group size](../../codex-rs/history/src/tool_journal.rs#L55),
the missing call has disappeared. A perfectly consistent journal can describe
only part of the provider's answer.

Mark a Skel response invalid on malformed event data or a
known output event with an undecodable item. Keep explicit handling for
permitted metadata events. Extend [broken batch tests](../../scripts/verify_agent_routes.py#L430)
with `bad-frame`, `bad-item` and `missing-id` at the beginning and end of a
group. Require a typed error and no dispatch. A clean retry after a
disconnection must still discard all work from the abandoned attempt.

### 3. Batch validation stops short of parsing the actual tools

The [Chat contract](routes.md#chat-completions) promises rejection of a whole invalid
batch. Each test sent a command to create `audit-marker`, followed by the
call shown. The fixture returned `OK` if Skel requested another step.

| Second call | Chat | Responses |
| --- | --- | --- |
| `read` with `offset = -1` | Wrote file, exit 0 | Wrote file, exit 0 |
| `read` with `limit = 0` | Wrote file, exit 0 | Wrote file, exit 0 |
| `read` with a null path | No file, exit 1 | Wrote file, exit 0 |
| Unknown tool | No file, exit 1 | Wrote file, exit 0 |

[Chat schema validation](../../codex-rs/core/src/client/chat.rs#L64)
accepts signed integers. [Batch conversion](../../codex-rs/core/src/client/chat.rs#L144)
does extra parsing for patches. [Responses routing](../../codex-rs/core/src/tools/router.rs#L266)
can construct a call for an unknown name. The [journal](../../codex-rs/history/src/tool_journal.rs#L102)
checks an argument object and hashes it. Only during
[sequential execution](../../codex-rs/core/src/session/turn.rs#L3426) does
[`read`](../../codex-rs/skel/src/read.rs#L105) enforce unsigned offsets,
nonblank paths and the 1–200 limit. The earlier command has already finished.

Give each direct handler a side-effect-free parse step
shared with execution. Resolve the whole group against the advertised tools,
parse it, then journal and run the prepared calls. Add the four cases above
to both wires. Keep file existence, permissions and command outcomes as
execution-time results. This change requires no rollback of legitimate work
when a later test fails.

## Medium severity

### 4. Persistent Responses history reorders messages around tools

The fixture returned `call A → assistant text → call B`. Both the next request
and a fresh process showed `assistant text → call A → call B → result A → result B`.
The calls themselves stayed in order. Moving the explanation changes which
action it appears to describe.

[Tool handling](../../codex-rs/core/src/stream_events_utils.rs#L407) defers
calls while [other items](../../codex-rs/core/src/stream_events_utils.rs#L455)
enter history immediately. [Group persistence](../../codex-rs/core/src/session/turn.rs#L3409)
then appends all the calls together.

Keep an ordered list of all items from the completed step,
attach journal entries at the call positions, and flush the ordered items
before dispatch. Test text before, between and after calls. Assert item order
and IDs on the wire and after restart, plus the existing per-result sync rule.

### 5. Chat command execution depends on how HTTP splits the body

Two replies had identical bytes and Content-Length, ending in `[DONE]`
and a trailing SSE comment. Sending both in one write produced exit 1 and
no marker. Flushing at `[DONE]` and delaying the comment by 150 ms produced
exit 0 and a marker. Transport buffering can change the outcome.

[`read_answer`](../../codex-rs/codex-api/src/sse/chat.rs#L343) inspects
only the remainder of the current byte buffer after `[DONE]`, then returns.
It also charges the entire buffer to the size limit before locating the terminator.

Treat the complete `[DONE]` frame as the end of the answer
and count bytes through that frame. If strict rejection of trailing data is
required, consume the entire bounded body before deciding. Feed the same bytes
to a deterministic Rust stream at every split point and require identical
results. Include comments, extra data and a split CRLF. The HTTP probe
illustrates the effect, while a byte-stream test can enforce it reliably.

### 6. A checkpoint can disagree with the original tool result

In `drift`, a real read returned `RESULT_ORIGINAL`. After normal compaction
I changed only the copy of the result in the checkpoint to
`RESULT_DIFFERENT`, leaving the original result, call, arguments and journal
metadata intact. Chat and Responses both resumed with exit 0 and sent the
changed value to the model. This is a deliberately induced consistency fault.
I saw no spontaneous disk corruption.

The [restart scan](../../codex-rs/thread-store/src/local/live_writer.rs#L408)
has both records. [Pairing](../../codex-rs/history/src/tool_journal.rs#L83)
checks the result's call ID. The [step hash](../../codex-rs/history/src/tool_journal.rs#L214)
covers the intents alone. The [existing damage test](../../scripts/verify_skel_recovery.py#L717)
changes arguments and metadata but leaves result content alone.

During the existing scan compare a digest of the ordered
result variants, IDs and model-visible payloads as well as intents. Normalize
legitimate truncation using the recorded history budget. Test changed text,
wrong result type and a valid truncated result. This compares two copies in
one file and provides no authenticity guarantee if both change together.

**Fixed on 28 December 2026**, but not by comparing with the original: a view may now mask or cut
results on purpose. Skel stores a digest of each journaled result as it installs the view, and
refuses to resume if the stored result no longer matches. Views stored by earlier versions have no
digest and resume as before. Changes to a summary, a message or an original record are not detected.

### 7. An empty Responses answer reports success

With the prompt `Return OK.`, a creation event followed directly by
completion yielded `turn.completed`, exit 0 and no `message` event. A
whitespace-only answer behaved the same way. Chat rejected both. An
incomplete Responses message containing `PART` was displayed as the final answer.

[Terminal completion](../../codex-rs/skel/src/terminal.rs#L480) treats
`last_agent_message` as optional and emits success regardless.
[Chat](../../codex-rs/codex-api/src/sse/chat.rs#L227) already checks for
nonblank content on a normal stop.

For a final text turn with no further work, require a
completed nonblank answer or report a distinct empty outcome. Keep valid
tool-only intermediate steps. Assert the actual JSONL message and exit status.

### 8. A follow-up error obscures an approval denial

Both wires denied an unattended patch and preserved `counter.py`. With a
normal follow-up, Skel returned `turn.denied` and exit 3. Disconnecting that
follow-up produced `turn.failed` and exit 1. The denial remained visible on
stderr. A caller looking at the final record could retry a request the
operator had already declined.

[The terminal](../../codex-rs/skel/src/terminal.rs#L413) remembers denial
in a local flag, then [returns on error](../../codex-rs/skel/src/terminal.rs#L468)
before consulting it.

Emit a structured denial when it occurs and preserve it in
the terminal record alongside any later error. Document exit precedence and
cover disconnect, cancellation and normal completion after denial. No
approval was granted in either observed case.

### 9. Repair qualification overlooks file type and executable mode

I changed the fixture's unrelated `notes.txt` to executable. In a separate
check I replaced it with a symlink to a file containing identical bytes.
The [shared verifier](../../scripts/verify_skel.py#L101) accepted both.
It follows links through `is_file()` and `read_bytes()`. The same comparison
is used in [device qualification](../../scripts/qualify_skel_device.py#L201)
and [subscription tests](../../scripts/verify_skel_chatgpt.py#L323).

Use `lstat` to record entry type and executable bits.
Compare regular-file bytes and literal link targets separately. Reject both
fixture mutations before running the independent test. These were controlled
changes to exercise the verifier, with no evidence a live model made them.

## Low severity

### 10. Sign-out can silently skip remote revocation

[Login accepts a grant without a refresh token](../../codex-rs/skel/src/chatgpt/oauth.rs#L224).
With that synthetic grant, [logout](../../codex-rs/skel/src/chatgpt.rs#L397)
took the `(None, _) => true` branch, erased local credentials and printed
only local success. The next offline status marked the signed-out label
with `*` before asking for sign-in. The [documented guidance](chatgpt.md#check-a-chatgpt-subscription)
tells users to disconnect in Settings when revocation is unconfirmed.

Distinguish revoked, unconfirmed and unavailable. Show
the Settings guidance when no revocation could be attempted. Keep saved
registration labels and indicate which have a usable grant. No live account
or remote token state was tested.

### 11. An invalid home leaves directories inside the stock home

With an empty temporary HOME and `SKEL_HOME=$HOME/.codex/child`, even
`skel --help` returned 1 and left both directories behind.
[`isolate_home`](../../codex-rs/skel/src/config.rs#L165) creates the target
before checking its canonical location. No existing file was overwritten.

Resolve the nearest existing ancestor, validate the intended
location before creation and recheck the resulting canonical path. Assert that
rejected direct and symlinked destinations leave the original tree unchanged.

## Reproduction and limits

From the repository root, use Python 3.11 or newer, Git, the existing Skel
binary and permission to open a loopback socket.

```sh
python3 -B docs/skel/code-audit-repro.py codex-rs/target/debug/skel
python3 -B scripts/verify_skel_recovery.py --binary codex-rs/target/debug/skel --case threshold
```

The first command prints observations. Its exit status alone does not judge
the findings. Compare the marker, request count, terminal event and replayed
values with the [captured run](code-audit-results.txt). The second command
runs the repository's own assertions. Both use disposable homes and synthetic
providers. The marker command writes a single file inside the fixture.
On 27 December 2026 the script lost an argument that `exec_command` no longer
takes, so its two valid cases write the marker again on current builds.
All deliberate checkpoint edits affect only disposable rollouts.

I reviewed the Skel changes relative to `e783d554bf` and followed their
dependencies through the shared Codex decoder, tool router, compactor and
store. The audited branch includes a Linux helper change absent from main at
`1d19a36f5a`. The working tree and debug binary changed during review. The
consolidated run used the same binary checksum before and after the probes,
recorded on line one of the results. I did not establish a reproducible build
from the baseline commit. The new wire cases exercised persistent device
routes. The five-route control used loopback simulations, including hosted
routes. No live inference, real accounts, Claude subprocess, cross-platform
builds, full Rust suite or independent sandbox enforcement review were
included in this timed audit.
