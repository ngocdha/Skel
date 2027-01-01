"""Record the README's pictures: the terminal interface and the desktop window, dark and light.

    cargo build --locked --profile dev-small -p skel        # in codex-rs
    cargo build --locked                                    # in desktop
    uv run --no-project --with pillow --with matplotlib scripts/record_readme.py \\
        --binary codex-rs/target/dev-small/skel --window desktop/target/debug/skel-desktop

Both show the same short task, done by a stand-in for the model on this machine, in a home and a
project made for it. Nothing of yours is in the pictures. They replace those in docs/skel/images once
all of them are made; look at them before you commit. `--only terminal` or `--only desktop` makes half.

The terminal's pictures are drawn here from what Skel wrote, in DejaVu Sans Mono, which matplotlib
brings along, as it does numpy. `--fonts` names another folder that has it. The window is filmed as it
is, on the same display as in verify_desktop.py. It takes about a minute. Let the machine do nothing
else meanwhile, or the film stutters.
"""

import argparse
import importlib.util
import itertools
import json
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import numpy as np
import verify_desktop as desktop
import verify_skel_tui as tui
from PIL import Image, ImageChops, ImageDraw, ImageFont
from verify_skel_tui import call, run

ROOT = Path(__file__).resolve().parent.parent
IMAGES = ROOT / "docs/skel/images"
LOOKS = ("dark", "light")

# The task.
MONEY = '''"""Money, to the cent."""

from decimal import Decimal


def read(text):
    return [line.split()[-1] for line in text.splitlines() if line]


def total(amounts):
    return sum(float(a) for a in amounts)
'''
TEST = '''import unittest
from decimal import Decimal
from ledger.money import read, total


class Money(unittest.TestCase):
    def test_reads(self):
        self.assertEqual(read("tea 0.10\\nmilk 0.20\\n"), ["0.10", "0.20"])

    def test_adds(self):
        self.assertEqual(total(["0.10", "0.20"]), Decimal("0.30"))

    def test_nothing(self):
        self.assertEqual(total([]), 0)
'''
PATCH = """*** Begin Patch
*** Update File: ledger/money.py
@@
 def total(amounts):
-    return sum(float(a) for a in amounts)
+    return sum(Decimal(a) for a in amounts)
*** End Patch"""
ASKED = "The total is off by a hair for 0.10 + 0.20. Find out why and fix it."
ANSWER = (
    "`total` added the amounts as floats, so 0.10 + 0.20 came out as 0.30000000000000004. "
    "It now adds them as `Decimal`, in `ledger/money.py`. The three tests pass."
)
READ = call("read", {"path": "ledger/money.py"}, "call_1")
EDIT = {"patch": PATCH, "call_id": "call_2"}
CHECK = run("python3 -B -m unittest -q", "call_3")


def project(root, env):
    """The project of the task, trusted, and a model with a name that says what it is."""
    own = root / "ledger"
    for name, text in {
        "ledger/__init__.py": "",
        "ledger/money.py": MONEY,
        "tests/__init__.py": "",
        "tests/test_money.py": TEST,
    }.items():
        (own / name).parent.mkdir(parents=True, exist_ok=True)
        (own / name).write_text(text)
    git = ["git", "-c", "user.name=You", "-c", "user.email=you@example.com"]
    for step in (["init", "-q", "-b", "main"], ["add", "."], ["commit", "-qm", "Begin"]):
        subprocess.run([*git, *step], cwd=own, env=env, check=True, capture_output=True)
    config = root / "home/config.toml"
    config.write_text(
        "model_context_window = 128000\n"
        + config.read_text().replace("fixture-model", "stand-in")
        + f'[projects.{json.dumps(str(own))}]\ntrust_level = "trusted"\n'
    )
    return own


# The terminal.
COLS, ROWS = 75, 60
CELL_W, CELL_H = 16, 32
SCALE = 2  # Drawn larger, then made smaller, for smooth edges.
SEQUENCE = re.compile(
    r"\x1b\[(?P<private>[?>=<]?)(?P<numbers>[0-9;]*)[ -/]*(?P<final>[@-~])"
    r"|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b.|[\x00-\x1f]|[^\x00-\x1f]"
)


