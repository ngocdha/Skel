# Verification, CI, and Utility Scripts (`scripts/`)

This directory contains Skel's offline test harness, CI validators, packaging tools, and opt-in live model evaluation scripts. For detailed usage and CI documentation, see [Testing and Verification](../docs/skel/testing.md).

> [!IMPORTANT]
> **None of the offline verification scripts (`test_skel.py`, `verify_*.py`, `check_*.py`) contact a live model or spend tokens.** They strip API keys from the environment and drive `skel` against local stand-in servers. Live scripts (`qualify_*.py`, `eval_*.py`, `bench_skel.py`, `check_openrouter_cache.py`) require explicit invocation and your own credentials.

---

## Main Entry Points

| Script | Purpose |
| --- | --- |
| [`test_skel.py`](test_skel.py) | Master offline test runner: checks links and workflows, builds `skel`, runs all offline `verify_*.py` fixtures, and runs Rust tests for changed crates and `codex-core`. |
| [`package_skel.py`](package_skel.py) | Builds and packages release archives for `skel` (and `skel-desktop` with `--desktop`) into `dist/`. |
| [`report_skel_build.py`](report_skel_build.py) | Audits and reports the Cargo dependency graph of the `skel` build. |

---

## Offline Verification Fixtures (`verify_*.py`)

Each script spawns a real `skel` (or `skel-desktop`) binary against scripted local stand-ins for model APIs, SSH hosts, MCP servers, or vendor CLIs:

| Script | What it verifies |
| --- | --- |
| [`verify_skel.py`](verify_skel.py) | End-to-end tasks, approvals, denials, OS sandbox boundaries (including symlink and binary-swap attacks), and exit codes. |
| [`verify_skel_tui.py`](verify_skel_tui.py) | Terminal interface (`skel-tui`) inside a real pseudo-terminal. |
| [`verify_skel_window.py`](verify_skel_window.py) | `skel --window` JSONL protocol used by the desktop app. |
| [`verify_desktop.py`](verify_desktop.py) | Desktop window end-to-end behavior. |
| [`verify_skel_startup.py`](verify_skel_startup.py) | Ensures unused Codex features (apps, hooks, plugins, notifier, analytics, host skills, `[mcp_servers]`) stay disabled and inert. |
| [`verify_agent_routes.py`](verify_agent_routes.py) | Ensures requests reach only the configured provider with the right credentials and no stray connections. |
| [`verify_skel_own_server.py`](verify_skel_own_server.py) | Local and LAN server probing, progress reporting, and request formatting. |
| [`verify_skel_device_network.py`](verify_skel_device_network.py) | macOS network isolation checks for local model runs. |
| [`verify_skel_chat.py`](verify_skel_chat.py) | Chat Completions wire protocol over HTTP and HTTPS (including error handling and retries). |
| [`verify_skel_hosted_responses.py`](verify_skel_hosted_responses.py) | OpenAI Responses API routing and handling. |
| [`verify_skel_custom_responses.py`](verify_skel_custom_responses.py) | Custom hosted Responses APIs (such as DeepSeek and OpenRouter). |
| [`verify_skel_chatgpt.py`](verify_skel_chatgpt.py) | ChatGPT subscription sign-in and request flow (against stand-in). |
| [`verify_skel_claude.py`](verify_skel_claude.py) | Claude Code bridge against a scripted stand-in (`--live` runs with a real account). |
| [`verify_skel_claude_cli.py`](verify_skel_claude_cli.py) | Real `claude` CLI against a dummy key and local API stand-in. |
| [`verify_skel_antigravity.py`](verify_skel_antigravity.py) | Antigravity (`agy`) bridge against a scripted stand-in. |
| [`verify_skel_recovery.py`](verify_skel_recovery.py) | Compaction, fallback cascade, broken streams, crash recovery, and session resumes. |
| [`verify_skel_saved_output.py`](verify_skel_saved_output.py) | Truncated shell output saving and retrieval hints. |
| [`verify_skel_mcp.py`](verify_skel_mcp.py) | Hostile MCP server containment, digest pinning, and live revocation. |
| [`verify_skel_skills.py`](verify_skel_skills.py) | Skill lifecycle from approval to `read_skill` to live revocation. |
| [`verify_skel_network.py`](verify_skel_network.py) | Linux sandbox `sites` allowlist and blind GitHub auth proxy. |
| [`verify_skel_detach.py`](verify_skel_detach.py) | `--detachable` background sessions, reattach, `--take-over`, and `skel stop`. |
| [`verify_skel_ssh.py`](verify_skel_ssh.py) | `--ssh` remote sessions across broken connections. |
| [`verify_skel_remote.py`](verify_skel_remote.py) | Remote command execution via `environments.toml`. |
| [`verify_skel_board.py`](verify_skel_board.py) | Harness Leaderboard entry manifest verification. |

---

## CI, Link, License, and Graph Validators (`check_*.py`)

| Script | Purpose |
| --- | --- |
| [`check_links.py`](check_links.py) | Verifies every relative file link and `#heading` / `<a id>` anchor across all tracked Markdown files (outside `codex-rs/`). |
| [`check_workflows.py`](check_workflows.py) | Validates GitHub Actions workflow invariants. |
| [`check_skel_graph.py`](check_skel_graph.py) | Ensures `skel` does not pull in unexpected external workspaces or crates. |
| [`check_licenses.py`](check_licenses.py) | Validates crate licenses against `codex-rs/deny.toml`. |
| [`check_linux_sandbox.py`](check_linux_sandbox.py) | Ensures Linux sandbox tests do not silently skip. |
| [`ci_changes.py`](ci_changes.py) | Computes which CI jobs must run for a given git diff. |
| [`clippy_skel.py`](clippy_skel.py) | Runs Clippy lints across Skel's crates. |
| [`format.py`](format.py) | Formats Rust and Python files. |
| [`write_skel_schemas.py`](write_skel_schemas.py) | Regenerates and verifies JSON schemas. |

---

## Live Qualification, Evaluation, and Helper Scripts

- **Live qualification & benchmarks:** `qualify_skel_deepseek.py`, `qualify_skel_deepseek_checkpoint.py`, `qualify_skel_deepseek_task.py`, `qualify_skel_device.py`, `eval_skel_compaction.py`, `eval_skel_compaction_relay.py`, `eval_skel_context_length.py`, `bench_skel.py`, `bench_stats.py`, `check_openrouter_cache.py`, `probe_agent_profile.py`, `probe_studio_patch.py`, `smoke_studio.py`.
- **Stand-ins & fault injection:** `skel_fake_mcp.py`, `skel_fake_ssh.py`, `skel_connect_log.c`, `skel_journal_fault.c`, `with_slow_shell.py`.
- **Utilities:** `record_readme.py` (records README demo animations), `tui_gallery.py`, `update_model_catalog.py`, `measure_desktop.py`.
