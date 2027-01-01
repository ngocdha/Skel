"""Leave and come back to detachable Skel sessions against a loopback model.

Each case starts the real binary in a pseudo-terminal with `--detachable`, takes
that terminal away in one way or another, and checks what went on without it and
what another terminal then shows. No model or account is contacted.

The sockets are in the one folder per user that sandboxes hide, beside those of
the user's own sessions. The fixture touches only those of its own Skel homes.
"""

import contextlib
import fcntl
import hashlib
import json
import os
import re
import shutil
import signal
import socket
import struct
import subprocess
import sys
import threading
import time
from pathlib import Path

from verify_skel_tui import (
    ESCALATED,
    FAILED,
    OVER,
    PATCH,
    READY,
    WAIT,
    alive,
    main,
    name_of,
    pid_in,
    require,
    run,
    stopped,
    told,
)

DETACH = "\x11"
UUID = r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}"
FOLDER = Path("/tmp").resolve() / f"codex-daemon-{os.getuid()}"


def sockets(session):
    """The sockets of the sessions of this case's Skel home, by thread."""
    home = str(Path(session.env["SKEL_HOME"]).resolve())
    prefix = f"skel-{hashlib.sha256(home.encode()).hexdigest()[:8]}-"
    if not FOLDER.exists():
        return {}
    found = (path for path in FOLDER.iterdir() if path.name.startswith(prefix))
    return {path.name[len(prefix) : -len(".sock")]: path for path in found}


def the_socket(session, timeout=10):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if found := sockets(session):
            require(len(found) == 1, f"several sessions: {list(found)}")
            return next(iter(found.items()))
        time.sleep(0.02)
    raise RuntimeError("no session runs in the background")


def ask(path, want, wire=1):
    """One word to a session's process, and its answer. The connection stays open."""
    connection = socket.socket(socket.AF_UNIX)
    connection.settimeout(10)
    connection.connect(str(path))
    word = {"wire": wire, "version": "0.0.0", "want": want}
    connection.sendall(json.dumps(word).encode() + b"\n")
    line = b""
    while not line.endswith(b"\n"):
        byte = connection.recv(1)
        if not byte:
            break
        line += byte
    return connection, json.loads(line) if line else None


def host(session):
    """The process of the session that runs in the background."""
    _, path = the_socket(session)
    if sys.platform == "darwin":
        # macOS tells it only while the other end is open, and an answer closes that.
        local_peerpid = 2
        with socket.socket(socket.AF_UNIX) as connection:
            connection.settimeout(10)
            connection.connect(str(path))
            return connection.getsockopt(0, local_peerpid)
    connection, _ = ask(path, {"want": "status"})
    with connection:
        found = connection.getsockopt(
            socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i")
        )
        return struct.unpack("3i", found)[0]


def gone(session, timeout=15):
    """The session ended by itself, and left nothing behind but what it saved."""
    end = time.monotonic() + timeout
    while sockets(session) and time.monotonic() < end:
        time.sleep(0.05)
    require(not sockets(session), "the session goes on")
    logs = Path(session.env["SKEL_HOME"]) / "detached"
    end = time.monotonic() + 5
    while (left := list(logs.glob("*.log"))) and time.monotonic() < end:
        time.sleep(0.05)
    require(not left, f"left behind: {left}")


def children(pid):
    listed = subprocess.check_output(["ps", "-axo", "pid=,ppid="], text=True)
    pairs = (line.split() for line in listed.splitlines())
    return [int(own) for own, parent in pairs if int(parent) == pid]


def stays(session, seconds=3):
    time.sleep(seconds)
    require(sockets(session), "the session ended")


@contextlib.contextmanager
def ended(sessions):
    """No case leaves a session of its own running, whatever became of it."""
    try:
        yield
    finally:
        for session in sessions[:1]:
            for path in sockets(session).values():
                with contextlib.suppress(OSError):
                    connection, _ = ask(path, {"want": "stop"})
                    with connection:
                        connection.recv(1)


def detachable(case):
    """Gives a case `begin`, a detachable session in its terminal, and `start` as before."""

    def wrapped(start):
        sessions = []

        def plain(script, **options):
            sessions.append(start(script, **options))
            return sessions[-1]

        def begin(script, arguments=(), **options):
            session = plain(script, arguments=("--detachable", *arguments), **options)
            session.until(READY)
            return session

        with ended(sessions):
            case(begin, plain)

    wrapped.__name__, wrapped.__doc__ = case.__name__, case.__doc__
    return wrapped


