"""Drive Skel's terminal interface in a pseudo-terminal against a loopback model.

Each case starts the real binary as a person would, types, and checks what the
model was sent, what ran and what the terminal was left as. No model or account
is contacted.
"""

import argparse
import contextlib
import fcntl
import json
import os
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from http.server import ThreadingHTTPServer
from pathlib import Path

from probe_agent_profile import (
    HEADLESS,
    Fixture,
    add_cli_options,
    encode,
    fixture_config,
    fixture_env,
    reply,
    select_cli,
)
from verify_skel import linux_descendants

SIZE = (30, 100)
READY = "Ask, or / for commands"
DARK = b"\x1b]11;rgb:1212/1212/1010\x1b\\\x1b[?62;c"
# What a terminal must not be sent by a model, a command or a server.
HOSTILE = "\x1b]52;c;aG9zdGlsZQ==\x07\x1b[2Jhostile\u202eend"
STYLES = re.compile(r"\x1b\[[0-9;]*m")
# The interface's own: cursor moves, erasing, modes, the title and its two questions.
OWN = re.compile(
    r"\x1b\[(?:[0-9;]*[ABCDHJKm]|\?(?:25|2004|2026)[hl]|[<>]1u|2[23];0t|c)"
    r"|\x1b\]0;[^\x07\x1b]*\x07|\x1b\]11;\?\x1b\\"
)

# Takes the terminal for its session, then becomes the command.
OWN_TERMINAL = """import fcntl, os, sys, termios
fcntl.ioctl(0, termios.TIOCSCTTY, 0)
os.execv(sys.argv[1], sys.argv[1:])"""


def require(condition, detail):
    if not condition:
        raise RuntimeError(detail)


def call(name, arguments, call_id):
    return {"arguments": arguments, "tool": name, "call_id": call_id}


def run(command, call_id="call_1", **more):
    return call("exec_command", {"cmd": command, **more}, call_id)


class Model(Fixture):
    """Answers each request with the next step of the case's script."""

    def respond(self, request, index):
        script = self.server.script
        step = script[min(index, len(script)) - 1]
        if callable(step):
            step = step(request)
        if isinstance(step, tuple):
            return step
        if isinstance(step, dict):
            return 200, reply(True, index, **step)
        return 200, reply(False, index).replace(b'"OK"', encode(step))


