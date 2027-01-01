"""Run `skel --ssh` through a stand-in for `ssh` that loses its connections.

The other machine is a second Skel home on this one, reached through a login
shell, a terminal and a PATH as `sshd` gives them (`skel_fake_ssh.py`). Each case
drops the connection at another moment and checks that the same session comes
back, with every command run once. No model, account or machine is contacted.
"""

import base64
import fcntl
import json
import os
import pty
import re
import select
import shutil
import signal
import subprocess
import sys
import time
import uuid
from pathlib import Path

from verify_skel_detach import (
    UUID,
    ask,
    ended,
    gone,
    once,
    slowly,
    sockets,
    the_socket,
)
from verify_skel_tui import (
    ESCALATED,
    OVER,
    READY,
    alive,
    main,
    require,
    run,
)

LOST = "Lost the connection to box"
# Words from before the connection was lost can come after a test's `forget`.
READY_AGAIN = re.compile(rf"(?s){LOST}.*{re.escape(READY)}")
# What brings a terminal back from anything the other machine was drawing, an editor included.
RECOVERY = (
    b"\x1b\\\x1b[?2026l\x1b[0m\x1b7\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l"
    b"\x1b[?1006l\x1b[?1l\x1b>\x1b7\x1b[r\x1b8"
)


class Far:
    """The other machine, and this one's `ssh` to it."""

    def __init__(self, start):
        self.start = start
        probe = start(["Unused."])
        probe.close()
        self.binary = probe.proc.args[0]
        self.root = root = probe.cwd.parent
        # The Skel home that the shared runner made is the other machine's.
        self.env = probe.env
        self.work = probe.cwd
        here = root / "here"
        (here / "bin").mkdir(parents=True)
        (here / "work").mkdir()
        # A profile of this machine's names a key, which `ssh` is not to have.
        (here / "home").mkdir()
        example = Path(__file__).parents[1] / "docs/skel/deepseek.config.toml"
        (here / "home/deepseek.config.toml").write_text(example.read_text())
        fake = here / "bin/ssh"
        source = Path(__file__).with_name("skel_fake_ssh.py")
        fake.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{source}" "$@"\n')
        fake.chmod(0o755)
        tools = root / "tools"
        tools.mkdir()
        (tools / "skel").symlink_to(self.binary)
        self.settings = {
            "shell": "/bin/sh",
            "path": f"{tools}:/usr/bin:/bin",
            "env": {
                name: self.env[name]
                for name in ("SKEL_HOME", "TMPDIR", "LANG", "NO_PROXY", "HTTP_PROXY")
            },
        }
        self.here = here
        self.near = {
            "HOME": str(here),
            "SKEL_HOME": str(here / "home"),
            "PATH": f"{here / 'bin'}:{self.env['PATH']}",
            "FAKE_SSH": str(root),
            "HOSTED_CHAT_API_KEY": "synthetic",
            "DEEPSEEK_API_KEY": "synthetic",
        }
        # What the detach helpers look for the sessions by.
        self.session = probe

    def go(
        self,
        script,
        *arguments,
        ready=True,
        host="box",
        cd=True,
        profile="freehand",
        **settings,
    ):
        (self.root / "ssh.json").write_text(json.dumps({**self.settings, **settings}))
        folder = ("--cd", str(self.work)) if cd else ()
        s = self.start(
            script,
            arguments=("--ssh", host, *folder, *arguments),
            env=self.near,
            cwd=self.here / "work",
            profile=profile,
        )
        if ready:
            s.until(READY)
        return s

    def drop(self, how="lost"):
        (self.root / "drop.new").write_text(how)
        (self.root / "drop.new").rename(self.root / "drop")

    def calls(self):
        """The commands that were run on the other machine."""
        log = self.root / "ssh.log"
        lines = [json.loads(line) for line in log.read_text().splitlines()]
        return [line[-1] for line in lines if "-t" in line]

    def connects(self, s, count):
        """Waits for that connection, the refused ones counted too. The pauses before it are over."""
        end = time.monotonic() + 20
        while (calls := len(self.calls())) < count:
            require(time.monotonic() < end, f"{calls} connections, not {count}")
            s.pump(0.05)

    def files(self):
        return list((Path(self.env["SKEL_HOME"]) / "sessions").rglob("*.jsonl"))


