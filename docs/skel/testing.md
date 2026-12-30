# Testing

Part of [Skel's guide](README.md).

## Verify without a model

Run the offline checks that cover Skel from the repository root with

```sh
python3 scripts/test_skel.py
```

It [checks the links](../../scripts/check_links.py) in these documents and
[the rules of the workflows](../../scripts/check_workflows.py), builds Skel, runs the
fixture scripts below, then tests the changed crates
and the Core library. `just test-skel` does the same. Later checks still run
after a failure, and the exit code is 1 if any failed. Use `--fixtures`,
`--crates` or `--core` for one part, `--rust` for the last two, or
`--binary "$agent"` to check an existing build with the fixtures. For the CLI's own
tests alone, run `(cd codex-rs && cargo test --locked -p skel)`. The keys and tokens in your shell are kept
from all of it, so that no mistake in a test reaches a model that you pay for. `--at-once 2` runs
two fixture scripts side by side and shows the words of each once it is over. No check
contacts a model or an account. Cargo may download locked crates unless you pass
`--offline`. On an M4 Mac it takes about 15 minutes, mostly compilation and the
recovery suite. It leaves out the stock comparison, timing probes, live trials
and Core's integration tests. Run those tests with `--integration`, which first
builds the helper programs they start. Plain `cargo test -p codex-core` does
not build them, so tests that need them fail.

The tests use Python 3.11+, Git, a POSIX shell, a PTY and a loopback listener.
The hosted Responses, Chat and recovery verifiers also need the OpenSSL CLI with `req -addext` support.
The recovery and startup verifiers each compile a test-only shared library with `cc`. On Linux,
use a dynamically linked Skel build, bubblewrap with user namespaces, and
a readable `/proc` with task children and `NSpid` for the interrupt checks.
Run them from the repository root. Set `stock` to a pinned binary or use
`stock=$(command -v codex)` for a separate installed-CLI comparison.

```sh
python3 scripts/verify_skel.py --cli stock --binary "$stock"
python3 scripts/verify_skel.py --cli skel --binary "$agent"
python3 scripts/verify_skel.py --cli skel --binary "$agent" --case startup
python3 scripts/verify_skel.py --cli skel --binary "$agent" --codex-defaults
python3 scripts/verify_skel_tui.py --binary "$agent"
python3 scripts/verify_skel_detach.py --binary "$agent"
python3 scripts/verify_skel_window.py --binary "$agent"
python3 scripts/verify_skel_mcp.py --binary "$agent"
python3 scripts/verify_skel_ssh.py --binary "$agent"
python3 scripts/verify_skel_remote.py --binary "$agent"
python3 scripts/verify_skel_skills.py --binary "$agent"
python3 scripts/verify_agent_routes.py --binary "$agent"
python3 scripts/verify_skel_own_server.py --binary "$agent"
python3 scripts/verify_skel_chat.py --binary "$agent"
python3 scripts/verify_skel_hosted_responses.py --binary "$agent"
python3 scripts/verify_skel_custom_responses.py --binary "$agent"
python3 scripts/verify_skel_saved_output.py --binary "$agent"
python3 scripts/verify_skel_startup.py --binary "$agent"
python3 scripts/verify_skel_chatgpt.py --binary "$agent"
python3 scripts/verify_skel_recovery.py --binary "$agent"
python3 scripts/qualify_skel_deepseek_checkpoint.py --self-check --binary "$agent"
python3 scripts/eval_skel_compaction.py --self-check --binary "$agent"
python3 scripts/eval_skel_compaction_relay.py --self-check --binary "$agent"
python3 scripts/eval_skel_context_length.py --self-check --binary "$agent"
python3 scripts/bench_skel.py --self-check --binary "$agent"
python3 scripts/probe_agent_profile.py --cli stock --binary "$stock" --timing-pairs 3
python3 scripts/probe_agent_profile.py --cli skel --binary "$agent" --timing-pairs 3
python3 scripts/agent_dependency_graph.py skel
```

Use a current build for the route and Chat checks. The route verifier counts
requests on both the model and proxy listeners, including unexpected paths
and upgrade attempts. The Chat verifier runs shared cases over device HTTP
and hosted HTTPS, plus route-specific checks. A loopback CONNECT listener terminates TLS for
`chat.fixture.invalid` with a temporary certificate. It never forwards traffic.
The verifier checks rejection of an untrusted certificate before sending
credentials. It also checks the bearer header, shell environment, interleaved calls,
verified patch, paginated reads, usage and fresh-process resume. It checks that malformed
or truncated batches start no tools and that retries respect server backoff
and the configured attempt limit. On the device route a scripted model loops
past a small window while reporting usage only on request. The turn must
compact before the window fills. Both device protocols also check that
workspace-write refuses a write above the working directory and a write to
the Git index. Those cases grant the working directory alone, because the
default policy also allows the temporary directories and Linux puts the
fixture checkout under `/tmp`. Each first proves that a write inside the
working directory succeeds, then judges the denial by exit status, files and
the index. The error text differs between macOS and Linux. The Responses
verifier also checks that both event types report the blocked command, and
`blocked-prompt` checks that the interactive prompt shows it. The Responses
verifier separately checks that the default policy lets a command write to
its temporary directory.

Two cases attack the system's own sandbox. `swapped` puts another program where `skel`
is, and that one must never run. `linked-settings` works in a folder that the settings of the home are
links to, and no command may change them.

The verifier creates fresh repositories with root and nested instructions, a
tracked dirty file, a failing Python test and an optional unwanted MCP server.
The scripted model sends the patch through the shell tool. Core intercepts
and verifies it. The external verifier compares the complete worktree outside
`.git` against the expected bytes, file types, link targets and executable
bits before executing the test independently. It does not follow links.
It checks the exit status, tool results, restored history and child PID.
It never puts the verifier or reference solution in the test checkout.
The PTY case answers three scripted, fixture-specific approvals. Only run
the harness against binaries you trust.

## Do skills help?

Nobody has measured it with Skel yet. It takes your key and money, so nothing here does it. With
[SkillsBench](https://github.com/benchflow-ai/skillsbench) at `c4fd665ad7`, for each of your models:

1. Choose at least 20 of its 87 `tasks` before the first run. Build an image of each from its
   `environment`, with Skel, your profile and an `/etc/machine-id`. Put the task's skills into
   `extensions/skill` of the Skel home in it, and approve them there at a terminal.
2. Run `skel exec` on the text of `task.md` three times with `skills = true` and three times without,
   each in a fresh container and with the same `--max-spend`. `verifier/test.sh` says who passed.
3. Pair the runs by task, as [bench_stats.py](../../scripts/bench_stats.py) does. **Skills are for a model
   only if** the lower 95% bound of the difference in tasks passed is above zero. Else they stay off.

## macOS CI

The [macOS workflow](../../.github/workflows/skel-macos.yml) runs the fixtures, the changed crates,
the Core library and Core's integration tests for every push that changes more than prose, on `main`
and on any other branch of this repository. A branch that changes nothing in `codex-rs`, nor how the tests
run, leaves out the last two, as [ci_changes.py](../../scripts/ci_changes.py) decides. The desktop window has
[one of its own](../../.github/workflows/skel-desktop-macos.yml). They leave out what no system
changes: links, licenses, schemas and the build graph.

**They run on a Mac of our own**, a runner with the labels `self-hosted`, `macOS` and `ARM64`, as
GitHub has few Macs for a personal account and cancelled most jobs. It takes one job at a time and
keeps what it built. Its jobs inherit the environment of the terminal that started it, so start it from
a plain one; `test_skel.py` drops the Git settings that an editor's terminal may add. Within their job, the
fixtures run two at a time. **Require none of its checks
before a merge**: while that Mac is off, they wait.

**That Mac must never run a stranger's code**, and this repository is public. Both workflows start for a
push alone, which needs the right to write here, and leave out Dependabot's branches. Never give them
`pull_request`, and use these labels in no workflow that has it. A pull request from a fork can still
bring a workflow of its own that asks for the runner, so in the repository's settings, under Actions,
General, require approval for **all external contributors**, and read what a fork changes before you
approve its run.

These are for one system by nature, and have no counterpart on the other: the tests of the Linux
sandbox itself, a missing bubblewrap, [with_slow_shell.py](../../scripts/with_slow_shell.py), which
puts other shells in the place of the system's, and on macOS the network checks of the device route.

## Linux CI

The [Linux workflow](../../.github/workflows/skel-linux.yml) runs on GitHub's
x86-64 Ubuntu 24.04 runners. Every pull request and push to `main` runs the
suite above, unless only `.md` files at the root or in `docs`, or only the desktop
window, changed. Its parts run at the same time, each on a machine of its own:

- **What Skel is built from**, by [check_skel_graph.py](../../scripts/check_skel_graph.py), which
  fails if the desktop window, WezTerm or anything else from outside `codex-rs` and `skel` becomes
  part of Skel's build. It builds nothing.
- **Fixtures**, then the [build report](release.md#build-report).
- **Changed crates**: every crate that differs from stock Codex, whatever the pull request
  changes. The three Stateright models are among their tests: the
  [tool journal](../../codex-rs/history/tests/journal_model.rs), the
  [terminal interface](../../skel/cli/src/tui/model.rs) and the
  [conversation with Claude Code](../../skel/claude-code/src/flow_model.rs).
- **Linux sandbox**, by [check_linux_sandbox.py](../../scripts/check_linux_sandbox.py),
  which fails if a sandbox test skipped itself unexpectedly.
- **Core library**, then the [schemas](release.md#schemas), which fail if
  regenerating them changes a checked-in file.

**A missing test is a failure.** The suite names the tests of the three models and fails if one is
gone or ignored. A fixture script fails if it is missing, says nothing of what it checked or
says that it skipped itself.

**Links in the documents** are checked on every pull request, also one that changes only
prose.

**Licenses of the crates**, by [check_licenses.py](../../scripts/check_licenses.py), are checked
when a `Cargo.toml`, a lock file, the list or the check changes, in `codex-rs`, `skel` or `desktop`. It
fails on a crate whose license [deny.toml](../../codex-rs/deny.toml) does not allow, and shows that
on planted crates first.

**Core integration tests** run beside them, on a pull request that changes Core or a
crate below it, and on `main`. They notice changes to how Core runs turns, stops and
approvals that the suite does not.

The workflow starts for every pull request, and
[ci_changes.py](../../scripts/ci_changes.py) decides which tests have to run.
**CI result** is the check to require before a merge. It passes when the links hold and every
test job passed, or was skipped because nothing in the change matters to it. Do not require the
test jobs themselves: GitHub takes a skipped job for one that passed.

Tests for Windows Subsystem for Linux (WSL) may skip. So may
`packaged_bwrap_rejects_tampering`, which needs a build with a bundled
bubblewrap and its digest in `CODEX_BWRAP_SHA256`. This workflow has no such
build, so it never runs that test. The summary lists every skip. One test needs
root, so the script runs it again with sudo.

The build report is in each run's summary: the packages Skel reaches against
the recorded list, and the startup time and memory of the suite's build. A
difference in the list is a warning, not a failure.

The [release workflow](../../.github/workflows/release.yml) runs for a pushed version tag, or by
hand as a [rehearsal](release.md#publish-a-release) that publishes nothing. On Linux x86-64 and
macOS arm64 it builds the release binary, records its SHA-256, [packs it](release.md#package) as the
run's `skel-TARGET` artifact and runs the fixtures against it. On Linux it also runs Skel's release
tests. Its report adds the cold build time and the sizes of the binary and the archive, and on Linux
a rebuild after touching one file. The macOS half is new and has not run yet. The whole suite has
passed on an M4 Mac, not on GitHub's smaller runner.

```sh
gh workflow run release.yml --repo ngocdha/Skel
```

To run all tests on any branch, without a pull request:

```sh
gh workflow run skel-linux.yml --repo ngocdha/Skel --ref my-branch
```

A test that waits a fixed time for a shell passes on a quiet machine and fails now and
then on a busy runner. To find such tests at once, run them where every shell starts a
second late:

```sh
python3 scripts/with_slow_shell.py python3 scripts/test_skel.py --integration
```

What also fails with `--delay 0` has another cause. A failure is not always the test's
fault, so read it before raising a wait. This is for now and then, not for CI.

The [setup action](../../.github/actions/setup-skel-linux/action.yml) lifts
Ubuntu's AppArmor limit on user namespaces, which bubblewrap needs, and opens
`/dev/net/tun`. Claude runs against its fixture only. No job has a secret or
contacts a model.