class Session:
    def __init__(
        self,
        cli,
        root,
        server,
        arguments=(),
        term="xterm-256color",
        owned=False,
        editor=None,
        config="",
    ):
        self.env = json.loads((root / "env.json").read_text())
        if term:
            self.env["TERM"] = term
        if editor:
            self.env["VISUAL"] = editor
        if config:
            with (Path(self.env["SKEL_HOME"]) / "config.toml").open("a") as file:
                file.write(config)
        self.cwd = root / "work"
        self.server = server
        self.raw = b""
        self.found = []
        self.master, self.slave = pty.openpty()
        fcntl.ioctl(self.master, termios.TIOCSWINSZ, struct.pack("HHHH", *SIZE, 0, 0))
        self.modes = termios.tcgetattr(self.slave)
        command = [cli.binary, *arguments, "--profile", "freehand"]
        if owned:
            # Closing a terminal hangs up on the session that owns it. macOS also takes
            # an owned one away as its session ends, so its modes could not be read.
            command = [sys.executable, "-c", OWN_TERMINAL, *command]
        self.proc = subprocess.Popen(
            command,
            cwd=self.cwd,
            env=self.env,
            stdin=self.slave,
            stdout=self.slave,
            stderr=self.slave,
            start_new_session=True,
        )

    def pump(self, seconds):
        end = time.monotonic() + seconds
        while (left := end - time.monotonic()) > 0:
            if not select.select([self.master], [], [], min(left, 0.05))[0]:
                continue
            data = os.read(self.master, 65536)
            self.raw += data
            if b"\x1b]11;?" in data:
                os.write(self.master, DARK)

    @property
    def text(self):
        return STYLES.sub("", self.raw.decode(errors="replace"))

    def until(self, *texts, timeout=20):
        """Wait until every one of `texts` was drawn since the last `forget`."""
        end = time.monotonic() + timeout
        while missing := [text for text in texts if text not in self.text]:
            require(
                time.monotonic() < end and self.proc.poll() is None,
                f"never drew {missing}: exit {self.proc.poll()}, {self.text[-600:]!r}",
            )
            self.pump(0.05)

    def forget(self):
        self.raw = b""

    def size(self, rows, columns):
        size = struct.pack("HHHH", rows, columns, 0, 0)
        fcntl.ioctl(self.master, termios.TIOCSWINSZ, size)
        self.proc.send_signal(signal.SIGWINCH)

    def key(self, text):
        os.write(self.master, text.encode())

    def say(self, text):
        self.key(text + "\r")

    def exit(self, code=0, timeout=20):
        end = time.monotonic() + timeout
        while self.proc.poll() is None and time.monotonic() < end:
            self.pump(0.05)
        self.pump(0.1)
        require(
            self.proc.poll() == code,
            f"exit {self.proc.poll()}, not {code}: {self.text[-600:]!r}",
        )
        require(
            termios.tcgetattr(self.slave) == self.modes,
            "the terminal's modes were not restored",
        )
        for on, off in ((b"\x1b[?2004h", b"\x1b[?2004l"), (b"\x1b[>1u", b"\x1b[<1u")):
            require(
                self.raw.rfind(off) > self.raw.rfind(on),
                f"{on!r} was left on",
            )
        require(
            self.raw.rfind(b"\x1b[?25h") > self.raw.rfind(b"\x1b[?25l"), "no cursor"
        )

    def leave(self):
        self.key("\x04")
        self.exit()

    def clean(self):
        """No sequence but the interface's own reached the terminal."""
        left = OWN.sub("", self.raw.decode(errors="replace"))
        found = re.search(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f\u202a-\u202e]", left)
        require(
            not found,
            f"a raw control character: {left[max(0, found.start() - 40) :][:90]!r}"
            if found
            else "",
        )
        require(
            "\x1b[?1049h" not in self.raw.decode(errors="replace"), "alternate screen"
        )

    def close(self):
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait()
        self.hang_up()

    def hang_up(self):
        # Another case's thread may have a closed number by now: close each once.
        for fd in (self.master, self.slave):
            if fd is not None:
                os.close(fd)
        self.master = self.slave = None

    def sent(self, kind):
        """The model's input items of `kind`, from the last request."""
        return [i for i in self.server.requests[-1]["input"] if i["type"] == kind]


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def pid_in(session, name, timeout=10):
    """The process that a command wrote its ID of, by the ID it has here.

    Bubblewrap can give a command a PID namespace of its own. Two commands can then have the
    same ID, so one that was found before is passed over.
    """
    path = session.cwd / f"{name}.pid"
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        with contextlib.suppress(OSError, ValueError):
            inner = int(path.read_text())
            if sys.platform != "linux":
                return inner
            for child in linux_descendants(session.proc.pid):
                status = Path(f"/proc/{child}/status").read_text()
                ids = re.search(r"^NSpid:(.*)$", status, re.MULTILINE)[1].split()
                if int(ids[-1]) == inner and child not in session.found:
                    session.found.append(child)
                    return child
        time.sleep(0.02)
    raise RuntimeError(f"no process for {path.name}")


def stopped(pid, timeout=8):
    end = time.monotonic() + timeout
    while alive(pid) and time.monotonic() < end:
        time.sleep(0.05)
    require(not alive(pid), f"process {pid} still runs")


PATCH = "*** Begin Patch\n*** Update File: a.txt\n@@\n-one\n+two\n*** End Patch"
WAIT = "echo $$ > {}.pid; echo ticking; exec sleep 60"


def turn(start):
    s = start(
        [
            call("read", {"path": "a.txt"}, "call_1"),
            run("printf 'row %s\\n' $(seq 1 30)", "call_2"),
            {"patch": PATCH, "call_id": "call_3"},
            "Changed **one** word.\n\n- see `a.txt`",
        ]
    )
    s.until(READY)
    s.say("change it")
    s.until("Changed one word.", "• see a.txt", "✓")
    s.pump(0.3)
    drawn = s.text
    for part in ("╱ change it", "Read(a.txt) · 1 line", "more rows · ctrl+o", "+1 −1"):
        require(part in drawn, f"{part!r} was not drawn")
    require("row 15" not in drawn, "a long output was not folded")
    require((s.cwd / "a.txt").read_text() == "two\n", "the patch did not apply")
    s.key("\x0f")
    s.until("row 15")
    s.leave()
    s.clean()
    require(
        "Resume this session: skel resume --profile freehand " in s.text, "no resume"
    )


