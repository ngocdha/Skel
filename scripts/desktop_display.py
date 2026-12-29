"""A display of its own for a test of the desktop window: KWin without a screen, on a D-Bus and in
a home that are not the person's. Nothing appears on their desktop and nothing there is touched.

macOS has no second display to give. There the windows open on the person's own, behind the others,
and take neither the keys nor the place in front.

    with Display() as display:
        subprocess.Popen(["skel-desktop"], env=display.env)
"""

import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path


# How Rune opens a window behind the others, and keeps it there.
BEHIND = {"RUNE_INSPECT_BACKGROUND": "1", "RUNE_OPEN_INACTIVE": "1"}


def missing():
    """What this machine lacks for it."""
    if sys.platform == "darwin":
        return []
    return [name for name in ("kwin_wayland", "dbus-run-session") if not shutil.which(name)]


class Display:
    def __init__(self, width=1400, height=1000):
        self.size = (width, height)

    def __enter__(self):
        # The path of a socket can only be short on macOS, and its own temporary folder is not.
        place = "/tmp" if sys.platform == "darwin" else None
        self.folder = tempfile.TemporaryDirectory(prefix="skel-display-", dir=place)
        root = Path(self.folder.name)
        runtime = root / "run"
        runtime.mkdir(mode=0o700)
        keep = ("PATH", "LANG", "USER", "LOGNAME", "XDG_DATA_DIRS")
        self.env = {name: os.environ[name] for name in keep if name in os.environ}
        self.env |= {"HOME": str(root), "XDG_RUNTIME_DIR": str(runtime)}
        self.kwin = None
        if sys.platform == "darwin":
            self.env |= BEHIND
            return self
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
        if self.kwin is None:
            self.folder.cleanup()
            return
        if not self.ends(signal.SIGTERM, 5):
            self.ends(signal.SIGKILL, 5)
        self.log.close()
        self.folder.cleanup()

    def ends(self, how, seconds):
        """Whether all of the display ended on this signal. KWin outlives the `dbus-run-session` that
        started it, and writes its settings last, which would bring the folder back."""
        deadline = time.monotonic() + seconds
        try:
            os.killpg(self.kwin.pid, how)
            while time.monotonic() < deadline:
                self.kwin.poll()
                os.killpg(self.kwin.pid, 0)
                time.sleep(0.01)
        except ProcessLookupError:
            return True
        return False


class Window:
    """A window that a script drives. It takes a build with the `tooling` feature."""

    def __init__(self, command, env, **options):
        self.socket = Path(env["XDG_RUNTIME_DIR"]) / f"inspect-{time.monotonic_ns()}"
        env = {**env, "RUNE_INSPECT_SOCKET": str(self.socket)}
        self.process = subprocess.Popen(command, env=env, start_new_session=True, **options)
        self.calls = 0
        # On macOS other windows are in front of it.
        self.covered = BEHIND.keys() <= env.keys()
        # The folder for temporary files is the only one that it writes pictures to, and it has its own.
        state = env.get("XDG_STATE_HOME") or Path(env["HOME"]) / ".local/state"
        self.pictures = Path(state) / "skel-desktop-tmp"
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
        if not self.covered or method not in ("find", "input", "tree", "wait"):
            return self.call(method, **params)
        if method != "wait":
            self.draw()
            return self.call(method, **params)
        # It never comes to rest there, since what is to be drawn waits.
        if params.pop("idle", False):
            time.sleep(0.5)
        end = time.monotonic() + params.pop("timeout")
        while True:
            self.draw()
            if not params:
                return None
            try:
                return self.call(method, timeout=0.1, **params)
            except RuntimeError:
                if time.monotonic() > end:
                    raise

    def draw(self):
        """Has a covered window draw what is new. By itself it leaves that until it is seen again,
        and says until then what was on it before. For a picture it draws."""
        with tempfile.TemporaryDirectory(dir=self.pictures) as folder:
            self.call("snap", path=str(Path(folder).resolve() / "covered.png"))

    def call(self, method, **params):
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
