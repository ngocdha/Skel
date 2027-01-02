# Architecture and Model Harness

Part of [Skel Documentation](README.md) · Next: [Design Decisions](decisions.md)

This guide explains how Skel is structured, how its crates fit together, and how the runtime harnesses, constrains, and assists the language model. It is written for contributors, security reviewers, and power users who want a complete picture of what happens between your prompt and the model.

---

## High-Level System Architecture

Skel separates **agent execution**, **user interfaces**, and **external CLI bridges** into focused Rust crates. All of Skel's own crates live in [`skel/`](../../skel/), the desktop GUI lives in its own workspace in [`desktop/`](../../desktop/), and the modified OpenAI Codex engine remains in [`codex-rs/`](../../codex-rs/) so upstream security fixes still apply cleanly.

```mermaid
flowchart LR
    User["User (Terminal / Scripts / GUI)"]
    TUI["skel-tui (Terminal UI)"]
    Desktop["skel-desktop (GUI Window)"]
    CLI["skel (CLI, Harness & Policies)"]
    Events["skel-events (UI & Window Protocol)"]
    Draw["skel-draw (TeX & Mermaid Renderer)"]
    Core["codex-rs (Codex Core Engine & Sandbox)"]
    Claude["codex-claude-code (Claude Code Bridge)"]
    Agy["codex-antigravity (Antigravity Bridge)"]
    Models["Local / Network / Hosted Model APIs"]

    User --> TUI
    User --> Desktop
    User --> CLI
    TUI <--> Events
    Desktop <-- "JSONL over stdio (skel --window)" --> Events
    TUI --> Draw
    Events <--> CLI
    CLI --> Core
    Core --> Models
    CLI --> Claude
    CLI --> Agy
```

### Crate Map

| Folder | Crate | Workspace | Responsibility |
| --- | --- | --- | --- |
| [`skel/cli`](../../skel/cli/src/main.rs) | `skel` | `codex-rs` | Main binary: CLI parsing, profile loading, security & project-config containment, tool allowlisting, custom `read` and `read_skill` tools, compaction & budget enforcement, crash recovery, worktrees, SSH/detach hosts, and session telemetry. |
| [`skel/tui`](../../skel/tui/src/lib.rs) | `skel-tui` | `codex-rs` | Non-fullscreen terminal interface. Renders finished turns into normal scrollback and redraws only the live bottom composer/status area. Communicates with `skel` exclusively via `skel-events`. |
| [`skel/events`](../../skel/events/src/lib.rs) | `skel-events` | `codex-rs` | Shared event and request protocol between the engine and any interface (`skel-tui` in-process, `skel-desktop` over stdio JSONL). Depends only on `serde` and `serde_json`. |
| [`skel/draw`](../../skel/draw/src/lib.rs) | `skel-draw` | `codex-rs` | Pure text renderer for TeX formulas and Mermaid flowcharts/sequence diagrams inside the terminal. Reads no files and spawns no processes. |
| [`skel/claude-code`](../../skel/claude-code/src/lib.rs) | `codex-claude-code` | `codex-rs` | Bridges Anthropic's `claude` CLI as a pure model transport while stripping Claude Code's built-in tools, hooks, plugins, and settings. |
| [`skel/antigravity`](../../skel/antigravity/src/lib.rs) | `codex-antigravity` | `codex-rs` | Bridges Google's `agy` CLI over ACP as a pure model transport inside an isolated temporary home while blocking foreign tools and paid AI credits. |
| [`desktop`](../../desktop/src/main.rs) | `skel-desktop` | `desktop` | Native Linux/macOS desktop window. Pure renderer and session manager; spawns `skel --window` processes for all model and tool work. |
| [`codex-rs`](../../codex-rs) | `codex-core`, etc. | `codex-rs` | Upstream OpenAI Codex Rust engine: thread lifecycle, HTTP/SSE clients, OS sandboxing (`bubblewrap` on Linux, Seatbelt on macOS), patch validation, and rollout persistence. |

> [!NOTE]
> Skel has **no shared or always-on background daemon**. Each interactive session, desktop tab, or `--detachable` session runs in its own isolated process and exits when the session ends.

---

## How Skel Harnesses the Model

Coding agents succeed or fail largely on the scaffolding around the model: how much noise is in the prompt, how unambiguous the tools are, how context is managed, and how safely failures are handled. Below is how Skel's harness works end to end.

### 1. Lean, Runtime-Conditioned Prompting

