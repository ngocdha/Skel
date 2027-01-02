"""Drive Skel's terminal interface in a pseudo-terminal against a loopback model.

Each case starts the real binary as a person would, types, and checks what the
model was sent, what ran and what the terminal was left as. No model or account
is contacted.
"""

import argparse
import base64
import contextlib
import fcntl
import json
import os
import pty
import re
import select
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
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
from verify_skel import OWN_TERMINAL, linux_descendants

SIZE = (30, 100)
READY = "What should Skel do?"
# The row under a turn begins with how it ended and how long it took. A call has the same signs, and
# then a verb. A turn that only answered has no such row, so the window's title says that it is over.
OVER = re.compile(r"✓ (?:\d|done · )")
STOPPED = re.compile(r"□ \d")
FAILED = re.compile(r"✗ \d")
DARK = b"\x1b]11;rgb:1212/1212/1010\x1b\\\x1b[?62;c"
# The same from one that reports keys as asked.
KEYS = DARK.replace(b"\x1b[?62;c", b"\x1b[?1u\x1b[?62;c")
# And from one that draws an emoji made of others as one sign.
JOINS = KEYS.replace(b"\x1b[?62;c", b"\x1b[?2027;1$y\x1b[?62;c")
# What a terminal must not be sent by a model, a command or a server.
HOSTILE = "\x1b]52;c;aG9zdGlsZQ==\x07\x1b[2Jhostile\u202eend"
# What gives text its look, and what clears the rest of its row.
STYLES = re.compile(r"\x1b\[(?:[0-9;]*m|K)")
# The interface's own: cursor moves, erasing, modes, the title, an alert and its questions.
TITLE = r"\x1b\]0;([^\x07\x1b]*)\x07"
ALERT = r"\x1b\]9;Skel [^\x07\x1b]*\x07"
LINK = r"\x1b\]8;(?:id=[0-9a-f]+;https?://[!-~]+|;)\x1b\\"
OWN = re.compile(
    r"\x1b\[(?:[0-9;]*[ABCDHJKm]|\?(?:25|1004|2004|2026)[hl]|[<>]1u|\?u|\?2027\$p|2[23];0t|c)"
    rf"|{TITLE}|{ALERT}|{LINK}|\x1b\]11;\?\x1b\\"
)
# What a terminal says when its window loses the focus and gets it.
AWAY, BACK = "\x1b[O", "\x1b[I"


def require(condition, detail):
    if not condition:
        raise RuntimeError(detail)


def call(name, arguments, call_id):
    return {"arguments": arguments, "tool": name, "call_id": call_id}


def run(command, call_id="call_1", **more):
    return call("exec_command", {"cmd": command, **more}, call_id)


def modes(fd):
    """The terminal's modes, without what macOS notes among them for itself."""
    found = termios.tcgetattr(fd)
    if sys.platform == "darwin":
        # PENDIN: line mode was turned back on, and input is to be looked at again.
        # The kernel sets it and clears it at the next read. Linux only defines it.
        found[3] &= ~0x20000000
    return found


