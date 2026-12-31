# Phase 2.6 · Claude Team inference probe

14 December 2026 · macOS arm64 · Rust 1.100.1 · Claude Code 2.1.346 · `claude-haiku-5-5`

This is a record of that day. It is not kept up to date: see [Claude Code](claude-code.md) for how it
is now. Since 25 December 2026 Skel keeps one Claude Code process for a whole conversation, and the probe still starts one for each step.

**Go for Phase 3.5.** The seat holder confirmed that usage credits and paid
overage were disabled. The pinned CLI confirmed a first-party Claude.ai Team
login. The [shared transport](../../skel/claude-code/) passed a Low plumbing
check and repeated Medium repairs. The [Skel profile](claude-code.md#use-claude-code)
then passed a real repair and cold resume, with unchanged Responses and Chat suites.
Phase 4 qualification continues separately.

## Haiku verification

The [redacted records](claude-haiku.jsonl) contain a timed repeat of the probe
and two integrated checks. They exclude account values, raw CLI output,
reasoning, model text and workspace paths. These are selected successful runs.
Earlier integration work stopped on a new zero-token inventory footer, a rate
event rejected by the original parser and separate adaptive reasoning events.
The parser requires the exact zero-cost footer if present. It discards thinking
blocks before the single answer. A warning requires explicit disabled overage,
no error code and no overage use. A rejection always stops the step.

| Probe step | Stdin bytes | Input including cache writes / output tokens | Preflight ms | Spawn ms | First stdout ms | Process ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Low plumbing | 52 | 680 / 43 | 958.5 | 0.27 | 183.6 | 1,149.2 |
| Medium read | 110 | 903 / 107 | 229.1 | 0.26 | 85.1 | 1,577.1 |
| Medium replace | 370 | 1,014 / 253 | 242.6 | 0.25 | 88.6 | 1,718.2 |
| Medium final | 531 | 1,086 / 153 | 252.6 | 0.26 | 95.9 | 1,654.0 |

Each timed probe step reported no API key, no overage, zero native tools,
zero skills, zero MCP servers and only the empty managed security policy.
The repair used one host read and one host write. The final step honored the
late constraint after replay. First stdout includes initialization.

The Skel batch test took 16.638 seconds including a fresh process and a
second instruction. The interactive test took 7.714 seconds including
inspection and approval of the exact one-line diff. Both used Haiku Medium,
preserved an unrelated dirty file and passed the independent Python test.
Skel accepted only complete proposals that passed the same billing and
capability checks. No external invoice was inspected. The remaining Linux
and broader release checks were listed in [Phase 4](phase-4.md#phase-4-qualification).

## Local verification of the revised policy

Both fixture modes exercise the same version, account, plugin and stream
checks as the live path. The fake CLI runs in an empty environment and
supplies synthetic metadata and decisions. Neither mode launches Claude Code.

| Fixture | Observed outcome |
| --- | --- |
| No enabled plugins, or only the managed security plugin | Each repair used three fresh decision processes, one host read and one verified edit. The final decision followed the late instruction. |
| Plugin added or removed, wrong scope, extra plugin, nonempty or inconsistent inventory, account change or preflight write | Stopped before the second decision process. No edit. |
| A hook appeared before the final step | Stopped after the verified edit. No second write or successful final answer. |
| Initialization differed from preflight, tool activity appeared, or the reply contained duplicate keys, mixed content or extra fields | Rejected the proposed edit without retrying. |

The original JSONL evidence below covers the earlier live experiment only.
Fixture output has `live=false` and provides no billing evidence.

## Billing and isolation

The seat holder verified that usage credits were disabled for this seat before
inference. Claude Code confirmed a first-party Claude.ai Team login. Its
`auth status` omitted the overage setting and the interactive usage view failed
to load. The CLI alone cannot substantiate the pre-run overage check here.
Anthropic distinguishes [subscription login from API credits in print mode](https://support.claude.com/en/articles/17154008-monthly-api-credits-for-max-ultra-and-team-plans)
and documents [Team usage credits](https://support.claude.com/en/articles/12005970-manage-usage-credits-for-team-and-seat-based-enterprise-plans)
separately.

All nine earlier Sonnet model invocations reported `apiKeySource=none`, an allowed rate
limit and `isUsingOverage=false`. No API credits or paid overage were indicated.
There was no independent invoice check. The CLI's estimated dollar cost is
not billing evidence. The probe now requires the explicit non-overage event
before acting. If overage is uncertain in advance, use fixtures only.

The probe checks the pinned local executable, login, account and organization
before each model invocation. It rejects conflicting provider and proxy
variables and passes a minimal environment to the CLI. Claude Code retains
the login. The probe keeps identity comparisons in memory, omits raw messages
and errors from evidence, and passes no credentials to Python. No model
fallback or host retry is configured.

Each step runs in a fresh empty directory with a replacement system prompt,
a new sentinel, one turn, no persistence, no built-in tools, strict empty MCP,
no skills, safe mode, restricted mode and hooks disabled. The probe requires
one assistant text block and a matching successful result through EOF. It
checks both temporary directories before dispatch. It never accepts a shell
command or a model-selected destination. The only approved mutation replaces
`a - b` with `a + b` in the synthetic `calc.py`.

Safe mode alone left five plugins in the first live initialization event.
Session settings disabled the user plugins. The CLI still reported the
managed `cc-plugin-sec-default@builtin` policy. The probe leaves it in place.
Before every step the probe checks for exactly one zero count each for
skills, agents, hooks, MCP servers and language servers when this plugin is
enabled. The enabled set must stay fixed throughout replay. The stream must
match preflight. The probe rejects hook events, child tool activity and
nonzero server tool counters. It checks both temporary directories before
and after each decision process.

All nine earlier live streams reported zero tools,
skills and MCP servers. No independent action appeared in the events or the
checked directories. These checks cannot rule out transient effects, writes
elsewhere, or additional instructions inside Claude Code. Sentinel agreement
shows that the custom prompt reached the model. It cannot establish the exact
provider prompt.

## Earlier live observations · Sonnet 4.6

[Sanitized event summaries and counters](claude-probe.jsonl) group the nine
model invocations into four experiments. A separate preflight stopped on the
managed plugin before inference. Each experiment started with a fresh broken
fixture. A rejected attempt never resumed or fell back automatically.

| Run | Model calls | Host reads / writes | Outcome |
| --- | ---: | ---: | --- |
| 1 | 1 | 0 / 0 | Rejected the five plugins at initialization. |
| 2 | 2 | 1 / 0 | Second decision failed the action or sequence check. The initial diagnostic did not distinguish the causes. |
| 3 | 3 | 1 / 1 | Clarified the expression format. The repair passed, then the final decision failed JSON validation. |
| 4 | 3 | 1 / 1 | Scoped the late instruction to the answer field. The full replay and repair passed. |

In run 4 the host reproduced the failure, supplied the requested file, added a
late constraint, applied the exact approved edit and checked positive and mixed
sign inputs in a separate Python process. A third fresh Claude process saw the
replayed decisions and results and returned `FIXED-26` inside the required
envelope. The host reran verification successfully. Each response matched
its own sentinel and reported exactly one turn.

| Step | History bytes | Input / output tokens | Preflight ms | Spawn ms | First stdout ms | Model process ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Read | 110 | 706 / 35 | 265.5 | 1.7 | 87.4 | 1,307.7 |
| Replace | 352 | 776 / 46 | 291.9 | 1.4 | 89.4 | 1,676.2 |
| Final | 489 | 818 / 29 | 266.2 | 1.7 | 86.3 | 1,363.7 |

Replay added 379 stdin bytes and 112 reported input tokens from the first to
the last step. The system prompt stayed at 713 bytes. Run 4 used 2,300
reported input and 110 output tokens with zero cache reads or writes.
The three model processes took 4.348 s combined. Twelve metadata subprocesses
added 0.824 s. These figures exclude local verification. Spawn and first
stdout are measured from process launch and included in model process time.
First stdout includes initialization. Time to first generated text is unknown.
Missing counters are `null`, including earlier failures where the decision
was rejected before usage was recorded.

## Reproduce

From the repository root with Rust 1.100.1 and `/usr/bin/python3`, run the
offline fixtures. Cargo needs the locked public dependencies cached for
`--offline`. The default command never launches Claude Code.

```sh
(cd codex-rs && cargo test --locked --offline -p codex-claude-code)
cd tools/claude-probe
cargo +1.100.1 test --locked --offline
cargo +1.100.1 run --locked --offline
cargo +1.100.1 run --locked --offline -- --fixture-managed
cargo +1.100.1 run --locked --offline -- --plumbing
cargo +1.100.1 clippy --locked --offline --all-targets -- -D warnings
```

Only for a newly verified personal Team seat with paid usage disabled, use
`cargo +1.100.1 run --locked --offline -- --live --verified-team-credits-disabled`
in that directory. For a single Low plumbing check, put `--plumbing` before
`--live`. The verification flag records a manual check for this invocation.
Cargo's offline flag only controls dependency fetching. The live probe sends
synthetic data to Claude and consumes included usage. It expects the native
installation under `~/.local/share/claude/versions/2.1.355` and the matching
`~/.local/bin/claude` link. The results above are from 2.1.346, and the probe has not
run live since. A changed installation requires a new review.

All 12 probe tests and four shared transport tests passed on macOS arm64. The first run command simulates no
enabled plugins. The second simulates the managed exception. Both modes
are offline and reject combinations with live flags.

The original 10 offline tests passed on macOS arm64 and Debian 12.15 x86-64 GNU/Linux
under Docker Desktop emulation on arm64. The Linux run used
`rust:1.100.1-bookworm`, Linux 7.0.14-linuxkit, UID 65534, a read-only
source copy and no network. This covers subprocess behavior under emulation.
Its three offline modes also ran on native x86-64 Linux on 31 December 2026.
The probe has never run live on Linux.

Tests cover replay, duplicate and changed IDs, unexpected actions, malformed
or incomplete streams, extra turns, credential conflicts, account changes,
missing usage evidence, quota and authentication failure, interruption with
descendant cleanup, output limits and timeout. The probe stops after a failed
step. Its in-memory call ledger lasts for one experiment. It does not implement
crash recovery or a production sandbox.
