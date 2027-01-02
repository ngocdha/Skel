<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/skel/images/logo-dark.svg">
    <img src="docs/skel/images/logo-light.svg" alt="Skel" width="208">
  </picture>
</p>

<p align="center">
  A coding agent, down to the bone.
</p>

<p align="center">
  <a href="docs/skel/README.md">Documentation</a> ·
  <a href="docs/skel/architecture.md">Architecture</a> ·
  <a href="docs/skel/desktop.md">Desktop App</a> ·
  <a href="docs/skel/status.md">Status</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/skel/images/terminal-dark.png">
    <img src="docs/skel/images/terminal-light.png" alt="Skel in a terminal. Asked why a total is off, it reads a file, changes one line, runs the tests and says what it found." width="640">
  </picture>
</p>

Skel is a focused, sandboxed coding agent for your terminal and desktop. It reads files, runs commands, and edits code using a model running on your own machine, a server on your local network, or a hosted provider such as DeepSeek, OpenAI, Claude, or Google AI. When you use a local model, Skel sends your code only to that server and nowhere else.

Built on the Rust engine of OpenAI Codex, Skel keeps Codex's OS sandbox, approval system, and patch validation while stripping away unnecessary complexity: the default system prompt is about 480 words long, and the model gets five clean tools by default (`exec_command`, `wait_command`, `read`, `apply_patch`, and `checkpoint`).