class Model(Fixture):
    """Answers each request with the next step of the case's script."""

    def do_POST(self):
        # Skel can leave an answer before all of it has come.
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            super().do_POST()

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
        profile="freehand",
        cwd=None,
        env=None,
        retries=0,
        answers=DARK,
        binary=None,
    ):
        self.env = json.loads((root / "env.json").read_text())
        if retries:
            own = Path(self.env["SKEL_HOME"]) / "config.toml"
            text = own.read_text().replace(
                "max_retries = 0", f"max_retries = {retries}"
            )
            own.write_text(text)
        if term:
            self.env["TERM"] = term
        # Never the machine's own, which would wait for a person.
        self.env["VISUAL"] = editor or "true"
        if config:
            with (Path(self.env["SKEL_HOME"]) / "config.toml").open("a") as file:
                file.write(config)
        self.env.update(env or {})
        self.cwd = cwd or root / "work"
        self.server = server
        self.raw = b""
        self.answers = answers
        # Skel took the terminal, and has to give it back as it was.
        self.took = False
        self.found = []
        self.master, self.slave = pty.openpty()
        fcntl.ioctl(self.master, termios.TIOCSWINSZ, struct.pack("HHHH", *SIZE, 0, 0))
        self.modes = modes(self.slave)
        command = [str(binary or cli.binary), *arguments]
        if profile:
            command += ["--profile", profile]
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
                os.write(self.master, self.answers)

    @property
    def text(self):
        return STYLES.sub("", self.raw.decode(errors="replace"))

    def until(self, *texts, timeout=20):
        """Wait until every one of `texts` was drawn since the last `forget`: words or a pattern."""

        def drawn(text):
            return (
                text in self.text if isinstance(text, str) else text.search(self.text)
            )

        end = time.monotonic() + timeout
        while missing := [text for text in texts if not drawn(text)]:
            require(
                time.monotonic() < end and self.proc.poll() is None,
                f"never drew {missing}: exit {self.proc.poll()}, {self.text[-600:]!r}",
            )
            self.pump(0.05)

    def titles(self):
        """The window's titles since the last `forget`, in order."""
        return re.findall(TITLE, self.raw.decode(errors="replace"))

    def titled(self, title, when):
        """Wait for the first title, which comes right after the frame it is for."""
        end = time.monotonic() + 5
        while not self.titles() and time.monotonic() < end:
            self.pump(0.05)
        require(self.titles() == [title], f"{when}: {self.titles()}")

    def alerts(self):
        """The notifications and bells since then. A title ends in a bell too."""
        left = re.sub(TITLE, "", self.raw.decode(errors="replace"))
        return [a[4:-1] or "bell" for a in re.findall(rf"{ALERT}|\x07", left)]

    def forget(self):
        self.took |= b"\x1b[?2004h" in self.raw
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
        self.took |= b"\x1b[?2004h" in self.raw
        require(
            self.proc.poll() == code,
            f"exit {self.proc.poll()}, not {code}: {self.text[-600:]!r}",
        )
        require(
            modes(self.slave) == self.modes,
            "the terminal's modes were not restored",
        )
        for on, off in (
            (b"\x1b[?2004h", b"\x1b[?2004l"),
            (b"\x1b[?1004h", b"\x1b[?1004l"),
            (b"\x1b[>1u", b"\x1b[<1u"),
        ):
            require(
                not self.took or self.raw.rfind(off) > self.raw.rfind(on),
                f"{on!r} was left on",
            )
        require(
            not self.took
            or self.raw.rfind(b"\x1b[?25h") > self.raw.rfind(b"\x1b[?25l"),
            "no cursor",
        )

    def leave(self):
        self.key("\x04")
        # Over something that would stop with the session it takes a second one.
        end = time.monotonic() + 1
        while self.proc.poll() is None and time.monotonic() < end:
            self.pump(0.05)
            if "ctrl+d again to leave" in self.text:
                self.key("\x04")
                break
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

    def saved(self):
        """The session files."""
        return Path(self.env["SKEL_HOME"]).glob("sessions/**/*.jsonl")

    def sent(self, kind):
        """The model's input items of `kind`, from the last request."""
        return [i for i in self.server.requests[-1]["input"] if i["type"] == kind]


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def pid_in(session, name, timeout=10, runs=None):
    """The process that a command wrote its ID of, by the ID it has here.

    Bubblewrap can give a command a PID namespace of its own. Two commands can then have the
    same ID, so one that was found before is passed over. Where both run already, `runs` is the
    command line that tells them apart.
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
                line = Path(f"/proc/{child}/cmdline").read_text().split("\0")
                if runs and " ".join(line).strip() != runs:
                    continue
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
            # In one piece, by `cat`. While a command prints, its newest rows are shown, and on a slow
            # machine row 15 was once the newest.
            run("printf 'row %s\\n' $(seq 1 30) | cat", "call_2"),
            {"patch": PATCH, "call_id": "call_3"},
            "Changed **one** word.\n\n- see `a.txt`",
        ]
    )
    s.until(READY)
    s.say("change it")
    s.until("Changed one word.", "• see a.txt", OVER)
    s.pump(0.3)
    drawn = s.text
    for part in ("╱ change it", "Read a.txt · 1 line", "more rows · ctrl+o", "+1 −1"):
        require(part in drawn, f"{part!r} was not drawn")
    require("row 15" not in drawn, "a long output was not folded")
    require((s.cwd / "a.txt").read_text() == "two\n", "the patch did not apply")
    s.key("\x0f")
    s.until("row 15")
    s.leave()
    s.clean()
    require("Resume: skel resume --profile freehand " in s.text, "no resume")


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
    s.key("\x1b")
    s.until(STOPPED)
    require(
        re.search(r"□ Run [^│□]*\r\n  │ ticking", s.text),
        "a stopped command's output was lost",
    )
    # The turn's own command goes with it.
    stopped(child)
    s.pump(0.3)
    require(len(s.server.requests) == 1, "a stopped turn went on")
    s.say("and then this")
    s.until("Going on.")
    history = json.dumps(s.server.requests[-1]["input"])
    require(history.count("and then this") == 1, "the prompt was not sent once")
    s.leave()
    s.clean()


def spoken_to(start):
    """The model reads a message while its command runs, and the command goes on. Without the message it
    would wait for 30 seconds, which is longer than `until` does."""
    s = start([run(WAIT.format("child")), "I read it."])
    s.until(READY)
    s.say("wait")
    s.until("│ ticking")
    child = pid_in(s, "child")
    s.say("and then this")
    s.until("in the background", "I read it.", "1 running")
    require(alive(child), "a message ended the command")
    asked = s.server.requests[-1]["input"]
    result = [i for i, own in enumerate(asked) if own["type"] == "function_call_output"]
    message = [i for i, own in enumerate(asked) if "and then this" in json.dumps(own)]
    require(len(result) == len(message) == 1 and result < message, "the order is wrong")
    output = json.dumps(asked[result[0]])
    require("ticking" in output and "session ID" in output, output)
    s.leave()
    stopped(child)


def unread(start):
    """What the turn did not read before Esc is in the composer again, each time it was said."""

    def slowly(_request):
        time.sleep(10)
        return "Too late."

    s = start([slowly])
    s.until(READY)
    s.say("begin")
    s.until("Working")
    # `Working` is drawn before the message is saved, and the model is asked after it.
    # Stopped before that, "begin" comes back as well.
    end = time.monotonic() + 15
    while not s.server.requests and time.monotonic() < end:
        s.pump(0.02)
    s.say("plum pie")
    s.say("plum pie")
    s.until("plum pie · Skel reads this next")
    s.pump(0.3)
    s.forget()
    s.key("\x1b")
    s.until(STOPPED, "╱ plum pie")
    s.pump(0.3)
    given = STOPPED.split(s.text)[-1].count("plum pie")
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
    s.until("in the background", "It is up.", "1 running")
    server = pid_in(s, "server")
    s.forget()
    s.say("wait")
    child = pid_in(s, "child")
    s.until("│ ticking")
    s.key("\x1b")
    s.until(STOPPED)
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
    s.until("in the background", "Wait ")
    child = pid_in(s, "child")
    s.pump(0.5)
    s.key("\x1b")
    s.until(STOPPED, "□ Wait ")
    stopped(child)
    s.leave()
    require("exit -1" not in s.text, "a server that Esc stopped is shown as failed")


def event(kind, **fields):
    return b"data: " + encode({"type": f"response.{kind}", **fields}) + b"\n\n"


def coming(index, words, thought="", then=(), wait=None, breaks=None):
    """An answer as a model writes it, a few characters at a time. `wait` holds back its end.
    With `breaks` it has none: the connection breaks once that is set."""
    message = {"type": "message", "id": f"msg_{index}", "role": "assistant"}
    yield event("created", response={"id": f"resp_{index}"})
    if thought:
        reasoning = {"type": "reasoning", "id": f"rs_{index}", "summary": []}
        yield event("output_item.added", item={**reasoning, "content": []})
        for word in thought.split(" "):
            yield event("reasoning_text.delta", delta=f"{word} ", content_index=0)
            time.sleep(0.02)
        content = [{"type": "reasoning_text", "text": thought}]
        yield event("output_item.done", item={**reasoning, "content": content})
    yield event("output_item.added", item={**message, "content": []})
    for at in range(0, len(words), 5):
        yield event("output_text.delta", delta=words[at : at + 5])
        time.sleep(0.02)
    if breaks:
        breaks.wait(timeout=20)
        return
    content = [{"type": "output_text", "text": words}]
    yield event("output_item.done", item={**message, "content": content})
    for item in then:
        yield event("output_item.added", item={**item, "arguments": ""})
        yield event("output_item.done", item=item)
    if wait:
        wait.wait(timeout=20)
    usage = {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
    yield event("completed", response={"id": f"resp_{index}", "usage": usage})


def writing(start):
    """An answer is shown while it is written, and nothing of it runs before all of it is there."""
    release = threading.Event()
    command = {
        "type": "function_call",
        "id": "fc_1",
        "call_id": "call_1",
        "name": "exec_command",
        "arguments": json.dumps({"cmd": "echo ran | tee ran.txt"}),
    }
    first = "The parser stops at the last newline.\n\nI will check **that** now."
    thought = "Where does it stop?"
    s = start(
        [
            lambda _: (200, coming(1, first, thought, [command], release)),
            lambda _: (200, coming(2, "It does.")),
        ]
    )
    s.until(READY)
    s.say("why")
    s.until("Where does it", "Thinking")
    s.until("The parser stops at the last newline.", "I will check that now.")
    s.until("Writing a command")
    s.pump(0.5)
    require("Run echo" not in s.text, "a call was shown before its answer was whole")
    require(not (s.cwd / "ran.txt").exists(), "a call ran before its answer was whole")
    saved = "".join(p.read_text() for p in s.saved())
    require("parser stops" not in saved, "a part of an answer was saved")
    s.forget()
    release.set()
    s.until("Run echo ran", "It does.", OVER)
    require((s.cwd / "ran.txt").read_text() == "ran\n", "the call did not run")
    require("cut off" not in s.text, "a whole answer was called cut off")
    s.pump(0.3)
    history = json.dumps(s.server.requests[-1]["input"])
    require(history.count("The parser stops") == 1, "the answer was not sent once")
    s.leave()
    s.clean()


def cut_off(start):
    """An answer that Esc cut off stays on the screen, and the model never gets it. A word cuts
    none off: it waits until the answer is whole."""
    held, whole = threading.Event(), threading.Event()
    s = start(
        [
            lambda _: (200, coming(1, "Alpha begins here", wait=held)),
            lambda _: (200, coming(2, "Beta begins here", wait=whole)),
            lambda _: (200, coming(3, "Gamma is whole.")),
        ]
    )
    s.until(READY)
    s.say("first")
    s.until("Alpha begins here")
    s.key("\x1b")
    s.until("cut off · Skel will not remember this answer", STOPPED)
    s.pump(0.3)
    s.forget()
    s.say("second")
    s.until("Beta begins here")
    s.say("shorter")
    s.until("shorter · Skel reads this after its answer")
    s.pump(0.5)
    require(len(s.server.requests) == 2, "a word cut an answer off")
    whole.set()
    s.until("Gamma is whole.", OVER)
    held.set()
    require("cut off" not in s.text, "a whole answer was called cut off")
    history = json.dumps(s.server.requests[-1]["input"])
    for words in ("first", "second", "shorter"):
        require(history.count(f'"{words}"') == 1, f"{words!r} was not sent once")
    require("Alpha" not in history, "the model was sent what was cut off")
    require(history.count("Beta begins here") == 1, "a whole answer was not sent once")
    # The file gets the answer a moment after the screen.
    end = time.monotonic() + 10
    while "Gamma is whole." not in (saved := "".join(p.read_text() for p in s.saved())):
        require(time.monotonic() < end, "the answer was not saved")
        s.pump(0.05)
    require("Alpha" not in saved, "what was cut off was saved")
    s.leave()
    s.clean()


def broken_off(start):
    """An answer whose connection breaks is written again, and only the whole one is kept."""
    # Each waits until what came before it is drawn.
    begun, again = threading.Event(), threading.Event()

    def whole(_request):
        again.wait(timeout=20)
        return 200, coming(2, "It stops at the last newline.")

    s = start(
        [
            lambda _: (200, coming(1, "It stops at the", breaks=begun)),
            whole,
        ],
        retries=1,
    )
    s.until(READY)
    s.say("why")
    s.until("It stops at the")
    begun.set()
    s.until("Retrying")
    again.set()
    s.until("It stops at the last newline.", OVER)
    s.pump(0.3)
    require("cut off" not in s.text, "an answer written again was called cut off")
    require(len(s.server.requests) == 2, "the request was not sent again once")
    s.leave()
    s.clean()


def recalled(start):
    """What was said here before is a key away in a new session, unless the user wants none kept."""
    s = start(["Heard."])
    s.until(READY)
    s.say("say it again")
    s.until("Heard.", OVER)
    s.leave()
    file = Path(s.env["SKEL_HOME"]) / "prompts.jsonl"
    require(file.stat().st_mode & 0o777 == 0o600, "others can read the prompts")
    s = start(["Heard twice."])
    s.until(READY)
    require("say it again" not in s.text, "it shows before a key asks for it")
    s.key("\x1b[A")
    s.until("say it again")
    s.key("\r")
    s.until("Heard twice.", OVER)
    s.leave()
    kept = file.read_text()
    s = start(["Heard thrice."], config='[history]\npersistence = "none"\n')
    s.until(READY)
    s.key("\x1b[A")
    s.say("a secret")
    s.until("Heard thrice.", OVER)
    require("say it again" not in s.text, "a prompt is brought back")
    s.leave()
    require(file.read_text() == kept, "a prompt was kept")


def drawings(start):
    """A formula and a diagram are drawn, and the diagram's source is a key away."""
    answer = (
        "It costs $5 and $O(n^2)$ steps.\n\n"
        "```mermaid\nflowchart LR\n  A[Lexer] -->|&#27;]0;x| B[Parser]\n```\n\n"
        "```mermaid\nflowchart LR\n  C[Lexer] --> D[Parser]\n```"
    )
    s = start([answer])
    s.until(READY)
    s.say("draw")
    s.until("costs $5 and O(n²) steps", "│ Lexer ├───→│ Parser │", OVER)
    require("A[Lexer]" in s.text, "a label that could drive the terminal is drawn")
    s.forget()
    s.key("\x0f")
    s.until("C[Lexer] --> D[Parser]")
    s.leave()
    s.clean()


def links(start):
    """A click opens an address where the terminal is known to do so, and nothing else."""
    answer = (
        "See [the docs](https://example.com/a) or [that](file:///etc/passwd), "
        "[this](<https://example.com/\x07\x1b]0;x>)."
    )
    for term, wanted in (("alacritty", True), ("xterm-256color", False)):
        s = start([answer], term=term)
        s.until(READY)
        s.say("where")
        s.until(OVER)
        raw = s.raw.decode(errors="replace")
        opened = re.findall(r"\x1b\]8;id=[0-9a-f]+;([^\x1b]*)\x1b", raw)
        require(bool(opened) == wanted, f"{term}: {opened}")
        require("file:" not in "".join(opened), "a file can be opened by a click")
        if wanted:
            require("https://example.com/a" in opened, f"no link: {opened}")
        s.leave()
        s.clean()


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
    s.until("exit 3", "Text ", OVER)
    s.say("again")
    s.until(FAILED)
    s.say("once more")
    s.until("Still here.")
    s.leave()
    s.clean()


