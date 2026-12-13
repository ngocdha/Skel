# Skel

Skel is a local coding agent built on the Codex Rust engine. Its thin CLI
can inspect a checkout, run commands, apply patches and resume a session.
It uses a separate configuration directory and keeps stock Codex available
for comparison.

## Development preview

The current executable is called `local-agent`. It supports the Responses API
with direct tool calls. The [Studio setup guide](docs/local-agent/README.md)
covers model selection, authentication and a read-only smoke test.

```sh
cargo build --locked --manifest-path codex-rs/Cargo.toml -p codex-local
codex-rs/target/debug/local-agent --profile studio
```

Configure the profile before starting. Local inference requires a running
server. The [live comparison](docs/local-agent/baseline/nanbeige.md) records
the successful checks, timeout and retry on Apple Silicon. See the
[implementation plan](local-coding-agent-plan.md) for remaining work.

See the [changelog](CHANGELOG.md), [contributor guide](docs/contributing.md)
and [security policy](SECURITY.md).

## Origins

Skel is an independent project derived from [OpenAI Codex](https://github.com/openai/codex)
at revision `e783d554bf`. The [upstream README](CODEX-README.md), [Apache 2.0
license](LICENSE) and [notices](NOTICE) are preserved. Upstream GitHub Actions
are archived under `.github/upstream-workflows` pending review for Skel.
Upstream issue forms and ownership rules are archived in [.github/upstream](.github/upstream).
