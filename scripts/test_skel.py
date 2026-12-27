"""Run the tests that cover Skel: links in its documents, changed crates, Core and local fixtures.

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
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WORKSPACE = ROOT / "codex-rs"
PROFILE = "dev-small"
# Crates whose sources differ from stock Codex. Core is tested separately.
CRATES = [
    "codex-feedback",
    "codex-file-system",
    "codex-memories-read",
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
    "codex-guardian-reviewer",
    "codex-history",
    "codex-home",
    "codex-http-client",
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
    "codex-utils-cargo-bin",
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
    # Commands and files on another machine, for which a namespace of this one stands in.
    ("verify_skel_remote.py",),
    ("verify_agent_routes.py",),
    ("verify_skel_chat.py",),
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
]
MAC_VERIFIERS = [("verify_skel_device_network.py",)]
# The benchmark runner checks itself with planted cases. Some hide bubblewrap, which only Linux has.
LINUX_VERIFIERS = [("bench_skel.py", "--self-check")]
# Files inside a crate's folder that Cargo never reads. Phase 7 removed Skel's
# own, and a change to one does not mean the crate's tests must run.
NOT_BUILT = ("BUILD.bazel", ".bzl", ".py")
CLAUDE_VERIFIERS = [("verify_skel_claude.py",), ("verify_skel_window.py", "--claude")]


class Suite:
    def __init__(self):
        self.results = []

    def run(self, name, command, **options):
        print(f"\n== {name}", flush=True)
        start = time.monotonic()
        code = subprocess.run(command, check=False, **options).returncode
        self.results.append((name, code, time.monotonic() - start))
        return code == 0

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


def crate_tests(suite, cargo):
    packages = list(CRATES)
    if sys.platform == "linux":
        packages.append("codex-linux-sandbox")
    extra = modified_crates(set(packages))
    if extra:
        print(
            f"\n== modified crates not in CRATES: {', '.join(extra)}. "
            "Add them, so that their tests run",
            flush=True,
        )
        suite.results.append(("every modified crate is in CRATES", 1, 0))
    test = ["cargo", "test", *cargo, "--no-fail-fast"]
    test += [flag for name in packages for flag in ("-p", name)]
    if sys.platform == "linux":
        test += ["--", *(f"--skip={name}" for name in EXEC_SERVER_LINUX_SKIP)]
    suite.run("changed crates", test, cwd=WORKSPACE, env=cargo_env())


def core_tests(suite, cargo):
    test = ["cargo", "test", *cargo, "--no-fail-fast", "-p", "codex-core", "--lib"]
    suite.run(
        "core library",
        [*test, "--", "--skip", CORE_SKIP],
        cwd=WORKSPACE,
        env=cargo_env(),
    )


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
    env = cargo_env()
    for message in map(json.loads, proc.stdout.splitlines()):
        if message.get("executable"):
            env[f"CARGO_BIN_EXE_{message['target']['name']}"] = message["executable"]
    # Threads are capped because many of these tests time real processes.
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
    suite.run(name, [*test, "--test-threads", "6", *skipped], cwd=WORKSPACE, env=env)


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


def fixtures(suite, binary, claude_binary):
    verifiers = VERIFIERS + (MAC_VERIFIERS if sys.platform == "darwin" else [])
    verifiers = verifiers + (LINUX_VERIFIERS if sys.platform == "linux" else [])
    runs = [(binary, v) for v in verifiers]
    if claude_binary:
        runs += [(claude_binary, verifier) for verifier in CLAUDE_VERIFIERS]
    for path, (script, *args) in runs:
        suite.run(
            script,
            [sys.executable, ROOT / "scripts" / script, *args, "--binary", path],
            cwd=ROOT,
        )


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
        help="run only this part of Core's integration tests",
    )
    args = parser.parse_args()
    part, _, parts = args.part.partition("/")
    if not (part.isdecimal() and parts.isdecimal() and 1 <= int(part) <= int(parts)):
        parser.error("--part takes a part and the number of parts, such as 1/2")
    if args.part != "1/1" and not args.integration:
        parser.error("--part only applies to --integration")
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
            fixtures(suite, args.binary.resolve(), None)
            return suite.report()
        if everything or args.fixtures:
            # It takes no time and needs no build, so it comes first.
            links = [sys.executable, ROOT / "scripts/check_links.py"]
            suite.run("check_links.py", links, cwd=ROOT)
            # The fixture build cannot start the real Claude CLI. Build it first
            # so the target directory is left with the ordinary binary.
            claude = build(suite, cargo, Path(tmp) / "skel-claude", "claude-fixtures")
            binary = build(suite, cargo, Path(tmp) / "skel")
            if binary:
                fixtures(suite, binary, claude)
    if everything or args.rust or args.crates:
        crate_tests(suite, cargo)
    if everything or args.rust or args.core:
        core_tests(suite, cargo)
    return suite.report()


if __name__ == "__main__":
    sys.exit(main())
