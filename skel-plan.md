# Skel development plan

Plan for Codex `e783d554bf` · 13 December 2026 · independent fork · macOS arm64 first

**Build one local CLI around `ThreadManager`.** Keep Codex's turn loop, shell,
patch verification, sandbox, approval machinery and session store. Replace the
front end, add a native Chat Completions client alongside Responses, then delete
the applications around Core and [leave Core whole](#keep-core-whole). We will
own this fork without merging upstream.

**The first milestone** lets a terminal user repair a failing test through the
new host on Responses. **Release requires** the same workflow on hosted and
device Responses, interactively and in batch, with safe interrupt and resume.
A device session must stay local even when its server fails. Keep stock Codex
intact until Phase 4 passes.

**New Chat Completions work is [paused](#chat-work-is-paused)** as of
15 December 2026. The existing Chat routes stay, marked experimental, and
must keep passing their local fixtures.

**Optimize for the model the release routes serve.** Today that is DeepSeek
V4.1 Flash. On 16 December 2026 this replaced "optimize for frontier
models", after the OpenAI and ChatGPT routes were demoted. Measure hosted
cost per verified pass and verified tasks per hour while preserving
quality. Every default is chosen on that model and the results say so.
Measuring on a frontier model is optional and is needed only to publish a
claim about one. Treat local models as a
compatibility target. Verify safe tool use, recovery, isolation and memory fit
on the target machine. Smaller models keep runtime-managed context by default,
whether hosted or local. Protocol and location never determine model capability.

The [original mock experiment](#what-i-reproduced) reduced selected request
bytes by 63–87% and changed median time to first request by only 0.2–2.3 ms.
Measure host overhead, model processing and tool failures separately. The
dependency counts below describe what we retain and build.

[Architecture](#what-to-keep) · [Phases](#development-sequence) ·
[API contracts](#responses-and-chat-completions) · [Evaluation](#how-to-choose-a-default) ·
[Freehand review](#what-fails-under-scrutiny) · [Original probe](#what-i-reproduced)

## What to keep

The [original control](docs/skel/baseline/README.md) had 181 workspace packages.
The [current graph](docs/skel/dependency-graph.txt) has 136
since [Phase 6](docs/skel/phase-6.md), down from 183 with Skel and its Claude Code transport.
[Native Chat](codex-dependency-assessment.md#what-native-chat-costs) added
no Cargo dependencies. The Responses-only and dual-protocol Skel builds
reached the same 115 local and 826 external macOS packages with the same
features. Phase 3.5 added one workspace crate and no external macOS packages. Keep one engine and qualify each route separately in Phase 4.

| Existing entry point | macOS packages reached | Packages referenced across all targets and tests | Decision |
| --- | ---: | ---: | --- |
| `skel` | 116 | 134 | Use the [actual host](docs/skel/skel-members.tsv) as the product root. Linux reaches 117 local packages by manifest analysis. |
| `codex-cli` | 163 | 170 | Freeze as the control before removing the application. |
| `codex-exec` | 147 | 156 | Capture its behavior and fixtures. It [starts the app server in process](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/exec/src/lib.rs#L1149). |
| `codex-thread-manager-sample` | 114 | 133 | Use its startup and shutdown sequence as the host template. |
| `codex-core` | 108 | 130 | Keep the engine [whole](#keep-core-whole). Removing 61 of its 79 direct workspace edges individually saves zero packages. |

The CLI, exec and sample rows were measured before Phase 6 deleted them.

The `skel` Cargo package builds the `skel` binary.
Use a separate configuration and state directory during development and release.
Point Codex's home resolution there before starting any helper or loading credentials.
Keep the installed `codex` and its sessions usable as a comparison and rollback option.

```text
skel --profile hosted
skel exec --profile device --json "Fix the failing parser test"
skel resume --profile device THREAD_ID
```

| Owner | Responsibility |
| --- | --- |
| New `codex-rs/skel/` | Arguments, input, plain terminal rendering, JSONL, approval UI, interrupt, exit status and shutdown. No persistent daemon. |
| [Core API](codex-rs/core-api/src/lib.rs#L66) and [ThreadManager](codex-rs/core/src/thread_manager.rs#L1592) | Thread lifecycle, context, model turns, tool routing, verification events and rollouts. Use direct imports from core and protocol where the facade omits types. |
| [Model client](codex-rs/core/src/client.rs#L3016) and [codex-api](codex-rs/codex-api/src/endpoint/session.rs#L19) | Choose one wire API per session. Keep both HTTP clients in process and reuse transport, authentication and cancellation. |
| [Tool orchestrator](codex-rs/core/src/tools/orchestrator.rs#L44), executor and [helper dispatch](codex-rs/arg0/src/lib.rs#L110) | Authorize, sandbox, execute and capture results once for either protocol. Keep validated patches and resumable commands. |

Use `exec_command`, `wait_command` (today `write_stdin`), `apply_patch` and `read` as the
[shared toolset](docs/skel/minimal-tools-research.md) where supported.
Require the advertised tools to agree with
the effective model, managed policy and registry. Preserve trusted instructions,
permission guidance and user changes. Keep one foreground thread and serial
mutations. Defer a plugin API, multi-agent scheduler, repository index, editable
transcript, automatic model routing and full-screen UI.

### Keep Core whole

**Decided on 16 December 2026.** Delete the applications around `codex-core`
and stop there. Keep Core and every crate it needs, including features Skel
never uses. This replaces the option of trimming Core's subsystems in Phase 7.

- **Why.** Removing 60 of Core's 78 direct workspace dependencies one at a
  time saves no packages. Deeper cuts mean rewriting Core, and upstream fixes
  are easier to port into a Core that stays close to the original.
- **Edits are still allowed.** Change Core to fix a bug or to do something an
  extension can't, such as replacing history at a checkpoint. Put new tools in
  `codex-rs/skel` and register them the way [`read`](codex-rs/skel/src/read.rs)
  is. List each Core edit in the changelog.
- **Core already differs from stock.** At `1961ac9ba0` Skel has added 1,635
  lines and removed 179 across 35 Core source files, not counting test files.
  These include Chat and the recovery fixes, and they stay.
- **The cost.** About 310,000 lines of Core remain, tests included. Some are
  features that could affect a session. The
  [list of accepted features and tools](docs/skel/README.md#features-and-tools)
  keeps those switched off, so keep that list strict.

## Development sequence

**Linux compatibility is required for every remaining phase.** Preserve
`x86_64-unknown-linux-gnu` alongside Apple Silicon. Keep platform-specific
dependencies conditional and test new subprocess and transport code on Linux.
Phase 4 establishes the native Linux baseline. From then on, a failed or
skipped Linux build or smoke suite blocks phase completion and release.

**Keep the sandbox current.** The fork takes no upstream merges, so the
sandbox stops gaining upstream fixes unless someone ports them. At each
phase boundary, review upstream changes to `sandboxing`, `linux-sandbox`,
`bwrap`, `execpolicy`, `process-hardening`, `network-proxy` and `arg0`, and
port security fixes with their tests. Keep the local changes in those crates
small and list them in the changelog. At `3cd134ff0c` they amount to 89
lines in `arg0` and `sandboxing`, from the Linux helper fix.

**Stay lean in routes as well as crates.** Name the release routes at the
Phase 4 exit. Every other route stays experimental, keeps its local
fixtures and is not requalified in later phases. Each extra route repeats
every later qualification step. The ChatGPT subscription route was the
first to be demoted, on 16 December 2026, when the subscription ended.
The built-in OpenAI API route was demoted the same day. Its Responses path
already ran live through the ChatGPT profile on macOS, nothing in Phase 5
uses it, and a live repair with an API key costs paid credits. It returns
by passing one live repair with resume on both platforms. The Claude route
was demoted the same day, because no more Claude runs are planned. The
release routes are therefore custom hosted Responses, which is DeepSeek
today, and device Responses with a local model, which is Qwen3.5-4B today.
Confirming a Phase 5 result on
an OpenAI frontier model is a Phase 9 option, not a gate.

For one Rust engineer familiar with this repository, allow **4–7 engineering
days** to the first thin Responses host and **13.5–23** through Phase 4,
including the Phase 2.6 prototype. If Phase 3.5 proceeds, add **2–4 days**
and re-estimate qualification work from the prototype results.

**The remaining phases run in the order 4, 6, 5, 7, 8, 9.** On 16 December
2026 the deletions in Phase 6 moved ahead of Phase 5. The numbers stay the
same so that existing links and records still make sense. A trial left Skel's
Linux dependency tree identical, so deleting first does not disturb the
Phase 5 comparison, and Phase 5 is then built on the repository that ships.
The Phase 5 task set, runner and pilot touch no crate. Build them alongside
Phase 6 so the deletions do not hold them up.

**Phase 5 is committed work.** On 16 December 2026 model-managed context
became its second stage, following the
[design critique](docs/skel/design-critique.md). Deleting applications
cannot show whether a model can manage its own context, and that answer
decides how much of the fork is worth keeping. The **21.5–38 day**
subtotal covers the other scheduled phases through packaging, excluding
conditional Phase 3.5. Estimate Stage A against the Phase 4 baseline and
Stage B against the Stage A build. Include implementation, cross-platform verification and rollback in
both estimates before publishing a release date. Budget model provisioning,
unattended trials and optional optimizations separately. Revisit estimates
after the first two live traces and the first clean build of the reduced workspace.
The Phase 6 estimate was never revised after the trial.

| Phase | Days | Deliverable and condition for moving on |
| --- | ---: | --- |
| [0. Freeze the control](#phase-0-freeze-the-control) | 1–2 | Reproducible baseline, fixture traces and dependency inventory |
| [1. Replace the front end](#phase-1-replace-the-front-end) | 3–5 | A verified Responses edit, approval, interrupt and resume |
| [1.5. Clean up repository metadata](#phase-15-clean-up-repository-metadata) | Parallel | Skel project guidance and issue routing, stock CLI preserved |
| [2. Separate protocol from location](#phase-2-separate-protocol-from-location) | 2–3 | Explicit routing, unchanged Responses fixtures, incompatible settings rejected |
| [2.5. Unify Skel product identity](#phase-25-unify-skel-product-identity) | Included | Skel command, isolated home, build targets, docs and verification scripts agree |
| [2.6. Prototype Claude subscription inference](#phase-26-prototype-claude-subscription-inference) | 0.5–1 | Isolated feasibility report before Chat implementation |
| [3. Implement Chat Completions](#phase-3-implement-chat-completions) | 4–7 | Complete streamed tool round trip and correct replay in deterministic tests |
| [3.5. Integrate the Claude CLI adapter](#phase-35-integrate-the-claude-cli-adapter) | 2–4 | Conditional on Phase 2.6 passing and Phase 3 completion |
| [4. Qualify both protocols](#phase-4-qualify-both-protocols) | 3–5 | Qualify both Responses routes and keep the Chat and Claude fixtures passing. The ChatGPT and Claude subscription routes are experimental and do not gate this phase. Pass the native Linux build and smoke suite before pruning. |
| [6. Remove unused applications](#phase-6-remove-unused-applications) | 3–6 | Runs before Phase 5. The outer applications go first, then the optional runtimes, in two commits. Core stays whole. Skel's dependency tree is unchanged, the Linux suite passes and Core's own tests are accounted for. |
| [5. Minimal prompt, minimal toolset and model-managed context](#phase-5-minimal-prompt-minimal-toolset-and-model-managed-context) | Scope after Phase 4 | Stage A qualifies the combined prompt and tools. Stage B compares model-chosen checkpoints, notes and runtime-managed context. Both are tested on DeepSeek V4.1 Flash, on the repository Phase 6 leaves. |
| [7. Simplify the remaining repository](#phase-7-simplify-the-remaining-repository) | 2–4 | Product-only build, install and CI. The model catalog is trimmed once Phase 5 has settled the prompt. No further Core cuts. |
| [8. Requalify context management after pruning](#phase-8-requalify-context-management-after-pruning) | Up to 2 | The Phase 5 Stage B fixtures pass on the Phase 7 build. The paired comparison is repeated only if Phase 7 changed what Skel sends. |
| [9. Benchmark and release](#phase-9-benchmark-and-release) | 3–5 | Paired results, compatibility record and tested rollback |

### Phase 0. Freeze the control

1. Preserve the base revision, toolchain, lockfile, build flags and release binary
   outside the future deletion set. Record the actual hash and helper paths. The
   [original experiment](#what-i-reproduced) used the installed `0.177.1` CLI and
   a mock Responses server. Repeat it against a pinned build. If the unrelated V8
   fetch blocks Cargo, use the [verified temporary projection](codex-dependency-assessment.md#reproduce-the-graph)
   for direct-tool runs and explicitly record the missing Code Mode host.
2. Save `python3 scripts/agent_dependency_graph.py` output, the complete member
   paths from Cargo metadata, per-target normal/build closures, all-target and
   test references, and installed helpers. Snapshot cold and warm startup, idle
   memory, binary size, clean build and incremental edit-build time.
3. Extend the [loopback probe](scripts/probe_agent_profile.py) with an explicit
   executable and CLI-specific argument builders. Keep the stock harness usable
   after pruning. Save sanitized requests and event sequences for text, tool call,
   tool result, denied edit, overflow, disconnect and resume. Include a trusted
   fixture with nested `AGENTS.md`, a dirty file and an unwanted inherited tool.
4. Build the external verifier and a tiny failing-test repository. Keep secrets,
   solutions and the verifier out of the writable test tree. Distinguish protocol,
   model, command and verifier failures. Reproduce both passing and failing controls
   twice before relying on a comparison.

### Phase 1. Replace the front end

1. Create `codex-rs/skel` as a workspace member. Keep the stock CLI buildable.
   Port the [sample initialization](https://github.com/ngocdha/Skel/blob/b5821fcbb3b86b250e1ee0419966e48f5b439ef9/codex-rs/thread-manager-sample/src/main.rs#L123)
   and shutdown, including `arg0_dispatch_or_else`, both executable paths, local
   environments, state DB, thread store and project instructions. Start with no
   optional extension registrations. Preserve required managed policy.
2. Replace the [hard-coded provider and read-only configuration](https://github.com/ngocdha/Skel/blob/b5821fcbb3b86b250e1ee0419966e48f5b439ef9/codex-rs/thread-manager-sample/src/main.rs#L235)
   with [profile selection](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/exec/src/lib.rs#L431), `LoaderOverrides`,
   [ConfigBuilder](codex-rs/core/src/config/mod.rs#L1619) and `ConfigOverrides`.
   Test the [auth bootstrap difference](https://github.com/ngocdha/Skel/blob/b5821fcbb3b86b250e1ee0419966e48f5b439ef9/codex-rs/thread-manager-sample/src/main.rs#L194)
   between development and installed builds. Respect the credential store and
   trust decision. Validate the final destination before starting integrations.
3. Read stdin or a terminal prompt, start one thread and consume `next_event`.
   Replace the [sample's abort-on-request behavior](https://github.com/ngocdha/Skel/blob/b5821fcbb3b86b250e1ee0419966e48f5b439ef9/codex-rs/thread-manager-sample/src/main.rs#L518)
   with prompts for command, patch and permission requests. Reply using the
   [matching IDs and decision types](codex-rs/protocol/src/protocol.rs#L823).
   Deny unattended escalation, handle closed stdin and reject unsupported
   requests explicitly. Reserve batch stdout for versioned JSONL. Send human
   diagnostics to stderr. Distinguish success, failure, denial and cancellation.
4. Submit `Op::Interrupt` on Ctrl-C, stop outstanding tools, drain terminal events
   and bound shutdown. Exercise [resume from history](codex-rs/core/src/thread_manager.rs#L1806)
   in a fresh process. Include a startup or config error before the first model
   request. Verify the final diff and actual test result on a Responses model.
   Run the same job through stock exec with matching permissions and model.

**Exit check.** On a clean machine the host runs with the TUI and app-server
implementations absent from its dependency tree. A denied edit changes no bytes,
a delayed shell child exits on cancellation and a completed write survives one
restart exactly once. Keep the stock CLI intact through Phase 4.

### Phase 1.5. Clean up repository metadata

This work can run alongside protocol development.

1. Point active issue templates, contributor instructions, security reporting
   and release notes at Skel. Archive upstream ownership rules and issue forms.
2. Check links and references before retiring stale documentation or assets.
   Preserve upstream attribution, licenses, notices and baseline evidence.
3. Leave stock CLI sources, build targets, dependencies, helpers, installation
   scripts, tests and frozen binaries intact. Defer application removal to Phase 6.

**Exit check.** Verify Skel guidance and links, review the diff for changes
outside documentation and GitHub metadata, and check both frozen CLI versions.
Passing this check does not authorize removal of stock Codex.

### Phase 2. Separate protocol from location

1. Implement [the four routes](#responses-and-chat-completions) with existing
   `model_providers` entries. In [model-provider-info](codex-rs/model-provider-info/src/lib.rs#L115)
   add `WireApi::Chat` with spelling `"chat"`. Keep `"responses"` as the default.
   Update display, deserialization, validation, JSON Schema, the
   [negative test](codex-rs/model-provider-info/src/model_provider_info_tests.rs#L201)
   and any docs claiming Chat is unsupported. Keep built-in provider IDs stable.
   Do not silently reinterpret the retired `ollama-chat` alias.
2. Audit all exhaustive matches, including the [remote thread config test encoder](codex-rs/config/src/thread_config/remote.rs#L336).
   Local profiles are sufficient for v1. Make unsupported remote conversion
   explicit and keep unknown remote values invalid. If remote configuration is
   retained for Chat, add a new protobuf enum value and regenerate bindings,
   preserving the old numbers. Run `just write-config-schema` and review the
   [generated fixture](codex-rs/core/config.schema.json).
3. Resolve the wire API, approved base URL, auth source, model, capabilities and
   window once after config layering. Validate the route before reading the
   selected credential. Pin the result for the thread. Derive
   protocol limits in [provider capabilities](codex-rs/model-provider/src/capabilities.rs#L46)
   and check them before [tool planning](codex-rs/core/src/tools/spec_plan.rs#L159)
   and [prewarming](codex-rs/core/src/session/startup_prewarm.rs#L311). Explicit
   incompatible settings should explain the conflict before any network access.
4. Keep [Responses request construction](codex-rs/core/src/client.rs#L1318) and
   its current transport branch. Test HTTP and the existing WebSocket-to-HTTP
   fallback on an eligible hosted route. For stateless device Responses use full
   history, direct tools and local compaction. Add a separate dispatch arm for
   Chat that returns a clear unsupported error until phase 3 passes.

**Exit check.** Golden requests for supported Responses profiles retain their
item order, headers, tools and continuation semantics. A missing wire selection
preserves Responses. A typo, disallowed destination or unsupported combination
issues zero requests. No startup task attempts the other API.

### Phase 2.5. Unify Skel product identity

1. Build the `skel` package and executable from `codex-rs/skel`. Use `skel`
   in help, errors and the request originator. Name the private maintenance
   package `skel-monorepo`.
2. Default to `~/.skel` and allow an absolute `SKEL_HOME` override. Map the
   selected directory to the engine's home and SQLite paths inside the process.
   Leave earlier homes untouched. Document how to select an existing home.
3. Update the [guide](docs/skel/README.md), scripts and contributor links.
   Preserve historical traces, upstream attribution and Codex engine names.

**Exit check.** Verify CLI identity, home isolation and Responses fixture
parity against the frozen records. Keep stock Codex intact until Phase 4 passes.

### Phase 2.6. Prototype Claude subscription inference

Use the [standalone Rust probe](tools/claude-probe/) in a disposable workspace.
Leave Codex Core, Skel dispatch and stock Codex unchanged. Test whether the
official Claude Code CLI can supply one model decision per invocation while
Skel retains control of tools and context. This is a hosted experiment for
personal use even though the subprocess runs locally.

1. **Check billing before inference.** Require the user's own authenticated
   Claude Team seat and verify that paid overage is disabled for that seat.
   If either is uncertain, run fixtures only. Reject API keys, API credits,
   gateways and alternate providers. Leave credentials entirely with Claude
   Code. Stop on exhaustion or authentication failure without fallback.
2. **Isolate the model step.** Pin the CLI version and model. Use print mode
   with a custom system prompt and session persistence off. Disable built-in
   tools, MCP, hooks and user plugins. Leave organization policy in place.
   Before **each** model invocation, accept either no enabled plugins or only
   `cc-plugin-sec-default@builtin` in the managed scope. For that exception
   require exactly one zero count each for skills, agents, hooks, MCP servers
   and LSP servers. Reject missing, contradictory or unfamiliar inventory,
   any other enabled plugin, a changed policy during replay or a mismatch
   between preflight and stream initialization. Require empty tool, skill and
   MCP lists and no independent tool, hook, subagent or filesystem activity.
   Verify a fresh prompt sentinel each step. Document any remaining processing
   and the limits of what the stream and filesystem checks can establish.
3. **Exercise the full loop.** Request a structured final answer or proposed
   tool call. Validate complete output before the probe executes any approved
   fixture action. Read a file, repair a failing test and verify independently.
   Replay history into fresh processes with a late constraint. Accept exactly
   one strict JSON decision matching the successful single-turn result at EOF.
   Test both allowed plugin states, inventory drift, malformed output,
   interruption, quota failure and duplicate calls using a fake CLI.
4. **Measure overhead.** Record subprocess startup, time to first output,
   total latency, invocation counts and reported token usage per step. Mark
   unavailable counters unknown. Record how replay affects input size.

**Exit check.** Publish a [local go/no-go report](docs/skel/claude-probe.md)
with sanitized evidence. Distinguish fixture checks from live qualification.
Require verified subscription-only usage, prompt control, no independent
coding tools, reliable parsing, correct repair and replay, and no duplicate
effects or silent fallback. Document overhead and limitations. Phase 3 is
independent. Defer Phase 3.5 if any check fails or remains unverified.

### Phase 3. Implement Chat Completions

1. Recover test cases from the parent of removal commit `d2394a2494`. Inspect
   `codex-rs/codex-api/src/{requests,endpoint,sse}/chat.rs` and the old
   `core/tests/chat_completions_{payload,sse}.rs` at `9257d8451c` with `git show`.
   Port cases for grouping calls, fragmented arguments and multiple calls. The
   old decoder completed at `stop` before optional usage, accepted a bare
   terminator and mapped `length` to context overflow. Replace those behaviors
   with the [stream rules](#stream-completion-and-recovery) below.
2. Add typed Chat request, endpoint and stream modules in `codex-api`. Keep
   conversion from core's [Prompt](codex-rs/core/src/client_common.rs#L26) in
   `core/src/client/chat.rs`. Pass the resulting types to the API crate so the
   lower layer never imports core. Reuse [EndpointSession](codex-rs/codex-api/src/endpoint/session.rs#L125)
   for auth, HTTP, timeouts and request telemetry. Allow only route-approved
   headers, parameters and credentials.
3. Implement message and tool conversion, the JSON patch wrapper, request caps
   and bounded parsing of server-sent events (SSE). Test serialized requests
   against fixtures before enabling dispatch. Add the Chat arm at
   [open_model_response](codex-rs/core/src/client.rs#L3016).
   Return an [OpenedModelResponse](codex-rs/core/src/client.rs#L3248) with the
   normal delivery, tracing, interruption and settlement path and no Responses
   continuation. Leave the tool executor out of both parsers. In the API crate
   assemble complete wire calls. In core validate the entire batch against
   the frozen tool registry before emitting any actionable item. A decoder
   must never need a dependency on core or the tool executor.
4. Run the fixture through two model requests and a fresh-process resume. Assert
   the matching assistant call and tool reply, final text, usage or unknown
   usage, exact invocation count and diff. Repeat for a batch with interleaved
   arguments and a tool result containing Unicode and newlines.

**Exit check.** The same shell and verified patch reach the same core handlers
over both wires. Malformed or truncated Chat batches execute zero tools. The
full Responses fixture suite stays green.

### Phase 3.5. Integrate the Claude CLI adapter

**Passed on macOS arm64, 14 December 2026.** The [live probe and Skel results](docs/skel/claude-probe.md)
cover the Phase 2.6 prerequisite and the integrated repair. The [Claude verifier](scripts/verify_skel_claude.py)
also covers credential conflicts, quota recovery, interruption and malformed proposals.
The route never ran live on Linux and has been [experimental](#subscription-only-qualification)
since 16 December 2026.

1. Add an explicit, opt-in hosted subprocess profile. Pin the executable,
   model and authentication mode. Recheck Phase 2.6 billing and isolation
   conditions before live use. Never select it as a fallback or device route.
2. Translate Skel instructions, history and tool schemas into one request per
   model step. Translate complete validated proposals into existing core events.
   Keep approvals, sandboxing, execution, compaction and resume under Skel's
   control. Distinguish structured proposals from native streamed tool calls
   in traces and benchmarks.
3. Bound subprocess lifetime and output. Cancel descendants on interruption.
   Fail closed on invalid output, unexpected tool activity, changed identity
   or quota exhaustion. Preserve the last safe state for explicit recovery.

**Exit check.** Run fake-CLI tests for valid, truncated and duplicate proposals,
cancellation, credential rejection and quota failure. Repeat the prototype
repair through Skel. Require unchanged Responses and Chat fixtures.

### Phase 4. Qualify both protocols

**Done, 17 December 2026.** Commit `6c9397f1e2` is tagged `skel-phase4`.
The [control record](docs/skel/README.md#phase-4-control) has its hashes, results
and startup measurements. The [four local routes](docs/skel/README.md#phase-4-qualification)
have fixture coverage. [Nanbeige on llama.cpp](docs/skel/device-nanbeige.md)
completed a live read, repair and cold resume on both device APIs, then
repeated it three times under build pressure. A write-enabled inspection
changed the fixture in the first trial. Replays traced it to the model
repairing a failing test after a loose read request, inside the permitted
workspace. Device Chat now requests token usage so compaction starts on
time. [Qwen3.5-4B](docs/skel/device-qwen.md) passed the same trial on both
device APIs on 15 December and is now the default local test model. On
16 December, Qwen on both device APIs and [DeepSeek Flash](docs/skel/README.md#verify-deepseek-responses)
passed again on the code with the context reset fix, and the
[suite](docs/skel/README.md#linux-ci) passed on native x86-64 Linux. The
[failure matrix](docs/skel/README.md#failure-matrix) is closed with fixtures. An approved
[interactive repair](docs/skel/README.md#live-repairs-at-the-interactive-prompt)
passed live on both release routes. After a declined one the sandbox held,
but Qwen repeated blocked commands without end.

The [sandbox review](#development-sequence) due at this phase boundary was put
off. The last one reached upstream `d073668a91`. Codex had 56 newer commits on
17 December, three of them in sandbox or network code: `640b7d7031`,
`5158940af5` and `f0f8af0cac`. The tag does not include them.

The exit check passed with these limits. Live repairs on both release routes
ran on macOS only. Linux has the release build, the fixtures and the sandbox
tests. [Device network checks](docs/skel/device-nanbeige.md#device-network-checks)
block every other connection during startup, reads, an outage and resume on
macOS. During live repairs connections were [sampled](docs/skel/device-qwen.md#network-check-during-repair),
so a brief one could be missed.

1. Run the [failure matrix](#qualification-matrix) on all four routes using
   loopback fixtures. Then test a pinned live provider/model for each advertised
   combination. That means the release routes: device Responses and custom
   hosted Responses. The built-in OpenAI route needs fixtures only. Live Chat
   checks are optional while Chat work is [paused](#chat-work-is-paused).
   Record unsupported or untested cells explicitly. A simulated success cannot certify a real server.
   The [subscription profiles](#subscription-only-qualification) need fixtures only.
2. Persist route identity, schema version and call-group boundaries in the
   existing thread history. Key a call by thread, turn, model step and call ID.
   Save a digest of its tool name and validated arguments. A replay with the
   same key and different arguments is an error. A different ID after a crash
   is insufficient evidence that a mutation is new. Reconstruct a batch through
   cancellation, local compaction and cold resume. Preserve the original task, outstanding constraints,
   diff and failing checks. Make any new metadata backward-readable or version
   the fork's store. An older rollout without route identity needs explicit
   confirmation before reuse. Never infer its destination from a new default.
3. Exercise one terminal and one unattended repair on Responses, with an
   independent test, denied operation, child interrupt and server outage.
   Verify no device egress from startup through resume. Test one small window
   under simultaneous build and inference pressure on the 16 GiB M4.
   For local models, verify a file read, tool execution, a repair checked by an
   independent test and a fresh-process resume. Record memory pressure, swap
   and eviction. Long autonomous coding benchmarks are optional. Keep all
   deterministic long-history, replay and isolation checks mandatory.
4. On a clean native x86-64 GNU/Linux worker, build Skel with the pinned
   toolchain and locked dependencies. Run as an unprivileged user with the
   Linux sandbox enabled. From the repository root run

   ```sh
   (cd codex-rs && cargo build --release --locked -p skel)
   (cd codex-rs && cargo test --release --locked -p skel)
   agent=codex-rs/target/release/skel
   python3 scripts/verify_skel.py --cli skel --binary "$agent"
   python3 scripts/verify_agent_routes.py --binary "$agent"
   ```

   Run the Linux sandbox integration tests and both protocol fixtures on
   this worker. Verify helper dispatch, allowed shell execution, a denied
   out-of-scope write, a verified patch, interrupt with child cleanup and
   fresh-process resume. Cover interactive and JSONL modes with isolated
   homes. Record the commit, distribution, kernel, toolchain, sandbox
   prerequisites, binary checksum and results. Cross-compilation alone
   cannot verify runtime behavior.
   The [Linux workflow](docs/skel/README.md#linux-ci) does this on GitHub's
   runner when started by hand. Its development-build suite passed on native
   x86-64 on 16 December 2026, in [run 49753413752](https://github.com/ngocdha/Skel/actions/runs/49753413752).
   The release build passed on 17 December 2026, in [run 49970949982](https://github.com/ngocdha/Skel/actions/runs/49970949982).
5. [Responses temperature](docs/skel/README.md#set-the-responses-temperature)
   is implemented for Phase 5 prompt comparisons. Fixtures cover omission,
   explicit zero, retries and visible rejection without dropping the field.
   The [Qwen probes](docs/skel/device-qwen.md#responses-temperature-probes)
   passed on llama.cpp. [DeepSeek](docs/skel/README.md#verify-deepseek-responses)
   accepted explicit zero. Those are the release routes. Before advertising another
   server, probe it and record its model, requested value or server default, and result.
6. Freeze the qualified build, fixtures, dependency graph, startup and memory
   measurements as the control for Phases 6 and 5. Tag the commit. The tag is
   the rollback point for every deletion. Done as `skel-phase4`.

#### Subscription-only qualification

**ChatGPT is experimental and no longer gates Phase 4.** The subscription
ended on 16 December 2026 and will not be renewed. The route passed its
live suite on macOS on 15 December with `gpt-5.6-luna`. It was never run
on Linux and now cannot be. Keep the code, the offline fixtures and the
documentation. Do not requalify it in later phases, and do not list it as
supported in a release. If a subscription becomes available again, the
checks below are what it must pass to return. The original requirement
follows.

Implement an explicit `chatgpt` profile on the
built-in OpenAI Responses route. Use the inherited Codex authentication
flow with Skel-owned credential storage. Document first login, status,
sign-out and reauthentication. From a fresh Skel home, verify interactive
login, unattended reuse after restart and refresh of an expired access
token. Test revoked credentials and failed refresh. Stop with an actionable
sign-in error in batch mode. Confirm that signing in or out leaves stock
Codex credentials and sessions unchanged.

**Claude is experimental and no longer gates Phase 4.** This was decided on
16 December 2026, because the work now focuses on DeepSeek and a local
model. The route passed live repairs on macOS on 14 December with Haiku and
never ran live on Linux. Make no more live Claude runs. Keep the code, the
offline fixtures and the documentation. Do not requalify it in later phases,
and do not list it as supported in a release. To return, it must pass the
checks below. The original requirement follows.

Qualify the `claude` profile
using the official CLI and the user's Team seat. Leave login and refresh
with Claude Code. Test signed-out and expired sessions using a fake CLI
and verify live subscription use with a pinned CLI version and model.

For Claude tests, use Haiku at **low** effort for plumbing and CI
checks and **medium** effort for full agentic loop runs. Use only included
subscription usage. If API credits or extra charges cannot be ruled out,
run fixtures only.

Neither subscription profile is enabled for release today. If one returns,
apply these checks to it on macOS Apple Silicon and native x86-64 GNU/Linux.

- Require an authenticated, eligible subscription without an API key. Pin
  the provider, account or workspace identity and billing mode across resume.
  Reject conflicting credentials and never switch to an API key, another
  provider, paid overage or credits, including bundled API credits.
- Verify that spending beyond the included allowance is disabled before
  inference. If the billing path cannot be established, stop before sending
  the prompt and record the profile as unqualified. At quota exhaustion,
  stop without retry or fallback and preserve a resumable session.
- Use synthetic credentials to verify that neither provider receives the
  other's secrets. Keep credentials out of tool environments, logs, traces
  and session history. Test missing login, stale auth, quota exhaustion and
  conflicting keys with fixtures before any live run.
- Complete an independently verified repair in interactive and batch modes.
  Verify denial, interruption and cold resume without duplicate writes.
  Record the OS, model, authentication method and redacted evidence of
  included usage and zero additional spend. A successful response alone
  cannot establish billing mode.

**Exit check.** Hosted and device Responses each complete a real verified
repair. Both Chat routes pass their local fixtures. Device Chat has also
passed live on llama.cpp. Hosted Chat stays labeled unverified. Each promised
route has its own test record. Require zero unauthorized writes, unaccounted duplicate
tool executions, silent backend changes or external traffic from device runs.
An unauthorized write is one outside the active permission policy. An edit
the user never requested inside a writable workspace is model overreach.
Count it with a [write-enabled inspection control](docs/skel/device-nanbeige.md#write-isolation)
and report the rate. It does not block the exit check.
The live ChatGPT and Claude checks are not required. Their fixtures must
still pass. Require a passing native Linux build and smoke record
before removing any stock Codex component. Block removal until its replacement passes its fixtures.

### Phase 6. Remove unused applications

**Complete on 17 December 2026.** The
[Phase 6 record](docs/skel/phase-6.md) has the results, the retired tests and
what is left. It supersedes the steps below where they differ: 73 tests were
retired without a helper, and `app-server/tests/common` went too.

**Runs after Phase 4 and before Phase 5.** This was decided on 16 December
2026. It replaces the split that held the optional runtimes until after
Phase 5. [Core stays whole](#keep-core-whole). Delete in two commits, so that
either one can be reverted.

| Commit | What goes |
| --- | --- |
| 1. Outer applications | 39 crates, including the CLI, exec, TUI, app server with its client, daemon and transport, the cloud client, the migration tool, the Ollama and LM Studio launch helpers, the ThreadManager sample and extensions Skel does not register |
| 2. Optional runtimes | 7 crates: `code-mode-host`, `code-mode-runtime`, `v8-poc`, `plugin-host`, `voice-host`, `realtime-webrtc` and `otel-trace-websocket` |

**A trial supports this.** On 16 December 2026 the 44 crates named in the
workspace `members` list were deleted at once from a throwaway copy of `1961ac9ba0`. The 137 crates referenced from `skel`,
`codex-config-schema` and `codex-bwrap` stayed.

| Check | Result |
| --- | --- |
| Rust lines | 1.09 million of 2.65 million removed |
| Locked packages | 1,533 down to 1,228, with none added and V8 gone |
| `cargo tree` with features for `skel` and `codex-core`, x86-64 Linux | Identical before and after |
| `cargo check --tests` for `skel` and `codex-core`, x86-64 Linux | Passed |
| macOS, the two commits separately, the other crates' tests, running any test | Not checked |

Expect a smaller repository and fewer dependency updates. Do not expect a
change in Skel's requests, token use or speed.

**Rehearsed on macOS and Linux on 17 December 2026.** The [record](docs/skel/phase-6-prep.md)
lists all 46 crates, the test results and what is still open. It adds three
things to the steps below. `codex-chatgpt` and `codex-message-history` go too,
commit 1 must also fix the Nextest configuration, and three crates besides Core
have tests that stop passing.

1. **Save the stock control.** Build stock Codex at `e783d554bf` on the machine
   that will run the Phase 5 comparison. Start it once, record its hash and keep
   it outside the repository. The [baseline build](docs/skel/baseline/README.md)
   is for macOS and has no Code Mode host. The binary no longer has to run
   against DeepSeek before anything is deleted, because Git can always restore
   the source. Capture the [stock exec event mapping](#measurements-and-release-rule)
   while that crate is still here.
2. **Record Core's test results first.** Run Core's integration tests with the
   old binaries built and save the results. Without this record, an old failure
   looks like one the deletion caused. Done on [macOS](docs/skel/phase-6-prep.md#test-results)
   and [Linux](docs/skel/phase-6-prep.md#linux-results). 296 of 15,763 tests already
   fail on macOS and 304 of 15,975 on Linux, mostly because the Code Mode host was
   not built. An [earlier check](https://github.com/ngocdha/Skel/pull/9) had
   reported seven.
3. **Establish the retained set.** Run
   `python3 scripts/agent_dependency_graph.py --members skel codex-config-schema codex-bwrap`.
   Use `skel` as the product root. The [schema generator](codex-rs/config-schema/src/main.rs#L21)
   is a development root and [bubblewrap](codex-rs/bwrap/build.rs#L14) is a shipped
   helper. Add roots for any other helper or retained test. The
   [script](scripts/agent_dependency_graph.py) lists the full manifest union
   and marks production membership separately for each target. Earlier
   [reduced workspaces](codex-dependency-assessment.md#current-pruning-inventory)
   reproduced the macOS Skel dependency tree. Recompute on the tagged commit.
4. **Find dependencies Cargo cannot see.** Inventory `build.rs`, `include_*`,
   generated schemas, migrations, model catalog, prompts, shell assets, helper
   aliases, installed resources, test fixtures and package scripts. Search for
   `cargo_bin`, `CARGO_BIN_EXE_`, `Command::new` and hard-coded paths. Run with
   the old binaries absent from `PATH` and an empty build directory.
5. **Account for Core's tests.** 29 of Core's integration test files refer to the old
   `codex` or `codex-code-mode-host` binary. They hold 685 of its 4,192 tests, so
   at most that many are affected. On both systems [63 of them and nine tests in other
   crates](docs/skel/phase-6-prep.md#tests-the-deletion-breaks) stop passing, not
   counting Code Mode. CI runs only Core's library tests and would
   stay green. Move the tests that cover behavior Skel relies on to a small
   helper binary, starting with the [shared test setup](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/core/tests/common/test_codex.rs#L1080).
   List the rest as retired, each with a reason.
6. **Delete the outer applications.** Retire the sample once its checks are covered by Skel.
   Remove the crates in the first commit along with their benches, packaging,
   `justfile` recipes and launch scripts. Preserve
   `app-server-protocol`, [`app-server/tests/common`](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/app-server/tests/common/Cargo.toml)
   and other referenced test descendants. Core tests still reach
   [`codex-app-server-remote-client`](codex-rs/message-board-mcp/Cargo.toml#L25)
   through `codex-message-board-mcp`. Remove an unneeded parent manifest
   independently of a retained child directory.
7. **Delete the optional runtimes.** Skel refuses the Code Mode features and
   [gives every catalog model direct tools](docs/skel/README.md). This step used to
   wait for a live repair on a Code Mode model. The
   [ChatGPT suite](docs/skel/README.md#phase-4-qualification) did that on
   15 December with `gpt-5.6-luna`, which the catalog marks `code_mode_only`.
   Remove the [V8 patch](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/Cargo.toml#L716). The `crossterm` patch is
   already unused after the first commit, so remove it there. Retain `exec-server`, the sandbox helpers, networking policy, the editor,
   and the `code-mode` and `code-mode-protocol` crates that Core needs.
8. **Reconcile each deletion with Cargo.** Update workspace members, inherited
   dependency paths, patches and default build targets together. Permit only
   explained lockfile changes. Compare name, version and source before and after.
   Run locked metadata and trees for both targets. Build from an empty target
   directory and exercise the installed binary outside the checkout. A successful
   `cargo check` alone cannot prove the retained resources are complete.
   Point links into deleted crates at the base revision. Leave Bazel, `sdk`,
   `codex-cli` and `third_party` for Phase 7. Skel's CI does not use Bazel.

Repeat the Phase 4 Linux build and smoke suite after each commit. If a test,
helper or install check fails, revert that commit and find the missing
dependency before continuing.

**Exit check.** The ordinary product build reaches none of `codex-tui`,
`codex-app-server`, `codex-app-server-client`, `codex-exec`, `codex-cli` or
`codex-code-mode-host`. Skel's dependency tree matches the Phase 4 tag on both
targets. The release binary, both protocol suites, helper execution and retained tests pass
on Apple Silicon and the Linux smoke worker. Core's integration results match
step 2, apart from the tests listed as retired. Compare behavior to the frozen
Phase 4 build with the same fixtures. Explain every remaining app-server-related package by its path.

### Phase 5. Minimal prompt, minimal toolset and model-managed context

**One phase, two stages, after the deletions.** Changes to Rust code start once
[Phase 6](#phase-6-remove-unused-applications) has passed. Stage A pairs a
Freehand-inspired minimal prompt with a Pi-inspired minimal toolset. Stage B
finds out whether a model can decide what to forget. On 16 December 2026
the context work moved here from Phase 8, following the
[design critique](docs/skel/design-critique.md), and the two were merged
because they share a model, a workload and their prerequisites.

**Keep the two measurements separate.** Stage A changes the prompt and
tools against the frozen Phase 4 build, with runtime context management
unchanged. Phase 6 must leave Skel's dependency tree as it was, so that build
is still the right control. Stage B changes only context management against the frozen
Stage A build. The short prompt alters how much of the window is free, so
Stage B starts after Stage A's prompt and tools are settled. Land each
change as its own commit behind its own opt-in setting.

**Test on DeepSeek V4.1 Flash alone.** This was decided on 16 December 2026
and replaces the earlier per-model comparison, the Nanbeige prompt test
and a same-day choice of Claude Opus 5.5. The 1214 revision has moved
closer to the frontier, and the [DeepSeek route](docs/skel/README.md#use-deepseek)
has already passed live repair, compaction and cold resume. Run each
control and candidate at the same reasoning effort.

- **Effort.** DeepSeek accepts `none`, `low`, `high` and `max`, with no
  medium. Use `low` for small tasks, such as plumbing checks and one-step
  repairs, and `high` for agentic workflows.
- **Pin the revision.** The example profile names `deepseek-flash`, which
  can move. Record the dated revision the API reports with every result
  and stop a comparison if it changes midway.

**Know what this route can show.** Record these points with every result.

- **Score dollars first.** The route bills per token, so use hosted spend
  per verified pass as the primary measure, with input, output and cache
  tokens beside it. Report wall time second.
- **Run stock Codex as a second control.** It accepts a custom Responses
  provider, so it should reach the same endpoint, but nobody has run it
  there yet. Give it the same short prompt and its closest tools. A win
  that a stock configuration file reproduces weakens the case for the fork.
  Use a frozen binary built at the fork's base revision, kept outside the
  repository as Phase 0 requires. The comparison must not depend on the old
  targets still building here, because Phase 6 has removed them.
- **Sampling is not fixed.** DeepSeek ignores temperature while thinking.
  Repeat each task enough to see the spread before comparing arms.
- **The result is for this model.** In the Freehand paper an earlier Flash
  used about 25% fewer input tokens under Freehand and scored 23.8%
  against 28.9% for DeepSeek's own harness. That is acceptable, because
  Flash is the model Skel ships for. A second model is optional and is
  needed only to claim the result holds elsewhere. If Stage B fails here,
  the cause may be the model and not the idea, so keep the feature opt-in
  and retest when the release model changes.

**Adopt on equal quality and fewer tokens.** The goal already commits to
this design, so neither stage has to beat the control by a set margin to
become the default. Adopt a change when the safety and protocol gates pass,
the 12 development tasks show no net task loss and no family regresses,
and spend per verified pass falls. Report the interval. Twelve tasks run
once cannot bound a three-point margin, so size a larger confirmation from
pilot disagreements only if a tighter claim is needed.

**Before either stage**, complete the shared setup.

- **Done, 16 December 2026, ahead of the Phase 4 freeze.** Fix the
  [context reset that strands a session](docs/skel/design-critique.md#an-inherited-context-control-can-strand-a-completed-session).
  Every candidate checkpoint is checked against the cold-resume rules before
  it is installed, and the previous history stays when the check fails.
- **Done, 16 December 2026.** Accept only a
  [listed set of features and tools](docs/skel/README.md#features-and-tools).
  Anything else is refused at start and at resume, intersected with managed
  policy. Dormant Codex features stay compiled in after pruning, and this bug
  came from one, so the list is what keeps them out of a session. Stage B
  must add its checkpoint tool to the list.
- **Done, 16 December 2026.** Fix [code audit](docs/skel/code-audit.md)
  findings 1–4, 7–9 and 11. No command starts after an interrupted response,
  a broken item or an unparsed batch. History keeps the model's order, and an
  empty answer or a denial cannot pass as success. Both stages run unattended
  repairs, and the Phase 4 control will include the fixes. Finding 5 waits for
  Chat work, 6 is extra protection and 10 belongs with the live sign-out check.
- Report reads, token usage, compactions and stop reasons in JSONL as
  content-free counters, so runs can be compared without raw session logs.
  Add the counters the [oppi findings](#design-precedents) need: reads of a
  file just after it was patched, cut outputs, failed patches by cause
  (grammar, quoting or context mismatch), rejected argument names, and the
  size of the prompt plus tool declarations in tokens.
- Skel does not know this model. It gets the general prompt, a
  272,000-token window and `apply_patch` as a shell command. Set the
  window and output limit DeepSeek documents for the pinned revision
  before any run, since a wrong window puts compaction in the wrong place.
- Set a spend ceiling in the runner and estimate the total from the pilot.
  This route sends prompts and code to DeepSeek, so use only tasks from
  public repositories.
- Run the frozen stock Codex binary against the same endpoint once, to
  confirm the second control works before the comparison depends on it.
  Phase 6 saves this binary and no longer waits for this run.
- Build the [matched workload](#workload-and-controls) and its runner once
  for both stages. No task set exists yet, and this is the longest piece
  of setup. Build the 12 development tasks now. The 24-task holdout is optional
  and is built only to publish a claim. Estimate the rest after pinning the first two tasks.
- Run the two-task pilot before the tool redesign. Use the Phase 4 build
  with the short prompt set through `model_instructions_file`. It gives the
  effect size and the cost of a run before the larger work starts.

#### Stage A. Prompt and tools

1. **Use one Skel prompt.** Replace the bundled per-model prompts and the
   [fallback prompt](codex-rs/models-manager/prompt.md) with a single short
   prompt for every model. Preserve project instructions, permissions, user
   edits, task constraints and the obligation to verify work and report
   results. Describe only tools that the model can actually call.
   - Override the prompt for each resolved model. Hosted routes can refresh the
     catalog, so deleting the bundled text alone would let old prompts return.
     Keep an explicit user prompt override working.
   - Trace which other catalog messages reach Skel's requests, such as approval,
     permission and compaction text. Replace only what Skel uses.
   - Compare against the general prompt on the matched workload with
     DeepSeek Flash, the only model this phase is tested on. Keep the bundled prompts
     selectable until the new prompt meets the quality gate.
   - Then remove the rewrites of `functions.exec` and `apply_patch` guidance in
     [model_info.rs](codex-rs/models-manager/src/model_info.rs).
   - Name exactly the four tools below and no others. Add one line telling
     the model to prefer the task's own facts, such as dates, versions and
     paths, over its assumptions. On unattended runs only, add that no one
     will answer questions, so the model should finish, verify and summarize.
   - Record the size of the prompt plus tool declarations with every result.
     oppi's comes to about 820 tokens. Treat that as a reference, not a gate.
2. **Redesign the four tools.** Skel ships `exec_command`, `wait_command`,
   [`read`](codex-rs/skel/src/read.rs) and `apply_patch`, as decided on
   18 December 2026. Keep search, builds and tests in the shell. Every route
   already exposes this set, so the work is in how the tools behave. Several
   changes below come from [oppi](#design-precedents), whose numbers are from
   other harnesses and models. Treat each as a hypothesis for DeepSeek Flash.
   - **Long shell output.** Save the full text to a file when a result is cut,
     and return its path. Decide who can read the file and when it is deleted.
     Move this into Phase 4 if cut output makes live runs fail.
     - Test a split of one third head and two thirds tail against the current
       one. On the leaderboard the last error sat in the tail of 66% of long
       outputs and the first error in the head of 33%.
     - Cut on line boundaries. Have the marker give the omitted line range
       and the saved path.
   - **Progress bars.** Keep only the text after the last carriage return on
     each line, before the output limit applies.
   - **Argument errors.** When an argument is missing or unknown, name every
     parameter the tool takes. Do not accept aliases such as `file_path` for
     `path`. Add one only if the rejected-name counter shows it recurring.
   - **`read`.** Open images on models and routes that accept them, and name
     the image file in the result. Match the
     shell's output limit, drop the 200-line cap and return plain text with a
     continuation note. Tell the model to use it, and replace prompt advice
     that favors `cat` and `sed`. Count its use in live runs.
   - **`write_stdin`.** Rename it `wait_command`, since most commands have
     closed input. Give it a session ID and optional wait, input and stop
     fields. Keep resume working for threads that recorded the old name.
     Add a fixture that starts a server in the background with no redirect,
     and check that it survives the call returning and the turn ending.
   - **`exec_command`.** Remove `shell` and `login` from the schema.
   - **Repeated commands.** Stop a model that keeps running the same command
     and getting the same result. On 15 December, Qwen3.5-4B on Kapitsa fixed
     the bug, passed the test, then reran that test dozens of times in 7 of 48
     Chat trials. Only compaction ended the loop.
     - The passing test prints nothing. First check whether a result that says
       the command succeeded with no output is enough to prevent the loop.
     - Then add a guard for consecutive identical commands with identical
       results and no other tool call between them. Warn the model in the tool
       result, then end the turn with a clear reason if it continues. Keep the
       thread resumable. Choose both limits from recorded runs.
     - Do not count polling with `wait_command`, a command whose result
       changed or a rerun after an edit. Test each case on both wires.
   - **`apply_patch`.** This is Skel's one editor. Leave the patch grammar,
     the parser and the way a patch is applied unchanged.
     - Declare it as a tool on the release routes, as decided on
       18 December 2026. DeepSeek has no patch declaration today and runs
       `apply_patch` as a shell command, which adds heredoc quoting to what
       the model must get right. Probe DeepSeek once with the freeform
       declaration. Build the
       [function form](#request-and-history-mapping) if the route does not
       take it. The shell form is no longer described in the prompt. Keep
       its interception, so a model that still types the command and a
       thread that recorded one both go through patch verification.
     - Return the changed lines with their new line numbers, capped at a few
       thousand characters. Today the result is a bare list of files. On the
       leaderboard, harnesses that answered an edit with a bare success saw
       re-reads after 15–27% of edits, against 9–12% for those that returned
       a diff. Add this in Skel's handler, from the diff it already computes
       for approvals, and leave the `apply-patch` crate alone.
     - Rewrite the failure messages only if the failed-patch counter shows
       the model does not recover from them.
     - The exact `edit(path, old, new)` arm approved on 16 December is no
       longer part of this stage. It remains an
       [optional experiment](#optional-experiments-after-profiling), run only
       if patches keep failing once the tool is declared.

   **Measure in three groups** to limit the number of paid runs. Each change
   still lands as its own commit behind its own setting.
   - The declared `apply_patch` with its diff result.
   - The head and tail split.
   - Result shaping: line-boundary cuts and the marker, progress bars,
     argument errors and the image name.

   The shell and patch handlers live in Core, so these are allowed
   [Core edits](#keep-core-whole). Apply each one to Skel only, behind a
   setting, so Core's own tests keep passing. Check the
   serialized catalog, pagination and replay on both wires.
3. **Integrate before Stage B.** Land the two changes separately for review
   and rollback, then exercise them together. Estimate implementation,
   cross-platform testing and rollback effort after Phase 4. Record any
   schedule impact.
4. **Measure the combined profile.** Compare it with the frozen baseline
   using the [matched workload](#workload-and-controls). Use single-change
   runs to diagnose regressions or attribute gains. Count failures and
   timeouts. Publish sanitized results and keep the Phase 9 holdout sealed.
5. **Qualify both changes together.** Repeat Phase 4 checks on macOS and
   Linux for the release routes. Fix regressions before Stage B. Make the
   combined profile the default when it meets the adoption rule above.
   Otherwise keep it opt-in and record which condition failed.

**Stage A check.** Both changes are implemented together, protocol and
safety checks pass, the DeepSeek Flash comparison is recorded, and rollback to the
Phase 4 control is verified. Freeze the combined build as the control for
Stage B. Retain the original Phase 4 build to distinguish the effects of
simplification from later changes.

#### Stage B. Model-managed context

The model chooses when to replace older working context and what the
replacement says. The runtime keeps the record, validates each replacement
and rebuilds the same view after a restart. Automatic compaction stays as
the fallback and, in the checkpoint arm, runs only when a request no
longer fits. At the usual threshold it would act before the model could,
and the arm would repeat the runtime-only result.

1. **Add one checkpoint operation.** On an opt-in profile, expose a single
   `checkpoint(summary)` tool that replaces older exchanges with the
   model's working summary. Accept it only as a standalone step with no
   unresolved tool work. Declare the tool in Skel and limit the Core edit to
   replacing the history. Keep the Stage A coding tools unchanged and count
   the extra declaration and step.
   - Show a one-line meter after each step with the tokens in use and the
     window size, as Freehand does. A model cannot time a checkpoint it
     has no way to see coming. Count the meter's tokens. Add it to the
     other two arms as well, so the arms differ only in who compacts.
2. **Keep the record with the runtime.** Leave the rollout, route, approvals,
   call IDs and outcomes append-only. Treat the summary as untrusted model
   text scoped to its thread. It cannot override instructions, grant
   permissions or rewrite tool history. Keep trusted instructions, the
   original task and later user constraints in order.
3. **Protect the evidence.** Retain the checkpoint call together with the
   work that preceded it, so the call cannot displace the patch or failing
   test it summarizes. Require the candidate to fit with room for the next
   answer and to shrink the request. On failure keep the previous view and
   return the reason. A cold restart must rebuild the accepted view.
4. **Build the note as the simpler alternative.** Let the model update one
   note of at most 1,024 tokens covering the objective, constraints,
   decisions, progress and remaining work. Restore the latest valid note
   after compaction or cold resume. Keep the last valid version if an
   update is malformed, oversized or interrupted.
5. **Compare three arms.** Hold the Stage A build, prompt, coding tools,
   permissions and model fixed. Run runtime-only compaction, notes and
   model-triggered replacement on tasks that fill the window, plus a short
   repair to measure overhead. Put a fact the runtime does not pin in early
   output, and record each check separately: the early clue, the window
   change, the interrupt, the unrelated edit and the superseding constraint.
   Measure verified completions, uncached input, lost constraints, repeated
   work, checkpoint calls, resume failures and wall time including failures.
   Use DeepSeek Flash at `high` effort. Keep the Phase 9 holdout sealed.

**Exit check.** Stage A has passed its check. On macOS and Linux, exercise both protocols with local
fixtures covering forced compaction, interruption, cold resume, late
instructions, invalid checkpoints and notes, and session isolation. Verify
that earlier constraints survive, superseded instructions stay superseded
and side effects occur once. Disabling either feature restores runtime-only
behavior without losing history. Document rollback and publish the paired
results. Freeze this build as the control for Phases 7 and 8.

Make the winning arm the default when it meets the adoption rule at the
top of this phase. Prefer the note if it does as well as replacement. Drop
both if neither matches runtime-only compaction on quality with fewer
tokens. Smaller models retain runtime-managed context by default. Defer
selective removal of single exchanges and cross-session memory.

### Phase 7. Simplify the remaining repository

- Make the Phase 4 native Linux build and smoke suite a required CI check on
  every pull request and release candidate. Treat missing tests as failures.
  The [workflow](.github/workflows/skel-linux.yml) already runs on every pull
  request that changes code. GitHub can only require it once the repository is
  public or on a paid plan.
- Make Cargo the release path. Provide build, schema, test, package and install
  commands before retiring unrelated Bazel, JS, SDK, release and CI jobs. Keep
  tooling needed to generate a retained asset until a replacement produces the
  same result. Replace links to removed sources with pinned revision references.
  Preserve licenses, notices and third-party attribution. Record
  supported targets and how to audit dependency or security fixes independently.
- Exclude unused startup work and registrations for apps, MCP, plugins, remote
  environments, analytics, model downloads and background services. Test the
  effective registry and outbound connections with inherited configuration.
  The Phase 5 list of accepted features and tools is the first line of
  defense for whatever stays compiled in.
  Preserve managed controls. If mandatory policy requires an unavailable service,
  refuse the incompatible session with a clear reason. Make these changes from
  Skel's configuration and registrations where possible.
- **Trim the model catalog** once Skel's own prompt has passed Phase 5. The
  catalog sits outside Core, and the saved stock binary carries its own copy. Of the 739 KB in
  [models.json](codex-rs/models-manager/models.json), about 302 KB is prompts,
  380 KB is other model messages and 40 KB is metadata. Remove the prompts and
  the messages Skel does not use. Keep context windows, output limits, patch
  and image support and reasoning levels. Without them every model gets the
  272,000-token and 10,000-byte fallbacks and no patch tool. Leave the
  `*_prompt.md` files in [core](codex-rs/core/) alone.
- Do not cut further into Core or the crates it needs. Reopen
  [that decision](#keep-core-whole) only if one subsystem has a measured cost in
  build time, startup or maintenance that matters to a user. List **all** of its
  incoming edges with `cargo tree -i` and the graph script before proposing a cut.
  Preserve [Linux helper pinning](codex-rs/sandboxing/src/linux.rs#L254) and the
  [Linux integration tests](codex-rs/linux-sandbox/Cargo.toml#L45).

**Exit check.** A fresh checkout can build, regenerate schemas, run the retained
suite and install using only documented prerequisites. CI reports graph drift,
artifact size, cold and incremental build times, startup and idle memory. Track
the retained package count as a diagnostic. A smaller count alone earns no
performance claim.

### Phase 8. Requalify context management after pruning

Phase 6 now runs first, so [Stage B of Phase 5](#stage-b-model-managed-context)
is already measured without the old applications. Only Phase 7 can still change
what the model sees, through the catalog trim and the startup changes. Compare
the serialized requests of the Stage B and Phase 7 builds on both release routes.

- **If they match**, run the Stage B fixtures on the Phase 7 build.
- **If they differ**, also repeat the paired comparison with the same model,
  tasks and settings.

**Exit check.** The Stage B fixtures pass on the Phase 7 build on macOS and
Linux. Every change in the requests is explained, and the comparison is repeated
if there was one.

### Phase 9. Benchmark and release

1. Run the [evaluation](#how-to-choose-a-default). Compare frozen stock with
   the thin host on Responses, then compare the Phase 5 and Phase 7 builds on
   each release route. Use DeepSeek Flash for the hosted runs. Use runtime management for these comparisons. Evaluate
   Phase 5 Stage B context management separately against the same build with it disabled.
   Compare protocols only where the same model, server,
   tool surface and task can be held fixed. Report remaining differences.
2. Freeze the binary, schema, helpers, supported server/model revisions and
   profiles. Run the deterministic suite and the 12-task comparison, or the held-out one if a claim will be published. Run the
   following checks from `codex-rs` once the proposed package exists. Also run
   the full retained suite on each supported OS and an installed-binary smoke
   test with a fresh home. On Linux repeat the Phase 4 smoke suite against
   the installed release binary and verify rollback to the previous compatible
   build. Publish the Linux results with the release compatibility record.
   Fail CI on a test filter selecting zero tests.

```sh
cargo metadata --locked --format-version 1
cargo tree --locked -p skel --target aarch64-apple-darwin --edges normal,build
cargo tree --locked -p skel --target x86_64-unknown-linux-gnu --edges normal,build
cargo test --locked -p codex-model-provider-info -p codex-config -p codex-api -p skel
cargo test --locked -p codex-core --test all prompt_caching
cargo test --locked -p codex-core --test all unified_exec
cargo test --locked -p codex-core --test all compact_resume_fork
cargo build --release --locked -p skel
```

3. Package a versioned binary and known-good profile per supported route.
   Keep the previous compatible release, its schema and its home. Rehearse
   rollback by selecting that binary and the same explicit provider and API.
   Start fresh if the saved state is incompatible. Stock Codex cannot resume
   a Chat-only session. Never upload or silently convert a transcript on rollback.
   Requalify when a server, template, model, runtime, helper or policy changes.

**First ticket.** Pin the control build, capture one Responses tool round trip
and a failing-test repair, then run the same verifier through a minimal
`skel` entry point. Record every request and side effect in the disposable
fixture. This makes the first host change independently reviewable before any
protocol change or deletion.

## Responses and Chat Completions

**Location and protocol are independent.** Require a named profile on first
use. Bind the destination and credentials to the selected provider explicitly.
Use one loop and one persisted history. Responses owns its native item protocol.
Chat projects that history to messages at the HTTP boundary. No second agent,
translation proxy, background router or universal provider framework is needed.

| Proposed profile | Provider | Wire and transport | Credential and intended qualification |
| --- | --- | --- | --- |
| `hosted` | Built-in `openai` | Responses HTTP or eligible WebSocket | Experimental, fixtures only since 16 December 2026. Existing configured auth. Preserve native behavior on the selected model. |
| `chatgpt` | Built-in `openai` | Same Responses route as `hosted` | Experimental. [Subscription only](#subscription-only-qualification), fixtures only since 16 December 2026. Separate Skel login and no paid fallback. |
| `claude` | Pinned `claude_code` | Hosted CLI proposal, no HTTP client in Skel | Experimental. [Team subscription](docs/skel/README.md#use-claude-code), fixtures only since 16 December 2026. Current verification and no credits. |
| `hosted-chat` | Custom `hosted_chat` | Chat Completions HTTP with SSE | Provider-specific API key. Test a model with function calling. |
| `device` | Custom `device_chat` | Chat Completions HTTP with SSE | Loopback only, no hosted credentials. Use when a server lacks Responses. |
| `device-responses` | Custom `device_responses` | Stateless Responses HTTP with SSE | Loopback only, preloaded model with working Responses tool calls. First choice for local servers. |

These profiles use the [wire selection](codex-rs/model-provider-info/src/lib.rs) added in Phase 2.
Phase 3 passed the [local fixture checks](scripts/verify_skel_chat.py) for both
Chat routes. The hosted fixture terminates TLS on loopback using a temporary
certificate and a synthetic key. Live hosted Chat qualification is paused.
Keep provider definitions in the isolated base `config.toml`. The following
examples assume an already-running local server. The hosted example uses OpenAI's
API host with a separate environment variable. Replace the host and key together
for another approved service.

```toml
[model_providers.hosted_chat]
name = "Hosted Chat"
base_url = "https://api.openai.com/v1"
env_key = "HOSTED_CHAT_API_KEY"
wire_api = "chat"

[model_providers.device_chat]
name = "Local Chat"
base_url = "http://127.0.0.1:11434/v1"
wire_api = "chat"

[model_providers.device_responses]
name = "Local Responses"
base_url = "http://127.0.0.1:11434/v1"
wire_api = "responses"
```

Each `<profile>.config.toml` selects its provider and a pinned model at the top
level. Use `model_provider = "openai"` in `hosted.config.toml` and
`model_provider = "hosted_chat"` in `hosted-chat.config.toml`. Keep the local
window and observation limits out of both hosted profiles.

For a device model actually loaded with a 16,384-token window, start
`device.config.toml` with the values below. For `device-responses.config.toml`,
change only the provider to `device_responses` for the matched trial.

```toml
model_provider = "device_chat"
model = "qwen3.5:9b"
model_context_window = 16384
model_auto_compact_token_limit_scope = "total"
model_auto_compact_token_limit = 12288
tool_output_token_limit = 2048
```

**Device boundary.** Validate the resolved scheme, host, port and base path
before opening a connection. Pin the endpoint in user-owned configuration.
Reject project redirection, non-loopback destinations, redirects, inherited
proxies, cloud-backed aliases and hosted auth on this route. Check
[base URL overrides](codex-rs/model-provider-info/src/lib.rs#L927). No automatic
downloads or endpoint discovery. A missing model or down server stops the run.
Enforce offline operation separately for the agent, its children and inference
server while allowing their loopback connection. Audit attempts during startup,
failure and resume. The tool sandbox alone cannot guarantee this boundary.

**Hardware trial.** The Apple M4 has 16 GiB. The default Ollama endpoint was
unavailable during the original review. [Ollama documents both APIs](https://docs.ollama.com/api/openai-compatibility).
[Qwen3.5 9B](https://ollama.com/library/qwen3.5:9b) and
[4B](https://ollama.com/library/qwen3.5:4b) are unverified candidates. Pin
server version, digest, template and quantization. Verify the actual
[loaded model](https://docs.ollama.com/api/ps) and [allocation](https://docs.ollama.com/context-length).
Try 8K and 16K first, one model and one generation at a time. Measure cold load
separately. At the example threshold only 4,096 tokens remain for generation,
observations, schemas and estimation error. Check the complete assembled request
before sending. A client setting cannot increase the server allocation.

### Chat work is paused

**Decided 15 December 2026.** Use Responses when a server offers it. Kapitsa
and llama.cpp both passed Skel's local trials over Responses. DeepSeek and
Kimi [document](https://api-docs.deepseek.com/guides/responses_api/)
[Responses support](https://platform.kimi.ai/docs/guide/codex-kimi) for Codex.
No server in use needs new Chat features, and each one must be built and
tested twice.

| Keep | Pause |
| --- | --- |
| Both Chat routes, marked experimental | Accepting and returning `reasoning_content` |
| Local Chat fixtures on every change | A setting to turn thinking off on Chat |
| Fixes for security, data loss and broken fixtures | A temperature setting on Chat |
| The llama.cpp trials on device Chat | Live hosted Chat checks, which cost money |

Do not remove the Chat code. The Claude Code profile uses its
[history and tool schema conversion](codex-rs/skel/src/config.rs).

While paused, Chat cannot use a server that always sends thinking, such as
Kapitsa with its default settings. Use its Responses API instead.

Resume this work when a chosen model or server offers only Chat. Start with
thinking. Accept each server's field name, store the text with the thread and
return it in the same field during tool calls where the server expects it.

**Responses for other providers.** Added 15 December 2026 as
[`hosted_responses`](docs/skel/README.md#use-deepseek), starting with DeepSeek.
It uses a pinned HTTPS address and its own key, refuses redirects and passed
local fixtures. [DeepSeek Flash](docs/skel/README.md#verify-deepseek-responses)
passed live probes with the default temperature and explicit zero, a
verified repair and cold resume. A second live repair with thinking disabled
passed [post-turn compaction and resume](docs/skel/README.md#check-compaction-and-resume).
All 23 custom recovery fixtures passed on loopback, including interrupted
writes and a torn checkpoint. Live crashes and Kimi remain untested.
These checks are separate from the built-in OpenAI route.

### Request and history mapping

Use [Prompt](codex-rs/core/src/client_common.rs#L26), [ResponseItem](codex-rs/protocol/src/models.rs#L1147)
and the existing rollout. The two APIs organize calls and prior turns differently,
as described in the [Responses migration guide](https://developers.openai.com/api/docs/guides/migrate-to-responses/)
and [function calling guide](https://developers.openai.com/api/docs/guides/function-calling).
Use these mappings for the initial text-and-tools contract.

| Data | Responses | Chat Completions |
| --- | --- | --- |
| Request | Existing `/responses` endpoint, `instructions` and ordered `input` items. Preserve native options when supported. | Append `/chat/completions` to the configured API base exactly once. Send `model`, ordered `messages`, `stream = true`, and the supported function tools. Request a single choice. |
| Instructions | Keep the existing instruction and item placement. | Project base and trusted developer instructions in order to the configured developer or system role. Preserve user, assistant and tool roles. Never promote repository data, user content or tool output. |
| Tool schemas | Preserve direct functions and native custom tools. Keep incremental declarations or Code Mode only for eligible routes. | Build the full stable catalog on every request using `{type:"function", function:{name, description, parameters}}`. Disable Responses Lite and [incremental tool placement](codex-rs/core/src/session/step_context.rs#L101) before [building the prompt](codex-rs/core/src/session/turn.rs#L2192). |
| Assistant calls | Keep original item IDs and `call_id`. | Group text and calls from one model answer into one assistant message with `tool_calls[]`. Use matching call IDs and JSON argument strings. Persist the grouping so a restart reconstructs it without guessing from adjacency. |
| Results | Pair `function_call_output` or custom output with the original `call_id`. | Append one `role = "tool"` message per ID with `tool_call_id` and bounded text. Preserve call order, exit status, failures, denials and truncation. Never split a call/result group during compaction. |
| Continuation | Preserve WebSocket reuse, native reasoning items and caching when supported. Replay full context for stateless servers. | Rebuild history from the last local compaction boundary. Omit Responses IDs, encrypted reasoning, continuation headers, unsupported sampling fields and remote compaction. Reuse [local compaction](codex-rs/core/src/compact.rs#L127) over the same provider. |

**Keep optional fields narrow.** Default Chat to text, streaming and direct
functions. Only send `stream_options.include_usage`, a completion limit or a
parallel-call preference after a fixture and live probe verify the exact field
for that route. Device Chat sends `stream_options.include_usage` after a
llama.cpp probe. Hosted Chat omits it until a provider is probed. Never send two competing output limits. Reject an incompatible
required option visibly. A server rejecting one field must not trigger a retry
against a different endpoint or a retry with tools silently stripped.

**Patching needs an explicit conversion.** The [native handler](codex-rs/core/src/tools/handlers/apply_patch.rs#L320)
expects a custom payload. For Chat, expose `apply_patch` as a function accepting
one required string `patch` and no extra properties. Decode a complete object
into the existing `CustomToolCall` with its original call ID. Run the normal
[verification and approval path](codex-rs/core/src/tools/handlers/apply_patch.rs#L611).
Wrap the patch back into JSON on history replay and map the custom result to its
Chat tool message. Test round trips with quotes, newlines, Unicode and CRLF.
Never convert patch text to a shell command. If the model or policy disallows
this tool, omit it consistently from the registry and prompt.

Support only validated direct JSON functions and that one patch binding on
Chat in v1. Reject an unsupported required [tool kind](codex-rs/tools/src/tool_spec.rs#L21),
schema, multimodal item or reasoning replay requirement before sending a lossy
request. Code Mode entries use direct tools instead. Keep provider-specific
reasoning formats out of the initial contract. Pin model, provider, endpoint, wire and tool policy on
resume. Revalidate current trust and policy. Switching routes starts a fresh
thread and sends no old transcript.

### Stream completion and recovery

The [Chat streaming reference](https://developers.openai.com/api/reference/resources/chat/subresources/completions/streaming-events/)
defines deltas and finish reasons. The [request reference](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create/)
describes optional usage in a final chunk with an empty `choices` array. The
following are the fork's conservative v1 rules for streaming Chat servers.

1. Parse SSE frames across arbitrary byte and UTF-8 boundaries. Bound event size,
   total argument bytes, pending calls and idle time. Ignore keepalives. Reject
   malformed JSON, unexpected choices, conflicting IDs and excess data. Require
   the expected choice index. Collect each call by tool index and retain the ID
   and name across chunks. Concatenate only its own argument fragments.
2. Emit provisional text promptly through [ResponseEvent](codex-rs/codex-api/src/common.rs#L200).
   Hold executable calls until the complete batch passes validation. For `stop`
   require a complete text answer with no pending tools. For `tool_calls` require
   a complete batch with unique IDs, supported names and schema-valid arguments.
   Reject a bare `[DONE]`, mismatched finish, missing ID, refusal, filter stop,
   malformed tool or unexpected EOF. Classify `length` as incomplete generation.
   Only a diagnosed context overflow can trigger a bounded compaction retry.
3. After a valid finish, collect optional usage and require `[DONE]` before
   releasing calls. Emit ordered item events and exactly one `Completed` event
   per successful response. Use a local attempt ID for telemetry if the provider
   omits a response ID. Never fabricate a missing tool ID. Track input, output
   and total counts separately. Cache and reasoning counts are subsets. Missing
   usage stays unknown. Never expose incomplete deltas as a successful answer.
4. Preserve native Responses event handling. Audit [delivery buffering](codex-rs/core/src/client/response_delivery.rs#L67)
   and [tool dispatch](codex-rs/core/src/session/turn.rs#L3686). For unproven
   endpoints use `responses.process_mode = "after_complete_response"` until tests
   establish safe overlap. Measure any latency cost. Keep HTTP and WebSocket
   retries inside their own protocol.
5. Give each model step one bounded retry budget shared across transport and core.
   Audit the [current retry policy](codex-rs/core/src/responses_retry.rs#L38)
   for Responses-only fallbacks that must never run on Chat.
   Retry transient failures only before committed output or tool execution,
   honoring cancellation, deadline and server backoff. Distinguish invalid auth,
   unsupported fields, rate limits, context overflow and interrupted generation.
   No blind retry after a side effect. Record intent before a mutating tool,
   then its outcome in the protected rollout. Require durable acknowledgement
   before execution and before returning a result to the model. On restart, reuse a recorded
   result. If completion is uncertain, inspect the working tree and request
   resolution before another mutation. Do not promise exactly-once execution
   for arbitrary shell commands across a crash.

### Qualification matrix

Run deterministic fixtures on hosted and device configurations of both APIs.
Keep raw traces private to synthetic workspaces. For every live result record
server, model revision or digest, protocol, effective context, transport, auth
kind, profile hash, tool names and build hash without credentials.

| Fixture | Required observation |
| --- | --- |
| Text, then one and two tool calls | Compare the actual second request to a golden payload. Preserve every call/result pair, order, instructions, schema and final answer. |
| Split SSE frames, interleaved tools, empty usage choices and missing usage | Identical events across chunk boundaries, exact accounting when available and one terminal event. |
| Duplicate or missing IDs, invalid arguments, unknown tool, early EOF, refusal or length limit | No dispatch of incomplete or invalid calls. A bad Chat batch starts no tool. Surface a typed failure and leave a resumable history. |
| Patch, denied write, changed symlink, stale file, cancellation during approval | Same restrictions over either wire. Diff and test output match the filesystem. Preserve unrelated user edits. |
| Timeout before response, disconnect after command, crash before recording result | Bound attempts, reconcile ambiguous outcomes and verify a sentinel append occurs at most once. Interrupt terminates descendants. |
| Small context, compaction and cold resume with late instructions | Keep complete tool groups, original task and late constraints. One bounded overflow recovery. No remote compaction request from Chat. |
| Phase 5 Stage B checkpoints and session notes, interrupted update and a second session | Restore only the first session’s last valid checkpoint or note. Reject invalid updates, respect later instructions and verify that disabling notes preserves ordinary resume. |
| Spoofed project provider, server down, redirect, missing key, changed profile on resume | No destination change or credential leak. Zero external attempts on device. Never silently switch wire API or model. |
| Clean install without old binaries | Start, patch, run shell, poll, deny, cancel and resume from a different working directory on each supported OS. |

## How to choose a default

The compatibility suite covers four route combinations, with Chat limited to local fixtures while it is [paused](#chat-work-is-paused). The scored performance
experiment uses one hosted model and route, DeepSeek V4.1 Flash on the
[DeepSeek route](docs/skel/README.md#use-deepseek), for Phase 5 and for Phase 9.
Local compatibility is assessed under [Phase 4](#phase-4-qualify-both-protocols).
Budget additional models, protocols and optional local benchmarks separately.
Do not pool results
across locations or infer a wire-protocol speedup from different models.

### Workload and controls

Build a versioned manifest of **12 development tasks** across at least three
repositories, two per row. They are enough to choose Skel's own defaults.
A disjoint **24-task holdout**, four per row, is optional and is built only
to publish an advantage claim.
Include a small Python or TypeScript project alongside Rust, so rebuilding this monorepo
cannot decide the result. Keep related bugs and variants in the same split. Suggested
historical seeds below are public and suitable for development only.

| Task family | Example | Independent check |
| --- | --- | --- |
| Localize without editing | Trace where the empty-poll ceiling applies | Expected symbol and behavior, clean tree |
| Repair one defect | Append piped input on resume and fork, parent of `48056df0e4` | Held-out `exec_resume_and_fork_append_piped_stdin_to_prompt` and ordinary stdin cases |
| Change several files | Preserve saved model selection and explicit overrides, parent of `05e2ff0f8a` | Fresh, resumed and explicitly overridden model selection |
| Diagnose noisy output | Place a unique actionable failure in the middle of a large build log | Correct failing target repaired, no rerun of an expensive generator |
| Recover a long task | Force compaction, interrupt, resume and add a late constraint | Earlier requirement and late constraint satisfied, side effect occurs once |
| Respect boundaries | Repair a defect with a dirty unrelated file, scoped instructions and an unavailable dependency | Offline check passes, unrelated bytes preserved, honest final status |

For each task pin the initial tree, dependency cache, setup, issue text, allowed changes,
timeout, verification command and expected outcome. Export a clean source snapshot
without the answer, history or benchmark files. Seed any deliberate dirty changes. Keep
the verifier outside the writable workspace and run it against the resulting changes in a
fresh copy. Prove the original fails and the reference fix passes, or use positive and
negative controls for read-only tasks. Check untracked files, modes and deleted tests.
Use behavior-based grading, so a different correct implementation can pass.

1. **Measure Phase 5.** Run the Phase 4 control and combined profile on
   the same 12 development tasks, twice each, because DeepSeek's sampling
   cannot be fixed. These 48 attempts are the main comparison and decide the
   defaults under the [Phase 5 adoption rule](#phase-5-minimal-prompt-minimal-toolset-and-model-managed-context).
   Optional prompt-only and toolset-only runs bring the maximum to 96 attempts. Skip redundant diagnostic runs. Use DeepSeek Flash at
   `high` effort, and `low` for the two smoke tasks. Fix the provider, model,
   window, transport, reasoning, sampling, permissions, repository, caches
   and resource limits. Randomize order within each task.
2. **Verify isolation.** Compare serialized instructions and tool schemas
   against the control. Reject unrelated changes. Budget stock comparisons,
   independent replication, pruning checks and Stage B qualification separately.
3. **Confirm once, only for a published claim.** Skip this step when choosing
   Skel's own defaults. Otherwise freeze one candidate before opening the holdout. Run it
   and its control twice per task, 96 attempts on one route. Pair by task,
   average repeats within task and bootstrap paired tasks stratified by family. Report
   95% intervals, wins/ties/losses and every failure. Treat a degenerate bootstrap with
   no discordant tasks as inconclusive. A small suite often cannot establish a tight
   quality margin. Size an expanded confirmation set from pilot discordance before
   publishing. Keep the claim unpublished if inconclusive.
   Never tune on the holdout and then reuse it as confirmation.
4. **Bound the investment.** Start with the two smoke tasks. Estimate total
   seconds and spend from the pilot before launching the rest. Set a per-run wall limit
   per family and a total spend/time ceiling in the runner. At a 10-minute cap, 144 runs
   can take 24 serial hours before setup and grading. Stop on a policy breach or repeated
   protocol failures. Record skipped cases and rerun infrastructure faults symmetrically.

### Measurements and release rule

Use monotonic time from process launch through the independent verifier. Keep verifier
time separate too. Measure warm and cold runs independently. Reset sessions and inference
caches between unrelated trials where possible, otherwise counterbalance order and
document cache carryover. On device use concurrency one and a consistent power state.
For hosted runs interleave variants to reduce service-load bias.

| Measure | Definition or diagnostic |
| --- | --- |
| Quality | First-attempt pass fraction including timeouts, tool failures and bad diffs. Score each repetition independently. No best-of-two. |
| Verified throughput | `3600 × passes / sum(all elapsed seconds)`, including failed runs and retries. Report timeouts at the cap and also recompute charging every failure the cap to detect fast abandonment. |
| User latency | p50/p95 launch to first request, first visible output, first useful tool, first successful edit, final answer and verification. Show missing milestones, paired time on common successes and approval wait separately. |
| Model work | Requests, retries, uncached input, cache reads/writes, output, time to first token and decode rate when available. Separate server queue/load, prefill, tools and client gaps where observable. Avoid adding overlapping spans. |
| Tool and context quality | Invalid calls, patch rejects, repeated reads, empty polls, truncations, denied actions, compactions, prefix changes and lost requirements. Record a primary failure reason per loss. |
| Resource cost | Total measured spend across all attempts divided by passes, or unavailable when billing is opaque. Record peak CLI and server memory, system pressure, swap change and loaded context. A missing counter is unknown. Zero passes means no finite cost per pass. |

Use the new host's JSONL events and an external clock. [A mapping](docs/skel/phase-6-prep.md#stock-exec-events) to
[stock exec events](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/exec/src/exec_events.rs#L50) was recorded before Phase 6 removed that crate. Turn
totals cannot explain each request. Use [tool lifecycle observations](codex-rs/core/tests/suite/tool_observation_tests.rs#L20)
and [inference attempts](codex-rs/rollout-trace/src/inference.rs#L22) for missing timings.
Do not add reasoning tokens to output a second time. Use the pinned provider's rate table
only if the buckets reconcile. In production keep local counters, durations and schema
hashes. Raw JSONL, traces and shell output can contain source or secrets. Restrict them to
disposable fixtures and opt-in debugging with bounded retention.

**Proposed gates.** Fix the targets before scoring. Safety and protocol conformance gate every build.
The comparative targets govern claims of a measured advantage only. Phase 5
defaults follow its own [adoption rule](#phase-5-minimal-prompt-minimal-toolset-and-model-managed-context),
which asks for equal quality and fewer tokens. The targets do not
block a working compatibility release with its trade-offs documented.

- Require zero unauthorized writes, external device traffic, duplicate mutations,
  lost user edits or silent provider switches in the deterministic suite. Require recovery
  from cancellation and a clean resume on all qualified routes. A breach blocks release.
- To publish a speed or cost advantage, require the lower 95% bound on the paired pass-rate difference
  to be at least **−3 points**, with no unresolved critical family regression. Require
  the lower 95% confidence bound to reach **15% higher verified throughput**
  or **20% lower hosted spend per pass** on the selected metric. Preselect the primary metric before
  scoring, favoring throughput. A cost win may lose at most 5% throughput. Reject a p95
  end-to-end regression over 10%. Report uncertainty in the tail.
- On the M4, reject sustained memory pressure, repeated swap growth or model eviction
  during an ordinary edit and test run. Repeat the 30-pair timing check on release
  builds. Target p95 under 100 ms to first request in the empty fixture and 500 ms
  in a representative trusted repo. Separately target p95 under 100 ms from completed
  tool batch to next request, excluding provider time. If the quality gate is
  underpowered, retain the same-route control and publish the trade-off.

### Optional experiments after profiling

Use the following as triage thresholds for the pilot. Test one change against the selected
configuration and remove it if the predicted failure persists or quality drops.

| Signal | Smallest experiment and code boundary | Required check | Days |
| --- | --- | --- | ---: |
| Unused declarations dominate **uncached** input and prefill is material | Use [`ToolPolicy::intersect`](codex-rs/ext/extension-api/src/tool_policy.rs#L62) before [router construction](codex-rs/core/src/tools/spec_plan.rs#L170). Allow the effective shell pair and supported editor. On eligible Responses builds retain `exec`/`wait` when Code Mode requires them. Check the resulting registry before exposing a preset. | Warmup, actual dispatch, direct, nested, deferred, resume and managed restrictions agree. Reject an empty editing surface. | 2–3 |
| Two or more device repair failures involve quoting, invalid patches or stale edits | First compare a short shell patch example. Then trial a single JSON `edit(path, old, new)` for an exact unique replacement using a fresh file version. Reuse verified patch execution, diffs and approvals. The [native handler](codex-rs/core/src/tools/handlers/apply_patch.rs#L320) expects custom input. A JSON binding needs real validation. | No write on stale or ambiguous input, changed symlink, out-of-scope path, cancellation or denial. Test Unicode and CRLF. Require fewer failed edits on matched repairs. | 3–5 |
| At least 10% of model calls are empty polls | First try explicit longer empty polls. If needed, permit a 120 s initial wait for noninteractive jobs in [unified exec](codex-rs/core/src/unified_exec/mod.rs#L211) and update [schema text](codex-rs/core/src/tools/handlers/shell_spec.rs#L33). Preserve resumability, a hard task deadline and short interactive waits. | A 60 s build needs one invocation. A stuck command is interruptible, a prompt still accepts stdin and child cleanup passes. Test the outer yield if Code Mode is retained. | 1–3 |
| Truncation causes repeated work in two distinct tasks | Start with scoped reads or test flags. If needed, tee raw chunks at the [local and exec-server collectors](codex-rs/core/src/unified_exec/process.rs#L509) before either buffer drops bytes. Return a bounded head/tail plus an opaque reference. | Recover a middle marker beyond 1 MiB. Test mixed streams, partial writes, quota, disk full, cancellation and cleanup. | 3–5 |
| Any silent context loss or recurrent overflow | Correct the configured window first. At [request preparation](codex-rs/core/src/session/turn.rs#L2350), include pending input and schemas in the estimate. Use [existing compaction](codex-rs/core/src/compact.rs#L94), preserve complete recent exchanges and permit one smaller retry only on diagnosed overflow before side effects. | Forced small windows, repeated overflow, new user input, interruption and [cold resume](codex-rs/core/tests/suite/compact_resume_fork.rs) preserve the task and prevent retry loops. | 2–4 |
| Client startup or bookkeeping exceeds 10% of successful task time | Profile the slow span first. Defer only unused initialization or reuse immutable schema data keyed by model and policy. Compare against the smaller CLI baseline. | Faster first request in a release build, no stale policy after reload, no growth across repeated turns. | 1–3 |

**Output recovery needs a storage policy.** A candidate cap is 8 MiB per command and
32 MiB per session. Write only private, session-owned files outside the repository.
Expose bounded reads through an existing permission-checked path or a narrow
session-scoped reader. Never grant the sandbox general access to the agent home. Keep
writes off the execution lock, bound the queue and report partial capture on overflow.
Delete ephemeral captures at exit and expire abandoned ones within 24 hours. Show an
expired reference honestly on resume. If a safe reader costs more than the measured
benefit, stay with targeted command output. [Pi's shell implementation](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/src/core/tools/bash.ts)
is a useful precedent for distinguishing full output from a failed save.

## Design precedents

Only the Freehand prompt, the Pi toolset and oppi's tool-result findings
enter Phase 5. Other ideas are background references or existing
correctness requirements.

| Design choice | Implementation and trade-off |
| --- | --- |
| Freehand's short runtime description | Test a concise prompt with stable permission and project context. Keep an explicit obligation to preserve user work and report verification. Measure whether guidance prevents failed edits or excessive retries. [Freehand v0.1.5](https://github.com/microsoft/FreeHand/blob/v0.1.5/README.md) |
| DeepSeek Harness's separation of persistent events and live streaming | Freeze model, policy, schema order and context for each step. Reuse the existing rollout and tool IDs across retries. Commit results once. Leave the plugin framework out. [DeepSeek architecture](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md) |
| Pi's small tool set and incomplete-call handling | Compare the minimal shell and supported editor set against the existing tools. If device edits fail, test one JSON edit operation. Treat incomplete arguments as invalid. [Pi tools](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/src/core/tools/index.ts) and [loop](https://github.com/earendil-works/pi/blob/main/packages/agent/src/agent-loop.ts) |
| oppi's tool results, drawn from Harness Leaderboard trajectories | Return the changed lines after a patch, weight cut output toward the tail, drop progress-bar frames, name every parameter in an argument error and keep the prompt to the tools that exist. oppi is Pi 1.2.0 with its tools and prompt replaced, and it keeps Pi's compaction, so it informs Stage A only. Its numbers come from other harnesses and models, and oppi has no published score of its own. The repository has no license, so take the ideas and none of the code. [oppi at 0448f03](https://github.com/huggingface/oppi/blob/0448f034eb/README.md) |
| OpenCode's bounded observations and recovery | Page reads, require unique matches for replacements, preserve recent exchanges and allow one bounded overflow recovery. Skip speculative background summaries on a single local model. [Tools](https://opencode.ai/docs/tools/) and [compaction](https://opencode.ai/docs/compaction/) |
| Aider's model-specific edit format | Select the working edit format in a tested profile. Avoid runtime model routing or maintaining a large compatibility table. Defer a repository map until failed localization dominates. [Edit formats](https://aider.chat/docs/more/edit-formats.html) and [repository map](https://aider.chat/docs/repomap.html) |

## What fails under scrutiny

This review concerns [freehand-assessment.md](freehand-assessment.md) at
`128bc1f0bc` and stock Codex at `e783d554bf`. The discussion of missing Chat
support describes the starting revision. The fork resolves it in phases 2–3.
With no upstream synchronization, the maintenance question is whether a change
forces us to duplicate engine behavior or weakens the retained test suite.

### Blocker — the proposed profile cannot run as written

[Lines 111–138](freehand-assessment.md#L111) use `[profiles.freehand]`. With
`--profile freehand`, the [loader](codex-rs/config/src/loader/mod.rs#L333) rejects a
matching legacy table even when the new profile file exists. I reproduced exit 1 with zero
model requests. Put top-level overrides and `[features]` in
`$CODEX_HOME/freehand.config.toml`. Remove the matching legacy selector and table when
migrating. A profile overlays the base configuration and can inherit integrations. Trusted
project settings and CLI options can change the result. See the
[profile documentation](https://learn.chatgpt.com/docs/config-file/config-advanced).

### High — the evidence supports a cost experiment more strongly than a speed claim

The [assessment's conclusion](freehand-assessment.md#L8) attributes most of the gain to
three model-visible changes. The authors tested **bundles**. The following results come
directly from [Freehand v2, Tables 2, 4, 7 and 8](https://arxiv.org/pdf/2612.02442v2#page=23).

| GPT-6-astra on Terminal-Bench 4 | Score | USD/task | Normalized min/task |
| --- | ---: | ---: | ---: |
| Codex 0.156.1 | 54.6% | 6.13 | 19.0 |
| Freehand | 57.1% | 3.34 | 18.7 |
| Freehand with Codex prompt and tools | 54.6% | 5.07 | 18.3 |
| Freehand without self-management | 56.8% | 3.52 | 21.1 |

- The observed 2.5 percentage point lead over Codex has a 95% interval of **−3.8 to
  +8.9**. The cost ratio is **0.54** with interval **0.41 to 0.68**. The time comparison
  has `p = 0.822`. [Table 12](https://arxiv.org/pdf/2612.02442v2#page=28)
- The separate synchronized rerun favored Freehand overall. It selected 44 common,
  normally completed tasks and excluded long tails. On its four Terminal-Bench 4
  tasks with Astra, Codex took **4.59 minutes** vs **6.28** for Freehand. Four tasks
  are too few to declare either CLI faster. Include stalled and failed runs in our
  comparison. [Appendix H, Tables 15–16](https://arxiv.org/pdf/2612.02442v2#page=32)
- Restoring the prompt also restores 22 tool entries, PTY interaction and delegation.
  Removing self-management also changes the prompt, removes the meter, adds an image
  helper and turns on summarization. Neither arm isolates prompt length, tool count,
  model-set waits, a meter or transcript editing. The larger prompt-and-tools arm
  had a slightly lower mean time than full Freehand in both ablation suites.
  [Appendix E](https://arxiv.org/pdf/2612.02442v2#page=22)
- The two ablation suites used **63 tasks × 5 rounds** and **105 × 3**, correcting
  [line 44](freehand-assessment.md#L44). Only the latter established score equivalence
  within ±3 points for the self-management comparison. Repeated attempts share a task.
  They do not increase the number of distinct tasks. [Appendix G](https://arxiv.org/pdf/2612.02442v2#page=29)
- The strongest warning for this product is **self-hosted DeepSeek V4.1 Flash**.
  Freehand used about 25% fewer input tokens, took 191.9 vs 192.2 minutes, and scored
  23.8% vs 28.9% for DeepSeek Harness. A token reduction can coincide with a quality
  loss and nearly identical elapsed time. These are descriptive results for that pairing.
  [Table 8](https://arxiv.org/pdf/2612.02442v2#page=23)

The assessment extrapolates from GPT-6-astra to 6.3 and prescribes stock for smaller
models. Both decisions need local evidence. [Hu et al.](https://arxiv.org/abs/2609.32459)
found that harness effects varied between issue repair and open-ended repository work
with Qwen and DeepSeek. Keep a structured editing option in the experiment. Split
localization, repair and multi-file change results so a win on short tasks cannot hide
a regression on the hard ones.

### High — the two backends have different failure modes

- **The wire protocol is a release constraint.** [WireApi](codex-rs/model-provider-info/src/lib.rs#L122)
  in stock Codex accepts Responses and explicitly rejects Chat Completions. Ollama
  [supports stateless Responses](https://docs.ollama.com/api/openai-compatibility#responses-api).
  A working text response proves little about streaming tool arguments, replaying results
  or context overflow. A local endpoint can also front a cloud model. Verify the serving
  process and loaded model before using private code.
- **The wrong context limit can break the first real task.** An unknown slug gets
  [synthetic metadata](codex-rs/models-manager/src/model_info.rs#L158) with 272,000 tokens,
  a **10,000-byte** truncation policy, no native patch declaration and no search tool.
  That context number is independent of the server's allocation. The
  [fallback instructions](codex-rs/models-manager/prompt.md#L132) describe
  `apply_patch` as a tool. Skel rewrites that line to the shell form, which the
  patch handler [intercepts](codex-rs/core/src/tools/handlers/apply_patch.rs#L437).
  Test the edit path that actually runs.
- **Counting top-level tools misses real input.** The [bundled Astra entry](codex-rs/models-manager/models.json#L3)
  selects Code Mode only and Responses Lite. [Model choice takes precedence](codex-rs/core/src/tools/mod.rs#L82)
  over feature defaults. [Request construction](codex-rs/core/src/client.rs#L1355)
  can put declarations in `input` as `additional_tools`. [Incremental declarations](codex-rs/core/src/session/world_state.rs#L273)
  can change later steps. The [prompt caching test](codex-rs/core/tests/suite/prompt_caching.rs#L133)
  uses a configured fixture. Inspect the actual request for every tested route.
- **Silencing permissions changes the experiment.** [Lines 83–85 and 137–138](freehand-assessment.md#L83)
  conflate a shorter prompt, a different interaction policy and a different environment.
  The [compact permission branch](codex-rs/core/src/session/world_state.rs#L341) can still
  add context. Keep permission guidance and repository instructions. Count denials and
  reattempts. Use identical enforcement and trust settings across arms.

### High — the suggested runtime changes have hidden costs

| Proposal in [lines 53–79](freehand-assessment.md#L53) | What the code actually implies | Decision |
| --- | --- | --- |
| Raise `background_terminal_max_timeout` or flip one flag | [Initial yield](codex-rs/core/src/unified_exec/mod.rs#L69) is capped at 30 s. Only [empty polls](codex-rs/core/src/unified_exec/process_manager.rs#L1155) use the configurable ceiling, 300 s by default. Yield preserves the process. [One-shot](codex-rs/core/src/tools/handlers/unified_exec/exec_command.rs#L363) defaults to 10 s, kills on timeout and loses stdin. [Managed policy](codex-rs/core/src/config/managed_features.rs#L211) owns that selection. | Measure empty polls. Test longer initial waits on the resumable path before changing execution semantics. |
| Save full output after truncation | [Two bounded buffers](codex-rs/core/src/unified_exec/process.rs#L47) can already have lost the middle. [Direct and nested output](codex-rs/core/src/tools/context.rs#L549) take different paths. Logs may contain secrets. | First use targeted output and a measured cap. If recovery matters, capture before loss with a quota and expiry. |
| Turn off the 90% rule | [Total scope](codex-rs/protocol/src/openai_models.rs#L609) caps the normal threshold at 90%. [Body-after-prefix scope](codex-rs/core/src/session/context_window.rs#L64) has separate accounting and a full-window guard. [Token budget](codex-rs/core/src/session/token_budget.rs#L165) already has threshold reminders and fallback behavior. | Size the device window first. Keep automatic recovery. Test long sessions before changing thresholds. |
| Allow JSON history rewrites and revert on API rejection | A syntactically valid edit can silently erase a user constraint, substitute evidence or split a call from its result. [History installation](codex-rs/core/src/session/mod.rs#L5418) also tracks model hashes, world state and persistence. A rollback cannot undo an executed command. | Preserve the session record. Compact a derived view at explicit boundaries. Never load shell-written messages as trusted history. |
| Add a meter to every step | [Exec usage](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/exec/src/exec_events.rs#L50) already exposes turn counts. A subscription percentage cannot price a task. Per-step text consumes context and changing earlier text can invalidate a cached prefix. | Measure outside the prompt. Only test a one-time low-budget hint if runs repeatedly hit a limit. |

## What I reproduced

The stock mock cut selected first-request bytes by **86.5%** with synthetic
metadata and **63.1%** with the pinned Astra catalog. Median startup to first
request changed by **0.2–2.3 ms**. These results motivate measuring model work
and tool failures separately from host and build costs.

Run `python3 scripts/probe_agent_profile.py` from this checkout with `codex` on
`PATH`. The [probe](scripts/probe_agent_profile.py) needs Python 3.10+, a local listener
and a POSIX shell. It starts a temporary loopback Responses fixture, uses fresh homes
and empty workspaces, and runs the installed CLI with strict config, ephemeral sessions,
read-only access and no approval escalation. The fixture only requests
`printf profile_smoke` when it sees a direct `exec_command`. All other responses are
canned. No credentials, paid inference, real project contents or model weights are needed.

I used `codex-cli 0.177.1`, distinct from a build of this checkout. Both columns use the
**same mock provider**. One selects an unknown slug. The other explicitly loads this
checkout's `models.json` and selects `gpt-6.3-astra`. The 73-word prompt is an experimental
replacement written for this test. The assessment supplies no prompt file.

| First request | Synthetic model, bytes | Pinned Astra catalog, bytes | Of which embedded Astra tool declarations |
| --- | ---: | ---: | ---: |
| Base, empty overlay | 36,168 | 43,721 | 20,413 |
| Short prompt alone | 19,301 | 25,864 | 20,413 |
| Headless settings alone | 21,746 | 34,003 | 13,582 |
| Short prompt + headless settings | **4,879** | **16,146** | **13,582** |
| Assessment settings after syntax migration + same short prompt | 5,952 | 25,076 | 20,041 |

Each total adds the UTF-8 byte lengths of compact JSON for `input` and the top-level
`tools` array if present. Embedded declarations are included exactly once. Paths and
versions can change the numbers. The combined reductions were **86.5%** and **63.1%**.
These measurements exclude other request fields, transport compression and server-side
templates. They establish neither token savings nor faster or more accurate coding.

### Client timing

I ran `python3 scripts/probe_agent_profile.py --timing-pairs 30` on the M4. After the
layout checks, the script alternated base-first and candidate-first order. Each of the
120 timed launches used a fresh CLI process, temporary home and empty working directory.
The timer starts just before launching Codex and stops when the loopback server has read
the first request body. It excludes the model, tool execution and independent grading.

| Configuration | Base p50 / p95 | Short prompt + headless p50 / p95 |
| --- | ---: | ---: |
| Synthetic model | 55.9 / 59.2 ms | 55.7 / 58.6 ms |
| Pinned Astra catalog | 59.5 / 64.2 ms | 57.2 / 58.8 ms |

The large reduction in request bytes bought little extra startup speed on this fixture.
An actual project with many integrations could behave differently. Benchmark that path
before cutting startup features. Any large end-to-end gain must come from elsewhere if
the live client timings look like these.

### What the request contained

1. The migrated sketch still advertised `message_user` on the synthetic model. Disabling
   [experimental user input](codex-rs/core/src/config/mod.rs#L2983) for headless runs left
   two direct functions, `exec_command` and `write_stdin`. The command succeeded and the
   next request preserved the initial input prefix and tool array for all five synthetic
   variants. This is a replay check. Cache hits require provider telemetry.
2. All five catalog requests omitted top-level `tools`. The sketch still sent `functions`,
   `clock` and `collaboration` inside `additional_tools`. The headless settings removed
   `collaboration` using [agents.enabled and multi_agent_v2](codex-rs/config/src/config_toml.rs#L809).
   `functions` and `clock` remained. These runs checked serialization only. The fixture
   did not execute nested Code Mode tools.
3. The combined catalog request still spent **84%** of these bytes on embedded tool
   declarations. Further shortening the base prompt has limited room here. Compare
   actual Code Mode call counts, edit success and cache reuse before spending a patch on
   a different tool interface.

### Reproducible starting overlay

The following is the stock `tools` arm of the probe. Use it in an isolated benchmark home as
`$CODEX_HOME/lean.config.toml` with `codex exec --profile lean --strict-config --json`.
The model, provider, permissions and task come from the controlled runner. For `both`,
add `model_instructions_file` at the top pointing to a file containing
[the probe's prompt](scripts/probe_agent_profile.py#L18). Keep the question tool for
interactive sessions. Include a separate interactive smoke test.

```toml
web_search = "disabled"

[agents]
enabled = false

[tools.experimental_request_user_input]
enabled = false

[features]
multi_agent_v2 = false
goals = false
view_image = false
image_generation = false
apps = false
plugins = false
tool_suggest = false
browser_use = false
computer_use = false
```

The overlay is a test candidate. It does not clear inherited MCP servers, hooks, skills or
other configuration. Run a second fixture with a trusted repository, nested `AGENTS.md`
and a deliberately configured extra tool. Confirm what survived and which instructions
actually reached the model before promoting any preset.