def over_ssh(case):
    def wrapped(start):
        sessions = []

        def plain(script, **options):
            sessions.append(start(script, **options))
            return sessions[-1]

        far = Far(plain)
        with ended(sessions):
            try:
                case(far)
            finally:
                (far.root / "over").touch()

    wrapped.__name__, wrapped.__doc__ = case.__name__, case.__doc__
    return wrapped


def same_session(far, count=None):
    """Every connection asked for the same session, and it has one file."""
    calls = far.calls()
    if count:
        require(len(calls) == count, f"{len(calls)} connections, not {count}")
    found = {re.findall(rf"session-id=({UUID})", call)[0] for call in calls}
    require(len(found) == 1, f"several sessions: {found}")
    files = far.files()
    require(len(files) == 1 and found.pop() in files[0].name, f"{files}")


@over_ssh
def command(far):
    """The connection drops during a command. It ran once, and its end is there."""
    s = far.go([run("echo ran >> ran.txt; sleep 2; echo printed"), "It ran."])
    s.say("run it")
    s.until("sleep 2")
    s.pump(0.3)
    s.forget()
    far.drop()
    s.until(LOST, "Retrying in 0.5s")
    s.until("╱ run it", "│ printed", "It ran.", OVER)
    s.pump(0.3)
    require((far.work / "ran.txt").read_text() == "ran\n", "the command ran again")
    require(len(s.server.requests) == 2, f"{len(s.server.requests)} requests")
    once(s, "It ran.")
    s.leave()
    same_session(far, 2)
    require("skel --ssh box --profile freehand resume " in s.text, "no way back")
    require((far.root / "leaked").read_text() == "", "ssh was given a credential")
    gone(far.session)
    # The end of whatever the lost connection was in the middle of.
    require(RECOVERY in s.raw, "the terminal was not brought back")
    s.raw = s.raw.replace(RECOVERY, b"")
    s.clean()


@over_ssh
def approval(far):
    """It drops while an approval waits. No key from before it is there again answers it."""
    s = far.go([run("echo yes >> yes.txt", **ESCALATED), "Allowed."])
    s.say("try")
    s.until("enter choose")
    s.forget()
    # The other machine's side of the lost connection is still there, and has the session.
    far.drop("dead")
    s.until(LOST)
    for _ in range(60):
        s.key("1")
        s.pump(0.02)
        if "Run this command?" in s.text:
            break
    s.key("1")
    s.until("Run this command?")
    s.pump(0.3)
    require(not (far.work / "yes.txt").exists(), "a key typed ahead approved a command")
    s.until("enter choose")
    s.key("1")
    s.until("Allowed.")
    require((far.work / "yes.txt").read_text() == "yes\n", "it did not run once")
    s.leave()
    same_session(far, 2)
    gone(far.session)


@over_ssh
def starting(far):
    """It drops again and again while the session starts. There is one session in the end."""
    s = far.go(["Here."], ready=False)
    for wait in (0.02, 0.1, 0.25):
        end = time.monotonic() + 10
        count = len(far.calls()) if (far.root / "ssh.log").exists() else 0
        while time.monotonic() < end and not (
            (far.root / "ssh.log").exists() and len(far.calls()) > max(count - 1, 0)
        ):
            s.pump(0.01)
        s.pump(wait)
        s.forget()
        far.drop()
        s.until(LOST)
        s.key("\r")
        count = len(far.calls())
        while len(far.calls()) == count:
            s.pump(0.01)
    s.until(READY_AGAIN)
    require(len(sockets(far.session)) == 1, f"{sockets(far.session)}")
    s.say("hello")
    s.until("Here.", OVER)
    require(len(s.server.requests) == 1, "the prompt was sent twice")
    s.leave()
    same_session(far)
    gone(far.session)


@over_ssh
def looks(far):
    """Ctrl+Z on a card cannot suspend anything there, and does not say to press Enter."""
    s = far.go([run("echo ran >> ran.txt", **ESCALATED), "Refused."])
    s.say("try")
    s.until("Run this command?", "enter choose")
    s.forget()
    s.key("\x1a")
    s.until("no ctrl+z over ssh")
    require("press enter" not in s.text, f"{s.text[-400:]!r}")
    s.key("\x1b")
    s.until("Refused.", "you said no", OVER)
    require(not (far.work / "ran.txt").exists(), "it ran")
    s.leave()


