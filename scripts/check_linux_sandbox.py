"""Run the Linux sandbox tests and fail if any of them skipped itself.

The tests print a message and pass when bubblewrap, user namespaces or
/dev/net/tun are missing. One needs root, so it runs a second time with sudo.
"""

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

WORKSPACE = Path(__file__).resolve().parents[1] / "codex-rs"
PACKAGE = "codex-linux-sandbox"
ROOT_TEST = "root_metadata_symlinks_cannot_reopen_approved_denials"
WINDOWS = ("skipping WSL",)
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
    }
    return built["all", True], built[PACKAGE, False]


def run(name, command, allowed):
    """Run tests with their output shown. Return the problems found."""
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
    for line in proc.stdout.splitlines():
        message = line[line.find("skipping ") :] if "skipping " in line else ""
        if message and not message.startswith(allowed):
            problems.append(message)
    return [f"{name}: {problem}" for problem in problems]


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

    cargo = ["cargo", "test", "--locked", "--profile", "dev-small", "-p", PACKAGE]
    cargo += ["--test", "all"]
    if args.offline:
        cargo.append("--offline")
    tests, helper = build(cargo)
    env = ["env", f"CARGO_BIN_EXE_{PACKAGE}={helper}", f"PATH={os.environ['PATH']}"]

    problems = run("ordinary user", [*env, tests, "--nocapture"], WINDOWS + NEEDS_ROOT)
    problems += run(
        "root", ["sudo", "-n", *env, tests, "--nocapture", ROOT_TEST], WINDOWS
    )
    print("\n== Summary")
    for problem in problems:
        print(f"FAILED  {problem}")
    if not problems:
        print("Every sandbox test ran and passed, apart from any for WSL")
    return int(bool(problems))


if __name__ == "__main__":
    sys.exit(main())
