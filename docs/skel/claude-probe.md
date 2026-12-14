# Phase 2.6 · Claude Team inference probe

14 December 2026 · macOS 27.2.1 arm64 · Rust 1.100.1 · Claude Code 2.1.346 · `claude-sonnet-4-6`

**No-go for Phase 3.5.** A live three-step repair succeeded on included Team
usage. The Team policy left one managed security plugin active, so the
[plugin-free isolation check](../../skel-plan.md#phase-26-prototype-claude-subscription-inference)
remains unmet. The final prompt has one successful trial. The earlier failures
show how sensitive the JSON contract is to wording. Phase 3 can proceed
independently. The [standalone probe](../../tools/claude-probe/) adds no Skel
profile, Codex dependency or dispatch path.

## Billing and isolation

The seat holder verified that usage credits were disabled for this seat before
inference. Claude Code confirmed a first-party Claude.ai Team login. Its
`auth status` omitted the overage setting and the interactive usage view failed
to load. The CLI alone cannot substantiate the pre-run overage check here.
Anthropic distinguishes [subscription login from API credits in print mode](https://support.claude.com/en/articles/17154008-monthly-api-credits-for-max-ultra-and-team-plans)
and documents [Team usage credits](https://support.claude.com/en/articles/12005970-manage-usage-credits-for-team-and-seat-based-enterprise-plans)
separately.

All nine model invocations reported `apiKeySource=none`, an allowed rate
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

Safe mode alone left five plugins in the first initialization event. Session
settings disabled the user plugins. The CLI still reported the managed
`cc-plugin-sec-default@builtin` policy. For diagnostic runs the probe allows
only this specific managed policy after checking its inventory for zero
skills, agents, hooks, MCP servers and language servers. It leaves the
organization's policy in place. All nine streams reported zero tools,
skills and MCP servers. No independent action appeared in the events or the
checked directories. These checks cannot rule out transient effects, writes
elsewhere, or additional instructions inside Claude Code. Sentinel agreement
shows that the custom prompt reached the model. It cannot establish the exact
provider prompt.

## Live observations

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
cd tools/claude-probe
cargo +1.100.1 test --locked --offline
cargo +1.100.1 run --locked --offline
cargo +1.100.1 clippy --locked --offline --all-targets -- -D warnings
```

Only for a newly verified personal Team seat with paid usage disabled, use
`cargo +1.100.1 run --locked --offline -- --live --verified-team-credits-disabled`
in that directory. The second flag records a manual check for this invocation.
Cargo's offline flag only controls dependency fetching. The live probe sends
synthetic data to Claude and consumes included usage. It expects the native
installation under `~/.local/share/claude/versions/2.1.346` and the matching
`~/.local/bin/claude` link. A changed installation requires a new review.

All 10 offline tests passed on macOS arm64 and Debian 12.15 x86-64 GNU/Linux
under Docker Desktop emulation on arm64. The Linux run used
`rust:1.100.1-bookworm`, Linux 7.0.14-linuxkit, UID 65534, a read-only
source copy and no network. This covers subprocess behavior under emulation.
Native x86-64 Linux and live Linux inference remain unverified.

Tests cover replay, duplicate and changed IDs, unexpected actions, malformed
or incomplete streams, extra turns, credential conflicts, account changes,
missing usage evidence, quota and authentication failure, interruption with
descendant cleanup, output limits and timeout. The probe stops after a failed
step. Its in-memory call ledger lasts for one experiment. It does not implement
crash recovery or a production sandbox.
