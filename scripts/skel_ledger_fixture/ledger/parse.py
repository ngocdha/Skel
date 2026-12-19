"""Read ledger files.

Each line is `date,account,amount[,memo]` in CSV form. Dates are YYYY-MM-DD.
Amounts may use thousands separators, which then need quoting, and an
amount in parentheses, such as `(19.99)`, is a debit and counts as negative.
Blank lines and lines starting with `#` are skipped.
"""

import csv
from dataclasses import dataclass

from .money import to_cents


@dataclass(frozen=True)
class Entry:
    date: str
    account: str
    cents: int
    memo: str = ""


def parse_amount(text):
    text = text.strip().replace(",", "")
    if text.startswith("(") and text.endswith(")"):
        text = text[1:-1]
    return to_cents(text)


def parse_line(line):
    (row,) = csv.reader([line])
    if len(row) not in (3, 4):
        raise ValueError(f"expected 3 or 4 fields, got {len(row)}: {line!r}")
    date, account, amount = (field.strip() for field in row[:3])
    memo = row[3].strip() if len(row) == 4 else ""
    return Entry(date, account, parse_amount(amount), memo)


def parse_file(path):
    entries = []
    with open(path, encoding="utf-8") as handle:
        for number, line in enumerate(handle, 1):
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            try:
                entries.append(parse_line(line))
            except ValueError as error:
                raise ValueError(f"{path}:{number}: {error}") from None
    return entries