@over_ssh
def copies(far):
    """`/copy` asks this terminal. `/copy FILE` writes on the other machine, and says so."""
    answer = "Kept **there**."
    s = far.go([answer])
    s.say("one")
    s.until("Kept there.")
    s.forget()
    s.say("/copy")
    s.until("sent to your terminal · paste to check")
    asked = b"\x1b]52;c;" + base64.b64encode(answer.encode()) + b"\x07"
    require(s.raw.count(asked) == 1, f"the terminal was not asked: {s.raw[-300:]!r}")
    s.say("/copy out.md")
    s.until(f"wrote the last answer to ~/out.md on box, {len(answer)} characters")
    require((far.root / "out.md").read_text() == answer + "\n", "not the answer")
    here = [far.here / "out.md", far.here / "work/out.md", far.work / "out.md"]
    require(not any(path.exists() for path in here), "written somewhere else")
    s.forget()
    s.say("/copy out.md")
    s.until("not written: ~/out.md on box already exists")
    # The command is back, to be given another name.
    s.say("\x7f" * len("out.md") + "more.md")
    s.until("wrote the last answer to ~/more.md on box")
    # Who took the session over in a terminal of the other machine is told of no other one.
    thread, _ = the_socket(far.session)
    sat = far.start(
        ["Unused."],
        arguments=("--detachable", "resume", "--take-over", thread),
        env=far.env,
        cwd=far.work,
    )
    sat.until("Kept there.", READY)
    s.exit(1)
    sat.say("/copy there.md")
    sat.until(f"wrote the last answer to ~/work/there.md, {len(answer)} characters")
    # And who takes it from there over SSH is told, though it was not started so.
    s = far.go(["Unused."], "resume", "--take-over", thread)
    sat.exit(1)
    s.say("/copy last.md")
    s.until("wrote the last answer to ~/last.md on box")
    s.leave()


@over_ssh
def finished(far):
    """The turn ends and the session with it while nobody is there. It is resumed."""
    s = far.go([slowly(1, "The answer."), "More."], refused=[2, 3])
    s.say("a question")
    s.until("Working")
    s.forget()
    far.drop()
    s.until(LOST)
    gone(far.session)
    # The two logins that failed since the session was reached are tried again.
    s.until("Permission denied", "Retrying in 2s")
    s.until("╱ a question", "The answer.", "resumed", READY)
    s.say("and more")
    s.until("More.")
    s.leave()
    same_session(far, 4)
    # The list of what is there has the command for here, and it works.
    s = far.go(["Once more."], "sessions", ready=False, cd=False, profile=None)
    s.exit()
    listed = re.findall(rf"skel (--ssh box --profile freehand resume {UUID})", s.text)
    require("a question" in s.text and len(listed) == 1, f"{s.text[-600:]!r}")
    s = far.start(
        ["Once more."],
        arguments=listed[0].split(),
        env=far.near,
        cwd=far.here / "work",
        profile=None,
    )
    s.until("╱ a question", "The answer.", READY)
    s.leave()
    # What was said there finds it from here, with the same command.
    alone = {"ready": False, "cd": False, "profile": None}
    s = far.go(["Once more."], "sessions", "--find", "the ANSWER", **alone)
    s.exit()
    require(
        'that contain "the ANSWER"' in s.text and listed[0] in s.text, s.text[-600:]
    )
    s = far.go(["Once more."], "sessions", "--find", "it's $HOME", **alone)
    s.exit()
    require('no saved session contains "it\'s $HOME"' in s.text, f"{s.text[-600:]!r}")
    # A Skel there from before --find refuses it, and this one says why.
    old = far.root / "old"
    old.mkdir()
    (old / "skel").write_text(
        "#!/bin/sh\necho \"error: unexpected argument '--find' found\" >&2\nexit 2\n"
    )
    (old / "skel").chmod(0o755)
    path = f"{old}:/usr/bin:/bin"
    s = far.go(["Once more."], "sessions", "--find", "x", path=path, **alone)
    s.exit(2)
    require("the Skel on box did not accept --find" in s.text, f"{s.text[-600:]!r}")


