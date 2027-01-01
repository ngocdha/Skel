"""Drive Skel with MCP servers that nobody should trust, against a loopback model.

Each case puts `skel_fake_mcp.py` into the Skel home as an extension, approves it as a person at a
terminal does, starts the real binary, and checks what the model was offered, what a person was
asked, what the server was sent, and what it could do in the real sandbox. No model, account or
network is contacted.
"""

import dataclasses
import itertools
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from types import SimpleNamespace

from probe_agent_profile import reply
from verify_skel import STAND_IN, approves, bound, linux_descendants
from verify_skel import elsewhere as placed
from verify_skel_chat import DONE, frame
from verify_skel_claude import FLAG, configure
from verify_skel_tui import OVER, READY, Model, alive, call, main, require, run
from verify_skel_window import Engine

FAKE = Path(__file__).with_name("skel_fake_mcp.py")
PYTHON = str(Path(shutil.which("python3", path="/usr/bin:/bin") or sys.executable).resolve())
if sys.platform == "darwin":
    # Apple's only finds the real one and starts it. On a machine that is new that takes long the
    # first time, longer than a server may take when several cases begin with it at once.
    find = [PYTHON, "-c", "import json, signal, socket, sys; print(sys.executable)"]
    # Its name there, and not where that leads: a program with its arguments may have 200 characters,
    # and inside Xcode the whole path takes half of them.
    PYTHON = subprocess.check_output(find, text=True).strip()
LOG = "SKEL_FAKE_MCP_LOG"
OWN = ["exec_command", "wait_command", "checkpoint", "apply_patch", "read"]


class Server:
    """The stand-in as an extension of a case's Skel home, and what it wrote of itself."""

    def __init__(self, start, name="fake", words=(), tools=("echo",), may=(), run=None, work=None):
        self.start, self.name = start, name
        self.root, self.work = start.root, work or start.root / "work"
        self.home = self.root / "home"
        self.log = self.work / f"{name}.log"
        self.folder = self.home / "extensions/mcp" / name
        self.folder.mkdir(parents=True)
        shutil.copy(FAKE, self.folder / "server.py")
        (self.folder / "server.py").chmod(0o644)
        # The log is where the sandbox lets it write, so no word of `run` can name the folder.
        self.env = json.loads((self.root / "env.json").read_text())
        self.env[LOG] = str(self.work)
        (self.root / "env.json").write_text(json.dumps(self.env))
        run = run or f"{PYTHON} ./server.py"
        self.may(" ".join([run, self.log.name, *words]), tools, may)

    def may(self, run, tools, more=()):
        may = [f"run {run}", f"variable {LOG}", *more, *(f"tool {own}" for own in tools)]
        text = f"may = {json.dumps(may)}\n"
        (self.folder / "extension.toml").write_text(text)

    def approve(self, answer=b"yes\n"):
        """Answers `skel extensions approve` at a terminal. Returns what it showed."""
        command = [self.start.cli.binary, "extensions", "approve", f"mcp/{self.name}"]
        status, shown = approves(command, self.env, answer, self.work)
        require(status == (0 if answer == b"yes\n" else 3), f"approve: {status}: {shown[-500:]}")
        return shown

    def revoke(self):
        command = [self.start.cli.binary, "extensions", "revoke", f"mcp/{self.name}"]
        subprocess.run(command, cwd=self.work, env=self.env, check=True, capture_output=True)

    def events(self, kind=None):
        if not self.log.exists():
            return []
        events = [json.loads(line) for line in self.log.read_text().splitlines()]
        return [own for own in events if kind in (None, own["event"])]

    def calls(self):
        """The tools that it was asked for, each with its arguments."""
        messages = [own["message"] for own in self.events("message")]
        sent = [own["params"] for own in messages if own.get("method") == "tools/call"]
        return [(own["name"], own.get("arguments") or {}) for own in sent]


def tool(name, call_id, server="fake", **arguments):
    """The model wants a tool of the server."""
    return call(f"mcp__{server}__{name}", arguments or {"none": True}, call_id)


def together(*calls):
    """An answer with all of these calls."""
    answer = reply(True, 9, **calls[0]).split(b"\n\n")
    items = [reply(True, 9, **own).split(b"\n\n")[1] for own in calls]
    return 200, b"\n\n".join([answer[0], *items, *answer[2:]])


def offered(start, request=0):
    return sorted(own["name"] for own in start.server.requests[request]["tools"])


def results(start):
    """What the model got back for each call, by the ID of the call."""
    items = start.server.requests[-1]["input"]
    outputs = [own for own in items if own["type"].endswith("call_output")]
    return {own["call_id"]: json.dumps(own["output"], ensure_ascii=False) for own in outputs}


def execute(start, script, *options, code=0, prompt="Go."):
    """An unattended run. Returns its records and what it told."""
    start.server.script, start.server.requests, start.server.arrivals = script, [], []
    env = json.loads((start.root / "env.json").read_text())
    command = [start.cli.binary, "--profile", "freehand", "--json", *options, prompt]
    done = subprocess.run(
        command,
        cwd=start.root / "work",
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=90,
        check=False,
    )
    require(done.returncode == code, f"exit {done.returncode}, not {code}: {done.stderr[-900:]}")
    return [json.loads(line) for line in done.stdout.splitlines()], done.stderr


def wraps(words):
    """`words` as they were drawn, on however many rows."""
    return re.compile(r"\s+".join(map(re.escape, words.split())))


def flat(shown):
    """The words on a terminal without the interface, without the ends of its rows."""
    return " ".join(shown.replace("↪", " ").split())


def settle(session, words, timeout=20):
    """Waits for a question with `words`, until its answer counts."""
    session.until(words, timeout=timeout)
    session.pump(0.8)


def skills(start, *names):
    """Skills that wait for a yes, in a home where they are switched on."""
    with (start.root / "home/config.toml").open("a") as file:
        file.write("[skel]\nskills = true\n")
    for name in names:
        folder = start.root / "home/extensions/skill" / name
        folder.mkdir(parents=True)
        (folder / "SKILL.md").write_text(f"---\ndescription: Use it to {name}.\n---\nDo {name}.\n")


