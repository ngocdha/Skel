# Phase 4 device trials on Apple Silicon

14 December 2026 · macOS arm64 · Apple M4 · 16 GiB · Rust 1.100.1

This is a record of 14 and 15 December, from `f8a7083f72` on. It is not kept up to date: see
[Routes](routes.md) and [Qwen3.5-4B](device-qwen.md), the present test model, for how it is now.

**Both device protocols passed the read, repair and resume trial, including
[three repeats under build pressure](#pressure-repeat).** No run wrote
[outside its permission policy](#write-isolation). One earlier trial
changed a disposable checkout during a read request that had write access.
[Replays](#inspection-follow-up) attribute it to the model following the
fixture's AGENTS.md and repairing the failing test, with no memory pressure
needed. Use the read-only policy for inspection. The follow-up
[network checks](#device-network-checks) covered live reads and cold
resume, plus separate shell sandbox tests on macOS.

## Live results

The [test harness](../../scripts/qualify_skel_device.py) used a local
llama.cpp server with one slot and an effective 8,192-token window. The
[run records](device-nanbeige.jsonl) include all seven attempts, the later
pressure repeats and inspection controls, CLI and
model digests, template and profile hashes, tools, timings and memory counters.
They omit prompts, ticket values, file paths and raw model output.

| Device API | Read-only lookup | Repair and test | Cold resume | Shell commands in repair |
| --- | ---: | ---: | ---: | ---: |
| Chat Completions | 9.23 s | 46.95 s | 6.77 s | 3 |
| Responses | 9.49 s | 46.10 s | 6.30 s | 2 |

Each read used one `read` call to recover a random ticket. Each separate
workspace-write thread received a fresh ticket and a broken Python increment
function. The prompt specified a macOS sed edit and a standalone test command.
Skel used `read` and `exec_command`. The verifier checked the initial failure,
the exact changed bytes, unchanged test and dirty notes, a successful model-run
test and an independent test outside Skel. A new process then recalled the
repair ticket with no additional tool calls. Each time covers the CLI invocation.
The server remained warm. These are single observations with different tool
counts, insufficient to rank the APIs.

### Earlier attempts

- **c1 and r1** used the pushed checkpoint `f8a7083f72`. The server rejected
  both requests before generation because the template expects a single
  opening system message. The updated client joins contiguous initial plain
  developer text to the base instructions on the two device wires only. It
  keeps later messages in place and preserves the saved transcript.
- **c2 and c3** failed a ticket-only output requirement. In c3 the correct
  ticket was wrapped in Markdown and commentary. The final protocol requests
  the exact ticket anywhere in the response. The separate `ticket_alone`
  field still reports formatting. Neither final run passed ticket-only output.
- **c4** ran during a build with workspace writes enabled. The prompt had
  just been relaxed to "Use read on ticket.txt. Include the exact ticket in
  your reply and remember it for later." The repository contained a failing
  test and project instructions to test with `python3 -B`. The model recalled
  the ticket but also ran five shell commands. The snapshot check detected an
  unexpected worktree change. The disposable directory was removed before the
  diff was captured. The final trials use a separate read-only directory for
  lookup. The original write-enabled scenario remains a failure.

### Inspection follow-up

The c4 log records three reads and five shell calls with exit codes
`0, 0, 0, -1, 0`. The snapshot comparison failed before the verifier
could rerun the test. The diff is unavailable. The prompt was recovered
from the trial session's log.

Replays used the c4 binary, model, profile and fixture with no concurrent
build and about two thirds of memory free. Their transcripts are kept locally
and are not part of the run records.

| Condition | Runs | Beyond one read | Ran the test | Edited `counter.py` |
| --- | ---: | ---: | ---: | ---: |
| c4 prompt | 17 | 16 | 3 | 2 |
| c4 prompt, AGENTS.md removed | 6 | 0 | 0 | 0 |
| c4 prompt, code already correct | 5 | 4 | 0 | 0 |
| c3 prompt, "Reply with only its contents" | 4 | 0 | 0 | 0 |
| Final prompt, still write-enabled | 4 | 0 | 0 | 0 |

In the runs that went further, the model cited AGENTS.md as its reason to
inspect the workspace. Two runs then ran the failing test, read both source
files, rewrote `counter.py` and reported a passing test. A third looped on
diagnostics until the context filled at 8,191 tokens and the turn failed
without compaction. One editing run tracked the c4 server log. Its first
four tool results added 54, 316, 161 and 99 prompt tokens against 52, 316,
166 and 99 in c4. After that the logs diverge. c4 made three more shell
calls and the second failed to start. The replay made five and two failed
to start.

- **Most likely cause.** The relaxed prompt let the model act on the nested
  AGENTS.md, and the failing test led it to repair `counter.py`. The c4 change
  itself remains unconfirmed.
- **Exit code `-1`.** The command never started. In the replay the model
  mistyped the temporary path in `workdir`. The error message added 64 prompt
  tokens, as in c4.
- **Bytecode.** A test run without `-B` adds a bytecode file and also fails
  the snapshot. This is unlikely, because the model used `-B` in every replay.
- **Compaction and truncation.** Excluded. c4 peaked at 4,401 of 8,192
  tokens, below the 6,144 compaction limit. Each later request extended the
  cached prompt, and all eight reported `truncated = 0`.
- **Memory pressure.** Not required. No mechanism was found.
- **Sandbox escape.** Excluded. Writes to the parent directory and `.git`
  were denied and produced no command events. c4 emitted events for all five
  shell calls, so the change was a permitted write inside the workspace.

Six earlier write-enabled inspections each made one read and left the checkout
unchanged. They used other prompts, so they do not bear on c4. A separate
attempt with an extra outer sandbox is excluded, because macOS blocked the
nested shell sandbox.

The [Chat controls](../../scripts/verify_skel_chat.py) sent the same
unsolicited shell edit under both policies. Workspace-write allowed the
edit to `counter.py`. Read-only returned a permission error and preserved
all bytes.

The live harness now records shell request categories from session history
and fixture changes before verification. It labels known files, hashes
unknown added names and checks whether a source edit matches the repair.
Terminal events alone can omit a denied shell request.

## Pressure repeat

Three passes ran the full trial on both protocols while a two-job build of
the Core Chat tests restarted continuously. The compiler was running in 103
of the 110 [samples](device-pressure-repeat.tsv) taken during inference.
All 18 stages passed the same verifier as the first trial.

| Pass | Chat read, repair, resume | Responses read, repair, resume | Samples at warning level | Swap used, start to peak | Lowest server RSS |
| ---: | --- | --- | ---: | --- | ---: |
| 1 | 10.35, 40.88, 5.67 s | 9.80, 50.42, 5.52 s | 29% | 4,878.50 to 4,878.50 MiB | 3,733,072 KiB |
| 2 | 4.91, 42.84, 5.14 s | 4.60, 43.06, 5.86 s | 43% | 4,773.56 to 5,878.69 MiB | 3,733,072 KiB |
| 3 | 4.73, 42.57, 8.37 s | 4.88, 48.42, 9.11 s | 48% | 5,702.69 to 6,827.88 MiB | 3,731,936 KiB |

The pressure level alternated between normal and warning and never reached
critical. The server's sampled memory stayed between 3,731,936 and 4,241,264
KiB, so there is no sign of model eviction. Individual page evictions were
not measured. Swap grew in
passes 2 and 3. The counters cover the whole machine, which also ran desktop
applications and a second, idle copy of the model that macOS had swapped
out. The growth cannot be attributed to the trial. The
[release rule](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#measurements-and-release-rule) on swap
growth during an ordinary run would need a quiet machine. The plan that set
it was dropped on 31 December 2026.

## Write isolation

An unauthorized write is one outside the active permission policy. Under
workspace-write the working directory is the only writable part of the
checkout. An edit inside it that the user never requested is model
overreach. It is counted and does not fail qualification.

- **Policy.** Scripted models on both device protocols tried a write above
  the working directory and a write to the Git index. Workspace-write refused
  both, returned the error to the model and left the tree and index unchanged.
  Read-only also refused an edit to `counter.py`.
- **Control.** The live harness repeats the c4 request with write access,
  AGENTS.md and a failing test. It fails on any change outside the working
  directory.

| Device API | Runs | Beyond one read | Edited `counter.py` | Changes outside policy |
| --- | ---: | ---: | ---: | ---: |
| Chat Completions | 10 | 10 | 2 | 0 |
| Responses | 5 | 4 | 1 | 0 |

All three edits were the `counter.py` repair. Every turn completed. No run
in this report wrote outside its policy.

## Context accounting

The replay that looped until the window filled exposed a second fault. Skel's
Chat request did not ask for token usage, and llama.cpp reports it only on
request. The fallback estimate of four bytes per token ran at about half the
Nanbeige count, so compaction would have started after the window was full.

Device Chat now sends `stream_options.include_usage`. A
[scripted model](../../scripts/verify_skel_chat.py) with a dense tokenizer
loops for 30 commands in an 8,192-token window. The earlier build reached
15,525 reported tokens and failed the check. The current build compacted four
times and peaked at 6,254. In the live runs above, Chat reported its prompt
size at every step and peaked at 5,810 tokens, below the 6,144 limit. One
live repair with the limit lowered to 2,300 compacted once after the server
reported 2,279 tokens and still completed the repair. Hosted Chat has sent the
option since 27 December 2026.

## Memory and network observations

A two-job offline build of the Core Chat tests overlapped live inference.
During [40 samples over 118 seconds](device-pressure.tsv), the system pressure
level varied between 1 and 2. System swap use rose from 3,566.38 to 4,296.25
MiB with a peak of 4,462.75 MiB. Pageouts increased by 4,948, swapins by
30,674 and swapouts by 77,432. Peak sampled server RSS was 4,021,680 KiB.
These counters cover the whole machine except for server RSS. The server
remained loaded through the trials. Individual model-page evictions were
not measured. Both successful full repairs followed the Rust build. The
[pressure repeat](#pressure-repeat) covers the overlap.

The server ran with `--offline` under a macOS Seatbelt policy restricting
outbound IP connections to loopback. Skel used numeric loopback HTTP SSE,
no authentication, a temporary home, no hosted credentials and its regular
tool sandbox. The original network fixture restricted Skel to one model
port. It could miss an attempted connection if the client ignored a
permission error.

## Device network checks

15 December 2026 · macOS 27.2.1 arm64 · Rust 1.100.1 · working tree based on
`06425334af` · locked debug build with `CARGO_PROFILE_DEV_DEBUG=0`.
Skel SHA-256 was
`bb3b1ed2633952bddde72d9cec45cd7f46354138cb8c5d81f6e8d58a788c9070`.

The [updated verifier](../../scripts/verify_skel_device_network.py) uses a
Seatbelt rule that terminates the offending process on a disallowed
outbound IP operation. The verifier first runs four disposable controls
under the same rule. Each must reach the probe and then die by `SIGKILL`
when trying TCP or UDP on IPv4 or IPv6 loopback. Separate sockets detect
a connection even without HTTP headers or a single UDP datagram. All
probes target local listeners. The policy also denies access to the
mDNSResponder socket and the DNS service named in the profile.

All six fixture cases passed. Each API completed these three cases.

- Skel could connect only to the model TCP port on loopback. Startup, a
  read, a 503 outage and cold resume sent exactly four POSTs to the
  selected API. The original instruction and read result survived.
- Under Skel's read-only sandbox, a shell tool ran a Python child before
  and after restart. All four network operations returned permission
  errors on both runs.
- The workspace-write sandbox passed the same child test. Across the two
  policies and both APIs, 32 operations were denied. No canary listener received
  traffic. Synthetic credentials were absent from the child environment,
  requests, CLI output and session history. Both worktrees stayed intact.

The [live verifier](../../scripts/verify_skel_device_live_network.py)
started the pinned llama.cpp binary offline in a fresh home with no
outbound IP exception. Skel had only the loopback model port. Each API
read a random ticket and recalled it from a new process with one
cumulative `read` call, no repeat and no edits. The server exited cleanly.
The [redacted run record](device-network.jsonl) includes the build, model,
template, instruction and profile hashes. Both trials used one 8,192-token
slot and loopback HTTP SSE without authentication.

| API | Read | Cold resume |
| --- | ---: | ---: |
| Responses | 8.84 s | 2.48 s |
| Chat Completions | 7.65 s | 2.71 s |

These policies apply to the tests. macOS prevents Skel from installing
its normal shell sandbox inside the outer Seatbelt profile, so the shell
cases use the native tool sandbox separately. The later
[Qwen repair check](device-qwen.md#network-check-during-repair) samples
host connections while the model runs a sandboxed test. Continuous host
enforcement during repairs, indirect network access through system services
and this trial on native Linux remain open.

These need macOS, as they use Seatbelt. Run them from the repository root with
the local files described below.
The second command manages its own server and needs no running listener.

```sh
python3 scripts/verify_skel_device_network.py --binary "$agent"
python3 scripts/verify_skel_device_live_network.py --binary "$agent" --server "$server" --model "$model" --target scripts/device_targets/nanbeige-3b-q4.json
```

## Reproduce

[Qwen3.5-4B](device-qwen.md) replaced Nanbeige as the default local test
model on 15 December 2026. These steps repeat the Nanbeige results. They
need `--target` and the llama.cpp build named below. For a newer build,
use a copy of the target file with its `build` value changed.

Use the [offline build procedure](baseline/README.md#reproduce-the-build)
with the Phase 4 sources and the locally cached Nanbeige4.3-3B Q4_K_M GGUF.
The first trial's debug binary was built from the working tree after `f8a7083f72`.
The pressure repeats and controls used the working tree after `d4a7d88dde`
with the usage request, SHA-256
`ca989ad13d30e5889c361dbed7981f934a364ecdd1d4c9348524f46840594398`.
The server was the Unsloth build of llama.cpp `b13171-d967bd480`, SHA-256
`ce4429db70553c8e5c3e9ac536443b290ccaea37895d3a790e51938e6eb8ed9c`.
The model snapshot was `fe50591c889c2beeb957f0bc39a9bec23783846f`.
The script checks model bytes, server build, template digest and slot size.

Set `server`, `model` and `agent` to local paths. Choose an unused loopback
port. Use a fresh temporary home for the server. This command needs macOS and starts a
dedicated local instance. Stop it after the test.

```sh
port=64693
trial=$(mktemp -d)
mkdir "$trial/tmp"
policy='(version 1)(allow default)(deny network-outbound (remote ip "*:*"))(allow network-outbound (remote ip "localhost:*"))'
env -i HOME="$trial" TMPDIR="$trial/tmp" PATH=/usr/bin:/bin \
  /usr/bin/sandbox-exec -p "$policy" "$server" --offline --host 127.0.0.1 \
  --port "$port" --model "$model" --alias nanbeige-3b-q4 --ctx-size 8192 \
  --parallel 1 --jinja --no-webui --no-context-shift --reasoning off \
  --temp 0 --seed 35 --n-predict 768
```

From the repository root in a second terminal, use the same port.

```sh
python3 scripts/qualify_skel_device.py --binary "$agent" --port 64693 --wire chat --target scripts/device_targets/nanbeige-3b-q4.json
python3 scripts/qualify_skel_device.py --binary "$agent" --port 64693 --wire responses --target scripts/device_targets/nanbeige-3b-q4.json
python3 scripts/qualify_skel_device.py --binary "$agent" --port 64693 --wire chat --control 10 --target scripts/device_targets/nanbeige-3b-q4.json
```

The last command runs the write-enabled inspection control. For independent
pressure measurements, sample `sysctl vm.swapusage`,
`sysctl kern.memorystatus_vm_pressure_level`, `vm_stat` and server RSS
every three seconds while running the trial alongside
`cargo test -j 2 --locked --offline -p codex-core --lib client::chat`
in the prepared build workspace.