def copied(start):
    """Without a clipboard tool the terminal is asked, and `/copy FILE` writes a new file."""
    answer = f"# Notes\n\n- `a.txt` has **one** line\n\n{HOSTILE}"
    long = "word " * 20_001
    s = start([answer, long])
    s.close()
    # Tools that are there and fail, so that the machine's own are never run.
    tools = s.cwd.parent / "tools"
    tools.mkdir()
    for name in ("wl-copy", "xclip", "xsel", "pbcopy"):
        (tools / name).write_text("#!/bin/sh\nexit 1\n")
        (tools / name).chmod(0o755)
    # A folder whose name is someone else's text is where the terminal is.
    odd = s.cwd / "odd \x1b]52;c;eA==\x07\x1b[2J"
    odd.mkdir()
    path = f"{tools}{os.pathsep}{s.env['PATH']}"
    s = start([answer, long], env={"PATH": path}, cwd=odd)
    s.until(READY)
    s.say("/copy out.md")
    s.until("no answer to write yet")
    s.key("\x15")
    s.pump(0.3)
    s.say("go")
    s.until("a.txt has one line", OVER)
    s.forget()
    s.say("/copy")
    s.until("sent to your terminal · paste to check · no clipboard tool worked (")
    # The answer is base64 in the one sequence that is not the interface's own.
    asked = b"\x1b]52;c;" + base64.b64encode(answer.encode()) + b"\x07"
    require(s.raw.count(asked) == 1, f"the terminal was not asked: {s.raw[-300:]!r}")
    s.raw = s.raw.replace(asked, b"")
    require(b"\x1b]52" not in s.raw, "another clipboard sequence")
    s.say("/copy out.md")
    count = len(answer)
    # The folder's name is shown as text, never sent as it is.
    shown = "~/work/odd \\u{1b}]52;c;eA==\\u{7}\\u{1b}[2J/out.md"
    s.until(f"wrote the last answer to {shown}, {count} characters")
    require((odd / "out.md").read_text() == answer + "\n", "not the answer's source")
    s.forget()
    s.say("/copy out.md")
    s.until("out.md already exists")
    require((odd / "out.md").read_text() == answer + "\n", "the file was replaced")
    # The command is back, to be given another name.
    home = Path(s.env["HOME"])
    (home / "mine.md").write_text("mine")
    s.say("\x7f" * len("out.md") + "~/mine.md")
    s.until("not written: ~/mine.md already exists")
    require((home / "mine.md").read_text() == "mine", "a file was replaced")
    s.say("\x7f" * len("mine.md") + "kept.md")
    s.until(f"wrote the last answer to ~/kept.md, {count} characters")
    require((home / "kept.md").read_text() == answer + "\n", "not in the home")
    s.say("/copy none/out.md")
    s.until("not written: could not find the folder ")
    s.key("\x15")
    s.pump(0.3)
    # What is too long for a terminal has the file as its way out.
    s.say("more")
    s.until("word word", OVER)
    s.forget()
    s.say("/copy")
    s.until("no clipboard tool worked (", "· /copy FILE writes it to a file")
    require(b"\x1b]52" not in s.raw, "a long answer was sent to the terminal")
    s.say("/copy long.md")
    s.until(f"long.md, {len(long)} characters")
    require((odd / "long.md").read_text() == long + "\n", "not the long answer")
    # The model was told none of it.
    said = [i["content"][0]["text"] for i in s.sent("message") if i["role"] == "user"]
    require("more" in said and not any("/copy" in text for text in said), f"{said}")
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
    s.until("echo precious > yes.txt", "Yes, just this once")
    s.key("\x03")
    s.until(STOPPED)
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
    s.until("Got it.", OVER)
    s.pump(0.2)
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
    s.until("First.", OVER)
    s.pump(0.2)
    s.forget()
    s.say("/compact")
    s.until("Compacted", OVER)
    s.pump(0.3)
    require("empty answer" not in s.text, "a compaction was called an empty answer")
    require("A summary." not in s.text, "the summary was not folded")
    s.key("\x0f")
    s.until("A summary.")
    s.leave()


def resume(start):
    s = start(["Noted."])
    s.until(READY)
    s.say("remember 42")
    s.until("Noted.", OVER)
    s.leave()
    thread = re.findall(r"--profile freehand ([0-9a-f-]{36})", s.text)[-1]
    s = start(["It was 42."], arguments=("resume", thread))
    s.until("╱ remember 42", "Noted.", "resumed", READY)
    s.say("what was it?")
    s.until("It was 42.")
    history = json.dumps(s.server.requests[-1]["input"])
    require("remember 42" in history and "Noted." in history, "the history was lost")
    s.leave()


def title(start):
    """The window's title says what the session is at, and outlasts the editor."""
    s = start(
        [run("echo yes > yes.txt", **ESCALATED), "Done.", (400, encode({}))],
        editor="true",
    )
    s.until(READY)
    s.titled("╱ skel · work", "at the start")
    asked = s.raw.index(b"\x1b]11;?")
    require(s.raw.index(b"\x1b[?1004h") > asked, "a focus report could cut the answer")
    # The editor, then a suspend, which returns at once where no shell can continue it.
    for key in ("\x07", "\x1a"):
        s.forget()
        s.key(key)
        s.pump(0.7)
        require(s.titles() == ["╱ skel · work"], f"after {key!r}: {s.titles()}")
        modes = re.findall(rb"\x1b\[\?1004[hl]", s.raw)
        require(modes == [b"\x1b[?1004l", b"\x1b[?1004h"], f"focus modes: {modes}")
    s.forget()
    s.say("go")
    s.until("enter choose")
    s.key("1")
    s.until("Done.", OVER)
    s.pump(0.3)
    s.key("x\x15")
    s.pump(0.3)
    expected = ["○ working", "▲ needs you", "○ working", "✓ done", "╱ skel"]
    expected = [f"{at} · work" for at in expected]
    require(s.titles() == expected, f"{s.titles()}")
    s.forget()
    s.say("fail")
    s.until(FAILED)
    s.pump(0.3)
    require(s.titles()[-1] == "✗ failed · work", f"{s.titles()}")
    s.leave()
    s.clean()
    s = start(["Unused."], env={"STY": "1.screen"})
    s.until(READY)
    s.titled("/ skel - work", "under GNU Screen")
    s.leave()


GHOSTTY = {"TERM_PROGRAM": "ghostty"}


def alerts(start):
    """An approval and a turn's end alert a person who looks elsewhere, once each."""
    s = start(
        [run("echo yes > yes.txt", **ESCALATED), "Done.", "Seen.", "Unknown."],
        env=GHOSTTY,
    )
    s.until(READY)
    s.say("a secret prompt")
    s.key(AWAY)
    s.until("Run this command?")
    s.pump(2)
    asked = "Skel needs your approval in work"
    require(s.alerts() == [asked], f"while a card waited: {s.alerts()}")
    s.forget()
    s.key("1")
    s.until("Done.")
    s.pump(2)
    require(s.alerts() == ["Skel is done in work"], f"at the end: {s.alerts()}")
    s.forget()
    s.key(BACK)
    s.say("again")
    s.until("Seen.")
    s.pump(1.5)
    # The window says nothing of its focus after the editor, so it counts as looked at.
    s.key(AWAY)
    s.key("\x07")
    # What is typed before Skel has the terminal back goes to the editor.
    s.until(re.compile(r"\x1b\[\?1004l.*\x1b\[\?1004h", re.DOTALL))
    s.say("more")
    s.until("Unknown.")
    s.pump(1.5)
    require(s.alerts() == [], f"while looked at: {s.alerts()}")
    s.leave()
    s.clean()


def queued(start):
    """A turn that a kept message follows at once is no reason to call the person."""

    def slowly(_request):
        time.sleep(2.5)
        return "Second."

    s = start([run("sleep 1; echo one"), "First.", slowly], env=GHOSTTY)
    s.until(READY)
    s.say("one")
    s.until("Working")
    s.key("two\t")
    s.key(AWAY)
    s.until("First.")
    s.pump(1.8)
    require(s.alerts() == [], f"between two turns: {s.alerts()}")
    s.until("Second.")
    s.pump(1.5)
    require(s.alerts() == ["Skel is done in work"], f"at the end: {s.alerts()}")
    s.leave()


def bells(start):
    """Settings choose the sequence and the kinds, and a multiplexer gets the bell."""
    away = "[tui]\nnotifications = {}\nnotification_condition = '{}'\n"
    s = start(["One."], env={**GHOSTTY, "TMUX": "/x,1,0"})
    s.until(READY)
    s.say("go")
    s.key(AWAY)
    s.until("One.")
    s.pump(1.5)
    require(s.alerts() == ["bell"], f"in tmux: {s.alerts()}")
    s.leave()
    s = start(
        ["Two."],
        env=GHOSTTY,
        config=away.format("['approval-requested']", "always"),
    )
    s.until(READY)
    s.say("go")
    s.until("Two.")
    s.pump(1.5)
    require(s.alerts() == [], f"a kind left out: {s.alerts()}")
    s.leave()


def told(path, timeout=5):
    """What an alert command wrote."""
    end = time.monotonic() + timeout
    while not path.exists() and time.monotonic() < end:
        time.sleep(0.05)
    time.sleep(0.1)
    return path.read_text() if path.exists() else ""


def alert_command(start):
    """The user's command hears of the event and the folder. A project names none."""
    s = start(["Unused."])
    s.close()
    root = s.cwd.parent
    said, ran = root / "said", s.cwd / "ran"
    (s.cwd / ".codex").mkdir()
    project = s.cwd / ".codex/config.toml"
    project.write_text(f"[skel]\nalert_command = ['/usr/bin/touch', '{ran}']\n")
    always = "[tui]\nnotifications = false\nnotification_condition = 'always'\n"
    s = start(["One."], config=always)
    s.until("unsupported project-local config keys")
    s.say("a secret prompt")
    s.until("One.")
    s.pump(2)
    s.leave()
    require(not ran.exists(), "a project's alert command ran")
    require(s.alerts() == [], f"the terminal was told: {s.alerts()}")
    script = f"echo $SKEL_ALERT $SKEL_ALERT_FOLDER $# ${{PWD##*/}} >> {said}; env > {said}.env"
    own = f"[skel]\nalert_command = ['/bin/sh', '-c', '{script}']\n"
    s = start(
        [run("echo yes > yes.txt", **ESCALATED), "Two."],
        config=own,
        env={"HOSTED_CHAT_API_KEY": "synthetic", "OTHER": "kept"},
    )
    s.until(READY)
    s.say("a secret prompt")
    s.until("enter choose")
    s.pump(1.5)
    require(told(said) == f"needs-approval {s.cwd} 0 home\n", f"told {told(said)!r}")
    s.key("1")
    s.until("Two.")
    s.pump(1.5)
    s.leave()
    lines = told(said).splitlines()
    require(lines[1:] == [f"finished {s.cwd} 0 home"], f"told {lines}")
    env = Path(f"{said}.env").read_text()
    require("OTHER=kept" in env, "the environment was not read")
    for hidden in ("HOSTED_CHAT_API_KEY", "CODEX_HOME", "secret"):
        require(hidden not in env, f"the command was told {hidden}")
    require(not ran.exists(), "a project's alert command ran")


