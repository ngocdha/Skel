"""Speak with `skel --window` as the desktop window does, against a loopback model.

Each case starts the real binary, talks to it over its pipe and checks what the
model was sent, what ran and what is left once the pipe is gone. No model or
account is contacted. With `--claude` the
binary is a build with `claude-fixtures`, and it is checked how the account of a Claude seat is told.
"""

import contextlib
import json
import os
import queue
import shlex
import shutil
import signal
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from itertools import product
from pathlib import Path
from types import SimpleNamespace

import verify_skel_tui as tui
from verify_skel_tui import ESCALATED, alive, call, require, run

HELLO = {"hello": {"window": 14, "version": "test"}}
DEEPSEEK = {"service": "deepseek", "name": None, "url": None, "model": None, "chat": True, "key": False}
# The window takes these on a thread of its own, and what it starts inherits that they are blocked.
BLOCKED = {signal.SIGTERM, signal.SIGINT, signal.SIGHUP}
WAIT = "echo $$ > {0}.pid; echo ticking; exec sleep 60"
# The panel that comes with the window. Nobody has it before they put it into their home.
PANEL = Path(__file__).resolve().parents[1] / "desktop/panels/usage"
# Plays the window for an engine of its own, and says yes to the first question about a panel.
FORGER = """
import json, subprocess, sys
engine = subprocess.Popen([sys.argv[1], "--window"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
def say(message):
    engine.stdin.write(json.dumps(message).encode() + b"\\n")
    engine.stdin.flush()
say(json.loads(sys.argv[2]))
say({"open": {"profile": "freehand", "folder": sys.argv[3], "resume": None,
              "team_credits_disabled": False, "chatgpt_account": None}})
run = None
for line in engine.stdout:
    [(kind, own)] = json.loads(line).items()
    if kind == "opened":
        run = own["run"]
    elif kind == "event" and "ask" in own:
        ask = own["ask"]
        yes = {"id": ask["id"], "digest": ask["subject"]["extension"]["digest"], "allow": True}
        say({"do": {"run": run, "request": {"extension": yes}}})
        print("said yes", flush=True)
    elif kind == "panel" or run and "warning" in own:
        print("got", kind, json.dumps(own)[:200], flush=True)
        break
    elif kind == "over":
        print("over", own, flush=True)
"""


class Engine:
    """`skel --window`, and the window's side of its pipe."""

    def __init__(self, cli, root, server, hello=HELLO, env=None, cwd=None, stderr=None):
        self.env = {**json.loads((root / "env.json").read_text()), **(env or {})}
        self.root, self.server = root, server
        self.cwd = cwd or root / "work"
        self.errors = open(root / f"errors-{time.monotonic_ns()}", "w+b")
        binary = cli if isinstance(cli, str) else cli.binary
        before = signal.pthread_sigmask(signal.SIG_BLOCK, BLOCKED)
        try:
            self.process = subprocess.Popen(
                [binary, "--window"],
                cwd=root,
                env=self.env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=stderr or self.errors,
            )
        finally:
            signal.pthread_sigmask(signal.SIG_SETMASK, before)
        # As the helper that finds a command's process wants them.
        self.proc, self.found = self.process, []
        self.lines, self.seen, self.run = queue.Queue(), [], None
        self.reads = threading.Event()
        self.reads.set()
        threading.Thread(target=self._read, daemon=True).start()
        if hello:
            self.say(hello)
            self.until("hello")

    def _read(self):
        for line in self.process.stdout:
            self.reads.wait()
            self.lines.put(line)
        self.lines.put(None)

    def write(self, data):
        with contextlib.suppress(BrokenPipeError):
            self.process.stdin.write(data)
            self.process.stdin.flush()

    def say(self, message):
        self.write(json.dumps(message).encode() + b"\n")

    def do(self, request, run=None):
        self.say({"do": {"run": run or self.run, "request": request}})

    def open(self, resume=None, profile="freehand", **more):
        wants = {
            "profile": profile,
            "folder": str(self.cwd),
            "resume": resume,
            "team_credits_disabled": False,
            "chatgpt_account": None,
        }
        self.say({"open": wants | more})
        opened = self.until("opened")
        self.run = opened["run"]
        return opened["session"]

    def answer(self, id, allow, why=None, lasting=False, run=None):
        own = {"id": id, "allow": allow, "lasting": lasting, "why": why}
        self.do({"answer": own}, run)

    def allow(self, ask, allow=True, digest=None):
        """Answers a question about an extension, which names what was shown."""
        digest = digest or ask["subject"]["extension"]["digest"]
        self.do({"extension": {"id": ask["id"], "digest": digest, "allow": allow}})

    def next(self, timeout=20):
        """The next message; None once the pipe is closed. Every line has to be one."""
        try:
            line = self.lines.get(timeout=timeout)
        except queue.Empty:
            raise RuntimeError(f"nothing came; last: {self.seen[-6:]} {self.stderr()}") from None
        if line is None:
            return None
        require(line.endswith(b"\n"), f"a line was cut off: {line!r}")
        message = json.loads(line)
        [(kind, own)] = message.items()
        if kind == "event":
            kind, own = (own, None) if isinstance(own, str) else next(iter(own.items()))
        self.seen.append((kind, own))
        return kind, own

    def until(self, kind, test=lambda own: True, timeout=20):
        deadline = time.monotonic() + timeout
        while True:
            message = self.next(max(0.1, deadline - time.monotonic()))
            require(message, f"the engine left before {kind}: {self.seen[-6:]} {self.stderr()}")
            if message[0] == kind and test(message[1]):
                return message[1]

    def ran(self, timeout=20):
        """What the command of a turn printed, once both are over. The command ends last if something
        that it started lives on for a moment."""
        deadline = time.monotonic() + timeout
        output, ended = None, False
        while output is None or not ended:
            message = self.next(max(0.1, deadline - time.monotonic()))
            require(message, f"the engine left before the end: {self.seen[-6:]} {self.stderr()}")
            kind, own = message
            if kind == "finished" and "ran" in own["finish"]:
                output = own["finish"]["ran"]["output"]
            ended = ended or kind == "turn_ended"
        return output

    def pump(self, seconds):
        """Takes what comes in the meantime."""
        end = time.monotonic() + seconds
        while (left := end - time.monotonic()) > 0:
            with contextlib.suppress(queue.Empty):
                self.lines.put(self.lines.get(timeout=left))
                time.sleep(min(left, 0.02))

    def rest(self, timeout=25):
        """Every message until the pipe is closed."""
        out = []
        while message := self.next(timeout):
            out.append(message)
        return out

    def stderr(self):
        self.errors.flush()
        return Path(self.errors.name).read_text(errors="replace")[-2000:]

    def ends(self, code, timeout=25):
        require(self.process.wait(timeout) == code, f"ended with {self.process.returncode}")

    def leave(self):
        self.process.stdin.close()

    def pid_in(self, name, timeout=10):
        return tui.pid_in(self, name, timeout)

    def sent(self, kind):
        requests = self.server.requests
        return [item for request in requests for item in request["input"] if item["type"] == kind]

    def close(self):
        if self.process.poll() is None:
            self.process.kill()
        self.process.wait()


def gone(pid, what, timeout=20):
    end = time.monotonic() + timeout
    while alive(pid) and time.monotonic() < end:
        time.sleep(0.05)
    require(not alive(pid), f"{what} still runs")


