# Responses control record, 13 December 2026

It is not kept up to date: see [Testing](../testing.md) for how Skel is checked now. The comparison with stock Codex that
this was made for has been dropped.

The source control is revision `e783d554bf5d22ceae0503ac223119072b65203e`.
[Inventory](inventory.json) records rustc and Cargo 1.99.1, the original
lock hash, all 181 workspace member paths, four root closures and the
installed 0.177.4 application and helper paths and hashes. The earlier plan
measured installed 0.177.1. The stock traces here use the **source build**.

Cargo's full workspace fetch stalled on Chromium's abseil-cpp submodule
and reported a SecureTransport error. The direct-tool projection omitted
`v8-poc`, `code-mode-host`, `code-mode-runtime` and the root V8 entries in a
disposable copy. Its lock retained 1,502 of 1,530 package IDs with zero new
IDs. Its SHA-256 was
`4ccc214293d6acbbf91f13bb9b0cd01595d48b485272262ce530faf79db94b79`.
Adding the host changed only the `codex-local` package entry in each lock.
The original checkout retains the V8 packages. Neither projected binary
ships a Code Mode host. Stock Astra traces check serialization only.

## Reproduce the build

The measured binaries were kept in `.local-control/bin/` on the machine that made
them, a folder that Git ignores.
The pinned archive, original lock (`base.lock`), projected manifest and lock
(`stock.toml`, `stock.lock`) and direct-tool Cargo cache were there
under `.local-control/` as well.
To reproduce on macOS from the repository root, use a new isolated directory.

```sh
set -eu
base=e783d554bf5d22ceae0503ac223119072b65203e
mkdir -p .local-control
control=$(mktemp -d "$PWD/.local-control/rebuild.XXXXXXXX")
git archive "$base" | tar -xf - -C "$control"
rs="$control/codex-rs"
cp "$rs/Cargo.lock" "$control/base.lock"
sed -i '' -E '/"code-mode-(host|runtime)"|"v8-poc"|^v8 =/d' "$rs/Cargo.toml"
export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_DEBUG=0
export CARGO_PROFILE_RELEASE_OPT_LEVEL=0 CARGO_PROFILE_RELEASE_CODEGEN_UNITS=64
cargo build --release --manifest-path "$rs/Cargo.toml" -p codex-cli --bin codex
cp "$rs/Cargo.lock" "$control/stock.lock"
cp "$rs/target/release/codex" "$control/codex"
git archive 8b0e55590d codex-rs/local | tar -xf - -C "$control"
sed -i '' '/^    "lmstudio",/a\
    "local",
' "$rs/Cargo.toml"
cargo build --release --manifest-path "$rs/Cargo.toml" -p codex-local
cargo test --locked --release --manifest-path "$rs/Cargo.toml" -p codex-local
stock="$control/codex"
agent="$rs/target/release/local-agent"
```

The first build of each projection allows Cargo to reconcile the member
list. Check the resulting package identities against the original before
using another build for comparisons. The [verification commands](../testing.md#verify-without-a-model)
accepted both paths at the time. For a full workspace with V8 available, use the normal
locked commands instead. The original graph was recorded with
[freeze_agent_control.py](https://github.com/ngocdha/Skel/blob/c07787bb03/scripts/freeze_agent_control.py),
which needs the stock CLI's crates and is no longer here.

## Observations on Apple Silicon

| Measurement | Stock control | Thin host |
| --- | ---: | ---: |
| File size in bytes | 1,013,373,992 | 554,568,608 |
| Fresh home to first POST, ms | 684.6 | 4,527.9 |
| Same home, second process, ms | 102.7 | 100.2 |
| First process waiting for model, RSS KiB | 163,312 | 109,536 |
| Second process waiting for model, RSS KiB | 163,632 | 111,200 |
| macOS normal and build workspace packages | 163 | 115 |
| Linux normal and build workspace packages | 163 | 116 |
| All manifest references including tests | 170 | 134 |

The stock build took 343.46 seconds including fetches in an empty target
directory. A comment edit to the disposable stock CLI entry point followed
by an offline rebuild took 16.51 seconds. The release profile used the
unoptimized overrides above for iteration. The linker warned about large
unwind tables. These sizes and single startup samples cannot establish
release performance. The first thin launch was unusually slow. OS caches
were uncontrolled and other compilation was in progress. RSS is the main
process only, sampled 250 ms after the fixture read the first POST.

| Preserved executable | SHA-256 |
| --- | --- |
| `.local-control/bin/codex` | `8b254270fd5d2afb04209c5b6079c973841bc8f0ab7d9aeefc77e366be05bdba` |
| `.local-control/bin/local-agent-baseline` | `c9cd22110ec7f2dd9eab6fc92627c94c72e21a8a0df06fbf4885694206efe425` |

The measured thin binary was preserved as `local-agent-baseline` when
`.local-control/bin/local-agent` was rebuilt with Studio authentication.

[Stock graph](graph.txt) and [thin graph](local-graph.txt) count workspace
packages. The latter matched locked offline Cargo tree on macOS. It keeps
the app-server protocol and exec-server helpers. It excludes the TUI, CLI,
exec frontend, app-server implementation and app-server client. Linux counts
are manifest analysis only.

## Evidence and remaining checks

- [Stock](stock-suite.jsonl) and [thin](local-suite.jsonl) traces retain
  ordered request shapes and event types. Two repairs passed independently
  before and after fresh-process resume. No patch replayed. Two denied
  patches left all worktree bytes unchanged. Stock returned 0 after the
  fixture's final answer on denial. The thin host returned 3. A delayed child
  exited on interrupt. Invalid configuration produced zero model requests.
  Overflow and a truncated stream failed as expected.
- The thin PTY case approved a patch, a harmless command and a turn-scoped
  permission. An unwanted inherited MCP command stayed dormant. A trusted
  project model override was rejected. The copied binary reproduced the
  request and event sequences outside the target directory.
- [Stock](stock-profile.jsonl) and [thin](local-profile.jsonl) profile probes
  used three timing pairs for supported fixtures. [Stock](stock-startup.jsonl)
  and [thin](local-startup.jsonl) startup samples use a new process each time.
- The original scripted run used no hosted credential, paid inference or
  model download. The [subsequent live Studio run](nanbeige.md) used
  Nanbeige4.3-3B Q8_0 with both clients. Installed credential-store behavior,
  optimized builds and Linux execution were open then.
