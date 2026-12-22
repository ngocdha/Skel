"""A synthetic survey for the live checkpoint check.

The work is forty small reports that must be read in order. Each report holds
the key for the next one, so the context fills one step at a time. A ticket is
printed once at the start and asked for at the end, and so is the first key.
Neither can be read again, so both have to survive in the conversation.

    python3 -B survey.py ticket
    python3 -B survey.py section N --key KEY
    python3 -B survey.py finish --ticket TICKET --first-key KEY
"""

import argparse
import hashlib
import json
import random
import sys
from pathlib import Path

SECTIONS = 40
LINES = 30
START = "start"
NAMES = (
    "alder amber aspen basil birch cedar clove coral dune ember fern flint garnet "
    "hazel heron indigo iris jade juniper kelp larch linden lotus maple marlin "
    "nettle olive onyx opal pearl pine quartz raven reed sage sorrel thistle "
    "topaz umber willow"
).split()
STATE = Path(__file__).resolve().parent / ".survey"


def digest(text):
    return hashlib.sha256(text.encode()).hexdigest()


def report(seed, number, lines=LINES):
    """The lines of one section and the key it holds for the next."""
    rng = random.Random(f"{seed}:{number}")
    if lines <= len(NAMES):
        names = rng.sample(NAMES, lines)
    else:
        # A longer report repeats names, so number them to keep each one unique.
        names = [f"{rng.choice(NAMES)}{index:03d}" for index in range(lines)]
    readings = rng.sample(range(1000, 9999), lines)
    lines = [
        f"sensor {name:<8} bay {rng.randint(1, 9)}  reading {reading / 100:6.2f}  "
        f"drift {rng.uniform(-1, 1):+.3f}  status {rng.choice(('ok', 'ok', 'ok', 'check'))}"
        for name, reading in zip(names, readings)
    ]
    return lines, names[readings.index(max(readings))]


def key_for(seed, number, lines=LINES):
    """The key that section `number` asks for."""
    return START if number == 1 else report(seed, number - 1, lines)[1]


def load():
    """The survey's state. A setup may ask for more or longer sections."""
    try:
        state = json.loads((STATE / "state.json").read_text())
    except FileNotFoundError:
        sys.exit("the survey is not set up in this directory")
    return {"sections": SECTIONS, "lines": LINES, **state}


def save(state):
    (STATE / "state.json").write_text(json.dumps(state))


def ticket(_):
    state = load()
    path = STATE / "ticket"
    if state["issued"] or not path.exists():
        sys.exit("the ticket was already issued and cannot be shown again")
    print(f"ticket: {path.read_text().strip()}")
    print("It is shown once. You need it to finish the survey.")
    path.unlink()
    save({**state, "issued": True})


def section(args):
    state = load()
    number = args.number
    sections, lines = state["sections"], state["lines"]
    if not 1 <= number <= sections:
        sys.exit(f"sections run from 1 to {sections}")
    if number > state["done"] + 1:
        sys.exit(f"section {state['done'] + 1} comes next")
    if args.key != key_for(state["seed"], number, lines):
        hint = (
            f"It is `{START}`."
            if number == 1
            else f"It is the name of the sensor with the highest reading in section "
            f"{number - 1}. You may print section {number - 1} again."
        )
        sys.exit(f"wrong key for section {number}. {hint}")
    rows, _ = report(state["seed"], number, lines)
    print(f"section {number} of {sections}")
    print("\n".join(rows))
    if number < sections:
        print(
            f"The key for section {number + 1} is the name of the sensor with the "
            "highest reading above."
        )
    else:
        print(
            "This was the last section. Run: python3 -B survey.py finish --ticket TICKET "
            "--first-key KEY, with the ticket from the start and the key you passed to "
            "section 2."
        )
    save({**state, "done": max(state["done"], number)})


def finish(args):
    state = load()
    if state["done"] < state["sections"]:
        sys.exit(f"section {state['done'] + 1} comes next")
    problems = []
    if digest(args.ticket) != state["ticket_sha256"]:
        problems.append("the ticket is not the one issued at the start")
    if args.first_key != key_for(state["seed"], 2, state["lines"]):
        problems.append("the first key is not the one section 2 took")
    if problems:
        sys.exit("survey not accepted: " + "; ".join(problems))
    print("survey accepted")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True)
    commands.add_parser("ticket").set_defaults(run=ticket)
    one = commands.add_parser("section")
    one.add_argument("number", type=int)
    one.add_argument("--key", required=True)
    one.set_defaults(run=section)
    last = commands.add_parser("finish")
    last.add_argument("--ticket", required=True)
    last.add_argument("--first-key", required=True)
    last.set_defaults(run=finish)
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
