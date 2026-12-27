"""Verifier for the ledger-repair task. The model never sees this file.

The runner starts it in a fresh copy of the attempt's tree, inside the
package's folder. It runs the hidden check, then the visible suite without
its pauses. The runner has already shown that run_tests.py and data/ are
unchanged. Exits 0 for a pass and 1 for anything else, so that code the
model broke counts as a failure and never as a crashed verifier.
"""

import io
import subprocess
import sys
from contextlib import redirect_stdout
from pathlib import Path

CHECK = Path(__file__).resolve().parents[1] / "skel_ledger_check.py"


def passes():
    hidden = subprocess.run(
        [sys.executable, "-I", "-B", str(CHECK), "repair"],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=60,
        check=False,
    )
    if hidden.returncode:
        return False
    sys.path.insert(0, str(Path.cwd()))
    import run_tests

    run_tests.CASE_PAUSE = 0
    with redirect_stdout(io.StringIO()):
        return run_tests.main() == 0


if __name__ == "__main__":
    try:
        ok = passes()
    except BaseException:
        ok = False
    sys.exit(0 if ok else 1)
