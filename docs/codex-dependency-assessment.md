# Skel dependency assessment

14 December 2026 · Skel `702726d802` · [original Codex control](skel/baseline/README.md) at `e783d554bf`

**Keep native Responses and Chat Completions in one engine.** The original
assessment assumed that both servers had to speak Responses for the fork to
pay off. Phase 3 removes that assumption. Adding native Chat changed **zero
Cargo packages, dependency edges or enabled macOS features**. The cost is in
the adapter code and the behavior we have to verify on each route.

## What native Chat costs

The comparison starts with Skel immediately before Phase 3. That version
already understood the Chat configuration but refused dispatch. Comparing
against the stock CLI would also measure replacing the front end. The last
row separates the subsequent `read` change from Chat.

| Revision and change | Direct Skel dependencies | macOS local / external | Linux local | All local manifests | Approx. local Rust lines on macOS |
| --- | ---: | ---: | ---: | ---: | ---: |
| `ba934eb2a7` · Responses dispatch only | 16 | 115 / 826 | 116 | 134 | 712,816 |
| `c66b9825cb` · device Chat | 16 | 115 / 826 | 116 | 134 | 713,929 |
| `7c0dc31e2f` · hosted and device Chat | 16 | 115 / 826 | 116 | 134 | 714,036 |
| `702726d802` · add `read` | 20 | 115 / 826 | 116 | 134 | 714,261 |

- **Dependency identities.** The first three revisions have byte-identical
  Cargo manifests and lockfiles under `codex-rs`. Their normalized macOS
  Cargo trees match line for line, including depth and features. All four
  revisions reach the same 941 package IDs and the same set of enabled
  features per package. The [`read` tool](../skel/cli/src/read.rs) promoted
  `codex-extension-api`, `codex-tools`, `futures` and `serde` to direct
  dependencies. All four were already in the build.
- **Source.** Phase 3 added 1,636 and removed 44 Rust lines across 20 files
  in five existing packages, including tests. The graph script's narrower
  source estimate grew by 1,220 lines. The new [Chat fixture](../scripts/verify_skel_chat.py)
  added another 495 Python lines at `7c0dc31e2f`.
- **Binary size.** Two clean Apple Silicon development builds grew from
  564,389,472 to 565,316,384 bytes between `ba934eb2a7` and `7c0dc31e2f`.
  That is **+926,912 bytes (+0.16%)** for the Phase 3 change. The builds
  emitted identical multisets of package IDs, target names, target kinds
  and features. These unoptimized file sizes cannot predict release size,
  startup, RAM use, token overhead or throughput.