@over_ssh
def latest(far):
    """`resume` alone finds the same session again, whatever ran there meanwhile."""
    s = far.go(["One.", "Two.", "Three."])
    s.say("first")
    s.until("One.", OVER)
    s.leave()
    s = far.go(["Two.", "Three.", "Two again."], "resume")
    s.until("╱ first", "resumed")
    s.forget()
    far.drop()
    s.until(LOST)
    # Another session is the latest by now.
    env = {**far.env, "TERM": "xterm-256color"}
    subprocess.run(
        [far.binary, "--profile", "freehand", "exec", "in between"],
        cwd=far.work,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        check=True,
        timeout=30,
    )
    s.key("\r")
    s.until("╱ first", READY)
    require("in between" not in s.text, "another session came back")
    s.leave()
    # By its ID it is found from any folder, but not opened in one that it is not of.
    thread = re.findall(rf"resume ({UUID})", s.text)[-1]
    s = far.go(["Unused."], "resume", thread, "--cd", "/", cd=False, ready=False)
    s.exit(2)
    require(f"belongs to {far.work}: resume it from there" in s.text, f"{s.text!r}")
    s = far.go(["Unused."], "resume", thread, cd=False)
    s.until("╱ first", READY)
    s.leave()


@over_ssh
def together(far):
    """Two connections come at nearly the same time. The later one gets the session."""
    s = far.go(["One.", "Two."])
    s.say("first")
    s.until("One.", OVER)
    s.leave()
    for wait in (0.0, 0.03, 0.06, 0.1, 0.15):
        s = far.go(["Two."], "resume", ready=False)
        while not (far.root / "ssh.log").exists() or not far.calls()[-1:]:
            s.pump(0.005)
        s.pump(0.05 + wait)
        # The other machine does not notice that the first one is gone.
        far.drop("dead")
        s.until(LOST)
        s.forget()
        s.key("\r")
        s.until("╱ first", READY)
        require(len(sockets(far.session)) == 1, f"{sockets(far.session)}")
        s.leave()
        gone(far.session)
        (far.root / "over").touch()
        time.sleep(0.15)
        (far.root / "over").unlink()
        (far.root / "ssh.log").unlink()


@over_ssh
def late(far):
    """A lost connection whose Skel starts only after the person left opens the session no more."""
    s = far.go(["One."])
    s.say("first")
    s.until("One.", OVER)
    s.forget()
    far.drop()
    s.until(LOST)
    s.until("╱ first", "One.", READY)
    s.leave()
    gone(far.session)
    same_session(far, 2)
    first = far.calls()[0]
    master, slave = pty.openpty()
    env = {"HOME": str(far.root), "PATH": far.settings["path"], "TERM": "xterm-256color", **far.settings["env"]}
    streams = {name: slave for name in ("stdin", "stdout", "stderr")}
    shell = [far.settings["shell"], "-c", first]
    lost = subprocess.Popen(shell, env=env, cwd=far.root, start_new_session=True, **streams)
    os.close(slave)
    shown, end = b"", time.monotonic() + 15
    try:
        while lost.poll() is None and time.monotonic() < end:
            if select.select([master], [], [], 0.05)[0]:
                try:
                    shown += os.read(master, 65536)
                except OSError:
                    # On Linux the terminal of a program that is gone cannot be read.
                    time.sleep(0.05)
        require(lost.poll() not in (None, 0), f"it has the session: {shown[-300:]!r}")
    finally:
        os.close(master)
        if lost.poll() is None:
            os.killpg(lost.pid, signal.SIGKILL)
        lost.wait()
    gone(far.session)


@over_ssh
def unfinished(far):
    """A worktree that was left half made is named, with what to do about it."""
    git = ["git", "-c", "user.name=t", "-c", "user.email=t@localhost"]
    for args in (
        ["add", "."],
        ["commit", "-qm", "first"],
        ["worktree", "add", "-q", "-b", "half", str(far.root / "half")],
        ["worktree", "lock", "--reason", "initializing", str(far.root / "half")],
    ):
        subprocess.run([*git, *args], cwd=far.work, env=far.env, check=True)
    began = time.monotonic()
    s = far.go(["Unused."], "--worktree", "half", ready=False)
    s.exit(2)
    require("worktree remove -f -f" in s.text, f"{s.text!r}")
    require(time.monotonic() - began < 10, "it waited for nothing")