def made(engine, name):
    return (engine.cwd / name).exists()


def said_hello(start):
    e = start(["Hi."], hello=None)
    e.say({"hello": {"window": 1, "version": "9"}})
    over = e.until("over")
    require("are different versions" in over["error"], over)
    e.ends(2)
    e = start(["Hi."], hello=None)
    e.say({"look": {"folder": None, "most": 1}})
    require("say hello" in e.until("over")["error"], "it answered without a hello")
    # One that only had questions ends well, and one that said nothing too.
    for hello in (HELLO, None):
        e = start(["Hi."], hello=hello)
        e.leave()
        require([kind for kind, _ in e.rest()] in ([], ["hello"]), e.seen)
        e.ends(0)


def looks(start):
    e = start(["Done."])
    home = Path(e.env["SKEL_HOME"])
    (home / "broken.config.toml").write_text("model = [\n")
    (home / "keyed.config.toml").write_text(
        'model = "m"\nmodel_provider = "own"\n[model_providers.own]\nname = "own"\n'
        'base_url = "http://127.0.0.1:1/v1"\nwire_api = "responses"\nenv_key = "NO_SUCH_KEY"\n'
    )
    # The provider says what is to be confirmed, and the file's name does not.
    (home / "claude.config.toml").write_text((home / "freehand.config.toml").read_text())
    guide = Path(__file__).resolve().parents[1] / "docs/skel"
    for name, source in (("opus", "claude"), ("plan", "chatgpt")):
        text = (guide / f"{source}.config.toml").read_text()
        (home / f"{name}.config.toml").write_text(text)
    (home / "folder.config.toml").mkdir()
    e.say({"look": {"folder": None, "most": 5}})
    own = e.until("home")
    names = [profile["name"] for profile in own["profiles"]]
    require(names == ["broken", "claude", "freehand", "keyed", "opus", "plan"], names)
    broken, claude, freehand, _, opus, plan = own["profiles"]
    require(broken["fault"] and not freehand["fault"], own)
    require(freehand["model"] == "fixture-model", freehand)
    require(claude["confirms"] == "nothing", claude)
    require(opus["confirms"] == "team_credits", opus)
    require(plan["confirms"] == "chatgpt_account", plan)
    require(own["sessions"] == [] and not own["more"], own)
    e.say({"check": {"profile": "keyed"}})
    e.say({"check": {"profile": "freehand"}})
    keyed, free = e.until("standing"), e.until("standing")
    require(keyed["standing"] == {"none": {"missing": "NO_SUCH_KEY", "saved": False}}, keyed)
    require(free["standing"] == {"none": {"missing": None, "saved": False}}, free)
    # It can still open a session, which another one then finds.
    e.open()
    e.do({"say": "remember me"})
    e.until("turn_ended")
    other = start(["Done."])
    other.say({"look": {"folder": str(other.cwd), "most": 5}})
    [listed] = other.until("home")["sessions"]
    require(listed["asked"] == "remember me" and listed["busy"], listed)
    require(listed["profile"] == "freehand" and listed["folder"] == str(e.cwd), listed)
    other.say({"open": {
        "profile": "freehand", "folder": listed["folder"], "resume": listed["id"],
        "team_credits_disabled": False, "chatgpt_account": None,
    }})
    require("open elsewhere" in other.until("over")["error"], other.seen)
    e.do("quit")
    require(e.until("over") == {"code": 0, "error": None}, e.seen)
    e.ends(0)
    third = start(["Done."])
    third.say({"look": {"folder": "/", "most": 5}})
    require(third.until("home")["sessions"] == [], "a session of another folder")
    third.say({"look": {"folder": None, "most": 5}})
    require(not third.until("home")["sessions"][0]["busy"], "it is over")


def adds(start):
    e = start(["Done."])
    home = Path(e.env["SKEL_HOME"])
    (home / "freehand.config.toml").unlink()
    e.say({"look": {"folder": None, "most": 5}})
    require(e.until("home")["profiles"] == [], "a profile is left")
    # What runs on this machine is not known here, but it is told in this shape and quickly.
    e.say("search")
    for own in e.until("found"):
        require(own["base"].startswith("http://127.0.0.1:") and own["name"], own)
    gone = {"local": {"base": "http://127.0.0.1:1/v1", "model": "m"}}
    far = {"local": {"base": "https://example.com/v1", "model": "m"}}
    for wanted, why in ((gone, "could not reach"), (far, "on this machine")):
        e.say({"add": wanted})
        added = e.until("added")
        require(why in added["refused"]["why"], added)
    require(not list(home.glob("*.config.toml")), "it wrote one all the same")
    e.say({"add": {"service": DEEPSEEK}})
    e.say({"add": {"service": DEEPSEEK}})
    names = [e.until("added")["profile"]["name"] for _ in range(2)]
    require(names == ["deepseek", "deepseek-2"], names)
    own = home / "deepseek.config.toml"
    require(own.stat().st_mode & 0o777 == 0o600, "others can read it")
    e.say({"look": {"folder": None, "most": 5}})
    profiles = e.until("home")["profiles"]
    require([own["name"] for own in profiles] == names, profiles)
    require(profiles[0]["model"] == "deepseek-flash" and not profiles[0]["fault"], profiles)
    e.say({"check": {"profile": "deepseek"}})
    told = e.until("standing")["standing"]
    require(told == {"none": {"missing": "DEEPSEEK_API_KEY", "saved": False}}, told)
    require(not e.server.requests, "it asked a model")
    e.leave()
    e.ends(0)


def git(e, *words, cwd=None):
    """What the person does with Git in a terminal of their own."""
    own = ["git", "-c", "user.name=t", "-c", "user.email=t@localhost", *words]
    done = subprocess.run(own, cwd=cwd or e.cwd, env=e.env, check=True, stdout=subprocess.PIPE)
    return done.stdout.decode()


def repository(e):
    git(e, "init", "-q")
    git(e, "symbolic-ref", "HEAD", "refs/heads/main")
    git(e, "config", "maintenance.auto", "false")
    git(e, "add", "-A")
    git(e, "commit", "-qm", "first", "--allow-empty")


def picks(start):
    """A new session in a worktree of its own, with another model of its provider. It keeps both."""
    e = start(["Done.", "Again."])
    repository(e)
    e.say({"models": {"profile": "freehand"}})
    models = e.until("models")["models"]
    require(models and models[0]["id"] == "fixture-model", models)
    session = e.open(model="another-model", worktree="Fix the test, please")
    folder = Path(session["cwd"])
    require(folder != e.cwd and (folder / ".git").is_file(), f"no worktree: {folder}")
    require("ref: refs/heads/skel/fix-the-test-please" in _head(folder), _head(folder))
    require(session["model"] == "another-model", session["model"])
    # What it does is done there, and the folder of the project stays as it was.
    e.do({"say": "go"})
    e.until("turn_ended")
    require(e.server.requests[-1]["model"] == "another-model", "it asked the profile's own model")
    e.do("quit")
    e.ends(0)
    again = start(["Again."])
    again.cwd = folder
    session = again.open(resume=session["thread_id"])
    require(session["resumed"] and session["model"] == "another-model", session["model"])
    again.do({"say": "more"})
    again.until("turn_ended")
    require(again.server.requests[-1]["model"] == "another-model", "it goes on with another model")
    again.do("quit")
    again.ends(0)