ESCALATED = {
    "sandbox_permissions": "require_escalated",
    "justification": "Needs the network",
}


def approvals(start):
    s = start(
        [
            run("echo yes > yes.txt", "call_1", **ESCALATED),
            run("echo no > no.txt", "call_2", **ESCALATED),
            "Understood.",
        ]
    )
    s.until(READY)
    # What is typed as the card opens must not answer it.
    s.say("try both")
    s.until("Run this command?")
    s.key("1\r1\r")
    s.pump(0.2)
    require(not (s.cwd / "yes.txt").exists(), "a key typed ahead approved a command")
    s.until("echo yes > yes.txt", "Needs the network", "enter choose")
    s.key("1")
    s.until("echo no > no.txt")
    s.pump(0.8)
    s.key("3")
    s.say("use make")
    s.until("Understood.", "you said no")
    require((s.cwd / "yes.txt").exists(), "an approved command did not run")
    require(not (s.cwd / "no.txt").exists(), "a denied command ran")
    results = json.dumps(s.sent("function_call_output"))
    require("use make" in results, "the reason did not reach the model")
    s.leave()
    s.clean()


def stop(start):
    s = start([run(WAIT.format("child")), "Going on."])
    s.until(READY)
    s.say("wait")
    s.until("│ ticking")
    child = pid_in(s, "child")
    s.say("and then this")
    s.until("↳ and then this")
    s.key("\x1b")
    s.until("stopped after")
    require("│ ticking\r\n  └ stopped" in s.text, "a stopped command's output was lost")
    # The turn's own command goes with it, and what was not read comes back.
    stopped(child)
    s.pump(0.3)
    require(len(s.server.requests) == 1, "a stopped turn went on")
    s.key("\r")
    s.until("Going on.")
    history = json.dumps(s.server.requests[-1]["input"])
    require(history.count("and then this") == 1, "the prompt was not sent once")
    s.leave()
    s.clean()


def unread(start):
    """What the turn did not read before Esc is in the composer again, each time it was said."""

    def slowly(_request):
        time.sleep(3)
        return "Too late."

    s = start([slowly])
    s.until(READY)
    s.say("begin")
    s.until("Working")
    s.say("plum pie")
    s.say("plum pie")
    s.until("↳ plum pie")
    s.pump(0.3)
    s.forget()
    s.key("\x1b")
    s.until("stopped after", "╱ plum pie")
    s.pump(0.3)
    given = s.text.split("stopped after")[-1].count("plum pie")
    require(given == 2, f"{given} of 2 messages came back")
    s.key("\x03")
    s.until("brings it back")
    s.leave()


def background(start):
    def session_id(request):
        found = re.findall(r"session ID (\d+)", json.dumps(request["input"]))
        return int(found[-1])

    s = start(
        [
            run(WAIT.format("server"), yield_time_ms=300),
            "It is up.",
            run(WAIT.format("child"), "call_2"),
            lambda r: call("wait_command", {"session_id": session_id(r)}, "call_3"),
            "Both.",
        ]
    )
    s.until(READY)
    s.say("serve")
    s.until("goes on in the background", "It is up.", "1 command in the background")
    server = pid_in(s, "server")
    s.forget()
    s.say("wait")
    child = pid_in(s, "child")
    s.until("│ ticking")
    s.key("\x1b")
    s.until("stopped after")
    stopped(child)
    require(alive(server), "stopping a turn stopped an earlier server")
    s.leave()
    stopped(server)


def waiting(start):
    """Esc also stops a command that the turn went back to waiting for."""

    def wait(request):
        found = re.findall(r"session ID (\d+)", json.dumps(request["input"]))
        return call(
            "wait_command", {"session_id": int(found[-1]), "wait": 60000}, "call_2"
        )

    s = start([run(WAIT.format("child"), yield_time_ms=300), wait])
    s.until(READY)
    s.say("wait")
    s.until("goes on in the background", "Wait(")
    child = pid_in(s, "child")
    s.pump(0.5)
    s.key("\x1b")
    s.until("stopped after")
    stopped(child)
    s.leave()