- **Platform coverage.** Linux counts come from target-specific manifest
  traversal. The offline cache lacked `async-broadcast 0.7.2` for the Linux
  Cargo tree. Native Linux builds, external counts and smoke tests remain
  [Phase 4 work](skel-history.md#phase-4-qualify-both-protocols).

### How Chat reuses the existing graph

The following paths already existed before Chat. Arrows are direct local
dependencies. The labels describe the work done inside each package.

```mermaid
flowchart LR
    skel["skel<br/>profiles and policy"] --> core["codex-core<br/>history and tool validation"]
    skel --> cloud["codex-cloud-config"]
    core --> api["codex-api<br/>Responses and Chat"]
    core --> tools["codex-tools"]
    core --> exec["codex-exec-server"]
    api --> client["codex-client"]
    api --> protocol["codex-protocol"]
    client --> http["codex-http-client"]
```

The [Chat endpoint](../codex-rs/codex-api/src/endpoint/chat.rs) reuses
`EndpointSession`, authentication, HTTP transport and telemetry. The
[stream decoder](../codex-rs/codex-api/src/sse/chat.rs) assembles messages and
tool calls. [Core](../codex-rs/core/src/client/chat.rs) projects existing
history and validates a complete batch against the tool catalog before
dispatch. The API package reaches 18 local packages on macOS, including
itself. Neither Core nor the executor is in that set.

**Decision rule.** Keep one persisted history and explicit per-session
routing. Preserve Responses for the built-in OpenAI route. Qualify the
two Chat routes separately for streaming, tool replay, cancellation,
compaction and interrupted writes. Reconsider the loop if a provider
requires incompatible persistent state or cannot preserve those guarantees.
A second wire format alone no longer justifies a second engine.

## Current pruning inventory

The [refreshed graph](skel/dependency-graph.txt) has **131 workspace
packages and 701 macOS workspace edges** since 26 December 2026,
down from 183 and 1,158. Phase 4 route checks use
`codex-model-provider` and `sha2` directly. Both packages were already
in the Skel build. The [Skel manifest list](skel/skel-members.tsv)
names each reachable package and its manifest relative to `codex-rs`.
A 1 marks normal/build reachability for the target. Rows with two zeros
still matter when copying member manifests unchanged.

| Roots | macOS local | Linux local | All local manifests |
| --- | ---: | ---: | ---: |
| Skel | 117 | 118 | 129 |
| Skel and schema generator | 118 | 119 | 130 |
| Skel, schema generator and bubblewrap | 119 | 120 | 131 |

The last row is the whole workspace. Replacing the sample with Skel swapped
one root and added
[`codex-cloud-config`](../skel/cli/src/config.rs) for managed policy
and [`codex-claude-code`](../skel/claude-code/) for hosted proposals.
The latter shares its transport with the standalone probe. The
schema generator is a development root. Count bubblewrap separately only
if shipped. Its vendored files are outside the package count.

The CLI, TUI, exec front end, app server and app-server client implementations
were absent from Skel's production graph and are now deleted. Keep the protocol
types. Two paths mattered when retaining tests. Neither remains.

- Core's dev dependency on
  [`codex-message-board-mcp`](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/message-board-mcp/Cargo.toml#L25)
  retained `codex-app-server-remote-client`. Both were deleted on 26 December 2026.
- Core reaches analytics and plugin archive verification. The latter's
  former [dev dependency](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/plugin-archive-verification/Cargo.toml#L28) on
  `app_test_support` retained the nested `app-server/tests/common` package.

Before the deletion I copied the 135- and 136-package sets into separate scratch workspaces,
kept member manifests intact and removed unused workspace paths and V8
entries from the root manifest. Both resolved offline. After lockfile
reconciliation, their locked macOS Skel trees matched the current tree
including features. Cargo flagged an unused `crossterm` patch, which
has since been removed. These are resolution checks only. Release builds,
test binaries, vendored assets and installed helpers still need verification.

Stock Codex stayed intact through Phase 4. [Phase 6](skel/phase-6.md) then
deleted what this union does not reach. Core stayed whole until
[26 December](skel/decisions.md#keep-core-whole).

## Original Codex control

The following tables describe the starting revision `e783d554bf` on
13 December 2026. The sample and alternative loops were planning controls.
Use the Skel inventory above for current packaging.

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

- [The main CLI](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/cli/Cargo.toml#L36) has 50 direct workspace dependencies.
  Removing only its TUI edge leaves **154** of 163 packages. Large source savings
  can come from a handful of packages, especially the TUI.
- [Headless exec](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/exec/Cargo.toml#L28) depends on
  [app-server-client](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/app-server-client/Cargo.toml#L18), which depends on
  the app server. [Exec starts it in process](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/exec/src/lib.rs#L1149).
  Removing that edge in the graph saves 29 packages, but the session code needs a
  replacement. The sample already demonstrates that replacement.
- [The sample](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/thread-manager-sample/Cargo.toml#L13) has one direct Codex
  dependency. [Core API](../codex-rs/core-api/src/lib.rs#L66) exposes the thread manager,
  events and store. Its five packages beyond core are the facade itself, helper
  dispatch, the Linux helper package, home discovery and the image extension. It
  retains protocol types without the app-server implementation. Going directly to
  core saves little, especially once helper dispatch is restored.
- Within [core](../codex-rs/core/Cargo.toml#L30), deleting **61 of its 79** direct local
  edges individually saves zero packages. Sixteen cuts save one each. The best
  single cut saves three. For example, MCP and hooks also arrive through
  [core-plugins](../codex-rs/core-plugins/Cargo.toml#L27), plugins through
  [analytics](../codex-rs/analytics/Cargo.toml#L23), and code mode through
  [tools](../codex-rs/tools/Cargo.toml#L13) and
  [rollout tracing](../codex-rs/rollout-trace/Cargo.toml#L17). These are dependency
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
reported an existing unused variable in [responses metadata](../codex-rs/core/src/responses_metadata.rs#L425).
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

1. **The editor is an executor dependency.** [Apply-patch](../codex-rs/apply-patch/Cargo.toml#L21)
   alone reaches 45 packages. [Exec-server](../codex-rs/exec-server/Cargo.toml#L28)
   already reaches the API, config, skills, sandbox, network proxy and telemetry.
   Only file search, policy and the output buffer add packages to the nine-root
   union beyond patching. For a later split, move the patch library's type imports
   to [file-system](../codex-rs/file-system/src/lib.rs#L627). The executor
   [re-exports those types](../codex-rs/exec-server/src/lib.rs#L89). Separate the
   [standalone entry point](../codex-rs/apply-patch/src/standalone_executable.rs#L75)
   and supply a real sandbox-aware filesystem from the host. The
   [default local filesystem](../codex-rs/exec-server/src/local_file_system.rs#L54)
   is unsandboxed. Changing imports alone would lose required functionality.
2. **A sandbox library does not decide when to ask.** [SandboxManager](../codex-rs/sandboxing/src/manager.rs#L413)
   helps select and transform commands. [Execpolicy](../codex-rs/execpolicy/Cargo.toml#L22)
   evaluates rules. Omitting it saves one local and 77 external packages in this
   combination, at the cost of supplying another policy implementation.
   Core privately [coordinates approvals and retries](../codex-rs/core/src/tools/orchestrator.rs#L44)
   and [ties verified edits to permissions](../codex-rs/core/src/tools/handlers/apply_patch.rs#L611).
   A custom loop owns that coordination, process cleanup and the behavior after
   interruption. Keeping [arg0 dispatch](../codex-rs/arg0/src/lib.rs#L110) for helpers
   brings the nine-root option to 50 local packages.
3. **The loop is private.** [run_turn](../codex-rs/core/src/session/turn.rs#L234) takes
   the core session, turn context and MCP startup state. [Tool definitions](../codex-rs/tools/src/lib.rs#L1)
   and the [Responses client](../codex-rs/codex-api/src/endpoint/responses.rs#L47)
   leave stream assembly, argument validation, scheduling, retry boundaries,
   context management and replay to the new host. Taking more libraries cannot
   recover this logic without adopting core or extracting substantial code.

### Why 48 becomes 131 on disk

Two independent paths pull in most of the extra source. Both are easy to miss
when inspecting a macOS build.

- [Sandboxing has a Linux dependency on Statsig](https://github.com/ngocdha/Skel/blob/b3f599f969/codex-rs/sandboxing/Cargo.toml#L34)
  for [one helper-pinning decision](https://github.com/ngocdha/Skel/blob/b3f599f969/codex-rs/sandboxing/src/linux.rs#L254).
  [Statsig](https://github.com/ngocdha/Skel/blob/b3f599f969/codex-rs/statsig/Cargo.toml#L17) reaches login and the model provider.
  [Login's dev dependencies](../codex-rs/login/Cargo.toml#L53) reach core test support.
- [Exec-server references the Linux sandbox](../codex-rs/exec-server/Cargo.toml#L80).
  The [Linux test suite](../codex-rs/linux-sandbox/Cargo.toml#L45) depends directly on
  core for [execution tests](../codex-rs/linux-sandbox/tests/suite/sandbox.rs#L5).

Cutting just one path still leaves 131 referenced packages. Cutting both the
sandboxing-to-Statsig dependency and the Linux sandbox's dev dependency on core
leaves 55. On Linux the first cut alone would reduce the production graph from
75 to 50 in the simulation. To support Linux, inject the helper-pinning choice
while preserving its behavior and move the core-dependent integration tests into
a separate test package. Verify those tests on Linux before claiming portability.

## Reproduce the graph

Use Python 3.11+ and the pinned Cargo 1.101.0 for the refresh. The
[original control](skel/baseline/README.md) used Cargo 1.99.1.
Run these offline from the repository root.

```sh
python3 scripts/agent_dependency_graph.py
python3 scripts/agent_dependency_graph.py --members skel
python3 scripts/agent_dependency_graph.py --members skel codex-config-schema codex-bwrap
git diff --exit-code ba934eb2a7 7c0dc31e2f -- 'codex-rs/**/Cargo.toml' codex-rs/Cargo.toml codex-rs/Cargo.lock
```

The [script](../scripts/agent_dependency_graph.py) checks package IDs and paths
from `cargo metadata --locked --offline --no-deps` against the workspace
and compares local edges with [Cargo.lock](../codex-rs/Cargo.lock). It stops
on unknown local target conditions, optional path dependencies or ambiguous
names. The source estimate sums `src/**/*.rs`, excluding `tests/`, `tests.rs`,
`*_test.rs` and `*_tests.rs`. It includes inline tests, comments and platform
code. Use the same roots for each revision.

For external counts, use a populated Cargo cache. Before Phase 6, the full
workspace depended on a [V8 patch](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/Cargo.toml#L716) with an unavailable
Chromium submodule. I used the [direct-tool projection](skel/baseline/README.md#reproduce-the-build)
in disposable archives. Only the root entries for `v8-poc`, `code-mode-host`,
`code-mode-runtime` and V8 were removed. The new projected locks kept 1,503
of 1,531 IDs, adding none. The script also checks that every measured local
macOS set matches the unmodified workspace.

```sh
set -eu
mkdir -p .local-control
audit=$(mktemp -d "$PWD/.local-control/graph.XXXXXXXX")
for ref in ba934eb2a7 c66b9825cb 7c0dc31e2f 702726d802; do
  dir="$audit/$ref"
  mkdir "$dir"
  git archive "$ref" codex-rs .cargo | tar -xf - -C "$dir"
  (
    cd "$dir/codex-rs"
    sed -E '/"code-mode-(host|runtime)"|"v8-poc"|^v8 =/d' Cargo.toml > Cargo.filtered
    mv Cargo.filtered Cargo.toml
    cargo tree --offline -p skel --target aarch64-apple-darwin -e normal,build >/dev/null
    cargo tree --offline --locked -p skel --target aarch64-apple-darwin \
      -e normal,build --prefix depth --format '{p}|{f}' > ../tree.txt
    sed -E 's@ \(/.*\)\|@ (workspace)|@g' ../tree.txt > ../normalized.txt
  )
done
cmp "$audit/ba934eb2a7/normalized.txt" "$audit/c66b9825cb/normalized.txt"
cmp "$audit/ba934eb2a7/normalized.txt" "$audit/7c0dc31e2f/normalized.txt"
python3 scripts/agent_dependency_graph.py --trees-at "$audit/702726d802/codex-rs"
```

The first three normalized trees had SHA-256
`3a1d591f6c2a61776af867e5b01a80dd224befbc6b5f53e0a3b40ef17a045dd0`.
The `read` revision changed the direct edges. Its tree had SHA-256
`6368c2c948814f03711bfc62f143438c30aaf880ade26a0da2fa13e5a400a4f6`.

For the file-size check, use fresh target directories. Reusing one across
archives can cause Cargo to reuse stale outputs when archive timestamps
predate the build. The binaries stay in the disposable directories.

```sh
for ref in ba934eb2a7 7c0dc31e2f; do
  (
    cd "$audit/$ref/codex-rs"
    export CARGO_TARGET_DIR="$audit/$ref/target"
    export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=6
    cargo build --offline --locked -p skel --message-format=json > ../build.jsonl
    wc -c "$CARGO_TARGET_DIR/debug/skel"
  )
done
```