def back(start, session, *arguments, **options):
    """Another terminal, which comes back to the same session. The model's script goes on."""
    server = session.server
    kept = server.script, server.requests, server.arrivals
    other = start(kept[0], arguments=("resume", *arguments), **options)
    server.script, server.requests, server.arrivals = kept
    return other


def slowly(seconds, text):
    def answer(_request):
        time.sleep(seconds)
        return text

    return answer


def once(session, text):
    """`text` is on the screen once, among what was printed for good."""
    found = session.text.count(text)
    require(found == 1, f"{text!r} is there {found} times")


def asked(session, count):
    """Wait until the model got so many requests, without reading the terminal."""
    end = time.monotonic() + 20
    while len(session.server.requests) < count and time.monotonic() < end:
        time.sleep(0.05)
    require(len(session.server.requests) >= count, f"{len(session.server.requests)} requests")


@detachable
def response(begin, start):
    """The window closes while the model answers. The answer is in the next one, once."""
    watched = threading.Event()

    def answer(_request):
        watched.wait(20)
        return "The answer."

    s = begin([answer, "Second."], owned=True)
    s.say("a question")
    s.until("Working")
    s.pump(0.3)
    s.hang_up()
    s.proc.wait(timeout=5)
    b = back(start, s)
    b.until("╱ a question", "Working")
    watched.set()
    b.until("The answer.", OVER)
    b.pump(0.3)
    once(b, "The answer.")
    once(b, "╱ a question")
    b.say("more")
    b.until("Second.")
    require(len(s.server.requests) == 2, f"{len(s.server.requests)} requests")
    b.leave()
    gone(s)
    b.clean()


@detachable
def command(begin, start):
    """The window closes while a command runs. It ends, and ran once."""
    wait = "until [ -e go ]; do sleep 0.05; done"
    s = begin(
        [run(f"echo ran >> ran.txt; {wait}; echo printed"), "It ran."], owned=True
    )
    s.say("run it")
    s.until("ran.txt")
    # Whatever started the session's own process, a person finds it under the usual name.
    name = name_of(host(s))
    require(name == "skel", f"the session's process is called {name!r}")
    s.pump(0.5)
    s.hang_up()
    s.proc.wait(timeout=5)
    b = back(start, s)
    b.until("╱ run it", "Working")
    (s.cwd / "go").touch()
    b.until("│ printed", "It ran.")
    b.pump(0.3)
    once(b, "It ran.")
    require((s.cwd / "ran.txt").read_text() == "ran\n", "the command ran again")
    require(len(s.server.requests) == 2, f"{len(s.server.requests)} requests")
    b.leave()
    gone(s)


@detachable
def alone(begin, start):
    """Two turns end with nobody there. All of both is in the next terminal, once."""
    s = begin(
        [
            run("sleep 1; echo the-output"),
            "First answer.",
            {"patch": PATCH, "call_id": "call_9"},
            "Second answer.",
        ],
        owned=True,
    )
    s.say("one")
    s.until("Working")
    s.key("two\t")
    s.until("two · queued until")
    # Else the session would end once both are done.
    s.key("a draft")
    s.until("a draft")
    s.hang_up()
    s.proc.wait(timeout=5)
    end = time.monotonic() + 15
    while len(s.server.requests) < 4 and time.monotonic() < end:
        time.sleep(0.05)
    time.sleep(0.7)
    b = back(start, s)
    b.until("Second answer.", "a draft")
    b.pump(0.5)
    for text in (
        "╱ one",
        "Run sleep 1; echo the-output",
        "First answer.",
        "╱ two",
        "+1 −1",
        "Second answer.",
    ):
        once(b, text)
    # In the command, and in what it printed.
    require(b.text.count("the-output") == 2, "the output is not there once")
    b.key("\x03")
    b.pump(0.2)
    b.leave()
    gone(s)


