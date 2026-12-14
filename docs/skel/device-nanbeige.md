# Phase 4 device trials on Apple Silicon

14 December 2026 · macOS arm64 · Apple M4 · 16 GiB · Rust 1.100.1

**Both device protocols passed the scoped read, repair and resume trial.**
The broader pressure and isolation gates remain open. One earlier trial
changed a disposable checkout during a read request that had write access.
Use the read-only policy for inspection.

## Live results

The [test harness](../../scripts/qualify_skel_device.py) used a local
llama.cpp server with one slot and an effective 8,192-token window. The
[run records](device-nanbeige.jsonl) include all seven attempts, CLI and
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
- **c4** ran during a build with workspace writes enabled. The model received
  a read request in the repository containing a failing test and project
  instructions to run it. The model recalled the ticket but also ran five
  shell commands. The snapshot check detected an unexpected worktree change.
  The disposable directory was removed before the diff was captured. The
  changed path and cause are unknown. The final trials use a separate
  read-only directory for lookup. The original write-enabled scenario remains
  a failure.

### Inspection follow-up

The c4 log records three reads and five shell calls with exit codes
`0, 0, 0, -1, 0`. The snapshot comparison failed before the verifier
could rerun the test. The original prompt, commands and diff are unavailable.
Six fresh write-enabled inspections with related prompts, the same binary,
model and profile, and no concurrent Rust build each made one read and
left the checkout unchanged. A separate attempt with an extra outer sandbox
tried to list files and inspect notes. macOS blocked the nested shell sandbox,
so that interrupted run is excluded.

The [Chat controls](../../scripts/verify_skel_chat.py) sent the same
unsolicited shell edit under both policies. Workspace-write allowed the
edit to `counter.py`. Read-only returned a permission error and preserved
all bytes. Three verifier runs with `-B` left the dirty checkout unchanged.
Running the failing test without `-B` added only a Python bytecode file,
which also fails the snapshot comparison. Neither mechanism identifies
the original change. There is no evidence establishing pressure as its cause.

The live harness now records shell request categories from session history
and fixture changes before verification. It labels known files, hashes
unknown added names and checks whether a source edit matches the repair.
Terminal events alone can omit a denied shell request.

## Memory and network observations

A two-job offline build of the Core Chat tests overlapped live inference.
During [40 samples over 118 seconds](device-pressure.tsv), the system pressure
level varied between 1 and 2. System swap use rose from 3,566.38 to 4,296.25
MiB with a peak of 4,462.75 MiB. Pageouts increased by 4,948, swapins by
30,674 and swapouts by 77,432. Peak sampled server RSS was 4,021,680 KiB.
These counters cover the whole machine except for server RSS. The server
remained loaded through the trials. Individual model-page evictions were
not measured. Both successful full repairs followed the Rust build.

The server ran with `--offline` under a macOS Seatbelt policy restricting
outbound IP connections to loopback. Skel used numeric loopback HTTP SSE,
no authentication, a temporary home, no hosted credentials and its regular
tool sandbox. The [network fixture](../../scripts/verify_skel_device_network.py)
separately restricted Skel to a single model port. A connection to a second
listening port returned a permission error. On each API, startup, read,
a 503 outage and fresh-process recovery produced four expected POSTs and
no requests to the proxy. The original instruction and read result survived.
This test did not trace all attempted connections or run model-selected shell
commands under the outer policy. Full child-process egress auditing, a clean
repeat under pressure and native Linux qualification remain open.

## Reproduce

Use the [offline build procedure](baseline/README.md#reproduce-the-build)
with the Phase 4 sources and the locally cached Nanbeige4.3-3B Q4_K_M GGUF.
The tested debug binary was built from the working tree after `f8a7083f72`.
The server was the Unsloth build of llama.cpp `b13171-d967bd480`, SHA-256
`ce4429db70553c8e5c3e9ac536443b290ccaea37895d3a790e51938e6eb8ed9c`.
The model snapshot was `fe50591c889c2beeb957f0bc39a9bec23783846f`.
The script checks model bytes, server build, template digest and slot size.

Set `server`, `model` and `agent` to local paths. Choose an unused loopback
port. Use a fresh temporary home for the server. This command starts a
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
python3 scripts/qualify_skel_device.py --binary "$agent" --port 64693 --wire chat
python3 scripts/qualify_skel_device.py --binary "$agent" --port 64693 --wire responses
python3 scripts/verify_skel_device_network.py --binary "$agent"
```

For independent pressure measurements, sample `sysctl vm.swapusage`,
`sysctl kern.memorystatus_vm_pressure_level`, `vm_stat` and server RSS
every three seconds while running the trial alongside
`cargo test -j 2 --locked --offline -p codex-core --lib client::chat`
in the prepared build workspace.
