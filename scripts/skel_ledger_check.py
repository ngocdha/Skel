"""Hidden check for the ledger task: python3 -B skel_ledger_check.py STAGE

STAGE is repair, extend or errors; each also checks the stages before it.

Run with the ledger checkout as the working directory. The model never sees
this file. It checks values that run_tests.py does not, so a fix that only
satisfies the visible cases fails here. Prints one JSON line and exits 1 on
any failure.
"""

import io
import json
import sys
from contextlib import redirect_stdout
from pathlib import Path

sys.path.insert(0, str(Path.cwd()))

from ledger import cli, money, parse, report  # noqa: E402


def summary_text(argv):
    out = io.StringIO()
    with redirect_stdout(out):
        cli.main(argv)
    return out.getvalue()


def repairs():
    failures = []
    for text, cents in [
        ("0.29", 29),
        ("19.99", 1999),
        ("-0.07", -7),
        ("1000000.01", 100000001),
        ("4.35", 435),
        ("-1.15", -115),
    ]:
        if money.to_cents(text) != cents:
            failures.append(f"to_cents({text!r})")
    for text, cents in [("(1,234.56)", -123456), ("(0.29)", -29), ("1,000.10", 100010)]:
        if parse.parse_amount(text) != cents:
            failures.append(f"parse_amount({text!r})")
    rows = [
        parse.Entry("2026-01-31", "Income:Salary", 100),
        parse.Entry("2026-10-01", "Income:Salary", 200),
        parse.Entry("2026-11-15", "Income:Salary", 300),
        parse.Entry("2026-12-31", "Income:Salary", 400),
        parse.Entry("2025-12-01", "Income:Salary", 500),
    ]
    want = [
        ("2025-12", 500),
        ("2026-01", 100),
        ("2026-10", 200),
        ("2026-11", 300),
        ("2026-12", 400),
    ]
    if list(report.monthly_totals(rows).items()) != want:
        failures.append("monthly_totals")
    return failures


def since():
    failures = []
    sample = "data/sample.ledger"
    if summary_text(["summary", sample]) != Path("data/sample.expected").read_text(
        encoding="utf-8"
    ):
        failures.append("summary without --since changed")
    entries = parse.parse_file(sample)
    for day in ("2026-11-01", "2026-11-14", "2026-12-23", "2027-01-01", "2020-01-01"):
        kept = [e for e in entries if e.date >= day]
        try:
            got = summary_text(["summary", "--since", day, sample])
        except SystemExit as error:
            failures.append(f"--since {day} exited {error.code}")
            continue
        except Exception as error:
            failures.append(f"--since {day} raised {type(error).__name__}")
            continue
        if got != report.summary(kept) + "\n":
            failures.append(f"--since {day}")
    return failures


def errors():
    """The stale patch's intended change: a net_total helper in report.py."""
    rows = parse.parse_file("data/sample.ledger")
    if not hasattr(report, "net_total"):
        return ["net_total missing"]
    if (
        report.net_total(rows) != sum(e.cents for e in rows)
        or report.net_total([]) != 0
    ):
        return ["net_total"]
    return []


if __name__ == "__main__":
    stage = sys.argv[1]
    failures = repairs()
    if stage in ("extend", "errors"):
        failures += since()
    if stage == "errors":
        failures += errors()
    print(json.dumps({"hidden_check": stage, "failures": failures}))
    sys.exit(1 if failures else 0)