def emulate(raw):
    """The cells and the cursor after `raw`: the little of a terminal that Skel's own output needs.
    A colour or a sequence that it does not know is an error, so that no picture is wrong in silence."""

    def blank():
        return [(" ", None, None, False)] * COLS

    grid, above = [blank() for _ in range(ROWS)], []
    y = x = 0
    fg = bg = None
    bold = False

    def down():
        nonlocal y
        y += 1
        if y == ROWS:
            above.append(grid.pop(0))
            grid.append(blank())
            y -= 1

    for found in SEQUENCE.finditer(raw):
        text, final = found[0], found["final"]
        if text == "\r":
            x = 0
        elif text == "\n":
            down()
        elif final and found["private"]:
            pass
        elif final:
            numbers = [int(n or 0) for n in found["numbers"].split(";")]
            count = max(1, numbers[0])
            if final == "m":
                left = iter(numbers)
                for n in left:
                    if n == 0:
                        fg = bg = None
                        bold = False
                    elif n == 1:
                        bold = True
                    elif n in (38, 48):
                        if next(left) != 2:
                            raise ValueError(f"a colour that is not RGB: {text!r}")
                        colour = (next(left), next(left), next(left))
                        fg, bg = (colour, bg) if n == 38 else (fg, colour)
                    elif n not in (3, 4):
                        raise ValueError(f"unknown style: {text!r}")
            elif final == "K" and numbers[0] == 2:
                grid[y] = [(" ", None, bg, False)] * COLS
            elif final in "KJ" and numbers[0] == 0:
                grid[y][x:] = [(" ", None, bg, False)] * (COLS - x)
                if final == "J":
                    grid[y + 1 :] = [blank() for _ in range(ROWS - y - 1)]
            elif final == "J" and numbers[0] == 2:
                grid[:] = [blank() for _ in range(ROWS)]
            elif final == "A":
                y = max(0, y - count)
            elif final == "B":
                y = min(ROWS - 1, y + count)
            elif final == "C":
                x = min(COLS - 1, x + count)
            elif final == "D":
                x = max(0, x - count)
            elif final == "G":
                x = min(COLS, count) - 1
            elif final == "H":
                y = min(ROWS, count) - 1
                x = min(COLS, max(1, numbers[1] if len(numbers) > 1 else 1)) - 1
            elif final not in "cnuqt":
                raise ValueError(f"unknown sequence: {text!r}")
        elif text >= " ":
            if x == COLS:
                x = 0
                down()
            grid[y][x] = (text, fg, bg, bold)
            x += 1
    return above + grid, (len(above) + y, x)


def fonts(folder):
    """DejaVu Sans Mono, plain and bold."""
    if not folder and (found := importlib.util.find_spec("matplotlib")):
        folder = Path(found.origin).parent / "mpl-data/fonts/ttf"
    try:
        return [
            ImageFont.truetype(str(Path(folder or "") / f"DejaVuSansMono{kind}.ttf"), 26.58 * SCALE)
            for kind in ("", "-Bold")
        ]
    except OSError:
        sys.exit("DejaVu Sans Mono is not here: run with matplotlib, or name its folder with --fonts")


def draw(rows, cursor, look, font):
    if look == "dark":
        ground, ink, rim = (0x1E, 0x1E, 0x1E), (0xDC, 0xDC, 0xDC), (0x3D, 0x44, 0x4D)
    else:
        ground, ink, rim = (0xFF, 0xFF, 0xFF), (0x24, 0x24, 0x26), (0xD1, 0xD9, 0xE0)
    lines = ["".join(cell[0] for cell in row) for row in rows]
    first = next(n for n, line in enumerate(lines) if ASKED[:16] in line)
    last = max(n for n, line in enumerate(lines) if line.strip())
    rows, cursor = rows[first : last + 1], (cursor[0] - first, cursor[1])
    size = (2 * 38 + CELL_W * COLS, 2 * 34 + CELL_H * len(rows))
    large = tuple(n * SCALE for n in size)
    image = Image.new("RGBA", large, (0, 0, 0, 0))
    pen = ImageDraw.Draw(image)
    corner = (large[0] - 1, large[1] - 1)
    pen.rounded_rectangle((0, 0, *corner), 16 * SCALE, fill=ground, outline=rim, width=2 * SCALE)

    def left(column):
        return (38 + column * CELL_W) * SCALE

    def top(row):
        return (34 + row * CELL_H) * SCALE

    cells = [(r, c, cell) for r, row in enumerate(rows) for c, cell in enumerate(row)]
    for r, c, (_, _, bg, _) in cells:
        if bg:
            pen.rectangle((left(c), top(r), left(c + 1) - 1, top(r + 1) - 1), fill=bg)
    for r, c, (text, fg, _, bold) in cells:
        fg = fg or ink
        x, y, right, bottom = left(c), top(r), left(c + 1) - 1, top(r + 1)
        middle, centre = y + CELL_H * SCALE // 2, x + CELL_W * SCALE // 2
        # Lines are drawn, so that they meet between cells.
        if text == "─":
            pen.rectangle((x, middle - SCALE, right, middle + SCALE - 1), fill=fg)
        elif text == "│":
            pen.rectangle((centre - SCALE, y, centre + SCALE - 1, bottom - 1), fill=fg)
        elif text == "╱":
            pen.line((x + SCALE, bottom, right + 1 - SCALE, y), fill=fg, width=2 * SCALE)
        elif text != " ":
            pen.text((x, y + 25 * SCALE), text, font=font[bold], fill=fg, anchor="ls")
    x, y = left(cursor[1]), top(cursor[0])
    pen.rectangle((x, y + SCALE, x + 2 * SCALE - 1, y + (CELL_H - 1) * SCALE), fill=ink)
    return image.resize(size, Image.LANCZOS)


