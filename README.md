<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/skel/images/logo-dark.svg">
    <img src="docs/skel/images/logo-light.svg" alt="Skel" width="208">
  </picture>
</p>

<p align="center">
  A coding agent, down to the bone.<br>
  It works in your terminal, reads files, runs commands and applies patches.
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

- **Bare.** A prompt of about 450 words and at most six tools, on the Rust engine of OpenAI Codex,
  with its sandbox, approvals and checked patches.
- **Your model.** One on your own machine, or DeepSeek with your own key. With a local profile,
  Skel sends your code to that server and nowhere else.
- **Careful.** Unless your profile says otherwise, commands run in a sandbox and Skel asks before
  one leaves it. A session goes on after a crash, unless that cut a command off. Then Skel stops
  and says so.

> **Development preview.** There is no release to download, so you build Skel from source. Some of
> it has never run with a live model. [Status](#status) says what has been checked.

## Try it

You need Git, [rustup](https://rustup.rs), a C toolchain and, on Linux, `bubblewrap`. The
[prerequisites](docs/skel/release.md#prerequisites) name the packages. This builds Skel and puts
`skel` into `~/.cargo/bin`:

```sh
git clone https://github.com/ngocdha/Skel
cd Skel/skel
cargo install --locked --path cli
```

Skel needs a model. Start a server on your machine that speaks the Responses API, such as
llama.cpp's `llama-server`, and let Skel write a profile for the model it has loaded:

```sh
skel init
```

`skel doctor` checks the [setup](docs/skel/setup.md) at any time, without using a token.
Then go to the folder you want Skel to work in:

```sh
skel --profile local
skel exec --profile local "Run the tests"
skel resume --profile local
```

The first opens the terminal interface. The second runs one task without asking you anything and
prints the answer, or [JSON lines for scripts](docs/skel/exec.md#unattended-runs) with `--json`.
The third goes on with this folder's last session.

To use DeepSeek instead, which costs money, see [Use DeepSeek](docs/skel/routes.md#use-deepseek).
The [guide](docs/skel/README.md) has the keys, permissions, sessions that outlive their terminal
and work over SSH. Profiles and sessions are in `~/.skel`, or in `SKEL_HOME`. A stock Codex and its
sessions are left alone.

## Desktop window

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/skel/images/desktop-dark.gif">
    <img src="docs/skel/images/desktop-light.gif" alt="The same task in Skel's desktop window, from the question to the answer: the changed line is shown as a diff, and the tests pass." width="760">
  </picture>
</p>

On Linux and macOS, [`skel-desktop`](docs/skel/desktop.md) shows a session in a window: the conversation,
commands, changes, approvals and saved sessions. It only draws, and `skel` does the work. Both
pictures on this page show the real programs with a scripted stand-in for the model.

## Status

| Checked | Not yet |
| --- | --- |
| **Local model.** Repairs and resumes with [Qwen3.5-4B](docs/skel/device-qwen.md) on llama.cpp, on macOS. Small ones with Qwen3-4B on Linux | Ollama, LM Studio |
| **DeepSeek.** [Repairs and resumes](docs/skel/deepseek-verification.md#verify-deepseek-responses) on macOS and Linux | Other companies' Responses APIs |
| **Claude and ChatGPT plans.** A few repairs each. Both are experiments | ChatGPT on Linux |
| **Chat Completions.** Repairs with local models on macOS and Linux | A hosted provider. |
| **Systems.** macOS on Apple silicon, Linux on x86-64 | Windows. ARM Linux with a live model |
| **Desktop window.** Linux with Wayland, macOS on Apple silicon | X11, Windows. A screen reader |

These were small tasks, many of them on earlier builds. Nothing here says that Skel is faster or
cheaper than another agent. Asked only to look, a small local model sometimes changed files, so
add [`--read-only`](docs/skel/exec.md#read-only) for that. [Where Skel stands](docs/skel/status.md) has the runs and the plan.

## What is where

| Folder | What it holds |
| --- | --- |
| [`skel`](skel) | Skel itself: the program, its terminal interface and the rest of its own crates |
| [`desktop`](desktop) | The desktop window |
| [`codex-rs`](codex-rs) | The engine, from OpenAI Codex |

## More

- [Build, test, package and install](docs/skel/release.md)
- [Plan](docs/skel-plan.md) and [design decisions](docs/skel/decisions.md)
- [Contributing](docs/contributing.md) and [security policy](SECURITY.md)

## License

Skel's own additions and modifications are licensed under the
[MIT + NO CLAUDE License (MITNC-1.0)](LICENSE-MITNC). Code from OpenAI Codex
remains under the [Apache License 2.0](LICENSE). A file containing both is
subject to both licenses. See [NOTICE](NOTICE).

## Origins

Skel is an independent project derived from [OpenAI Codex](https://github.com/openai/codex)
at revision `e783d554bf`. The [upstream README](docs/CODEX-README.md), [Apache 2.0
license](LICENSE) and [notices](NOTICE) are preserved. Skel's own
workflows are in [.github/workflows](.github/workflows). The
upstream ones, with Bazel, the npm workspace and the SDKs, were removed. They
are in the history at [`bdd6510c89`](https://github.com/ngocdha/Skel/tree/bdd6510c89).
The upstream issue forms and ownership rules were removed later. They are in the history at
[`85a2f29688`](https://github.com/ngocdha/Skel/tree/85a2f29688/.github/upstream).
Skel does not follow upstream's features. It takes [selected security fixes](docs/skel/upstream.md).
