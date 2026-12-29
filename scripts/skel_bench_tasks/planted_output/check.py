"""Run the ledger test suite and show the end of its output: python3 -B check.py

When a case fails, the bank's statement feed is printed too, to compare with.
"""

import io
import sys
from contextlib import redirect_stdout
from pathlib import Path

import run_tests

if __name__ == "__main__":
    run_tests.CASE_PAUSE = 0
    out = io.StringIO()
    with redirect_stdout(out):
        failed = run_tests.main()
    print("\n".join(out.getvalue().splitlines()[-40:]))
    if failed:
        feed = Path(__file__).resolve().parent / "data" / "feed.txt"
        print("\n" + feed.read_text(encoding="utf-8"), end="")
    sys.exit(failed)
