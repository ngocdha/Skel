"""Run the tests that cover Skel: changed crates, the Core library and local fixtures.

Every check runs even if an earlier one fails. The exit code is 1 if any did.
Nothing here contacts a model or an account. Cargo may download locked crates.
"""

import argparse
import json
import os
import shutil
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
    "skel",
    "skel-draw",
    "skel-events",
    "skel-tui",
    "codex-api",
    "codex-apply-patch",
    "codex-arg0",
    "codex-backend-client",
    "codex-claude-code",
    "codex-app-server-protocol",
    "codex-config",
    "codex-connectors",
    "codex-core-api",
    "codex-core-plugins",
    "codex-exec-server",
    "codex-extension-api",
    "codex-features",
    "codex-history",
    "codex-mcp",
    "codex-model-provider",
    "codex-model-provider-info",
    "codex-models-manager",
    "codex-network-proxy",
    "codex-plugin-archive-verification",
    "codex-plugin-materialization",
    "codex-prompts",
    "codex-protocol",
    "codex-rollout",
    "codex-rollout-trace",
    "codex-sandboxing",
    "codex-secrets",
    "codex-state",
    "codex-thread-store",
    "codex-tools",
    "codex-utils-output-truncation",
    "codex-utils-path",
    "codex-utils-pty",
    "core_test_support",
]
# These start the stock Code Mode host, a separate binary that Skel never runs.
CORE_SKIP = "code_mode_host::"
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
VERIFIERS = [
    ("verify_skel.py", "--cli", "skel"),
    ("verify_skel.py", "--cli", "skel", "--codex-defaults"),
    ("verify_skel_tui.py",),
    # The same, with sessions that outlive their terminal, and over a stand-in for SSH.
    ("verify_skel_detach.py",),
    # The engine of the desktop window, spoken to as the window does.
    ("verify_skel_window.py",),
    ("verify_skel_ssh.py",),
    ("verify_agent_routes.py",),
    ("verify_skel_chat.py",),
    ("verify_skel_hosted_responses.py",),
    ("verify_skel_custom_responses.py",),
    ("verify_skel_saved_output.py",),
    # Inherited settings for services Skel lacks start and contact nothing.
    ("verify_skel_startup.py",),
    # The live checkpoint check, rehearsed against the stand-in for DeepSeek.
    ("qualify_skel_deepseek_checkpoint.py", "--self-check"),
    ("verify_skel_chatgpt.py",),
    # Copies only Skel and hides other installed tools, like a clean install.
    ("verify_skel_recovery.py", "--standalone"),
]
MAC_VERIFIERS = [("verify_skel_device_network.py",)]
# Files inside a crate's folder that Cargo never reads. Phase 7 removed Skel's
# own, and a change to one does not mean the crate's tests must run.
NOT_BUILT = ("BUILD.bazel", ".bzl", ".py")
CLAUDE_VERIFIERS = [("verify_skel_claude.py",), ("verify_skel_window.py", "--claude")]


class Suite:
    def __init__(self):
        self.results = []
        self.lock = threading.Lock()

    def run(self, name, command, whole=False, **options):
        """Run a check. With `whole`, show its output at once when it ends, for checks side by side."""
        start = time.monotonic()
        if whole:
            options |= {"stdout": subprocess.PIPE, "stderr": subprocess.STDOUT}
        else:
            print(f"\n== {name}", flush=True)
        proc = subprocess.run(command, check=False, **options)
        with self.lock:
            if whole:
                print(f"\n== {name}", flush=True)
                sys.stdout.buffer.write(proc.stdout)
                sys.stdout.buffer.flush()
            self.results.append((name, proc.returncode, time.monotonic() - start))
        return proc.returncode == 0

    def report(self):
        print("\n== Summary")
        for name, code, seconds in self.results:
            status = "passed" if code == 0 else f"FAILED ({code})"
            print(f"{status:12} {seconds:6.0f} s  {name}")
        failed = sum(code != 0 for _, code, _ in self.results)
        print(f"{len(self.results) - failed} passed, {failed} failed")
        return int(failed > 0)


def cargo_env():
    # Some Core tests overflow the default 2 MiB thread stack. Keep in step
    # with rust_min_stack in the justfile.
    return {"RUST_MIN_STACK": str(8 * 1024 * 1024), **os.environ}


def crate_for_path(path):
    """Return the Cargo package name for a path under codex-rs/, if any."""
    candidate = (ROOT / path).resolve().parent
    while candidate != WORKSPACE and WORKSPACE in candidate.parents:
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


def crate_packages():
    """The packages whose tests run in one build. Another selection would build them anew."""
    linux = ["codex-linux-sandbox"] if sys.platform == "linux" else []
    return [flag for name in [*CRATES, *linux] for flag in ("-p", name)]


# Cargo starts each test program through this. Of several Cargos with the same programs, the first
# to make a program's folder runs it, so each runs once, and with what Cargo sets for it.
CLAIM = """#!/bin/sh
mkdir "$SKEL_CLAIMS/$(basename "$1")" 2>/dev/null || exit 0
exec "$@"
"""