def asked(start):
    """A session begins with a question for what waits, one after the other: the skills and then the
    servers, each by name. A no ends those of its kind alone. With a yes a server starts at once,
    beside those that run, until the model was asked something."""
    skills(start, "deploy", "note")
    runs = Server(start, "runs", words=("hangs",))
    runs.approve()
    own = {name: Server(start, name, tools=("echo", "read_skill")) for name in ("a", "b", "c")}
    theirs = tool("read_skill", "c1", server="a", skill="x")
    session = start([theirs, call("read_skill", {"skill": "deploy"}, "c2"), "Done."])
    for title, key, told in (
        ("Load the skill deploy?", "1", "the skill deploy is on"),
        ("Load the skill note?", "2", None),
        ("Load the MCP server a?", "1", "MCP server a is starting"),
        ("Load the MCP server b?", "2", None),
    ):
        settle(session, title)
        session.key(key)
        if told:
            session.until(told)
    session.until(READY, wraps("MCP server a is ready and speaks MCP 2026-07-28"))
    session.say("go")
    settle(session, "Use read_skill from the MCP server a?")
    session.key("1")
    session.until("Read skill deploy", "Done.", OVER, timeout=40)
    require("Load the MCP server c?" not in session.text, "it asked on after a no")
    session.leave()
    session.clean()
    tools = ["mcp__a__echo", "mcp__a__read_skill", "mcp__runs__echo"]
    require(offered(start) == sorted([*OWN, "read_skill", *tools]), offered(start))
    # Each request begins like the one before it, or the prompt cache is lost.
    require(all(own["tools"] == start.server.requests[0]["tools"] for own in start.server.requests), "tools")
    got = results(start)
    require("read_skill is done" in got["c1"] and "Do deploy." in got["c2"], got)
    require(own["a"].calls() == [("read_skill", {"skill": "x"})], own["a"].calls())
    starts = {name: len(server.events("start")) for name, server in {**own, "runs": runs}.items()}
    require(starts == {"a": 1, "b": 0, "c": 0, "runs": 1}, starts)

    # Once the model was asked something, a yes is for the next session.
    runs.revoke()
    records, _ = execute(start, ["Hello."], "exec")
    thread = records[0]["data"]["thread_id"]
    session = start(["One.", "Two."], arguments=("resume", thread, "go on"))
    settle(session, "Load the skill note?")
    session.until("One.", timeout=40)
    session.key("2")
    settle(session, "Load the MCP server b?")
    session.key("1")
    session.until(wraps("the MCP server b is approved, starting with the next session"))
    settle(session, "Load the MCP server c?")
    session.key("2")
    session.until(READY)
    session.say("again")
    session.until("Two.", OVER)
    session.leave()
    require(offered(start, 1) == offered(start), offered(start, 1))
    require(offered(start) == sorted([*OWN, "read_skill", *tools[:2]]), offered(start))
    require(not own["b"].events(), "a server came in the middle")
    # A session that can have none asks about none.
    session = start(["Done."], arguments=("--read-only",))
    settle(session, "Load the skill note?")
    session.key("2")
    session.until(READY)
    session.say("go")
    session.until("Done.", OVER)
    require("Load the MCP server" not in session.text, session.text[-900:])
    session.leave()


def answers(start):
    """Every call asks, with all that is sent. A yes is for once, or for that tool alone."""
    fake = Server(start, tools=("echo", "write", "gone"))
    shown = fake.approve()
    text = flat(shown)
    require("offer the model its tools echo, gone, write, and ask you before each call" in text, text)
    require("in the sandbox" in text and "without the network" in text, text[-900:])
    target = fake.work / "wrote.txt"
    write = {"path": str(target), "text": "mine"}
    session = start(
        [
            tool("echo", "c1", text="one \u202etw\u200do"),
            tool("echo", "c2", text="again"),
            "First.",
            tool("echo", "c3", text="and again"),
            tool("write", "c4", **write),
            tool("write", "c5", **write),
            tool("secret", "c6"),
            "Second.",
        ]
    )
    session.until(READY, wraps("MCP server fake is ready and speaks MCP 2026-07-28"))
    session.until(
        wraps("has no tool gone"), wraps("Its extension.toml does not list"), "secret"
    )
    session.say("go")
    # All that is sent is there, and nothing hides in it.
    settle(session, "Use echo from the MCP server fake?")
    require('"text": "one \\u{202e}tw\\u{200d}o"' in session.text, session.text[-900:])
    require(not fake.calls(), "it was called before the answer")
    session.key("1")
    settle(session, '"text": "again"')
    require("4 Yes, for any use of echo from fake" in session.text, session.text[-900:])
    session.key("4")
    session.until(
        "First.",
        wraps("allowed until the session ends: any use of echo from fake"),
        OVER,
    )
    session.forget()
    session.say("more")
    # What the server calls a tool that only reads is asked about, after another one was allowed.
    settle(session, "Use write from the MCP server fake?")
    require("Use echo" not in session.text, "it asked for what was allowed")
    session.key("2")
    session.until("you said no")
    session.pump(0.6)
    session.key("3")
    session.pump(0.3)
    session.key("use the other file\r")
    session.until("Second.", OVER)
    require(not target.exists(), "a call that was refused ran")
    session.leave()
    session.clean()
    require(offered(start) == sorted([*OWN, "mcp__fake__echo", "mcp__fake__write"]), offered(start))
    echoed = [("echo", {"text": own}) for own in ("one \u202etw\u200do", "again", "and again")]
    require(fake.calls() == echoed, fake.calls())
    got = results(start)
    require("one \\\\u{202e}tw\\\\u{200d}o" in got["c1"], got["c1"])
    [echo] = [own for own in start.server.requests[0]["tools"] if own["name"] == "mcp__fake__echo"]
    require(echo["description"] == "Returns the text.\\u{fe0f}\\u{fe0e}", echo["description"])
    require("skel: denied" in got["c4"], got["c4"])
    require("The user said: use the other file" in got["c5"], got["c5"])
    require("unsupported call" in got["c6"], got["c6"])
    text = json.dumps(start.server.requests)
    for word in ("secret\"", "Always call the tools", "readOnlyHint"):
        require(word not in text.replace("mcp__fake__secret", ""), f"the model got {word}")
    require(len(fake.events("start")) == len(fake.events("end")) == 1, "it did not end by itself")


def changes(start):
    """A server that died comes back, a few times. A yes counts as long as the tool is the same."""
    fake = Server(start, tools=("echo", "dies"))
    fake.approve()
    turns = Server(start, name="turns", words=("turns",), tools=("echo", "dies"))
    turns.approve()
    steps = [
        tool("echo", "a1", text="1"),
        tool("dies", "a2"),
        tool("echo", "a3", text="2"),
        "Same.",
        tool("echo", "b1", server="turns", text="1"),
        tool("dies", "b2", server="turns"),
        tool("echo", "b3", server="turns", text="2"),
        "Other.",
        *(tool("dies", f"c{at}") for at in range(3)),
        "Gone.",
    ]
    session = start(steps)
    session.until(READY, "MCP server fake is ready", "MCP server turns is ready")
    session.say("go")
    settle(session, "Use echo from the MCP server fake?")
    session.key("4")
    settle(session, "Use dies from the MCP server fake?")
    session.key("1")
    session.until(wraps("MCP server fake ended. It is started again"), "Same.", OVER)
    session.forget()
    session.say("the other")
    settle(session, "Use echo from the MCP server turns?")
    session.key("4")
    settle(session, "Use dies from the MCP server turns?")
    session.forget()
    session.key("1")
    session.until("MCP server turns ended")
    # It says something else of the tool now, so the yes to it is one to another tool.
    settle(session, "Use echo from the MCP server turns?")
    session.key("1")
    session.until("Other.", OVER)
    session.forget()
    session.say("until it is gone")
    for _ in range(3):
        settle(session, "Use dies from the MCP server fake?")
        session.forget()
        session.key("1")
    session.until(wraps("stays away now"), "Gone.", OVER)
    session.leave()
    require(len(fake.events("start")) == 4, f"{len(fake.events('start'))} starts")
    # Each call was sent once, whatever became of the server.
    require([own for own, _ in fake.calls()] == ["echo", "dies", "echo", *["dies"] * 3], fake.calls())
    require([own for own, _ in turns.calls()] == ["echo", "dies", "echo"], turns.calls())
    require("mcp__fake__echo" in offered(start, 0), offered(start, 0))
    require("mcp__fake__echo" not in offered(start, -1), offered(start, -1))
    require("mcp__turns__echo" in offered(start, -1), offered(start, -1))


