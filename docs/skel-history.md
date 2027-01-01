# Skel plan history

The finished phases of the [development plan](skel-plan.md), moved here on
18 December 2026 so the plan holds only the work ahead. Each section is as it
stood when its phase finished. The plan keeps a short entry under each old
heading, so links to those headings still land on the right phase.

Finished: [0](#phase-0-freeze-the-control) · [1](#phase-1-replace-the-front-end) ·
[1.5](#phase-15-clean-up-repository-metadata) · [2](#phase-2-separate-protocol-from-location) ·
[2.5](#phase-25-unify-skel-product-identity) · [2.6](#phase-26-prototype-claude-subscription-inference) ·
[3](#phase-3-implement-chat-completions) · [3.5](#phase-35-integrate-the-claude-cli-adapter) ·
[4](#phase-4-qualify-both-protocols) · [6](#phase-6-remove-unused-applications)

## Phase 0. Freeze the control

1. Preserve the base revision, toolchain, lockfile, build flags and release binary
   outside the future deletion set. Record the actual hash and helper paths. The
   [original experiment](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#what-i-reproduced) used the installed `0.177.1` CLI and
   a mock Responses server. Repeat it against a pinned build. If the unrelated V8
   fetch blocks Cargo, use the [verified temporary projection](codex-dependency-assessment.md#reproduce-the-graph)
   for direct-tool runs and explicitly record the missing Code Mode host.
2. Save `python3 scripts/agent_dependency_graph.py` output, the complete member
   paths from Cargo metadata, per-target normal/build closures, all-target and
   test references, and installed helpers. Snapshot cold and warm startup, idle
   memory, binary size, clean build and incremental edit-build time.
3. Extend the [loopback probe](../scripts/probe_agent_profile.py) with an explicit
   executable and CLI-specific argument builders. Keep the stock harness usable
   after pruning. Save sanitized requests and event sequences for text, tool call,
   tool result, denied edit, overflow, disconnect and resume. Include a trusted
   fixture with nested `AGENTS.md`, a dirty file and an unwanted inherited tool.
4. Build the external verifier and a tiny failing-test repository. Keep secrets,
   solutions and the verifier out of the writable test tree. Distinguish protocol,
   model, command and verifier failures. Reproduce both passing and failing controls
   twice before relying on a comparison.

## Phase 1. Replace the front end

1. Create `codex-rs/skel` as a workspace member. Keep the stock CLI buildable.
   Port the [sample initialization](https://github.com/ngocdha/Skel/blob/b5821fcbb3b86b250e1ee0419966e48f5b439ef9/codex-rs/thread-manager-sample/src/main.rs#L123)
   and shutdown, including `arg0_dispatch_or_else`, both executable paths, local
   environments, state DB, thread store and project instructions. Start with no
   optional extension registrations. Preserve required managed policy.
2. Replace the [hard-coded provider and read-only configuration](https://github.com/ngocdha/Skel/blob/b5821fcbb3b86b250e1ee0419966e48f5b439ef9/codex-rs/thread-manager-sample/src/main.rs#L235)
   with [profile selection](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/exec/src/lib.rs#L431), `LoaderOverrides`,
   [ConfigBuilder](../codex-rs/core/src/config/mod.rs#L1584) and `ConfigOverrides`.
   Test the [auth bootstrap difference](https://github.com/ngocdha/Skel/blob/b5821fcbb3b86b250e1ee0419966e48f5b439ef9/codex-rs/thread-manager-sample/src/main.rs#L194)
   between development and installed builds. Respect the credential store and
   trust decision. Validate the final destination before starting integrations.
3. Read stdin or a terminal prompt, start one thread and consume `next_event`.
   Replace the [sample's abort-on-request behavior](https://github.com/ngocdha/Skel/blob/b5821fcbb3b86b250e1ee0419966e48f5b439ef9/codex-rs/thread-manager-sample/src/main.rs#L518)
   with prompts for command, patch and permission requests. Reply using the
   [matching IDs and decision types](../codex-rs/protocol/src/protocol.rs#L823).
   Deny unattended escalation, handle closed stdin and reject unsupported
   requests explicitly. Reserve batch stdout for versioned JSONL. Send human
   diagnostics to stderr. Distinguish success, failure, denial and cancellation.
4. Submit `Op::Interrupt` on Ctrl-C, stop outstanding tools, drain terminal events
   and bound shutdown. Exercise [resume from history](../codex-rs/core/src/thread_manager.rs#L1768)
   in a fresh process. Include a startup or config error before the first model
   request. Verify the final diff and actual test result on a Responses model.
   Run the same job through stock exec with matching permissions and model.

**Exit check.** On a clean machine the host runs with the TUI and app-server
implementations absent from its dependency tree. A denied edit changes no bytes,
a delayed shell child exits on cancellation and a completed write survives one
restart exactly once. Keep the stock CLI intact through Phase 4.

## Phase 1.5. Clean up repository metadata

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

## Phase 2. Separate protocol from location

1. Implement [the four routes](skel/decisions.md#responses-and-chat-completions) with existing
   `model_providers` entries. In [model-provider-info](../codex-rs/model-provider-info/src/lib.rs#L115)
   add `WireApi::Chat` with spelling `"chat"`. Keep `"responses"` as the default.
   Update display, deserialization, validation, JSON Schema, the
   [negative test](../codex-rs/model-provider-info/src/model_provider_info_tests.rs#L201)
   and any docs claiming Chat is unsupported. Keep built-in provider IDs stable.
   Do not silently reinterpret the retired `ollama-chat` alias.
2. Audit all exhaustive matches, including the [remote thread config test encoder](https://github.com/ngocdha/Skel/blob/f0ee005472/codex-rs/config/src/thread_config/remote.rs#L336).
   Local profiles are sufficient for v1. Make unsupported remote conversion
   explicit and keep unknown remote values invalid. If remote configuration is
   retained for Chat, add a new protobuf enum value and regenerate bindings,
   preserving the old numbers. Run `just write-config-schema` and review the
   [generated fixture](../codex-rs/core/config.schema.json).
3. Resolve the wire API, approved base URL, auth source, model, capabilities and
   window once after config layering. Validate the route before reading the
   selected credential. Pin the result for the thread. Derive
   protocol limits in [provider capabilities](../codex-rs/model-provider/src/capabilities.rs#L46)
   and check them before [tool planning](../codex-rs/core/src/tools/spec_plan.rs#L159)
   and [prewarming](../codex-rs/core/src/session/startup_prewarm.rs#L311). Explicit
   incompatible settings should explain the conflict before any network access.
4. Keep [Responses request construction](../codex-rs/core/src/client.rs#L1084) and
   its current transport branch. Test HTTP and the existing WebSocket-to-HTTP
   fallback on an eligible hosted route. For stateless device Responses use full
   history, direct tools and local compaction. Add a separate dispatch arm for
   Chat that returns a clear unsupported error until phase 3 passes.

**Exit check.** Golden requests for supported Responses profiles retain their
item order, headers, tools and continuation semantics. A missing wire selection
preserves Responses. A typo, disallowed destination or unsupported combination
issues zero requests. No startup task attempts the other API.

## Phase 2.5. Unify Skel product identity

1. Build the `skel` package and executable from `codex-rs/skel`. Use `skel`
   in help, errors and the request originator. Name the private maintenance
   package `skel-monorepo`.
2. Default to `~/.skel` and allow an absolute `SKEL_HOME` override. Map the
   selected directory to the engine's home and SQLite paths inside the process.
   Leave earlier homes untouched. Document how to select an existing home.
3. Update the [guide](skel/README.md), scripts and contributor links.
   Preserve historical traces, upstream attribution and Codex engine names.

Skel leaves earlier homes and sessions in place. To reuse an existing preview
home, explicitly set `export SKEL_HOME="$HOME/.local-agent"` or use the absolute
path previously assigned to `LOCAL_AGENT_HOME`. Skel ignores that old variable.

**Exit check.** Verify CLI identity, home isolation and Responses fixture
parity against the frozen records. Keep stock Codex intact until Phase 4 passes.

## Phase 2.6. Prototype Claude subscription inference

Use the [standalone Rust probe](../tools/claude-probe/) in a disposable workspace.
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

**Exit check.** Publish a [local go/no-go report](skel/claude-probe.md)
with sanitized evidence. Distinguish fixture checks from live qualification.
Require verified subscription-only usage, prompt control, no independent
coding tools, reliable parsing, correct repair and replay, and no duplicate
effects or silent fallback. Document overhead and limitations. Phase 3 is
independent. Defer Phase 3.5 if any check fails or remains unverified.

## Phase 3. Implement Chat Completions

1. Recover test cases from the parent of removal commit `d2394a2494`. Inspect
   `codex-rs/codex-api/src/{requests,endpoint,sse}/chat.rs` and the old
   `core/tests/chat_completions_{payload,sse}.rs` at `9257d8451c` with `git show`.
   Port cases for grouping calls, fragmented arguments and multiple calls. The
   old decoder completed at `stop` before optional usage, accepted a bare
   terminator and mapped `length` to context overflow. Replace those behaviors
   with the [stream rules](skel/decisions.md#stream-completion-and-recovery) in the plan.
2. Add typed Chat request, endpoint and stream modules in `codex-api`. Keep
   conversion from core's [Prompt](../codex-rs/core/src/client_common.rs#L26) in
   `core/src/client/chat.rs`. Pass the resulting types to the API crate so the
   lower layer never imports core. Reuse [EndpointSession](../codex-rs/codex-api/src/endpoint/session.rs#L125)
   for auth, HTTP, timeouts and request telemetry. Allow only route-approved
   headers, parameters and credentials.
3. Implement message and tool conversion, the JSON patch wrapper, request caps
   and bounded parsing of server-sent events (SSE). Test serialized requests
   against fixtures before enabling dispatch. Add the Chat arm at
   [open_model_response](../codex-rs/core/src/client.rs#L3016).
   Return an [OpenedModelResponse](../codex-rs/core/src/client.rs#L3014) with the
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

## Phase 3.5. Integrate the Claude CLI adapter

**Passed on macOS arm64, 14 December 2026.** The [live probe and Skel results](skel/claude-probe.md)
cover the Phase 2.6 prerequisite and the integrated repair. The [Claude verifier](../scripts/verify_skel_claude.py)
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

## Phase 4. Qualify both protocols

**Done, 17 December 2026.** Commit `6c9397f1e2` is tagged `skel-phase4`.
The [control record](skel/phase-4.md#phase-4-control) has its hashes, results
and startup measurements. The [four local routes](skel/phase-4.md#phase-4-qualification)
have fixture coverage. [Nanbeige on llama.cpp](skel/device-nanbeige.md)
completed a live read, repair and cold resume on both device APIs, then
repeated it three times under build pressure. A write-enabled inspection
changed the fixture in the first trial. Replays traced it to the model
repairing a failing test after a loose read request, inside the permitted
workspace. Device Chat now requests token usage so compaction starts on
time. [Qwen3.5-4B](skel/device-qwen.md) passed the same trial on both
device APIs on 15 December and is now the default local test model. On
16 December, Qwen on both device APIs and [DeepSeek Flash](skel/deepseek-verification.md#verify-deepseek-responses)
passed again on the code with the context reset fix, and the
[suite](skel/testing.md#linux-ci) passed on native x86-64 Linux. The
[failure matrix](skel/phase-4.md#failure-matrix) is closed with fixtures. An approved
[interactive repair](skel/phase-4.md#live-repairs-at-the-interactive-prompt)
passed live on both release routes. After a declined one the sandbox held,
but Qwen repeated blocked commands without end.

The [sandbox review](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#development-sequence) due at this phase boundary was put
off. The last one reached upstream `d073668a91`. Codex had 56 newer commits on
17 December, three of them in sandbox or network code: `640b7d7031`,
`5158940af5` and `f0f8af0cac`. The tag does not include them. Reviews on 20,
21 and 24 December caught up to upstream `968b740042`; the
[changelog](../CHANGELOG.md) lists what each one ported, deferred or skipped.

The exit check passed with these limits. Live repairs on both release routes
ran on macOS only. Linux has the release build, the fixtures and the sandbox
tests. [Device network checks](skel/device-nanbeige.md#device-network-checks)
block every other connection during startup, reads, an outage and resume on
macOS. During live repairs connections were [sampled](skel/device-qwen.md#network-check-during-repair),
so a brief one could be missed.

1. Run the [failure matrix](skel/decisions.md#qualification-matrix) on all four routes using
   loopback fixtures. Then test a pinned live provider/model for each advertised
   combination. That means the release routes: device Responses and custom
   hosted Responses. The built-in OpenAI route needs fixtures only. Live Chat
   checks are optional while Chat work is [paused](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#chat-work-is-paused).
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
   The [Linux workflow](skel/testing.md#linux-ci) does this on GitHub's
   runner when started by hand. Its development-build suite passed on native
   x86-64 on 16 December 2026, in [run 49753413752](https://github.com/ngocdha/Skel/actions/runs/49753413752).
   The release build passed on 17 December 2026, in [run 49970949982](https://github.com/ngocdha/Skel/actions/runs/49970949982).
5. [Responses temperature](skel/routes.md#set-the-responses-temperature)
   is implemented for the Phase 9 prompt comparisons. Fixtures cover omission,
   explicit zero, retries and visible rejection without dropping the field.
   The [Qwen probes](skel/device-qwen.md#responses-temperature-probes)
   passed on llama.cpp. [DeepSeek](skel/deepseek-verification.md#verify-deepseek-responses)
   accepted explicit zero. Those are the release routes. Before advertising another
   server, probe it and record its model, requested value or server default, and result.
6. Freeze the qualified build, fixtures, dependency graph, startup and memory
   measurements as the control for Phases 6 and 5. Tag the commit. The tag is
   the rollback point for every deletion. Done as `skel-phase4`.

### Subscription-only qualification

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
Count it with a [write-enabled inspection control](skel/device-nanbeige.md#write-isolation)
and report the rate. It does not block the exit check.
The live ChatGPT and Claude checks are not required. Their fixtures must
still pass. Require a passing native Linux build and smoke record
before removing any stock Codex component. Block removal until its replacement passes its fixtures.

## Phase 6. Remove unused applications

**Complete on 17 December 2026.** The
[Phase 6 record](skel/phase-6.md) has the results, the retired tests and
what is left. It supersedes the steps below where they differ: 73 tests were
retired without a helper, and `app-server/tests/common` went too.

**Runs after Phase 4 and before Phase 5.** This was decided on 16 December
2026. It replaces the split that held the optional runtimes until after
Phase 5. [Core stays whole](skel/decisions.md#keep-core-whole). Delete in two commits, so that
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

**Rehearsed on macOS and Linux on 17 December 2026.** The [record](skel/phase-6-prep.md)
lists all 46 crates, the test results and what is still open. It adds three
things to the steps below. `codex-chatgpt` and `codex-message-history` go too,
commit 1 must also fix the Nextest configuration, and three crates besides Core
have tests that stop passing.

1. **Save the stock control.** Build stock Codex at `e783d554bf` on the machine
   that will run the Phase 9 comparison. Start it once, record its hash and keep
   it outside the repository. The [baseline build](skel/baseline/README.md)
   is for macOS and has no Code Mode host. The binary no longer has to run
   against DeepSeek before anything is deleted, because Git can always restore
   the source. Capture the [stock exec event mapping](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#measurements-and-release-rule)
   while that crate is still here.
2. **Record Core's test results first.** Run Core's integration tests with the
   old binaries built and save the results. Without this record, an old failure
   looks like one the deletion caused. Done on [macOS](skel/phase-6-prep.md#test-results)
   and [Linux](skel/phase-6-prep.md#linux-results). 296 of 15,763 tests already
   fail on macOS and 304 of 15,975 on Linux, mostly because the Code Mode host was
   not built. An [earlier check](https://github.com/ngocdha/Skel/pull/9) had
   reported seven.
3. **Establish the retained set.** Run
   `python3 scripts/agent_dependency_graph.py --members skel codex-config-schema codex-bwrap`.
   Use `skel` as the product root. The [schema generator](../codex-rs/config-schema/src/main.rs#L21)
   is a development root and [bubblewrap](https://github.com/ngocdha/Skel/blob/c07787bb03/codex-rs/bwrap/build.rs#L14) is a shipped
   helper. Add roots for any other helper or retained test. The
   [script](../scripts/agent_dependency_graph.py) lists the full manifest union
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
   crates](skel/phase-6-prep.md#tests-the-deletion-breaks) stop passing, not
   counting Code Mode. CI runs only Core's library tests and would
   stay green. Move the tests that cover behavior Skel relies on to a small
   helper binary, starting with the [shared test setup](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/core/tests/common/test_codex.rs#L1080).
   List the rest as retired, each with a reason.
6. **Delete the outer applications.** Retire the sample once its checks are covered by Skel.
   Remove the crates in the first commit along with their benches, packaging,
   `justfile` recipes and launch scripts. Preserve
   `app-server-protocol`, [`app-server/tests/common`](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/app-server/tests/common/Cargo.toml)
   and other referenced test descendants. Core tests still reach
   [`codex-app-server-remote-client`](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/message-board-mcp/Cargo.toml#L25)
   through `codex-message-board-mcp`. Remove an unneeded parent manifest
   independently of a retained child directory.
7. **Delete the optional runtimes.** Skel refuses the Code Mode features and
   [gives every catalog model direct tools](skel/routes.md#models-that-skel-knows). This step used to
   wait for a live repair on a Code Mode model. The
   [ChatGPT suite](skel/phase-4.md#phase-4-qualification) did that on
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