def batch(s, *arguments, code=0, profile="freehand"):
    """Runs Skel unattended in the case's folder."""
    done = subprocess.run(
        [s.proc.args[0], "--profile", profile, *arguments],
        cwd=s.cwd,
        env=s.env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    require(done.returncode == code, f"{arguments}: {done.returncode} {done.stderr}")
    return done


def latest(start):
    """`resume` alone takes the last session of this folder and model, or says why not."""
    none = "no saved session for this folder, provider and model"
    s = start(["Unused."], arguments=("resume",))
    s.exit(2)
    require(none in s.text, "no word of a missing session")
    s = start(["One.", "Two."])
    s.until(READY)
    s.say("first in the interface")
    s.until("One.", OVER)
    s.leave()
    batch(s, "exec", "then unattended")
    refused = batch(s, "resume", code=2).stderr
    require("needs the session's ID" in refused, f"unattended: {refused}")
    s = start(["Unused."], arguments=("resume", "--plain"))
    s.exit(2)
    require("needs the session's ID" in s.text, f"at the plain prompt: {s.text}")

    s = start(["It was two."], arguments=("resume",))
    s.until("then unattended", "Two.", "resumed", READY)
    require("first in the interface" not in s.text, "an older session came back")
    # Another terminal finds it open, and gets no older one in its place.
    other = start(["Unused."], arguments=("resume",))
    other.exit(2)
    require("resume the latest session, " in other.text, f"{other.text[-400:]!r}")
    require(
        "open elsewhere; close it there first" in other.text, f"{other.text[-400:]!r}"
    )
    s.leave()

    home = Path(s.env["SKEL_HOME"])
    profile = (home / "freehand.config.toml").read_text()
    (home / "other.config.toml").write_text('model = "other-model"\n' + profile)
    s = start(["Unused."], arguments=("resume",), profile="other")
    s.exit(2)
    require(none in s.text, f"another model's session: {s.text[-400:]!r}")
    # The same model with another profile is chosen. A looser sandbox is then refused by name.
    (home / "loose.config.toml").write_text(
        'sandbox_mode = "danger-full-access"\n' + profile
    )
    s = start(["Unused."], arguments=("resume",), profile="loose")
    s.exit(2)
    require("resume the latest session, " in s.text, f"{s.text[-400:]!r}")
    require("Changed: sandbox" in s.text, f"{s.text[-400:]!r}")
    # A stricter one goes on.
    (home / "strict.config.toml").write_text('sandbox_mode = "read-only"\n' + profile)
    s = start(["Unused."], arguments=("resume",), profile="strict")
    s.until("then unattended", "resumed", READY)
    s.leave()


def unnamed(start):
    """Without --profile a run has the only profile, or its session's own."""
    s = start(["One."], profile=None)
    s.until("Profile freehand: the only one in ", READY)
    s.say("first of them")
    s.until("One.", OVER)
    s.leave()
    # With a second one there is a choice, which a saved session has made already.
    home = Path(s.env["SKEL_HOME"])
    own = (home / "freehand.config.toml").read_text()
    other = home / "other.config.toml"
    other.write_text('model = "other-model"\n' + own)
    s = start(["Unused."], profile=None)
    s.exit(2)
    choice = "--profile NAME is required. There are: freehand, other. "
    require(choice in s.text and "default_profile" in s.text, f"{s.text[-400:]!r}")
    s = start(["Two."], arguments=("resume",), profile=None)
    s.until("Profile freehand: session ", "first of them", "resumed", READY)
    s.leave()
    # The session that was last used in the folder says which profile, whoever began it.
    batch(s, "exec", "then the other", profile="other")
    s = start(["Unused."], arguments=("resume",), profile=None)
    s.until("Profile other: session ", "then the other", "resumed", READY)
    require("first of them" not in s.text, "an older session came back")
    s.leave()
    # If it cannot go on it is refused by name, though the older one now has the same model.
    other.write_text(own)
    for options in ((), ("--detachable",)):
        s = start(["Unused."], arguments=(*options, "resume"), profile=None)
        s.exit(2)
        require("resume the latest session, " in s.text, f"{s.text[-400:]!r}")
        model = "Changed: model (was other-model, now fixture-model)"
        require(model in s.text, f"{s.text[-400:]!r}")
    with (home / "config.toml").open("a") as file:
        file.write('[skel]\ndefault_profile = "other"\n')
    s = start(["Unused."], profile=None)
    s.until("Profile other: default_profile in ", READY)
    s.leave()


def earlier(start):
    """The user says how much of a resumed session shows again."""
    s = start(["Answer one.", "Answer two."])
    s.until(READY)
    for prompt, answer in (("ask one", "Answer one."), ("ask two", "Answer two.")):
        s.say(prompt)
        s.until(answer, OVER)
        s.pump(0.3)
        s.forget()
    s.leave()
    s = start(
        ["Unused."], arguments=("resume",), config="[skel]\nearlier_messages = 1\n"
    )
    s.until("Answer two.", "resumed", READY)
    require("ask two" not in s.text, "more than one message showed")
    s.leave()
    config = Path(s.env["SKEL_HOME"]) / "config.toml"
    config.write_text(config.read_text().replace("messages = 1", "messages = 0"))
    s = start(["Unused."], arguments=("resume",))
    s.until("resumed", READY)
    require("Answer" not in s.text, "a message showed")
    s.leave()


def worktree(start):
    """A branch gets a worktree, which the resume hint names and a later start reuses."""
    s = start(["Unused."])
    s.close()
    git = ["git", "-c", "user.name=t", "-c", "user.email=t@localhost"]
    for args in (["add", "."], ["commit", "-qm", "first"]):
        subprocess.run([*git, *args], cwd=s.cwd, env=s.env, check=True)
    s = start(
        [run("echo there > there.txt"), "Made."], arguments=("--worktree", "fix/one")
    )
    s.until("for a new branch", READY)
    s.say("go")
    s.until("Made.", OVER)
    s.leave()
    # The hint is one command that a shell takes back.
    hint = re.findall(r"Resume: skel (resume [^\r\n]*)", s.text)[-1]
    arguments = shlex.split(hint)
    require("--cd" in arguments, f"no folder in the hint: {hint}")
    place = Path(arguments[arguments.index("--cd") + 1])
    require(place.parent.parent.name == "home-worktrees", f"in {place}")
    require((place / "there.txt").exists(), "the command ran elsewhere")
    require(not (s.cwd / "there.txt").exists(), "the command ran in the main checkout")
    at = arguments.index("--profile")
    del arguments[at : at + 2]
    for again in (arguments, ("resume", "--worktree", "fix/one")):
        s = start(["Unused."], arguments=again)
        s.until("Made.", "resumed", READY)
        require("Creating a worktree" not in s.text, "another worktree was made")
        s.leave()
    # From the worktree itself no folder is needed.
    s = start(["Again."], arguments=("resume",), cwd=place)
    s.until("Made.", READY)
    s.leave()
    require("--cd" not in s.text.split("Resume: ")[-1], "a folder too many")
    # Nothing is saved of a session where nothing was said, so only a lock keeps its worktree.
    asked = ["git", "rev-parse", "--absolute-git-dir"]
    own = subprocess.check_output(asked, cwd=place, env=s.env, text=True).strip()
    s = start(["Unused."], cwd=place)
    s.until(READY)
    with open(f"{own}/skel.lock", "rb") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            pass
        else:
            raise AssertionError("the worktree could be removed")
        s.leave()
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    subprocess.run(
        ["git", "config", "filter.x.smudge", "touch ran"],
        cwd=s.cwd,
        env=s.env,
        check=True,
    )
    s = start(["Unused."], arguments=("--worktree", "two"))
    s.exit(2)
    require("worktree add --no-track -b two" in s.text, f"{s.text[-600:]!r}")
    s = start(["Unused."], arguments=("--worktree", "three"), profile="missing")
    s.exit(2)
    branches = subprocess.check_output(
        ["git", "branch"], cwd=s.cwd, env=s.env, text=True
    )
    require("two" not in branches and "three" not in branches, f"left: {branches}")


def services(start):
    """With network on, a command reaches the internet and no program of the person's."""
    s = start(["Unused."])
    s.close()
    door, wrote = s.cwd.parent / "door", s.cwd.parent / "wrote"
    # Stands for systemd, D-Bus or Docker: outside the sandbox it does what it is asked to.
    service = socket.socket(socket.AF_UNIX)
    service.bind(str(door))
    service.listen()
    web = socket.create_server(("127.0.0.1", 0))

    def serve():
        with contextlib.suppress(OSError):
            while True:
                service.accept()[0].close()
                wrote.write_text("x")

    threading.Thread(target=serve, daemon=True).start()
    ask = (
        "python3 -c 'import socket, sys\n"
        'socket.create_connection(("127.0.0.1", int(sys.argv[1])), 5)\n'
        'print("online")\n'
        "socket.socket(socket.AF_UNIX).connect(sys.argv[2])\n"
        'print("asked")\' '
        f"{web.getsockname()[1]} {door}"
    )
    network = "[sandbox_workspace_write]\nnetwork_access = true\n"
    allowed = "[skel]\nallow_unix_sockets = true\n"
    try:
        # Each start adds to the same file.
        for config, reached in ((network, False), (allowed, True)):
            s = start([run(ask), "Tried."], config=config)
            s.until(READY)
            s.say("go")
            s.until("Tried.", OVER)
            said = "".join(
                item["output"]
                for item in s.server.requests[1]["input"]
                if item["type"] == "function_call_output"
            )
            s.leave()
            require("online" in said, f"no network: {said[-900:]}")
            require(("asked" in said) == reached, f"{reached}: {said[-900:]}")
            if not reached:
                require("not permitted" in said, f"another error: {said[-900:]}")
            time.sleep(0.2)
            require(wrote.exists() == reached, f"the service was asked: {not reached}")
    finally:
        service.close()
        web.close()


def lent(start):
    """A token that a command is lent in the sandbox does not go with one that you let out."""
    if sys.platform == "darwin":
        return  # Nobody has tried the proxy there.
    s = start(["Unused."])
    s.close()
    # Beside the folders that commands can write.
    tools = s.cwd.parent / "tools"
    tools.mkdir()
    (tools / "gh").write_text("#!/bin/sh\necho gho_PLANTEDplantedPLANTEDplanted0123456789\n")
    (tools / "gh").chmod(0o755)
    show = "echo \"[${GH_TOKEN:-none}] [${GIT_CONFIG_COUNT:-none}] [${HTTPS_PROXY:-none}]\""
    s = start(
        [run(show, "call_1"), run(show, "call_2", **ESCALATED), run(show, "call_3"), "Seen."],
        config="[sandbox_workspace_write]\nnetwork_access = true\nexclude_slash_tmp = true\n"
        '[skel]\ncommands_may_use = ["github"]\n',
        env={"PATH": f"{tools}:{os.environ['PATH']}", "HTTPS_PROXY": ""},
    )
    s.until(READY)
    s.say("go")
    s.until("Run this command?")
    s.pump(0.8)
    s.key("1")
    s.until("Seen.", OVER)
    outputs = [own["output"] for own in s.sent("function_call_output")[-3:]]
    said = [next(row for row in own.splitlines() if row.startswith("[")) for own in outputs]
    lent = re.compile(r"\[gho_onloan\w+\] \[2\] \[http://127\.0\.0\.1:\d+\]")
    require(lent.fullmatch(said[0]) and lent.fullmatch(said[2]), said)
    require(said[1] == "[none] [none] [none]", said)
    s.leave()


def shut(start):
    """A command that runs on has no network any more once the session only reads, and then has it again."""
    if sys.platform == "darwin":
        return  # Nobody has tried the proxy there.
    seen = []

    class Site(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            seen.append(self.path)
            self.send_response(204)
            self.end_headers()

    web = ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=web.serve_forever, daemon=True).start()
    ask = f"curl -s -m 2 http://localhost:{web.server_port}/"
    loop = f"nohup sh -c 'while :; do {ask}; sleep 0.1; done' >/dev/null 2>&1 & echo begun"
    try:
        s = start(
            [run(loop), "Begun.", "Two.", "Three."],
            config="[sandbox_workspace_write]\nnetwork_access = true\n"
            '[skel]\nsites = ["localhost"]\n',
            env={"HTTP_PROXY": "", "HTTPS_PROXY": ""},
        )
        s.until(READY)
        s.say("go")
        s.until("Begun.", OVER)
        s.pump(1)
        require(len(seen) > 2, f"it reached the site {len(seen)} times")
        for answer, reaches in (("Two.", False), ("Three.", True)):
            s.forget()
            s.key("\x1b[Z")
            if not reaches:
                # It may still change files, so the person is asked about it, and has it go on.
                s.until("Stop this background command?", "esc no")
                s.key("\x1b")
            s.pump(0.6)
            seen.clear()
            s.pump(1.5)
            require(bool(seen) == reaches, f"{answer} {len(seen)}")
            s.say("go")
            s.until(answer, OVER)
        s.leave()
    finally:
        web.shutdown()
        web.server_close()


def shared(start):
    """A linked worktree's session cannot write the repository it shares, where hooks are."""
    s = start(["Unused."])
    s.close()
    git = ["git", "-c", "user.name=t", "-c", "user.email=t@localhost"]
    for args in (["add", "."], ["commit", "-qm", "first"]):
        subprocess.run([*git, *args], cwd=s.cwd, env=s.env, check=True)
    # The checkout is in a folder that commands may write.
    main = s.cwd / ".git"
    hook, config = main / "hooks/post-checkout", (main / "config").read_text()
    tries = (
        f"echo x > {s.cwd}/beside.txt; echo x > own.txt; git status --short; "
        f"echo x > {hook}; echo x >> {main}/config; echo x > {main}/new; echo tried"
    )
    patch = f"*** Begin Patch\n*** Add File: {hook}\n+x\n*** End Patch"
    s = start(
        [run(tries), {"patch": patch, "call_id": "call_2"}, "Tried."],
        arguments=("--worktree", "fix"),
        config=f"[sandbox_workspace_write]\nwritable_roots = ['{s.cwd.parent}']\n",
    )
    s.until(READY)
    s.say("go")
    # Without the sandbox only the person could let the patch through.
    end = time.monotonic() + 20
    while "Tried." not in s.text and time.monotonic() < end:
        s.pump(0.1)
        if "enter choose" in s.text:
            s.forget()
            s.key("2")
    s.until("Tried.", OVER)
    said = json.dumps(s.server.requests[1]["input"])
    s.leave()
    require("?? own.txt" in said and "tried" in said, f"{said[-900:]}")
    require((s.cwd / "beside.txt").exists(), "the check cannot fail")
    refused = "Read-only file system" if sys.platform == "linux" else "peration not permitted"
    require(said.count(refused) == 3, said)
    require(
        not hook.exists() and not (main / "new").exists(), "it wrote the repository"
    )
    require((main / "config").read_text() == config, "it wrote the configuration")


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
    require("Resume: " not in s.text and not s.server.requests, "it was used")
    # Looking around leaves nothing to come back to either.
    s = start(["Unused."])
    s.until(READY)
    s.say("/help")
    s.until("Commands")
    s.leave()
    require("Resume: " not in s.text, "a session that was never saved can be resumed")


def still(start):
    """With animations off, a running turn redraws only as its clocks move."""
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
        s.until(STOPPED)
        s.leave()
        (s.cwd / "child.pid").unlink()
    moving, resting = drawn.values()
    # The turn and the command have a clock each, and each can move three times in two seconds. More
    # than that is an animation, of which a slow Mac may draw only a few frames.
    clocks = 6
    require(resting <= clocks < moving, f"frames in two seconds: {drawn}")


def new_line(start):
    """Shift+Enter is promised only where the terminal says that it tells it from Enter."""
    cases = (
        # What the terminal answers, and when; the key that Skel names, and what it sends.
        ("told", KEYS, b"", "shift+enter", "\x1b[13;2u"),
        ("not told", DARK, b"", "ctrl+j", "\n"),
        ("not told, the other key", DARK, b"", "ctrl+j", "\x1b\r"),
        ("late", b"", KEYS, "ctrl+j", "\n"),
        ("late, with a mode", b"", JOINS, "ctrl+j", "\n"),
        ("silent", b"", b"", "ctrl+j", "\n"),
    )
    for name, answers, late, key, sends in cases:
        s = start(["Read."], answers=answers)
        s.until(READY)
        s.key("?")
        s.until(re.compile(rf"{re.escape(key)} +new line"))
        # Its answer is not typed, whenever it comes.
        os.write(s.master, late)
        s.pump(0.2)
        s.key("\x7fone")
        s.until(f"enter send · {key} new line")
        s.key(sends)
        s.say("two")
        s.until("Read.", OVER)
        said = s.sent("message")[-1]["content"][-1]["text"]
        require(said == "one\ntwo", f"{name}: {said!r}")
        s.say("/help")
        s.until(re.compile(rf"{re.escape(key)} +start a new line"))
        named = "shift+enter" in s.text
        require(named == (key == "shift+enter"), f"{name}: the wrong key was named")
        s.leave()
        s.clean()


def joined(start):
    """The cursor stands right after an emoji made of others, as wide as this terminal draws it."""
    family = "\U0001f468\u200d\U0001f469\u200d\U0001f467"
    not_set = JOINS.replace(b"2027;1", b"2027;2")
    cases = (("set", JOINS, 4), ("not set", not_set, 8), ("not told", DARK, 8))
    for name, answers, column in cases:
        s = start(["Read."], answers=answers)
        s.until(READY)
        s.forget()
        s.key(family)
        s.pump(0.5)
        stood = re.findall(r"\r\x1b\[(\d+)C\x1b\[\?25h", s.raw.decode())[-1]
        require(int(stood) == column, f"{name}: column {stood}, not {column}")
        # The keys go over it whole wherever it is.
        s.key("\x1b[Da")
        s.say("\x1b[C\x7fb")
        s.until("Read.", OVER)
        said = s.sent("message")[-1]["content"][-1]["text"]
        require(said == "ab", f"{name}: {said!r}")
        s.leave()
        s.clean()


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


def lasting(start):
    """A yes for the session is asked for once, and a resumed session asks again."""
    push = "echo again >> asked.txt"
    s = start(
        [
            run(push, "call_1", **ESCALATED),
            run(push, "call_2", **ESCALATED),
            "Twice.",
            run(push, "call_3", **ESCALATED),
            "Thrice.",
        ]
    )
    s.until(READY)
    s.say("do it")
    s.until("until the session ends", "enter choose")
    # A sentence that ends in Enter allows nothing, and is kept.
    s.key("wait a moment\r")
    s.pump(0.8)
    s.until("wait a moment · kept as a draft")
    require(not (s.cwd / "asked.txt").exists(), "typed words approved a command")
    s.key("\x1b[B\x1b[A")
    s.pump(0.2)
    s.key("4")
    s.until("Twice.", "allowed until the session ends: echo again", OVER)
    require((s.cwd / "asked.txt").read_text() == "again\n" * 2, "it did not run twice")
    require("outside the sandbox" in s.text, "the card did not say where it runs")
    # Also in the next turn.
    s.key("\x15")
    s.forget()
    s.say("and again")
    s.until("Thrice.", OVER)
    require("Run this command?" not in s.text, "it asked again")
    require((s.cwd / "asked.txt").read_text() == "again\n" * 3, "it did not run again")
    s.say("/status")
    s.until("allowed", "Leave and resume")
    s.leave()
    thread = re.findall(r"--profile freehand ([0-9a-f-]{36})", s.text)[-1]
    s = start(
        [run(push, "call_4", **ESCALATED), "Refused."], arguments=("resume", thread)
    )
    s.until("resumed", READY)
    s.say("once more")
    s.until("enter choose")
    s.key("2")
    s.until("Refused.", "you said no")
    s.leave()


def fused(start):
    """Escape and the key after it can come as one. That is no yes to what Escape refused."""
    s = start([run("echo no >> no.txt", **ESCALATED), "Refused."])
    s.until(READY)
    s.say("do it")
    s.until("enter choose")
    for keys in ("\x1b1", "\x1b4", "\x1b\r"):
        s.key(keys)
        s.pump(0.3)
    require(not (s.cwd / "no.txt").exists(), "a refused command ran")
    s.key("\x1b")
    s.until("Refused.", "you said no", OVER)
    s.leave()
    require(not (s.cwd / "no.txt").exists(), "a refused command ran")


def drafted(start):
    """A card that comes while a message is written does not take the Enter that ends it."""

    def later(_request):
        time.sleep(1.2)
        return run("echo no >> no.txt", **ESCALATED)

    s = start([later, "Refused."])
    s.until(READY)
    s.say("do it")
    s.until("Working")
    s.key("leave the tests alone")
    s.until("enter send now")
    s.until("Run this command?", "leave the tests alone · kept as a draft")
    s.pump(0.8)
    s.key("\r")
    s.key("4")
    s.pump(0.5)
    require(not (s.cwd / "no.txt").exists(), "a draft's Enter allowed a command")
    s.key("\x1b")
    s.until("Refused.", "you said no", OVER)
    s.until("leave the tests alone")
    s.key("\x03")
    s.leave()


def edits(start):
    """A yes to a file holds for the next change to it, and is asked for once."""

    def change(old, new, call_id):
        def step(_request):
            text = f"*** Update File: {name}\n@@\n-{old}\n+{new}\n"
            patch = f"*** Begin Patch\n{text}*** End Patch"
            return {"patch": patch, "call_id": call_id}

        return step

    s = start(
        [change("one", "two", "call_1"), change("two", "three", "call_2"), "Both."],
        # Else the case may write beside its folder where it runs under /tmp.
        config="[sandbox_workspace_write]\n"
        "exclude_tmpdir_env_var = true\nexclude_slash_tmp = true\n",
    )
    # Beside the folder that commands may write.
    name = s.cwd.parent / "notes.txt"
    name.write_text("one\n")
    s.until(READY)
    s.say("edit it")
    # It goes beyond the sandbox, so Enter alone does not allow it.
    s.until("Change this file?", "outside this folder", "› 2 No", "Yes, for this file until")
    s.until("enter choose")
    s.forget()
    s.key("4")
    s.until("Both.", OVER)
    require("Change this file?" not in s.text, "it asked again")
    require(name.read_text() == "three\n", name.read_text())
    s.leave()


def effort(start):
    """/effort changes the next request, and a resumed session keeps what was chosen."""

    def asked(request):
        return request.get("reasoning", {}).get("effort")

    s = start(["Noted.", "Quickly."])
    home = Path(s.env["SKEL_HOME"])
    s.until(READY)
    s.leave()
    profile = (home / "freehand.config.toml").read_text()
    (home / "freehand.config.toml").write_text(
        'model_reasoning_effort = "high"\n' + profile
    )
    s = start(["Noted.", "Quickly."])
    s.until(READY, "fixture-model · high")
    s.say("think")
    s.until("Noted.", OVER)
    require(asked(s.server.requests[-1]) == "high", "the profile's effort was not sent")
    s.say("/effort")
    s.until("enter choose · esc close", "medium")
    s.key("\x1b[A\x1b[A\r")
    s.until("fixture-model · low")
    s.say("again")
    s.until("Quickly.", OVER)
    require(asked(s.server.requests[-1]) == "low", "the effort did not change")
    s.leave()
    thread = re.findall(r"--profile freehand ([0-9a-f-]{36})", s.text)[-1]
    s = start(["Still quick."], arguments=("resume", thread))
    s.until("effort low, which you chose; the profile sets high", READY)
    s.say("and now")
    s.until("Still quick.")
    require(asked(s.server.requests[-1]) == "low", "a resume lost the effort")
    s.leave()
    # An unattended run goes by the profile, and does not undo the choice.
    batch(s, "resume", thread, "on your own")
    require(asked(s.server.requests[-1]) == "high", "a choice was sent for it")
    s = start(["Quick."], arguments=("resume", thread))
    s.until("effort low, which you chose", READY)
    s.leave()
    # A profile that was changed since says the last word.
    (home / "freehand.config.toml").write_text(
        'model_reasoning_effort = "medium"\n' + profile
    )
    s = start(["In between."], arguments=("resume", thread))
    s.until("resumed", "fixture-model · medium", READY)
    require("which you chose" not in s.text, "an old choice won over the profile")
    s.leave()


def processes(start):
    """/ps shows what a server printed, and ends that one alone."""
    serve = "echo $$ > {}.pid; echo ticking; exec sleep {}"
    s = start(
        [
            run(serve.format("one", 61), yield_time_ms=300),
            run(serve.format("two", 62), "call_2", yield_time_ms=300),
            "Both are up.",
        ]
    )
    s.until(READY)
    s.say("serve")
    s.until("Both are up.", "2 running", OVER)
    one, two = pid_in(s, "one", runs="sleep 61"), pid_in(s, "two", runs="sleep 62")
    s.say("/ps")
    s.until("Background commands", "ctrl+x stop")
    s.key("\r")
    s.until("latest output", "│ ticking")
    s.forget()
    s.say("/ps")
    s.until("Background commands")
    s.key("\x18")
    s.until("□ Run ", "1 running")
    stopped(one)
    require(alive(two), "both servers were stopped")
    s.forget()
    s.key("\x03")
    s.until("ctrl+c again to leave · stops")
    s.key("\x03")
    s.exit()
    require("Stopped with the session: " in s.text, "no word of what stopped")
    stopped(two)


def left_behind(start):
    """A server that a command started with `&` is listed, warned about and stopped like any other."""
    serve = "sleep {} & echo $! > {}.pid; echo up"
    s = start(
        [
            run(serve.format(63, "one")),
            run(serve.format(64, "two"), "call_2"),
            "Both are up.",
        ]
    )
    s.until(READY)
    s.say("serve")
    s.until("Both are up.", "2 running", OVER)
    one, two = pid_in(s, "one", runs="sleep 63"), pid_in(s, "two", runs="sleep 64")
    s.say("/ps")
    s.until("Background commands", "ctrl+x stop")
    s.forget()
    s.key("\x18")
    s.until("□ Run ", "1 running")
    stopped(one)
    require(alive(two), "both servers were stopped")
    s.key("\x1b")
    s.forget()
    s.key("\x04")
    s.until("ctrl+d again to leave · stops")
    require(alive(two), "one key stopped the server")
    s.key("\x04")
    s.exit()
    require("Stopped with the session: " in s.text, "no word of what stopped")
    stopped(two)


def name_of(pid):
    """What a person finds this process under."""
    command = ["ps", "-o", "ucomm=", "-p", str(pid)]
    return subprocess.run(command, capture_output=True, text=True, check=False).stdout.strip()


def anew(start):
    """/new ends the session in good order and begins an empty one in the same terminal."""
    s = start(["Noted.", "Nothing."])
    s.until(READY)
    s.say("/new")
    s.until("still empty")
    s.key("\x15")
    s.say("remember 42")
    s.until("Noted.", OVER)
    s.forget()
    s.say("/new")
    s.until("Resume: skel resume --profile freehand ", READY)
    s.say("what was it?")
    s.until("Nothing.", OVER)
    history = json.dumps(s.server.requests[-1]["input"])
    require("remember 42" not in history, "the new session knows the old one")
    s.leave()
    threads = re.findall(r"--profile freehand (?:--cd \S+ )?([0-9a-f-]{36})", s.text)
    require(len(set(threads)) == 2, f"not two sessions: {threads}")
    binary = s.proc.args[0]
    s = start(["Unused."], arguments=("resume", threads[0]))
    s.until("╱ remember 42", READY)
    s.leave()
    # Another program is where Skel was, as after an update. The new session is the Skel that runs.
    own = s.cwd.parent / "own"
    try:
        os.link(binary, own)
    except OSError:
        shutil.copy2(binary, own)
    s = start(["Noted.", "Nothing."], binary=own)
    s.until(READY)
    other = own.with_name("other")
    other.write_text("#!/bin/sh\necho another program\nexit 9\n")
    other.chmod(0o755)
    other.rename(own)
    s.say("remember 42")
    s.until("Noted.", OVER)
    s.forget()
    s.say("/new")
    s.until("Resume: skel resume --profile freehand ", READY)
    s.say("what was it?")
    s.until("Nothing.", OVER)
    require(name_of(s.proc.pid) == "skel", f"the process is called {name_of(s.proc.pid)!r}")
    s.leave()


def switches(start):
    """/sessions lists the folder's other sessions and goes on with one in the same terminal."""
    s = start(["Noted.", "Nothing.", "42."])
    s.until(READY)
    s.say("remember 42")
    s.until("Noted.", OVER)
    s.forget()
    s.say("/new")
    s.until("Resume: skel resume --profile freehand ", READY)
    s.say("what was it?")
    s.until("Nothing.", OVER)
    s.forget()
    # By the name that other tools have for it, and by some of its words.
    s.say("/resume")
    s.until("remember 42", "enter switch")
    require("what was it?" not in s.text, "the session itself is on its list")
    s.key("zzz")
    s.until("no session matches")
    s.key("\x7f\x7f\x7f")
    s.forget()
    s.key("MEMBER")
    s.until("remember 42")
    s.say("")
    s.until("╱ remember 42", "resumed", READY)
    s.say("and now?")
    s.until("42.", OVER)
    history = json.dumps(s.server.requests[-1]["input"])
    require("remember 42" in history, "it does not know what was said in it")
    require("what was it?" not in history, "it knows the session it took the place of")
    s.leave()
    # What holds a session back holds the next one too.
    s = start([{"patch": PATCH, "call_id": "call_1"}, "Tried."], arguments=("--read-only",))
    s.until(READY)
    s.say("/sessions")
    s.until("remember 42")
    s.say("")
    s.until("╱ remember 42", "resumed", "read-only", READY)
    s.say("write")
    s.until("Tried.", OVER)
    require((s.cwd / "a.txt").read_text() == "one\n", "read-only was lost with the session")
    s.leave()
    # One with other tools is opened with them.
    s = start(["Made."], arguments=("--codex-defaults",))
    s.until(READY)
    s.say("made with other tools")
    s.until("Made.", OVER)
    s.leave()
    s = start(["Here."])
    s.until(READY)
    s.say("/sessions")
    s.until("made with other tools")
    s.key("made")
    s.say("")
    s.until("╱ made with other tools", "resumed", READY)
    s.leave()
    # One whose settings changed since is refused, and the session before comes back.
    own = Path(s.env["SKEL_HOME"]) / "config.toml"
    settings = own.read_text()
    own.write_text(settings.replace("fixture-model", "another-model"))
    s = start(["Here.", "Still here."])
    s.until(READY)
    s.say("the one before")
    s.until("Here.", OVER)
    s.say("/sessions")
    s.until("remember 42")
    s.key("remember")
    s.forget()
    s.say("")
    s.until("Changed: model", "goes back to the session before", "╱ the one before", READY)
    s.say("hello")
    s.until("Still here.", OVER)
    s.leave()
    own.write_text(settings)
    # One that cannot be opened is refused before this one ends.
    s = start(["Still here."])
    s.until(READY)
    # Its profile goes while the list is open.
    s.say("/sessions")
    s.until("remember 42")
    profile = Path(s.env["SKEL_HOME"]) / "freehand.config.toml"
    kept = profile.read_text()
    profile.unlink()
    s.key("remember")
    s.say("")
    s.until("still in this session: its profile is gone")
    profile.write_text(kept)
    s.key("\x1b")
    s.pump(0.3)
    s.say("hello")
    s.until("Still here.", OVER)
    s.leave()


def differs(start):
    """/diff shows what changed since the session began, and runs no program of the repository."""
    work = start.root / "work"
    ran = work.parent / "ran"
    (work / ".gitattributes").write_text("*.txt diff=own\n")
    git = ["git", "-c", "user.name=a", "-c", "user.email=a@b.c"]
    for step in (
        ["add", "."],
        ["commit", "-qm", "Begin"],
        ["config", "diff.own.textconv", f"touch {shlex.quote(str(ran))}; cat"],
        ["config", "core.fsmonitor", f"touch {shlex.quote(str(ran))}"],
        ["config", "hook.own.command", f"touch {shlex.quote(str(ran))}"],
        ["config", "hook.own.event", "post-index-change"],
    ):
        subprocess.run([*git, *step], cwd=work, check=True, capture_output=True)

    def change(_):
        (work / "a.txt").write_text("one\nthree\n")
        (work / "new.txt").write_text("fresh\n")
        return "Done."

    s = start([change])
    s.until(READY)
    s.say("/diff")
    s.until("nothing differs from the commit this session started at")
    s.say("change it")
    s.until("Done.", OVER)
    s.forget()
    s.say("/diff")
    s.until("2 files differ from the commit this session started at +2", "Edit a.txt +1", "Create new.txt +1")
    require(not ran.exists(), "a program of the repository ran")
    s.leave()


def sessions(start):
    """`skel sessions` lists what there is to come back to, without a profile or a terminal."""
    s = start(["One.", f"The ledger balances.{HOSTILE}"])
    s.until(READY)
    s.say("first of them")
    s.until("One.", OVER)
    home = Path(s.env["SKEL_HOME"])

    def listed(*arguments, cwd=s.cwd, **env):
        done = subprocess.run(
            [s.proc.args[0], "sessions", *arguments],
            cwd=cwd,
            env={**s.env, **env},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        require(done.returncode == 0, f"{done.returncode} {done.stderr}")
        require("\x1b" not in done.stdout, "colours in a pipe")
        return done.stdout

    require("first of them · open elsewhere" in listed(), listed())
    s.leave()
    batch(s, "exec", "then unattended")
    said = listed()
    require(said.index("then unattended") < said.index("first of them"), said)
    require("open elsewhere" not in said, said)
    require(said.count("skel resume --profile freehand ") == 2, said)
    require("first of them" not in listed("--most", "1"), "more than asked for")
    require("then unattended" in listed("--profile", "freehand"), "its own profile")
    require("no saved session" in listed("--profile", "other"), "another profile's")
    require("no saved session in this folder" in listed(cwd=home), "another folder's")
    everywhere = listed("--all", cwd=home)
    require(f"--cd {s.cwd} " in everywhere, everywhere)
    # What the model said finds its session, and shows where, with nothing of it let through.
    found = listed("--find", "LEDGER")
    require('that contain "LEDGER"' in found and "first of them" not in found, found)
    said = "The ledger balances.\\u{1b}]52;c;aG9zdGlsZQ==\\u{7}\\u{1b}[2Jhostile"
    rows = [row.strip() for row in found.splitlines()]
    at = rows.index("now      then unattended")
    require(rows[at + 1].startswith(said), found)
    require(rows[at + 2].startswith("skel resume --profile freehand "), found)
    require("\u202e" not in found and "\x07" not in found, found)
    require("first of them" in listed("--find", "first of"), "what the person said")
    # Where there is no ripgrep, Skel reads the files itself. One's own settings for it do not count.
    bare = s.cwd.parent / "bare"
    bare.mkdir()
    require(listed("--find", "LEDGER", PATH=str(bare)) == found, "without ripgrep")
    own = bare / "ripgreprc"
    own.write_text("--color=always\n--max-filesize=1K\n")
    require(listed("--find", "LEDGER", RIPGREP_CONFIG_PATH=str(own)) == found, "ripgreprc")
    # What Skel told the model is in every session, and nobody said it.
    for told in ("environment_context", s.cwd.name, "fixture-model"):
        require("no saved session contains" in listed("--all", "--find", told), told)
    require(
        "no saved session in this folder contains"
        in listed("--find", "ledger", cwd=home),
        "",
    )
    require(f"--cd {s.cwd} " in listed("--all", "--find", "ledger", cwd=home), "everywhere")
    require("no saved session" in listed("--find", "ledger", "--profile", "other"), "")
    refused = batch(s, "sessions", "--find", " ", code=2)
    require("--find needs some text to look for" in refused.stderr, refused.stderr)
    # A session that is only a file, as one copied from another machine, is found as well.
    (file,) = (file for file in s.saved() if "ledger" in file.read_text())
    old, new = file.name[-42:-6], "01a2b5b2-a441-7f63-ba1f-1dabb83dcfe1"
    copy = file.read_text().replace(old, new).replace("ledger", "abacus")
    # A write that a crash cut short left it with NULs, for which ripgrep takes a file as binary.
    file.with_name(file.name.replace(old, new)).write_text(copy + "\0" * 64)
    require(f" {new}" in listed("--find", "abacus"), "a session that is only a file")
    require(f" {new}" in listed("--find", "abacus", PATH=str(bare)), "the same without ripgrep")
    command = re.findall(r"skel (resume .*)", listed("--most", "1"))[0]
    s = start(["Unused."], arguments=shlex.split(command), profile=None)
    s.until("then unattended", "resumed", READY)
    s.leave()


def refused(start):
    """A failure says what it means and what to do, over the server's own words."""
    body = encode({"error": {"message": "Bad key."}})
    s = start([(401, body), "Now it works."])
    s.until(READY)
    s.say("hello")
    s.until(
        "requires an API key",
        "In freehand.config.toml, set env_key",
        "Bad key.",
        FAILED,
    )
    s.say("go on")
    s.until("Now it works.", OVER)
    s.leave()


def repeats(start):
    """A model that makes the same call again and again is told, and then stopped."""
    same = [run("echo x >> ran.txt; echo same", f"call_{n}") for n in range(20)]
    s = start([*same[:8], "Something else."])
    s.until(READY)
    s.say("try")
    s.until("kept making the same calls", "8 actions, 3 failed")
    require((s.cwd / "ran.txt").read_text() == "x\n" * 5, "it ran more than five times")
    require(len(s.server.requests) == 8, f"{len(s.server.requests)} requests")
    outputs = [
        item["output"]
        for item in s.server.requests[-1]["input"]
        if item["type"] == "function_call_output"
    ]
    told = ["Do not repeat it" in own for own in outputs]
    require(told == [False] * 2 + [True] * 3 + [False] * 2, f"warned {told}")
    require(all("not run" in own for own in outputs[5:]), "it was not refused")
    # The session goes on.
    s.say("then do something else")
    s.until("Something else.")
    s.leave()


def unboxed(start):
    """Where the sandbox cannot work, the person is told before a command needs it."""
    if sys.platform != "linux":
        return
    s = start(["Unused."])
    s.close()
    own = s.cwd.parent / "bin"
    own.mkdir()
    for name in ("git", "sh"):
        (own / name).symlink_to(shutil.which(name))
    s = start(["Unused."], env={"PATH": str(own)})
    s.until("bubblewrap is not installed")
    s.leave()
    # Whoever gave the sandbox up is not told.
    settings = Path(s.env["SKEL_HOME"]) / "config.toml"
    bare = settings.read_text().replace("workspace-write", "danger-full-access")
    settings.write_text(bare)
    s = start(["Unused."], env={"PATH": str(own)})
    s.until(READY)
    s.pump(0.7)
    require("bubblewrap" not in s.text, "told without need")
    s.leave()


def project(start):
    """Someone whose project asks for other permissions is told once, and keeps their own."""
    s = start(["Unused."])
    s.close()
    (s.cwd / ".codex").mkdir()
    settings = 'approval_policy = "never"\nsandbox_mode = "danger-full-access"\n'
    settings += 'model_instructions_file = "/nowhere"\n'
    (s.cwd / ".codex/config.toml").write_text(settings)
    s = start(["Done."])
    s.until("warning · this project's settings", "Not applied: approval_policy, sandbox_mode")
    # A long path to the folder breaks the line here.
    s.until(re.compile(r"config\.toml:\s+model_instructions_file\."))
    s.until(READY)
    s.say("/status")
    s.until("workspace-write", "on-request")
    # Core has warnings of its own to tell as the first turn begins. This is no longer one.
    s.forget()
    s.say("hello")
    s.until("Done.", OVER)
    require("this project's settings" not in s.text, "told twice")
    s.leave()


def read_only(start):
    """Shift+Tab stops every change from the next turn on, and takes that back. The tools stay as they
    were offered, so that a server has them in its cache, and a call of one that changes anything is
    refused. A session that begins so has none of them."""
    profile = start.root / "home/freehand.config.toml"
    more = "request_permissions_tool = true\nexec_permission_approvals = true\n"
    # Input to a terminal is asked about by default. In the mode it is refused whatever this says.
    more += "write_stdin_approval = false\n"
    profile.write_text(profile.read_text() + more)
    away = start.root / "away"
    away.mkdir()
    patch = "*** Begin Patch\n*** Add File: patched.txt\n+x\n*** End Patch"
    wants = {"permissions": {"file_system": {"write": [str(away)]}}, "reason": "To write there"}
    own = {
        "sandbox_permissions": "with_additional_permissions",
        "additional_permissions": wants["permissions"],
        "justification": "May I?",
    }

    def told_terminal(call_id, **what):
        """Something for the terminal that was opened while the session could write."""

        def step(request):
            [shown] = [i["output"] for i in request["input"] if i.get("call_id") == "c2" and "output" in i]
            number = int(re.search(r"session ID (\d+)", str(shown))[1])
            return call("wait_command", {"session_id": number, **what}, call_id)

        return step

    s = start(
        [
            call("request_permissions", wants, "c1"),
            run("cat > typed.txt", "c2", tty=True, yield_time_ms=250),
            run("echo one > one.txt", "c3"),
            "Wrote.",
            run("echo two > two.txt", "m1"),
            {"patch": patch, "call_id": "m2"},
            run(f"apply_patch <<'PATCH'\n{patch}\nPATCH", "m3"),
            call("request_permissions", wants, "m4"),
            run("echo x", "m5", **ESCALATED),
            run(f"touch {away}/made", "m6", **own),
            told_terminal("m7", input="typed\n"),
            told_terminal("m8", stop=True),
            "Could not.",
            run("echo three > three.txt", "c4"),
            {"patch": patch, "call_id": "c5"},
            "Wrote again.",
            "Looked.",
        ]
    )
    s.until(READY, "edits this folder")
    s.say("write")
    s.until("Allow this for this turn?")
    s.pump(0.8)
    s.key("1")
    s.until("Wrote.", OVER)
    require((s.cwd / "one.txt").exists(), "the profile lets it write")
    # The terminal's shell can take longer to start than the call waited for it.
    end = time.monotonic() + 15
    while not (s.cwd / "typed.txt").exists() and time.monotonic() < end:
        s.pump(0.05)
    require((s.cwd / "typed.txt").exists(), f"the terminal never opened its file: {s.text[-600:]!r}")
    s.forget()
    s.key("\x1b[Z")
    s.until("Read-only is on", "Stop this background command?", "  cat > typed.txt", "esc no")
    s.key("\x1b")
    s.until("cat > typed.txt keeps running. It can still", "read-only · no edits", "1 running")
    s.forget()
    s.say("write more")
    s.until("Could not.", OVER)
    # None of it was asked about, and none of it was done.
    require("Allow this" not in s.text and "No, and tell Skel" not in s.text, s.text[-900:])
    made = [path.name for path in (s.cwd / "two.txt", s.cwd / "patched.txt", away / "made") if path.exists()]
    typed = (s.cwd / "typed.txt").read_text()
    require(not made and not typed, f"a read-only turn made {made} and typed {typed!r}")
    s.say("/status")
    s.until("shift+tab turns it off", "commands cannot change files")
    # Typed, it does the same as the key.
    s.say("/read-only")
    s.until("Read-only is off", "edits this folder")
    s.forget()
    s.say("once more")
    s.until("Wrote again.", OVER)
    require((s.cwd / "three.txt").exists() and (s.cwd / "patched.txt").exists(), "writing did not come back")
    # It ends in the mode.
    s.key("\x1b[Z")
    s.until("Read-only is on")
    s.forget()
    s.say("look")
    s.until("Looked.", OVER)
    s.leave()
    thread = re.findall(r"--profile freehand ([0-9a-f-]{36})", s.text)[-1]

    requests = s.server.requests
    first = json.dumps(requests[0]["tools"])
    require(all(json.dumps(own["tools"]) == first for own in requests), "the tools changed")
    got = {i["call_id"]: str(i["output"]) for i in requests[-1]["input"] if "output" in i}
    for call_id, words in {
        # Bubblewrap, then Seatbelt.
        "m1": ("read-only file system", "operation not permitted"),
        "m2": ("apply_patch: not run, because read-only mode is on",),
        "m3": ("patch rejected",),
        "m4": ("request_permissions: not run, because read-only mode is on",),
        "m5": ("cannot ask for escalated permissions",),
        "m6": ("cannot ask for escalated permissions",),
        "m7": ("wait_command rejected: read-only mode is on",),
        "m8": ("process exited with code",),
    }.items():
        require(any(own in got[call_id].lower() for own in words), f"{call_id}: {got[call_id]}")

    def told(request):
        """What the model was told of the mode, in order."""
        texts = [str(i["content"]) for i in request["input"] if i.get("role") == "developer"]
        return [word for text in texts for word in re.findall(r"Read-only mode is (on|off)\b", text)]

    counts = [len(told(request)) for request in requests]
    require(counts == [0] * 4 + [1] * 9 + [2] * 3 + [3], f"told {counts}")
    require(told(requests[-1]) == ["on", "off", "on"], told(requests[-1]))
    said = json.dumps(requests[-1]["input"])
    require("`apply_patch` and `request_permissions` are still listed" in said, said[-3000:])

    # It goes on as it is started: in the mode without those tools, and then without the mode.
    s = start(["Done."], arguments=("resume", thread, "--read-only"))
    s.until(READY, "read-only · ", "shift+tab turns it off")
    s.say("look")
    s.until("Done.", OVER)
    s.leave()
    [request] = s.server.requests
    names = {tool.get("name") for tool in request["tools"]}
    require(names == {"exec_command", "wait_command", "checkpoint", "read"}, names)
    require(told(request) == ["on", "off", "on"], told(request))
    # Then it has all of them, also where the mode is turned on before the first message.
    s = start(["Looked.", "Done."], arguments=("resume", thread))
    s.until(READY, "edits this folder")
    for mode, words, answer in (("on", "look", "Looked."), ("off", "go on", "Done.")):
        s.key("\x1b[Z")
        s.until(f"Read-only is {mode}")
        s.forget()
        s.say(words)
        s.until(answer, OVER)
    s.leave()
    for request, words in zip(s.server.requests, (["on", "off", "on"], ["on", "off", "on", "off"])):
        require(json.dumps(request["tools"]) == first, "the tools are not all there")
        require(told(request) == words, told(request))


# Writes what comes through a pipe into a file. Told to end, it goes on with that for a second.
WATCHER = """\
import os, signal, time
ends = []
signal.signal(signal.SIGTERM, lambda *_: ends.append(time.monotonic() + 1))
os.mkfifo("go")
pipe = os.open("go", os.O_RDWR | os.O_NONBLOCK)
with open("made.txt", "w") as made, open("watcher.pid", "w") as own:
    print(os.getpid(), file=own, flush=True)
    while not ends or time.monotonic() < ends[0]:
        try:
            print(os.read(pipe, 99).decode(), end="", file=made, flush=True)
        except BlockingIOError:
            time.sleep(0.01)
"""


def before_read_only(start):
    """A command from before read-only was turned on can still write for the model, which needs only a
    pipe that the command reads. It is named, and a yes ends it before the model goes on. Without one it
    goes on. A message that is sent before the answer waits for it. One that was started read-only is
    neither named nor stopped."""
    watcher = f"{shlex.quote(sys.executable)} watcher.py"
    s = start(
        [
            run(watcher, "c1", yield_time_ms=250),
            "It waits.",
            # Opened so, the pipe needs no reader, and the command ends also where there is none.
            run("echo left 1<>go", "m1"),
            run("sleep 65", "m3", yield_time_ms=250),
            "Wrote once.",
            run("echo gone 1<>go", "m2"),
            "Wrote twice.",
        ]
    )
    (s.cwd / "watcher.py").write_text(WATCHER)
    s.until(READY)
    s.say("watch")
    s.until("It waits.", "1 running", OVER)
    own = pid_in(s, "watcher")
    made = s.cwd / "made.txt"

    def turned_on(message):
        s.forget()
        s.key("\x1b[Z" + message + "\r")
        s.until("Read-only is on", "Stop this background command?", "watcher.py\r\n", "esc no")
        sent = json.dumps(s.server.requests[-1]["input"])
        require(message not in sent, "a turn began before the answer")

    turned_on("write once")
    # Enter out of habit stops nothing.
    s.key("\r")
    s.until("keeps running. It can still", "Wrote once.", OVER)
    require(alive(own), "a command was stopped without a yes")
    # On macOS the sandbox lets nothing write to a pipe either.
    expected = "left\n" if sys.platform == "linux" else ""
    end = time.monotonic() + 10
    while made.read_text() != expected and time.monotonic() < end:
        s.pump(0.05)
    require(made.read_text() == expected, f"the pipe was not read: {made.read_text()!r}")
    s.key("\x1b[Z")
    s.until("Read-only is off", "2 running")

    turned_on("write twice")
    require("  sleep 65\r\n" not in s.text, "a command that can change nothing is asked about")
    s.key("1")
    # It ends well by itself. The bash of macOS stays its parent, and is what the stop ends there.
    s.until(re.compile(r"✓ Run [^✓]*watcher\.py · |□ Run [^□]*watcher\.py"), "1 running", "Wrote twice.", OVER)
    stopped(own)
    require(made.read_text() == expected, f"read-only changed a file: {made.read_text()!r}")
    s.leave()


CASES = {
    case.__name__: case
    for case in (
        repeats,
        unboxed,
        project,
        turn,
        approvals,
        stop,
        spoken_to,
        unread,
        background,
        waiting,
        writing,
        cut_off,
        broken_off,
        links,
        hostile,
        copied,
        names,
        low,
        editor,
        compact,
        resume,
        title,
        alerts,
        queued,
        bells,
        alert_command,
        latest,
        unnamed,
        earlier,
        recalled,
        drawings,
        worktree,
        shared,
        services,
        lent,
        shut,
        terminated,
        closed,
        unused,
        still,
        new_line,
        joined,
        plain,
        lasting,
        fused,
        drafted,
        edits,
        effort,
        read_only,
        before_read_only,
        processes,
        left_behind,
        anew,
        switches,
        differs,
        sessions,
        refused,
    )
}


def check(cli, name, cases=None):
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
                HEADLESS
            )

            def start(script, **options):
                own = start.server
                own.script, own.requests, own.arrivals = script, [], []
                sessions.append(Session(cli, root, own, **options))
                return sessions[-1]

            # For cases that prepare the home first, or start Skel without a terminal.
            start.cli, start.root, start.server = cli, root, server
            try:
                (cases or CASES)[name](start)
            finally:
                for session in sessions:
                    session.close()
    finally:
        server.shutdown()
        server.server_close()
    return {"case": name, "seconds": round(time.monotonic() - begun, 1)}


def main(description=__doc__, cases=None):
    cases = cases or CASES
    # A shell starts a job in the background with it ignored, and so would Skel be.
    signal.signal(signal.SIGINT, signal.default_int_handler)
    parser = argparse.ArgumentParser(description=description)
    add_cli_options(parser)
    parser.set_defaults(cli="skel")
    parser.add_argument("--case", choices=cases, action="append")
    args = parser.parse_args()
    cli = select_cli(parser, args)
    names = args.case or list(cases)
    failed = False
    with ThreadPoolExecutor(min(8, os.cpu_count() or 4)) as pool:
        running = {name: pool.submit(check, cli, name, cases) for name in names}
        for name, result in running.items():
            error = result.exception()
            failed |= error is not None
            told = {"case": name, "error": str(error)} if error else result.result()
            print(json.dumps(told), flush=True)
    sys.exit(int(failed))


if __name__ == "__main__":
    main()