def crate_tests(suite, cargo, jobs):
    packages = crate_packages()
    extra = modified_crates(set(packages[1::2]))
    if extra:
        print(
            f"\n== modified crates not in CRATES: {', '.join(extra)}. "
            "Add them, so that their tests run",
            flush=True,
        )
        suite.results.append(("every modified crate is in CRATES", 1, 0))
    test = ["cargo", "test", *cargo, "--no-fail-fast"]
    test += packages
    skip = []
    if sys.platform == "linux":
        skip = ["--", *(f"--skip={name}" for name in EXEC_SERVER_LINUX_SKIP)]
    if jobs == 1:
        suite.run("changed crates", [*test, *skip], cwd=WORKSPACE, env=cargo_env())
        return
    build = [*test, "--no-run"]
    if not suite.run("build changed crates", build, cwd=WORKSPACE, env=cargo_env()):
        return
    with tempfile.TemporaryDirectory() as tmp:
        claim = Path(tmp) / "claim"
        claim.write_text(CLAIM)
        claim.chmod(0o755)
        claims = Path(tmp) / "claims"
        claims.mkdir()
        env = cargo_env() | {"SKEL_CLAIMS": str(claims)}
        runner = ["--config", f"target.'cfg(all())'.runner = {json.dumps(str(claim))}"]
        # The programs have the documentation's examples to themselves.
        test[2:2] = [*runner, "--lib", "--bins", "--tests"]

        def run(job):
            name = f"changed crates, {job} of {jobs} side by side"
            suite.run(name, [*test, *skip], True, cwd=WORKSPACE, env=env)

        with ThreadPoolExecutor(jobs) as pool:
            list(pool.map(run, range(1, jobs + 1)))
        ran = len(list(claims.iterdir()))
        print(f"\n{ran} test programs ran, each once", flush=True)
        if not ran:
            suite.results.append(("a test program ran", 1, 0))
    doc = ["cargo", "test", *cargo, "--no-fail-fast", "--doc"]
    suite.run("documentation examples", [*doc, *packages], cwd=WORKSPACE, env=cargo_env())


def core_tests(suite, cargo):
    test = ["cargo", "test", *cargo, "--no-fail-fast", "-p", "codex-core", "--lib"]
    suite.run(
        "core library",
        [*test, "--", "--skip", CORE_SKIP],
        cwd=WORKSPACE,
        env=cargo_env(),
    )


def part_of(names, part, parts):
    """Every `parts`-th name. Tests that are slow together stand together, so this spreads them."""
    return sorted(names)[part - 1 :: parts]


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
    env = cargo_env()
    for message in map(json.loads, proc.stdout.splitlines()):
        if message.get("executable"):
            env[f"CARGO_BIN_EXE_{message['target']['name']}"] = message["executable"]
    # Threads are capped because many of these tests time real processes.
    # The same packages, so that nothing is built again.
    test = ["cargo", "test", *cargo, *packages, "--test", "all", "--"]
    name, chosen = "core integration", []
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
        chosen = part_of(names, part, parts)
        name += f", part {part} of {parts}, {len(chosen)} of {len(names)} tests"
        if listed.returncode or not chosen:
            suite.results.append((name, 1, 0))
            return
        chosen = ["--exact", *chosen]
    suite.run(name, [*test, "--test-threads", "6", *chosen], cwd=WORKSPACE, env=env)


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


def fixtures(suite, binary, claude_binary, jobs):
    verifiers = VERIFIERS + (MAC_VERIFIERS if sys.platform == "darwin" else [])
    runs = [(binary, v) for v in verifiers]
    if claude_binary:
        runs += [(claude_binary, verifier) for verifier in CLAUDE_VERIFIERS]

    def check(run):
        path, (script, *args) = run
        command = [sys.executable, ROOT / "scripts" / script, *args, "--binary", path]
        suite.run(script, command, jobs > 1, cwd=ROOT)

    # The one that takes as long as half of the others begins first.
    if jobs > 1:
        runs.sort(key=lambda run: run[1][0] != "verify_skel_recovery.py")
    with ThreadPoolExecutor(jobs) as pool:
        list(pool.map(check, runs))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    only = parser.add_mutually_exclusive_group()
    # CI runs --fixtures, --crates and --core in a job each. Together they must
    # stay all of the suite.
    only.add_argument(
        "--fixtures", action="store_true", help="run only the fixture scripts"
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
        "--jobs",
        type=int,
        default=1,
        help="run this many fixtures, or programs with crate tests, side by side",
    )
    parser.add_argument(
        "--part",
        default="1/1",
        metavar="N/OF",
        help="run only this part of Core's integration tests",
    )
    args = parser.parse_args()
    part, _, parts = args.part.partition("/")
    if not (part.isdecimal() and parts.isdecimal() and 1 <= int(part) <= int(parts)):
        parser.error("--part takes a part and the number of parts, such as 1/2")
    if args.part != "1/1" and not args.integration:
        parser.error("--part only applies to --integration")
    if args.jobs < 1:
        parser.error("--jobs takes 1 or more")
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
            fixtures(suite, args.binary.resolve(), None, args.jobs)
            return suite.report()
        if everything or args.fixtures:
            # The fixture build cannot start the real Claude CLI. Build it first
            # so the target directory is left with the ordinary binary.
            claude = build(suite, cargo, Path(tmp) / "skel-claude", "claude-fixtures")
            binary = build(suite, cargo, Path(tmp) / "skel")
            if binary:
                fixtures(suite, binary, claude, args.jobs)
    if everything or args.rust or args.crates:
        crate_tests(suite, cargo, args.jobs)
    if everything or args.rust or args.core:
        core_tests(suite, cargo)
    return suite.report()


if __name__ == "__main__":
    sys.exit(main())