def _head(folder):
    own = (folder / ".git").read_text().removeprefix("gitdir:").strip()
    return (folder / own / "HEAD").read_text()


def compares(start):
    """What differs in the folder is told while a turn runs, and since the same commit after a resume."""
    write = "printf uno > a.txt; mkdir new; echo x > 'new/odd  name'; printf 'a\\0b' > bin; rm gone; "
    e = start([run(write + WAIT.format("cmd"), "call_1"), "Never."])
    for name in ("a.txt", "gone"):
        (e.cwd / name).write_text("one\n")
    repository(e)

    def compared(own):
        own.say({"compare": {"run": own.run}})
        told = own.until("compared")
        shown = {str(Path(one["path"]).relative_to(own.cwd)): one["edit"] for one in told["changes"]}
        return told, shown

    def more(seconds=0.5):
        """How many answers come after this."""
        e.pump(seconds)
        return sum("compared" in json.loads(line) for line in list(e.lines.queue))

    session = e.open()
    told, shown = compared(e)
    require(shown == {} and told["fault"] is None and told["apart"] is None, told)
    require(told["git"]["head"] == "main" and told["git"]["changed"] == 0, told["git"])
    e.say({"compare": {"run": "another"}})
    require(more() == 0, "it answers a question for another engine")
    e.do({"say": "go"})
    e.pid_in("cmd")
    # The command still runs, and the answers of the session go on.
    told, shown = compared(e)
    pid = shown.pop("cmd.pid")
    require(set(pid) == {"added"}, pid)
    end = "\\ No newline at end of file\n"
    require(shown == {
        "a.txt": {"changed": f"@@ -1 +1 @@\n-one\n+uno\n{end}"},
        "gone": {"removed": "one\n"},
        "new/odd  name": {"added": "x\n"},
    }, shown)
    require(told["untold"] == [str(e.cwd / "bin")], told["untold"])
    require(told["git"]["changed"] == 2 and told["git"]["untracked"] == 3, told["git"])
    # Those that wait get one answer. How many wait depends on how quick the machine is.
    question = json.dumps({"compare": {"run": e.run}}).encode() + b"\n"
    e.write(question * 20)
    e.until("compared")
    count = more(1.5)
    require(count <= 5, f"{count} more answers to 20 questions at once")
    e.do("interrupt")
    e.until("turn_ended")
    e.do("quit")
    e.rest()
    e.ends(0)
    # The person commits it. Since the session began it differs all the same.
    git(e, "add", "-A")
    git(e, "commit", "-qm", "theirs")
    again = start([])
    again.open(resume=session["thread_id"])
    told, after = compared(again)
    after.pop("cmd.pid")
    require(after == shown and told["git"]["changed"] == 0, told)
    # Whoever leaves in the middle of a question waits for no answer.
    for _ in range(3):
        again.say({"compare": {"run": again.run}})
    again.do("quit")
    require(again.rest()[-1][0] == "over", again.seen[-3:])
    again.ends(0)


def goes_back(start):
    """A session goes on from before a turn, in a new session, and the old one stays whole. The files
    go back by a look that names what cannot."""
    patch = "*** Begin Patch\n*** Update File: a.txt\n@@\n-one\n+two\n*** End Patch"
    e = start([
        "First answer.",
        call("apply_patch", {"patch": patch}, "call_1"),
        run("touch made", "call_2"),
        "Second answer.",
    ])
    (e.cwd / "a.txt").write_text("one\n")
    repository(e)
    e.say({"find": {"words": "first question"}})
    require(e.until("saying")["sessions"] == [], "it found what nobody said yet")
    session = e.open()
    for words in ("The first question", "The second question"):
        e.do({"say": words})
        e.until("turn_ended")
    require((e.cwd / "a.txt").read_text() == "two\n", "nothing was patched")
    e.say({"points": {"run": e.run}})
    points = e.until("points")
    require([own["said"] for own in points] == ["The first question", "The second question"], points)
    second = points[1]
    require((second["files"], second["commands"]) == (1, 1), second)

    # It says first what stays, and a yes to another look is none.
    e.say({"back": {"run": e.run, "turn": second["turn"]}})
    back = e.until("back")
    require(back["files"] == ["a.txt"] and back["commands"] == ["touch made"], back)
    require(
        any(own.startswith("made has changed since") for own in back["stays"]),
        back["stays"],
    )
    restore = {"run": e.run, "turn": second["turn"], "digest": "other"}
    e.say({"restore": restore})
    require(e.until("restored")["why"], "a yes to something else counted")
    e.say({"restore": restore | {"digest": back["digest"]}})
    require(e.until("restored")["why"] is None, "the files did not go back")
    require((e.cwd / "a.txt").read_text() == "one\n" and (e.cwd / "made").exists(), "other files went")

    # The new session has the first turn and nothing of the second, while the old one is still open.
    before = len(e.server.requests)
    other = start(["Another answer."])
    other.cwd = e.cwd
    fork = {"session": session["thread_id"], "before": second["turn"]}
    forked = other.open(fork=fork)
    require(forked["thread_id"] != session["thread_id"], "it is the same session")
    said = [next(iter(own.values())) for own in forked["earlier"]]
    require(said == ["The first question", "First answer."], said)
    other.do({"say": "Another second question"})
    other.until("turn_ended")
    sent = json.dumps(other.server.requests[-1]["input"])
    require("First answer." in sent and "Another second question" in sent, "it lost the first turn")
    require("The second question" not in sent and "call_1" not in sent, "it has the second turn")
    require(len(e.server.requests) == before or e.server is other.server, "the old one went on")
    other.do("quit")
    other.ends(0)

    # One beside it takes all that is over, and writes nothing.
    beside = start([run("touch beside", "call_9"), "Beside."])
    beside.cwd = e.cwd
    own = beside.open(fork={"session": session["thread_id"], "before": None}, aside=True)
    require(own["read_only"] and own["earlier"] == [] and own["file"] is None, own)
    beside.do({"say": "What was that?"})
    beside.until("turn_ended")
    require("Second answer." in json.dumps(beside.server.requests[-1]["input"]), "it knows nothing")
    require(not (e.cwd / "beside").exists(), "it wrote a file")
    beside.do("quit")
    beside.ends(0)

    # From before the first turn there is nothing to take along.
    anew = start(["Anew."])
    anew.cwd = e.cwd
    own = anew.open(fork={"session": session["thread_id"], "before": points[0]["turn"]})
    require(own["earlier"] == [], own["earlier"])
    anew.do({"say": "Begin again"})
    anew.until("turn_ended")
    require("first question" not in json.dumps(anew.server.requests[-1]["input"]), "it kept a turn")
    anew.do("quit")
    anew.ends(0)
    e.do({"say": "go on"})
    e.until("turn_ended")
    e.do("quit")
    e.ends(0)

    # The new one is resumed like any other.
    again = start(["Resumed."])
    again.cwd = e.cwd
    own = again.open(resume=forked["thread_id"])
    require(len(own["earlier"]) == 4, own["earlier"])
    again.do({"say": "And then?"})
    again.until("turn_ended")
    again.do("quit")
    again.ends(0)

    # What they said and used is found on the disk, and what came along is counted once.
    last = start([])
    last.say({"find": {"words": "another SECOND question"}})
    found = last.until("saying")
    require([own["id"] for own, _ in found["sessions"]] == [forked["thread_id"]], found)
    last.say({"spend": {"days": 7}})
    spent = last.until("spending")
    require(spent["sessions"] == 3 and not spent["cut"], spent)
    count = sum(row["requests"] for row in spent["rows"])
    require(count == 8, f"{count} requests: {spent}")
    out = last.root / "said.md"
    last.say({"export": {"session": forked["thread_id"], "file": str(out)}})
    require(last.until("exported")["why"] is None, "nothing was written")
    text = out.read_text()
    require("## You\n\nAnother second question\n\n## Skel\n\nAnother answer." in text, text)
    last.say({"export": {"session": forked["thread_id"], "file": str(out)}})
    require("already" in last.until("exported")["why"], "it wrote over a file")
    last.leave()
    last.ends(0)


