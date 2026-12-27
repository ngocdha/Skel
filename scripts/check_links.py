"""Check that the relative links in Skel's Markdown files lead somewhere.

    python3 scripts/check_links.py

It fails on a missing file, on a heading or `<a id>` that the target lacks, and on a link to a
line of a Markdown file, which the next edit makes wrong. It also fails where links would go
unread, after a code block that never ends. Web addresses are not opened.
"""

import re
import subprocess
import sys
import unicodedata
from html import unescape
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parents[1]
# Left out: the rest of codex-rs. Its Markdown is stock Codex's documents and prompts and the
# vendored bubblewrap's, and some of their links were broken before Skel.
SKEL = re.compile(r"(?!codex-rs/)|codex-rs/skel[^/]*/")
WEB = re.compile(r"(?:https?|mailto):|//", re.I)
QUOTE = re.compile(r"^ {0,3}(?:> ?)+", re.M)
# A code block can begin on the line of a list item.
FENCE = re.compile(r"\s*(?:(?:[-*+]|\d+[.)])\s+)*(`{3,}(?!.*`)|~{3,})")
# Code in a line ends with its paragraph, list item or table row, so an odd backtick hides no more.
END = r"\n\s*(?:\n|[-*+] |\d+[.)] |#+ |\|)"
CODE = re.compile(rf"(?<![`\\])(`+)(?!`)((?:(?!{END}).)+?)(?<!`)\1(?!`)", re.S)
CODE_OR_COMMENT = re.compile(CODE.pattern + r"|<!--.*?-->", re.S)
# Only the end of a link's words counts, as they can hold brackets, a picture and a line's end.
LINK = re.compile(r"\]\(\s*(<[^<>\n]*>|[^\s)]*)")
LABEL = re.compile(r"^[ \t]*(?:[-*+] )?\[(?!\^)([^\]]+)\]:\s*(<[^<>\n]*>|\S+)", re.M)
LABEL_USE = re.compile(r"\[([^\[\]]+)\]\[\]|\]\[(?!\^)([^\[\]]+)\]")
TAG = re.compile(r"<[a-z](?:[^<>\"']|\"[^\"]*\"|'[^']*')*>", re.I)
ATTRIBUTE = re.compile(
    r"\s(href|src|srcset)\s*=\s*(\"[^\"]*\"|'[^']*'|[^\s\"'>]+)", re.I
)


def blank(match):
    """Spaces in place of a match, so that every line keeps its number."""
    return re.sub(r"[^\n]", " ", match[0])


def prose(text):
    """The text without code blocks and comments, line for line, and where a block never ends."""
    lines, fence, start = [], None, 0
    for number, line in enumerate(QUOTE.sub("", text).splitlines(), 1):
        mark = FENCE.match(line)
        if fence:
            if re.fullmatch(rf"\s*{fence}{fence[0]}*\s*", line):
                fence = None
            line = ""
        elif mark:
            fence, start, line = mark[1], number, ""
        lines.append(line)
    text = CODE_OR_COMMENT.sub(lambda m: m[0] if m[1] else blank(m), "\n".join(lines))
    return text, start if fence else None


def in_anchor(char):
    kind = unicodedata.category(char)
    return char in "- " or kind[0] in "LM" or kind in ("Nd", "Nl", "Pc")


def slug(heading):
    """The anchor that GitHub gives a heading, before it numbers equal ones."""
    # What looks like a link, a tag or emphasis is none in code.
    text = CODE.sub(
        lambda m: re.sub(r"[][<>&]", "", m[2].strip().replace("_", "\0")),
        heading.replace(r"\_", "\0"),
    )
    text = re.sub(r"!\[[^\]]*\]\([^)]*\)", "", text)
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = unescape(re.sub(r"<[^>]+>", "", text))
    text = re.sub(r"(?<!\w)_+(\S(?:.*?\S)?)_+(?!\w)", r"\1", text).replace("\0", "_")
    return "".join(filter(in_anchor, text.lower())).replace(" ", "-")