@detachable
def approval(begin, start):
    """A request waits for the person, and for a key of theirs in the terminal that shows it."""
    s = begin(
        [run("echo yes >> yes.txt", **ESCALATED), "Allowed."],
        owned=True,
    )
    s.say("try")
    s.until("Run this command?", "enter choose")
    # The person does not answer, and goes.
    s.hang_up()
    s.proc.wait(timeout=5)
    stays(s, 2)
    require(not (s.cwd / "yes.txt").exists(), "a command ran without a yes")
    # What is typed while the other terminal opens answers nothing.
    b = back(start, s)
    for _ in range(40):
        b.key("1")
        b.pump(0.02)
        if "Run this command?" in b.text:
            break
    b.key("1")
    b.until("Run this command?")
    b.pump(0.3)
    require(not (s.cwd / "yes.txt").exists(), "a key typed ahead approved a command")
    b.until("enter choose")
    b.key("1")
    b.until("Allowed.")
    require((s.cwd / "yes.txt").read_text() == "yes\n", "it did not run once")
    b.leave()
    gone(s)


@detachable
def key(begin, start):
    """Ctrl+Q leaves, also from a card, and what was typed or kept is there again."""
    s = begin(
        [
            slowly(1.5, "One."),
            run("echo yes >> yes.txt", **ESCALATED),
            "Two.",
        ]
    )
    s.say("first")
    s.until("Working")
    s.key("second\t")
    s.until("second · queued until")
    s.key("a draft")
    s.until("a draft")
    s.key(DETACH)
    s.exit()
    require(
        "The session keeps running in the background." in s.text,
        "no word of how to come back",
    )
    s.clean()
    thread = re.findall(rf"skel stop ({UUID})", s.text)[-1]
    require(thread == the_socket(s)[0], f"another session: {thread}")
    back_to = f"Resume: skel resume --profile freehand --detachable {thread}"
    require(back_to in s.text, f"{s.text[-400:]!r}")
    # `Working` is drawn before the message is saved, and the model is asked after it.
    end = time.monotonic() + 15
    while not s.server.requests and time.monotonic() < end:
        time.sleep(0.02)
    said = subprocess.run(
        [s.proc.args[0], "sessions"],
        cwd=s.cwd,
        env=s.env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=60,
        check=True,
    ).stdout
    require("first · running in the background" in said and thread in said, said)
    # The kept message is sent with nobody there, and its command waits.
    b = back(start, s, thread)
    b.until("╱ first", "One.", "╱ second", "Run this command?")
    b.key(DETACH)
    b.exit()
    b = back(start, s, thread)
    # With a draft that waits below, no key answers before an arrow was pressed.
    b.until("Run this command?", "kept as a draft")
    b.pump(0.8)
    b.key("1\r")
    b.pump(0.8)
    require(not (s.cwd / "yes.txt").exists(), "a key for the draft allowed a command")
    b.key("\x1b[B\x1b[A1")
    b.until("Two.", "a draft")
    require((s.cwd / "yes.txt").read_text() == "yes\n", "it did not run once")
    # A draft waits for its person.
    b.key(DETACH)
    b.exit()
    stays(s)
    b = back(start, s, thread)
    b.until("a draft")
    b.key("\x03")
    b.pump(0.3)
    b.key(DETACH)
    b.exit()
    gone(s)
    # Also in a session that is in no file yet, which an older one does not hide.
    s = begin(["Unused."])
    s.key("never sent")
    s.until("never sent")
    s.key(DETACH)
    s.exit()
    b = back(start, s)
    b.until("never sent")
    # One that a terminal shows is not what another one is looking for.
    c = back(start, s)
    c.until("╱ first", "Two.", READY)
    c.leave()
    b.key(DETACH)
    b.exit()
    # And one that was used since is the latest.
    time.sleep(1.1)
    c = back(start, s, thread)
    c.until("resumed", READY)
    c.forget()
    c.say("once more")
    c.until("Unused.", OVER)
    c.leave()
    c = back(start, s)
    c.until("╱ once more", READY)
    c.leave()
    b = start(["Unused."], arguments=("stop", the_socket(s)[0]), profile=None)
    b.exit()
    gone(s)