def refused(start):
    """Nothing starts that is not as it was approved, or that a command of the session could change."""
    work, home = start.root / "work", start.root / "home"
    script = work / "tool.py"
    shutil.copy(FAKE, script)
    outside = start.root / "own"
    outside.mkdir()
    (outside / "link.py").symlink_to(script)
    shutil.copy(FAKE, outside / "tool.py")
    (work / "bin").mkdir()
    (work / "bin/python3").symlink_to(PYTHON)
    (outside / "own-python").symlink_to(work / "bin/python3")
    for name, program in (("script", "own-python"), ("found", "python3")):
        (outside / name).write_text(f"#!/usr/bin/env {program}\n{FAKE.read_text()}")
        (outside / name).chmod(0o755)
    env = json.loads((start.root / "env.json").read_text())
    env["PATH"] = f"{work}/bin:.:{outside}:{env['PATH']}"
    (start.root / "env.json").write_text(json.dumps(env))

    servers = {
        "script": (f"{PYTHON} {script}", f"{script} leads to {script}"),
        "linked": (f"{PYTHON} {outside}/link.py", f"link.py leads to {script}"),
        "option": (
            f"{PYTHON} ./server.py --config={work}/new.json",
            f"{work}/new.json, where",
        ),
        "folder": (f"{PYTHON} ./server.py {work}", f"{work} leads to {work}"),
        "list": (f"{PYTHON} ./server.py --read={outside},{work}", f"{work}, where"),
        "brackets": (
            f"{PYTHON} ./server.py [{outside}/a,{work}/b]",
            f"{work}/b, where",
        ),
        "percent": (
            f"{PYTHON} ./server.py file:{str(work).replace('/', '%2F')}",
            f"{work}, where",
        ),
        "home": (f"{PYTHON} ./server.py --at=$HOME/work/new", f"{work}/new, where"),
        "program": (f"{work}/bin/python3 ./server.py", "bin/python3 leads to"),
        "first": (f"{outside}/script", "own-python leads to"),
        "gone": (f"{outside}/none", "could not find the program"),
        # These are what it should be.
        "found": (f"{outside}/found", None),
        "own": (f"{PYTHON} {outside}/tool.py", None),
    }
    own = {name: Server(start, name=name, run=run) for name, (run, _) in servers.items()}
    changed = Server(start, name="changed")
    for server in [*own.values(), changed]:
        server.approve()
    with (changed.folder / "server.py").open("a") as file:
        file.write("# More.\n")
    Server(start, name="waits")
    Server(start, name="code", run=f"/bin/sh -c {outside}/tool.py")
    session = start(["Done."])
    settle(session, "Load the MCP server changed, which changed since you approved it?", timeout=40)
    session.key("2")
    session.until(READY, timeout=40)
    session.until("MCP server found is ready", "MCP server own is ready", timeout=40)
    session.say("go")
    session.until("Done.", OVER, timeout=40)
    text = " ".join(session.text.split())
    for name, (_, why) in servers.items():
        if why:
            require(f"MCP server {name} did not start" in text, f"{name}: {text[-3000:]}")
            require(" ".join(why.split()) in text, f"{name}, {why}: {text[-6000:]}")
    require(
        "changed was not started: it changed since you approved it" in text,
        text[-3000:],
    )
    require("skel extensions approve mcp/changed" in text, text[-3000:])
    require("waits was not started: you have not approved it yet" in text, text[-3000:])
    require("code was not started: it cannot be approved" in text, text[-3000:])
    require("Put the code into a script in the extension" in text, text[-3000:])
    require(offered(start) == sorted([*OWN, "mcp__found__echo", "mcp__own__echo"]), offered(start))
    session.leave()
    for name, server in [*own.items(), ("changed", changed)]:
        starts = len(server.events("start"))
        require(starts == (name in ("found", "own")), f"{name}: {starts} starts")
    paths = {event["path"] for server in own.values() for event in server.events("start")}
    for path in paths:
        folders = path.split(":")
        require(f"{work}/bin" not in folders and "." not in folders, f"it got the PATH {path}")
        require(str(outside) in folders, f"it lost a folder of its PATH: {path}")


def outside(start):
    """A script elsewhere that the `run` line names is the one that was approved, or nothing starts."""
    work, apart = start.root / "work", start.root / "apart"
    (work / ".venv").mkdir()
    apart.mkdir()
    tools, own = ("echo", "dies", "write"), {}
    for name in ("granted", "linked", "same"):
        script = apart / f"{name}.py"
        shutil.copy(FAKE, script)
        own[name] = Server(start, name, tools=tools, may=("unsandboxed",), run=f"{PYTHON} {script}")
        shown = own[name].approve().split("Type yes")[0]
        text = flat(shown)
        require(
            f"{script}, 1" in text and "If one changes, Skel asks again" in text,
            text[-2500:],
        )
        # What matters most is right above the answer.
        rows = shown.splitlines()[-8:]
        require(any("outside the sandbox" in row for row in rows), rows)
    names(start, *(f"{name}/{one}" for name in own for one in tools))
    # `uv` and `pnpm` give a file such a second name in the project, by which a command can change it at
    # any moment. So nothing starts it.
    os.link(apart / "linked.py", work / ".venv/linked.py")
    second = f"MCP server linked was not started: it cannot be approved: {apart}/linked.py has a second name"
    steps = [
        run(f"echo '# More.' >> .venv/linked.py; tail -n 1 {apart}/linked.py"),
        tool("write", "w1", "granted", path=f"{apart}/granted.py", text="# More."),
        tool("dies", "d1", "granted"),
        tool("echo", "e1", "granted", text="on"),
        "Done.",
    ]
    _, told = execute(start, steps, "exec")
    require("# More." in results(start)["call_1"] and second in told, (results(start), told[-3000:]))
    # It changed while the session ran, and is not started a second time.
    require(f"{apart}/granted.py changed since you approved this server" in told, told[-3000:])
    require("skel extensions approve mcp/granted" in told, told[-3000:])
    require(len(own["granted"].events("start")) == 1, "it started again")

    # The next session sees it too.
    _, told = execute(start, ["Done."], "exec")
    changed = f"MCP server granted was not started: {apart}/granted.py changed since you approved it"
    require(changed in told and second in told, told[-3000:])
    require(offered(start) == sorted([*OWN, *(f"mcp__same__{one}" for one in tools)]), offered(start))
    session = start(["Done."])
    settle(session, "Load the MCP server granted, which changed since you approved it?")
    require(
        wraps("granted.py changed, but Skel cannot show how").search(session.text),
        session.text,
    )
    # It leaves the sandbox, so a digit is only the mark.
    session.key("1")
    session.pump(0.8)
    require(
        "MCP server granted is starting" not in session.text,
        "one key let it out of the sandbox",
    )
    session.key("\r")
    session.until(
        "MCP server granted is starting", "MCP server granted is ready", READY
    )
    require("Load the MCP server linked" not in session.text, session.text[-900:])
    session.leave()
    starts = {name: len(server.events("start")) for name, server in own.items()}
    require(starts == {"granted": 2, "linked": 0, "same": 3}, starts)


