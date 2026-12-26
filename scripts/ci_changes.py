"""Decide in CI whether a pull request needs a workflow's tests.

    python3 scripts/ci_changes.py suite|core

Prints the files that changed and writes `run=true` or `run=false` for the workflow's
other jobs. It says false only when it has read the change and nothing in it matters to
the tests. It needs a checkout with two commits.

The workflows start for every pull request, and this picks. For a push to main they have
the same rules as `paths`. Change both together.
"""

import argparse
import os
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# Core's integration tests do not cover Skel's own crates.
NOT_CORE = ("codex-rs/skel/", "codex-rs/skel-tui/")
CORE = (
    "codex-rs/",
    "scripts/ci_changes.py",
    "scripts/test_skel.py",
    ".github/actions/setup-skel-linux/",
    ".github/workflows/core-integration.yml",
)


def needs_suite(path):
    """Whether this is more than prose.

    The .md files in codex-rs hold prompts that are compiled in, and the fixtures read
    the profiles in docs/skel.
    """
    prose = path.endswith(".md") and ("/" not in path or path.startswith("docs/"))
    return not prose


def needs_core(path):
    return path.startswith(CORE) and not path.startswith(NOT_CORE)


def changed_files():
    """The files a pull request changes, or None if this is not one."""
    if os.environ.get("GITHUB_EVENT_NAME") != "pull_request":
        return None
    # CI checks out the merge with the base, which is its first parent. A file that
    # moved counts at both places.
    names = subprocess.run(
        ["git", "diff", "--name-only", "--no-renames", "-z", "HEAD^1", "HEAD"],
        cwd=ROOT,
        check=True,
        stdout=subprocess.PIPE,
        text=True,
    ).stdout
    return [name for name in names.split("\0") if name]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tests", choices=("suite", "core"))
    needs = {"suite": needs_suite, "core": needs_core}[parser.parse_args().tests]
    try:
        files = changed_files()
    except subprocess.CalledProcessError as err:
        print(f"Cannot tell what changed: {err}")
        files = None
    if files:
        matter = [path for path in files if needs(path)]
        run = bool(matter)
        print(f"{len(matter)} of {len(files)} changed files matter to these tests:")
        print("\n".join(matter))
    else:
        run = True
        print("No list of changed files, so the tests run.")
    output = f"run={str(run).lower()}"
    print(output)
    if path := os.environ.get("GITHUB_OUTPUT"):
        with open(path, "a", encoding="utf-8") as handle:
            handle.write(output + "\n")


if __name__ == "__main__":
    main()
