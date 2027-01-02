# Skel's Own Code (`skel/`)

This directory holds all of Skel's own Rust crates. Every crate in [`codex-rs/`](../codex-rs) is derived from upstream OpenAI Codex (with Skel's patches) and stays in its upstream location so security fixes apply cleanly. The desktop GUI lives in its own Cargo workspace in [`desktop/`](../desktop).

For a full explanation of how these crates work together and how Skel harnesses the model, see [Architecture and Model Harness](../docs/skel/architecture.md).

## Crates

| Folder | Crate | Responsibility |
| --- | --- | --- |
| [`cli`](cli/src/main.rs) | `skel` | Main binary: CLI arguments, profile & config loading, security containment, tool allowlist, custom `read` / `read_skill`, compaction & budgets, crash recovery, worktrees, SSH/detach hosts, and plain/JSONL/TUI/window modes. |
| [`tui`](tui/src/lib.rs) | `skel-tui` | Non-fullscreen [terminal interface](../docs/skel/terminal-interface-design.md#how-the-interface-is-built). Depends on no engine crate—communicates only through `skel-events`. |
| [`events`](events/src/lib.rs) | `skel-events` | Shared event/request protocol between `skel` and interfaces (`skel-tui` in-process, `skel-desktop` over stdio JSONL). |
| [`draw`](draw/src/lib.rs) | `skel-draw` | Pure text renderer for TeX formulas and Mermaid flowcharts/sequence diagrams in the terminal. |
| [`claude-code`](claude-code/src/lib.rs) | `codex-claude-code` | Bridges Anthropic's `claude` CLI as a pure model transport for [Claude plans](../docs/skel/claude-code.md). |
| [`antigravity`](antigravity/src/lib.rs) | `codex-antigravity` | Bridges Google's `agy` CLI over ACP as a pure model transport for [Google AI plans](../docs/skel/antigravity.md). |

## Building and Testing

All crates in `skel/` are members of the Cargo workspace in `codex-rs/`, so run Cargo commands from `codex-rs/`:

```sh
# Build the main skel binary
(cd codex-rs && cargo build --locked -p skel)

# Run unit tests for a single crate
(cd codex-rs && cargo test --locked -p skel)
(cd codex-rs && cargo test --locked -p skel-tui)
(cd codex-rs && cargo test --locked -p skel-events)
(cd codex-rs && cargo test --locked -p skel-draw)
(cd codex-rs && cargo test --locked -p codex-claude-code)
(cd codex-rs && cargo test --locked -p codex-antigravity)
```

> [!NOTE]
> The `.cargo`, `clippy.toml`, `rustfmt.toml`, and `rust-toolchain.toml` files in this folder are symlinks to `../codex-rs/` so editor tooling and `cargo` find them when invoked inside `skel/`. Always edit the originals in `codex-rs/`.
