# Where Skel stands

What has been checked, on which machines and with which models, and what is planned. The
[project page](../../README.md#status) has the short version, the [guide](README.md) says how to
use Skel, and the [design decisions](decisions.md) have the reasons.

## Qualification

**Phases 4 and 6 are complete.** Skel checks the saved
[route and tool policy](README.md#resume-safely) before replaying
a thread. Persistent runs [record tool calls and results](sessions.md#after-an-interrupted-command)
and stop on resume if a result is missing. Device and hosted Chat Completions
passed [local fixtures](../../scripts/verify_skel_chat.py) for streamed tool calls,
verified edits and session replay. Both device APIs completed a
[live Nanbeige repair and cold resume](device-nanbeige.md),
including three repeats under build pressure. [Qwen3.5-4B](device-qwen.md),
now the default local test model, passed the same trial on both APIs.
No run wrote outside its permission policy. With write access, a small model given a loose read
request sometimes edited the checkout. Use [`--read-only`](exec.md#read-only) for
inspection. Hosted Chat remains unverified against a live provider.
On 31 December 2026 Qwen3-4B on llama.cpp made a one-line repair on Linux in all three tries over
Chat, which by then returned its thinking, and in two of three over Responses.
The opt-in [Claude Code profile](claude-code.md#use-claude-code)
passed live Haiku Medium repairs in terminal and batch modes on macOS arm64.
It was rebuilt since and is experimental, with offline checks and one live Sonnet
repair on Linux. Skel focuses on DeepSeek and a local model.

## Routes and models

Skel has a small [terminal interface](README.md#use-the-terminal-interface)
of its own, a [desktop window](desktop.md) on Linux and macOS, and runs Codex Core through
`ThreadManager`. The same engine handles the turn loop, shell commands,
patch verification, sandbox, approvals and session history across providers.
Commands can run here or [on another machine](routes.md#run-commands-on-another-machine).

- **Routing.** A profile selects the model, protocol and destination. Skel
  validates the endpoint and credential source before inference. Device
  Responses sends full history directly to a loopback server and compacts
  locally. On macOS, [network checks](device-nanbeige.md#device-network-checks)
  found no other connections through an outage and resume.
- **One hosted model.** Skel is tuned and measured on DeepSeek V4.1 Flash,
  the model its hosted release route serves. The goal is lower cost per
  verified repair or more verified repairs per hour while preserving
  correctness. Results are not claimed for other models. For long tasks the
  context is [managed by the model](context.md#model-chosen-checkpoints), by
  default since 25 December 2026. The model sees how full its window is and chooses when to
  replace old working context with its own summary. The runtime validates
  each replacement and restores it after restart.
- **Skills.** Those that you [approve](skills.md) are built and pass offline. No model has used one
  live, and whether they help [is not measured](testing.md#do-skills-help). They are off by default.
- **Local models.** Compatibility means completing a verified edit, handling
  interruption and resuming safely within the device’s memory budget. The
  [Apple Silicon comparison](baseline/nanbeige.md) demonstrates
  a repair and restart on one setup. It establishes no speed advantage.
  Two models have passed on llama.cpp. On native Linux, a third has passed
  only a [read test](studio.md#read-test-on-linux) through Unsloth
  Studio. Ollama and LM Studio are untested.

## What is next

The [plan](../skel-plan.md): a release that the Harness Leaderboard can run. The phases that this page
listed until 31 December 2026 are dropped. The prompt, the [four tools](minimal-tools-research.md) and the
[context managed by the model](context.md) are the defaults, and no benchmark has compared them with
stock Codex. So nothing here claims that Skel is faster or cheaper.

Three [Stateright](https://github.com/stateright/stateright) models are part of the tests. Within a small
bound, the first tries every order of tool calls, crashes, resumes and checkpoints against the real
journal check. The second does the same for the terminal interface, and the third for the conversation
with Claude Code.