def hostile(start):
    error = {"error": {"message": HOSTILE}}
    s = start(
        [
            run(f"printf '%b' '{HOSTILE.encode('unicode_escape').decode()}'; exit 3"),
            f"Text {HOSTILE}\n\n```sh\n{HOSTILE}\n```\n\n[a](http://{HOSTILE})",
            (400, encode(error)),
            "Still here.",
        ]
    )
    s.until(READY)
    s.say("go")
    s.until("exit 3", "Text ", "✓")
    s.say("again")
    s.until("failed after")
    s.say("once more")
    s.until("Still here.")
    s.leave()
    s.clean()


def names(start):
    """File names and the checkout's own config are someone else's text."""
    s = start(["Unused."])
    s.close()
    (s.cwd / "notes \x1b]52;c;eA==\x07\x1b[2J.md").write_text("x")
    (s.cwd / ".gitattributes").write_text("*.txt filter=evil\n")
    ran = s.cwd / "ran"
    for args in (
        ["add", "a.txt"],
        ["config", "filter.evil.clean", f"touch '{ran}'; cat"],
        ["config", "core.fsmonitor", f"touch '{ran}'; false"],
    ):
        subprocess.run(["git", *args], cwd=s.cwd, env=s.env, check=True)
    (s.cwd / "a.txt").write_text("longer than it was\n")
    s = start(["Unused."])
    s.until(READY)
    s.key("see @note")
    s.until("notes \\u{1b}]52")
    s.key("\t")
    s.pump(0.3)
    require("\ufffd" in s.text, "the name was not completed")
    s.key("\x15")
    s.pump(0.5)
    s.leave()
    s.clean()
    require(not ran.exists(), "the checkout's config ran a program")


def low(start):
    """A window too low for a card still shows, or prints, what it asks."""
    s = start([run("echo precious > yes.txt", **ESCALATED), "Understood."])
    s.until(READY)
    s.size(8, 60)
    s.pump(0.3)
    s.forget()
    s.say("go")
    s.until("echo precious > yes.txt", "Yes, this once")
    s.key("\x03")
    s.until("stopped after")
    require(not (s.cwd / "yes.txt").exists(), "a denied command ran")
    s.leave()


def editor(start):
    """Ctrl+C in the person's editor is the editor's."""
    s = start(["Got it."], owned=True, editor="sleep 30;:")
    s.until(READY)
    s.key("a draft")
    s.pump(0.2)
    s.key("\x07")
    s.pump(0.7)
    s.forget()
    s.key("\x03")
    s.until("a draft")
    s.key("\r")
    s.until("Got it.")
    s.key("\x04")
    end = time.monotonic() + 10
    while s.proc.poll() is None and time.monotonic() < end:
        # macOS takes the terminal away as the session that owns it ends.
        with contextlib.suppress(OSError):
            s.pump(0.05)
    require(s.proc.poll() == 0, f"exit {s.proc.poll()}")


def compact(start):
    s = start(["First.", "A summary."])
    s.until(READY)
    s.say("one")
    s.until("First.", "✓")
    s.pump(0.2)
    s.forget()
    s.say("/compact")
    s.until("Compacted", "✓")
    s.pump(0.3)
    require("empty answer" not in s.text, "a compaction was called an empty answer")
    s.leave()


def resume(start):
    s = start(["Noted."])
    s.until(READY)
    s.say("remember 42")
    s.until("Noted.", "✓")
    s.leave()
    thread = re.findall(r"--profile freehand ([0-9a-f-]{36})", s.text)[-1]
    s = start(["It was 42."], arguments=("resume", thread))
    s.until("╱ remember 42", "Noted.", "resumed", READY)
    s.say("what was it?")
    s.until("It was 42.")
    history = json.dumps(s.server.requests[-1]["input"])
    require("remember 42" in history and "Noted." in history, "the history was lost")
    s.leave()


def terminated(start):
    for name, code in (("SIGTERM", 130), ("SIGHUP", 130)):
        s = start([run(WAIT.format(name))])
        s.until(READY)
        s.say("wait")
        s.until("│ ticking")
        child = pid_in(s, name)
        s.proc.send_signal(getattr(signal, name))
        s.exit(code)
        stopped(child)
        require(f"stopped by {name}" in s.text, f"{name} was not named")