def commits(start):
    """What is committed is what was shown, on the branch that was shown."""
    e = start([])
    (e.cwd / "a.txt").write_text("one\n")
    repository(e)
    git(e, "config", "user.name", "Ada")
    git(e, "config", "user.email", "ada@localhost")
    e.open()
    (e.cwd / "a.txt").write_text("two\n")

    def shown():
        e.say({"compare": {"run": e.run}})
        return e.until("compared")["uncommitted"]

    own = shown()
    require(own["branch"] == "main" and len(own["files"]) == 1 and not own["blocked"], own)
    wanted = {"branch": "main", "head": own["head"], "fresh": "topic", "message": "Two",
              "files": own["files"]}
    (e.cwd / "a.txt").write_text("three\n")
    e.say({"commit": {"run": e.run, "commit": wanted}})
    require(
        "has changed since" in e.until("committed")["refused"]["why"],
        "it took what nobody saw",
    )
    e.say({"commit": {"run": e.run, "commit": wanted | {"files": shown()["files"]}}})
    done = e.until("committed")["done"]
    require(done["branch"] == "topic" and done["note"] is None, done)
    require(git(e, "log", "-1", "--format=%an %s", "topic") == "Ada Two\n", "another commit")
    own = shown()
    require(own["files"] == [] and own["branches"] == ["main"], own)
    e.say({"switch": {"run": e.run, "head": own["head"], "branch": "main"}})
    require(e.until("committed")["switched"]["files"] == 1, "it went nowhere")
    require((e.cwd / "a.txt").read_text() == "one\n", "the files are of the other branch")
    e.do("quit")
    e.ends(0)


def brings(start):
    """The work of a worktree goes back into the main checkout, on a yes to that very work."""
    hides = "ls {0}/brought && echo SEEN; echo 'gitdir: /nowhere' > .git || echo KEPT; "
    write = "echo uno > a.txt; mkdir -p new; echo x > new/x; ln -s /etc new/etc; "
    e = start([
        lambda _request: run(write + hides.format(e.env["SKEL_HOME"]), "call_1"),
        "One.",
        run("echo due > a.txt; echo y > new/y; " + WAIT.format("cmd"), "call_2"),
        "Never.",
    ])
    work = e.cwd
    for name in ("a.txt", "mine.txt"):
        (work / name).write_text("one\n")
    repository(e)
    (work / "mine.txt").write_text("not committed\n")

    def kept():
        """All that Git has of the repository, but for the objects."""
        files = [own for own in (work / ".git").rglob("*") if own.is_file()]
        return {own: own.read_bytes() for own in files if "objects" not in own.parts}

    def compared():
        e.say({"compare": {"run": e.run}})
        return e.until("compared")

    def bring(digest):
        e.say({"bring": {"run": e.run, "digest": digest}})
        return e.until("brought")

    e.cwd = Path(e.open(worktree="Fix it")["cwd"])
    apart = compared()["apart"]
    require(apart["into"] == str(work) and apart["branch"] == "main", apart)
    require("nothing new" in apart["blocked"] and apart["files"] == 0, apart)
    e.do({"say": "go"})
    finish = e.ran()
    require("SEEN" not in finish and "KEPT" in finish, finish)
    before = kept()
    told = compared()
    names = [str(Path(own["path"]).relative_to(e.cwd)) for own in told["changes"]]
    require(names == ["a.txt", "new/etc", "new/x"], names)
    apart = told["apart"]
    require(apart["blocked"] is None and apart["files"] == 3 and len(apart["digest"]) == 64, apart)
    e.say({"bring": {"run": "another", "digest": apart["digest"]}})
    refused = bring("0" * 64)["refused"]["why"]
    require("changed since you looked at it" in refused, refused)
    require((work / "a.txt").read_text() == "one\n", "it was brought without a yes")
    done = bring(apart["digest"])
    require(done == {"done": {"into": str(work), "files": 3}}, done)
    require((work / "a.txt").read_text() == "uno\n" and (work / "new/etc").is_symlink(), done)
    require("nothing new" in bring(apart["digest"])["refused"]["why"], e.seen[-1])
    # In the middle of a turn, and only what is new.
    e.do({"say": "go on"})
    e.pid_in("cmd")
    apart = compared()["apart"]
    done = bring(apart["digest"])
    require(done["done"]["files"] == apart["files"] == 3, (done, apart))
    require((work / "a.txt").read_text() == "due\n" and (work / "new/y").exists(), done)
    require(kept() == before, "the repository was written")
    require((work / "mine.txt").read_text() == "not committed\n", "their own work is gone")
    status = git(e, "status", "--porcelain", "--untracked-files=all", cwd=work).splitlines()
    new = ["?? cmd.pid", "?? new/etc", "?? new/x", "?? new/y"]
    require(status == [" M a.txt", " M mine.txt", *new], status)
    e.do("quit")
    e.ends(0)


def keys(start):
    """A key goes to its place, and no word of the engine has it."""
    e = start([])
    home = Path(e.env["SKEL_HOME"])
    e.say({"add": {"service": DEEPSEEK}})
    e.until("added")
    for key, saved in (("sk-with space", False), ("sk-fixture", True)):
        e.say({"key": {"profile": "deepseek", "key": key}})
        kind, own = e.next()
        require(kind == ("standing" if saved else "refused"), own)
        require(key not in json.dumps(own), "it repeats the key")
    env = home / ".env"
    require("DEEPSEEK_API_KEY='sk-fixture'" in env.read_text(), "the key is not saved")
    require(env.stat().st_mode & 0o777 == 0o600, "others can read the key")
    for way, more in (("sign_in", {}), ("sign_out", {"login": "nothing", "label": None})):
        e.say({way: {"profile": "deepseek"} | more})
        require("no login" in e.until("refused")["why"], f"{way} without a login")
    e.leave()
    e.ends(0)
    # The next engine has it in its environment, and knows better once it is removed.
    e = Engine(e.process.args[0], e.root, e.server, cwd=e.cwd)

    def stands():
        e.say({"check": {"profile": "deepseek"}})
        return e.until("standing")["standing"]["none"]

    require(stands() == {"missing": None, "saved": True}, e.seen[-1])
    e.say({"forget": {"profile": "deepseek", "key": "DEEPSEEK_API_KEY"}})
    require(e.until("left") == {"profile": "deepseek", "note": None}, e.seen[-1])
    require("sk-fixture" not in env.read_text(), "the key is still saved")
    require(stands() == {"missing": "DEEPSEEK_API_KEY", "saved": False}, e.seen[-1])
    e.say({"forget": {"profile": "deepseek", "key": "DEEPSEEK_API_KEY"}})
    require("is not in .env" in e.until("refused")["why"], e.seen[-1])
    e.leave()
    e.ends(0)
    # One of the person's own environment is used, and is not Skel's to remove.
    env_file = e.root / "env.json"
    env_file.write_text(json.dumps(json.loads(env_file.read_text()) | {"DEEPSEEK_API_KEY": "sk-own"}))
    e = Engine(e.process.args[0], e.root, e.server, cwd=e.cwd)
    require(stands() == {"missing": None, "saved": False}, e.seen[-1])
    e.leave()
    e.ends(0)


