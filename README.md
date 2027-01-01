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
  <a href="docs/skel/README.md">Guide</a> ·
  <a href="docs/skel/desktop.md">Desktop window</a> ·
  <a href="docs/skel/status.md">Status</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/skel/images/terminal-dark.png">
    <img src="docs/skel/images/terminal-light.png" alt="Skel in a terminal. Asked why a total is off, it reads a file, changes one line, runs the tests and says what it found." width="640">
  </picture>
</p>

Skel is a small coding agent for your terminal. It reads files, runs commands and edits code, using a model on
your own machine or DeepSeek with your own API key. With a local model, Skel itself sends your code to that
model's server and nowhere else.

It is built on the Rust engine of OpenAI Codex and keeps its sandbox, approvals and patch checks. The prompt
is only about 450 words long, and the model gets five tools by default.

Unless your settings say otherwise, commands run in a [sandbox](#security), and Skel asks before it runs one
outside. Sessions are saved as you go, so you can resume after a crash. If the crash cut off a command, Skel
first asks you to check what it did.

> **Development preview.** Parts of Skel have never run with a real model. [Status](#status) says what has
> been tested.

## Try it

Download [Skel](docs/skel/release.md#install-a-release) or the [desktop app](docs/skel/desktop.md#install) for
Linux x86-64 or a Mac with Apple silicon. On Linux, Skel also needs `bubblewrap`.

To build Skel instead, you need Git, [rustup](https://rustup.rs), a C toolchain and, on Linux, `bubblewrap`. The
[prerequisites](docs/skel/release.md#prerequisites) name the packages. The build takes about 9 GB of memory
and puts `skel` in `~/.cargo/bin`:

```sh
git clone https://github.com/ngocdha/Skel
cd Skel/skel
cargo install --locked --path cli
```

Skel also needs a model. To use a local one, start a server that speaks the Responses API, such as llama.cpp's
`llama-server`, with a context of at least 8,192 tokens and preferably 32,768. Then let Skel write a profile
for the model it has loaded:

```sh
skel init
```

Go to the folder you want to work in and start Skel:

```sh
skel --profile local
```

With this profile, Skel can edit files in that folder, and in temporary folders, without asking. Commands have
no network access. Skel asks before it runs a command outside the sandbox or edits a file elsewhere.

You can also give it a single task, continue the last session in the folder, or check your
[setup](docs/skel/setup.md), which uses no tokens:

```sh
skel exec --profile local "Run the tests"
skel resume
skel doctor
```

`skel exec` prints the answer, or [JSON lines](docs/skel/exec.md#unattended-runs) if you add `--json`. It
never asks you anything, and refuses whatever would need your approval.

To use DeepSeek instead, which costs money, see [Use DeepSeek](docs/skel/routes.md#use-deepseek). The
[guide](docs/skel/README.md) covers keys, permissions, background sessions and SSH. Profiles and sessions are
kept in `~/.skel`, or wherever `SKEL_HOME` points. A stock Codex and its sessions are left alone.

## Security

A file or a web page can talk a model into doing harm, and Skel can't reliably tell when that happens. So it
limits what a command can do. Unless you allow more, a command

- changes files only in your project and in temporary folders
- has no network access
- can't read Skel's keys and sessions or common login files such as `~/.ssh`, and doesn't get variables such
  as `GH_TOKEN`

If you turn on the network, you can limit it to the [sites you name](docs/skel/sandbox.md#sites), and let
`git` and `gh` [use your GitHub login](docs/skel/sandbox.md#use-your-github-login) without seeing it. The
second is experimental. A project can't give its commands more access, and an [MCP server, skill or
panel](docs/skel/extensions.md) loads only in the version that you approved.

[Tests attack most of these limits](docs/skel/sandbox.md#how-this-is-tested) in the real sandbox. No one
outside the project has audited them, and [some things stay unprotected](docs/skel/sandbox.md): commands can
read most of your other files, and one that runs outside the sandbox can do whatever you can.

## Desktop window

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/skel/images/desktop-dark.gif">
    <img src="docs/skel/images/desktop-light.gif" alt="The same task in Skel's desktop window, from the question to the answer: the changed line is shown as a diff, and the tests pass." width="760">
  </picture>
</p>

On Linux and macOS, [`skel-desktop`](docs/skel/desktop.md) shows the same sessions in a window. `skel` still
does the work. Both pictures on this page show the real programs, with a scripted stand-in for the model.

## Status

| | Tested | Not tested |
| --- | --- | --- |
| Local models | [Qwen3.5-4B](docs/skel/device-qwen.md) on llama.cpp: repairs and resumes on macOS. Qwen3-4B on llama.cpp: a one-line repair on Linux | Ollama, LM Studio, vLLM |
| DeepSeek | [Repairs and resumes](docs/skel/deepseek-verification.md#verify-deepseek-responses) on macOS and Linux | Other companies' Responses APIs |
| Claude and ChatGPT plans | A few repairs each. Both are experimental | ChatGPT on Linux, the current Claude connection on macOS |
| Chat Completions | Repairs with local models on macOS and Linux, and one with DeepSeek through OpenRouter on Linux | Other hosted models |
| Systems | macOS on Apple silicon, Linux on x86-64 | Windows, ARM Linux with a live model |
| Desktop window | Linux with Wayland, macOS on Apple silicon | X11, Windows, screen readers |

These were small tasks, mostly one-line fixes, and many ran on earlier builds. Skel has not been compared with
other agents, so nothing here says that it is faster or cheaper. One small local model sometimes edited files
when asked only to read them: add [`--read-only`](docs/skel/exec.md#read-only) when nothing should change. See
[Where Skel stands](docs/skel/status.md) for the details and the [plan](docs/skel-plan.md) for what comes
next.

## Repository layout

| Folder | What it holds |
| --- | --- |
| [`skel`](skel) | Skel itself: the program, its terminal interface and its other crates |
| [`desktop`](desktop) | The desktop window |
| [`codex-rs`](codex-rs) | The engine, from OpenAI Codex |

To work on Skel, start with [Contributing](docs/contributing.md) and [Build, test, package and
install](docs/skel/release.md). The [design decisions](docs/skel/decisions.md) give the reasons behind it. To
report a vulnerability, see the [security policy](SECURITY.md).

## License

Skel's own additions and modifications are licensed under the [MIT License](LICENSE-MIT). Code from OpenAI Codex
remains under the [Apache License 2.0](LICENSE). A file containing both is subject to both licenses. If you pass
Skel on, include both license texts and the [NOTICE](NOTICE).

## Origins

Skel is an independent project derived from [OpenAI Codex](https://github.com/openai/codex) at revision
`e783d554bf`. The [upstream README](docs/CODEX-README.md), [Apache 2.0 license](LICENSE) and [notices](NOTICE)
are preserved. Skel does not follow upstream's features, and takes only [selected security
fixes](docs/skel/upstream.md).
