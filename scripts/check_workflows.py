"""Check that the GitHub workflows keep to the rules that keep the repository's secrets and releases safe.

    python3 scripts/check_workflows.py

- An action of someone else is pinned to a whole commit, with its version beside it.
- A workflow says what its token may do, and only a job may ask for more than reading.
- A checkout leaves no token behind.
- No workflow runs on `pull_request_target`, which gives a stranger's change the secrets.
- No script has an expression in it that a stranger can fill, such as a title or a branch's name.

It reads the files line by line, as they are written here, since Python has no YAML of its own.
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PINNED = re.compile(r"[\w.-]+/[\w./-]+@[0-9a-f]{40} # v\d\S*")
# What whoever opens a pull request or an issue, or names a branch, writes.
FOREIGN = re.compile(
    r"\$\{\{[^}]*(?:\bgithub\.event\b(?!_|\.inputs\.)|\bgithub\[|\binputs\.|\bgithub\.(?:head_ref|ref_name|actor)\b)[^}]*\}\}"
)


def faults(text):
    """What is wrong in a workflow or an action, each with the number of its line."""
    lines = text.splitlines()
    is_workflow = any(re.match(r"on:", line) for line in lines)
    if is_workflow and "permissions:" not in lines:
        yield 1, "say at the top what the token may do, as `permissions:` with `contents: read`"
    script = None
    for number, line in enumerate(lines, 1):
        words = line.strip()
        indent = len(line) - len(line.lstrip())
        if words.startswith("#") or not words:
            continue
        if re.search(r"\bpull_request_target\b", words):
            yield number, "pull_request_target gives a stranger's change the secrets"
        if found := re.match(r"(?:- )?uses: (.+)", words):
            own = found[1]
            if not own.startswith("./") and not PINNED.fullmatch(own):
                yield number, f"pin {own} to a whole commit, with `# v1.2.3` after it"
            if own.startswith("actions/checkout@"):
                step = []
                start = indent + 2 if words.startswith("- ") else indent
                for later in lines[number:]:
                    if later.strip() and len(later) - len(later.lstrip()) < start:
                        break
                    step.append(later.strip())
                if "persist-credentials: false" not in step:
                    yield number, "add `persist-credentials: false`, or the token stays in .git"
        if indent == 0:
            top = words
        if indent == 2 and top == "permissions:" and words.endswith("write"):
            yield number, "give this to the one job that needs it"
        if script is not None and indent <= script:
            script = None
        if found := re.match(r"(- )?run:(.*)", words):
            script = indent + len(found[1] or "")
        if script is not None and (found := FOREIGN.search(line)):
            yield number, f"put {found[0]} into `env:`, and read the variable in the script"


GOOD = """\
on:
  push:
permissions:
  contents: read
jobs:
  a:
    permissions:
      contents: write
    steps:
      - uses: ./.github/actions/own
      - uses: actions/checkout@0123456789012345678901234567890123456789 # v1.2.3
        with:
          persist-credentials: false
      - name: Say it
        env:
          TITLE: ${{ github.event.pull_request.title }}
        run: |
          echo "$TITLE"
      - run: echo ${{ matrix.name }}
"""


def self_check():
    """Each rule finds what breaks it, and nothing in a workflow that keeps them all."""
    assert not list(faults(GOOD)), list(faults(GOOD))
    for before, after, words in [
        ("0123456789012345678901234567890123456789 # v1.2.3", "v1", "pin"),
        (" # v1.2.3", "", "pin"),
        ("          persist-credentials: false\n", "          clean: true\n", "persist"),
        ("  push:\n", "  pull_request_target:\n", "stranger"),
        ("permissions:\n  contents: read\n", "", "at the top"),
        ("permissions:\n  contents: read", "permissions:\n  contents: write", "one job"),
        ('echo "$TITLE"', "echo ${{ github.event.pull_request.title }}", "env"),
        ("on:\n  push:\n", "on: [push, pull_request_target]\n", "stranger"),
        ("${{ matrix.name }}", "${{ github.head_ref }}", "env"),
        ("${{ matrix.name }}", "${{ toJSON(github.event) }}", "env"),
        ("${{ matrix.name }}", "${{ inputs.name }}", "env"),
    ]:
        broken = GOOD.replace(before, after, 1)
        assert broken != GOOD, before
        found = [said for _, said in faults(broken)]
        assert len(found) == 1 and words in found[0], (after, found)


def main():
    self_check()
    files = sorted(own for own in (ROOT / ".github").rglob("*.y*ml"))
    wrong = 0
    for file in files:
        for number, said in faults(file.read_text()):
            wrong += 1
            print(f"{file.relative_to(ROOT)}:{number}: {said}")
    print(f"Checked {len(files)} workflow files, {wrong} faults")
    return bool(wrong)


if __name__ == "__main__":
    sys.exit(main())