@over_ssh
def moved(far):
    """Someone took the session to another terminal there. This one does not take it back."""
    s = far.go([slowly(6, "Late.")])
    s.say("wait")
    s.until("Working")
    thread, path = the_socket(far.session)
    s.forget()
    far.drop()
    s.until(LOST)
    word = {
        "want": "attach",
        "profile": "freehand",
        "take_over": True,
        "visitor": {"name": "someone", "visit": 1},
    }
    connection, reply = ask(path, word)
    require(reply["answer"] == "welcome", f"{reply}")
    s.key("\r")
    s.exit(2)
    require("open in another terminal" in s.text, f"{s.text[-400:]!r}")
    require(
        f"Resume: skel --ssh box --profile freehand resume {thread}" in s.text,
        s.text,
    )
    connection.close()


@over_ssh
def refused(far):
    """What cannot work ends at once, and says why."""
    s = far.go(["Unused."], ready=False, refused=[1])
    s.exit(2)
    require("Permission denied" in s.text and LOST not in s.text, f"{s.text!r}")
    require("could not open a session on box" in s.text, f"{s.text!r}")
    require(len(far.calls()) == 1, "a login that failed was tried again")
    # Also where ssh cannot say how far it got, and where it knows no such host.
    for settings, why in (
        ({"refused": [1], "own": True}, "Permission denied"),
        ({"unknown": True}, "Bad configuration option"),
    ):
        (far.root / "ssh.log").unlink()
        s = far.go(["Unused."], ready=False, **settings)
        s.exit(2)
        require(why in s.text and LOST not in s.text, f"{settings}: {s.text!r}")
    (far.root / "ssh.log").unlink(missing_ok=True)
    s = far.go(["Unused."], ready=False, path="/usr/bin:/bin")
    if shutil.which("skel", path="/usr/local/bin:/opt/homebrew/bin") is None:
        s.exit(127)
        require("could not find skel on this machine" in s.text, f"{s.text!r}")
    else:
        s.close()
    log = far.root / "ssh.log"
    log.unlink()
    s = far.go(["Unused."], profile="missing", ready=False)
    s.exit(2)
    require("missing profile" in s.text and LOST not in s.text, f"{s.text!r}")
    require(len(far.calls()) == 1, "a missing profile was tried again")
    log.write_text("")
    for host in ("-oProxyCommand=touch ran", "", "a b"):
        # As one word, or the parser takes the host for an option itself.
        s = far.start(
            ["Unused."],
            arguments=(f"--ssh={host}",),
            env=far.near,
            cwd=far.here / "work",
        )
        s.exit(2)
        require("is not a valid host name" in s.text, f"{host!r}: {s.text!r}")
    for arguments, why in (
        (("exec", "hi"), "--ssh works only with the terminal interface"),
        (("resume", str(the_id()), "hi"), "type the prompt once"),
        (("--plain",), "--ssh needs the terminal interface"),
    ):
        s = far.go(["Unused."], *arguments, ready=False)
        s.exit(2)
        require(why in s.text, f"{arguments}: {s.text!r}")
    require(log.read_text() == "", "ssh was started")


def the_id():
    return "01a2a86d-a56f-7eb0-94ef-e2dcfc594e04"


