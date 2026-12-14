# Skel development

The `skel` binary runs independently of stock Codex, our comparison control. Nothing installs over `codex` or migrates its sessions. The first
[phase 0 and 1 fixtures](../../skel-plan.md#phase-0-freeze-the-control)
use a scripted Responses server. The [live Nanbeige comparison](baseline/nanbeige.md)
records the same repair and restart checks on Unsloth Studio.

## Run the host

From the repository root, run the following commands. The subshell enters
`codex-rs` so rustup selects the pinned Rust 1.100.1 toolchain.

```sh
(cd codex-rs && cargo build --locked -p skel)
(cd codex-rs && cargo test --locked -p skel)
agent=codex-rs/target/debug/skel
```

The frozen Phase 1 binaries remain at `.local-control/bin/local-agent`
and `.local-control/bin/codex`. Use the new Skel binary for current checks.
The [control record](baseline/README.md) describes the isolated build when
Cargo cannot fetch V8.

Skel leaves earlier homes and sessions in place. To reuse an existing preview
home, explicitly set `export SKEL_HOME="$HOME/.local-agent"` or use the absolute
path previously assigned to `LOCAL_AGENT_HOME`. Skel ignores that old variable.

The host uses `~/.skel` by default. Set `SKEL_HOME` to another
absolute directory to isolate experiments. It overrides inherited
`CODEX_HOME` and `CODEX_SQLITE_HOME` for the process. Keep profiles and
credentials outside the project. To use a running local Responses server
with direct tool calls, put its provider in `$SKEL_HOME/config.toml`.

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

## Resume safely

Run `skel resume --profile NAME THREAD_ID` from the original working directory.
New Skel threads record a versioned route in the rollout's first `session_meta`
record. Skel compares the selected profile, provider, model, wire API, base
URL and credential source before replay. It also compares a SHA-256 digest
of execution settings including project trust, approvals, sandbox permissions,
shell policy, model tool support, context window and available account identifiers.
The route record contains no tokens or API keys.

If the comparison fails, restore the original settings or start a fresh
thread. Changing a provider's URL in place can otherwise send an existing
transcript to another server. The digest detects configuration changes.
It cannot authenticate a replacement server listening at the same address.

For an older thread without a route record, Skel stops and displays the
proposed destination. Check that it may receive the entire transcript before
using `skel resume --profile NAME --confirm-legacy-route THREAD_ID`.
Confirmation applies to that invocation only. It leaves the older metadata
unchanged and cannot override a recorded mismatch or an unknown version.

## Choose a route

Each named profile selects a model and provider. Put the provider definition in
the isolated home. The provider's `wire_api` defaults to `"responses"`. Unknown
values fail at startup. The [four profile examples](../../skel-plan.md#responses-and-chat-completions)
show how to select the protocol independently of where the model runs.

| Provider | Wire | Current behavior |
| --- | --- | --- |
| Built-in `openai` | Responses | Uses the configured credential store in the isolated home, HTTP and eligible WebSockets. |
| `hosted_chat` | Chat | Streams over HTTPS to a pinned domain with a `/v1` base and `env_key = "HOSTED_CHAT_API_KEY"`. |
| Custom loopback provider such as `device_chat` | Chat | Streams text and direct function calls over HTTP without a hosted key. |
| Custom loopback provider such as `device_responses` | Responses | Sends full history over HTTP with direct tools and local compaction. Studio has its own key as described below. |

The profile name `chatgpt` is reserved. Skel refuses it before loading
credentials until it can verify subscription-only billing. Other hosted
profiles can incur charges. The loopback tests below need no account.

Skel exposes `exec_command`, `write_stdin`, `apply_patch` where supported,
and [`read`](../../codex-rs/skel/src/read.rs). Both protocols use the same
`read` handler. It opens a file under the turn’s filesystem permissions
without starting a shell. For example, `{"path":"src/main.rs","offset":21,"limit":10}`
requests lines 21 through 30 relative to the working directory. Absolute
paths also work within those permissions.

The result contains numbered UTF-8 text in `content` and a `next_offset`
to use for the next page, or `null` at EOF. The first line is 1. A page
defaults to 200 lines and stops at 200 lines or 16 KiB of numbered text.
Each call scans at most 8 MiB plus one byte to detect overflow. A line too
large to fit on its own, invalid UTF-8 or a NUL byte produces an error.

**Both Chat routes are experimental.** Skel sends the full text history and function
catalog to `/v1/chat/completions`. The server must stream one indexed choice
as `text/event-stream`, finish with `stop` or `tool_calls` and send `[DONE]`.
Tool calls need unique IDs and indexed arguments. Skel validates the complete
batch before execution.
A model with native patch support receives a function taking one string
called `patch`. Unsupported tools and non-text history fail before dispatch.

Hosted Chat requires its own environment key and rejects redirects. It can
use a configured HTTPS proxy. A real hosted endpoint may incur API charges.
The local verifier supplies a synthetic key and needs no account.
Neither Chat route falls back to Responses. The smaller of
`request_max_retries` and `stream_max_retries` bounds retries before the stream
opens. The idle timeout also bounds the wait for response headers. Skel waits
for completion before releasing a tool batch. Remote thread configuration remains
Responses-only. The retired `ollama-chat` alias stays invalid. Use a fresh
thread for each route. Crash recovery and live provider compatibility
still need Phase 4 qualification.

Device inference requires a numeric loopback address, an explicit port and
the HTTP path `/v1`. Requests bypass inherited proxies and reject redirects.
Model metadata comes from the bundled or explicitly selected file catalog.
Set the window to match the loaded model. Project configuration cannot change
the provider, wire, model, catalog or window. Device routes reject WebSockets,
remote compaction, incremental tools and hosted search. The host waits for a
complete device response before processing tool calls. Leave `responses.process_mode`
unset for Chat. Device Responses also accepts `"after_complete_response"`.
Subprocess and inference server egress still need separate qualification.
This build makes no air-gap guarantee.

Use a direct-tool model. Code Mode models, remote execution, automatic approval
review and required unsupported integrations fail closed.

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
mkdir -p -m 700 "${SKEL_HOME:-$HOME/.skel}"
cp -n docs/skel/studio.config.toml "${SKEL_HOME:-$HOME/.skel}/studio.config.toml"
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
The Chat verifier also needs the OpenSSL CLI with `req -addext` support.
Run them from the repository root. Set `stock` to a pinned binary or use
`stock=$(command -v codex)` for a separate installed-CLI comparison.

```sh
python3 scripts/verify_skel.py --cli stock --binary "$stock"
python3 scripts/verify_skel.py --cli skel --binary "$agent"
python3 scripts/verify_skel.py --cli skel --binary "$agent" --case startup
python3 scripts/verify_agent_routes.py --binary "$agent"
python3 scripts/verify_skel_chat.py --binary "$agent"
python3 scripts/probe_agent_profile.py --cli stock --binary "$stock" --timing-pairs 3
python3 scripts/probe_agent_profile.py --cli skel --binary "$agent" --timing-pairs 3
python3 scripts/agent_dependency_graph.py skel
```

Use the current Phase 4 build for the route and Chat checks. The route verifier counts
requests on both the model and proxy listeners, including unexpected paths
and upgrade attempts. The Chat verifier runs the same cases over device HTTP
and hosted HTTPS. A loopback CONNECT listener terminates TLS for
`chat.fixture.invalid` with a temporary certificate. It never forwards traffic.
The verifier checks rejection of an untrusted certificate before sending
credentials. It also checks the bearer header, shell environment, interleaved calls,
verified patch, paginated reads, usage and fresh-process resume. It checks that malformed
or truncated batches start no tools and that retries respect server backoff
and the configured attempt limit.

The verifier creates fresh repositories with root and nested instructions, a
tracked dirty file, a failing Python test and an optional unwanted MCP server.
The scripted model sends the patch through the shell tool. Core intercepts
and verifies it. The external verifier compares the complete worktree outside
`.git` against the expected bytes before executing the test independently.
It checks the exit status, tool results, restored history and child PID.
It never puts the verifier or reference solution in the test checkout.
The PTY case answers three scripted, fixture-specific approvals. Only run
the harness against binaries you trust.

## Phase 4 qualification

The first Apple Silicon checks used isolated homes, synthetic credentials
and the [offline direct-tool build](baseline/README.md#reproduce-the-build).
The results below cover the resume checks in the current fixture suite.

| Route | Local evidence | Live qualification |
| --- | --- | --- |
| Device Responses | Repair and restart passed. Changes to the profile, endpoint, wire, model, permissions or version stopped before a model request. Legacy confirmation passed. | Pending |
| Device Chat | Tool groups replayed on restart. Switching to Responses stopped before dispatch. | Pending |
| Hosted Chat | Loopback TLS repair and restart passed. A changed host stopped before a proxy connection. | Pending |
| Hosted Responses | An offline test distinguished synthetic API-key and ChatGPT routes and checked key rotation. A hosted transport fixture is still needed. | Pending |
| ChatGPT subscription | Reserved profile refused before inference with synthetic keys present. Login, refresh, quota and billing checks remain open. | Blocked pending billing verification |

The thread-store test checks that the route survives a compaction checkpoint.
The full [failure matrix](../../skel-plan.md#qualification-matrix), durable
call tracking and crash recovery, device egress and memory tests, and native
x86-64 GNU/Linux qualification remain open. Claude integration stays deferred.
Stock Codex remains the control.