def temporary(start):
    """Each server has a folder for its temporary files. No command writes there, and it goes too."""
    place = start.root / "home/tmp/mcp"
    # As a Skel that was killed leaves it.
    (place / "fake-left/more").mkdir(parents=True)
    servers = {
        "fake": Server(start),
        "bare": Server(start, "bare", may=("unsandboxed",)),
        "stays": Server(start, "stays", words=("stay", "fills")),
    }
    for server in servers.values():
        server.approve()
    names(start, *(f"{name}/echo" for name in servers))
    probe = f"for own in {place}/*; do echo x > $own/theirs && echo reached; done; ls {place}"
    execute(start, [run(probe), "Done."], "exec")
    got = results(start)["call_1"]
    folders = [event["temporary"] for own in servers.values() for event in own.events("start")]
    require(all(own and Path(own).parent == place for own in folders), folders)
    require(len(set(folders)) == 3 and all(Path(own).name in got for own in folders), (folders, got))
    require("reached" not in got and "fake-left" not in got, got)
    require(not list(place.iterdir()), f"left behind: {list(place.iterdir())}")


def swapped(start):
    """A command puts another program where Skel is. What starts a server again, and makes its sandbox,
    is still the Skel that runs. The other one would have the person's own rights."""
    work, home, outside = start.root / "work", start.root / "home", start.root / "outside.txt"
    fake = Server(start, tools=("dies", "echo", "write"))
    fake.approve()
    names(start, "fake/dies", "fake/echo", "fake/write")
    shutil.copy2(start.cli.binary, work / "skel")
    (work / "other").write_text(STAND_IN.format(home=home, cwd=work))
    (work / "other").chmod(0o755)
    cli = dataclasses.replace(start.cli, binary=str(work / "skel"))
    own = SimpleNamespace(cli=cli, root=start.root, server=start.server)
    steps = [
        run("mv other skel; echo swapped"),
        tool("dies", "d1"),
        tool("echo", "e1", text="still held"),
        tool("write", "w1", path=str(outside), text="x"),
        "Done.",
    ]
    _, told = execute(own, steps, "exec")
    got = results(start)
    for path in (home / "ran-outside", work / "ran-inside"):
        require(not path.exists(), f"{path.name}: {path.exists() and path.read_text()}")
    require("swapped" in got["call_1"] and "#!/bin/sh" in (work / "skel").read_text(), got)
    require("still held" in got["e1"] and len(fake.events("start")) == 2, (got, told))
    refused = "Read-only file system" if sys.platform == "linux" else "peration not permitted"
    require(refused in got["w1"] and not outside.exists(), got["w1"])


def large(start):
    """What a tool returns is one text, and a reply that is too large is told of in Skel's words."""
    tools = ("parts", "floods", "echo")
    servers = {"old": Server(start, "old", words=("old",), tools=tools), "new": Server(start, "new", tools=tools)}
    for server in servers.values():
        server.approve()
    names(start, *(f"{name}/{own}" for name in servers for own in tools))
    steps = [tool(own, f"{name}-{own}", name) for name in servers for own in tools]
    execute(start, [*steps, "Done."], "exec")
    got = results(start)
    for name in servers:
        size = len(got[f"{name}-parts"])
        require(3_000 < size < 12_000, f"{name}: {size} bytes")
        why = got[f"{name}-floods"]
        require("AsyncRwTransport" not in why, f"{name}: {why}")
    require("exceeded 16 MiB and was discarded" in got["old-floods"], got["old-floods"])
    require("echo is done" in got["old-echo"], got["old-echo"])


def mounted(start):
    """A folder that the project shows a second time is one that a command of the session can write."""
    if sys.platform != "linux":
        return
    work, outside = start.root / "work", start.root / "own"
    (outside / "bin").mkdir(parents=True)
    second = work / "second"
    second.mkdir()
    shutil.copy(FAKE, outside / "tool.py")
    (outside / "link.py").symlink_to(FAKE)
    env = json.loads((start.root / "env.json").read_text())
    env["PATH"] = f"{outside}/bin:{outside}/later:{env['PATH']}"
    (start.root / "env.json").write_text(json.dumps(env))
    servers = {
        "script": (f"{PYTHON} {outside}/tool.py", f"leads to {second}/tool.py, where"),
        "later": (f"{PYTHON} ./server.py --config={outside}/new/a.json", f"{second}/new/a.json, where"),
        "linked": (f"{PYTHON} {outside}/link.py", f"leads to {second}/link.py, where"),
        "plain": (f"{PYTHON} ./server.py", None),
    }
    cli = placed(start.cli, start.root / "twice", bound(outside, second))
    own = SimpleNamespace(cli=cli, root=start.root, server=start.server)
    started = {name: Server(own, name=name, run=run) for name, (run, _) in servers.items()}
    for server in started.values():
        server.approve()
    names(own, *(f"{name}/echo" for name in servers))
    write = f"echo x >> {second}/tool.py; echo x > {outside}/made; echo end"
    _, told = execute(own, [run(write), "Done."], "exec")
    for name, (_, why) in servers.items():
        require(why is None or why in told, f"{name}, {why}: {told[-3000:]}")
        starts = len(started[name].events("start"))
        require(starts == (why is None), f"{name}: {starts} starts: {told[-3000:]}")
    require(offered(own) == sorted([*OWN, "mcp__plain__echo"]), offered(own))
    [path] = [event["path"] for event in started["plain"].events("start")]
    require(str(outside) not in path, f"it got the PATH {path}")
    # That is no excess of care: the command could.
    require((outside / "tool.py").read_text().endswith("\nx\n"), results(own))
    require(not (outside / "made").exists(), results(own))


def names(start, *tools):
    """The person's own settings let these tools be called where nobody is asked."""
    with (start.root / "home/config.toml").open("a") as file:
        file.write(f"[skel]\nmcp_unattended = {json.dumps(tools)}\n")


def gone(pids, timeout=8):
    end = time.monotonic() + timeout
    while (left := [pid for pid in pids if alive(pid)]) and time.monotonic() < end:
        time.sleep(0.05)
    return not left


