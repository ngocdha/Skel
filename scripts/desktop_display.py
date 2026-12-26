"""A display of its own for a test of the desktop window: KWin without a screen, on a D-Bus and in
a home that are not the person's. Nothing appears on their desktop and nothing there is touched.

    with Display() as display:
        subprocess.Popen(["skel-desktop"], env=display.env)
"""

import json
import os
import shutil
import signal
import socket
import subprocess
import tempfile
import time
from pathlib import Path


def missing():
    """What this machine lacks for it."""
    return [name for name in ("kwin_wayland", "dbus-run-session") if not shutil.which(name)]


class Display:
    def __init__(self, width=1400, height=1000):
        self.size = (width, height)

    def __enter__(self):
        self.folder = tempfile.TemporaryDirectory(prefix="skel-display-")
        root = Path(self.folder.name)
        runtime = root / "run"
        runtime.mkdir(mode=0o700)
        keep = ("PATH", "LANG", "USER", "LOGNAME", "XDG_DATA_DIRS")
        self.env = {name: os.environ[name] for name in keep if name in os.environ}
        self.env |= {"HOME": str(root), "XDG_RUNTIME_DIR": str(runtime)}
        width, height = self.size
        command = ["dbus-run-session", "--", "kwin_wayland", "--virtual", "--no-lockscreen"]
        command += ["--width", str(width), "--height", str(height), "--socket", "wayland-skel"]
        self.log = open(root / "kwin.log", "wb")
        self.kwin = subprocess.Popen(
            command, env=self.env, stdout=self.log, stderr=self.log, start_new_session=True
        )
        socket = runtime / "wayland-skel"
        deadline = time.monotonic() + 15
        while not socket.exists():
            if self.kwin.poll() is not None or time.monotonic() > deadline:
                said = (root / "kwin.log").read_text(errors="replace")
                self.__exit__()
                raise RuntimeError(f"no display: {said[-2000:]}")
            time.sleep(0.05)
        self.env["WAYLAND_DISPLAY"] = "wayland-skel"
        return self

    def __exit__(self, *_):
        if self.kwin.poll() is None:
            os.killpg(self.kwin.pid, signal.SIGTERM)
            try:
                self.kwin.wait(5)
            except subprocess.TimeoutExpired:
                os.killpg(self.kwin.pid, signal.SIGKILL)
                self.kwin.wait()
        self.log.close()
        self.folder.cleanup()


class Window:
    """A window that a script drives. It takes a build with the `tooling` feature."""

    def __init__(self, command, env, **options):
        self.socket = Path(env["XDG_RUNTIME_DIR"]) / f"inspect-{time.monotonic_ns()}"
        env = {**env, "RUNE_INSPECT_SOCKET": str(self.socket)}
        self.process = subprocess.Popen(command, env=env, start_new_session=True, **options)
        self.calls = 0
        deadline = time.monotonic() + 20
        while True:
            try:
                self.stream = socket.socket(socket.AF_UNIX)
                self.stream.connect(str(self.socket))
                break
            except OSError:
                if self.process.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("the window did not open") from None
                time.sleep(0.05)
        self.stream.settimeout(60)
        self.file = self.stream.makefile("rw", encoding="utf-8")

    def __call__(self, method, **params):
        self.calls += 1
        call = {"jsonrpc": "2.0", "id": self.calls, "method": method, "params": params}
        self.file.write(json.dumps(call) + "\n")
        self.file.flush()
        while True:
            answer = json.loads(self.file.readline())
            if answer.get("id") == self.calls:
                break
        if "error" in answer:
            raise RuntimeError(f"{method} {params}: {answer['error']}")
        return answer["result"]

    def keys(self, *events):
        """Key names, or `text:` before what is typed."""
        out, at = [], 0
        for event in events:
            if event.startswith("text:"):
                own = {"type": "type", "text": event[5:]}
            else:
                *mods, name = event.split("+")
                own = {"type": "key", "name": name} | {mod: True for mod in mods}
            out.append({"t": round(at, 3), **own})
            # What is typed comes a letter at a time, and must be there before the next key.
            at += 0.1 + 0.04 * len(own.get("text", ""))
        return self("input", paced=True, events=out)

    def tap(self, key):
        return self("input", paced=True, events=[{"t": 0, "type": "tap", "key": key}])

    def snap(self, path):
        return self("snap", path=str(path))

    def close(self):
        if self.process.poll() is None:
            self.process.kill()
        self.process.wait()
        self.stream.close()