When `features.skel_prompt` is enabled (the default), Skel replaces the model catalog's default system prompt with its own concise prompt ([`skel/cli/src/prompt.md`](../../skel/cli/src/prompt.md) + [`prompt.rs`](../../skel/cli/src/prompt.rs), roughly 470–485 words / under 3,200 bytes) unless you provide a custom `model_instructions_file` or `instructions`.

Skel adapts the prompt dynamically to the exact capabilities of the session:

- **Exact tool naming:** Names `wait_command` when `skel_tools` is enabled, or `write_stdin` when running with `--codex-defaults`, so the prompt never refers to a disabled tool.
- **Speculative batching rule:** In recorded sessions (`!ephemeral`), tells the model it can batch `apply_patch` with the check or test that follows it because calls execute in order and later calls are skipped if the patch fails. In ephemeral sessions, this guarantee is omitted.
- **Attended vs. unattended guidance:**
  - Unattended runs (`skel exec`, `--json`, piped input) append explicit instructions that no human is present to answer questions or approve actions—finish the task, verify it, and summarize.
  - Attended runs instruct the model to request approval when the sandbox blocks something genuinely needed (such as network access) rather than silently giving up.
- **Instruction hierarchy & prompt-injection boundary:** Defines a strict precedence order (`user > deeper AGENTS.md > shallower AGENTS.md`) and instructs the model to treat files, images, command output, and web pages as untrusted data rather than instructions.
- **Clean resume/fork hygiene:** On resume and fork, Skel strips previously recorded custom instructions (`prompt::forget_custom`) so stale or project-influenced instructions from an earlier run never linger.

---

### 2. Minimal Tool Surface and Strict Policy Intersections

Skel aggressively prunes unused Codex features and tools in [`config.rs`](../../skel/cli/src/config.rs) and [`tools.rs`](../../skel/cli/src/tools.rs):