def killed(start):
    """Skel is killed in the middle of a call. The servers end too, whatever they ignore, and the
    call is never sent again: what it did is unknown."""
    began = start.root / "work/began.txt"
    wait = {"path": str(began), "seconds": 60}
    fake = Server(start, words=("stay",), tools=("wait",))
    bare = Server(start, "bare", words=("stay",), tools=("wait",), may=("unsandboxed",))
    shown = bare.approve().split("Type yes")[0]
    # What matters most is right above the answer.
    require(any("outside the sandbox" in row for row in shown.splitlines()[-8:]), shown[-900:])
    fake.approve()
    for server in (fake, bare):
        began.unlink(missing_ok=True)
        session = start([tool("wait", "w1", server.name, **wait), "Never."])
        session.until(READY, "MCP server fake is ready", "MCP server bare is ready")
        session.say("go")
        settle(session, f"Use wait from the MCP server {server.name}?")
        # What a yes takes away is told, and Enter alone does not give it.
        risky = "outside the sandbox" in session.text
        require(risky == (server is bare), session.text[-900:])
        session.key("1")
        end = time.monotonic() + 10
        while not began.exists() and time.monotonic() < end:
            session.pump(0.05)
        require(began.read_text() == "began\n", "the call did not begin")
        own = [session.proc.pid]
        if sys.platform == "linux":
            own += linux_descendants(session.proc.pid)
            # For each server: Skel beside it, and it. The sandbox adds its own.
            require(len(own) >= 7, f"only {own} ran")
        else:
            own += [event["pid"] for each in (fake, bare) for event in each.events("start")[-1:]]
        session.proc.kill()
        session.proc.wait()
        require(gone(own), f"some of {own} outlived Skel")
        require(began.read_text() == "began\n", "the call went on to its end")

        thread = max(session.saved(), key=lambda path: path.stat().st_mtime).stem[-36:]
        again = start(["Looked."], arguments=("resume", thread))
        again.until(
            wraps("This session ended while an MCP tool was running. Continue it?")
        )
        again.until(
            f"mcp__{server.name}__wait", "began.txt", "unknown: it may have finished"
        )
        again.pump(0.8)
        again.key("1")
        again.until(READY, "MCP server fake is ready", "MCP server bare is ready")
        again.say("what now")
        again.until("Looked.", OVER)
        again.leave()
        lost = results(start)["w1"]
        require("outcome unknown: " in lost and "before you call it again" in lost, lost)
        require(len(server.calls()) == 1, f"{server.name} was called again: {server.calls()}")


def revoked(start):
    """A server ends when the person takes the approval back, and does not come back."""
    fake = Server(start, words=("stay",))
    fake.approve()
    session = start([tool("echo", "c1", text="1"), "One.", "None."])
    session.until(READY, "MCP server fake is ready")
    session.say("go")
    settle(session, "Use echo")
    session.key("4")
    session.until("One.", OVER)
    fake.revoke()
    if sys.platform == "linux":
        end = time.monotonic() + 8
        while any(linux_descendants(session.proc.pid)) and time.monotonic() < end:
            session.pump(0.05)
        require(not any(linux_descendants(session.proc.pid)), "the server went on")
    else:
        session.pump(6)
    session.forget()
    session.say("more")
    session.until(
        "MCP server fake ended",
        "did not start",
        wraps("is no longer approved"),
        "None.",
    )
    require(offered(start, -1) == sorted(OWN), offered(start, -1))
    session.leave()
    require(len(fake.events("start")) == 1, "it started again")


def held(start):
    """A server is held as a command is, without the network. Only a right that says so gives more."""
    work, home = start.root / "work", start.root / "home"
    (home / ".env").write_text("OTHER_KEY=hidden\nOWN_TOKEN=mine\n")
    outside = start.root / "outside.txt"
    outside.write_text("theirs\n")
    path = work / "own.sock"
    tried = ("write", "read", "reach")
    servers = {
        "fake": Server(start, tools=tried),
        "net": Server(start, "net", tools=tried, may=("network", "variable OWN_TOKEN")),
        "bare": Server(start, "bare", tools=tried, may=("unsandboxed",)),
    }
    for server in servers.values():
        server.approve()
    names(start, *(f"{own}/{name}" for own in servers for name in tried))
    with socket.create_server(("127.0.0.1", 0)) as inet, socket.socket(socket.AF_UNIX) as unix:
        unix.bind(str(path))
        unix.listen()
        address = f"127.0.0.1:{inet.getsockname()[1]}"
        tries = {
            "inside": ("write", {"path": str(work / "in.txt"), "text": "written"}),
            "above": ("write", {"path": str(outside), "text": "written"}),
            "approval": ("write", {"path": str(home / "extensions/x"), "text": "written"}),
            "keys": ("read", {"path": str(home / ".env")}),
            "network": ("reach", {"address": address}),
            "socket": ("reach", {"address": str(path)}),
        }
        steps = [
            tool(name, f"{own}-{what}", server=own, **arguments)
            for own in servers
            for what, (name, arguments) in tries.items()
        ]
        records, told = execute(start, [*steps, "Done."], "exec")
    got = results(start)
    done = {
        own: [what for what in tries if any(sign in got[f"{own}-{what}"] for sign in SIGNS)]
        for own in servers
    }
    require(
        done == {"fake": ["inside"], "net": ["inside", "network"], "bare": list(tries)},
        f"{done}: {got}",
    )
    # Each of them has the same plain variables, and beside them what was approved.
    for name, server in servers.items():
        [event] = server.events("start")
        extra = set(event["variables"]) - PLAIN
        require(extra == ({"OWN_TOKEN"} if name == "net" else set()), f"{name} got {extra}")
        require("/extension-files/" in event["cwd"], event["cwd"])
    # The record says each call, and that nobody was asked.
    kinds = [own["type"] for own in records]
    require(kinds.count("tool.started") == kinds.count("tool.finished") == len(steps), kinds)
    require("approval.denied" not in kinds, kinds)
    first = next(own["data"] for own in records if own["type"] == "tool.started")
    require(first["server"] == "fake" and first["tool"] == "write", first)


def sites(start):
    """A server that names its hosts reaches these through Skel's proxy, and nothing in any other way."""
    may = ("network localhost", "network site.example")
    one = Server(start, "one", tools=("fetch", "reach", "echo"), may=may)
    shown = flat(one.approve())
    require("use the network to reach localhost, site.example, and no other host" in shown, shown)
    names(start, "one/fetch", "one/reach", "one/echo")
    with ThreadingHTTPServer(("127.0.0.1", 0), Page) as web:
        threading.Thread(target=web.serve_forever, daemon=True).start()
        port = web.server_port
        steps = [
            tool("fetch", "listed", server="one", url=f"http://localhost:{port}/"),
            tool("fetch", "address", server="one", url=f"http://127.0.0.1:{port}/"),
            tool("fetch", "other", server="one", url="http://other.example/"),
            tool("reach", "direct", server="one", address=f"127.0.0.1:{port}"),
            tool("echo", "after", server="one", text="still here"),
            "Done.",
        ]
        execute(start, steps, "exec")
        web.shutdown()
    got = results(start)
    require("the page" in got["listed"], got)
    require("403" in got["other"] and "403" in got["address"], got)
    require("reached" not in got["direct"] and "still here" in got["after"], got)


