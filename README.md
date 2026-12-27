# Skel

Skel is an agent for coding and other work, built on the Codex Rust engine. It can
inspect files, run commands here or [on another machine](docs/skel/routes.md#run-commands-on-another-machine),
apply patches and resume a session. Use it interactively
or run a single task with JSONL output for automation.

**Development preview · Phases 4 and 6 complete.** Skel checks the saved
[route and tool policy](docs/skel/README.md#resume-safely) before replaying
a thread. Persistent runs [record tool calls and results](docs/skel/sessions.md#after-an-interrupted-command)
and stop on resume if a result is missing. Device and hosted Chat Completions
passed [local fixtures](scripts/verify_skel_chat.py) for streamed tool calls,
verified edits and session replay. Both device APIs completed a
[live Nanbeige repair and cold resume](docs/skel/device-nanbeige.md),
including three repeats under build pressure. [Qwen3.5-4B](docs/skel/device-qwen.md),
now the default local test model, passed the same trial on both APIs.
No run wrote outside its permission policy. With write access, a small model given a loose read
request sometimes edited the checkout. Use read-only permissions for
inspection. Hosted Chat remains unverified against a live provider, and new
Chat work is [paused](skel-plan.md#chat-work-is-paused).
The opt-in [Claude Code profile](docs/skel/claude-code.md#use-claude-code)
passed live Haiku Medium repairs in terminal and batch modes on macOS arm64.
It was rebuilt since and is experimental, with offline checks and one live Sonnet
repair on Linux. Skel focuses on DeepSeek and a local model.

## Try Skel

Install rustup. The [workspace toolchain](codex-rs/rust-toolchain.toml) pins
Rust 1.101.0. For the example below, follow the
[Studio setup guide](docs/skel/studio.md) to start a local model server,
configure authentication and create the `studio` profile.

```sh
(cd codex-rs && cargo build --locked -p skel)
agent=codex-rs/target/debug/skel

"$agent" --profile studio
"$agent" exec --profile studio --json "Explain the failing test"
"$agent" resume --profile studio THREAD_ID
```

[Build, test, package and install](docs/skel/release.md) lists the
prerequisites, the supported targets and the release commands.
Replace `THREAD_ID` with the ID from the `thread.started` event. Skel stores
profiles and sessions in `~/.skel` unless you set `SKEL_HOME` to an absolute
path. It leaves stock Codex and its sessions in place.

## Design

Skel has a small [terminal interface](docs/skel/README.md#use-the-terminal-interface)
of its own, a [desktop window](docs/skel/desktop.md) on Linux, and runs Codex Core through `ThreadManager`. The same engine handles the turn loop, shell commands,
patch verification, sandbox, approvals and session history across providers.

- **Routing.** A profile selects the model, protocol and destination. Skel
  validates the endpoint and credential source before inference. Device
  Responses sends full history directly to a loopback server and compacts
  locally. On macOS, [network checks](docs/skel/device-nanbeige.md#device-network-checks)
  found no other connections through an outage and resume.
- **One hosted model.** Skel is tuned and measured on DeepSeek V4.1 Flash,
  the model its hosted release route serves. The goal is lower cost per
  verified repair or more verified repairs per hour while preserving
  correctness. Results are not claimed for other models. Runtime-managed
  context is the default today. Phase 5 adopts model-managed context for
  long tasks. The model sees how full its window is and chooses when to
  replace old working context with its own summary. The runtime validates
  each replacement and restores it after restart.
  Phase 9 measures the result.
- **Local models.** Compatibility means completing a verified edit, handling
  interruption and resuming safely within the device’s memory budget. The
  [Apple Silicon comparison](docs/skel/baseline/nanbeige.md) demonstrates
  a repair and restart on one setup. It establishes no speed advantage.
  Two models have passed on llama.cpp. On native Linux, a third has passed
  only a [read test](docs/skel/studio.md#read-test-on-linux) through Unsloth
  Studio. Ollama and LM Studio are untested.

## Roadmap

| Phase | Status | Milestone |
| --- | --- | --- |
| 0–2.5 | Complete | Freeze stock Codex, build the Skel CLI, separate protocol from location and isolate Skel’s home. |
| 2.6 | Complete | The [Team probe](docs/skel/claude-probe.md) passed Haiku Low plumbing and repeated Haiku Medium repair and replay checks. |
| 3 | Complete | Both Chat routes pass deterministic tool, patch, failure and replay checks. The Responses fixtures still pass. |
| 3.5 | Complete | Claude Code serves as the model of a conversation, in one process. Skel validates every step and owns the loop, tools, approvals and resume. |
| 4 | Complete | Both release routes passed live repairs and cold resume on macOS: device Responses with [Qwen3.5-4B](docs/skel/device-qwen.md) and custom hosted Responses with [DeepSeek Flash](docs/skel/deepseek-verification.md#verify-deepseek-responses). [Local checks](docs/skel/phase-4.md#phase-4-qualification) cover every route. The [tagged build](docs/skel/phase-4.md#phase-4-control) passed on macOS and native Linux, where no live repair has run. The built-in OpenAI, ChatGPT, Claude and Chat routes are experimental. |
| 6 | Complete | [46 unused crates are deleted](docs/skel/phase-6.md), including the old applications and the Code Mode, V8 and voice crates. Core stayed whole then. On 26 December 2026 it lost [what Skel never runs](skel-plan.md#keep-core-whole). No kept test newly fails on [Linux](docs/skel/phase-6.md#linux-results) or [macOS](docs/skel/phase-6.md#macos-results), and both release builds pass. |
| 5 | In progress | **Stage A is the default.** The Freehand-inspired [Skel prompt](codex-rs/skel/src/prompt.md) and the Pi-inspired [four-tool set](docs/skel/minimal-tools-research.md) (`exec_command`, `wait_command`, `read` and a declared `apply_patch`, with tool results shaped by oppi's findings) passed live DeepSeek checks on Linux and macOS, and are the default for every model since 25 December 2026. `--codex-defaults` [brings back Codex's](docs/skel/tools.md#use-codexs-prompt-and-tools). **Stage B is under way.** The [model-managed context](skel-plan.md#stage-b-model-managed-context) design is settled: a model-chosen checkpoint with a context meter. Its first step, a compaction fallback that always shrinks the request, is built with local fixtures. The `checkpoint` tool, the meter and their counters are built behind `skel_checkpoint` and pass local fixtures on Linux and macOS. The [live DeepSeek check](docs/skel/deepseek-verification.md#check-the-checkpoint-and-the-meter) ran five times on Linux. In four the model called `checkpoint` before the fallback ran and its summary carried an early fact through a cold resume. Without a cue it mostly called at a 95% to 98% reading, and asking for 70% did not bring the calls forward. With a cue in the meter line from 85% on, twenty-two runs of twenty-two called before the fallback, nearly always on the first cued reading, four of them on the default window at about 208,000 tokens. It [passed once on macOS](docs/skel/deepseek-verification.md#check-the-checkpoint-and-the-meter) on 23 December 2026, and became the default for `hosted_responses` that day and for every route on 25 December. No performance is measured in this phase. |
| 7 | In progress | Simplify the remaining repository and require Linux builds and smoke tests in CI. The [model catalog is trimmed](skel-plan.md#phase-7-simplify-the-remaining-repository) to its metadata and covers 100 models, including every Harness Leaderboard model. |
| 7.5 | Done | [Session features and detach](skel-plan.md#phase-75-session-features-and-detach) are built and pass on Linux and macOS: a live window title, [alerts](docs/skel/sessions.md#get-called-back), `skel resume` without an ID, [worktrees](docs/skel/sessions.md#work-in-a-worktree), [sessions that outlive their terminal](docs/skel/sessions.md#leave-a-session-running) and [work over SSH](docs/skel/sessions.md#work-on-another-machine) that survives a lost connection. None of them changes what Skel sends to a model. |
| 8 | Planned | [Repeat the context checks](skel-plan.md#phase-8-requalify-context-management-after-pruning) if Phase 7 changes what Skel sends. Otherwise rerun the fixtures only. |
| 9 | Planned | Benchmark against frozen controls, publish compatibility results, test installed builds and verify rollback on macOS and Linux. |

**The old Codex applications are gone from this repository.** A stock binary
is saved outside it for comparison. Phase 6 runs before
[Phase 5](skel-plan.md#phase-5-minimal-prompt-minimal-toolset-and-model-managed-context),
so the new prompt, tools and context work are built on the repository that
ships. Preserve the Phase 4 baseline for rollback and for the Phase 9
comparison.

**Phase 5 is committed work.** It adopts designs from Pi, Freehand and
oppi without measuring them. The combined profile and model-managed
context each become the default when they pass the safety checks and work
through DeepSeek in live checks. Phase 9 then compares them with the
Phase 4 control and turns off any that loses. Publishing a speed or cost advantage still requires
15% higher verified throughput or 20% lower spend per verified pass at the
lower 95% confidence bound.

The [implementation plan](skel-plan.md) details recovery, duplicate-write
prevention, device isolation and the Linux compatibility requirements for all
remaining phases. [Stage B](skel-plan.md#stage-b-model-managed-context) also
has a [Stateright](https://github.com/stateright/stateright) model of the
tool journal. Within a small bound, it tries every order of tool calls,
crashes, resumes and checkpoint installs against the real journal check.
It is a test dependency only, and Stage B cannot finish until it passes.
A second model does the same for the terminal interface: keys, messages,
approvals, stops and commands in every order. A third does it for the
conversation with Claude Code.

See the [changelog](CHANGELOG.md), [contributor guide](docs/contributing.md)
and [security policy](SECURITY.md).

## License

Skel's own additions and modifications are licensed under the
[MIT + NO CLAUDE License (MITNC-1.0)](LICENSE-MITNC). Code from OpenAI Codex
remains under the [Apache License 2.0](LICENSE). A file containing both is
subject to both licenses. See [NOTICE](NOTICE).

## Origins

Skel is an independent project derived from [OpenAI Codex](https://github.com/openai/codex)
at revision `e783d554bf`. The [upstream README](CODEX-README.md), [Apache 2.0
license](LICENSE) and [notices](NOTICE) are preserved. Skel's own
workflows are in [.github/workflows](.github/workflows). The
upstream ones, with Bazel, the npm workspace and the SDKs, were removed. They
are in the history at [`bdd6510c89`](https://github.com/ngocdha/Skel/tree/bdd6510c89).
The upstream issue forms and ownership rules were removed later. They are in the history at
[`85a2f29688`](https://github.com/ngocdha/Skel/tree/85a2f29688/.github/upstream).
