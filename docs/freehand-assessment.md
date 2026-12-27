# Adopting FreeHand's ideas in codex

Assessment, 2026-12-13. Codex `main` at `128bc1f0bc`; FreeHand v0.1.5
([repo](https://github.com/microsoft/FreeHand), [paper](https://arxiv.org/abs/2612.02442)).

## Verdict

Modify codex; don't strip it. Most of FreeHand's measured gain comes from what the model sees: a short prompt, very
few tools, and no forced compaction. In codex those are set in four places (base instructions, tool plan, injected
context, compaction trigger), and config alone covers most of them. Deleting code changes nothing the model sees and
leaves a fork that can't keep up with upstream.

Recommended path: a `freehand` config profile, then 3–4 small opt-in patches, with measurement before the one large
change, a transcript the model edits itself.

## What FreeHand does

FreeHand bets that frontier models do better when the harness decides less. Its model gets:

- a ~200-word system prompt that describes the runtime and sets no rules;
- one `bash` tool, with a timeout the model sets per command (1–86,400 s, default 120 s); long jobs are detached with
  `nohup`;
- its context as an editable `transcript.json`, adopted before the next request and reverted if the API rejects it;
- a status line after every turn: turn number, context size and window, cumulative tokens with the cached share, cost,
  elapsed time.

Compaction is off by default and runs only when a request no longer fits. Output past 40,000 characters is cut in the
middle, and the full text is saved to a file named in the cut-off note. MCP servers are reached from bash through a
CLI, never as tools. There is no sandbox and no approval prompt.

## Evidence

From the paper's ablations with GPT-6-astra:

| Change | Score | Cost |
|---|---|---|
| Add Codex's prompt and toolset to FreeHand | −2.5 to −3.8 points (borderline significant at best) | 1.5–1.7× (significant) |
| Swap self-managed context for auto-compaction at 90% | unchanged | 1.18× on one benchmark (significant), 1.06× on the other (not) |
| Meter or model-set timeouts alone | not tested | not tested |

- Headline: on Terminal-Bench 4, FreeHand scored 57.1% at $3.34 per task; Codex scored 54.6% at $6.13.
- Weaker models flip the result: Codex beat FreeHand by 5.7 points with GPT-6 Sol. The local codex config uses
  gpt-6.3-astra, a frontier model, so the thesis should apply.
- Caveats: the paper doesn't say which sandbox or approval mode Codex ran in; each benchmark has only 63–70 tasks;
  some dollar figures came from a summary of the paper's middle sections rather than its text.

## Point by point

| FreeHand | Codex today | How to adopt | Effort |
|---|---|---|---|
| ~200-word descriptive prompt | Bundled [default](../codex-rs/protocol/src/prompts/base_instructions/default.md) is 3,389 words; the model catalog can serve its own | `model_instructions_file` ([config_toml.rs:286](../codex-rs/config/src/config_toml.rs#L286)). Upstream "strongly discourages" it, which is the claim to test | Config |
| Almost nothing injected | About 50 kinds of injected context, most conditional | Set `include_permissions_instructions`, `include_apps_instructions` and `include_collaboration_mode_instructions` to false | Config |
| One bash tool, model-set timeout up to 24 h | `exec_command` returns within 30 s ([mod.rs:73](../codex-rs/core/src/unified_exec/mod.rs#L73)), then the model polls `write_stdin` | A one-shot `exec_command` with an uncapped `timeout_ms` exists ([exec_command.rs:363](../codex-rs/core/src/tools/handlers/unified_exec/exec_command.rs#L363)) but appears only when `unified_exec` is off, which config can't do ([managed_features.rs:217](../codex-rs/core/src/config/managed_features.rs#L217)). Until patched, raise `background_terminal_max_timeout` | ~1-line patch + tests |
| No other tools | `apply_patch`, `view_image`, `web_search`, `tool_search` ([test](../codex-rs/core/tests/suite/prompt_caching.rs#L274)), plus MCP, app and goal tools on demand | Feature flags and `web_search = "disabled"` cover most. The model catalog decides `apply_patch` and `tool_search`: use `model_catalog_json` or a small patch | Config + small patch |
| Model edits its own context | Auto-compacts at 90% of the window; config can only lower that ([openai_models.rs:609](../codex-rs/protocol/src/openai_models.rs#L609)) | See [Context management](#context-management) | Large, ~1–2 weeks |
| Meter after each turn | The model sees none of it by default; no dollar cost found | Append a one-line note per step from `TokenUsageInfo`; under ChatGPT sign-in, show plan usage % instead of dollars | Small |
| Full output saved to a file | 1 MiB head/tail buffer ([mod.rs:76](../codex-rs/core/src/unified_exec/mod.rs#L76)), 10k-token default; nothing found that saves the dropped middle | Save full output to a session file and name it in the cut-off note | Small |
| MCP reached from bash | MCP tools sit behind `tool_search`; `codex mcp` has no `tools` or `call` ([mcp_cmd.rs:75](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/cli/src/mcp_cmd.rs#L75)) | Add those two subcommands | Medium, optional |

Effort figures are estimates.

## Context management

Codex's own version is half-built and off by default:

- `token_budget` adds `new_context` and `get_context_remaining` tools
  ([spec_plan.rs:1692](../codex-rs/core/src/tools/spec_plan.rs#L1692)).
- `context_management` adds 9 history and notes tools that run on OpenAI's servers, for ChatGPT Plus/Pro only
  ([token_budget.rs:14](../codex-rs/core/src/session/token_budget.rs#L14)).

FreeHand adds no tools: the model edits a JSON file with its shell. Porting that means:

1. write the history to a file after each turn;
2. before the next request, load any edits through `replace_compacted_history`
   ([mod.rs:5418](../codex-rs/core/src/session/mod.rs#L5418)), so they persist and survive resume;
3. revert when the API rejects an edit.

The hard parts are codex re-adding context the model deleted, encrypted reasoning items, and prompt-cache misses. This
point also has the weakest evidence: no score change, and cost rose only 6–18% without it.

## Don't adopt

- **No sandbox and no approvals.** The paper argues the environment should enforce permissions, and codex's sandbox is
  that environment. Keep it and cut the prompt text about it instead (the on-request approval text alone is 562
  words). For throwaway containers, `--dangerously-bypass-approvals-and-sandbox` already exists.
- **The Python stdlib runtime.** Codex's static binary already runs inside containers.
- **Its hooks.** Codex's PreToolUse/PostToolUse/Stop hooks already cover them.
- **Freehand mode on smaller models.** Keep the stock profile there.

One human-side feature is worth a look: FreeHand's per-turn `/undo`, built on a private git repo. Codex's own `undo`
feature is marked removed.

## Why not strip

- Codex is 2.64M lines of Rust: tui 631K, core 585K, app-server 237K.
- Upstream made 1,669 commits in the 30 days up to this checkout, touching 1,003 files under `codex-rs/core`.
- The files a fork would patch change constantly: [spec_plan.rs](../codex-rs/core/src/tools/spec_plan.rs), which builds
  the toolset, changed 43 times in that period and [turn.rs](../codex-rs/core/src/session/turn.rs) 58 times.
- Deleting crates doesn't touch the prompt, the tools or the injected context, so a stripped fork pays the rebase cost
  for no model-side gain.

## Plan

1. **Profile, no code.** Set up the profile below, then run your own tasks (or Terminal-Bench via Harbor) against the
   stock profile and compare score, tokens and time.
2. **Small opt-in patches**, each its own upstreamable PR: the one-shot exec, the meter line, the output file, and
   config to drop `apply_patch` and `tool_search`.
3. **Only if steps 1–2 show savings worth chasing:** the editable transcript, or finish codex's `token_budget` path
   with auto-compaction only on overflow.

## Profile sketch

Not yet run. Check the injected context with `codex debug prompt-input`; that output doesn't include the tool list, so
check tools in a real request.

```toml
[profiles.freehand]
model_instructions_file = "/absolute/path/freehand.md"
include_permissions_instructions = false
include_apps_instructions = false
include_collaboration_mode_instructions = false
web_search = "disabled"

[profiles.freehand.features]
view_image = false
multi_agent = false
goals = false
apps = false
plugins = false
tool_suggest = false
image_generation = false
browser_use = false
computer_use = false
# top level, not per profile: background_terminal_max_timeout = 3600000
```

If the permission text is off, run in a sandbox with `approval_policy = "never"`, or inside a container. The model then
learns its limits from errors, as it does in FreeHand.

## About this assessment

FreeHand's code was read from its `main` branch on 2026-12-12; codex facts come from this checkout. Nothing was built,
run or benchmarked.