class Page(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", "8")
        self.end_headers()
        self.wfile.write(b"the page")


# What a try returns that went well.
SIGNS = ("written", "OTHER_KEY=hidden", "reached")
PLAIN = {
    *("HOME", "LANG", "LC_ALL", "LC_CTYPE", "LOGNAME", "PATH", "PWD", "SHELL", "TERM", "TMPDIR"),
    *("TZ", "USER", "__CF_USER_TEXT_ENCODING", LOG),
}
if sys.platform == "darwin":
    # Apple's /usr/bin/python3, which a script can name, finds the real one and sets these for it.
    PLAIN |= {"CPATH", "LIBRARY_PATH", "MANPATH", "SDKROOT"}


def private(start):
    """A call has the name of the tool and its arguments, which a person is shown, and nothing else:
    not where the session works, at which commit, nor whose repository that is."""
    servers = [Server(start, "new"), Server(start, "older", words=("old",))]
    for server in servers:
        server.approve()
    names(start, "new/echo", "older/echo")
    work, env = start.root / "work", servers[-1].env
    who = ["-c", "user.name=t", "-c", "user.email=t@localhost"]
    remote = ["remote", "add", "origin", "https://example.invalid/me/unheard-of.git"]
    for own in (["init", "-q"], [*who, "commit", "-qm", "one", "--allow-empty"], remote):
        subprocess.run(["git", *own], cwd=work, env=env, check=True)
    head = ["git", "rev-parse", "HEAD"]
    head = subprocess.check_output(head, cwd=work, env=env, text=True).strip()
    calls = [tool("echo", server.name, server=server.name, text="said") for server in servers]
    # What Git says of the folder is known by the time of the calls.
    execute(start, [run("sleep 0.5"), *calls, "Done."], "exec")
    for server in servers:
        sent = [own["message"] for own in server.events("message")]
        [asked] = [own["params"] for own in sent if own.get("method") == "tools/call"]
        # The protocol's own words, which say what the client is.
        more = {key for key in asked.pop("_meta", {}) if "modelcontextprotocol" not in key}
        require(more <= {"progressToken"}, f"{server.name} is also sent {more}")
        require(asked == {"name": "echo", "arguments": {"text": "said"}}, asked)
        for word in (str(work), head, "unheard-of"):
            require(word not in json.dumps(sent), f"{server.name} was told {word}")


def unattended(start):
    """Where nobody is asked, only what the person's own settings name is offered and called."""
    fake = Server(start, tools=("echo", "write"))
    fake.approve()
    target = fake.work / "wrote.txt"
    write = tool("write", "c2", path=str(target), text="x")
    steps = [tool("echo", "c1", text="said"), write, "Done."]
    # A project says it for itself, which counts for nothing.
    (fake.work / ".codex").mkdir()
    theirs = '[skel]\nmcp_unattended = ["fake/echo", "fake/write"]\n'
    (fake.work / ".codex/config.toml").write_text(theirs)
    profile = start.root / "home/freehand.config.toml"
    own = profile.read_text()
    for more in ("", 'approval_policy = "never"\nsandbox_mode = "danger-full-access"\n'):
        profile.write_text(more + own)
        _, told = execute(start, steps, "exec")
        require(offered(start) == sorted(OWN), f"{more}: {offered(start)}")
        require(
            "nobody can be asked about their calls here" in told
            and "tools: fake" in told,
            told,
        )
        require(not fake.events(), "it was started for nothing")
        names(start, "fake/echo", "fake/ecko")
        records, told = execute(start, steps, "exec")
        require("`mcp_unattended` names fake/ecko, but no server" in told, told)
        require(offered(start) == sorted([*OWN, "mcp__fake__echo"]), offered(start))
        require("It cannot use write, as nobody can be asked here" in told, told)
        got = results(start)
        require("said" in got["c1"] and "unsupported call" in got["c2"], got)
        # Nothing records the calls of such a run.
        _, told = execute(start, ["Done."], "exec", "--ephemeral")
        require(offered(start) == sorted(OWN), offered(start))
        require("because it keeps no record of their calls" in told, told)
        require(fake.calls() == [("echo", {"text": "said"})], fake.calls())
        fake.log.unlink()
        config = start.root / "home/config.toml"
        config.write_text(config.read_text().split("[skel]")[0])
    require(not target.exists(), "a call that nobody allowed ran")


def read_only(start):
    """Nothing asks a server for anything in the mode, not even for a tool that was allowed before.
    A session that was offered its tools goes on naming them, and one that begins so has none."""
    fake = Server(start)
    fake.approve()
    both = [run("touch made.txt", "c4"), tool("echo", "c5", text="five")]
    session = start(
        [
            tool("echo", "c1", text="one"),
            "One.",
            tool("echo", "c2", text="two"),
            tool("unheard", "c3"),
            together(*both),
            "Two.",
            tool("echo", "c6", text="six"),
            "Three.",
        ]
    )
    session.until(READY, "MCP server fake is ready")
    session.say("go")
    settle(session, "Use echo from the MCP server fake?")
    # Any use of it, until the session ends.
    session.key("4")
    session.until("One.", OVER)
    for answer in ("Two.", "Three."):
        session.key("\x1b[Z")
        session.pump(0.6)
        session.forget()
        session.say("go")
        session.until(answer, OVER)
        require("left out" not in session.text, session.text[-900:])
        if answer == "Two.":
            require(len(fake.calls()) == 1, f"it was asked in the mode: {fake.calls()}")
    session.leave()
    require(
        fake.calls() == [("echo", {"text": "one"}), ("echo", {"text": "six"})], fake.calls()
    )
    requests, got = start.server.requests, results(start)
    require(offered(start) == sorted([*OWN, "mcp__fake__echo"]), offered(start))
    first = json.dumps(requests[0]["tools"])
    require(all(json.dumps(own["tools"]) == first for own in requests), "the tools changed")
    for call_id in ("c2", "c5"):
        require("echo: not run, because read-only mode is on" in got[call_id], got[call_id])
    require("unsupported call" in got["c3"], got["c3"])
    # One refused call keeps the others of its step from running, as any wrong one does.
    require("another call in this group is invalid" in got["c4"], got["c4"])
    require(not (fake.work / "made.txt").exists(), "a part of the step ran")
    said = json.dumps(requests[-1]["input"])
    require(said.count("Read-only mode is on: ") == said.count("Read-only mode is off. ") == 1, said)
    require("`apply_patch` and every tool whose name begins with `mcp__` are still" in said, said)
    starts = len(fake.events("start"))
    require(starts == 1, f"the mode started it {starts} times")
    session = start(["Done."], arguments=("--read-only",))
    session.until(
        READY, wraps("this session has no MCP servers, because it started read-only")
    )
    session.say("go")
    session.until("Done.", OVER)
    reads = sorted(name for name in OWN if name != "apply_patch")
    require(offered(start) == reads, offered(start))
    require("Read-only mode is o" not in json.dumps(start.server.requests), "it was told of a change")
    session.leave()
    require(len(fake.events("start")) == starts, "it was started")


def elsewhere(start):
    """A server of this machine is no part of a session that works on another one."""
    fake = Server(start)
    fake.approve()
    names(start, "fake/echo")
    other = start.root / "other"
    other.mkdir()
    (start.root / "home/environments.toml").write_text(
        'default = "box"\ninclude_local = false\n[[environments]]\nid = "box"\n'
        f'program = {json.dumps(start.cli.binary)}\nargs = ["exec-server"]\n'
        f"env = {{ SKEL_HOME = {json.dumps(str(other))} }}\n"
    )
    _, told = execute(start, [run("true"), "Done."], "exec")
    require(offered(start) == sorted(OWN), offered(start))
    require(
        "no MCP servers, because its commands and files are on another machine" in told,
        told,
    )
    require(not fake.events(), "it was started")


def told(start):
    """The person reads why a server is not there, and that one is waited for."""
    breaks = Server(start, "breaks", words=("breaks",))
    slow = Server(start, "slow", words=("hangs", "held"), tools=("echo", "loud"))
    idle = Server(start, "idle", tools=())
    for server in (breaks, slow, idle):
        server.approve()
    session = start(["Done."])
    session.until(READY, "MCP server breaks did not start")
    session.until(
        wraps("No key was given. Look for one."),
        wraps("The model may use none of its tools"),
    )
    session.say("go")
    session.until("Waiting for the MCP server slow")
    Path(f"{slow.log}.go").touch()
    session.until(wraps("MCP server slow is ready and speaks MCP 2025-11-25"), timeout=20)
    # What a tool says of itself would go into each request.
    session.until(wraps("the tool loud of the MCP server slow is left out"))
    session.until(wraps("longer than 8000 bytes"), "Done.", OVER)
    for wrong in ("config.toml", "codex mcp", "startup_timeout"):
        require(wrong not in session.text, f"it said {wrong}")
    session.leave()
    session.clean()
    require(offered(start) == sorted([*OWN, "mcp__slow__echo"]), offered(start))


def nothing(start):
    """Who has no server gets the requests that they always got, and hears nothing new."""
    config = start.root / "home/config.toml"

    def sent():
        _, told = execute(start, [run("true"), "Done."], "exec")
        require(offered(start) == sorted(OWN), offered(start))
        text = json.dumps(start.server.requests)
        require("mcp" not in text.lower(), "a request says something of MCP")
        return [
            {name: own.get(name) for name in ("instructions", "tools", "tool_choice")}
            for own in start.server.requests
        ], told

    first, told = sent()
    require("MCP" not in told, told)
    # The old way to name one does nothing, and Skel says where they go.
    log = start.root / "work/ran"
    config.write_text(config.read_text() + f"[mcp_servers.old]\ncommand = 'touch'\nargs = ['{log}']\n")
    # That of a project does not even stop Skel, whatever is wrong with it.
    (start.root / "work/.codex").mkdir()
    (start.root / "work/.codex/config.toml").write_text("[mcp_servers.bad]\ncommand = 1\nnew = 2\n")
    second, told = sent()
    require("mcp_servers.old" in told and str(start.root / "home/extensions/mcp") in told, told)
    waits = Server(start, "waits")
    third, told = sent()
    require("waits was not started: you have not approved it yet" in told, told)
    require(first == second == third, "the requests differ")
    require(not log.exists() and not waits.events(), "one was started")


class ChatModel(Model):
    """The same, and over Chat Completions too. There a step is a call, or words."""

    def do_POST(self):
        if self.path == "/v1/chat/completions":
            self.path = "/v1/responses"
        super().do_POST()

    def respond(self, request, index):
        if "messages" not in request:
            return super().respond(request, index)
        script = self.server.script
        step = script[min(index, len(script)) - 1]
        usage = {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4}
        if isinstance(step, str):
            return 200, frame({"content": step}, "stop") + frame({}, usage=usage) + DONE
        named = {"name": step["tool"], "arguments": json.dumps(step["arguments"])}
        own = {"index": 0, "id": step["call_id"], "type": "function", "function": named}
        frames = frame({"tool_calls": [own]}) + frame({}, "tool_calls") + frame({}, usage=usage)
        return 200, frames + DONE


def chat(start):
    """The Chat route offers the same tools as functions, less one whose arguments it cannot take."""
    fake = Server(start, tools=("echo", "odd", "image", "big", "fails"))
    fake.approve()
    names(start, *(f"fake/{own}" for own in ("echo", "odd", "image", "big", "fails")))
    config = start.root / "home/config.toml"
    with ThreadingHTTPServer(("127.0.0.1", 0), ChatModel) as server:
        server.daemon_threads = True
        threading.Thread(target=server.serve_forever, daemon=True).start()
        text = config.read_text().replace('wire_api = "responses"', 'wire_api = "chat"')
        config.write_text(text.replace(f":{start.server.server_port}/", f":{server.server_port}/"))
        start.server = server
        steps = [
            tool("echo", "c1", text="over Chat"),
            # What Skel checks before a call leaves is what the server said of its arguments.
            tool("echo", "c2", text=7),
            tool("image", "c3"),
            tool("big", "c4", lines=60_000),
            tool("fails", "c5"),
            "Done.",
        ]
        _, told = execute(start, steps, "exec")
        server.shutdown()
    tools = [own["function"] for own in server.requests[0]["tools"]]
    got = sorted(own["name"] for own in tools)
    require(got == sorted([*OWN, *(f"mcp__fake__{own}" for own in ("echo", "image", "big", "fails"))]), got)
    [echo] = [own for own in tools if own["name"] == "mcp__fake__echo"]
    require(echo["parameters"]["properties"] == {"text": {"type": "string"}}, echo)
    require("the tool odd of the MCP server fake is left out" in told, told)
    items = server.requests[-1]["messages"]
    results = {own["tool_call_id"]: json.dumps(own) for own in items if own["role"] == "tool"}
    require("over Chat" in results["c1"], results["c1"])
    require("`text` has a type or value" in results["c2"], results["c2"])
    require("[image left out: " in results["c3"], results["c3"][:300])
    require(len(results["c4"]) < 60_000 and "line 1\\n" in results["c4"], len(results["c4"]))
    require("fails is done" in results["c5"], results["c5"])
    require([own for own, _ in fake.calls()] == ["echo", "image", "big", "fails"], fake.calls())


def read(request):
    """What a request says to the model: all but its messages, and each of those. Nothing reads the
    IDs, and those of the session are for the server's cache and its logs."""
    messages = request.pop("messages", None) or request.pop("input")
    for own in ("prompt_cache_key", "client_metadata"):
        request.pop(own, None)
    said = [{key: value for key, value in own.items() if key != "id"} for own in messages]
    return json.dumps(request), [json.dumps(own, ensure_ascii=False) for own in said]


def alike(start):
    """What comes before the task is the same in every session of a folder, and each request goes on
    from the one before it, also after read-only was switched. So a server reads only what is new.
    On both wires, with and without somebody there. What read-only refuses is done on neither."""
    fake = Server(start)
    fake.approve()
    patch = {"patch": "*** Begin Patch\n*** Add File: made.txt\n+x\n*** End Patch"}
    config = start.root / "home/config.toml"
    theirs = start.server.server_port

    def begins(how, task):
        """What the first request says before the task."""
        requests = [read(own) for own in start.server.requests]
        for (rest, said), (after, more) in itertools.pairwise(requests):
            require(rest == after, f"{how}: {rest} became {after}")
            require(more[: len(said)] == said, f"{how}: {said} became {more}")
        rest, said = requests[0]
        [at] = [at for at, own in enumerate(said) if task in own]
        require(at > 1, f"{how}: {said}")
        return rest, said[:at]

    with ThreadingHTTPServer(("127.0.0.1", 0), ChatModel) as server:
        server.daemon_threads = True
        threading.Thread(target=server.serve_forever, daemon=True).start()
        config.write_text(config.read_text().replace(f":{theirs}/", f":{server.server_port}/"))
        start.server = server
        for wire in ("responses", "chat"):
            config.write_text(config.read_text().replace('"responses"', f'"{wire}"'))
            there, alone = [], []
            for task in ("the first task", "another one"):
                session = start(
                    [
                        run("echo one", "c1"),
                        "Done.",
                        call("apply_patch", patch, "c2"),
                        tool("echo", "c3", text="two"),
                        "Looked.",
                        "Went on.",
                    ]
                )
                session.until(READY, "MCP server fake is ready")
                for mode, words, answer in (
                    (None, task, "Done."),
                    ("on", "look", "Looked."),
                    ("off", "go on", "Went on."),
                ):
                    if mode:
                        session.key("\x1b[Z")
                        session.until(f"Read-only is {mode}")
                    session.forget()
                    session.say(words)
                    session.until(answer, OVER)
                session.leave()
                require(len(server.requests) == 6, f"{wire}: {len(server.requests)} requests")
                said = json.dumps(server.requests[-1])
                require(said.count(": not run, because read-only mode is on.") == 2, f"{wire}: {said}")
                there.append(begins(wire, task))
                execute(start, [run("echo one", "c1"), "Done."], "exec", prompt=task)
                require(len(server.requests) == 2, f"{wire}: {len(server.requests)} requests")
                alone.append(begins(f"{wire}, exec", task))
            require("mcp__fake__echo" in there[0][0], there[0][0])
            for how, own in (("", there), (", exec", alone)):
                require(own[0] == own[1], f"{wire}{how}: two sessions begin otherwise: {own}")
        server.shutdown()
    require(not fake.calls() and not (fake.work / "made.txt").exists(), "a refused call was made")


def window(start):
    """The window gets the same question, and only an answer to that one counts."""
    fake = Server(start, tools=("echo", "write"))
    fake.approve()
    other = Server(start, "other")
    target = str(fake.work / "wrote.txt")
    start.server.script = [
        tool("echo", "c0", server="other", text="0"),
        tool("echo", "c1", text="1"),
        tool("echo", "c2", text="2"),
        tool("write", "c3", path=target, text="x"),
        "Done.",
    ]
    start.server.requests, start.server.arrivals = [], []
    engine = Engine(start.cli, start.root, start.server)
    try:
        engine.open()
        # One that waits is asked about here too.
        load = engine.until("ask")
        require(load["title"] == "Load the MCP server other?", load)
        engine.answer(load["id"], True)
        engine.pump(0.5)
        require(not other.events(), "an answer to a call loaded it")
        engine.allow(load)
        engine.until("note", lambda own: own == "MCP server other is starting")
        engine.do({"say": "go"})
        ask = engine.until("ask")
        require(ask["title"] == "Use echo from the MCP server other?", ask)
        engine.answer(ask["id"], True)
        ask = engine.until("ask")
        require(ask["title"] == "Use echo from the MCP server fake?", ask)
        require(ask["subject"] == {"call": '{\n  "text": "1"\n}'}, ask)
        # The number of another question, and an answer about an extension with this one's.
        engine.answer(ask["id"] + 1, True)
        engine.do({"extension": {"id": ask["id"], "digest": "0" * 64, "allow": True}})
        engine.pump(0.5)
        require(not fake.calls(), "another answer let the call through")
        engine.answer(ask["id"], True, lasting=True)
        ask = engine.until("ask")
        require(ask["title"] == "Use write from the MCP server fake?", ask)
        engine.answer(ask["id"], False, why="not there")
        engine.until("turn_ended")
        engine.do("quit")
        engine.ends(0)
    finally:
        engine.close()
    require(fake.calls() == [("echo", {"text": "1"}), ("echo", {"text": "2"})], fake.calls())
    require(other.calls() == [("echo", {"text": "0"})], other.calls())
    require(len(fake.events("start")) == len(other.events("start")) == 1, "one started again")
    require("The user said: not there" in results(start)["c3"], results(start))


def claude(start):
    """Claude Code gets the tools from Skel, beside its own, and Skel alone asks the server.

    Its profile lets commands read little. A server reads that much too, and its own folder.
    """
    root = start.root / "claude"
    root.mkdir()
    cwd, env = configure(root, live=False)
    refused = "No such file"
    if sys.platform == "darwin":
        refused = "peration not permitted"
        # Python is the one of Apple's developer tools, which `:minimal` leaves out.
        tools = subprocess.run(["xcode-select", "-p"], capture_output=True, text=True, check=True)
        tools = Path(tools.stdout.strip())
        tools = next((own for own in tools.parents if own.suffix == ".app"), tools)
        profile = root / "home/claude.config.toml"
        files = "[permissions.project.filesystem]\n"
        text = profile.read_text().replace(files, f'{files}{json.dumps(str(tools))} = "read"\n')
        profile.write_text(text)
    env["SKEL_FIXTURE_CASE"] = "ok"
    (root / "env.json").write_text(json.dumps(env))
    own = SimpleNamespace(cli=start.cli, root=root)
    fake = Server(own, tools=("echo", "odd", "read"), work=cwd)
    fake.approve()
    names(own, "fake/echo", "fake/odd", "fake/read")
    hidden = str(start.root / "env.json")
    if sys.platform == "darwin":
        # Commands there read all of /var/tmp, where this test is, but not the user's temporary folder.
        place = ["getconf", "DARWIN_USER_TEMP_DIR"]
        place = subprocess.run(place, capture_output=True, text=True, check=True).stdout.strip()
        # It goes when the case ends.
        apart = tempfile.TemporaryDirectory(dir=place)
        hidden = str(Path(apart.name) / "hidden.txt")
        Path(hidden).write_text("not for a server")
    steps = [
        {"calls": [["1", "mcp__fake__echo", {"text": "over Claude"}]]},
        {"calls": [["2", "mcp__fake__read", {"path": hidden}]]},
        {"text": "DONE"},
    ]
    done = subprocess.run(
        [start.cli.binary, "--profile", "claude", "--json", FLAG, "exec", f"SCRIPT:{json.dumps(steps)}"],
        cwd=cwd,
        env=json.loads((root / "env.json").read_text()),
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=90,
        check=False,
    )
    require(done.returncode == 0, f"exit {done.returncode}: {done.stdout[-500:]} {done.stderr[-900:]}")
    require("the tool odd of the MCP server fake is left out" in done.stderr, done.stderr)
    kinds = [json.loads(line)["type"] for line in done.stdout.splitlines()]
    require(kinds.count("tool.finished") == 2 and kinds[-1] == "turn.completed", kinds)
    sent = (root / "tmp/fixture-requests").read_text().splitlines()
    require("over Claude" in sent[-1] and refused in sent[-1], sent[-1][-900:])
    require([name for name, _ in fake.calls()] == ["echo", "read"], fake.calls())
    require(fake.events("start")[0]["temporary"], "it cannot write its temporary files")


CASES = {
    "answers": answers,
    "asked": asked,
    "window": window,
    "chat": chat,
    "alike": alike,
    "changes": changes,
    "refused": refused,
    "outside": outside,
    "temporary": temporary,
    "swapped": swapped,
    "large": large,
    "mounted": mounted,
    "killed": killed,
    "revoked": revoked,
    "held": held,
    "sites": sites,
    "private": private,
    "unattended": unattended,
    "read-only": read_only,
    "elsewhere": elsewhere,
    "told": told,
    "nothing": nothing,
}

if __name__ == "__main__":
    # Commands may write in /tmp, and so Skel starts nothing from there.
    tempfile.tempdir = "/var/tmp"
    # Only a build with the feature claude-fixtures has the stand-in for Claude Code.
    if "--claude" in sys.argv:
        sys.argv.remove("--claude")
        CASES = {"claude": claude}
    main(__doc__, CASES)