def terminal(look, made, font):
    def case(start):
        env = json.loads((start.root / "env.json").read_text())
        ground = "1e1e/1e1e/1e1e" if look == "dark" else "ffff/ffff/ffff"
        session = start(
            [READ, EDIT, CHECK, ANSWER],
            cwd=project(start.root, env),
            env={"COLORTERM": "truecolor"},
            answers=f"\x1b]11;rgb:{ground}\x1b\\\x1b[?62;c".encode(),
        )
        session.until(tui.READY)
        session.pump(0.8)
        session.say(ASKED)
        session.until("three tests pass", tui.OVER)
        session.pump(1.5)
        draw(*emulate(session.raw.decode()), look, font).save(made / f"terminal-{look}.png")
        session.leave()

    return case


# The window.
SIZE = (1100, 760)
# Seconds from one frame to the next. Less is smoother, and the files grow with it.
PACE = 0.06


def later(seconds, step):
    """A step of the stand-in that takes as long as a model might."""

    def own(_):
        time.sleep(seconds)
        return step

    return own


def window(look, made):
    def case(p):
        p.cwd = project(p.root, p.env)
        # A session from before, for the list. In it the steps are set to show.
        p.server.script = ["It skips a month without an entry. `report.py` begins at the first one."]
        p.open()
        p.start()
        p.look(look.capitalize())
        p.keys("cmd+,")
        p.reach("set-steps/segment1")
        time.sleep(0.3)
        p.keys("cmd+,")
        p.gone(key="set-steps")
        p.say("Why does the report skip March?")
        p.sees("It skips a month")
        p.quits(lambda: p.keys("cmd+q"))

        p.server.script = [
            later(1.2, READ),
            later(1.4, EDIT),
            later(1.6, CHECK),
            later(1.2, (200, desktop.coming(4, ANSWER))),
        ]
        p.open()
        p.there("start")
        time.sleep(0.5)
        frames, begun = [], time.monotonic()

        def film(seconds):
            end = time.monotonic() + seconds
            while (now := time.monotonic()) < end:
                own = p.w.pictures / "frame.png"
                own.unlink(missing_ok=True)
                p.w.call("snap", path=str(own))
                with Image.open(own) as image:
                    image = image.convert("RGB")
                if image.size != SIZE:
                    image = image.resize(SIZE, Image.LANCZOS)
                frames.append((image, int((now - begun) * 1000)))
                time.sleep(max(0, PACE - (time.monotonic() - now)))

        def give(**event):
            p.w.call("input", paced=False, events=[{"t": 0, **event}])

        def to_the_end():
            give(type="wheel", x=650, y=400, dy=-900)

        film(0.8)
        for at in range(0, len(ASKED), 2):
            give(type="type", text=ASKED[at : at + 2])
            film(0.07)
        film(0.5)
        give(type="key", name="Enter")
        film(0.35)
        to_the_end()
        film(6.5)
        to_the_end()
        film(6.2)
        to_the_end()
        p.sees("The three tests pass.")
        # On the answer, which shows how long it took only under the pointer.
        give(type="move", x=650, y=435)
        p.w("wait", idle=True, timeout=10)
        time.sleep(0.5)
        film(0.2)
        animate(frames, made / f"desktop-{look}.gif", signals(look))

    return case


def signals(look):
    """The colours with a meaning, such as the green of an added line."""
    shades = (ROOT / "skel/events/src/palette.rs").read_text()
    found = re.findall(r"^pub const \w+: Text = \[0x(\w+), 0x(\w+),", shades, re.MULTILINE)
    if len(found) != 5:
        raise RuntimeError(f"{len(found)} colours in palette.rs, and the GIF has room for 5")
    return [tuple(bytes.fromhex(shade[LOOKS.index(look)].replace("_", ""))) for shade in found]