@detachable
def second(begin, start):
    """One terminal at a time has the session, and the last one does if it insists."""
    s = begin([run("echo yes >> yes.txt", **ESCALATED), "Allowed."])
    s.say("try")
    s.until("enter choose")
    thread, path = the_socket(s)
    b = back(start, s, thread)
    b.exit(2)
    require("open in another terminal" in b.text, f"{b.text!r}")
    require("add --take-over after resume" in b.text, "no word of how to move it")
    b = back(start, s, "--take-over", thread)
    b.until("enter choose")
    s.exit(1)
    require("open in another terminal now" in s.text, f"{s.text[-300:]!r}")
    # Only the holder's word counts, whatever a connection says.
    b.key("1")
    b.until("Allowed.")
    require((s.cwd / "yes.txt").read_text() == "yes\n", "it did not run once")
    # Without an ID the latest session is the one that runs.
    c = back(start, s, "--take-over")
    c.until("╱ try", "Allowed.")
    b.exit(1)
    d = back(start, s, thread, profile="other")
    d.exit(2)
    require("is running with --profile freehand" in d.text, f"{d.text!r}")
    c.leave()
    gone(s)
    require(not path.exists(), "the socket is still there")


@detachable
def crash(begin, start):
    """The session's process is killed: what it saved is resumed, and the terminal is whole."""
    s = begin(["Saved.", "Again."])
    s.say("one")
    s.until("Saved.", OVER)
    s.pump(0.3)
    os.kill(host(s), signal.SIGKILL)
    s.exit(1)
    require("ended unexpectedly" in s.text, f"{s.text[-300:]!r}")
    log = re.findall(r"is in (\S+\.log)", s.text)[-1]
    require(Path(log).stat().st_mode & 0o777 == 0o600, "others can read the log")
    # The socket is left over, and is no session.
    require(sockets(s), "the socket went with a killed process")
    b = back(start, s)
    b.until("╱ one", "Saved.", "resumed", READY)
    b.leave()
    b = back(start, s, "--detachable")
    b.until("resumed", READY)
    b.key(DETACH)
    b.exit()
    gone(s)

    # With nobody there, and a command that may have done half its work.
    s = begin([run("echo ran >> ran.txt; sleep 30"), "Unused."])
    s.say("work")
    s.until("ran.txt")
    s.pump(0.5)
    s.key(DETACH)
    s.exit()
    thread, _ = the_socket(s)
    os.kill(host(s), signal.SIGKILL)
    time.sleep(0.3)
    # It asks before it goes on. A no leaves everything as it is.
    b = back(start, s, "--detachable")
    b.until("ended while a command was running", "echo ran >> ran.txt", "outcome", "No")
    b.pump(0.8)
    b.key("2")
    b.exit()
    gone(b)
    b = back(start, s)
    b.until("ended while a command was running", "Yes, just this once")
    b.pump(0.8)
    # The Enter that comes without a thought is no yes.
    b.key("\r")
    b.exit()
    # The plain prompt asks as well.
    b = back(start, s, "--plain", thread, "go on")
    b.until("ended while a command was running", "echo ran >> ran.txt", "[y/N]")
    b.key("n\n")
    b.exit(3)
    require(len(s.server.requests) == 1, "the model was asked before the person")
    b = back(start, s)
    b.until("ended while a command was running", "Yes, just this once")
    b.pump(0.8)
    b.key("1")
    b.until(READY)
    b.say("go on")
    b.until("Unused.", OVER)
    b.leave()
    told = json.dumps(s.server.requests[-1]["input"])
    require(told.count("outcome unknown: ") == 1, told[-900:])
    require((s.cwd / "ran.txt").read_text() == "ran\n", "the command ran again")
    for path in sockets(s).values():
        path.unlink()
    for log in (Path(s.env["SKEL_HOME"]) / "detached").iterdir():
        log.unlink()


