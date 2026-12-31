# Working on Skel

Report bugs and suggest features in the [issue tracker](https://github.com/ngocdha/Skel/issues). For anything
sensitive, follow the [security policy](../SECURITY.md).

Before you change the agent, read the [plan](skel-plan.md) and the [design decisions](skel/decisions.md). Skel
takes only [selected security fixes](skel/upstream.md) from upstream Codex, so don't port its features.

If you only changed Skel's own program, run these from the repository root. Rustup picks Rust 1.101.0 inside
`codex-rs` and `skel`.

```sh
(cd codex-rs && cargo build --locked -p skel)
python3 scripts/verify_skel.py --cli skel --binary codex-rs/target/debug/skel
```

Before you change Codex's engine, the model client or a fixture, run the full suite with
`python3 scripts/test_skel.py`. It leaves out Core's integration tests, which `--integration` runs, and
everything that needs a real model.

In the pull request, say which checks passed and what you could not test. [Testing](skel/testing.md) explains
what each check covers, and [Use Unsloth Studio](skel/studio.md) how to try Skel with a real local model.
