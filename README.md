# Skel

Skel is a terminal coding agent built on the Codex Rust engine. It can inspect
a checkout, run commands, apply patches and resume a session. Use it interactively
or run a single task with JSONL output for automation.

**Development preview · Phase 3 complete.** Device and hosted Chat Completions
passed [local fixtures](scripts/verify_skel_chat.py) for streamed tool calls,
verified edits and session replay. Live Chat compatibility remains unverified.
The [Claude Team probe](docs/skel/claude-probe.md) completed a live
repair. Integration remains deferred because a managed plugin stayed active.

## Try Skel

Install rustup. The [workspace toolchain](codex-rs/rust-toolchain.toml) pins
Rust 1.100.1. For the example below, follow the
[Studio setup guide](docs/skel/README.md) to start a local model server,
configure authentication and create the `studio` profile.

```sh
(cd codex-rs && cargo build --locked -p skel)
agent=codex-rs/target/debug/skel

"$agent" --profile studio
"$agent" exec --profile studio --json "Explain the failing test"
"$agent" resume --profile studio THREAD_ID
```

Replace `THREAD_ID` with the ID from the `thread.started` event. Skel stores
profiles and sessions in `~/.skel` unless you set `SKEL_HOME` to an absolute
path. It leaves stock Codex and its sessions in place.

## Design

Skel keeps the terminal interface small and runs Codex Core through
`ThreadManager`. The same engine handles the turn loop, shell commands,
patch verification, sandbox, approvals and session history across providers.

- **Routing.** A profile selects the model, protocol and destination. Skel
  validates the endpoint and credential source before inference. Device
  Responses sends full history directly to a loopback server and compacts
  locally. Phase 4 will test end-to-end isolation through outages and resume.
- **Frontier models.** The goal is more verified repairs per hour or lower
  cost per verified repair while preserving correctness. Runtime-managed
  context is the default. An optional experiment tests whether model-written
  notes saved by the runtime improve continuity on long tasks.
- **Local models.** Compatibility means completing a verified edit, handling
  interruption and resuming safely within the device’s memory budget. The
  [Apple Silicon comparison](docs/skel/baseline/nanbeige.md) demonstrates
  a repair and restart on one setup. It establishes no speed advantage.

## Roadmap

| Phase | Status | Milestone |
| --- | --- | --- |
| 0–2.5 | Complete | Freeze stock Codex, build the Skel CLI, separate protocol from location and isolate Skel’s home. |
| 2.6 | No-go for integration | The [isolated probe](docs/skel/claude-probe.md) verified a repair and replay on included Team usage. Plugin isolation remains unresolved. |
| 3 | Complete | Both Chat routes pass deterministic tool, patch, failure and replay checks. The Responses fixtures still pass. |
| 3.5 | Deferred | Integrate the Claude CLI only if the prototype verifies tool isolation, reliable replay and subscription-only use without paid fallback. |
| 4 | Planned | Qualify both APIs on hosted and device routes. Verify ChatGPT subscription login and refresh, and Claude if enabled. Require subscription-only use without paid fallback, plus native Linux builds and smoke tests. |
| 4.5 | Planned | Compare a Freehand-inspired minimal prompt and a Pi-inspired minimal toolset separately against the Phase 4 baseline. Adopt at most one. |
| 5–6 | Planned | Remove unused applications in reversible steps. Repeat Linux smoke tests after each step and require them in CI. |
| 6.5 | Optional | Compare [hybrid working memory](skel-plan.md#phase-65-hybrid-working-memory-vs-baseline) with the existing session baseline on frontier models. Keep automatic compaction unchanged in both arms. |
| 7 | Planned | Benchmark against frozen controls, publish compatibility results, test installed builds and verify rollback on macOS and Linux. |

**Stock Codex stays intact until Phase 4 passes.** Pruning starts only after
the [Phase 4.5 review](skel-plan.md#phase-45-minimal-prompt-vs-minimal-toolset).
Keeping the current design is a valid outcome.

A candidate needs controlled research and independent Skel benchmarks showing
at least 15% higher verified throughput or 20% lower measured spend per verified
pass at the lower 95% confidence bound. It must also pass the quality, latency
and safety checks. The proposed effort cap is **two engineering days** including
testing and rollback verification. Defer larger or uncertain changes so they
don’t delay pruning.

The [implementation plan](skel-plan.md) details recovery, duplicate-write
prevention, device isolation and the Linux compatibility requirements for all
remaining phases.

See the [changelog](CHANGELOG.md), [contributor guide](docs/contributing.md)
and [security policy](SECURITY.md).

## Origins

Skel is an independent project derived from [OpenAI Codex](https://github.com/openai/codex)
at revision `e783d554bf`. The [upstream README](CODEX-README.md), [Apache 2.0
license](LICENSE) and [notices](NOTICE) are preserved. Upstream GitHub Actions
are archived under `.github/upstream-workflows` pending review for Skel.
Upstream issue forms and ownership rules are archived in [.github/upstream](.github/upstream).