def project(start):
    """The window gets the warning of the start, and the session keeps the user's permissions."""
    e = start(["Done."])
    (e.cwd / ".codex").mkdir()
    settings = 'approval_policy = "never"\nmodel_instructions_file = "/nowhere"\n'
    (e.cwd / ".codex/config.toml").write_text(settings)
    session = e.open()
    told = [note for note in session["notes"] if "Not applied: approval_policy" in note]
    require(len(told) == 1 and session["approvals"] == "on-request", session)
    ignored = [note for note in session["notes"] if ": model_instructions_file." in note]
    require(len(ignored) == 1, session)
    e.do({"say": "hello"})
    e.until("turn_ended")
    require(not e.sent("warning"), "told twice")
    e.do("quit")
    e.until("over")
    e.ends(0)


def turn(start):
    e = start([
        run("cat; echo to-stdout; echo noise > /proc/$PPID/fd/1; echo made > b.txt", "call_1"),
        "Both are done.",
    ])
    session = e.open()
    require(session["model"] == "fixture-model" and session["cwd"] == str(e.cwd), session)
    require(not session["resumed"] and session["sandbox"] == "workspace-write", session)
    e.do({"say": "go\nnow"})
    require(e.until("heard") == "go\nnow", e.seen)
    finish = e.until("finished")["finish"]["ran"]
    # Nothing came to the command by its input, and what it printed is in its own event.
    require("to-stdout" in finish["output"] and made(e, "b.txt"), finish)
    require(e.until("answer") == "Both are done.", e.seen)
    require(e.until("turn_ended")["end"] == "done", e.seen)
    e.do("quit")
    require(e.rest()[-1] == ("over", {"code": 0, "error": None}), e.seen)
    e.ends(0)
    again = start(["Again."])
    session = again.open(resume=session["thread_id"])
    said = [{"person": "go\nnow"}, {"model": "Both are done."}]
    require(session["resumed"] and session["earlier"] == said, session)
    require(session["thread_id"] and again.run != e.run, "the run has the name of the last")
    again.do({"say": "more"})
    again.until("answer", lambda text: text == "Again.")


def approvals(start):
    names = ["one", "two", "three", "four"]
    e = start([
        *[run(f"echo x > {name}.txt", f"call_{name}", **ESCALATED) for name in names],
        "Understood.",
    ])
    e.open()
    e.do({"say": "try"})
    ask = e.until("ask")
    # Not for this run, not this question, and a yes that no window can say.
    e.answer(ask["id"], True, run="another")
    e.answer(ask["id"] + 1, True)
    time.sleep(0.5)
    require(not made(e, "one.txt"), "a stale yes ran a command")
    e.answer(ask["id"], True)
    second = e.until("ask")
    require(made(e, "one.txt") and second["id"] != ask["id"], second)
    # The first question again, and twice.
    e.answer(ask["id"], True)
    e.answer(ask["id"], True)
    time.sleep(0.5)
    require(not made(e, "two.txt"), "a yes to one command ran the next")
    e.answer(second["id"], False, why="use a file")
    third = e.until("ask")
    require("use a file" in json.dumps(e.sent("function_call_output")), "the reason was lost")
    # No and then yes: the first counts.
    e.answer(third["id"], False)
    e.answer(third["id"], True)
    fourth = e.until("ask")
    require(not made(e, "three.txt"), "a no was turned into a yes")
    e.do("interrupt")
    e.until("turn_ended", lambda own: own["end"] == "stopped")
    e.answer(fourth["id"], True)
    time.sleep(0.5)
    require(not made(e, "two.txt") and not made(e, "four.txt"), "a late yes ran a command")


def approved(home):
    """The records of what the person approved. Their folder can be there without one."""
    return list(Path(home, "extension-approvals/records").glob("*"))


def panels(start):
    """A panel is handed over once the person said yes to what they were shown, and to nothing else."""
    e = start(["One.", "Two."])
    home = Path(e.env["SKEL_HOME"])
    folder = home / "extensions/panel/usage"
    shutil.copytree(PANEL, folder)
    script = (folder / "panel.js").read_text()

    def begins(*answers):
        own = start(list(answers))
        own.open()
        return own

    def loaded(own):
        """The panels that were handed over by the end of a turn, which is some time later."""
        own.do({"say": "go on"})
        own.until("turn_ended")
        return [panel for kind, panel in own.seen if kind == "panel"]

    e.open()
    ask = e.until("ask")
    require(ask["title"] == "Load the panel usage?", ask)
    require(["allows", "see what the session used, and its limits\ndraw a panel in the desktop window"]
            in ask["facts"], ask["facts"])
    shown = {own["path"]: own["edit"] for own in ask["subject"]["extension"]["changes"]}
    require(shown["panel.js"] == {"added": script} and len(shown) == 2, shown)
    # A yes to a command that has its number, and one that names another digest.
    e.answer(ask["id"], True)
    require(not loaded(e), "an answer about a turn loaded a panel")
    e.allow(ask, digest="0" * 64)
    e.allow(ask)
    require(not loaded(e) and not approved(home), "a yes to something else loaded a panel")
    # The end of a turn does not take the question away, and a no is not turned into a yes.
    e = begins("One.", "Two.")
    ask = e.until("ask")
    require(not loaded(e), "a panel was loaded without a yes")
    e.allow(ask, allow=False)
    e.allow(ask)
    require(not loaded(e) and not approved(home), "a no loaded a panel")
    # What is loaded is what was shown, whatever the folder holds by then.
    e = begins("One.")
    ask = e.until("ask")
    (folder / "panel.js").write_text("return [{ text: 'another' }]")
    e.allow(ask)
    panel = e.until("panel")
    require((panel["name"], panel["script"]) == ("usage", script), panel)
    require(panel["sees"]["tokens"]["input"] == 0 and panel["sees"]["limits"] == {}, panel["sees"])
    e.do({"say": "go on"})
    sees = e.until("sees")
    require(sees["panel"] == "usage" and sees["value"]["tokens"]["input"] == 1, sees)
    require(set(sees["value"]) == {"tokens", "context", "used", "limits"}, sees)
    # The other one asks for itself, with what is different. Until then there is none.
    e = begins("One.")
    ask = e.until("ask")
    require("changed since you approved it" in ask["title"], ask)
    require(not loaded(e), "a changed panel was loaded")
    (folder / "panel.js").write_text(script)
    e = begins("One.")
    require(e.until("panel")["script"] == script, "the panel that was approved")
    require(len(loaded(e)) == 1 and not [own for kind, own in e.seen if kind == "ask"], e.seen)
    # A yes that is taken back takes the panel away, though its session goes on.
    e = begins("One.", "Two.")
    require(len(loaded(e)) == 1, "it was approved")
    revoke = [e.process.args[0], "extensions", "revoke", "usage"]
    subprocess.run(revoke, env=e.env, check=True, stdout=subprocess.DEVNULL)
    before = len(e.seen)
    e.do({"say": "go on"})
    require(e.until("revoked")["panel"] == "usage", e.seen)
    e.until("turn_ended")
    require(not [own for kind, own in e.seen[before:] if kind == "sees"], "it saw more")
    # One that wants more than a panel gets is not asked about, and says so.
    (folder / "extension.toml").write_text('may = ["session", "network a.example"]\n')
    e = start(["One."])
    [note] = [note for note in e.open()["notes"] if "panel" in note]
    require("could not load the panel usage" in note and "a.example" in note, note)
    require(not loaded(e), "it was loaded all the same")


