"""Run the tests that cover Skel: links in its documents, changed crates, Core and local fixtures.

Every check runs even if an earlier one fails. The exit code is 1 if any did.
Nothing here contacts a model or an account. Cargo may download locked crates.
"""

import argparse
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WORKSPACE = ROOT / "codex-rs"
PROFILE = "dev-small"
# Crates whose sources differ from stock Codex. Core is tested separately.
CRATES = [
    "codex-feedback",
    "codex-file-system",
    "codex-memories-read",
    "codex-agent-identity",
    "skel",
    "skel-draw",
    "skel-events",
    "skel-tui",
    "codex-api",
    "codex-apply-patch",
    "codex-arg0",
    "codex-backend-client",
    "codex-build-info",
    "codex-antigravity",
    "codex-claude-code",
    "codex-app-server-protocol",
    "codex-code-mode",
    "codex-code-mode-protocol",
    "codex-config",
    "codex-connectors",
    "codex-core-api",
    "codex-core-plugins",
    "codex-exec-server",
    "codex-execpolicy-rules",
    "codex-extension-api",
    "codex-extension-items",
    "codex-features",
    "codex-git-utils",
    "codex-guardian-reviewer",
    "codex-guardian-v2",
    "codex-history",
    "codex-home",
    "codex-hooks",
    "codex-http-client",
    "codex-image-generation-extension",
    "codex-login",
    "codex-mcp",
    "codex-model-provider",
    "codex-model-provider-info",
    "codex-models-manager",
    "codex-mxc-sandbox",
    "codex-network-proxy",
    "codex-plugin-archive-verification",
    "codex-plugin-materialization",
    "codex-prompts",
    "codex-protocol",
    "codex-rmcp-client",
    "codex-rollout",
    "codex-rollout-trace",
    "codex-sandboxing",
    "codex-secrets",
    "codex-skills-extension",
    "codex-state",
    "codex-thread-store",
    "codex-tools",
    "codex-user-input",
    "codex-utils-cache",
    "codex-utils-cached-str",
    "codex-utils-cargo-bin",
    "codex-utils-image",
    "codex-utils-output-truncation",
    "codex-utils-path",
    "codex-utils-path-uri",
    "codex-utils-pty",
    "codex-web-search-extension",
    "codex-websocket-auth",
    "codex-windows-sandbox",
    "core_test_support",
]
# The crates of the first of two parts. With their builds they take about as long as all others, which
# the second part has: one that is missing here is tested there, and never nowhere. The crates of
# the Stateright models are among them, so that one part can check for all models.
FIRST_PART = [
    "skel",
    "codex-claude-code",
    "codex-history",
    "codex-login",
    "codex-rollout",
    "codex-secrets",
]
# Their tests change metrics that belong to the whole process, so they run one at a time.
SERIAL_CRATES = ["codex-otel"]
# Four `codex-exec-server` tests that run a shell snapshot under the Linux
# sandbox. They fail on Linux at the stock Codex commit Skel forked from
# (`e783d554bf`) too, on a GitHub Ubuntu runner and in a Debian container, and
# pass on macOS. The names are whole test names, so no other test is skipped.
EXEC_SERVER_LINUX_SKIP = [
    "shell_snapshot_concurrent_replays_keep_independent_readers::blocked_descriptor_path",
    "shell_snapshot_v2_capture_failure_falls_back_and_retries::remote_pipe_recovery",
    "shell_snapshot_v2_capture_failure_falls_back_and_retries::remote_tty_recovery",
    "shell_snapshot_v2_filters_profile_exports_and_stays_in_memory::remote_sandbox",
]
# Other crates' programs that Core's integration tests start. Cargo does not
# build them for Core's tests, which then fail as if the programs were gone.
CORE_HELPERS = ["codex-rmcp-client"]
# How long a fixture script may take, in seconds. The longest takes 14 minutes on a slow machine.
LONGEST = 40 * 60
VERIFIERS = [
    ("verify_skel.py", "--cli", "skel"),
    ("verify_skel.py", "--cli", "skel", "--codex-defaults"),
    ("verify_skel_tui.py",),
    # The same, with sessions that outlive their terminal, and over a stand-in for SSH.
    ("verify_skel_detach.py",),
    # The engine of the desktop window, spoken to as the window does.
    ("verify_skel_window.py",),
    # Hostile MCP servers, approved at a terminal and held by the real sandbox.
    ("verify_skel_mcp.py",),
    ("verify_skel_ssh.py",),
    # Commands and files on another machine, for which a part of this one stands in.
    ("verify_skel_remote.py",),
    # A skill from the folder that a person writes to a script in the sandbox.
    ("verify_skel_skills.py",),
    ("verify_agent_routes.py",),
    # What small models and strict templates on the user's own server need.
    ("verify_skel_own_server.py",),
    ("verify_skel_chat.py",),
    # The entry for the Harness Leaderboard, by its own manifest.
    ("verify_skel_board.py",),
    ("verify_skel_hosted_responses.py",),
    ("verify_skel_custom_responses.py",),
    ("verify_skel_saved_output.py",),
    # Inherited settings for services Skel lacks start and contact nothing.
    ("verify_skel_startup.py",),
    # The live checkpoint check, rehearsed against the stand-in for DeepSeek.
    ("qualify_skel_deepseek_checkpoint.py", "--self-check"),
    # What compaction keeps, measured with a scripted model and a stand-in endpoint.
    ("eval_skel_compaction.py", "--self-check"),
    # The run with a real model at every step, rehearsed against a stand-in for it.
    ("eval_skel_compaction_relay.py", "--self-check"),
    # Recall in a long context that is never compacted, rehearsed the same way.
    ("eval_skel_context_length.py", "--self-check"),
    ("verify_skel_chatgpt.py",),
    # Copies only Skel and hides other installed tools, like a clean install.
    ("verify_skel_recovery.py", "--standalone"),
    # The benchmark runner checks itself with planted cases.
    ("bench_skel.py", "--self-check"),
]
# These measure how long something takes, or give a server one second to start. They run alone, after
# the others.
ALONE = ["verify_skel_chat.py", "verify_skel_startup.py", "verify_skel_network.py"]
MAC_VERIFIERS = [("verify_skel_device_network.py",)]
# Which sites commands reach, and a login that they never see. Nobody has tried it on a Mac.
LINUX_VERIFIERS = [("verify_skel_network.py",)]
# Files inside a crate's folder that Cargo never reads. Phase 7 removed Skel's
# own, and a change to one does not mean the crate's tests must run.
NOT_BUILT = ("BUILD.bazel", ".bzl", ".py")
# The Stateright models, as the crates' tests name them. They run with their crates, and the
# suite fails when one is gone: a model that was renamed, moved or left out checks nothing.
MODELS = {
    "the tool journal": [
        "every_interleaving_keeps_the_journal_resumable",
        "a_checkpoint_from_a_step_keeps_what_came_before_it",
        "a_third_step_sees_what_a_resume_or_a_fallback_left",
        "each_property_catches_its_bug",
        "a_checkpoint_beside_another_call_is_contained",
    ],
    "the terminal interface": [
        "tui::model::every_message_is_read_once_or_given_back",
        "tui::model::every_command_is_told_as_it_was",
        "tui::model::turns_that_overlap_are_told_apart",
        "tui::model::a_message_between_calls_changes_only_what_runs",
        "tui::model::an_answer_for_a_host_reaches_only_its_request",
        "tui::model::a_session_goes_on_without_its_terminal",
        "tui::model::an_answer_is_shown_while_it_comes_and_never_after",
        "tui::model::each_property_catches_its_fault",
    ],
    "the conversation with Claude Code": [
        "flow::model::no_order_of_events_breaks_the_conversation",
        "flow::model::without_a_report_no_answer_is_used",
        "flow::model::the_model_notices_when_claude_code_differs",
    ],
}
CLAUDE_VERIFIERS = [
    ("verify_skel_claude.py",),
    ("verify_skel_antigravity.py",),
    ("verify_skel_window.py", "--claude"),
    ("verify_skel_mcp.py", "--claude"),
]