@detachable
def stop(begin, start):
    """`skel stop` ends a session as Ctrl-C would, with or without a terminal."""
    s = begin([run(WAIT.format("child")), run(WAIT.format("other")), "Unused."])
    s.say("wait")
    child = pid_in_host(s, "child")
    s.key(DETACH)
    s.exit()
    require(alive(child), "leaving stopped the command")
    b = start(["Unused."], arguments=("stop",), profile=None)
    b.exit()
    require(re.search(rf"Stopped session {UUID}", b.text), f"{b.text!r}")
    stopped(child)
    require(not sockets(s), "the session goes on")
    b = start(["Unused."], arguments=("stop",), profile=None)
    b.exit(1)
    require("no session of this folder" in b.text, f"{b.text!r}")

    s = begin([run(WAIT.format("again")), "Unused."])
    s.say("wait")
    child = pid_in_host(s, "again")
    thread, _ = the_socket(s)
    b = start(["Unused."], arguments=("stop", thread), profile=None)
    b.exit()
    s.exit(130)
    require("stopped by skel stop" in s.text, f"{s.text[-300:]!r}")
    stopped(child)
    gone(s)
    # Another folder's session is not taken for this one's.
    other = s.cwd.parent / "other"
    other.mkdir()
    s = begin(["Unused."])
    s.key("a draft")
    s.until("a draft")
    s.key(DETACH)
    s.exit()
    b = start(["Unused."], arguments=("--cd", str(other), "stop"), profile=None)
    b.exit(1)
    require("(1 in other folders)" in b.text, f"{b.text!r}")
    b = start(
        ["Unused."], arguments=("--cd", str(s.cwd), "stop"), profile=None, cwd=other
    )
    b.exit()
    gone(s)
    # The first one is saved, and an ordinary session can go on with it.
    b = start(["Unused."], arguments=("resume", thread))
    b.until("╱ wait", READY)
    b.leave()


@detachable
def signals(begin, start):
    """A signal to the terminal's process leaves the session, and one to its own ends it."""
    s = begin([run(WAIT.format("child"))])
    s.say("wait")
    child = pid_in_host(s, "child")
    s.proc.send_signal(signal.SIGTERM)
    s.exit(130)
    require(alive(child), "the command went with the terminal")
    b = back(start, s)
    b.until("│ ticking")
    os.kill(host(s), signal.SIGHUP)
    b.pump(0.5)
    require(alive(child), "a hangup ended a session that has no terminal")
    os.kill(host(s), signal.SIGTERM)
    b.exit(130)
    require("stopped by SIGTERM" in b.text, f"{b.text[-300:]!r}")
    stopped(child)


@detachable
def rest(begin, start):
    """Nobody is there and nothing is left to do: the session ends. Else it waits."""

    def session_id(request):
        return int(re.findall(r"session ID (\d+)", json.dumps(request["input"]))[-1])

    s = begin([slowly(1, "Done.")])
    s.say("one")
    s.until("Working")
    s.key(DETACH)
    s.exit()
    require(sockets(s), "it ended before the answer")
    gone(s)
    b = back(start, s)
    b.until("╱ one", "Done.", "resumed", READY)
    b.leave()

    # Nothing was said, so there is nothing to come back to.
    s = begin(["Unused."])
    s.key(DETACH)
    s.exit()
    gone(s)

    # A server that a command left running is why someone may have left.
    s = begin(
        [run("echo $$ > server.pid; exec sleep 60", yield_time_ms=300), "It is up."]
    )
    s.say("serve")
    s.until("It is up.", OVER)
    server = pid_in_host(s, "server")
    s.key(DETACH)
    s.exit()
    require(
        "The session keeps running in the background." in s.text, f"{s.text[-400:]!r}"
    )
    require("Stop:   skel stop " in s.text, "no word of how to end it")
    stays(s)
    require(alive(server), "the server went with the terminal")
    os.kill(server, signal.SIGTERM)
    gone(s)

    # A failure is only shown here.
    s = begin([(400, b'{"error": {"message": "No such luck."}}')])
    s.say("fail")
    s.key(DETACH)
    s.exit()
    stays(s)
    b = back(start, s)
    b.until("No such luck.", FAILED)
    b.leave()
    gone(s)


@detachable
def early(begin, start):
    """What goes wrong before the session runs is said in the terminal, with its status."""
    s = start(["Unused."], arguments=("--detachable",), profile="missing")
    s.exit(2)
    require("missing profile" in s.text, f"{s.text!r}")
    s = start(["Unused."], arguments=("--detachable", "resume"))
    s.exit(2)
    require("no saved session" in s.text, f"{s.text!r}")
    for arguments, why in (
        (("--detachable", "--plain"), "needs the terminal interface"),
        (("--host",), "only for Skel itself"),
    ):
        s = start(["Unused."], arguments=arguments)
        s.exit(2)
        require(why in s.text, f"{arguments}: {s.text!r}")
    require(not sockets(s), "a session runs")
    # The person changes their mind while it starts.
    for wait in (0.03, 0.06, 0.1, 0.15, 0.25):
        s = start(["Unused."], arguments=("--detachable",))
        time.sleep(wait)
        own = children(s.proc.pid)
        s.proc.send_signal(signal.SIGINT)
        s.proc.wait(timeout=10)
        for pid in own:
            stopped(pid, timeout=15)
        gone(s, timeout=1)