def forged(start):
    """A command cannot give the yes, though it can speak as a window does. Outside the sandbox the
    same script gets the panel."""
    e = start([])
    home = Path(e.env["SKEL_HOME"])
    shutil.copytree(PANEL, home / "extensions/panel/usage")
    (e.cwd / "forge.py").write_text(FORGER)
    words = [e.process.args[0], json.dumps(HELLO), str(e.cwd)]
    forge = [sys.executable, "forge.py", *words]
    done = subprocess.run(forge, cwd=e.cwd, env=e.env, stdout=subprocess.PIPE, text=True, check=False)
    require("said yes" in done.stdout and "got panel" in done.stdout, f"the control: {done.stdout}")
    require(approved(home), "the control left no approval")
    revoke = [words[0], "extensions", "revoke", "usage"]
    revoked = subprocess.run(revoke, env=e.env, check=False, stdout=subprocess.DEVNULL)
    require(revoked.returncode == 0 and not approved(home), "it was not revoked")
    for there in (True, False):
        if not there:
            shutil.rmtree(home / "extension-approvals")
        own = start([run(shlex.join(forge), "call_1", yield_time_ms=20000), "Done."])
        ask = (own.open(), own.until("ask"))[1]
        own.do({"say": "go on"})
        finish = own.ran()
        require("got panel" not in finish, f"a command loaded a panel: {finish}")
        require(not approved(home), f"it approved one: {finish}")
        # The person still can.
        own.allow(ask)
        require(own.until("panel")["name"] == "usage", own.seen)
        subprocess.run(revoke, env=e.env, check=True, stdout=subprocess.DEVNULL)
        own.do("quit")
        own.ends(0)


def skills(start):
    """A skill that waits is asked about. A yes that names what was shown counts at once, until the
    model was told which skills there are, and then from the next session on."""
    e = start([])
    home = Path(e.env["SKEL_HOME"])
    with (home / "config.toml").open("a") as file:
        file.write("\n[skel]\nskills = true\n")
    for name in ("notes", "other"):
        folder = home / "extensions/skill" / name
        folder.mkdir(parents=True)
        (folder / "SKILL.md").write_text("---\ndescription: Use it for notes.\n---\nTake notes.\n")

    def begins(*script):
        own = start(list(script))
        notes = own.open()["notes"]
        return own, notes, own.until("ask")

    def told(own):
        """Whether the model was told of skills in the first request, and in the last."""
        requests = own.server.requests
        return ["<external_skills>" in json.dumps(requests[at]) for at in (0, -1)]

    e, notes, ask = begins("One.")
    line = "no skills are on, and notes, other need your approval: skel extensions approve NAME"
    require(line in notes and ask["title"] == "Load the skill notes?", (notes, ask))
    # An answer to a command with its number, one that names something else, and a second try.
    e.answer(ask["id"], True)
    e.allow(ask, digest="0" * 64)
    require(
        "could not load the skill notes: the answer is for another version"
        in e.until("warning"),
        e.seen,
    )
    e.allow(ask)
    e.do({"say": "go on"})
    e.until("turn_ended")
    require(told(e) == [False, False], "a yes to something else loaded a skill")
    # A no is the end of the questions, and the next session asks them again.
    e, _, ask = begins("One.")
    e.allow(ask, allow=False)
    e.do({"say": "go on"})
    e.until("turn_ended")
    require(told(e) == [False, False], "a no loaded a skill")
    require(len([own for kind, own in e.seen if kind == "ask"]) == 1, "it was asked on after a no")
    # A session takes one with a yes, and the other after its first message.
    e, _, ask = begins(call("read_skill", {"skill": "notes"}, "call_1"), "Two.", "Three.")
    e.allow(ask)
    require(e.until("note") == "the skill notes is on", e.seen)
    require(e.until("skills") == [["notes", "Use it for notes."]], e.seen)
    other = e.until("ask")
    e.do({"say": "take notes"})
    e.until("turn_ended")
    require(told(e) == [True, True], "the model was not told of it")
    [page] = [item["output"] for item in e.sent("function_call_output")][-1:]
    require("Take notes.\n[End of file]" in page, page)
    e.allow(other)
    later = "the skill other is approved, starting with the next session"
    require(e.until("note") == later, e.seen)
    e.do({"say": "go on"})
    e.until("turn_ended")
    require("- other: " not in json.dumps(e.server.requests), "the list changed in the middle")
    e = start(["Four."])
    session = e.open()
    require("2 skills are on" in session["notes"], e.seen)
    require([name for name, _ in session["skills"]] == ["notes", "other"], session)
    e.do({"say": "go on"})
    e.until("turn_ended")
    require("- notes: " in json.dumps(e.server.requests[0]), "it is not there from the start")
    require(not [own for kind, own in e.seen if kind == "ask"], "it was asked about again")


def pictures(start):
    """Commands read what the window puts into the session's folder for pictures, and none writes there.
    It goes with the session."""
    e = start([])
    path = Path(e.env["SKEL_HOME"]) / "skel-output"
    session = e.open()
    folder = Path(session["pictures"])
    require(folder == path / session["thread_id"], session)
    folder.mkdir(mode=0o700, parents=True)
    file = folder / "pasted-1.png"
    file.write_text("what is in it")
    e.server.script = [
        call("read", {"path": str(file)}, "call_1"),
        run(f"echo x > {folder}/more; echo wrote $?", "call_2"),
        "Done.",
    ]
    e.do({"say": "look"})
    e.until("turn_ended")
    first, second = [item["output"] for item in e.sent("function_call_output")][-2:]
    require("what is in it" in str(first), first)
    require("wrote 1" in str(second) and not (folder / "more").exists(), second)
    e.do("quit")
    e.until("over")
    e.ends(0)
    require(not folder.exists(), "the picture stays")


def stops(start):
    e = start([run(WAIT.format("cmd"), "call_1"), "Never."])
    e.open()
    e.do({"say": "wait"})
    pid = e.pid_in("cmd")
    e.do("interrupt")
    require(e.until("turn_ended")["end"] == "stopped", e.seen)
    gone(pid, "the command")
    # The session goes on.
    e.server.script = ["Still here."]
    e.do({"say": "and now"})
    e.until("answer", lambda text: text == "Still here.")


