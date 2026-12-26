"""Run a command in which every shell starts late, to find tests that count on a quick one.

    python3 scripts/with_slow_shell.py python3 scripts/test_skel.py --integration

A busy CI runner can take a second to start a shell. A test that fails only here waits a
fixed time where it should wait for what it needs, or stands for a real fault. Run it with
`--delay 0` too: what fails then has another cause.

Linux only. It needs bubblewrap and a C compiler. The shells are replaced for the command
alone, in a mount namespace of its own.
"""

import argparse
import os
import shutil
import signal
import subprocess
import sys
import tempfile
from pathlib import Path

SHELLS = ("sh", "bash", "dash", "zsh")
# Waits, then becomes the real shell under the same name.
STAND_IN = r"""
#include <errno.h>
#include <stdio.h>
#include <time.h>
#include <unistd.h>

int main(int argc, char **argv) {
    (void)argc;
    struct timespec left = {DELAY_MS / 1000, (DELAY_MS % 1000) * 1000000L};
    while (nanosleep(&left, &left) == -1 && errno == EINTR) {
    }
    execv(REAL, argv);
    perror(REAL);
    return 127;
}
"""


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument(
        "--delay", type=int, default=1000, metavar="MS", help="1000 unless given"
    )
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("this only works on Linux")
    if not args.command or args.delay < 0:
        parser.error("give a command, and a delay of 0 or more")

    found = filter(None, map(shutil.which, SHELLS))
    shells = sorted({Path(shell).resolve() for shell in found})
    cache = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    cache.mkdir(parents=True, exist_ok=True)
    # Not in /tmp, which a sandbox inside may hide.
    with tempfile.TemporaryDirectory(prefix="skel-slow-shell-", dir=cache) as tmp:
        binds = []
        for shell in shells:
            real = shutil.copy2(shell, Path(tmp) / f"real-{shell.name}")
            late = Path(tmp) / shell.name
            subprocess.run(
                ["cc", "-O1", "-x", "c", "-", "-o", late]
                + [f"-DDELAY_MS={args.delay}", f'-DREAL="{real}"'],
                input=STAND_IN,
                text=True,
                check=True,
            )
            binds += ["--ro-bind", late, shell]
        command = ["bwrap", "--dev-bind", "/", "/", *binds, "--", *args.command]
        # A shell starts a job in the background with SIGINT ignored, and tests of
        # Ctrl+C would inherit that.
        return subprocess.run(
            command,
            check=False,
            preexec_fn=lambda: signal.signal(signal.SIGINT, signal.SIG_DFL),
        ).returncode


if __name__ == "__main__":
    sys.exit(main())
