"""Run Clippy on the crates Skel changes and report only what Skel wrote.

Stock Codex code has findings of its own. It stays as it is, so that upstream
fixes are easy to port, and here it must not hide the crates built on it. Every
lint is capped to a warning, so Clippy reaches each crate. A finding counts when
Git says that one of its lines is newer than the fork and was not ported whole
from upstream. The exit code is 1 if any counts or if something does not compile.

It sees the code for this machine's system only.
"""

import argparse
import json
import os
import re
import subprocess
import sys
from functools import cache

from test_skel import CRATES, PROFILE, ROOT, WORKSPACE, cargo_env

# The stock Codex commit Skel forked from.
FORK = "e783d554bf5d22ceae0503ac223119072b65203e"
PORTED = "(cherry picked from commit "


def git(*args):
    return subprocess.run(
        ["git", *args], cwd=ROOT, capture_output=True, text=True, check=False
    )


@cache
def is_stock(commit):
    if not commit.strip("0"):
        return False  # Not committed yet.
    if git("merge-base", "--is-ancestor", commit, FORK).returncode == 0:
        return True
    return PORTED in git("show", "-s", "--format=%B", commit).stdout


def is_ours(path, first, last):
    """Whether Skel wrote any of these lines, going by who changed them last."""
    blame = git("blame", "--porcelain", f"-L{first},{last}", "--", path)
    if blame.returncode:
        return True  # A new file that Git does not track yet.
    commits = re.findall(r"^([0-9a-f]{40}) \d+ \d+", blame.stdout, re.MULTILINE)
    return any(not is_stock(commit) for commit in set(commits))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--offline", action="store_true", help="do not let Cargo download crates"
    )
    parser.add_argument(
        "--all", action="store_true", help="also print the findings in stock code"
    )
    args = parser.parse_args()
    if git("cat-file", "-e", FORK).returncode:
        sys.exit(f"This needs the history back to {FORK[:10]}: git fetch --unshallow")

    command = ["cargo", "clippy", "--locked", "--profile", PROFILE, "--tests"]
    command += ["--keep-going", "--message-format", "json"]
    command += ["--offline"] if args.offline else []
    command += [flag for name in [*CRATES, "codex-core"] for flag in ("-p", name)]
    proc = subprocess.run(
        [*command, "--", "--cap-lints", "warn"],
        cwd=WORKSPACE,
        env=cargo_env(),
        stdout=subprocess.PIPE,
        text=True,
        check=False,
    )
    # A library is checked once by itself and once with its tests.
    seen, ours, stock, broken = set(), 0, 0, 0
    for line in proc.stdout.splitlines():
        message = json.loads(line)
        if message["reason"] != "compiler-message":
            continue
        found = message["message"]
        text = found["rendered"]
        if text in seen:
            continue
        seen.add(text)
        if found["level"].startswith("error"):
            broken += 1
            print(text)
            continue
        spans = [span for span in found["spans"] if span["is_primary"]]
        if found["level"] != "warning" or not spans:
            continue
        mine = any(
            is_ours(
                os.path.relpath(WORKSPACE / span["file_name"], ROOT),
                span["line_start"],
                span["line_end"],
            )
            for span in spans
        )
        ours += mine
        stock += not mine
        if mine or args.all:
            print(text)
    print(f"{ours} findings in Skel's code, {stock} in stock code left alone")
    if proc.returncode and not broken:
        print(f"cargo clippy failed ({proc.returncode})")
    return int(bool(ours or broken or proc.returncode))


if __name__ == "__main__":
    sys.exit(main())