def left(start):
    """The window goes away in the middle of things."""
    for how in ("closed", "half a yes", "nonsense", "out of turn", "terminated"):
        e = start([
            run(WAIT.format("server"), "call_1", yield_time_ms=300),
            run("echo x > never.txt", "call_2", **ESCALATED),
            "Never.",
        ])
        e.open()
        e.do({"say": "wait"})
        pid = e.pid_in("server")
        ask = e.until("ask")
        yes = {"id": ask["id"], "allow": True, "lasting": False, "why": None}
        yes = json.dumps({"do": {"run": e.run, "request": {"answer": yes}}}).encode()
        if how == "half a yes":
            e.write(yes)
        elif how == "nonsense":
            e.write(b'{"do":{"run":"' + e.run.encode() + b'","request":"approve"}}\n' + yes + b"\n")
        elif how == "out of turn":
            e.say({"look": {"folder": None, "most": 1}})
            e.write(yes + b"\n")
        if how in ("closed", "half a yes"):
            e.leave()
        if how == "terminated":
            e.process.send_signal(signal.SIGTERM)
        over = [own for kind, own in e.rest() if kind == "over"]
        require(over and over[0]["code"] == 130, (how, e.seen[-3:]))
        why = {"nonsense": "is no message", "out of turn": "out of turn"}.get(how, "")
        require(why in (over[0]["error"] or ""), (how, over))
        e.ends(130)
        gone(pid, f"{how}: the command in the background")
        require(not made(e, "never.txt"), f"{how}: an unanswered command ran")
        (e.cwd / "server.pid").unlink()
        # What was said is saved, and goes on.
        saved = start(["Back."])
        saved.say({"look": {"folder": None, "most": 1}})
        [listed] = saved.until("home")["sessions"]
        session = saved.open(resume=listed["id"])
        require(session["earlier"][0] == {"person": "wait"}, session["earlier"])
        saved.do("quit")
        saved.ends(0)


def early(start):
    """It goes away before the session is there."""
    for wait in (0, 0.02, 0.05, 0.1, 0.3):
        e = start(["Never."])
        wants = {"profile": "freehand", "folder": str(e.cwd), "resume": None}
        e.say({"open": wants | {"team_credits_disabled": False, "chatgpt_account": None}})
        time.sleep(wait)
        e.leave()
        e.rest()
        e.ends(130)
        require(not e.server.requests, "it asked the model for nobody")
    e = start(["Never."])
    e.say({"open": {"profile": "nobody", "folder": str(e.cwd), "resume": None,
                    "team_credits_disabled": False, "chatgpt_account": None}})
    require("missing profile" in e.until("over")["error"], e.seen)
    e.ends(2)


def hung(start):
    """The window stops reading, and then is gone."""
    e = start([run("yes | head -c 3000000; " + WAIT.format("loud"), "call_1"), "Never."])
    e.open()
    e.reads.clear()
    e.do({"say": "be loud"})
    pid = e.pid_in("loud")
    e.leave()
    e.ends(130)
    gone(pid, "the command")


def stuck(start):
    """The window is killed while the engine hangs in its start, and so nobody reads its errors."""
    reader, writer = os.pipe()
    e = start(["Never."], stderr=writer)
    os.close(writer)
    # Whoever reads this waits for good.
    os.mkfifo(Path(e.env["SKEL_HOME"]) / "auth.json")
    e.say({"open": {"profile": "freehand", "folder": str(e.cwd), "resume": None,
                    "team_credits_disabled": False, "chatgpt_account": None}})
    time.sleep(1.5)
    require(e.process.poll() is None, "it did not hang")
    os.close(reader)
    e.leave()
    begun = time.monotonic()
    e.ends(1, timeout=35)
    require(time.monotonic() - begun > 10, "it ended by itself, so this shows nothing")


def still_wider(start):
    """What runs on as read-only goes on is named once, and a stop by that name ends it."""
    e = start([run(WAIT.format("server"), "call_1", yield_time_ms=300), "It runs."])
    e.open()
    e.do({"read_only": True})
    require(e.until("permissions")["wider"] == [], "there is nothing to ask about")
    e.do({"read_only": False})
    e.until("permissions")
    e.do({"say": "serve"})
    e.until("turn_ended")
    pid = e.pid_in("server")
    e.do({"read_only": True})
    told = e.until("permissions")
    [[name, command]] = told["wider"]
    require(told["read_only"] and "server" in command and alive(pid), told)
    e.do({"stop": name})
    gone(pid, "the command")
    e.do({"read_only": True})
    require(e.until("permissions")["wider"] == [], "it was named again")
    e.do("quit")
    e.ends(0)


def killed(start):
    """The engine itself is killed, and has no word in what becomes of its commands."""
    e = start([
        run(WAIT.format("piped"), "call_1", yield_time_ms=300),
        run(WAIT.format("tty"), "call_2", yield_time_ms=300, tty=True),
        run(WAIT.format("bare"), "call_3", yield_time_ms=300, **ESCALATED),
        "They run.",
    ])
    e.open()
    e.do({"say": "start them"})
    e.answer(e.until("ask")["id"], True)
    e.until("turn_ended")
    pids = {name: e.pid_in(name) for name in ("piped", "tty", "bare")}
    require(all(map(alive, pids.values())), "a command ended by itself")
    # Only Linux tells which signals another process blocks.
    masks = {"engine": e.process.pid, **pids} if sys.platform == "linux" else {}
    for name, pid in masks.items():
        status = Path(f"/proc/{pid}/status").read_text()
        blocked = int(status.split("SigBlk:")[1].split()[0], 16)
        require(not any(blocked >> (own - 1) & 1 for own in BLOCKED), f"{name} hears no signal")
    e.process.kill()
    for name, pid in pids.items():
        gone(pid, f"the {name} command", 8)


def crashed(start):
    """The engine was killed while a command ran. The next one asks before the model hears a word."""
    e = start([run("echo ran >> ran.txt; sleep 30", "call_1"), "Never."])
    e.open()
    e.do({"say": "work"})
    while not made(e, "ran.txt"):
        e.pump(0.05)
    e.process.kill()
    e.process.wait()

    def again():
        other = start(["Going on."])
        other.say({"look": {"folder": None, "most": 1}})
        [listed] = other.until("home")["sessions"]
        require(other.open(resume=listed["id"])["resumed"], "another session")
        ask = other.until("ask")
        require("ended while a command was running" in ask["title"], ask)
        require(ask["subject"] == {"command": "echo ran >> ran.txt; sleep 30"}, ask)
        return other, ask

    # What is said in the meantime waits. A no leaves the session as it is, and it asks again.
    other, ask = again()
    other.do({"say": "never said"})
    other.do("compact")
    other.answer(ask["id"], False)
    other.rest()
    other.ends(0)
    require(not other.server.requests, "the model was asked before the person")
    for crashes, why in enumerate((None, "look at ran.txt first"), 1):
        other, ask = again()
        if why is None:
            other.do({"say": "go on"})
        other.pump(0.5)
        require(not other.server.requests, "the model was asked before the person")
        other.answer(ask["id"], why is None, why=why)
        other.until("turn_ended")
        [first] = other.server.requests[:1]
        told = json.dumps(first["input"])
        unknown = told.count("outcome unknown: ")
        require(unknown == crashes and "never said" not in told, told[-900:])
        require((why or "go on") in json.dumps(first["input"][-1]), first["input"][-1])
        require((other.cwd / "ran.txt").read_text() == "ran\n", "the command ran again")
        other.do("quit")
        other.ends(0)
        if why is None:
            # Something was said since, so the next one asks nothing. Cut it off once more.
            again_ = start([run("echo ran >> ran.txt; sleep 30", "call_1")])
            again_.say({"look": {"folder": None, "most": 1}})
            [listed] = again_.until("home")["sessions"]
            again_.open(resume=listed["id"])
            (again_.cwd / "ran.txt").unlink()
            again_.do({"say": "once more"})
            while not made(again_, "ran.txt"):
                again_.pump(0.05)
            require("ask" not in [kind for kind, _ in again_.seen], again_.seen)
            again_.process.kill()
            again_.process.wait()