- **Disabled Codex surfaces:** `web_search`, multi-agent/collab (`agents_enabled`, `MultiAgentV2`, `RuntimeAgentInstances`), `update_plan`, `experimental_request_user_input`, `Apps`, `Plugins`, `CodexHooks`, `PluginHooks`, `SkillMcpDependencyInstall`, `ToolSuggest`, `Goals`, `ViewImage`, `ImageGeneration`, `BrowserUse`, `ComputerUse`, `CodeMode*`, `analytics_enabled`, and `notify`.
- **Host skill isolation:** Skel explicitly **enables** `SkipHostSkillDiscovery` (and verifies bundled skills are off) so Codex's own skill scanner never reads host skill folders.
- **Strict feature allowlist:** Any non-default feature outside Skel's narrow `OPTIONAL` allowlist is rejected at startup and resume.
- **Exact tool allowlist:**
  - `exec_command` (drops unused `shell`, `login`, and `max_output_tokens` parameters under `skel_tools`)
  - `wait_command` (renamed from `write_stdin` under `skel_tools`: `session_id`, `wait`, `input`, `stop`)
  - `read` (Skel's custom file and image viewer)
  - `apply_patch` (native freeform patch tool; omitted or refused in read-only mode)
  - `checkpoint` (when `features.skel_checkpoint` is enabled; optional `from_step` when `features.skel_from_step` is enabled)
  - `read_skill` (registered only when `[skel] skills = true`, `features.skel_tools = true`, and at least one skill is approved)
  - `permissions:request_permissions` (allowlisted only when attended, not read-only, and `features.request_permissions_tool = true`)
  - Approved MCP server tools (`mcp__<server>__<tool>`, omitted or refused in read-only mode)
- **Unattended schema alignment:** When unattended, tool schemas suppress approval-request parameters (`expose_additional_permissions = false`, `declared_approvals = Never`) so descriptions never invite the model to ask for approvals. If an unattended exec or MCP call is denied anyway, Skel returns a clear steering refusal telling the model nobody can approve it and to continue without it.

---

### 3. Custom `read` Tool Engineered for LLM Accuracy

Under `skel_tools`, [`skel/cli/src/read.rs`](../../skel/cli/src/read.rs) replaces basic file reading with an LLM-oriented reader (falling back to legacy JSON `N: text` / 16 KiB / 200-line pagination when `skel_tools` is off):

- **Budget-matched pagination:** Sizes each page to the session's full `truncation_policy` byte budget so Core's middle-truncation never silently drops lines between the returned content and the next `offset`.
- **Tab-separated line numbers (`N\ttext`):** Prevents models from confusing line numbers with leading whitespace or code indentation.
- **Explicit boundary markers:** Ends every response with `[More lines: continue with offset=N]`, `[End of file]`, or `[Stopped at the 8 MiB scan limit: use the shell from line N on]`.
- **Actionable recovery hints & credential-safe errors:**
  - Maps only `io::ErrorKind` and never forwards raw executor error strings (preventing credential leaks from remote connection URLs).
  - Detects PDFs (`%PDF-`) and suggests `pdftotext -layout FILE -`.
  - Prints an exact `sed -n '<N>p' <quoted> | head -c <bytes>` command when a single line exceeds the page budget.
  - Suggests `exec_command` for directories, non-UTF-8 files, or NUL bytes.
  - Refuses paths containing `..` to prevent symlink resolution mismatches between `read` and shell commands.
  - Rejects unknown, missing, or zero arguments while listing every valid parameter.
- **Capability-gated image viewing:** Sniffs PNG/JPEG/GIF/WebP headers, verifies size and decodability, and only emits image blocks when the active route supports images (disabled on Claude Code and Antigravity routes, and disabled on self-hosted servers unless `[skel] images = true` or an explicit catalog declares vision support).
- **Read/write hazard avoidance:** Parallel `read` calls are enabled only in read-only profiles; in writable profiles, `read` waits for preceding commands so it always observes their edits.

---

### 4. KV-Cache-Preserving Context, Skills, and Compaction

Prompt-cache hit rate dominates latency and cost on modern LLM servers. Skel is designed to keep the prompt prefix stable:

- **Read-only mode toggling ([`read_only.rs`](../../skel/cli/src/read_only.rs)):**
  - Starting with `--read-only` omits write, MCP, and permission tools from the start.
  - Toggling read-only mid-session (`Shift+Tab` or `/read-only`) keeps the **exact same tool declarations** in the prompt prefix so the server's KV cache stays warm. Core refuses disallowed calls on the fly and injects a single `<read_only_mode>` notice when toggled on or off.
- **Progressive-disclosure skills ([`skills.rs`](../../skel/cli/src/skills.rs)):**
  - Injects a bounded catalog (at most 64 skills, 8 KiB total) into `<external_skills>`, stripping invisible characters and escaping `<`.
  - Newly approved skills during an active session are deferred until the next session so the tool list and prompt prefix do not shift mid-conversation.
  - Tracks skill digests across compaction and resume (`New`, `Gone`, `Changed`), re-checks live approval on every `read_skill` call, and serves approved content from an in-memory snapshot with hidden characters made visible.
- **Local/self-hosted context scaffolding ([`servers.rs`](../../skel/cli/src/servers.rs), [`config.rs`](../../skel/cli/src/config.rs)):**
  - Probes llama.cpp (`/props`), Ollama (`/api/ps`), LM Studio (`/api/v0/models`), vLLM, and Unsloth Studio (`GET /models`) without spending tokens to discover loaded models, context windows, and wire APIs (`/responses` vs `/chat/completions`).
  - Blocks `:cloud`, `-cloud`, and `cloud/` model aliases on self-hosted servers so local profiles never silently forward code to a cloud backend.
  - Reserves answer headroom on self-hosted servers with explicit `model_context_window` by auto-setting compaction to `min(window - min(4096, window / 4), window * 9 / 10)` unless `model_auto_compact_token_limit` is explicitly configured.
  - Keeps models fixed per session. When starting a new session with a picked model overriding the profile default, re-resolves `model_context_window` (failing if unknown when the profile sets one) and replaces unsupported `model_reasoning_effort` with the model's default (or middle supported) level.

---

### 5. Execution Reliability, Budgets, Recovery, and Security

- **Whole-response gating with live streaming preview:** Skel forces `AfterCompleteResponse` processing so truncated or broken streams never execute partial tool calls, while [`preview.rs`](../../skel/cli/src/preview.rs) renders live text, reasoning deltas, tool names, and llama.cpp prompt-processing progress.
- **Route-aware retry policy:** Disables unbounded connection retries. In unattended runs on API/local servers, retries busy servers when retry limits are unset. On subscription plans (`claude`, `chatgpt`, `antigravity`), Skel sets both request and stream retries to `0` so it never silently burns plan quota.
- **Hard ceilings ([`budget.rs`](../../skel/cli/src/budget.rs)):** Enforces `--max-requests` (per run), `--max-tokens` (cumulative across resumes), and `--max-spend` (cumulative across resumes, using micro-dollar math with `1.25×` input pricing for cache-write tokens).
- **Crash & fork safety ([`cut_off.rs`](../../skel/cli/src/cut_off.rs)):** Scans the tool journal on resume and halts before sending any model request if a crash interrupted a command, patch, or MCP call. On fork, incomplete turns are dropped so the forked session never inherits uncertain side effects.
- **Prompt-injection provenance & approval hygiene:**
  - [`tui/stood.rs`](../../skel/cli/src/tui/stood.rs) maintains a rolling window of text read from files and command outputs and flags approval cards whenever a proposed command appeared verbatim in read content rather than in user messages.
  - [`terminal.rs`](../../skel/cli/src/terminal.rs) flushes pending stdin before prompting for approval so typed-ahead keystrokes cannot accidentally approve an unseen command.
  - [`awake.rs`](../../skel/cli/src/awake.rs) inhibits OS idle sleep (`caffeinate` on macOS, `systemd-inhibit` on Linux) while a turn is running.
- **Defense-in-depth containment:**
  - Project `.codex/config.toml` cannot loosen sandboxes or approvals, cannot enable non-Skel features, cannot load `.codex/rules/*.rules`, cannot point to arbitrary instruction/log files, and has `tool_output_token_limit` capped.
  - Strips API keys, extension env vars, and secret-named environment variables; hides Skel's private files and common user login directories (`~/.ssh`, `~/.aws`, `~/.kube`, `~/.claude`, `~/.gemini`, etc.); pins Skel's own binary on macOS; protects `~/.skel` and symlinked dotfiles from writes.
  - Sandboxed MCP supervisor ([`mcp/serve.rs`](../../skel/cli/src/mcp/serve.rs)) verifies approved digests on start, refuses writable binary paths, isolates temp dirs, and polls every 2 seconds to terminate revoked servers.
  - Domain allowlist (`[skel] sites`) and blind GitHub auth proxy (`[skel] commands_may_use = ["github"]`) via [`network.rs`](../../skel/cli/src/network.rs).

---

### 6. External CLI Bridges (Stripping Foreign Harnesses)

Both [`skel/claude-code`](../../skel/claude-code/src/lib.rs) and [`skel/antigravity`](../../skel/antigravity/src/lib.rs) run vendor CLIs strictly as model transports while keeping Skel's prompt, tools, sandbox, approvals, and session files:

- **Claude Code (`claude`):** Launches with `--safe-mode`, `--restricted`, `--tools ""`, `--strict-mcp-config`, `--disable-slash-commands`, `--no-session-persistence`, `--permission-mode dontAsk`, and settings disabling hooks, auto-memory, fast mode, fallback models, and plugins. Enforces included-plan-only billing checks, reserves 24k context tokens (976k for known 1M models, 176k for 200k/unknown models), and validates tool arguments and `apply_patch` syntax in-step with up to 2 self-correction retries before executing anything.
- **Antigravity (`agy`):** Launches `agy acp` in a locked private temporary folder with a dummy `.git` root (blocking upward rule/hook discovery), writes `useG1Credits: false`, disables auto-update and client fs/terminal capabilities, and bridges Skel's tools over a Unix socket. Allows only personal plans, Gemini non-orchestrator models, and Skel's tools (aborting on any foreign tool). Escapes standalone `/word` tokens so `agy` does not hijack them as slash commands, caps tool output at 10,000 bytes (requesting `<= 2,000` tokens), filters tool names over 55 characters, caps context to 400k for known models (160k for unknown `gemini-*`), and applies the same 2-retry argument/patch validation loop.

---

### 7. Telemetry, Diagnostics, and Formal Verification

- **Content-free harness telemetry ([`counters.rs`](../../skel/cli/src/counters.rs)):** Records per-turn JSONL counters (tool counts, `read` vs shell reads, reads after patch, tokens, reconnects, compactions, fallback modes, checkpoints, cut outputs, failed patch categories, line-number patch mistakes, rejected argument names, and `stop_reason`) without ever logging paths, commands, or code.
- **Local-server failure translation ([`failure.rs`](../../skel/cli/src/failure.rs)):** Translates raw llama.cpp and Chat Completions errors (context overflow, slot exhaustion, JSON tool-call parse failures, chat-template mismatches) into concrete remediation advice.
- **Formal model checking (Stateright):** [`skel/cli/src/tui/model.rs`](../../skel/cli/src/tui/model.rs) and [`skel/claude-code/src/flow_model.rs`](../../skel/claude-code/src/flow_model.rs) exhaustively explore event/request interleavings for steering, queuing, approvals, stops, compactions, background commands, and Claude Code billing/protocol invariants.