def anchors(text):
    """Every anchor of a Markdown text."""
    text, found = prose(text)[0], set()
    for heading in re.findall(r"^ {0,3}#{1,6}[ \t]+(.*?)[ \t]*#*[ \t]*$", text, re.M):
        name = own = slug(heading)
        count = 0
        while name in found:
            count += 1
            name = f"{own}-{count}"
        found.add(name)
    return found | set(
        re.findall(r"<a\s+(?:id|name)=\"([^\"]+)\"", CODE.sub(blank, text))
    )


def links(text):
    """The line and target of every link, also of pictures and HTML."""
    text, unread = prose(text)
    if unread:
        yield unread, "```"
    text = CODE.sub(blank, text)
    found = [(m.start(1), m[1]) for m in LINK.finditer(text)]
    labels = set()
    for m in LABEL.finditer(text):
        labels.add(" ".join(m[1].lower().split()))
        found.append((m.start(2), m[2]))
    for m in LABEL_USE.finditer(text):
        if " ".join((m[1] or m[2]).lower().split()) not in labels:
            found.append((m.start(), f"[{m[1] or m[2]}]"))
    for tag in TAG.finditer(text):
        for m in ATTRIBUTE.finditer(tag[0]):
            value = m[2].strip("\"'")
            # A srcset has several, each with a size behind it.
            values = value.split(",") if m[1].lower() == "srcset" else [value]
            found += [
                (tag.start() + m.start(2), "".join(v.split()[:1])) for v in values
            ]
    for start, target in found:
        yield text.count("\n", 0, start) + 1, target.strip("<>")


def problem(source, target, known):
    """What is wrong with a link, or None."""
    if target == "```":
        return "this code block never ends"
    if target.startswith("["):
        return "no such label"
    path, _, anchor = target.partition("#")
    if not path and not anchor:
        return "an empty link"
    path = unquote(path)
    if path.startswith("/"):
        file = ROOT / path.lstrip("/")
    else:
        file = source.parent / path if path else source
    file = file.resolve()
    if not file.exists() or not file.is_relative_to(ROOT):
        return "no such file"
    # GitHub shows a folder's README under its list of files.
    if anchor and file.is_dir():
        file /= "README.md"
    if not anchor or file.suffix != ".md":
        return None
    if re.fullmatch(r"L\d+(-L?\d+)?", anchor):
        return "a link to a line, name a heading"
    if file not in known:
        known[file] = anchors(
            file.read_text(encoding="utf-8") if file.is_file() else ""
        )
    return None if unquote(anchor) in known[file] else "no such heading"


def self_check():
    """Small cases. GitHub's own renderer gave these anchors, on 27 December 2026."""
    for heading, anchor in {
        "Use Codex's prompt and tools": "use-codexs-prompt-and-tools",
        "1. A `@@` — (v1.0, “b”)": "1-a---v10-b",
        "`read <path>`, [a `b_c_`](x.md#y) & more_words": "read-path-a-b_c_--more_words",
        "_a_ &amp; <b>c</b> ½": "a--c-",
    }.items():
        assert slug(heading) == anchor, (heading, slug(heading))
    text = "# A\n## A\n> ### A-1 ###\n- ```sh\n  # no\n  ```\n"
    text += '<!-- <a id="no"> -->\n<a id="own"></a>'
    assert anchors(text) == {"a", "a-1", "a-1-1", "own"}
    for text, targets in {
        "[a\nb](1) `[no](x)` [![c](2)](<3 4>)\n\n~~~\n[no](x)\n~~~": "1|2|3 4",
        "an odd ` here\n\n[a [b [c]]](1 'title')\n- odd ` too\n- [a](2) `x`": "1|2",
        "[a][B  c] [d][] [e][f]\n\n> [b C]: 1\n[d]: 2": "1|2|[f]",
        '<img alt="a > b" src=\'1\'>\n<IMG srcset="2 1x, 3 2x" src = 4>': "1|2|3|4",
        "```x``` []()\n```sh\n[no](x)": "|```",
    }.items():
        assert "|".join(sorted(target for _, target in links(text))) == targets, text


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
            if WEB.match(target):
                continue
            checked += 1
            if wrong := problem(file, target, known):
                broken += 1
                print(f"{file.relative_to(ROOT)}:{line}: {target}: {wrong}")
    print(f"Checked {checked} relative links in {len(files)} files, {broken} broken")
    return int(broken > 0)


if __name__ == "__main__":
    sys.exit(main())
