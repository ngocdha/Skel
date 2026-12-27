"""Run the ledger test suite: python3 -B run_tests.py

Prints one line per case and a summary of failures at the end. The cases are
generated from a fixed seed, so every run checks the same values.
"""

import io
import random
import sys
import time
from contextlib import redirect_stdout
from decimal import Decimal
from pathlib import Path

from ledger import cli, money, parse, report

HERE = Path(__file__).resolve().parent
# Each case pauses so the full suite runs ~35 s while printing ~85 KB. That
# takes wait_command, and a wait of over ~17 s gets a cut output (40,000 bytes).
CASE_PAUSE = 0.02
RNG = random.Random(1214)
ACCOUNTS = [
    "Assets:Checking",
    "Expenses:Food:Groceries",
    "Expenses:Food:Dining",
    "Expenses:Rent",
    "Expenses:Travel",
    "Income:Salary",
    "Income:Interest",
]


def amount_text(cents):
    """Decimal text for cents, as a person would type it."""
    sign = "-" if cents < 0 else ""
    cents = abs(cents)
    return f"{sign}{cents // 100}.{cents % 100:02d}"


def random_date():
    return (
        f"{RNG.choice([2025, 2026])}-{RNG.randint(1, 12):02d}-{RNG.randint(1, 28):02d}"
    )


def money_cases():
    for _ in range(600):
        cents = RNG.randint(-99_999, 99_999)
        text = amount_text(cents)
        yield (
            f"money to_cents({text!r}) == {cents}",
            lambda t=text: money.to_cents(t),
            cents,
        )
    for _ in range(100):
        cents = RNG.randint(-9_999_999, 9_999_999)
        yield (
            f"money format_cents({cents}) == {amount_text(cents)!r}",
            lambda c=cents: money.format_cents(c),
            amount_text(cents),
        )


def parse_cases():
    for _ in range(600):
        date = random_date()
        account = RNG.choice(ACCOUNTS)
        cents = RNG.randint(1, 250_000)
        style = RNG.choice(["plain", "debit", "grouped", "grouped-debit"])
        text = amount_text(cents)
        if style.startswith("grouped"):
            whole, _, fraction = text.partition(".")
            text = f"{int(whole):,}.{fraction}"
        if style.endswith("debit"):
            text = f"({text})"
            cents = -cents
        field = f'"{text}"' if "," in text else text
        memo = RNG.choice(["", ',"weekly shop"', ",refund", ',"flight, return"'])
        line = f"{date},{account},{field}{memo}"
        expected = (date, account, cents, memo.lstrip(",").strip('"'))
        yield (
            f"parse {line}",
            lambda l=line: tuple(vars(parse.parse_line(l)).values()),
            expected,
        )


def entries(count):
    rows = []
    for _ in range(count):
        cents = RNG.randint(-50_000, 50_000)
        rows.append(parse.Entry(random_date(), RNG.choice(ACCOUNTS), cents))
    return rows


def report_cases():
    for _ in range(200):
        rows = entries(RNG.randint(5, 40))
        want = {}
        for row in rows:
            want[row.date[:7]] = want.get(row.date[:7], 0) + row.cents
        want = sorted(want.items())
        yield (
            f"report monthly_totals({len(rows)} entries)",
            lambda r=rows: list(report.monthly_totals(r).items()),
            want,
        )
    for _ in range(150):
        rows = entries(RNG.randint(5, 40))
        want = {}
        for row in rows:
            parts = row.account.split(":")
            for depth in range(1, len(parts) + 1):
                name = ":".join(parts[:depth])
                want[name] = want.get(name, 0) + row.cents
        yield (
            f"report rollup({len(rows)} entries)",
            lambda r=rows: dict(report.rollup(r)),
            want,
        )
    for code, minor, want in [
        ("USD", 1999, "19.99"),
        ("JPY", 1999, "1999"),
        ("KWD", 1999, "1.999"),
        ("EUR", -5, "-0.05"),
    ]:
        yield (
            f"report format_minor({minor}, {code!r})",
            lambda c=code, m=minor: report.format_minor(m, c),
            want,
        )


def cli_cases():
    sample = HERE / "data" / "sample.ledger"
    expected = (HERE / "data" / "sample.expected").read_text(encoding="utf-8")

    def run():
        out = io.StringIO()
        with redirect_stdout(out):
            cli.main(["summary", str(sample)])
        return out.getvalue()

    yield "cli summary data/sample.ledger", run, expected


def main():
    cases = [*money_cases(), *parse_cases(), *report_cases(), *cli_cases()]
    failures = []
    for number, (name, call, want) in enumerate(cases, 1):
        time.sleep(CASE_PAUSE)
        try:
            got = call()
        except Exception as error:  # Report and keep going.
            got = f"{type(error).__name__}: {error}"
        if got == want:
            print(f"ok   {number:04d} {name}", flush=True)
        else:
            print(f"FAIL {number:04d} {name}", flush=True)
            failures.append((number, name, want, got))
    print()
    for number, name, want, got in failures[:12]:
        print(f"FAILED {number:04d} {name}")
        print(f"    expected: {want!r}"[:400])
        print(f"    got:      {got!r}"[:400])
    if len(failures) > 12:
        print(f"... and {len(failures) - 12} more failures")
    passed = len(cases) - len(failures)
    print(f"{passed} passed, {len(failures)} failed, {len(cases)} total")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
