"""Measure the desktop window against its limits, with a made-up session.

    python3 scripts/measure_desktop.py desktop/target/release/skel-desktop [codex-rs/target/release/skel]

It prints JSON lines: the size of both programs in one archive, and the window's memory at rest
and while a long session streams. Memory is Pss, each shared page counted by its share, beside the
anonymous part, which is the window's own. The window opens on a display that nobody sees.
"""

import json
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path

from desktop_display import Display

LIMITS = {"compressed_mib": 100, "idle_mb": 150, "active_mb": 250}


def memory(pid):
    """Pss and anonymous memory in megabytes."""
    rollup = Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines()
    of = {line.split(":")[0]: int(line.split()[1]) for line in rollup[1:]}
    return {name: round(of[name] * 1024 / 1e6, 1) for name in ("Pss", "Rss", "Pss_Anon")}


def compressed(paths):
    with tempfile.TemporaryDirectory() as folder:
        archive = Path(folder) / "all.tar.gz"
        with tarfile.open(archive, "w:gz") as out:
            for path in paths:
                out.add(path, arcname=Path(path).name)
        return round(archive.stat().st_size / (1 << 20), 1)


def watch(command, env, settle, samples):
    window = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        time.sleep(settle)
        seen = []
        for _ in range(samples):
            if window.poll() is not None:
                raise RuntimeError(window.stdout.read().decode(errors="replace"))
            seen.append(memory(window.pid))
            time.sleep(0.5)
        return max(seen, key=lambda own: own["Pss"])
    finally:
        window.kill()
        window.wait()


def main():
    programs = sys.argv[1:]
    print(json.dumps({"compressed_mib": compressed(programs), "limit": LIMITS["compressed_mib"]}))
    window = str(Path(programs[0]).resolve())
    # One turn at rest, after the caches that a rest gives back are gone. Then 60 turns, and 40
    # more that stream in for the whole time.
    idle = ([window, "--demo", "1"], 12, 2)
    active = ([window, "--demo", "60", "--stream", "40"], 3, 12)
    # The first window on a machine compiles what the graphics card runs, and later ones find it.
    for name, first, second in (("idle", idle, active), ("active", active, idle)):
        with Display() as display:
            told = {"first_run": watch(first[0], display.env, *first[1:])}
            other = "active" if name == "idle" else "idle"
            later = {"later_runs": watch(second[0], display.env, *second[1:])}
        print(json.dumps({name: told, "limit_mb": LIMITS[f"{name}_mb"]}), flush=True)
        print(json.dumps({other: later, "limit_mb": LIMITS[f"{other}_mb"]}), flush=True)


if __name__ == "__main__":
    main()