@detachable
def versions(begin, start):
    """Another version is told what is wrong, and can still end the session."""
    s = begin(["Unused."])
    s.key("a draft")
    s.until("a draft")
    s.key(DETACH)
    s.exit()
    thread, path = the_socket(s)
    visit = {"want": "attach", "profile": "freehand", "take_over": True}
    connection, reply = ask(path, visit, wire=99)
    connection.close()
    require(reply["answer"] == "other_wire", f"{reply}")
    # Words that are none do not disturb it, and one that says nothing keeps nobody waiting.
    silent = socket.socket(socket.AF_UNIX)
    silent.connect(str(path))
    broken = socket.socket(socket.AF_UNIX)
    broken.connect(str(path))
    broken.sendall(b"GET / HTTP/1.1\r\n\r\n")
    b = back(start, s, thread)
    b.until("a draft")
    b.key("\x03")
    b.pump(0.2)
    b.leave()
    silent.close()
    broken.close()
    gone(s)

    # This version meets a session of another one.
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(str(path))
    listener.listen()

    def answer():
        connection, _ = listener.accept()
        with connection:
            connection.recv(65536)
            older = {**reply, "wire": 99, "version": "9.9.9", "thread": thread}
            connection.sendall(json.dumps(older).encode() + b"\n")

    threading.Thread(target=answer, daemon=True).start()
    try:
        b = start(["Unused."], arguments=("resume", thread))
        b.exit(2)
    finally:
        listener.close()
        path.unlink()
    require(
        "is running in Skel 9.9.9" in b.text and "It keeps running" in b.text,
        f"{b.text!r}",
    )


# Tries each way to a socket, and says what came of it.
KNOCK = """import os, socket, sys
def knock(name, path):
    try:
        s = socket.socket(socket.AF_UNIX); s.settimeout(3); s.connect(path)
        s.sendall(b'{"wire":1,"version":"0","want":{"want":"status"}}\\n')
        print(name, 'answered' if s.recv(10) else 'closed')
    except OSError as error:
        print(name, 'refused', error.errno)
path, control = sys.argv[1:]
knock('direct', path)
try:
    os.symlink(path, 'link.sock'); knock('link', 'link.sock')
except OSError as error:
    print('link refused', error.errno)
folder = os.path.dirname(path)
try:
    os.rename(folder, folder + '-moved'); print('moved answered')
except OSError as error:
    print('moved refused', error.errno)
knock('control', control)
print('knocked')
"""


ASK = """import socket, sys
s = socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect(sys.argv[1])
s.sendall(b'{"wire":1,"version":"0","want":{"want":"status"}}\\n'); print(s.recv(4096).decode())
"""


@detachable
def sandbox(begin, start):
    """A sandboxed command cannot come to the session, also with the network on."""
    s = start(["Unused."])
    s.close()
    knock = s.cwd / "knock.py"
    knock.write_text(KNOCK)
    control = s.cwd.parent / "control.sock"
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(str(control))
    listener.listen()

    def answer():
        with contextlib.suppress(OSError):
            while True:
                connection, _ = listener.accept()
                connection.recv(100)
                connection.sendall(b"hello")
                connection.close()

    threading.Thread(target=answer, daemon=True).start()

    def knocks(_request):
        _, path = the_socket(s)
        return run(f"{sys.executable} knock.py {path} {control}")

    # Without the switch no socket is in reach at all, and this checks the hidden folder.
    network = (
        "[sandbox_workspace_write]\nnetwork_access = true\n"
        "[skel]\nallow_unix_sockets = true\n"
    )
    s = begin([knocks, "Tried."], config=network)
    s.say("try")
    s.until("Tried.")
    said = json.dumps(s.sent("function_call_output"))
    require("control answered" in said, f"the check cannot fail: {said}")
    for way in ("direct", "link", "moved"):
        require(f"{way} refused" in said, f"{way}: {said}")
    # One that sees the folder all the same, as in another container, is still not let in.
    _, path = the_socket(s)
    apart = ["unshare", "-Ur"]
    if sys.platform == "darwin":
        apart = ["/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)"]
    if shutil.which(apart[0]):
        for within, answer in ((apart, "refused"), ([], "runs")):
            asks = subprocess.run(
                [*within, sys.executable, "-c", ASK, str(path)],
                capture_output=True,
                text=True,
                timeout=20,
                check=False,
            )
            require(f'"answer":"{answer}"' in asks.stdout, f"{answer}: {asks}")
    s.leave()
    listener.close()
    gone(s)


