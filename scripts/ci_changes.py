"""Decide in CI which tests a pull request needs.

    python3 scripts/ci_changes.py

Writes `suite=`, `core=` and `licenses=`, each `true` or `false`, for the workflow's other jobs, and
prints the files behind a yes. It says false only when it has read the change and nothing
in it matters to those tests. It needs a checkout with two commits.

For a push to main the paths-ignore of the Linux and the macOS workflow has the rule of
`needs_suite`. Change them together.
"""

import os
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# Core's integration tests do not cover Skel's own crates.
NOT_CORE = ("codex-rs/skel/", "codex-rs/skel-draw/", "codex-rs/skel-events/", "codex-rs/skel-tui/")
# What only the desktop window's workflow tests.
DESKTOP = (
    "desktop/",
    "scripts/desktop_display.py",
    "scripts/measure_desktop.py",
    "scripts/verify_desktop.py",
    ".github/workflows/skel-desktop.yml",
)
CORE = (
    "codex-rs/",
    "scripts/ci_changes.py",
    "scripts/test_skel.py",
    ".github/actions/setup-skel-linux/",
    ".github/workflows/skel-linux.yml",
    ".github/workflows/skel-macos.yml",
)
LICENSES = (
    "scripts/check_licenses.py",
    "scripts/ci_changes.py",
    ".github/workflows/skel-linux.yml",
)


def needs_suite(path):
    """Whether this is more than prose.

    The .md files in codex-rs hold prompts that are compiled in, and the fixtures read
    the profiles in docs/skel. The desktop window has a workspace and a workflow of its own.
    """
    if path.startswith(DESKTOP):
        return False
    prose = path.endswith(".md") and ("/" not in path or path.startswith("docs/"))
    return not prose


def needs_core(path):
    return path.startswith(CORE) and not path.startswith(NOT_CORE)


def needs_licenses(path):
    """Whether this can change which crates either workspace uses, or how they are judged."""
    folder, _, name = path.partition("/")
    return path in LICENSES or (
        folder in ("codex-rs", "desktop")
        and name.rpartition("/")[2] in ("Cargo.lock", "Cargo.toml", "deny.toml")
    )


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
    try:
        files = changed_files()
    except subprocess.CalledProcessError as err:
        print(f"Cannot tell what changed: {err}")
        files = None
    if not files:
        print("No list of changed files, so all tests run.")
    lines = []
    for name, needs in (
        ("suite", needs_suite),
        ("core", needs_core),
        ("licenses", needs_licenses),
    ):
        matter = [path for path in files or () if needs(path)]
        run = not files or bool(matter)
        lines.append(f"{name}={str(run).lower()}\n")
        print(lines[-1] + "".join(f"  {path}\n" for path in matter), end="")
    if path := os.environ.get("GITHUB_OUTPUT"):
        with open(path, "a", encoding="utf-8") as handle:
            handle.writelines(lines)


if __name__ == "__main__":
    main()
