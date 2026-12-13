# Working on Skel

Use the [Skel issue tracker](https://github.com/ngocdha/Skel/issues) for bugs
and feature requests. Follow the [security policy](../SECURITY.md) for sensitive reports.

Check the [implementation plan](../skel-plan.md) before changing
the agent. Keep the stock Codex CLI buildable and available for comparison
until Phase 4 passes. Preserve the [baseline](skel/baseline/README.md).

For thin CLI changes, build from the repository root and run the scripted checks.

```sh
cargo build --locked --manifest-path codex-rs/Cargo.toml -p skel
python3 scripts/verify_skel.py --cli skel --binary codex-rs/target/debug/skel
```

Describe which checks passed and any limitations. See the
[Studio guide](skel/README.md) for live testing.
