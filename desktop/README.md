# Skel Desktop Window (`desktop/`)

`skel-desktop` is Skel's native desktop application for Linux (Wayland/X11) and macOS (Apple silicon). It is a pure GUI frontend: all model communication, tool execution, sandboxing, and session storage are handled by `skel --window` child processes over a line-delimited JSON protocol defined in [`skel/events`](../skel/events/src/window.rs).

For end-user installation and usage instructions, see [The Desktop Window](../docs/skel/desktop.md). For the architectural rationale behind separating the window from the engine, see [Design Decisions — Desktop Window](../docs/skel/decisions.md#desktop-window).

## Workspace Layout

`desktop/` is its own Cargo workspace (separate from `codex-rs/`) and depends on only one crate from Skel: `skel-events`.

| Path | Role |
| --- | --- |
| [`src/main.rs`](src/main.rs) | Entry point, CLI flag handling (`--engine`, folder argument), and Rune GUI application bootstrap. |
| [`src/app.rs`](src/app.rs) | Top-level application state: multi-session management, project list, sidebar rail, and window lifecycle. |
| [`src/engine.rs`](src/engine.rs) | Spawns and supervises `skel --window` child processes and decodes `skel-events` JSONL streams. |
| [`src/talk.rs`](src/talk.rs), [`src/turns.rs`](src/turns.rs), [`src/feed.rs`](src/feed.rs) | Active session state, turn history, streaming answers, approvals, and message queuing. |
| [`src/changes.rs`](src/changes.rs), [`src/review.rs`](src/review.rs), [`src/commit.rs`](src/commit.rs) | Git diff viewer, inline review comments, worktree apply-to-checkout, and commit helpers. |
| [`src/pasted.rs`](src/pasted.rs), [`src/prompts.rs`](src/prompts.rs), [`src/offers.rs`](src/offers.rs) | Pasted image & long-text chip handling, saved `/prompt` snippets, and `@file` / `/command` / `/skill` completion. |
| [`src/side_chat.rs`](src/side_chat.rs) | Ephemeral read-only forked side chats. |
| [`src/panel.rs`](src/panel.rs), [`src/bin/skel-panel.rs`](src/bin/skel-panel.rs) | Extension panel host and protocol bridge. |
| [`src/view/`](src/view/mod.rs) | UI rendering components (composer, diff view, approvals, settings, sidebar, footer, dialogs). |

## Building and Testing

Run Cargo commands inside `desktop/`:

```sh
# Build the desktop binary
(cd desktop && cargo build --locked)

# Run desktop unit and integration tests
(cd desktop && cargo test --locked)

# Package a release bundle (builds both skel and skel-desktop into dist/)
python3 scripts/package_skel.py --desktop
```

To run the desktop window against a locally built `skel` binary:

```sh
(cd codex-rs && cargo build --locked -p skel)
(cd desktop && cargo run --locked -- --engine ../codex-rs/target/debug/skel)
```

For offline end-to-end verification of the window protocol and GUI behavior, see [Testing](../docs/skel/testing.md).
