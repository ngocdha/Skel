# Contributing to Skel

Part of [Skel Documentation](skel/README.md) · Next: [Testing and Verification](skel/testing.md)

Thank you for contributing to Skel. Report bugs and suggest features in the [issue tracker](https://github.com/ngocdha/Skel/issues). To report a security vulnerability privately, follow [SECURITY.md](../SECURITY.md).

---

## Before You Start

Before changing the agent's behavior, read:

- [Architecture and Model Harness](skel/architecture.md) — how the crates fit together and how Skel harnesses the model
- [Design Decisions](skel/decisions.md) — dated architectural trade-offs and constraints
- [The Plan](skel-plan.md) — what is actively planned
- [Upstream Codex Policy](skel/upstream.md) — Skel takes only selected security fixes from upstream OpenAI Codex; do **not** port upstream Codex features

---

## Repository Layout

| Directory | Workspace | What lives here |
| --- | --- | --- |
| [`skel/`](../skel/README.md) | `codex-rs` | Skel's own Rust crates (`skel`, `skel-tui`, `skel-events`, `skel-draw`, `codex-claude-code`, `codex-antigravity`) |
| [`desktop/`](../desktop/README.md) | `desktop` | Native Linux/macOS desktop GUI (`skel-desktop`), depending only on `skel-events` |
| [`codex-rs/`](../codex-rs) | `codex-rs` | Modified OpenAI Codex engine (kept in upstream paths so security patches apply cleanly) |
| [`docs/`](skel/README.md) | — | User guides, configuration reference, architecture docs, and verification logs |
| [`scripts/`](../scripts/README.md) | — | Offline verification fixtures, CI checks, packaging scripts, and live qualification scripts |

---

## Local Development Workflow

`rustup` automatically selects the pinned Rust toolchain (`1.101.0`) inside `codex-rs/` and `skel/`.

### Working on `skel/` (CLI, TUI, events, draw, bridges)

Run Cargo commands inside `codex-rs/`:

```sh
# Build the CLI binary
(cd codex-rs && cargo build --locked -p skel)

# Run unit tests for Skel's own crates
(cd codex-rs && cargo test --locked -p skel -p skel-tui -p skel-events -p skel-draw -p codex-claude-code -p codex-antigravity)

# Run the core offline smoke fixture against your build
python3 scripts/verify_skel.py --cli skel --binary codex-rs/target/debug/skel
```

### Working on `desktop/` (GUI window)

Run Cargo commands inside `desktop/`:

```sh
# Build and test the desktop app
(cd desktop && cargo test --locked)

# Launch the desktop app against a freshly built skel binary
(cd codex-rs && cargo build --locked -p skel)
(cd desktop && cargo run --locked -- --engine ../codex-rs/target/debug/skel)
```

### Working on `codex-rs/` or verification fixtures

Run the full offline test suite before opening a pull request:

```sh
python3 scripts/test_skel.py
```

`test_skel.py` validates markdown links, workflow rules, all offline Python fixtures, changed crates (including all three Stateright formal models), and the Core library. Add `--integration` to also run Core's integration tests. No check in `test_skel.py` contacts a live model or uses any API key.

### Documentation and Link Checks

Whenever you add or edit Markdown files, run the link checker before committing:

```sh
python3 scripts/check_links.py
```

`check_links.py` verifies every relative file link and `#heading` / `<a id>` anchor across all tracked Markdown files outside `codex-rs/` and rejects line-number links inside Markdown files.

---

## Pull Request Checklist

In your pull request description, clearly state:

1. **What changed and why** (linking any relevant issue or design decision).
2. **Which checks passed** (for example: `cargo test`, `verify_skel.py`, `test_skel.py`, `check_links.py`).
3. **What you could not test** (for example: live model runs, Linux vs. macOS platform-specific paths, or desktop Wayland/macOS rendering).

See [Testing and Verification](skel/testing.md) for the full list of offline fixtures and CI jobs, and [Use Unsloth Studio](skel/studio.md) if you want to test against a real local model.
