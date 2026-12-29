# Skel's own code

| Folder | Crate | What it is |
| --- | --- | --- |
| [`cli`](cli/src/main.rs) | `skel` | The program: commands, profiles, sessions, tools and approvals |
| [`tui`](tui/src/lib.rs) | `skel-tui` | The [terminal interface](../docs/skel/terminal-interface-design.md#how-the-interface-is-built) |
| [`events`](events/src/lib.rs) | `skel-events` | What passes between the engine and an interface, and the desktop window's protocol |
| [`draw`](draw/src/lib.rs) | `skel-draw` | Formulas and diagrams as rows of text |
| [`claude-code`](claude-code/src/lib.rs) | `codex-claude-code` | The connection to [Claude Code](../docs/skel/claude-code.md) |

The desktop window is in [`desktop`](../desktop), and the engine in [`codex-rs`](../codex-rs).

These crates belong to the Cargo workspace in `codex-rs`. Build and test them from there, for example with
`cargo test --locked -p skel-tui`. Cargo, rustup, Clippy and rustfmt look for their settings in the
folders above a crate, so those here are links to the engine's.
