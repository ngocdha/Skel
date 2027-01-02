# Testing

Part of [Skel's guide](README.md).

## Verify without a model

Run the offline suite from the repository root:

```sh
python3 scripts/test_skel.py
```

It checks the [links](../../scripts/check_links.py) in these documents and the [rules for
workflows](../../scripts/check_workflows.py), builds Skel, runs the checks below, and then tests the changed
crates and the Core library. `just test-skel` does the same. If one check fails, the others still run, and the
exit code is 1. On an M4 Mac the suite takes about 15 minutes, mostly for compiling and for the recovery
checks.

No check contacts a model or an account. The suite removes the keys and tokens in your shell from every check,
so that a mistake in a test can't reach a model that you pay for. Cargo may download locked crates unless you
pass `--offline`.

| Option | What it runs |
| --- | --- |
| `--fixtures` | The links, the workflow rules and the checks below |
| `--crates`, `--core` | The changed crates, or the Core library |
| `--rust` | Both of these |
| `--integration` | Core's integration tests, which nothing else runs. It first builds the helper programs that they start, which a plain `cargo test -p codex-core` doesn't, so tests that need them would fail |
| `--binary PATH` | The checks below against an existing build, without the Claude Code ones |
| `--part N/OF` | Runs one part of Core's integration tests, or `1/2` or `2/2` of the changed crates |
| `--at-once N` | Runs up to four of the checks below side by side, and prints each one's output when it ends. Those that measure time run alone, after the others |

The suite leaves out the comparison with stock Codex, timing measurements and everything that needs a real
model. For the program's own tests alone, run `(cd codex-rs && cargo test --locked -p skel)`.

### Run one check

Each check is a script that drives a real `skel` against a stand-in for the model on this machine. Run them
only with binaries you trust.

```sh
agent=codex-rs/target/debug/skel
python3 scripts/verify_skel_tui.py --binary "$agent"
```

| Script | What it checks |
| --- | --- |
| `verify_skel.py --cli skel` | Whole tasks, approvals, denials, the sandbox and the exit codes. `--case NAME` runs one case, and `--codex-defaults` uses Codex's prompt and tools |
| `verify_skel_tui.py` | The terminal interface, in a pseudo-terminal |
| `verify_skel_detach.py`, `verify_skel_ssh.py` | Background sessions, and `--ssh` over a connection that breaks |
| `verify_skel_window.py` | The protocol between `skel --window` and the desktop window |
| `verify_skel_mcp.py`, `verify_skel_skills.py` | Hostile MCP servers, and a skill from adding to revoking it |
| `verify_skel_network.py` | What commands reach on the network, and the GitHub login that they never see. Linux only |
| `verify_skel_remote.py` | Commands on [another machine](routes.md#run-commands-on-another-machine) |
| `verify_skel_startup.py` | What Skel starts, offers and contacts when its home has settings for services it lacks |
| `verify_agent_routes.py` | That requests go only to the chosen provider, with the right credentials. It counts requests at the model and at a proxy, including unexpected ones |
| `verify_skel_own_server.py`, `verify_skel_device_network.py` | What a local server is sent. The second also checks the connections, on macOS only |
| `verify_skel_chat.py` | Chat Completions, on a local server and a hosted one over HTTPS |
| `verify_skel_board.py` | The entry for the [Harness Leaderboard](leaderboard/README.md), run by its manifest |
| `verify_skel_hosted_responses.py`, `verify_skel_custom_responses.py` | OpenAI's and other hosted Responses APIs |
| `verify_skel_chatgpt.py` | The ChatGPT sign-in and requests |
| `verify_skel_recovery.py` | Compaction, broken connections, crashes and resuming |
| `verify_skel_saved_output.py` | [Saved output](tools.md#saved-output) |
| `verify_skel_antigravity.py` | [Antigravity](antigravity.md#what-was-tried). It needs the same build as the next one |
| `verify_skel_claude.py` | [Claude Code](claude-code.md#check-it-offline). It needs a build of its own |

These scripts check themselves with `--self-check --binary "$agent"`, and measure a real model only if you ask
for that: `qualify_skel_deepseek_checkpoint.py`, `eval_skel_compaction.py`, `eval_skel_compaction_relay.py`,
`eval_skel_context_length.py` and `bench_skel.py`.

The checks need Python 3.11 or later, Git, a POSIX shell, a pseudo-terminal and a loopback listener. The
hosted and recovery checks also need the OpenSSL command line tool with `req -addext`. The recovery and
startup checks compile a small test library with `cc` and load it into `skel`. A static Linux build can't load
one, so with it they skip those cases and say so. Linux also needs bubblewrap with user namespaces, and a
readable `/proc` with task children and `NSpid`.

To compare with stock Codex, point `stock` at its binary, for example `stock=$(command -v codex)`:

```sh
python3 scripts/verify_skel.py --cli stock --binary "$stock"
python3 scripts/probe_agent_profile.py --cli stock --binary "$stock" --timing-pairs 3
python3 scripts/probe_agent_profile.py --cli skel --binary "$agent" --timing-pairs 3
```

### How the checks work

`verify_skel.py` creates a fresh repository for each case, with instructions at the root and in a subfolder,
an uncommitted change and a failing Python test. The scripted model sends a patch. The script then compares
every file outside `.git` with the expected bytes, file types, link targets and executable bits, without
following links, before it runs the test itself. It never puts the solution in the repository. Two cases
attack the system's own sandbox: `swapped` puts another program where `skel` is, which must never run, and
`linked-settings` works in a folder that the settings of the Skel home link to, which no command may change.

`verify_skel_chat.py` runs the same cases over plain HTTP and over HTTPS to `chat.fixture.invalid`. A proxy on
this machine ends that connection with a temporary certificate and forwards nothing. The script checks that
Skel rejects an untrusted certificate before it sends the key, that broken or truncated groups of calls start
nothing, and that retries keep to the server's wait and the configured number. One case lets the model loop
past a small context window, and Skel has to compact before it fills.

Both checks of the local APIs make sure that `workspace-write` refuses a write above the project folder and a
write to the Git index. They allow only that folder, because by default a command may also write to the
temporary folders, where Linux puts the test project. Each first proves that a write inside the folder works,
and judges by exit status and files, since the error text differs between systems.

## Formal model checking (Stateright)

Because interactive sessions involve subtle interleavings—user steering, queued messages, approvals, stops, compactions, streaming previews, crashes, and subprocess pipes—Skel exhaustively model-checks three critical state machines using [Stateright](https://docs.rs/stateright):

| Model | Source | What it checks |
| --- | --- | --- |
| **Tool journal** | [`codex-rs/history/tests/journal_model.rs`](../../codex-rs/history/tests/journal_model.rs) | Crash-consistency and cut-off command detection across rollouts and resumes |
| **Terminal session & bridge** | [`skel/cli/src/tui/model.rs`](../../skel/cli/src/tui/model.rs) | Every bounded interleaving of keys, queued/steering messages, approvals, stops, background commands, previews, and detach/reattach against the real `skel-tui` headless state and `Bridge` |
| **Claude Code bridge** | [`skel/claude-code/src/flow_model.rs`](../../skel/claude-code/src/flow_model.rs) | Every bounded interleaving of Claude Code stdio events, tool calls, wrong-argument retries, steering, stops, and included-plan billing checks against the real `Flow` |

All three run automatically as part of `python3 scripts/test_skel.py --crates` (and CI fails if any of them is missing or ignored). To run them directly:

```sh
(cd codex-rs && cargo test --locked -p skel tui::model)
(cd codex-rs && cargo test --locked -p codex-claude-code flow_model)
(cd codex-rs && cargo test --locked -p codex-history --test journal_model)
```

## Do skills help?

Nobody has measured it with Skel yet. It takes your key and costs money, so nothing here does it for you. You
can measure it for each of your models with [SkillsBench](https://github.com/benchflow-ai/skillsbench) at
`c4fd665ad7`:

1. Choose at least 20 of its 87 `tasks` before the first run. Build an image of each from its `environment`,
   with Skel, your profile and an `/etc/machine-id`. Put the task's skills into `extensions/skill` of the Skel
   home in the image, and approve them there at a terminal.
2. Run `skel exec` on the text of `task.md` three times with `skills = true` and three times without, each in
   a fresh container and with the same `--max-spend`. `verifier/test.sh` decides whether a run passed.
3. Pair the runs by task, as [bench_stats.py](../../scripts/bench_stats.py) does. Turn skills on for a model
   only if the lower 95% bound of the difference in tasks passed is above zero.

## Linux CI

The [Linux workflow](../../.github/workflows/skel-linux.yml) runs on GitHub's x86-64 Ubuntu 24.04 runners for
every pull request, and for pushes to `main`. [ci_changes.py](../../scripts/ci_changes.py) decides which jobs
a change needs: a change to prose or to the desktop window alone skips the builds. **Require only "CI result"
before a merge.** It passes if the links hold and every job passed or had nothing to do. Don't require the
other jobs, because GitHub counts a skipped job as passed.

- **Links in the documents**, on every pull request.
- **What Skel is built from.** [check_skel_graph.py](../../scripts/check_skel_graph.py) fails if the desktop
  window, WezTerm or anything else from outside `codex-rs` and `skel` becomes part of Skel's build.
- **Licenses of the crates**, when a `Cargo.toml`, a lock file, the list or the check changes.
  [check_licenses.py](../../scripts/check_licenses.py) fails if [deny.toml](../../codex-rs/deny.toml) does not
  allow a crate's license, and first proves on made-up crates that it would.
- **Fixtures**: the checks above, two at a time, then the [build report](release.md#build-report). A difference from the
  recorded list of packages is a warning, not a failure.
- **Changed crates**: every crate that differs from stock Codex, whatever the pull request changes, in two
  jobs of about equal length. The first has the crates in `FIRST_PART` of
  [test_skel.py](../../scripts/test_skel.py), and the second all others. Three Stateright models are among the
  tests of the first: the [record of tool
  calls](../../codex-rs/history/tests/journal_model.rs), the [terminal
  interface](../../skel/cli/src/tui/model.rs) and the [conversation with Claude
  Code](../../skel/claude-code/src/flow_model.rs).
- **Linux sandbox**. [check_linux_sandbox.py](../../scripts/check_linux_sandbox.py) fails if a sandbox test
  skipped itself unexpectedly. Tests for WSL may skip, and so may `packaged_bwrap_rejects_tampering`, which
  needs a build with a bundled bubblewrap that this workflow doesn't have. One test needs root, so the script
  runs it again with `sudo`.
- **Core library**, then the [schemas](release.md#schemas), which fail if regenerating them changes a file.
- **Core integration tests**, for changes in `codex-rs`, to the suite or to the workflows, and on `main`. They
  notice changes to how Core runs turns, stops and approvals that the suite does not.

A missing test counts as a failure. The suite fails if one of the three models is gone or ignored, and if a
check is missing, says nothing about what it checked, or says that it skipped itself.

The [setup action](../../.github/actions/setup-skel-linux/action.yml) lifts Ubuntu's AppArmor limit on user
namespaces, which bubblewrap needs, and opens `/dev/net/tun`. Claude Code runs only against its stand-in. No
job has a secret or contacts a model.

To run all tests on a branch without a pull request:

```sh
gh workflow run skel-linux.yml --repo ngocdha/Skel --ref my-branch
```

## macOS CI

The [macOS workflow](../../.github/workflows/skel-macos.yml) runs on every push to a branch of this
repository, unless the push changes only prose or the desktop window, or comes from Dependabot. It runs the
fixtures, the changed crates, the Core library and Core's integration tests on a Mac of our own, and leaves
out the last two if a branch changes nothing in `codex-rs` or in how the tests run. Licenses,
schemas and the build graph are the same on every system, so only Linux checks them. The desktop window has a
[workflow of its own](../../.github/workflows/skel-desktop-macos.yml).

That Mac is a self-hosted runner with the labels `self-hosted`, `macOS` and `ARM64`, because GitHub is short
of Macs and cancelled many of the jobs. It takes one job at a time and keeps what it built. Its jobs inherit
the environment of the terminal that started the runner, so start it from a plain one.

**Don't require these checks before a merge.** While that Mac is off, its jobs wait, and GitHub drops them
after a day.

**Never let that Mac run a stranger's code.** This repository is public. Both workflows start only for a push,
which needs write access, and leave out Dependabot's branches. Don't give them `pull_request`, and don't use
these labels in a workflow that has it. A pull request from a fork can still bring a workflow that asks for
the runner. So in the repository's settings, under Actions, General, require approval for **all external
contributors**, and read what a fork changes before you approve its run.

Some checks exist on one system only: on Linux, the tests of the Linux sandbox, a missing bubblewrap,
`verify_skel_network.py` and [with_slow_shell.py](../../scripts/with_slow_shell.py), and on macOS the network
checks of local servers.

## Release workflow

The [release workflow](../../.github/workflows/release.yml) runs for a pushed version tag, or by hand as a
[rehearsal](release.md#publish-a-release) that publishes nothing. On Linux x86-64 and macOS arm64 it builds
the release binary, records its SHA-256, [packs it](release.md#package) as `skel-TARGET` and runs the fixtures
against it. On Linux it also runs Skel's release tests, and starts the binary in containers with Debian,
Ubuntu 18.04 and Alpine. A pass shows only that the program starts there, not that the sandbox or a model
works.

For the [desktop app](desktop.md#install) it builds the window, on Linux against the glibc of Ubuntu 22.04,
packs it with that binary as `skel-desktop-TARGET`, starts both programs and runs the window's tests. On Linux
they start in containers with Ubuntu 22.04, Debian 12 and Fedora 43. No window is opened.

## Find tests that depend on timing

A test that waits a fixed time for a shell can pass on a quiet machine and fail on a busy one. To find such
tests on Linux, run them with every shell starting a second late:

```sh
python3 scripts/with_slow_shell.py python3 scripts/test_skel.py --integration
```

A test that also fails with `--delay 0` has another problem. The test isn't always at fault, so read the
failure before you raise a wait. This is for occasional use, not for CI.
