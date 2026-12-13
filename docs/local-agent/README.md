# Local agent development

`codex-local` builds a separate `local-agent` binary. Stock Codex remains the
control. Nothing installs over `codex` or migrates its sessions. The first
[phase 0 and 1 fixtures](../../local-coding-agent-plan.md#phase-0-freeze-the-control)
use a scripted Responses server. The [live Nanbeige comparison](baseline/nanbeige.md)
records the same repair and restart checks on Unsloth Studio.

## Run the host

From the repository root with Rust 1.99.1, run

```sh
cargo build --locked --manifest-path codex-rs/Cargo.toml -p codex-local
cargo test --locked --manifest-path codex-rs/Cargo.toml -p codex-local
agent=codex-rs/target/debug/local-agent
```

For the current binaries in this working copy, use
`agent=.local-control/bin/local-agent` and `stock=.local-control/bin/codex`.
The [control record](baseline/README.md) describes the isolated build when
Cargo cannot fetch V8.

The host uses `~/.local-agent` by default. Set `LOCAL_AGENT_HOME` to another
absolute directory to isolate experiments. It overrides inherited
`CODEX_HOME` and `CODEX_SQLITE_HOME` for the process. Keep profiles and
credentials outside the project. To use a running local Responses server
with direct tool calls, put its provider in `$LOCAL_AGENT_HOME/config.toml`.

```toml
[model_providers.device_responses]
name = "Local Responses"
base_url = "http://127.0.0.1:11434/v1"
wire_api = "responses"
```

Select the actual loaded model in `device-responses.config.toml` in that
directory. The host does not start the server or download models.

```toml
model = "replace-with-loaded-model"
model_provider = "device_responses"
sandbox_mode = "read-only"
approval_policy = "on-request"
```

```sh
"$agent" --profile device-responses
"$agent" exec --profile device-responses --json "Explain the failing test"
printf '%s\n' "Explain the failing test" | "$agent" exec --profile device-responses --ephemeral
"$agent" resume --profile device-responses THREAD_ID
```

The interactive prompt reads one line per turn. A blank line after a turn
or EOF closes the session. Only a terminal can grant an approval. Approvals
cover one command or patch, or the requested permissions for one turn.
Ctrl-C interrupts the current turn, closes background terminals and allows
up to three seconds to drain events before the ten-second shutdown timeout.
Resume uses the original directory, provider ID and recorded model. Keep the
provider definition unchanged between runs.

`exec`, `--json` and piped stdin select one unattended turn. Batch stdout
carries JSONL objects with `version` equal to 1, a `type` and a `data` object.
Read the ID from `thread.started.data.thread_id`. The final record is
`turn.completed`, `turn.failed`, `turn.denied` or `turn.cancelled`. Startup
errors can exit before emitting any events. Diagnostics go to stderr.

| Exit | Meaning |
| ---: | --- |
| 0 | Turn completed. Verify the work separately. |
| 1 | Configuration, runtime, model or unsupported request error |
| 2 | Argument parsing error |
| 3 | A requested approval was denied |
| 130 | Cancelled |

For hosted Responses, use `model_provider = "openai"` and a direct-tool model
in a separate profile. Authentication must be configured in the isolated
home. The host respects the bootstrap credential store even in development
builds. Code Mode models, custom authentication outside the Studio profile, remote execution,
automatic approval review and required unsupported integrations fail closed.
The local route restricts the application HTTP policy to the selected
loopback Responses URL. Proxy, subprocess and inference-server egress still
need separate qualification. This build makes no air-gap guarantee.

## Use Unsloth Studio

Open Studio and load a local GGUF model. Start with
[Nanbeige4.3-3B](https://huggingface.co/Nanbeige/Nanbeige4.3-3B-GGUF)
at `Q8_0` with one slot and a 16,384-token context. In **Settings → API Access**,
create a dedicated Studio inference key. Studio manages the model and
[serves the Responses API](https://github.com/unslothai/unsloth/discussions/5285).
Leave Studio running. A separate server and the stock Codex launcher are
unnecessary.

Copy the [example profile](studio.config.toml) once from the repository root.
Match the model ID and port to the values Studio displays. Use a numeric
loopback address in the URL. Keep the key out of TOML and shell startup files.

```sh
mkdir -p -m 700 "${LOCAL_AGENT_HOME:-$HOME/.local-agent}"
cp -n docs/local-agent/studio.config.toml "${LOCAL_AGENT_HOME:-$HOME/.local-agent}/studio.config.toml"
```

Run the read-only test from the repository root. It prompts for the Studio
key without echoing it, or reads `UNSLOTH_STUDIO_AUTH_TOKEN` if already set.

```sh
python3 scripts/smoke_studio.py
```

Use `--binary PATH` to select another thin build. The test creates a random
value in a temporary file and asks the model to read it with `exec_command`.
It requires a successful command, the value in the answer and a completed
turn. It does not submit project files or switch to stock Codex.

The host accepts `UNSLOTH_STUDIO_AUTH_TOKEN` only for `unsloth_api` and
excludes it from shell tool environments. A missing key stops startup.
If Studio returns HTTP 401, check the key and the selected Studio instance.
The verifier tests this profile with a simulated endpoint and synthetic key.
The [live results](baseline/nanbeige.md#results) cover the read, repair and
restart checks, including a stock timeout and retry.

## Verify without a model

The tests use Python 3.11+, Git, a POSIX shell, a PTY and a loopback listener.
Run them from the repository root. Set `stock` to a pinned binary or use
`stock=$(command -v codex)` for a separate installed-CLI comparison.

```sh
python3 scripts/verify_local_agent.py --cli stock --binary "$stock"
python3 scripts/verify_local_agent.py --cli local --binary "$agent"
python3 scripts/verify_local_agent.py --cli local --binary "$agent" --case startup
python3 scripts/probe_agent_profile.py --cli stock --binary "$stock" --timing-pairs 3
python3 scripts/probe_agent_profile.py --cli local --binary "$agent" --timing-pairs 3
python3 scripts/agent_dependency_graph.py codex-local
```

The verifier creates fresh repositories with root and nested instructions, a
tracked dirty file, a failing Python test and an optional unwanted MCP server.
The scripted model sends the patch through the shell tool. Core intercepts
and verifies it. The external verifier compares the complete worktree outside
`.git` against the expected bytes before executing the test independently.
It checks the exit status, tool results, restored history and child PID.
It never puts the verifier or reference solution in the test checkout.
The PTY case answers three scripted, fixture-specific approvals. Only run
the harness against binaries you trust.