@over_ssh
def ends(far):
    """Leaving, quitting and stopping there are ends, and nothing is tried again."""
    s = far.go([slowly(3, "Done.")])
    s.say("wait")
    s.until("Working")
    s.key("\x11")
    s.exit()
    require("Stop:   skel --ssh box stop " in s.text, f"{s.text[-400:]!r}")
    thread, path = the_socket(far.session)
    s = far.go(["Unused."], "resume", thread)
    s.until("╱ wait")
    connection, _ = ask(path, {"want": "stop"})
    s.exit(130)
    connection.close()
    require(LOST not in s.text, "a session that was stopped was tried again")
    require("stopped by skel stop" in s.text, f"{s.text[-400:]!r}")

    # Ctrl+C while it waits leaves the session there.
    s = far.go([slowly(4, "Done.")])
    s.say("wait")
    s.until("Working")
    s.forget()
    far.drop()
    s.until(LOST)
    s.proc.send_signal(signal.SIGINT)
    s.exit(130)
    require("Resume: skel --ssh box --profile freehand resume " in s.text, s.text)
    require(sockets(far.session), "the session went too")

    # The command it printed ends the session.
    thread, _ = the_socket(far.session)
    s = far.start(
        ["Unused."],
        arguments=("--ssh", "box", "stop", thread),
        env=far.near,
        cwd=far.here / "work",
        profile=None,
    )
    s.exit()
    require(f"Stopped session {thread}" in s.text, f"{s.text!r}")
    gone(far.session)

    # Nobody is there to try for once the window is closed.
    s = far.go(["Unused."])
    far.drop()
    s.until(LOST)
    s.hang_up()
    require(s.proc.wait(timeout=10) == 130, "it goes on without a terminal")

    s = far.go(["Unused."])
    s.proc.send_signal(signal.SIGTERM)
    s.exit(130)


@over_ssh
def words(far):
    """A folder with an odd name arrives whole through each login shell."""
    odd = far.root / "it's a\\ dir! $HOME"
    odd.mkdir()
    far.work = odd
    config = Path(far.env["SKEL_HOME"]) / "config.toml"
    trust = f'[projects.{json.dumps(str(odd))}]\ntrust_level = "trusted"\n'
    config.write_text(config.read_text() + trust)
    tried = 0
    for name in ("sh", "bash", "zsh", "fish"):
        shell = shutil.which(name)
        if not shell:
            continue
        s = far.go([run(f"echo {name} >> ran.txt"), "Ran."], shell=shell)
        s.say("go")
        s.until("Ran.")
        s.leave()
        tried += 1
    ran = (odd / "ran.txt").read_text().split()
    require(len(ran) == tried and tried, f"{ran} of {tried}")


class Slow:
    """The next process of a session stops where Core reads the installation's ID: it has looked for
    a saved session, and does not have the session's lock yet."""

    def __init__(self, env):
        self.path = Path(env["SKEL_HOME"]) / "installation_id"
        self.path.write_text(str(uuid.uuid4()))
        self.held = self.path.open()
        fcntl.flock(self.held, fcntl.LOCK_EX)

    def waits(self):
        """The processes that are at the lock."""
        if sys.platform == "linux":
            file = f":{self.path.stat().st_ino}"
            rows = Path("/proc/locks").read_text().splitlines()
            rows = [row.split() for row in rows]
            return [int(row[5]) for row in rows if row[1] == "->" and file in row[6]]
        found = subprocess.run(
            ["lsof", "-F", "pR", self.path],
            check=False,
            capture_output=True,
            text=True,
        )
        # This process has the file open too, and so has each child of it until that one runs its
        # own program. The cases beside this one start some at any moment.
        rows = re.findall(r"^p(\d+)\nR(\d+)$", found.stdout, re.MULTILINE)
        own = str(os.getpid())
        return [int(pid) for pid, parent in rows if own not in (pid, parent)]

    def stops(self, timeout=10):
        """Waits until one is there, and keeps no later one waiting; which one it is."""
        end = time.monotonic() + timeout
        while not (found := self.waits()):
            require(time.monotonic() < end, "no process came to the installation's ID")
            time.sleep(0.02)
        fresh = self.path.with_name("fresh")
        fresh.write_text(self.path.read_text())
        fresh.replace(self.path)
        return found[0]

    def goes_on(self):
        self.held.close()


def lose(far, s, how):
    far.drop(how)
    s.until(LOST)
    s.forget()
    s.key("\r")


@over_ssh
def looks_once(far):
    """The first connection's process is slow. Meanwhile the second one's saved something and ended."""
    slow = Slow(far.env)
    s = far.go(["One.", "Two."], ready=False, refused=[3, 4])
    slow.stops()
    lose(far, s, "dead")
    s.until(READY)
    s.say("first")
    s.until("One.", OVER)
    s.forget()
    far.drop("lost")
    s.until(LOST)
    gone(far.session)
    slow.goes_on()
    far.connects(s, 5)
    s.until("╱ first", "One.", READY, timeout=8)
    s.leave()
    same_session(far)


