# How far to strip Codex for a local coding agent

Decision for `e783d554bf` on 13 December 2026 · Apple Silicon first · no upstream merges

**Fork Codex and replace its front end.** Start a small CLI at the
[ThreadManager sample](codex-rs/thread-manager-sample/src/main.rs#L123), keep
`codex-core` intact and leave the TUI and app server out of the build. This is the
shortest path I found to a working agent with an interactive terminal, a batch mode,
sandboxed shell and edits, approvals, cancellation, resume and one explicitly selected
hosted or on-device model. It assumes the two chosen servers can speak Responses.

**For a small independent engine, build a new loop.** That becomes the easier option
when the product requires native support for several incompatible model protocols,
a fundamentally different transcript, or the physical absence of plugins, MCP and
other services inside core. Removing the outer applications is straightforward.
Untangling the engine is a different project.

With no upstream merges, the decision turns on which behavior we must implement
and verify ourselves. The [earlier agent plan](local-coding-agent-plan.md) still
supplies the profiles, workload and evaluation criteria. Use stock Codex as the
control for this fork.

## What Cargo actually reaches

There are **181 workspace packages and 1,138 direct workspace dependency edges** for
Apple Silicon. No workspace path dependency is optional. A runtime feature flag can
skip work while leaving the package graph unchanged.

Each row counts each reachable package once, including the selected roots. The
macOS and Linux columns include regular and build dependencies. The manifests
column includes *all* targets and dev dependencies recursively. It measures
which package directories the original member manifests reference if copied
unchanged. It does not describe a normal build.

| Selected roots | macOS local | Linux local | Manifests | macOS external | Approx. Rust lines in macOS local packages |
| --- | ---: | ---: | ---: | ---: | ---: |
| `codex-cli` | 163 | 163 | 170 | 922 | 1,282,352 |
| `codex-tui` | 155 | 156 | 164 | 902 | 1,238,307 |
| `codex-exec` | 147 | 148 | 156 | 846 | 866,662 |
| **ThreadManager sample** | **114** | **115** | **133** | **826** | **709,636** |
| `codex-core-api` | 113 | 114 | 132 | 826 | 709,100 |
| `codex-core` | 108 | 110 | 131 | 826 | 698,935 |
| **Selected libraries for a new loop** | **48** | **75** | **131** | **639** | **234,288** |
| Same libraries with helper dispatch | 50 | 76 | 131 | 640 | 242,923 |
| Five independent utilities | 5 | 5 | 6 | 82 | 7,233 |

The sample has a runnable entry point. The last three rows still need an application
and its dependencies. External counts are distinct resolved packages, including
multiple versions. Lines approximate the amount of source retained. A linker can
discard unused code. These figures cannot predict startup latency, memory pressure,
model throughput or success rate.

### Why the front end is the right first cut

- [The main CLI](codex-rs/cli/Cargo.toml#L36) has 50 direct workspace dependencies.
  Removing only its TUI edge leaves **154** of 163 packages. Large source savings
  can come from a handful of packages, especially the TUI.
- [Headless exec](codex-rs/exec/Cargo.toml#L28) depends on
  [app-server-client](codex-rs/app-server-client/Cargo.toml#L18), which depends on
  the app server. [Exec starts it in process](codex-rs/exec/src/lib.rs#L1149).
  Removing that edge in the graph saves 29 packages, but the session code needs a
  replacement. The sample already demonstrates that replacement.
- [The sample](codex-rs/thread-manager-sample/Cargo.toml#L13) has one direct Codex
  dependency. [Core API](codex-rs/core-api/src/lib.rs#L66) exposes the thread manager,
  events and store. Its five packages beyond core are the facade itself, helper
  dispatch, the Linux helper package, home discovery and the image extension. It
  retains protocol types without the app-server implementation. Going directly to
  core saves little, especially once helper dispatch is restored.
- Within [core](codex-rs/core/Cargo.toml#L30), deleting **60 of its 78** direct local
  edges individually saves zero packages. Sixteen cuts save one each. The best
  single cut saves three. For example, MCP and hooks also arrive through
  [core-plugins](codex-rs/core-plugins/Cargo.toml#L27), plugins through
  [analytics](codex-rs/analytics/Cargo.toml#L23), and code mode through
  [tools](codex-rs/tools/Cargo.toml#L13) and
  [rollout tracing](codex-rs/rollout-trace/Cargo.toml#L17). These are dependency
  simulations. Editing a manifest alone would leave unresolved Rust imports.

## What I tested in disposable workspaces

| Experiment | Result on macOS arm64 |
| --- | --- |
| Keep 133 packages including the sample | `cargo check -p codex-thread-manager-sample` passed with original Rust sources. Neither the TUI nor the app-server package was present. The nested `app-server/tests/common` support package was required. |
| Replace the sample's handwritten config with the profile loader, omit image registration, and send denial replies to command and patch approval requests | The temporary variant type-checked with exactly the same 940 package IDs. Direct imports of `codex-core` and `codex-protocol` added no transitive packages. |
| Copy the nine library roots with their original member manifests | Cargo resolved the same 687 macOS package IDs as in the larger workspace. Retaining all referenced package directories still took 131 local packages. |
| Remove two Linux-only manifest edges from that copy and retain the resulting 55 packages | `cargo check --lib` passed for all nine roots and again with `codex-arg0`. No Rust source edits were needed for these macOS checks. The edited manifests are unsuitable for Linux as written. |

These were type checks. I did not link a release binary, execute the modified host,
run model calls or establish sandbox, recovery or Linux behavior. The host check
reported an existing unused variable in [responses metadata](codex-rs/core/src/responses_metadata.rs#L425).
The smaller workspaces also reported unused Cargo patches. The experiments left
the checkout's Rust code, manifests and lockfile unchanged.

## What a new agent can actually reuse

The five utilities are `codex-utils-absolute-path`, `codex-utils-process`,
`codex-utils-head-tail-buffer`, `codex-utils-pty` and `codex-file-search`. They
supply path handling, process utilities, bounded output, terminals and file search.
For the nine-root alternative I added `codex-sandboxing`, `codex-execpolicy`,
`codex-api` and `codex-apply-patch`. This is a reasonable starting point for a
custom loop that owns its own credentials, event log, context and tool scheduler.

| Addition to a new loop | macOS local / external | What changes |
| --- | ---: | --- |
| Five utilities | 5 / 82 | Cheap to take independently. No agent behavior. |
| Add sandboxing, policy and API | 30 / 532 | Platform command preparation, Starlark rules and Responses streaming. |
| Add native patching | 48 / 639 | Brings in the executor and its filesystem implementation. |
| Add the existing model provider to those nine roots | 70 / 767 | Includes login, model catalog, AWS auth, secrets, rollout and state. |
| Also take thread store and tool definitions | 78 / 798 | More persistence and schema code. The main turn loop is still missing. |
| Also take the extension API | 85 / 803 | Only 23 fewer external packages than core. |

Three details change the economics of reuse.

1. **The editor is an executor dependency.** [Apply-patch](codex-rs/apply-patch/Cargo.toml#L21)
   alone reaches 45 packages. [Exec-server](codex-rs/exec-server/Cargo.toml#L28)
   already reaches the API, config, skills, sandbox, network proxy and telemetry.
   Only file search, policy and the output buffer add packages to the nine-root
   union beyond patching. For a later split, move the patch library's type imports
   to [file-system](codex-rs/file-system/src/lib.rs#L627). The executor
   [re-exports those types](codex-rs/exec-server/src/lib.rs#L89). Separate the
   [standalone entry point](codex-rs/apply-patch/src/standalone_executable.rs#L75)
   and supply a real sandbox-aware filesystem from the host. The
   [default local filesystem](codex-rs/exec-server/src/local_file_system.rs#L54)
   is unsandboxed. Changing imports alone would lose required functionality.
2. **A sandbox library does not decide when to ask.** [SandboxManager](codex-rs/sandboxing/src/manager.rs#L413)
   helps select and transform commands. [Execpolicy](codex-rs/execpolicy/Cargo.toml#L22)
   evaluates rules. Omitting it saves one local and 77 external packages in this
   combination, at the cost of supplying another policy implementation.
   Core privately [coordinates approvals and retries](codex-rs/core/src/tools/orchestrator.rs#L44)
   and [ties verified edits to permissions](codex-rs/core/src/tools/handlers/apply_patch.rs#L611).
   A custom loop owns that coordination, process cleanup and the behavior after
   interruption. Keeping [arg0 dispatch](codex-rs/arg0/src/lib.rs#L110) for helpers
   brings the nine-root option to 50 local packages.
3. **The loop is private.** [run_turn](codex-rs/core/src/session/turn.rs#L234) takes
   the core session, turn context and MCP startup state. [Tool definitions](codex-rs/tools/src/lib.rs#L1)
   and the [Responses client](codex-rs/codex-api/src/endpoint/responses.rs#L47)
   leave stream assembly, argument validation, scheduling, retry boundaries,
   context management and replay to the new host. Taking more libraries cannot
   recover this logic without adopting core or extracting substantial code.

### Why 48 becomes 131 on disk

Two independent paths pull in most of the extra source. Both are easy to miss
when inspecting a macOS build.

- [Sandboxing has a Linux dependency on Statsig](codex-rs/sandboxing/Cargo.toml#L34)
  for [one helper-pinning decision](codex-rs/sandboxing/src/linux.rs#L254).
  [Statsig](codex-rs/statsig/Cargo.toml#L17) reaches login and the model provider.
  [Login's dev dependencies](codex-rs/login/Cargo.toml#L53) reach core test support.
- [Exec-server references the Linux sandbox](codex-rs/exec-server/Cargo.toml#L80).
  The [Linux test suite](codex-rs/linux-sandbox/Cargo.toml#L45) depends directly on
  core for [execution tests](codex-rs/linux-sandbox/tests/suite/sandbox.rs#L5).

Cutting just one path still leaves 131 referenced packages. Cutting both the
sandboxing-to-Statsig dependency and the Linux sandbox's dev dependency on core
leaves 55. On Linux the first cut alone would reduce the production graph from
75 to 50 in the simulation. To support Linux, inject the helper-pinning choice
while preserving its behavior and move the core-dependent integration tests into
a separate test package. Verify those tests on Linux before claiming portability.

## Development order for the fork

1. **Prove the model contract first.** The [wire enum](codex-rs/model-provider-info/src/lib.rs#L122)
   accepts Responses and rejects Chat Completions. The
   [built-in local providers](codex-rs/model-provider-info/src/lib.rs#L808) use
   Responses too. On each actual server test a streamed tool call, its result
   on the next request, an interrupted stream and context overflow. Keep the
   device profile on loopback and fail closed on server shutdown. If one server
   needs translation, try a bounded adapter. Choose the independent loop if
   multiple backends need their own persistent message semantics or the adapter
   cannot reliably round-trip calls and results.
2. **Build a small host in the existing workspace.** Start from the sample's
   [startup and shutdown](codex-rs/thread-manager-sample/src/main.rs#L123).
   Replace its [hard-coded OpenAI provider and read-only policy](codex-rs/thread-manager-sample/src/main.rs#L235)
   with the [profile selection](codex-rs/exec/src/lib.rs#L431) and
   [ConfigBuilder](codex-rs/core/src/config/mod.rs#L1619) path. Pass both helper
   paths through `ConfigOverrides`. Preserve managed policy, project trust and
   credential storage behavior. Check the sample's
   [bootstrap caveat](codex-rs/thread-manager-sample/src/main.rs#L194).
   Use one foreground thread, explicit provider selection and a minimal terminal
   renderer with JSONL output for batch runs.
3. **Complete the event handling.** The sample
   [exits on approval and input requests](codex-rs/thread-manager-sample/src/main.rs#L518).
   Match the approval ID and turn, prompt the terminal user, send the
   [corresponding decision](codex-rs/protocol/src/protocol.rs#L823), and deny
   unattended requests. Handle interrupt, child exit and bounded shutdown. Use
   [the existing resume path](codex-rs/core/src/thread_manager.rs#L1806). Test a
   denied edit, an interrupted command and a restart after a completed write.
   Require no duplicate writes and no silent change of provider.
4. **Measure before physically pruning.** Run stock exec and the new host on
   the same revisions, prompt, tool definitions, provider and test oracle. Record
   launch to first request, time to first useful edit, peak process-tree memory
   separately from model memory, input and tool bytes, and verified tasks per
   hour. Measure clean and incremental builds separately. The
   [prior loopback timings](local-coding-agent-plan.md#client-timing) only tested
   prompt and configuration changes. They cannot establish a speedup from a fork.
5. **Prune once the host passes.** First restrict build and CI targets. Then
   keep the tested 133-package layout as the starting point for repository
   reduction. Retain nested test support, Cargo workspace settings, patches,
   generated inputs, helper dispatch, licenses and notices. Verify a clean
   release build, package installation and the retained tests. If the remaining
   core is too large for a measured resource budget, compare a new loop on the
   same tasks before paying to extract private core subsystems.

## Reproduce the graph

Run the [graph script](scripts/agent_dependency_graph.py) from this checkout with
Python 3.11+ and Cargo. The first two commands run offline without fetched sources.
The second accepts any union of roots and prints every reachable macOS package.
The last requires a populated Cargo cache for the specified workspace.

```sh
python3 scripts/agent_dependency_graph.py
python3 scripts/agent_dependency_graph.py codex-apply-patch codex-sandboxing codex-api
python3 scripts/agent_dependency_graph.py --trees-at codex-rs
```

I used Cargo 1.99.1. The script reads `cargo metadata --locked --offline --no-deps`,
checks all local edges against [Cargo.lock](codex-rs/Cargo.lock), applies the
target conditions in these manifests and traverses each union of roots. It stops
on unknown local target predicates or optional path dependencies. Linux counts
come from these manifests. For the source estimate it scans `src/**/*.rs`, omits
`tests/`, `tests.rs`, `*_test.rs` and `*_tests.rs`, and includes comments, inline
tests and platform-specific source.

For macOS external counts I ran Cargo's locked, offline dependency tree for each
root set with `--target aarch64-apple-darwin --edges normal,build` after resolving
dependencies. A Chromium submodule fetch for the
[workspace V8 patch](codex-rs/Cargo.toml#L716) failed. I used a temporary copy
excluding the three unrelated workspace members `v8-poc`, `code-mode-host` and
`code-mode-runtime` and their V8-related root entries. None was reachable from
the compared roots. The filtered lock retained 1,502 of 1,530 original package
IDs with zero new IDs. Every measured macOS workspace set matched the original
manifest analysis. The two physically reduced layouts reproduced their respective
package sets. The numbers cover Cargo packages. Runtime helper binaries, packaging
assets and Bazel targets need separate checks.