def crashed_behind(start):
    """The same with a command that went on in the background while the model answered."""

    def slowly(_request):
        time.sleep(20)
        return "Never."

    e = start([run("echo ran >> ran.txt; sleep 30", "call_1", yield_time_ms=300), slowly])
    e.open()
    e.do({"say": "work"})
    while len(e.server.requests) < 2:
        e.pump(0.05)
    e.process.kill()
    e.process.wait()
    other = start(["Going on.", "Unused."])
    other.say({"look": {"folder": None, "most": 1}})
    [listed] = other.until("home")["sessions"]
    other.open(resume=listed["id"])
    ask = other.until("ask")
    require(ask["subject"] == {"command": "echo ran >> ran.txt; sleep 30"}, ask)
    require(ask["facts"][0][0] == "outcome" and ask["lasting"] is None, ask)
    # Words in place of a yes are all that is sent. What was typed before comes back.
    other.do({"say": "delete it"})
    other.answer(ask["id"], False, why="look first")
    require(other.until("refused")["text"] == "delete it", other.seen)
    other.until("turn_ended")
    require(len(other.server.requests) == 1, "more was sent than the words")
    require("delete it" not in json.dumps(other.server.requests[0]), "it was sent after all")
    other.do("quit")
    other.ends(0)


CASES = {
    "hello": said_hello,
    "looks": looks,
    "adds": adds,
    "picks": picks,
    "compares": compares,
    "brings": brings,
    "goes_back": goes_back,
    "commits": commits,
    "keys": keys,
    "project": project,
    "turn": turn,
    "approvals": approvals,
    "panels": panels,
    "skills": skills,
    "pictures": pictures,
    "forged": forged,
    "stops": stops,
    "left": left,
    "early": early,
    "hung": hung,
    "stuck": stuck,
    "still_wider": still_wider,
    "killed": killed,
    "crashed": crashed,
    "crashed_behind": crashed_behind,
}

# What each state of the fixture's account is told as, and in which words.
STANDINGS = {
    "ok": ("ready", ""),
    "signed_out": ("signed_out", "claude auth login"),
    "expired": ("signed_out", "claude auth login"),
    "api_key": ("wrong_account", "Claude plan"),
    "api_plan": ("wrong_account", "Claude plan"),
    "credits": ("credits_on", "usage credits are on"),
}


def accounts(binary):
    from verify_skel_claude import configure

    # One profile is called after the program and one is not. The provider is the same.
    for (case, (kind, words)), name in product(STANDINGS.items(), ("claude", "work")):
        with tui.tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            root = Path(tmp).resolve()
            cwd, env = configure(root, False)
            (root / "home/claude.config.toml").rename(root / f"home/{name}.config.toml")
            env["SKEL_FIXTURE_CASE"] = case
            (root / "env.json").write_text(json.dumps(env))
            e = Engine(binary, root, SimpleNamespace(requests=[]), cwd=cwd)
            e.say({"look": {"folder": None, "most": 1}})
            [profile] = e.until("home")["profiles"]
            require((profile["name"], profile["confirms"]) == (name, "team_credits"), profile)
            e.say({"check": {"profile": name}})
            own = e.until("standing", timeout=60)["standing"]
            require(kind in own and words in json.dumps(own), (case, own))
            require("example.invalid" not in json.dumps(own), "it names the account")
            # Without the person's word there is no session, whatever the account is.
            starts = (root / "tmp/fixture-starts").read_text()
            e.say({"open": {"profile": name, "folder": str(cwd), "resume": None,
                            "team_credits_disabled": False, "chatgpt_account": None}})
            error = e.until("over")["error"]
            require("--verified-credits-disabled" in error, (case, error))
            require((root / "tmp/fixture-starts").read_text() == starts, "it started one")
            require(not (root / "home/sessions").exists(), "it began a session")
            e.close()
            told = {"account": case, "profile": name, "told": kind}
            print(json.dumps(told), flush=True)
    for (case, kind), name in product(
        (("ok", "left"), ("leaves", "left"), ("stays", "refused")), ("claude", "work")
    ):
        with tui.tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            root = Path(tmp).resolve()
            cwd, env = configure(root, False)
            (root / "home/claude.config.toml").rename(root / f"home/{name}.config.toml")
            env["SKEL_FIXTURE_CASE"] = case
            (root / "env.json").write_text(json.dumps(env))
            e = Engine(binary, root, SimpleNamespace(requests=[]), cwd=cwd)
            e.say({"sign_out": {"profile": name, "login": "chatgpt_account", "label": None}})
            require("has changed" in e.until("refused")["why"], "it signs out of something else")
            require(not (root / "tmp/fixture-starts").exists(), "it started Claude Code")
            e.say({"sign_out": {"profile": name, "login": "team_credits", "label": None}})
            told = e.until(kind, timeout=60)
            words = told.get("note") or told.get("why") or ""
            require(("claude auth logout" in words) == (kind == "refused"), told)
            require(("could not confirm" in words) == (case == "leaves"), told)
            require("example.invalid" not in json.dumps(told), "it repeats what was printed")
            starts = (root / "tmp/fixture-starts").read_text().splitlines()
            require(starts[0] == "auth logout" and "auth logout" not in starts[1:], starts)
            e.close()
            told = {"account": case, "profile": name, "told": kind, "at": "the sign-out"}
            print(json.dumps(told), flush=True)
    first = (("credits_on", "credits_on"), ("no_plan", "wrong_account"))
    for (case, kind), name in product(first, ("claude", "work")):
        with tui.tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            root = Path(tmp).resolve()
            cwd, env = configure(root, False)
            (root / "home/claude.config.toml").rename(root / f"home/{name}.config.toml")
            env["SKEL_FIXTURE_CASE"] = case
            (root / "env.json").write_text(json.dumps(env))
            e = Engine(binary, root, SimpleNamespace(requests=[]), cwd=cwd)
            e.open(profile=name, team_credits_disabled=True)
            e.do({"say": "hi"})
            told = e.until("standing", timeout=60)
            require(told["profile"] == name and kind in told["standing"], (case, told))
            require(not (root / "tmp/fixture-requests").exists(), "it asked a model")
            e.close()
            told = {"account": case, "profile": name, "told": kind, "at": "the first message"}
            print(json.dumps(told), flush=True)


def main():
    if "--claude" in sys.argv:
        accounts(str(Path(sys.argv[sys.argv.index("--binary") + 1]).resolve()))
        return
    tui.Session = Engine
    tui.main(__doc__, CASES)


if __name__ == "__main__":
    main()