@detachable
def alert(begin, start):
    """With nobody there the user's command says that something waits, and that it is done."""
    s = start(["Unused."])
    s.close()
    said = s.cwd.parent / "said"
    script = f"sleep 1.5; echo $SKEL_ALERT >> {said}"
    own = f"[skel]\nalert_command = ['/bin/sh', '-c', '{script}']\n"
    s = begin([slowly(1, run("echo yes >> yes.txt", **ESCALATED)), "Done."], config=own)
    s.say("go")
    s.until("Working")
    s.key(DETACH)
    s.exit()
    require(told(said, 10) == "needs-approval\n", f"told {told(said)!r}")
    b = back(start, s)
    b.until("enter choose")
    b.key("1")
    b.key(DETACH)
    b.exit()
    # The session ends only after the command that says so has. Who comes meanwhile waits for
    # that, and goes on from what was saved. macOS can take seconds to start Skel's copy at first.
    asked(s, 2)
    time.sleep(2)
    b = back(start, s)
    b.until("╱ go", "Done.", READY)
    require(told(said) == "needs-approval\nfinished\n", f"told {told(said)!r}")
    b.leave()
    gone(s)


@detachable
def editor(begin, start):
    """The person's editor is in their terminal, and the session goes on meanwhile."""
    s = begin([slowly(1, "Meanwhile.")], editor="sleep 2; echo edited >")
    s.say("go")
    s.until("Working")
    s.key("\x07")
    s.pump(1.6)
    require("Meanwhile." not in s.text, "it drew over the editor")
    s.until("Meanwhile.", "edited")
    s.key("\x03")
    s.pump(0.2)
    s.leave()
    s.clean()
    gone(s)


def pid_in_host(session, name):
    """As `pid_in`, for a command of the session's own process."""
    terminal = session.proc

    class Own:
        pid = host(session)

    session.proc = Own
    try:
        return pid_in(session, name)
    finally:
        session.proc = terminal


@detachable
def unanswered(begin, start):
    """The terminal goes while the person is asked what becomes of a server, now that read-only is on.
    That is no yes: the server goes on, and the next terminal says what that means."""
    s = begin(
        [run(WAIT.format("server"), yield_time_ms=300), "It is up.", "Looked."],
        owned=True,
    )
    s.say("serve")
    s.until("It is up.", "1 running", OVER)
    server = pid_in_host(s, "server")
    s.key("\x1b[Z")
    s.until("Stop this background command?")
    s.hang_up()
    s.proc.wait(timeout=5)
    b = back(start, s)
    b.until("Read-only is on", "keeps running. It can still", "read-only · no edits", "1 running")
    require("Stop this" not in b.text, "the question is still there")
    require(alive(server), "the server was stopped without a yes")
    b.say("look")
    b.until("Looked.", OVER)
    b.leave()
    gone(s)
    stopped(server)


@detachable
def slow(begin, start):
    """A terminal that reads slowly still hears how the session ended."""
    s = begin(["long " * 40000])
    s.say("go")
    asked(s, 1)
    time.sleep(1.5)
    s.key("\x04")
    time.sleep(1.5)
    s.exit()
    require("Resume: " in s.text, f"{s.text[-300:]!r}")
    gone(s)
    # And one whose editor is open.
    s = begin(["Unused."], editor="sleep 2;:")
    s.key("\x07")
    s.pump(0.5)
    b = start(["Unused."], arguments=("stop",), profile=None)
    b.exit()
    s.exit(130)
    require("stopped by skel stop" in s.text, f"{s.text[-300:]!r}")
    gone(s)