@over_ssh
def no_lock(far):
    """The first connection's process goes on only once the second one's runs."""
    slow = Slow(far.env)
    s = far.go(["One.", "Two."], ready=False)
    first = slow.stops()
    lose(far, s, "dead")
    s.until(READY)
    slow.goes_on()
    # It finds that another one has the session, and ends.
    end = time.monotonic() + 10
    while alive(first) and time.monotonic() < end:
        s.pump(0.05)
    s.say("first")
    s.until("One.", OVER)
    lose(far, s, "lost")
    s.until("╱ first", "One.", READY, timeout=8)
    s.leave()
    same_session(far)


@over_ssh
def opening(far):
    """Another process has the session's lock as a later connection comes, and then frees it."""
    s = far.go(["One.", "Two."], refused=[2, 3])
    s.say("first")
    s.until("One.", OVER)
    thread, _ = the_socket(far.session)
    s.forget()
    far.drop("lost")
    s.until(LOST)
    gone(far.session)
    locks = Path(far.env["SKEL_HOME"]) / "thread-writer-locks"
    with (locks / f"{thread}.lock").open("a") as held:
        fcntl.flock(held, fcntl.LOCK_EX)
        s.until("Waiting for another process")
    s.until("╱ first", READY, timeout=8)
    s.leave()
    same_session(far)


@over_ssh
def changes_mind(far):
    """Ctrl+C while the session starts there, before it is drawn, is a stop and no lost connection."""
    # A login shell that waits for its command and then ends by the signal it got too. Some do and
    # some do not, so that this machine's own would not always show it.
    shell = far.root / "waits"
    shell.write_text(
        """#!/bin/sh
exec /bin/sh -c "trap 'trap - INT; kill -INT \\$\\$' INT
$2
exit \\$?"
"""
    )
    shell.chmod(0o755)
    slow = Slow(far.env)
    s = far.go(["Unused."], ready=False, shell=str(shell))
    slow.stops()
    s.key("\x03")
    s.exit(130)
    require(LOST not in s.text, f"a stop was tried again: {s.text!r}")
    require(len(far.calls()) == 1, f"{len(far.calls())} connections")
    slow.goes_on()
    gone(far.session)


@over_ssh
def takes_once(far):
    """Who took the session over does not take it again from a later process of it."""
    s = far.go(["One.", "Two."])
    s.say("first")
    s.until("One.", OVER)
    thread, _ = the_socket(far.session)
    s.leave()
    gone(far.session)
    refused = [len(far.calls()) + 2]
    s = far.go(["Two."], "resume", "--take-over", thread, refused=refused)
    s.until("╱ first")
    s.forget()
    far.drop()
    s.until(LOST)
    gone(far.session)
    other = far.start(
        ["Two."],
        arguments=("--detachable", "resume", thread),
        env=far.env,
        cwd=far.work,
    )
    other.until("╱ first", READY)
    s.forget()
    s.key("\r")
    s.until(LOST)
    s.key("\r")
    s.exit(2)
    require("open in another terminal" in s.text, f"{s.text[-400:]!r}")
    require(other.proc.poll() is None, "the session was taken from the other person")
    other.leave()
    gone(far.session)


@over_ssh
def unnamed(far):
    """Without a profile the other machine takes its own, each time the same."""
    s = far.go(["One.", "Two."], profile=None)
    require("Profile freehand: the only one in " in s.text, f"{s.text[:300]!r}")
    s.say("first")
    s.until("One.", OVER)
    s.forget()
    far.drop()
    s.until(LOST)
    s.until("╱ first", READY)
    require("Profile freehand" not in s.text, "said again to a connection made again")
    s.say("second")
    s.until("Two.", OVER)
    s.leave()
    same_session(far, 2)
    named = [call for call in far.calls() if "--profile" in call]
    require(not named, f"this machine named a profile: {named}")
    gone(far.session)


CASES = {
    case.__name__: case
    for case in (
        command,
        approval,
        starting,
        finished,
        looks,
        copies,
        latest,
        together,
        late,
        unfinished,
        moved,
        refused,
        ends,
        words,
        looks_once,
        no_lock,
        opening,
        changes_mind,
        takes_once,
        unnamed,
    )
}


if __name__ == "__main__":
    main(__doc__, CASES)
