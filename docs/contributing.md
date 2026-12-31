# Working on Skel

Use the [Skel issue tracker](https://github.com/ngocdha/Skel/issues) for bugs
and feature requests. Follow the [security policy](../SECURITY.md) for sensitive reports.

Check the [plan](skel-plan.md) and the [design decisions](skel/decisions.md) before changing
the agent. Preserve the [baseline](skel/baseline/README.md). From upstream Codex Skel
takes only [selected security fixes](skel/upstream.md), so do not port its features.

For thin CLI changes, run these checks from the repository root. Rustup
selects Rust 1.101.0 inside `codex-rs` and `skel`.

```sh
(cd codex-rs && cargo build --locked -p skel)
python3 scripts/verify_skel.py --cli skel --binary codex-rs/target/debug/skel
```

Before changing Core, the model client or a fixture, run the full set with
`python3 scripts/test_skel.py`. It skips the inherited TUI and app server tests.

Describe which checks passed and any limitations. See the
[tests](skel/testing.md) for what each one covers and the
[Studio page](skel/studio.md) for live testing.