class Suite:
    def __init__(self):
        self.results = []
        self.saying = threading.Lock()

    def run(self, name, command, **options):
        print(f"\n== {name}", flush=True)
        start = time.monotonic()
        code = subprocess.run(command, check=False, **options).returncode
        self.results.append((name, code, time.monotonic() - start))
        return code == 0

    def check(self, name, command, alone=True, **options):
        """Like `run`, for a fixture script, which also fails when it checked nothing.

        Each says what it checked. Its words go through a file, as a process that it leaves
        behind would hold a pipe open. Unless it runs alone, they are shown once it is over, so
        that those of two scripts do not mix.
        """
        if alone:
            print(f"\n== {name}", flush=True)
        start = time.monotonic()
        said, stuck = b"", False
        # Python says where each thread is when it is told to abort.
        options["env"] = {**options.get("env", os.environ), "PYTHONFAULTHANDLER": "1"}
        with (
            tempfile.TemporaryFile() as out,
            subprocess.Popen(
                command,
                stdout=out,
                stderr=None if alone else subprocess.STDOUT,
                **options,
            ) as proc,
        ):
            while True:
                ended = proc.poll() is not None
                # The script writes at the file's own position, so this must not move it.
                while more := os.pread(out.fileno(), 1 << 16, len(said)):
                    said += more
                    if alone:
                        sys.stdout.buffer.write(more)
                        sys.stdout.buffer.flush()
                if ended:
                    break
                if not stuck and time.monotonic() - start > LONGEST:
                    stuck = True
                    proc.send_signal(signal.SIGABRT)
                time.sleep(0.1)
        code = proc.returncode
        skipped = b'{"skipped"' in said
        with self.saying:
            if not alone:
                print(f"\n== {name}", flush=True)
                sys.stdout.buffer.write(said)
                sys.stdout.buffer.flush()
            if code == 0 and (skipped or not said.strip()):
                print(f"{name} checked nothing", flush=True)
                code = 1
            if stuck:
                print(f"{name} was stopped after {LONGEST} s", flush=True)
            self.results.append((name, code, time.monotonic() - start))

    def report(self):
        print("\n== Summary")
        for name, code, seconds in self.results:
            status = "passed" if code == 0 else f"FAILED ({code})"
            print(f"{status:12} {seconds:6.0f} s  {name}")
        failed = sum(code != 0 for _, code, _ in self.results)
        print(f"{len(self.results) - failed} passed, {failed} failed")
        return int(failed > 0)