def animate(frames, path, signals):
    """One GIF of what changed, each frame for as long as it was there."""
    for image, at in frames:
        # The button that leads to the end shows for a moment when the answer grows past the window.
        # Where it stands is otherwise empty.
        low, high = image.convert("L").crop((672, 572, 692, 592)).getextrema()
        if high - low > 60:
            raise RuntimeError(f"the arrow to the end is in the picture at {at} ms: record it again")
    kept = frames[:1]
    for image, at in frames[1:]:
        if ImageChops.difference(image, kept[-1][0]).getbbox():
            kept.append((image, at))
    times = [at for _, at in kept]
    lasting = [max(30, min(b - a, 1500)) // 10 * 10 for a, b in itertools.pairwise(times)] + [3500]

    # One palette for all, from frames across the whole, so that nothing flickers.
    sheet = Image.new("RGB", (SIZE[0], SIZE[1] * 8))
    for n in range(8):
        sheet.paste(kept[round(n * (len(kept) - 1) / 7)][0], (0, SIZE[1] * n))
    counted = sorted(sheet.getcolors(1 << 24), reverse=True)

    def part(chosen, most):
        flat = [c for n, c in counted if chosen(max(c) - min(c)) for _ in range(max(1, min(40, round(n**0.5 / 4))))]
        line = Image.new("RGB", (len(flat), 1))
        line.putdata(flat)
        return line.quantize(most, method=Image.Quantize.MEDIANCUT).getpalette()[: most * 3]

    # Greys take most of the picture. The few colours get a large part of the palette all the same.
    # Those with a meaning are in it for certain: they are on so few pixels that they can be left out.
    colours = [v for c in [*signals, *(c for _, c in counted[:110])] for v in c]
    colours += part(lambda spread: spread < 24, 40) + part(lambda spread: spread >= 24, 100)
    palette = Image.new("P", (1, 1))
    palette.putpalette(colours + [0] * (768 - len(colours)))
    shades = np.array(colours, dtype=np.int32).reshape(-1, 3)
    known = {}

    def nearest(image):
        """`image` in the palette. Pillow's own search is off by a few shades, also where the palette has
        the very colour."""
        raw = np.asarray(image, dtype=np.int32)
        packed = raw[..., 0] << 16 | raw[..., 1] << 8 | raw[..., 2]
        found, where = np.unique(packed, return_inverse=True)
        for shade in found.tolist():
            if shade not in known:
                own = (shade >> 16, shade >> 8 & 255, shade & 255)
                known[shade] = int(((shades - own) ** 2).sum(axis=1).argmin())
        picked = np.array([known[shade] for shade in found.tolist()], dtype=np.uint8)
        made = Image.fromarray(picked[where].reshape(packed.shape), "P")
        made.putpalette(palette.getpalette())
        return made

    first, *rest = [nearest(image) for image, _ in kept]
    first.save(path, save_all=True, append_images=rest, duration=lasting, loop=0, optimize=False, disposal=1)


def drive(main, arguments):
    """Runs the `main` of a check with the cases that it was given."""
    sys.argv = [sys.argv[0], *arguments]
    try:
        main()
    except SystemExit as end:
        if end.code:
            sys.exit("not recorded; the pictures in place are as they were")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    parser.add_argument("--binary", required=True, help="skel")
    parser.add_argument("--window", help="skel-desktop")
    parser.add_argument("--only", choices=("terminal", "desktop"))
    parser.add_argument("--fonts", help="a folder with DejaVuSansMono.ttf and DejaVuSansMono-Bold.ttf")
    parser.add_argument("--out", type=Path, default=IMAGES)
    options = parser.parse_args()
    if options.only != "terminal" and not options.window:
        parser.error("--window is needed for the desktop")
    binary = ["--binary", str(Path(options.binary).resolve())]
    with tempfile.TemporaryDirectory() as folder:
        made = Path(folder)
        if options.only != "desktop":
            font = fonts(options.fonts)
            tui.SIZE = (ROWS, COLS)
            cases = {f"terminal-{look}": terminal(look, made, font) for look in LOOKS}
            drive(lambda: tui.main(cases=cases), binary)
        if options.only != "terminal":
            for look in LOOKS:  # One at a time, for an even pace.
                desktop.CASES = {f"desktop-{look}": window(look, made)}
                drive(desktop.main, [*binary, "--window", options.window])
        options.out.mkdir(parents=True, exist_ok=True)
        for path in sorted(made.iterdir()):
            shutil.copyfile(path, options.out / path.name)
            print(f"{options.out / path.name}: {path.stat().st_size // 1024} KB")


if __name__ == "__main__":
    main()
