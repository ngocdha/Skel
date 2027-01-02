# CLI Reference

Part of [Skel Documentation](README.md) · Next: [Scripts and `skel exec`](exec.md)

This page is a complete reference for every `skel` subcommand, global option, environment variable, and exit code. Every option below is verified directly against [`skel/cli/src/main.rs`](../../skel/cli/src/main.rs).

---

## Quick Examples

```sh
# Start an interactive terminal session in the current folder
skel --profile local

# Start in another folder, isolated in its own Git worktree
skel --profile local -C ~/my-project --worktree fix-parser

# Inspect code safely without allowing any edits or network access
skel --profile local --read-only

# Run a single unattended task and print only the answer (or JSON lines with --json)
skel exec --profile local --max-requests 40 "Fix the failing unit tests"
skel exec --profile local --json "Summarize recent changes"

# Resume the last session in this folder, or list all saved sessions
skel resume
skel sessions

# Auto-detect a local model server and validate your setup (uses zero tokens)
skel init
skel doctor
```

---

## Global Options

These flags can be passed before or after a subcommand (unless a specific subcommand rejects them, such as `skel init` or `skel doctor`):

| Flag | Value | What it does |
| --- | --- | --- |
| `--profile` | `NAME` | Selects `~/.skel/NAME.config.toml`. Without it, `resume` keeps the session's profile; new sessions use `[skel] default_profile` in `config.toml` or the sole local/LAN profile. |
| `-C`, `--cd` | `DIR` | Works in `DIR` and loads its project settings. When resuming, pass the folder the session started in. |
| `--worktree` | `BRANCH` | Runs in a Git worktree checked out to `BRANCH` (creating the worktree beside `~/.skel` and creating the branch if needed). See [Work in a worktree](sessions.md#work-in-a-worktree). |
| `--read-only` | *(flag)* | Disables all edits, network access, approvals, `apply_patch`, and MCP tools for this run, regardless of profile settings. See [Read-only](exec.md#read-only). |
| `--max-requests` | `COUNT` | Stops after `COUNT` model requests in this run (including failed requests). See [Limits](exec.md#limits). |
| `--max-tokens` | `TOKENS` | Stops once the session reaches `TOKENS` total tokens (carries over across resumes). |
| `--max-spend` | `USD` | Stops once the session reaches `USD` dollars (carries over across resumes; requires `[skel.price]`). |
| `--json` | *(flag)* | Emits versioned JSON lines on stdout and runs unattended (like `skel exec`). See [JSON records](exec.md#json-records). |
| `--plain` | *(flag)* | Uses a simple line-by-line prompt without terminal redrawing (ideal for screen readers or `TERM=dumb`). See [The plain prompt](exec.md#the-plain-prompt). |
| `--detachable` | *(flag)* | Lets the session keep running after you press `Ctrl+Q` or close the terminal. Reattach with `skel resume` or stop with `skel stop`. See [Leave a session running](sessions.md#leave-a-session-running). |
| `--ssh` | `HOST` | Runs the session on `HOST` over SSH and reconnects automatically if the connection drops. See [Work on another machine](sessions.md#work-on-another-machine). |
| `--background` | `session` \| `detached` | Controls background servers left running by commands at exit. `session` (default) stops them; `detached` (unattended runs only) leaves non-sandboxed and macOS sandboxed servers running. See [Background servers](exec.md#background-servers). |
| `--codex-defaults` | *(flag)* | Disables Skel's own prompt, tools, and `checkpoint` for this session and uses Codex's defaults instead. See [Use Codex's prompt and tools](tools.md#use-codexs-prompt-and-tools). |
| `--verified-credits-disabled` | *(flag)* | Confirms for this run that usage credits / paid overage are turned off on your [Claude plan](claude-code.md#usage-credits) (legacy alias: `--verified-team-credits-disabled`). |
| `--verified-chatgpt-account` | `LABEL` | Confirms for this run that the [ChatGPT account](chatgpt.md#spending-controls) signed in under `LABEL` can only spend what its plan includes. |

---

## Subcommands

### `skel` (default — interactive session)

Starts a new interactive terminal session in the current directory (or `-C DIR`).

```sh
skel [--profile NAME] [--read-only] [--worktree BRANCH] [--detachable]
```

See [Terminal Interface](README.md#use-the-terminal-interface) for keyboard shortcuts, `@file` mentions, and `/` commands.

---

### `skel exec` — Unattended single task

Runs a single turn without prompting for input or approvals. Reads the task from `PROMPT` or from stdin if omitted.

```sh
skel exec [--ephemeral] [--json] [--max-requests N] [--max-tokens N] [--max-spend USD] [PROMPT]
```

- `--ephemeral`: Does not save the session to disk (cannot be resumed, gets no MCP servers, and lacks crash-recovery checks).
- See [Scripts and `skel exec`](exec.md) for JSON output schemas and exit codes.

---

### `skel resume` — Continue a saved or background session

Resumes a saved session in the folder where it started, or reattaches to a running `--detachable` session.

```sh
skel resume [--take-over] [--confirm-legacy-route] [--confirm-cut-off] [THREAD_ID] [PROMPT]
```

| Argument / Flag | What it does |
| --- | --- |
| `THREAD_ID` | Session ID to resume. If omitted in the terminal interface, resumes the most recent session in this folder (including unattended runs). Required outside the terminal interface and required when passing `PROMPT`, `--confirm-legacy-route`, or `--confirm-cut-off`. |
| `PROMPT` | Optional initial message sent immediately upon resuming (requires `THREAD_ID`). |
| `--take-over` | Moves a running `--detachable` session from another terminal to this one. |
| `--confirm-cut-off` | Confirms that you checked what a crashed command, patch, or MCP call did before continuing (for non-TUI runs; the TUI asks interactively). |
| `--confirm-legacy-route` | Allows resuming a very old session whose record names no provider (not valid on Claude or ChatGPT plans). |

See [Resume a session](README.md#resume-a-session) and [What has to match](README.md#what-has-to-match).

---

### `skel sessions` — List, prune, and export sessions

```sh
skel sessions [list] [--all] [--most N] [--profile NAME] [--find TEXT]
skel sessions prune [--older-than DAYS] [--all] [--branches] [--apply]
skel sessions export THREAD_ID (--patch [--recorded] | --trace | --markdown | --atif) [--out FILE]
```

- Bare `skel sessions` is equivalent to `skel sessions list` and shows the 20 most recent sessions for the current folder.
- `prune` performs a dry run by default; add `--apply` to delete old sessions, leftovers, and unused Skel worktrees.
- `export` writes diffs (`--patch`), readable transcripts (`--markdown`), ATIF 1.7 logs (`--atif`), or redacted bug-report traces (`--trace`).
- See [List, prune and export sessions](sessions.md#list-prune-and-export-sessions).

---

### `skel stop` — Stop a background session

Stops a running `--detachable` session and its background commands.

```sh
skel stop [THREAD_ID]
```

Without `THREAD_ID`, stops the single background session running in the current folder (or `-C DIR`).

---

### `skel init` — Auto-detect a local or LAN model server

Probes running local servers (llama.cpp, Ollama, LM Studio, vLLM, Unsloth Studio) and writes a profile (`local.config.toml` by default) without spending tokens.

```sh
skel init [--profile NAME] [--url URL] [--model ID] [--force]
```

- Rejects `--ssh`, `--cd`, `--worktree`, `--json`, and `--read-only`.
- See [Setup — `skel init`](setup.md#skel-init).

---

### `skel doctor` — Validate configuration, keys, and sandbox

Checks `~/.skel` permissions, TOML syntax, profile settings, local server reachability, OS sandbox support, and secret hygiene without spending tokens or contacting hosted services.

```sh
skel doctor [--profile NAME]
```

- Exits with `1` if any check fails. Rejects `--ssh`, `--cd`, `--worktree`, and `--json`.
- See [Setup — `skel doctor`](setup.md#skel-doctor).

---

### `skel extensions` — Manage skills, MCP servers, and panels

```sh
skel extensions [list]
skel extensions show [KIND/]NAME
skel extensions approve [KIND/]NAME
skel extensions revoke [KIND/]NAME
skel extensions import [FILE]
```

- `approve` reads directly from `/dev/tty` (discarding typed-ahead input) and requires typing `yes`.
- `import` converts MCP server entries from `~/.claude.json`, `~/.codex/config.toml`, or `FILE` into `extension.toml` manifests for review.
- See [Extensions](extensions.md).

---

### `skel login` & `skel logout` — ChatGPT subscription accounts

Used with a ChatGPT profile (`--profile chatgpt`):

```sh
skel --profile chatgpt login [--account LABEL] [--consent]
skel --profile chatgpt login status [--account LABEL]
skel --profile chatgpt login verify [--account LABEL]
skel --profile chatgpt logout [--account LABEL]
```

See [Use your ChatGPT plan](chatgpt.md#accounts).

---

### `skel exec-server` — Remote command execution server

Runs commands and serves files over stdio for a Skel instance on another machine configured via `environments.toml`.

```sh
skel exec-server
```

You normally do not invoke this by hand; Skel launches it over SSH when configured in [`environments.toml`](routes.md#run-commands-on-another-machine).

---

## Environment Variables

| Variable | Effect |
| --- | --- |
| `SKEL_HOME` | Overrides the Skel home directory (default `~/.skel`). Must be an absolute UTF-8 path outside `~/.codex`. Skel ignores `CODEX_HOME`. |
| `VISUAL`, `EDITOR` | External editor opened by `Ctrl+G` in the terminal interface (falls back to `vi`). |
| `NO_COLOR`, `COLORTERM`, `TERM` | Controls terminal color detection and `--plain` fallback (`TERM=dumb` or unset). |
| `HTTPS_PROXY` | Used for hosted model providers (ignored for local and LAN self-hosted servers). |
| `SKEL_CLAUDE_LABEL` | Set to `off` to keep Claude Code's default `sdk-cli` request label instead of `skel`. |
| `CLAUDE_CONFIG_DIR` | If set, Skel hides its credential files from sandboxed commands and refuses to start a Claude profile. |
| `XDG_CONFIG_HOME` | Used by `skel-desktop` for `skel-desktop.json` when set to an absolute path (default `~/.config`). |

---

## Exit Codes

| Code | Meaning |
| ---: | --- |
| `0` | Success (interactive TUI always exits `0` when you quit normally). |
| `1` | Runtime failure: model server error, failed turn, or subcommand failure. |
| `2` | Invalid arguments, refused settings/policy, or session cannot be resumed right now (nothing sent to the model). |
| `3` | Unattended run needed an approval or answer that nobody could give, or `skel extensions approve` was declined / had no terminal. |
| `4` | A resource ceiling (`--max-requests`, `--max-tokens`, or `--max-spend`) stopped the run. |
| `130` | Interrupted or cancelled (`Ctrl+C`, `SIGTERM`, `SIGHUP`). |
