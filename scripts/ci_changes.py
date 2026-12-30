"""Decide in CI which tests a pull request or a branch needs.

    python3 scripts/ci_changes.py

Writes `suite=`, `core=` and `licenses=`, each `true` or `false`, for the workflow's other jobs, and
prints the files behind a yes. It says false only when it has read the change and nothing
in it matters to those tests. For a pull request it needs a checkout with two commits, and for a push
to a branch the whole history. On main all tests run.

For a push the paths-ignore of the Linux and the macOS workflow has the rule of `needs_suite`.
Change them together.
"""

import os
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# What only the desktop window's workflow tests.
DESKTOP = (
    "desktop/",
    "scripts/desktop_display.py",
    "scripts/measure_desktop.py",
    "scripts/verify_desktop.py",
    ".github/workflows/skel-desktop.yml",
    ".github/workflows/skel-desktop-macos.yml",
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

    The .md files in codex-rs and skel hold prompts that are compiled in, and the fixtures read
    the profiles in docs/skel. The desktop window has a workspace and a workflow of its own.
    """
    if path.startswith(DESKTOP):
        return False
    prose = path.endswith(".md") and ("/" not in path or path.startswith("docs/"))
    return not prose


def needs_core(path):
    """Whether Core's own tests cover this. They build nothing of Skel's crates in skel/."""
    return path.startswith(CORE)


def needs_licenses(path):
    """Whether this can change which crates either workspace uses, or how they are judged."""
    folder, _, name = path.partition("/")
    return path in LICENSES or (
        folder in ("codex-rs", "skel", "desktop")
        and name.rpartition("/")[2] in ("Cargo.lock", "Cargo.toml", "deny.toml")
    )


def changed_files():
    """The files that a pull request or a branch changes, or None if this is neither."""
    event, ref = (os.environ.get(name) for name in ("GITHUB_EVENT_NAME", "GITHUB_REF"))
    if event == "pull_request":
        # CI checks out the merge with the base, which is its first parent.
        change = ["HEAD^1", "HEAD"]
    elif event == "push" and (ref or "").startswith("refs/heads/") and ref != "refs/heads/main":
        # All of the branch: the next push cancels the tests of the last one.
        change = ["origin/main...HEAD"]
    else:
        return None
    # A file that moved counts at both places.
    names = subprocess.run(
        ["git", "diff", "--name-only", "--no-renames", "-z", *change],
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