@detachable
def no_answer(begin, start):
    """The session's process ends after a visitor has come and before it answers."""
    s = begin(["One.", "Two."])
    s.say("first")
    s.until("One.", OVER)
    thread, path = the_socket(s)
    s.leave()
    gone(s)
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(str(path))
    listener.listen()

    def end():
        connection, _ = listener.accept()
        connection.recv(100)
        listener.close()
        connection.close()

    threading.Thread(target=end, daemon=True).start()
    b = back(start, s, "--detachable", thread)
    b.until("╱ first", READY, timeout=8)
    b.leave()
    gone(s)


@detachable
def ending(begin, start):
    """Someone comes back, by its ID, to a session that has begun to end by itself."""
    own = "[skel]\nalert_command = ['/bin/sh', '-c', 'sleep 2.5']\n"
    s = begin([slowly(1, "One."), "Two."], config=own)
    s.say("first")
    s.until("Working")
    thread, path = the_socket(s)
    s.key(DETACH)
    s.exit()
    end = time.monotonic() + 15
    answer = None
    while answer != "ending":
        require(time.monotonic() < end, f"it does not end: {answer}")
        time.sleep(0.05)
        connection, reply = ask(path, {"want": "status"})
        connection.close()
        answer = reply["answer"]
    b = back(start, s, "--detachable", thread)
    b.until("╱ first", "One.", READY, timeout=8)
    b.leave()
    gone(s)


@detachable
def begins(begin, start):
    """Someone takes the session over while its next process has it and lets nobody in yet."""
    s = begin(["One.", "Two."])
    s.say("first")
    s.until("One.", OVER)
    thread, path = the_socket(s)
    s.leave()
    gone(s)
    locks = Path(s.env["SKEL_HOME"]) / "thread-writer-locks"
    with (locks / f"{thread}.lock").open("a") as held:
        fcntl.flock(held, fcntl.LOCK_EX)
        for arguments in (("--take-over", thread), ("--take-over",)):
            b = back(start, s, *arguments)
            # Long enough to find that another process has it.
            b.pump(1.5)
            require(b.proc.poll() is None, f"it did not wait: {b.text!r}")
            with socket.socket(socket.AF_UNIX) as listener:
                listener.bind(str(path))
                listener.listen()
                listener.settimeout(10)
                connection, _ = listener.accept()
                connection.close()
            path.unlink()
            b.proc.kill()
            b.proc.wait()
        # One that never lets anyone in is named as what it is.
        b = back(start, s, "--take-over", thread)
        b.exit(2)
        require("open elsewhere" in b.text, f"{b.text!r}")


@detachable
def unnamed(begin, start):
    """A session that began with no profile named has one, and so has the way back."""
    s = begin(["One.", "Two."], profile=None)
    require("Profile freehand: the only one in " in s.text, f"{s.text[:300]!r}")
    thread, path = the_socket(s)
    connection, reply = ask(path, {"want": "status"})
    connection.close()
    require(reply["profile"] == "freehand", f"its process has {reply}")
    # With only a draft in it the session is in no file, and still says its profile.
    s.key("a draft")
    s.until("a draft")
    s.key(DETACH)
    s.exit()
    home = Path(s.env["SKEL_HOME"])
    began = f"Profile freehand: session {thread} started with it"
    # It runs, so a mistake that its profile's file has by now does not keep anyone out.
    file = home / "freehand.config.toml"
    own = file.read_text()
    file.write_text(own + "\nnot TOML")
    b = back(start, s, thread, profile=None)
    b.until(began, "a draft")
    b.key(DETACH)
    b.exit()
    file.write_text(own)
    (home / "other.config.toml").write_text(own)
    for arguments in ((), (thread,)):
        b = back(start, s, *arguments, profile=None)
        b.until(began, "a draft")
        b.key(DETACH)
        b.exit()
    b = back(start, s, profile=None)
    b.until("a draft")
    b.key("\r")
    b.until("One.", OVER)
    b.key(DETACH)
    b.exit()
    # Now it is saved, and the file says the same.
    b = back(start, s, profile=None)
    b.until(began, "One.")
    b.leave()
    gone(s)


CASES = {
    case.__name__: case
    for case in (
        response,
        command,
        alone,
        approval,
        key,
        second,
        crash,
        stop,
        signals,
        rest,
        early,
        versions,
        sandbox,
        alert,
        editor,
        unanswered,
        slow,
        no_answer,
        ending,
        begins,
        unnamed,
    )
}


if __name__ == "__main__":
    main(__doc__, CASES)