Unless your profile explicitly allows more, every command runs inside an OS [sandbox](#security), and Skel asks for your approval before anything runs outside it. Sessions are saved continuously so you can resume after a crash—and if a crash interrupted a command, Skel stops and asks you to verify what happened before continuing.

> [!NOTE]
> **Development preview.** Parts of Skel have only been tested offline against scripted stand-ins and have never run with a real model. See [Status](#status) and [Where Skel stands](docs/skel/status.md) for what has been verified live.

---

## Try it

### 1. Install or build Skel

Download a prebuilt release of [`skel`](docs/skel/release.md#install-a-release) or the [desktop app](docs/skel/desktop.md#install) for Linux x86-64 or macOS (Apple silicon). On Linux, Skel also requires `bubblewrap`.

To build from source instead, you need Git, [rustup](https://rustup.rs), a C toolchain, and (on Linux) `bubblewrap`. See [prerequisites](docs/skel/release.md#prerequisites) for exact system packages. The build uses about 9 GB of memory and installs `skel` into `~/.cargo/bin`:

```sh
git clone https://github.com/ngocdha/Skel
cd Skel/skel
cargo install --locked --path cli
```

### 2. Connect a model

To use a **local model**, start any server that speaks the Responses API (such as llama.cpp's `llama-server`) with a context window of at least 8,192 tokens—32,768 or more is strongly recommended. Then let Skel detect the running server and write a profile for you:

```sh
skel init
```

To use a **hosted provider** instead (such as DeepSeek, OpenRouter, or a Claude/ChatGPT/Google AI plan), see [Model providers](docs/skel/routes.md).

### 3. Start a session

Move into your project directory and launch Skel:

```sh
cd ~/my-project
skel --profile local
```

With the default `local` profile:
- Commands can edit files only in your project folder and temporary directories (`/tmp`, `$TMPDIR`).
- Commands have **no network access**.
- Skel asks for your approval before running a command outside the sandbox or editing files outside your project.

### Common commands

You can also run a single unattended task, resume the most recent session in the current folder, or run diagnostics (which spend zero tokens):

```sh
skel exec --profile local "Run the tests"         # Single unattended task (answer on stdout)
skel exec --profile local --json "Run the tests"  # Machine-readable JSON lines on stdout
skel resume                                       # Resume the last session in this folder
skel doctor                                       # Validate profiles, keys, and sandbox
```

`skel exec` never prompts for input and automatically refuses any action that would require approval. See [Scripts and the plain prompt](docs/skel/exec.md) for exit codes, budgets, and JSON schemas.

All profiles, keys, and saved sessions live in `~/.skel` (or wherever `SKEL_HOME` points), leaving any stock Codex installation completely untouched.

---

## Documentation

Skel's documentation is organized as a GitHub guide. Start with the [Full Documentation Hub](docs/skel/README.md) or jump straight to a topic:

| Section | Guides |
| --- | --- |
| **Get Started** | [Install & Build](docs/skel/release.md) · [Setup (`init` & `doctor`)](docs/skel/setup.md) · [Skel Guide](docs/skel/README.md) · [Status](docs/skel/status.md) |
| **Configure** | [Settings Reference](docs/config.md) · [Model Providers](docs/skel/routes.md) · [Sandbox & Secrets](docs/skel/sandbox.md) · [Tools & Prompt](docs/skel/tools.md) · [Context & Checkpoints](docs/skel/context.md) |
| **Use** | [Terminal Interface](docs/skel/README.md#use-the-terminal-interface) · [CLI Reference](docs/skel/cli.md) · [Desktop App](docs/skel/desktop.md) · [Sessions, Worktrees & SSH](docs/skel/sessions.md) · [Scripts & `skel exec`](docs/skel/exec.md) |
| **Providers** | [Local & Network Servers](docs/skel/routes.md#local-server) · [DeepSeek](docs/skel/routes.md#use-deepseek) · [Unsloth Studio](docs/skel/studio.md) · [ChatGPT](docs/skel/chatgpt.md) · [Claude Code](docs/skel/claude-code.md) · [Antigravity](docs/skel/antigravity.md) |
| **Extend** | [Extensions Model](docs/skel/extensions.md) · [Skills](docs/skel/skills.md) · [MCP Servers](docs/skel/mcp.md) · [Local Services](docs/skel/local-services.md) |
| **Develop** | [Architecture & Harness](docs/skel/architecture.md) · [Contributing](docs/contributing.md) · [Testing & Verification](docs/skel/testing.md) · [Design Decisions](docs/skel/decisions.md) · [Upstream Policy](docs/skel/upstream.md) |

---

## Security

A malicious file, test log, or web page can trick a language model into running harmful commands, and no agent can reliably detect prompt injection every time. Skel therefore enforces strict OS-level boundaries on what commands can do. By default, a command:

- **Can only write** inside your project folder and temporary directories (with `.git`, `.codex`, `.agents`, and `.aws` kept read-only).
- **Has no network access**—not even to `localhost`.
- **Cannot read** Skel's own keys and sessions, common login directories such as `~/.ssh`, `~/.aws`, and `~/.kube`, or secret environment variables such as `GH_TOKEN`.

When you do enable network access, you can restrict it to an explicit allowlist of [sites](docs/skel/sandbox.md#sites) and optionally let `git` and `gh` [use your GitHub login](docs/skel/sandbox.md#use-your-github-login) through a blind proxy without ever exposing the token to commands (experimental). Project configs (`.codex/config.toml`) can never widen permissions, and every [MCP server, skill, or desktop panel](docs/skel/extensions.md) loads only in the exact version you reviewed and approved.

[Automated tests attack most of these boundaries](docs/skel/sandbox.md#how-this-is-tested) inside the real OS sandbox. That said, no independent third-party audit has been performed, and [some things remain unprotected](docs/skel/sandbox.md): sandboxed commands can still read most non-hidden files on your machine, and any command you approve to run outside the sandbox has your full user permissions.

---

## Desktop window

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/skel/images/desktop-dark.gif">
    <img src="docs/skel/images/desktop-light.gif" alt="The same task in Skel's desktop window, from the question to the answer: the changed line is shown as a diff, and the tests pass." width="760">
  </picture>
</p>

On Linux and macOS, [`skel-desktop`](docs/skel/desktop.md) presents the same sessions, diffs, approvals, and worktrees in a native window. `skel-desktop` is purely a frontend—`skel` still performs all model requests, sandboxing, and tool execution. Both animations above were recorded from the real programs using a scripted stand-in for the model.

---

## Status

| Area | Tested live | Not yet tested live |
| --- | --- | --- |
| **Local models** | [Qwen3.5-4B](docs/skel/device-qwen.md) on llama.cpp (repairs and resumes on macOS); Qwen3-4B on llama.cpp (one-line repair on Linux) | Ollama, LM Studio, vLLM |
| **DeepSeek** | [Repairs and resumes](docs/skel/deepseek-verification.md#verify-deepseek-responses) on macOS and Linux | Other hosted Responses APIs |
| **Claude & ChatGPT plans** | Small repairs each (both experimental) | ChatGPT on Linux; current Claude bridge on macOS |
| **Google AI (Antigravity)** | Small repair, resume, and hook isolation on Linux (experimental) | macOS, larger tasks, quota exhaustion |
| **Chat Completions** | Repairs with local models on macOS and Linux; one repair with DeepSeek via OpenRouter on Linux | Other hosted Chat Completions services |
| **Platforms** | macOS (Apple silicon), Linux (x86-64) | Windows, ARM Linux with a live model |
| **Desktop window** | Linux (Wayland), macOS (Apple silicon) | X11, Windows, screen readers |

These live checks were small tasks (mostly one-line fixes), and many ran on earlier builds. Skel has not been benchmarked head-to-head against other coding agents, so no speed or cost claims are made here. Small local models occasionally try to edit files even when asked only to inspect them—pass [`--read-only`](docs/skel/exec.md#read-only) whenever nothing should be modified. See [Where Skel stands](docs/skel/status.md) for the complete verification log and the [plan](docs/skel-plan.md) for upcoming work.

---

## Repository layout

| Folder | Contents |
| --- | --- |
| [`skel/`](skel/README.md) | Skel's own Rust crates: CLI, terminal interface, event protocol, diagram renderer, and Claude Code / Antigravity bridges |
| [`desktop/`](desktop/README.md) | The native desktop window (`skel-desktop`), in its own Cargo workspace |
| [`codex-rs/`](codex-rs) | The modified OpenAI Codex Rust engine |
| [`docs/`](docs/skel/README.md) | User guides, configuration reference, architecture docs, and verification records |
| [`scripts/`](scripts/README.md) | Offline verification fixtures, live qualification scripts, and packaging tools |

To contribute to Skel, start with [Contributing](docs/contributing.md), [Architecture and Model Harness](docs/skel/architecture.md), and [Build, test, package and install](docs/skel/release.md). Read [Design decisions](docs/skel/decisions.md) for the reasoning behind Skel's trade-offs. To report a security vulnerability, see [SECURITY.md](SECURITY.md).

---

## License

Skel's own additions and modifications are licensed under the [MIT License](LICENSE-MIT). Code from OpenAI Codex remains under the [Apache License 2.0](LICENSE). Any file containing both is subject to both licenses. If you redistribute Skel, include both license texts and the [NOTICE](NOTICE) file.

## Origins

Skel is an independent project derived from [OpenAI Codex](https://github.com/openai/codex) at revision `e783d554bf`. The [upstream README](docs/CODEX-README.md), [Apache 2.0 license](LICENSE), and [notices](NOTICE) are preserved. Skel does not track upstream Codex features and pulls only [selected security fixes](docs/skel/upstream.md).