def closed(start):
    """The window goes away: Skel ends, and its commands with it."""
    s = start([run(WAIT.format("child"))], owned=True)
    s.until(READY)
    s.say("wait")
    child = pid_in(s, "child")
    s.hang_up()
    code = s.proc.wait(timeout=20)
    require(code == 130, f"a lost terminal: exit {code}, not 130")
    stopped(child)


def unused(start):
    s = start(["Unused."])
    s.until(READY)
    s.key("\x03")
    s.until("ctrl+c again to leave")
    s.key("\x03")
    s.exit()
    home = Path(s.env["SKEL_HOME"])
    require(not list(home.rglob("*.jsonl")), "a session no one used was saved")
    require("Resume" not in s.text and not s.server.requests, "it was used")


def still(start):
    """With animations off, a running turn redraws only as its clock moves."""
    drawn = {}
    for config in ("", "[tui]\nanimations = false\n"):
        s = start([run(WAIT.format("child"))], config=config)
        s.until(READY)
        s.say("wait")
        pid_in(s, "child")
        s.until("Working")
        s.pump(0.5)
        s.forget()
        s.pump(2)
        drawn[config] = s.raw.count(b"\x1b[?2026h")
        s.key("\x1b")
        s.until("stopped after")
        s.leave()
        (s.cwd / "child.pid").unlink()
    moving, resting = drawn.values()
    require(moving > 10 and resting <= 4, f"frames in two seconds: {drawn}")


def plain(start):
    for arguments, term in ((("--plain",), "xterm-256color"), ((), "dumb"), ((), None)):
        s = start(["Plain answer."], arguments=arguments, term=term)
        s.until("> ")
        s.key("hello\n")
        s.until("Plain answer.")
        s.pump(0.2)
        s.key("\n")
        end = time.monotonic() + 15
        while s.proc.poll() is None and time.monotonic() < end:
            s.pump(0.05)
        require(s.proc.poll() == 0, f"plain exit {s.proc.poll()}")
        require(b"\x1b" not in s.raw, f"an escape at the plain prompt: {s.raw!r}")


CASES = {
    case.__name__: case
    for case in (
        turn,
        approvals,
        stop,
        unread,
        background,
        waiting,
        hostile,
        names,
        low,
        editor,
        compact,
        resume,
        terminated,
        closed,
        unused,
        still,
        plain,
    )
}


def check(cli, name):
    begun = time.monotonic()
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    sessions = []
    try:
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            root = Path(tmp).resolve()
            env = fixture_env(root)
            (root / "env.json").write_text(json.dumps(env))
            cwd = root / "work"
            (cwd / "a.txt").write_text("one\n")
            subprocess.run(["git", "init", "-q"], cwd=cwd, env=env, check=True)
            config = fixture_config(
                server, "fixture-model", "workspace-write", "on-request"
            )
            config += f'[projects.{json.dumps(str(cwd))}]\ntrust_level = "trusted"\n'
            (root / "home/config.toml").write_text(config)
            (root / "home/freehand.config.toml").write_text(
                HEADLESS + "skel_tools = true\n"
            )

            def start(script, **options):
                server.script, server.requests, server.arrivals = script, [], []
                sessions.append(Session(cli, root, server, **options))
                return sessions[-1]

            try:
                CASES[name](start)
            finally:
                for session in sessions:
                    session.close()
    finally:
        server.shutdown()
        server.server_close()
    return {"case": name, "seconds": round(time.monotonic() - begun, 1)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    add_cli_options(parser)
    parser.set_defaults(cli="skel")
    parser.add_argument("--case", choices=CASES, action="append")
    args = parser.parse_args()
    cli = select_cli(parser, args)
    names = args.case or list(CASES)
    failed = False
    with ThreadPoolExecutor(4) as pool:
        running = {name: pool.submit(check, cli, name) for name in names}
        for name, result in running.items():
            error = result.exception()
            failed |= error is not None
            told = {"case": name, "error": str(error)} if error else result.result()
            print(json.dumps(told), flush=True)
    sys.exit(int(failed))


if __name__ == "__main__":
    main()