def crate_for_path(path):
    """Return the Cargo package name for a path under codex-rs/ or skel/, if any."""
    candidate = (ROOT / path).resolve().parent
    while any(folder in candidate.parents for folder in (WORKSPACE, ROOT / "skel")):
        manifest = candidate / "Cargo.toml"
        if manifest.is_file():
            with manifest.open("rb") as handle:
                return tomllib.load(handle).get("package", {}).get("name")
        candidate = candidate.parent
    return None


def modified_crates(known):
    """Find workspace crates changed vs the base branch or working tree."""
    base = f"origin/{os.environ.get('GITHUB_BASE_REF') or 'main'}"
    diffs = [["git", "diff", "--name-only", "HEAD"]]
    # CI checks out a merge commit without the base branch. Its first parent
    # is the base, as long as the checkout fetched two commits.
    for ref, compared in ((base, f"{base}...HEAD"), ("HEAD^1", "HEAD^1")):
        found = subprocess.run(
            ["git", "rev-parse", "--verify", "--quiet", ref],
            cwd=ROOT,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
        if found.returncode == 0:
            diffs.insert(0, ["git", "diff", "--name-only", compared])
            break
    extra = set()
    for cmd in diffs:
        proc = subprocess.run(
            cmd,
            cwd=ROOT,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            check=False,
        )
        if proc.returncode != 0:
            continue
        for line in proc.stdout.splitlines():
            if line.endswith(NOT_BUILT):
                continue
            name = crate_for_path(line)
            if (
                name
                and name not in known
                and name not in ("codex-core", "codex-linux-sandbox")
            ):
                extra.add(name)
    return sorted(extra)


def crate_tests(suite, cargo, part=1, parts=1):
    packages = list(CRATES)
    if sys.platform == "linux":
        packages.append("codex-linux-sandbox")
    extra = modified_crates({*packages, *SERIAL_CRATES})
    if extra:
        print(
            f"\n== modified crates not in CRATES: {', '.join(extra)}. "
            "Add them, so that their tests run",
            flush=True,
        )
        suite.results.append(("every modified crate is in CRATES", 1, 0))
    name = "changed crates"
    if parts > 1:
        packages = [own for own in packages if (own in FIRST_PART) == (part == 1)]
        name += f", part {part} of {parts}"
    test = ["cargo", "test", *cargo, "--no-fail-fast"]
    test += [flag for name in packages for flag in ("-p", name)]
    skip = EXEC_SERVER_LINUX_SKIP if sys.platform == "linux" else []
    suite.run(
        name,
        [*test, "--", *(f"--skip={name}" for name in skip)],
        cwd=WORKSPACE,
    )
    if part == parts:
        serial = ["cargo", "test", *cargo, "--no-fail-fast"]
        serial += [flag for name in SERIAL_CRATES for flag in ("-p", name)]
        suite.run(
            "crates tested serially",
            [*serial, "--", "--test-threads=1"],
            cwd=WORKSPACE,
        )
    if part == 1:
        models(suite, test)


def test_names(test, *options):
    """The tests that a `cargo test` command has."""
    # The same packages and so the same build. --tests leaves out the examples in comments.
    listed = subprocess.run(
        [*test, "--tests", "--", "--list", "--format", "terse", *options],
        cwd=WORKSPACE,
        stdout=subprocess.PIPE,
        text=True,
        check=True,
    )
    lines = listed.stdout.splitlines()
    return {line.removesuffix(": test") for line in lines if line.endswith(": test")}


def models(suite, test):
    """Fail for a Stateright model that is not among the tests that just ran."""
    print("\n== Stateright models", flush=True)
    start = time.monotonic()
    try:
        ran = test_names(test) - test_names(test, "--ignored")
    except subprocess.CalledProcessError as err:
        print(f"Cannot list the tests: {err}")
        ran = set()
    seconds = time.monotonic() - start
    for model, names in MODELS.items():
        missing = [name for name in names if name not in ran]
        for name in missing:
            print(f"did not run: {name}")
        suite.results.append((f"model of {model} is there", int(bool(missing)), seconds))
        seconds = 0


def core_tests(suite, cargo):
    test = ["cargo", "test", *cargo, "--no-fail-fast", "-p", "codex-core", "--lib"]
    suite.run("core library", test, cwd=WORKSPACE)


def others(names, part, parts):
    """The tests that a part leaves to the others. Each part takes every `parts`-th name, as tests
    that are slow together stand together.

    Naming what to skip is safer than naming what to run: a test that the list lacks runs in every
    part and not in none. Core's macros also register some tests twice, and of those Cargo's test
    runner would start only one for a name.
    """
    names = sorted(set(names))
    return [name for i, name in enumerate(names) if i % parts != part - 1]


def integration_tests(suite, cargo, part, parts):
    """Build Core's integration tests and the programs they start in one go, then run the tests."""
    name = "build core integration tests"
    packages = [flag for own in ("codex-core", *CORE_HELPERS) for flag in ("-p", own)]
    command = ["cargo", "build", *cargo, *packages, "--bins", "--test", "all"]
    print(f"\n== {name}", flush=True)
    start = time.monotonic()
    proc = subprocess.run(
        [*command, "--message-format", "json-render-diagnostics"],
        cwd=WORKSPACE,
        stdout=subprocess.PIPE,
        text=True,
        check=False,
    )
    suite.results.append((name, proc.returncode, time.monotonic() - start))
    if proc.returncode:
        return
    env = dict(os.environ)
    for message in map(json.loads, proc.stdout.splitlines()):
        if message.get("executable"):
            env[f"CARGO_BIN_EXE_{message['target']['name']}"] = message["executable"]
    # Threads are capped because many of these tests time real processes. GitHub's Macs have three
    # CPUs, where six tests at once kept some shells from starting in time.
    threads = str(min(6, os.cpu_count() or 6))
    # The same packages, so that nothing is built again.
    test = ["cargo", "test", *cargo, *packages, "--test", "all", "--"]
    name, skipped = "core integration", []
    if parts > 1:
        listed = subprocess.run(
            [*test, "--list", "--format", "terse"],
            cwd=WORKSPACE,
            env=env,
            stdout=subprocess.PIPE,
            text=True,
            check=False,
        )
        names = [
            line.removesuffix(": test")
            for line in listed.stdout.splitlines()
            if line.endswith(": test")
        ]
        skip = others(names, part, parts)
        name += f", part {part} of {parts}"
        if listed.returncode or not skip:
            suite.results.append((name, 1, 0))
            return
        skipped = ["--exact", *(f"--skip={own}" for own in skip)]
    suite.run(name, [*test, "--test-threads", threads, *skipped], cwd=WORKSPACE, env=env)


def build(suite, cargo, target, *features):
    """Build Skel and copy it, since the next build replaces the same file."""
    name = "build skel" + "".join(f" with {f}" for f in features)
    command = ["cargo", "build", *cargo, "-p", "skel"]
    command += [flag for f in features for flag in ("--features", f)]
    print(f"\n== {name}", flush=True)
    start = time.monotonic()
    proc = subprocess.run(
        [*command, "--message-format", "json-render-diagnostics"],
        cwd=WORKSPACE,
        stdout=subprocess.PIPE,
        text=True,
        check=False,
    )
    suite.results.append((name, proc.returncode, time.monotonic() - start))
    if proc.returncode:
        return None
    built = [
        message["executable"]
        for message in map(json.loads, proc.stdout.splitlines())
        if message.get("executable") and message["target"]["name"] == "skel"
    ]
    return shutil.copy2(built[-1], target)


def keep_from_models():
    """See that no test can reach a model that somebody pays for, whatever a mistake in it asks for.

    The keys that this shell has go. Core's own tests set those that they need, and none is real."""
    ends = ("_API_KEY", "_AUTH_TOKEN", "_OAUTH_TOKEN", "_ACCESS_TOKEN")
    for name in [name for name in os.environ if name.endswith(ends)]:
        del os.environ[name]


def fixtures(suite, binary, claude_binary, at_once):
    """Run the fixture scripts, `at_once` of them side by side. Each has its own folders and ports.
    They come from one queue, so that no side is left with all the slow ones. Those in `ALONE` follow,
    one at a time."""
    verifiers = VERIFIERS + (MAC_VERIFIERS if sys.platform == "darwin" else LINUX_VERIFIERS)
    runs = [(binary, v) for v in verifiers]
    if claude_binary:
        runs += [(claude_binary, verifier) for verifier in CLAUDE_VERIFIERS]

    def check(run, alone=at_once == 1):
        path, (script, *args) = run
        suite.check(
            script,
            [sys.executable, ROOT / "scripts" / script, *args, "--binary", path],
            alone=alone,
            cwd=ROOT,
        )

    last = [run for run in runs if at_once > 1 and run[1][0] in ALONE]
    with ThreadPoolExecutor(at_once) as pool:
        list(pool.map(check, [run for run in runs if run not in last]))
    for run in last:
        check(run, alone=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    only = parser.add_mutually_exclusive_group()
    # CI runs --fixtures, --crates and --core in a job each. Together they must
    # stay all of the suite.
    only.add_argument(
        "--fixtures",
        action="store_true",
        help="run only the link check and the fixture scripts",
    )
    only.add_argument(
        "--crates", action="store_true", help="run only the changed crates' tests"
    )
    only.add_argument(
        "--core", action="store_true", help="run only the Core library's tests"
    )
    only.add_argument(
        "--rust", action="store_true", help="run --crates and --core, not the fixtures"
    )
    only.add_argument(
        "--integration",
        action="store_true",
        help="run only Core's integration tests, which nothing else here runs",
    )
    parser.add_argument(
        "--binary",
        type=Path,
        help="check this Skel build with the fixtures. Skips the Rust tests and Claude",
    )
    parser.add_argument(
        "--offline", action="store_true", help="do not let Cargo download crates"
    )
    parser.add_argument(
        "--part",
        default="1/1",
        metavar="N/OF",
        help="run only this part of Core's integration tests, or 1/2 or 2/2 of the changed crates",
    )
    parser.add_argument(
        "--at-once",
        type=int,
        choices=range(1, 5),
        default=1,
        help="how many fixture scripts run side by side",
    )
    args = parser.parse_args()
    # Git's settings from whoever started this, such as an editor's terminal, reach
    # past the tests' own and can forbid the bare repositories that some of them make.
    os.environ.pop("GIT_CONFIG_PARAMETERS", None)
    keep_from_models()
    part, _, parts = args.part.partition("/")
    if not (part.isdecimal() and parts.isdecimal() and 1 <= int(part) <= int(parts)):
        parser.error("--part takes a part and the number of parts, such as 1/2")
    if args.part != "1/1" and not (args.integration or args.crates):
        parser.error("--part only applies to --integration and --crates")
    if args.crates and int(parts) > 2:
        parser.error("the changed crates have two parts")
    if args.at_once > 1 and (args.rust or args.crates or args.core or args.integration):
        parser.error("--at-once only applies to the fixtures")
    if args.binary and (args.rust or args.crates or args.core or args.integration):
        parser.error("--binary only applies to the fixtures")
    if args.binary and not args.binary.is_file():
        parser.error(f"no such file: {args.binary}")

    cargo = ["--locked", "--profile", PROFILE]
    if args.offline:
        cargo.append("--offline")
    suite = Suite()
    if args.integration:
        integration_tests(suite, cargo, int(part), int(parts))
        return suite.report()
    everything = not (args.fixtures or args.crates or args.core or args.rust)
    with tempfile.TemporaryDirectory() as tmp:
        if args.binary:
            print("Skipping Claude Code. Its offline checks need a fixture build.")
            fixtures(suite, args.binary.resolve(), None, args.at_once)
            return suite.report()
        if everything or args.fixtures:
            # It takes no time and needs no build, so it comes first.
            links = [sys.executable, ROOT / "scripts/check_links.py"]
            suite.run("check_links.py", links, cwd=ROOT)
            workflows = [sys.executable, ROOT / "scripts/check_workflows.py"]
            suite.run("check_workflows.py", workflows, cwd=ROOT)
            # The fixture build cannot start the real Claude CLI. Build it first
            # so the target directory is left with the ordinary binary.
            claude = build(suite, cargo, Path(tmp) / "skel-claude", "claude-fixtures")
            binary = build(suite, cargo, Path(tmp) / "skel")
            if binary:
                fixtures(suite, binary, claude, args.at_once)
    if everything or args.rust or args.crates:
        crate_tests(suite, cargo, int(part), int(parts))
    if everything or args.rust or args.core:
        core_tests(suite, cargo)
    return suite.report()


if __name__ == "__main__":
    sys.exit(main())
