# Working on Skel

Use the [Skel issue tracker](https://github.com/ngocdha/Skel/issues) for bugs
and feature requests. Follow the [security policy](../SECURITY.md) for sensitive reports.

Check the [implementation plan](../local-coding-agent-plan.md) before changing
the agent. Keep the stock Codex CLI buildable and available for comparison
until Phase 4 passes. Preserve the [baseline](local-agent/baseline/README.md).

For thin CLI changes, build from the repository root and run the scripted checks.

```sh
cargo build --locked --manifest-path codex-rs/Cargo.toml -p codex-local
python3 scripts/verify_local_agent.py --cli local --binary codex-rs/target/debug/local-agent
```

Describe which checks passed and any limitations. See the
[Studio guide](local-agent/README.md) for live testing.
