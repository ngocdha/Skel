"""Answer check for the ledger-localise task. The model never sees this file.

Reads the model's final answer on stdin. The answer passes when its
`DEFECT file:function` lines name exactly the three functions whose own code
is wrong: no fewer, and no more, so naming every function fails. Exits 0
for a pass and 1 otherwise.
"""

import re
import sys

EXPECTED = {
    ("ledger/money.py", "to_cents"),
    ("ledger/parse.py", "parse_amount"),
    ("ledger/report.py", "monthly_totals"),
}
LINE = re.compile(r"DEFECT\s+`?(?:\./)?(?:app/)?(ledger/\w+\.py):(\w+)")

if __name__ == "__main__":
    named = set(LINE.findall(sys.stdin.read()))
    sys.exit(0 if named == EXPECTED else 1)
