"""Check that the relative links in Skel's Markdown files lead somewhere.

    python3 scripts/check_links.py

It fails on a missing file, on a heading or `<a id>` that the target lacks, and on a link to a
line of a Markdown file, which the next edit makes wrong. Web addresses are not opened.
"""

import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parents[1]
# Left out: the rest of codex-rs. Its Markdown is stock Codex's documents and prompts and the
# vendored bubblewrap's, and some of their links were broken before Skel.
SKEL = re.compile(r"(?!codex-rs/)|codex-rs/skel[^/]*/")
FENCE = re.compile(r"\s*(?:>\s*)*(`{3,}|~{3,})")
CODE = re.compile(r"(?<!`)(`+)(?!`)(.+?)(?<!`)\1(?!`)", re.S)
# A link's words can hold a picture, which is a link too, and run over the end of a line.
WORDS = r"\[(?:[^\[\]]|\[[^\[\]]*\](?:\([^()]*\))?)*\]"
LINK = re.compile(rf"(?={WORDS}\(\s*<?([^\s)>]+))")
REFERENCE = re.compile(r"^ {0,3}\[[^\]]+\]:\s*<?([^\s>]+)", re.M)
HTML = re.compile(r"<[^<>]*?\s(?:href|src|srcset)=\"([^\"\s]+)")


def prose(text):
    """The text with its code blocks blank, line for line."""
    lines, fence = [], None
    for line in text.splitlines():
        mark = FENCE.match(line)
        if fence:
            if mark and mark[1].startswith(fence) and not line[mark.end() :].strip():
                fence = None
            line = ""
        elif mark:
            fence, line = mark[1], ""
        lines.append(line)
    return "\n".join(lines)


def slug(heading):
    """The anchor that GitHub gives a heading, before it numbers equal ones."""
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", heading)
    text = re.sub(r"<[^>]+>", "", text)
    return re.sub(r"[^\w\- ]", "", text.strip().lower()).replace(" ", "-")


def anchors(text):
    """Every anchor of a Markdown text."""
    text, found = prose(text), set()
    for heading in re.findall(r"^ {0,3}#{1,6}[ \t]+(.*?)[ \t]*#*[ \t]*$", text, re.M):
        name = own = slug(heading)
        count = 0
        while name in found:
            count += 1
            name = f"{own}-{count}"
        found.add(name)
    return found | set(re.findall(r"<a\s+(?:id|name)=\"([^\"]+)\"", text))


def links(text):
    """The line and target of every link, also of pictures and HTML."""
    text = CODE.sub(lambda code: re.sub(r"[^\n]", "x", code[0]), prose(text))
    # Words that hold a blank line are no link.
    text = re.sub(r"\n(?=[ \t]*\n)", "\n]", text)
    for pattern in (LINK, REFERENCE, HTML):
        for link in pattern.finditer(text):
            yield text.count("\n", 0, link.start(1)) + 1, link[1]


def problem(source, target, known):
    """What is wrong with a link, or None."""
    path, _, anchor = target.partition("#")
    path = unquote(path)
    if path.startswith("/"):
        file = ROOT / path.lstrip("/")
    else:
        file = source.parent / path if path else source
    if not file.exists():
        return "no such file"
    if not anchor or file.suffix != ".md":
        return None
    if re.fullmatch(r"L\d+(-L?\d+)?", anchor):
        return "a link to a line, name a heading"
    file = file.resolve()
    if file not in known:
        known[file] = anchors(file.read_text(encoding="utf-8"))
    return None if unquote(anchor) in known[file] else "no such heading"


def self_check():
    assert slug("Use Codex's prompt and tools") == "use-codexs-prompt-and-tools"
    assert slug("`read`, [a link](x.md#y) & more_words") == "read-a-link--more_words"
    text = '# A\n## A\n### A-1 ###\n```sh\n# no\n```\n<a id="own"></a>\n'
    assert anchors(text) == {"a", "a-1", "a-1-1", "own"}
    text = "[a\nb](1) `[no](x)` [![c](2)](3)\n\n```\n[no](x)\n```\n[d]: 4\n<img src=\"5\">"
    assert sorted(links(text)) == [(2, "1"), (2, "2"), (2, "3"), (7, "4"), (8, "5")]
    assert not list(links("[no\n\nlink](x)"))


def main():
    self_check()
    names = subprocess.run(
        ["git", "ls-files", "-z", "--", "*.md"],
        cwd=ROOT,
        check=True,
        stdout=subprocess.PIPE,
        text=True,
    ).stdout.split("\0")
    files = [ROOT / name for name in names if name and SKEL.match(name)]
    # A file that is deleted and not yet staged has no links.
    files = [file for file in files if file.is_file()]
    known, checked, broken = {}, 0, 0
    for file in files:
        for line, target in links(file.read_text(encoding="utf-8")):
            if re.match(r"[a-zA-Z][a-zA-Z0-9+.-]*:|//", target):
                continue
            checked += 1
            if wrong := problem(file, target, known):
                broken += 1
                print(f"{file.relative_to(ROOT)}:{line}: {target}: {wrong}")
    print(f"Checked {checked} relative links in {len(files)} files, {broken} broken")
    return int(broken > 0)


if __name__ == "__main__":
    sys.exit(main())
