"""Run the Linux sandbox tests and fail if any skipped itself unexpectedly.

The tests print "skipping ..." and pass when bubblewrap, user namespaces or
/dev/net/tun are missing. One needs root, so it runs a second time with sudo.
Tests for WSL may skip. So may the bundled bubblewrap's tampering test, which
needs a build that embeds that binary's digest. The summary lists both.
"""

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path

from test_skel import PROFILE, WORKSPACE, crate_packages

PACKAGE = "codex-linux-sandbox"
ROOT_TEST = "root_metadata_symlinks_cannot_reopen_approved_denials"
EXPECTED = ("skipping WSL", "skipping packaged bwrap test: this build has no")
SKIP = re.compile(r"skipping .*", re.IGNORECASE)
NEEDS_ROOT = ("skipping root metadata test: bwrap: setting up uid map",)


def build(cargo):
    """Build the integration tests. Return their binary and the sandbox helper."""
    proc = subprocess.run(
        [*cargo, "--no-run", "--message-format", "json-render-diagnostics"],
        cwd=WORKSPACE,
        stdout=subprocess.PIPE,
        text=True,
        check=True,
    )
    built = {
        (message["target"]["name"], message["profile"]["test"]): message["executable"]
        for message in map(json.loads, proc.stdout.splitlines())
        if message.get("executable")
        and Path(message["manifest_path"]).parent.name == "linux-sandbox"
    }
    return built["all", True], built[PACKAGE, False]


def run(name, command, allowed):
    """Run tests with their output shown. Return the problems and allowed skips."""
    print(f"\n== {name}", flush=True)
    proc = subprocess.run(
        command,
        cwd=WORKSPACE / "linux-sandbox",
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        errors="replace",
        check=False,
    )
    print(proc.stdout, flush=True)
    problems = [] if proc.returncode == 0 else [f"exit code {proc.returncode}"]
    if "test result: ok. 0 passed" in proc.stdout:
        problems.append("no test ran")
    # Parallel tests share the output, so a message can follow other text.
    skips = SKIP.findall(proc.stdout)
    problems += [skip for skip in skips if not skip.startswith(allowed)]
    expected = [skip for skip in skips if skip.startswith(EXPECTED)]
    return [f"{name}: {problem}" for problem in problems], expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--offline", action="store_true", help="do not let Cargo download crates"
    )
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("these tests only run on Linux")
    if os.geteuid() == 0:
        parser.error("run this as an ordinary user that can use sudo")

    # The suite's own build: another choice of packages would compile them again.
    cargo = ["cargo", "test", "--locked", "--profile", PROFILE, *crate_packages()]
    if args.offline:
        cargo.append("--offline")
    tests, helper = build(cargo)
    env = ["env", f"CARGO_BIN_EXE_{PACKAGE}={helper}", f"PATH={os.environ['PATH']}"]

    problems, skips = run(
        "ordinary user", [*env, tests, "--nocapture"], EXPECTED + NEEDS_ROOT
    )
    root_problems, _ = run(
        "root", ["sudo", "-n", *env, tests, "--nocapture", ROOT_TEST], ()
    )
    problems += root_problems
    print("\n== Summary")
    for skip in skips:
        print(f"SKIPPED {skip.removeprefix('skipping ')}")
    for problem in problems:
        print(f"FAILED  {problem}")
    if not problems:
        others = "Every other" if skips else "Every"
        print(f"{others} sandbox test ran and passed")
    return int(bool(problems))


if __name__ == "__main__":
    sys.exit(main())
