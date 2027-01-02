"""Use Skel's real desktop window as a person would, against a loopback model.

    python3 scripts/verify_desktop.py --window desktop/target/debug/skel-desktop \\
        --binary codex-rs/target/dev-small/skel [--claude FIXTURE_BINARY] [--pictures DIR]

The window is a debug build, or one with the `tooling` feature. It opens on a display of its own
that nobody sees, is clicked and typed into, and is checked by what it shows, what the model was
sent and what ran. No model or account is contacted. `--claude` takes a build of Skel with
`claude-fixtures` and shows the states of a Claude account.
"""

import argparse
import contextlib
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from http.server import ThreadingHTTPServer
from pathlib import Path

import desktop_display
import verify_skel_tui as tui
import verify_skel_window as engines
from probe_agent_profile import HEADLESS, fixture_config, fixture_env
from verify_skel_tui import ESCALATED, WAIT, alive, coming, require, run

# One regular expression that is matched for longer than anybody lives.
STUCK = "return [{ text: String(/^(a|a)*b$/.test('a'.repeat(99))) }];\n"
PATCH = "*** Begin Patch\n*** Update File: a.txt\n@@\n-one\n+two\n*** Add File: b.txt\n+new\n*** End Patch"


class Person:
    """Someone at the window, and all that is around it."""

    def __init__(self, options, display, root, server, env=None, cwd=None):
        self.options, self.display, self.root, self.server = options, display, root, server
        self.cwd = cwd or root / "work"
        self.env = env or json.loads((root / "env.json").read_text())
        for name in ("XDG_RUNTIME_DIR", "WAYLAND_DISPLAY", *desktop_display.BEHIND):
            if name in display.env:
                self.env[name] = display.env[name]
        self.env["XDG_CONFIG_HOME"] = str(root / "config")
        self.windows = []
        self.w = None

    def open(self, *arguments, engine=None):
        command = [self.options.window, "--engine", engine or self.options.binary]
        log = open(self.root / "window.log", "ab")
        command += [*arguments, str(self.cwd)]
        self.w = desktop_display.Window(command, self.env, stdout=log, stderr=log)
        self.windows.append(self.w)
        return self.w

    def log(self):
        return (self.root / "window.log").read_text(errors="replace")[-1500:]

    # What is on the screen.
    def shown(self, **what):
        found = self.w("find", limit=50, **what)
        return found["candidates"] or [own for own in [found["match"]] if own]

    def sees(self, text, timeout=10):
        try:
            self.w("wait", text=text, timeout=timeout)
        except RuntimeError as error:
            raise RuntimeError(f"{text!r} did not come: {error}; {self.log()}") from None

    def written(self):
        """What is in the message box."""
        found = self.shown(key="prompt")
        return found[0].get("text", "") if found else ""

    def there(self, key, timeout=20):
        try:
            self.w("wait", key=key, timeout=timeout)
        except RuntimeError as error:
            raise RuntimeError(f"{key} did not come: {error}; {self.log()}") from None

    def has_keys(self, key):
        """It gets the keys, and shows that by a ring, or by its caret where something is written."""

        def found():
            every = self.w("tree")["tree"]["elements"]
            return [own for own in every if own["focused"] and own["path"].endswith(key)]

        self.until(found, f"the keys to go to {key}")
        [own] = found()
        require(own["focusVisible"] or own["role"] == "textbox", f"nobody sees that {key} has the keys")

    def gone(self, timeout=20, **what):
        end = time.monotonic() + timeout
        while self.shown(**what):
            require(time.monotonic() < end, f"{what} is still there")
            time.sleep(0.05)

    # What the person does.
    def tap(self, key):
        self.there(key)
        self.w.tap(key)

    def keys(self, *events):
        self.w.keys(*events)

    def reach(self, key):
        """Scrolls the page of the settings until it shows `key`, and presses that."""
        self.there(key)
        for _ in range(30):
            x, y, across, down = self.shown(key=key)[0]["rect"]
            if 190 < y and y + down < 660:
                break
            self.w("input", events=[{"t": 0, "type": "wheel", "x": 620, "y": 400, "dy": -80 if y > 400 else 80}])
            time.sleep(0.1)
        self.w.tap(key)

    def say(self, text):
        self.tap("prompt")
        self.keys(f"text:{text}", "Enter")

    def start(self, profile="freehand"):
        self.there("model-button")
        if profile != "freehand":
            self.model(profile)
            self.gone(key="models-input")
        self.tap("start")
        self.opens()

    def model(self, profile, model=None):
        """Chooses a model of `profile`, or its own, in the picker of a new session."""
        self.tap("model-button")
        self.there("models-input")
        self.keys(f"text:{model or profile}")

        def found():
            every = self.shown(role="option")
            return [own for own in every if profile in own["label"] and (not model or model in own["label"])]

        self.until(found, f"a model of {profile}")
        self.w.tap(found()[0]["path"])

    def opens(self):
        """The session is there, whose message box is not that of the form."""
        self.there("place")
        self.there("prompt")

    def asked(self):
        """A question, once it takes answers."""
        self.there("ask-card")
        self.sees("or a number")

    def picture(self, name, rest=True):
        if self.options.pictures:
            if rest:
                self.w("wait", idle=True, timeout=10)
            # The window writes only into its own folder for such things.
            own = self.w.pictures / f"{name}.png"
            self.w.snap(own)
            shutil.move(own, Path(self.options.pictures) / own.name)

    def across(self):
        """How many points the window has across, at the size it is drawn at."""
        return self.shown(key="zoom")[0]["rect"][2]

    def kept(self, name):
        """What the window remembers of `name`."""
        with contextlib.suppress(OSError, ValueError):
            return json.loads((self.root / "config/skel-desktop.json").read_text()).get(name)

    def look(self, name):
        """The person chooses it in the settings, which lie over whatever there is."""
        self.keys("cmd+,")
        self.there("set-look")
        self.tap(f"set-look/segment{['System', 'Light', 'Dark'].index(name)}")
        self.until(lambda: self.kept("look") == name, f"{name} to be kept")
        self.keys("cmd+,")
        self.gone(key="set-look")

    def settings(self, page):
        self.keys("cmd+,")
        self.there("settings-close")
        self.tap(f"settings-{page}")
        self.until(lambda: self.shown(key="settings-title")[0].get("text") == page, page)

    def pictures(self, name, rest=True):
        """Both appearances, at the usual width and in a narrow window. Without `rest` something moves
        all the time, so that the window never comes to rest."""
        if not self.options.pictures:
            return
        for look in ("Dark", "Light"):
            self.look(look)
            for size, width in (("narrow", 480), ("wide", 1100)):
                self.w("window.resize", width=width, height=760)
                time.sleep(0.4)
                self.picture(f"{name}-{size}-{look.lower()}", rest)

    # What came of it.
    def engines(self):
        found = subprocess.run(
            ["pgrep", "-P", str(self.w.process.pid)],
            stdout=subprocess.PIPE, text=True, check=False,
        ).stdout
        return [int(pid) for pid in found.split()]

    def made(self, name):
        return (self.cwd / name).exists()

    def add_panel(self, name, script=None):
        """Puts a panel into the home: the one that comes with the window, or one with this script."""
        folder = Path(self.env["SKEL_HOME"]) / "extensions/panel" / name
        shutil.copytree(engines.PANEL, folder)
        if script:
            (folder / "panel.js").write_text(script)

    def scripts(self):
        """The processes that run a panel's script now."""
        found = subprocess.run(
            ["pgrep", "-x", "-P", str(self.w.process.pid), "skel-panel"],
            stdout=subprocess.PIPE, text=True, check=False,
        ).stdout
        return [int(pid) for pid in found.split()]

    def allow_panel(self):
        """Reads the question to its end and says yes to it, by keys."""
        self.there("ask-card")
        self.until(
            lambda: (
                self.shown(text="read to the end") or self.shown(text="or a number")
            ),
            "a card",
        )

        def read():
            self.keys("PageDown")
            return self.shown(text="or a number")

        self.until(read, "the end of the question")
        self.keys("1")

    def until(self, test, what, timeout=20):
        end = time.monotonic() + timeout
        while not test():
            require(time.monotonic() < end, f"not in time: {what}; {self.log()}")
            time.sleep(0.05)

    def sent(self, kind):
        requests = self.server.requests
        return [item for request in requests for item in request["input"] if item["type"] == kind]

    def pid_in(self, name):
        class Of:
            proc, found, cwd = self.w.process, [], self.cwd
        return tui.pid_in(Of, name)

    def quits(self, how):
        """The window goes, and with it every process it had."""
        engines = self.engines()
        # It can be gone before it says that it took the key.
        with contextlib.suppress(OSError, RuntimeError):
            how()
        require(self.w.process.wait(30) is not None, "the window stays")
        for pid in engines:
            self.until(lambda pid=pid: not alive(pid), "an engine to end")

    def close(self):
        for window in self.windows:
            window.close()


def temporary(p):
    """The window's own temporary files are where no command can write, and the engine's where they were."""
    p.open()
    p.start()
    require(p.w.pictures.stat().st_mode & 0o777 == 0o700, "others can use the window's temporary folder")
    if sys.platform == "linux":
        own = Path(f"/proc/{p.w.process.pid}/task").glob("*/children")
        engines = [Path("/proc") / child for each in own for child in each.read_text().split()]
        require(engines, "the window has no engine")
        said = f"TMPDIR={p.env['TMPDIR']}".encode()
        require(all(said in one.joinpath("environ").read_bytes().split(b"\0") for one in engines), "the engine has another folder")


def chat(p):
    """Start, prompt, tool call, quit and resume."""
    p.server.script = [
        run("echo from-the-command; echo made > made.txt", "call_1"),
        tui.call("read", {"path": "a.txt"}, "call_2"),
        {"patch": PATCH, "call_id": "call_3"},
        (200, coming(4, "All of it is **done**.", "Thinking it through.")),
    ]
    p.open()
    p.there("start")
    p.sees("No saved sessions yet")
    p.pictures("home")
    p.start()
    p.sees("Down to the bone.")
    p.pictures("empty")
    p.say("do all of it")
    p.until(lambda: (p.cwd / "b.txt").exists(), "the patch")
    p.sees("2 files")
    # Its steps are folded, and its files are listed once it is over.
    p.sees("2 Changed files")
    require(not p.shown(text="from-the-command"), "a step that is over stands open")
    p.keys("cmd+o")
    p.sees("from-the-command")
    p.keys("cmd+o")
    p.gone(text="from-the-command")
    p.sees("All of it is")
    p.gone(text="Working")
    # The list has it by now.
    p.until(lambda: any("do all of it" in own["label"] for own in p.shown(role="button")), "the list")
    require(p.made("made.txt") and (p.cwd / "a.txt").read_text() == "two\n", "what it did")
    p.pictures("session")
    p.tap("changes-button")
    p.there("changes-panel")
    p.sees("b.txt")
    p.pictures("changes")
    p.tap("changes-close")
    p.gone(key="changes-panel")
    p.quits(lambda: p.keys("cmd+q"))
    # What was said is there again, and goes on.
    p.server.script = ["I remember."]
    p.open()
    p.sees("do all of it")
    [saved] = [own["key"] for own in p.shown(role="button") if own["key"].startswith("saved-")]
    p.tap(saved)
    p.there("prompt")
    p.say("and then")
    p.sees("I remember.")
    require("do all of it" in json.dumps(p.server.requests[-1]), "the model lost the session")
    p.quits(lambda: p.keys("cmd+q"))


def approvals(p):
    names = ["one", "two", "three", "four", "five"]
    p.server.script = [
        *[run(f"echo x > {name}.txt", f"call_{name}", **ESCALATED) for name in names],
        "Understood.",
    ]
    p.open()
    p.start()
    p.say("try")
    p.asked()
    p.sees("outside")
    p.pictures("approval")
    if p.options.pictures:
        # The menu has the keys since then. An arrow brings them back to the card.
        p.keys("Down", "Up")
        p.asked()
    # The mark is on No, since a yes gives the sandbox up. A letter answers nothing and is kept.
    p.keys("Enter")
    p.until(lambda: len(p.server.requests) == 2, "the first no")
    p.asked()
    require(not p.made("one.txt"), "Enter alone allowed it")
    p.keys("1")
    p.until(lambda: p.made("two.txt"), "the yes")
    p.asked()
    p.tap("answer-3")
    p.there("ask-why")
    p.picture("approval-why")
    p.keys("text:use a file", "Enter")
    p.until(lambda: "use a file" in json.dumps(p.sent("function_call_output")), "the reason")
    p.asked()
    require(not p.made("three.txt"), "a no with a reason allowed it")
    p.keys("text:x", "1", "Enter")
    time.sleep(0.8)
    require(p.shown(key="ask-card") and not p.made("four.txt"), "a typed 1 allowed it")
    p.tap("answer-1")
    p.until(lambda: p.made("four.txt"), "the click")
    p.asked()
    p.keys("Escape")
    p.sees("Understood.")
    require(not p.made("five.txt"), "Escape allowed it")


def panels(p):
    """A panel is read and allowed, and then shows the session under the list."""
    home = Path(p.env["SKEL_HOME"])
    # A token costs a dollar here, so that there is something to see.
    with open(home / "freehand.config.toml", "a") as profile:
        profile.write("[skel]\nmax_tokens = 40\nmax_spend = 4.4\n[skel.price]\ninput = 1e6\noutput = 1e6\n")
    p.add_panel("usage")
    p.server.script = ["Hello.", "Again.", "Back."]
    p.open()
    p.start()
    p.there("ask-card")
    p.sees("Load the panel usage?")
    p.sees("read to the end")
    require(p.shown(label="1 Yes, until it changes"), "the words of the yes")
    require(not p.shown(key="answer-3"), "an answer that is told to nobody")
    p.pictures("panel-question")
    # Nobody has read it yet, and a yes to that is none.
    p.tap("ask-card")
    p.keys("1")
    time.sleep(0.8)
    require(p.shown(key="ask-card") and not p.shown(key="panel-usage"), "a yes without reading")
    p.allow_panel()
    p.there("panel-usage")
    p.sees("Your limits")
    p.sees("$0.00 of $4.40")
    p.say("hi")
    p.sees("Hello.")
    p.sees("$2.00 of $4.40")
    p.say("and again")
    p.sees("Again.")
    p.sees("$4.00 of $4.40")
    p.gone(text="Working")
    p.pictures("panel")
    if p.options.pictures:
        # In a narrow window it lies over the session with the list.
        for look in ("Dark", "Light"):
            p.look(look)
            p.w("window.resize", width=480, height=760)
            time.sleep(0.4)
            if not p.shown(key="side-over"):
                p.keys("cmd+b")
            p.there("side-over")
            p.picture(f"panel-list-narrow-{look.lower()}")
            p.w("window.resize", width=1100, height=400)
            p.gone(key="side-over")
            p.there("side")
            p.picture(f"panel-low-{look.lower()}")
            p.w("window.resize", width=1100, height=760)
    p.until(lambda: not p.scripts(), "no process between two runs")
    # Its button switches it off and on, also in the next session.
    p.tap("panel-usage")
    p.gone(text="Your limits")
    p.picture("panel-off")
    p.quits(lambda: p.keys("cmd+q"))
    p.open()
    p.start()
    p.there("panel-usage")
    require(not p.shown(key="ask-card"), "it was asked about again")
    time.sleep(0.5)
    require(not p.shown(text="Your limits"), "it was switched off")
    p.tap("panel-usage")
    p.sees("$0.00 of $4.40")
    # The next session has its own, and the form for it has none.
    p.tap("new-session")
    p.there("start")
    p.gone(key="panel-usage")
    p.start()
    p.there("panel-usage")
    p.quits(lambda: p.keys("cmd+q"))
    # One that changed asks again and shows what is different. Until the yes there is neither.
    script = home / "extensions/panel/usage/panel.js"
    script.write_text(script.read_text().replace("Your limits", "My limits"))
    p.open()
    p.start()
    p.sees("which changed since you approved it")
    p.sees("My limits")
    p.picture("panel-changed")
    require(not p.shown(key="panel-usage"), "a panel that changed was loaded")
    p.sees("read to the end")
    p.keys("Escape")
    p.gone(key="ask-card")
    require(not p.shown(key="panel-usage"), "a no loaded it")
    p.quits(lambda: p.keys("cmd+q"))
    p.open()
    p.start()
    p.allow_panel()
    p.there("panel-usage")
    p.sees("My limits")
    # A yes that is taken back in a terminal takes it away, and the session goes on.
    revoke = [p.options.binary, "extensions", "revoke", "usage"]
    subprocess.run(revoke, env=p.env, check=True, stdout=subprocess.DEVNULL)
    p.say("go on")
    p.sees("Back.")
    p.gone(key="panel-usage")
    p.sees("its approval no longer counts")
    p.picture("panel-revoked")
    p.quits(lambda: p.keys("cmd+q"))


def stuck_panel(p):
    """A script that hangs holds nobody up, and is taken out. The session goes on beside it."""
    p.add_panel("stuck", STUCK)
    p.add_panel("usage")
    p.server.script = [run("echo x > one.txt", "call_1", **ESCALATED), "Done all the same."]
    p.open()
    p.start()
    p.sees("Load the panel stuck?")
    p.sees("1 more after this")
    p.allow_panel()
    p.until(p.scripts, "the script to run")
    begun, slowest = time.monotonic(), 0
    # For as long as it hangs the window takes every key at once: those that answer a question too.
    p.sees("Load the panel usage?")
    p.tap("prompt")
    while p.scripts():
        before = time.monotonic()
        p.w("input", paced=False, events=[{"t": 0, "type": "type", "text": "a"}])
        require("a" in p.written(), "a letter that was typed is not there")
        slowest = max(slowest, time.monotonic() - before)
    require(time.monotonic() - begun < 5, "it was let run")
    require(slowest < 0.5, f"a key took {slowest:.2f} seconds beside a script that hangs")
    p.sees("Switched off: it took too long")
    p.picture("panel-stuck")
    p.keys("cmd+a", "Backspace")
    p.until(lambda: not p.written(), "an empty box")
    p.tap("ask-card")
    p.allow_panel()
    p.there("panel-usage")
    p.say("do it")
    p.asked()
    p.keys("1")
    p.sees("Done all the same.")
    require(p.made("one.txt"), "what was allowed")
    # It is not run again by itself, whatever there is to see. The person can.
    require(p.shown(text="Switched off: it took too long"), "it ran once more")
    p.tap("panel-stuck")
    p.gone(text="Switched off: it took too long")
    # The other panel takes a moment for each run.
    time.sleep(0.3)
    [script] = p.scripts()
    # A window that is closed meanwhile does not wait for it and leaves nothing of it.
    p.quits(lambda: p.keys("cmd+q"))
    require(not alive(script), "the script outlived the window")


def panel_waits(p):
    """A question about a panel that nobody answers hides nothing of the turn beside it."""
    about = "Load the panel usage?"

    def says(word):
        """What the turn is at, in the view's words. It keeps the ones before out of sight."""
        p.until(lambda: any(own.get("text") == word for own in p.shown(key="working")), word)

    p.add_panel("usage")
    p.server.script = [
        run(WAIT.format("first"), "call_1"),
        run("echo x > one.txt", "call_2", **ESCALATED),
        run(WAIT.format("second"), "call_3"),
        "Never said.",
    ]
    p.open()
    p.start()
    p.sees(about)
    # A turn works beside it, and says so.
    p.say("do it")
    pid = p.pid_in("first")
    p.sees("ticking")
    require(p.shown(text=about), "the question went away")
    says("Working")
    p.picture("panel-waits")
    # What the turn asks takes the place of that question, which comes back after the answer.
    os.kill(pid, signal.SIGKILL)
    p.sees("Run this command?")
    p.sees("1 more after this")
    require(not p.shown(text=about), "both questions at once")
    says("Waiting for approval")
    p.picture("panel-waits-behind")
    # The card has the keys, as nobody writes.
    p.asked()
    p.keys("1")
    pid = p.pid_in("second")
    require(p.made("one.txt"), "what was allowed")
    p.sees(about)
    says("Working")
    # Escape in the message box stops the turn, and says no to nothing.
    p.tap("prompt")
    p.keys("Escape")
    p.until(lambda: not alive(pid), "the command to stop")
    p.gone(text="Working")
    require(p.shown(text=about), "Escape said no to the panel")
    p.tap("ask-card")
    p.allow_panel()
    p.there("panel-usage")
    p.quits(lambda: p.keys("cmd+q"))


def skills(p):
    """A skill that waits is read to its end and allowed, and the model has it in the same session."""
    home = Path(p.env["SKEL_HOME"])
    with open(home / "freehand.config.toml", "a") as profile:
        profile.write("[skel]\nskills = true\n")
    folder = home / "extensions/skill/notes"
    folder.mkdir(parents=True)
    rules = "".join(f"Rule {number}.\n" for number in range(60))
    (folder / "SKILL.md").write_text(f"---\ndescription: Use it for notes.\n---\n{rules}")
    p.server.script = [tui.call("read_skill", {"skill": "notes"}, "call_1"), "Noted."]
    p.open()
    p.start()
    p.there("ask-card")
    p.sees("Load the skill notes?")
    p.sees("read to the end")
    require(p.shown(label="1 Yes, until it changes"), "the words of the yes")
    require(not p.shown(key="answer-3"), "an answer that is told to nobody")
    p.pictures("skill-question")
    # Nobody has read it yet, and a yes to that is none.
    p.tap("ask-card")
    p.keys("1")
    time.sleep(0.8)
    require(p.shown(key="ask-card"), "a yes without reading")
    p.allow_panel()
    p.sees("the skill notes is on")
    p.say("take notes")
    p.sees("Noted.")
    require("- notes: Use it for notes." in json.dumps(p.server.requests[0]), "the model was not told")
    p.pictures("skill")


def early_keys(p):
    """What is pressed as a question comes up is not meant for it."""
    p.server.script = [run("echo x > never.txt", "call_1", **ESCALATED), "Fine."]
    p.open()
    p.start()
    p.say("try")
    p.there("ask-card")
    p.keys("1")
    time.sleep(0.2)
    p.keys("1")
    time.sleep(0.3)
    require(not p.made("never.txt"), "a key answered a question nobody had read")
    p.asked()
    p.keys("2")
    p.sees("Fine.")


def interrupt(p):
    # It goes to the background only after the pictures, which take longer than it has by default.
    p.server.script = [run(WAIT.format("cmd"), "call_1", yield_time_ms=30_000), "Still here."]
    p.open()
    p.start()
    p.say("wait")
    pid = p.pid_in("cmd")
    p.sees("ticking")
    p.pictures("working", rest=False)
    p.tap("prompt")
    p.keys("Escape")
    p.until(lambda: not alive(pid), "the command to stop")
    p.gone(text="Working")
    p.say("go on")
    p.sees("Still here.")
    # To quit asks first while something runs, and then leaves nothing.
    p.server.script = [run(WAIT.format("again"), "call_2")]
    p.say("once more")
    pid = p.pid_in("again")
    p.keys("cmd+q")
    p.there("leave-stop")
    p.picture("leave", rest=False)
    require(alive(pid), "it stopped before the person said so")
    p.quits(lambda: p.tap("leave-stop"))
    p.until(lambda: not alive(pid), "the command to stop")


def background(p):
    p.server.script = [
        run("echo server is up; " + WAIT.format("server"), "call_1", yield_time_ms=300),
        "It runs.",
    ]
    p.open()
    p.start()
    p.say("serve")
    p.sees("It runs.")
    pid = p.pid_in("server")
    p.tap("running-button")
    p.sees("running for")
    p.sees("server is up")
    p.pictures("background")
    p.w("window.resize", width=1100, height=760)
    # The name of a call has a space, so no key says it.
    [stop] = [own for own in p.shown(role="button") if own.get("label", "").startswith("Stop echo")]
    p.w.tap(stop["path"])
    p.until(lambda: not alive(pid), "the server to stop")
    p.gone(key="running-button")
    p.sees("stopped after")
    p.picture("background-ended")
    p.tap("context")
    p.sees("(estimates)")
    p.picture("context")
    p.keys("Escape")


def read_only(p):
    """As read-only goes on, the window asks about a command that runs on with more than that."""
    def serve(name, call_id):
        return run("echo up; " + WAIT.format(name), call_id, yield_time_ms=300)

    p.server.script = [
        serve("one", "call_1"), "It runs.", "Looked.", serve("two", "call_2"), "It runs again.", "Looked twice.",
    ]
    p.open()
    p.start()
    # With nothing running there is nothing to ask.
    p.keys("cmd+shift+r")
    p.sees("Read-only is on")
    p.gone(key="ask-card")
    p.keys("cmd+shift+r")
    p.sees("Read-only is off")
    p.say("serve")
    p.sees("It runs.")
    pid = p.pid_in("one")
    p.keys("cmd+shift+r")
    p.there("ask-card")
    p.sees("Stop this background command?")
    # A message waits for the answer.
    p.say("look")
    p.sees("queued")
    p.pictures("read-only-running")
    require(len(p.server.requests) == 2 and alive(pid), "it went on without an answer")
    # The keys are still where the message was written, so none of them is an answer by accident.
    p.tap("prompt")
    p.sees("click an answer, or tab to this request")
    p.tap("answer-1")
    p.sees("Looked.")
    p.until(lambda: not alive(pid), "the command to stop")

    p.keys("cmd+shift+r")
    p.gone(text="read-only · ")
    p.say("serve again")
    p.sees("It runs again.")
    pid = p.pid_in("two")
    p.keys("cmd+shift+r")
    p.there("ask-card")
    p.asked()
    p.keys("Enter")
    p.gone(key="ask-card")
    p.sees("keeps running. It can still change files")
    p.say("look twice")
    p.sees("Looked twice.")
    require(alive(pid), "Enter alone stopped it")


def lost(p):
    """The engine dies, or the window does."""
    p.server.script = ["Hello.", run("echo x > never.txt", "call_1", **ESCALATED), "Never."]
    p.open()
    p.start()
    p.say("hi")
    p.sees("Hello.")
    p.gone(text="Working")
    # One engine more may just look for sessions.
    p.until(lambda: len(p.engines()) == 1, "one engine")
    os.kill(p.engines()[0], signal.SIGKILL)
    p.there("over-resume")
    p.tap("over-resume")
    p.there("prompt")
    p.say("try")
    p.asked()
    p.until(lambda: len(p.engines()) == 1, "one engine")
    os.kill(p.engines()[0], signal.SIGKILL)
    p.there("over-resume")
    require(not p.shown(key="ask-card"), "a question that nobody hears the answer to")
    p.pictures("lost")
    # What came of the command is not known, so the person is asked before the model hears a word.
    asked = len(p.server.requests)
    p.tap("over-resume")
    p.asked()
    p.sees("This session ended while a command was running. Continue it?")
    p.picture("cut-off")
    p.server.script = ["Back."]
    p.say("go on")
    require(len(p.server.requests) == asked, "the model was asked before the person")
    p.tap("answer-1")
    p.sees("Back.")
    require("outcome unknown: " in json.dumps(p.server.requests[-1]), "the model was not told")
    # A session whose file is gone cannot go on, and the page that says so leads to a new one.
    p.gone(text="Working")
    p.until(lambda: len(p.engines()) == 1, "one engine")
    os.kill(p.engines()[0], signal.SIGKILL)
    p.there("over-resume")
    for own in (Path(p.env["SKEL_HOME"]) / "sessions").rglob("*.jsonl"):
        own.unlink()
    p.tap("over-resume")
    p.there("failed-back")
    p.picture("not-resumed")
    p.tap("failed-back")
    p.start()
    p.there("prompt")
    p.server.script = [run(WAIT.format("orphan"), "call_2")]
    p.say("wait")
    pid = p.pid_in("orphan")
    p.quits(lambda: p.w.process.kill())
    p.until(lambda: not alive(pid), "the command of a window that was killed")
    require(not p.made("never.txt"), "it ran without a yes")


def outlived(p):
    """The engine is killed, and what was allowed outside the sandbox ends with it."""
    p.server.script = [run(WAIT.format("bare"), "call_1", yield_time_ms=300, **ESCALATED), "It runs."]
    p.open()
    p.start()
    p.say("serve")
    p.asked()
    p.keys("1")
    p.sees("It runs.")
    pid = p.pid_in("bare")
    p.until(lambda: len(p.engines()) == 1, "one engine")
    os.kill(p.engines()[0], signal.SIGKILL)
    p.there("over-resume")
    p.until(lambda: not alive(pid), "the command to end", 8)


def frozen(p):
    """The engine hangs. The window goes all the same, and takes it along."""
    p.server.script = ["Hello."]
    p.open()
    p.start()
    p.say("hi")
    p.sees("Hello.")
    p.gone(text="Working")
    p.until(lambda: len(p.engines()) == 1, "one engine")
    [engine] = p.engines()
    os.kill(engine, signal.SIGSTOP)
    with contextlib.suppress(OSError, RuntimeError):
        p.keys("cmd+q")
    require(p.w.process.wait(40) is not None, "the window stays")
    p.until(lambda: not alive(engine), "the engine to end")


def switch(p):
    """From one session to another and back."""
    p.server.script = ["To the first.", "To the second."]
    p.open()
    p.start()
    p.say("first one")
    p.sees("To the first.")
    p.gone(text="Working")
    p.tap("new-session")
    p.start()
    p.say("second one")
    p.sees("To the second.")
    p.gone(text="Working")

    def row(text):
        found = [own for own in p.shown(role="button") if (own["key"] or "").startswith("saved-")]
        return next((own for own in found if text in own["label"]), None)

    for words, answer in (("first one", "To the first."), ("second one", "To the second.")):
        p.until(lambda words=words: row(words) and "elsewhere" not in row(words)["label"], words)
        p.w.tap(row(words)["key"])
        p.sees(answer)
        p.there("prompt")


def tidy(p):
    """Another name, a pin, out of the list and back, and gone for good."""
    p.server.script = ["To the first.", "To the second.", "Once more."]
    p.open()
    p.start()
    p.say("first one")
    p.sees("To the first.")
    p.gone(text="Working")

    def rows():
        found = [own for own in p.shown(role="button") if (own["key"] or "").startswith("saved-")]
        return {own["label"].split(",")[0]: own["key"] for own in found}

    def menu(key):
        p.w("input", paced=True, events=[{"t": 0, "type": "secondary-click", "key": key}])

    # The session in front gets its name while its engine has it, and keeps it over the next turn.
    p.until(lambda: "first one" in rows(), "the session in the list")
    p.keys("text:/rename", "Enter")
    p.there("rename-field")
    p.keys("text:The parser")
    p.picture("tidy-rename")
    p.keys("Enter")
    p.until(lambda: "The parser" in rows(), "its new name")
    p.say("go on")
    p.sees("To the second.")
    p.gone(text="Working")
    p.keys("cmd+k")
    p.there("palette-input")
    p.keys("text:Close this session", "Enter")
    p.there("start")
    p.until(lambda: "The parser" in rows(), "the name of a session that is left")
    key = rows()["The parser"]
    menu(key)
    p.sees("Archive")
    p.picture("tidy-menu")
    p.keys("Down", "Down", "Enter")
    p.sees("Pinned")
    p.pictures("tidy-pinned")
    p.w("window.resize", width=1100, height=760)
    menu(key)
    p.sees("Unpin")
    p.keys("Down", "Down", "Down", "Enter")
    p.gone(key=key)
    p.tap("archived-button")
    p.there("archived-list")
    p.sees("The parser")
    p.picture("tidy-archived")
    p.sees("Unarchive")
    p.w.tap(p.shown(text="Unarchive")[0]["path"])
    p.there("archived-none")
    p.keys("Escape")
    p.there(key)
    # By key alone, from the button over the list.
    p.keys("cmd+l", "shift+Tab")
    for _ in range(30):
        if any(own["focused"] and own["path"].endswith(key) for own in p.w("tree")["tree"]["elements"]):
            break
        p.keys("shift+Tab")
    p.has_keys(key)
    p.keys("Delete")
    p.there("delete-yes")
    p.picture("tidy-delete")
    p.tap("delete-yes")
    p.gone(key=key)
    home = Path(p.env["SKEL_HOME"])
    require(not [*home.glob("sessions/**/*.jsonl*"), *home.glob("archived_sessions/*")], "its record stays")
    p.quits(lambda: p.keys("cmd+q"))


def news(p):
    """What came in a session while another one was in front is marked there."""
    long = "\n\n".join(f"Line {at} of a long answer." for at in range(60))
    wait = "while [ ! -e go ]; do sleep 0.05; done"
    p.server.script = ["To the first.", run(wait, "call_1"), long]
    p.open()
    p.start()
    p.say("first one")
    p.sees("To the first.")
    p.gone(text="Working")
    p.say("go on")
    p.sees("Working")
    p.tap("new-session")
    p.there("start")
    (p.cwd / "go").write_text("")
    row = next(own["key"] for own in p.shown(role="button") if (own["key"] or "").startswith("saved-"))
    p.until(lambda: "done" in p.shown(key=row)[0]["label"], "the first one to be done")
    p.w.tap(row)
    p.there("news-button")
    p.pictures("news-above")
    p.w("window.resize", width=1100, height=760)
    p.tap("news-button")
    p.there("news")
    p.picture("news", rest=False)
    p.gone(key="news")


def size(p):
    """The next window is as large as the last one was."""
    p.open()
    p.there("start")
    p.w("window.resize", width=900, height=640)
    p.until(lambda: round(p.across()) == 900, "the other size")
    p.quits(lambda: p.keys("cmd+q"))
    require(p.kept("window") == {"width": 900, "height": 640}, f"it kept {p.kept('window')}")
    p.open()
    p.there("start")
    p.until(lambda: round(p.across()) == 900, "the size of the last time")


def live(p):
    """Two sessions at once: one works and asks while the other is in front."""
    p.server.script = [
        run("while [ ! -e go ]; do sleep 0.05; done; echo went > went.txt", "call_1"),
        "To the second.",
        run("echo x > asked.txt", "call_2", **ESCALATED),
        "The first is done.",
    ]
    p.open()
    p.start()
    p.say("first one")
    p.sees("Working")
    # It goes on, and nothing is asked before another one is begun.
    p.tap("new-session")
    p.sees("Another session is open in this folder")
    p.start()
    p.say("second one")
    p.sees("To the second.")
    require(len(p.engines()) >= 2, "one engine for two sessions")

    def row(text):
        found = [own for own in p.shown(role="button") if (own["key"] or "").startswith("saved-")]
        return next((own["label"] for own in found if text in own["label"]), "")

    p.until(lambda: "working" in row("first one"), "the first one to work on")
    p.pictures("live-working")
    (p.cwd / "go").write_text("")
    p.until(lambda: "needs you" in row("first one"), "the first one to ask")
    require(p.made("went.txt") and not p.made("asked.txt"), "what it did aside")
    require(not p.shown(key="ask-card"), "the question of another session")
    p.pictures("live-asks")
    # In a narrow window the header says it. Its key goes there, and the question takes an answer.
    p.w("window.resize", width=480, height=760)
    p.there("needed-button")
    p.w("window.resize", width=1100, height=760)
    p.gone(key="needed-button")
    p.tap("prompt")
    p.keys("text:a draft")
    p.keys("cmd+j")
    p.asked()
    require(not p.made("asked.txt"), "the key that went there allowed it")
    p.keys("1")
    p.until(lambda: p.made("asked.txt"), "the yes")
    p.sees("The first is done.")
    # Back to the second, where the draft is. The window ends both.
    p.keys("cmd+k")
    p.there("palette-input")
    p.sees("Open sessions")
    p.picture("palette")
    p.keys("text:second", "Enter")
    p.sees("To the second.")
    p.until(lambda: p.written() == "a draft", "the draft of the second one")
    p.quits(lambda: p.keys("cmd+q"))


def menus(p):
    """Files after an @, commands after a /."""
    (p.cwd / "src").mkdir()
    (p.cwd / "src/parse.rs").write_text("fn main() {}\n")
    p.server.script = ["Read it."]
    p.open()
    p.there("start")
    # Before there is a session it lists the folder of the form.
    p.tap("prompt")
    p.keys("text:look at @par")
    p.sees("parse.rs")
    p.picture("menus-form")
    p.keys("Enter")
    p.until(lambda: p.written() == "look at src/parse.rs ", "the path in the message")
    p.keys("Enter")
    p.opens()
    p.sees("Read it.")
    require("look at src/parse.rs" in json.dumps(p.server.requests[-1]), "what was said first")
    p.gone(text="Working")
    p.tap("prompt")
    p.keys("text:/")
    p.there("commands")
    p.picture("menus-commands")
    p.w("window.resize", width=480, height=500)
    p.picture("menus-commands-narrow")
    p.w("window.resize", width=1100, height=760)
    p.keys("text:help", "Enter")
    p.there("keys-close")
    p.keys("Escape")
    p.gone(key="keys-close")
    # A command that there is not stays, and the model gets none of it.
    p.keys("cmd+l", "text:/usage", "Enter")
    p.sees("There is no command /usage")
    require(len(p.server.requests) == 1, "a command went to the model")
    p.quits(lambda: p.keys("cmd+q"))


def folders(p):
    """The folder of a new session: by its path, by the ones that were used, and by the system."""
    (p.root / "other/deep").mkdir(parents=True)
    config = p.root / "home/config.toml"
    trust = f'[projects.{json.dumps(str(p.root / "other/deep"))}]\ntrust_level = "trusted"\n'
    config.write_text(config.read_text() + trust)
    p.server.script = [run("echo x > here.txt", "call_1"), "There."]
    p.open()
    p.there("folder-button")
    p.pictures("fresh")
    p.tap("prompt")
    p.keys("text:make a file")
    p.tap("folder-button")
    p.there("folders-input")
    p.sees("Browse")
    p.picture("folders-used")
    p.keys("text:~/oth", "Tab")
    p.sees("deep")
    p.picture("folders-path")
    p.keys("Down", "Enter")
    p.gone(key="folders-input")
    p.until(lambda: p.shown(key="folder-button")[0]["label"] == "Folder: ~/other/deep", "the folder")
    # What was written is still there, and Enter begins with it.
    p.until(lambda: p.written() == "make a file", "the message")
    p.keys("Enter")
    p.opens()
    p.sees("There.")
    require((p.root / "other/deep/here.txt").exists(), "it works elsewhere")
    p.sees("deep /")
    p.pictures("header")
    # It is among those that were used from here on.
    p.tap("new-session")
    p.tap("folder-button")
    p.sees("Recent folders")
    p.sees("~/other/deep")
    p.quits(lambda: p.keys("Escape", "cmd+q"))


def providers(p):
    """A person adds services and gives a key, without a terminal or a file."""
    home = Path(p.env["SKEL_HOME"])
    env = home / ".env"
    env.write_text("MINE=1\n")
    p.server.script = ["Hello from here."]
    p.open()
    p.there("model-button")
    p.settings("Providers")
    for own in ("claude", "chatgpt", "deepseek", "openrouter", "other"):
        p.there(f"add-{own}")
    p.picture("providers")
    p.tap("add-deepseek")
    p.sees("API key for DeepSeek")
    p.tap("key")
    p.keys("text:sk-with'quote")
    p.picture("providers-key")
    p.tap("key-save")
    p.there("refused")
    require("quote" not in env.read_text(), "a key that was refused was saved")
    p.tap("key")
    p.keys("text:sk-fixture-1", "Enter")
    p.sees("API key set")
    require(env.read_text() == "MINE=1\nDEEPSEEK_API_KEY='sk-fixture-1'\n", "the key is not in .env")
    require(env.stat().st_mode & 0o777 == 0o600, "others can read the key")
    require(not p.shown(key="add-deepseek"), "it is offered twice")
    require("sk-fixture-1" not in json.dumps(p.w("tree")), "the window shows the key")
    # It goes only after a yes, and what else the file has stays.
    p.reach("leave-deepseek")
    p.there("leave-yes")
    p.picture("providers-leave")
    p.tap("leave-cancel")
    p.gone(key="leave-yes")
    require("sk-fixture-1" in env.read_text(), "the key went without a yes")
    p.reach("leave-deepseek")
    p.reach("leave-yes")
    p.sees("API key missing")
    require(env.read_text() == "MINE=1\n", "the key is still in .env")
    p.gone(key="leave-deepseek")
    # A server of their own needs no key, and answers at once.
    p.reach("add-other")
    p.there("add-name")
    base = f"http://127.0.0.1:{p.server.server_port}/v1"
    for key, words in (("add-name", "mine"), ("add-url", base), ("add-model", "fixture-model")):
        p.reach(key)
        p.keys(f"text:{words}")
    p.picture("providers-other")
    p.reach("add-wire/segment1")
    p.reach("add-model")
    p.keys("Enter")
    p.there("provider-mine")
    p.keys("Escape")
    p.gone(key="settings-close")
    p.tap("start")
    p.opens()
    p.say("hi")
    p.sees("Hello from here.")


def trees(p):
    """A worktree that no session needs is shown, and goes after a yes. Another one stays."""
    for own in (["add", "-A"], ["commit", "-qm", "first"]):
        git = ["git", "-c", "user.name=t", "-c", "user.email=t@localhost", *own]
        subprocess.run(git, cwd=p.cwd, env=p.env, check=True)
    p.server.script = ["Done.", "Done."]
    for more in (["--ephemeral", "--worktree", "spare"], ["--worktree", "used"]):
        made = [p.options.binary, "exec", "--profile", "freehand", *more, "hi"]
        subprocess.run(made, cwd=p.cwd, env=p.env, check=True, capture_output=True, timeout=60)
    places = subprocess.run(["git", "worktree", "list", "--porcelain"], cwd=p.cwd, env=p.env,
                            check=True, capture_output=True, text=True).stdout
    places = [Path(own[9:]) for own in places.splitlines() if own.startswith("worktree ")][1:]
    spare, used = (next(own for own in places if name in own.name) for name in ("spare", "used"))
    p.open()
    p.there("model-button")
    p.settings("General")
    p.reach("trees-find")
    p.there("trees-yes")
    p.picture("trees")
    require(spare.exists(), "it went before anyone said yes")
    p.reach("trees-yes")
    p.sees("Removed 1 worktree")
    require(not spare.exists() and used.exists(), "the wrong one went")
    heads = subprocess.run(["git", "branch", "--list", "spare"], cwd=p.cwd, env=p.env,
                           check=True, capture_output=True, text=True).stdout
    require("spare" in heads, "its branch went too")


def apart(p):
    """A session with another model, in a worktree of its own, beside one in the folder."""
    p.server.script = [run("echo x > here.txt", "call_1"), "Made it.", "Still here."]
    for own in (["add", "-A"], ["commit", "-qm", "first"]):
        git = ["git", "-c", "user.name=t", "-c", "user.email=t@localhost", *own]
        subprocess.run(git, cwd=p.cwd, env=p.env, check=True)
    p.open()
    p.there("place-button")
    p.settings("General")
    p.picture("settings")
    p.w("window.resize", width=480, height=760)
    p.picture("settings-narrow")
    p.w("window.resize", width=1100, height=760)
    # It is further down than the page shows.
    p.w("input", events=[{"t": 0, "type": "wheel", "x": 620, "y": 400, "dy": -900}])
    time.sleep(0.4)
    p.tap("set-apart/segment1")
    p.keys("Escape")
    p.gone(key="settings-close")
    p.sees("new branch from the last commit")
    p.tap("model-button")
    p.there("models-input")
    p.picture("models")
    p.keys("Escape")
    p.gone(key="models-input")
    p.model("freehand", "gpt-elsewhere")
    p.gone(key="models-input")
    p.pictures("apart")
    p.tap("prompt")
    p.keys("text:Fix the parser", "Enter")
    p.opens()
    p.sees("Made it.")
    require(p.server.requests[-1]["model"] == "gpt-elsewhere", "it asked another model")
    require(not p.made("here.txt"), "it works in the folder of the project")
    p.sees("on skel/fix-the-parser")
    p.sees("work /")
    p.sees("worktree of work")
    p.pictures("apart-session")
    p.gone(text="Working")
    # What a command made is among the changes, and goes into the checkout on a yes that was meant.
    p.keys("cmd+d")
    p.sees("0 of 1 viewed")
    p.keys("v")
    p.sees("1 of 1 viewed")
    p.pictures("apart-changes")
    p.tap("bring")
    p.sees("1 file will change in ~/work")
    p.keys("Enter")
    p.gone(key="bring-yes")
    require(not (p.cwd / "here.txt").exists(), "Enter alone brought it")
    p.tap("bring")
    p.there("bring-yes")
    p.picture("apart-question")
    time.sleep(0.8)
    p.tap("bring-yes")
    p.until(lambda: (p.cwd / "here.txt").exists(), "the file in the checkout")
    p.sees("nothing new to apply")
    p.picture("apart-brought")
    status = subprocess.check_output(["git", "status", "--porcelain"], cwd=p.cwd, env=p.env, text=True)
    require(status == "?? here.txt\n", f"the checkout has {status!r}")
    p.keys("cmd+d")
    p.gone(key="changes-panel")
    # It goes on there, with that model, in another window.
    p.quits(lambda: p.keys("cmd+q"))
    p.open()
    p.until(lambda: [own for own in p.shown(role="button") if "Fix the parser" in own["label"]], "the list")
    [saved] = [own["key"] for own in p.shown(role="button") if own["key"].startswith("saved-")]
    # It stands under the project that it was made from, whose button begins one in the checkout.
    named = {own["label"]: own["key"] for own in p.shown(role="button")}
    require("work, 1 session" in named, f"the headings: {list(named)}")
    p.tap(named["New session in work"])
    p.has_keys("prompt")
    require(p.shown(key="folder-button")[0]["label"] == "Folder: ~/work", "a new one begins in the worktree")
    p.tap(saved)
    p.opens()
    p.say("and then")
    p.sees("Still here.")
    require(p.server.requests[-1]["model"] == "gpt-elsewhere", "it goes on with another model")
    p.quits(lambda: p.keys("cmd+q"))


def undo(p):
    """What a turn did to a file is undone, unless the file changed since. And what the foot tells."""
    p.server.script = [
        run("sleep 1.2; echo slow", "call_1"),
        {"patch": PATCH, "call_id": "call_2"},
        "Both are done.",
        "I see.",
    ]
    for own in (["add", "-A"], ["commit", "-qm", "first"]):
        git = ["git", "-c", "user.name=t", "-c", "user.email=t@localhost", *own]
        subprocess.run(git, cwd=p.cwd, env=p.env, check=True)
    p.open()
    p.start()
    p.say("change both")
    p.sees("2 Changed files")
    p.gone(text="Working")
    named = {own["label"]: own["key"] for own in p.shown(role="button")}
    first, second = (
        named[f"Undo this turn's changes to {name}"] for name in ("a.txt", "b.txt")
    )
    p.keys("cmd+o")
    p.sees("1s")
    p.pictures("undo")
    p.tap(first)
    p.there("undo-yes")
    p.picture("undo-question")
    p.keys("Enter")
    p.gone(key="undo-yes")
    require((p.cwd / "a.txt").read_text() == "two\n", "Enter alone undid it")
    p.tap(first)
    p.tap("undo-yes")
    p.until(lambda: (p.cwd / "a.txt").read_text() == "one\n", "the file as it was")
    p.sees("Undid that turn's changes to a.txt")
    require(p.made("b.txt"), "the other file is gone too")
    # Somebody goes on with the other one, which stays as they left it.
    (p.cwd / "b.txt").write_text("mine\n")
    second = {own["label"]: own["key"] for own in p.shown(role="button")}[
        "Undo this turn's changes to b.txt"
    ]
    p.tap(second)
    p.tap("undo-yes")
    p.sees("b.txt has changed since")
    require((p.cwd / "b.txt").read_text() == "mine\n", "it wrote over what somebody did")
    p.picture("undo-done")
    p.tap("context")
    p.sees("Last turn")
    p.picture("context")
    p.keys("Escape")
    p.tap("branch-button")
    p.there("changes-panel")
    p.keys("cmd+d")
    p.gone(key="changes-panel")
    # The model goes on by what the files have.
    p.say("and now")
    p.sees("I see.")
    p.quits(lambda: p.keys("cmd+q"))


def glass(p):
    """The list lets what is behind the window through, but for a system that asks for a plain ground."""
    # The display of a test on Linux may have no blur.
    mac = sys.platform == "darwin"
    p.open()
    p.there("side")
    if mac:
        p.there("side-coat")
        side = [own for own in p.w("tree")["tree"]["elements"] if own["path"].endswith("/side")]
        require(side and not side[0].get("materialFallback"), f"the system draws no glass: {side}")
    p.pictures("glass")
    for name in ("increaseContrast", "reduceTransparency"):
        p.w("window.appearance", **{name: True})
        p.gone(key="side-coat")
        if name == "increaseContrast":
            p.pictures("contrast")
        p.w("window.appearance", **{name: False})
        if mac:
            p.there("side-coat")
    p.quits(lambda: p.keys("cmd+q"))


def ended(p):
    """SIGTERM ends the window in order."""
    p.server.script = [run(WAIT.format("cmd"), "call_1")]
    p.open()
    p.start()
    p.say("wait")
    pid = p.pid_in("cmd")
    p.quits(lambda: p.w.process.send_signal(signal.SIGTERM))
    p.until(lambda: not alive(pid), "the command")


def failures(p):
    home = Path(p.env["SKEL_HOME"])
    (home / "broken.config.toml").write_text("model = [\n")
    (home / "keyed.config.toml").write_text(
        'model = "m"\nmodel_provider = "own"\n[model_providers.own]\nname = "own"\n'
        'base_url = "http://127.0.0.1:1/v1"\nwire_api = "responses"\nenv_key = "NO_SUCH_KEY"\n'
    )
    p.server.script = [(401, b'{"error":{"message":"bad key"}}'), "Fine now."]
    p.open()
    p.settings("Providers")
    p.sees("Its file has an error")
    p.sees("API key missing")
    p.picture("providers-trouble")
    p.keys("Escape")
    p.gone(key="settings-close")
    # The picker leads there too.
    p.tap("model-button")
    p.there("models-input")
    p.keys("text:keyed", "Enter")
    p.there("settings-close")
    p.keys("Escape")
    p.gone(key="settings-close")
    p.start()
    p.say("hi")
    p.sees("rejected the login or API key")
    p.picture("failure")
    p.say("go on")
    p.sees("Fine now.")
    p.w.close()
    # No engine at all, and one that is something else.
    p.open(engine="/nowhere/skel")
    p.sees("Couldn't find /nowhere/skel")
    p.picture("no-engine")
    p.w.close()
    p.open(engine="/bin/echo")
    p.sees("isn't the engine")


def themes(p):
    p.server.script = ["Hi."]
    p.open()
    for name in ("Light", "Dark"):
        p.look(name)
    p.w.close()
    p.open()
    p.there("side")
    require(p.kept("look") == "Dark", "the look is forgotten")
    # The whole of it works with the keyboard alone.
    p.there("start")
    p.keys("cmd+b")
    p.gone(key="side")
    p.keys("cmd+b")
    p.there("side")
    p.keys("Tab")
    require(any(own["focused"] for own in p.shown(role="button")), "Tab goes nowhere")


def zoom(p):
    """The keys draw it larger and smaller, as far as the window has room, and that is kept."""
    p.server.script = [run("echo x > one.txt", "call_1", **ESCALATED), "Left as it was."]
    p.open()
    p.there("start")
    require(p.across() == 1100 and p.shown(key="side"), "it does not begin at its normal size")

    def press(key, percent, across, beside=None):
        before = (p.kept("zoom"), round(p.across()))
        p.keys(key)
        if before == (percent, across):
            # Nothing is to change, which takes a moment to be seen.
            time.sleep(0.3)
        p.until(lambda: round(p.across()) == across, f"{across} points after {key}")
        p.until(lambda: p.kept("zoom") == percent, f"{percent} to be kept")
        if beside is not None:
            require(bool(p.shown(key="side")) == beside, f"the list at {percent}")

    press("cmd+=", 110, 1000, True)
    press("cmd+=", 125, 880, True)
    # From here on the list has no room beside the rest, as in a narrow window.
    press("cmd+=", 150, 733, False)
    press("cmd+-", 125, 880, True)
    for percent, across in ((150, 733), (175, 629), (200, 550), (200, 550)):
        press("cmd+=", percent, across, False)
    p.pictures("zoom-home")
    # A narrow window has less room than that, and is drawn as large as it has. There the keys
    # go on from what is seen, and none is pressed for nothing.
    p.w("window.resize", width=420, height=760)
    p.until(lambda: round(p.across()) == 320, "320 points in a narrow window")
    press("cmd+=", 200, 320)
    press("cmd+-", 125, 336)
    press("cmd+=", 150, 320)
    press("cmd+=", 150, 320)
    p.w("window.resize", width=1100, height=760)
    p.until(lambda: round(p.across()) == 733, "733 points in the wide window")
    press("cmd+=", 175, 629)
    press("cmd+=", 200, 550)
    # A question can be read and answered at this size. The button is further down than the window
    # reaches, and Enter does the same.
    p.tap("prompt")
    p.keys("Enter")
    p.opens()
    p.say("try")
    p.asked()
    p.sees("outside")
    p.pictures("zoom-approval")
    # The wide window and a narrow one, which both leave half their points at the most.
    for width, across in ((1100, 550), (480, 320)):
        p.w("window.resize", width=width, height=760)
        p.until(lambda across=across: round(p.across()) == across, f"{across} points")
        down = p.shown(key="zoom")[0]["rect"][3]
        for key in ("ask-card", "answer-1", "answer-2", "answer-3", "answer-4"):
            [own] = p.shown(key=key)
            left, top, wide, high = own["rect"]
            fits = left >= 0 and top >= 0 and left + wide <= across and top + high <= down
            require(fits, f"{key} at {own['rect']} in {across} by {down}")
    require(not p.made("one.txt"), "it ran before the answer")
    # Another size can put the question before their eyes anew.
    p.gone(text="you can answer in a moment")
    p.tap("answer-2")
    p.sees("Left as it was.")
    p.gone(text="Working")
    require(not p.made("one.txt"), "a no allowed it")
    p.pictures("zoom-session")
    # The list lies over the session, and can be closed again.
    p.keys("cmd+b")
    p.there("side-over")
    p.picture("zoom-sessions-narrow")
    [close] = [own for own in p.shown(key="side-button") if "side-over" in own["path"]]
    require(close["rect"][0] + close["rect"][2] <= p.across(), f"the list cannot be closed: {close['rect']}")
    p.w.tap(close["path"])
    p.gone(key="side-over")
    p.w("window.resize", width=1100, height=760)
    # The list was closed by hand, and stays so until it is opened by hand.
    press("cmd+0", 100, 1100)
    press("cmd+-", 90, 1222)
    press("cmd+-", 80, 1375)
    press("cmd+-", 80, 1375)
    press("cmd+=", 90, 1222)
    p.quits(lambda: p.keys("cmd+q"))
    # The next window is drawn as this one was left.
    p.open()
    p.there("start")
    require(round(p.across()) == 1222, f"the size was not kept: {p.across()}")
    p.keys("cmd+0")
    p.until(lambda: p.across() == 1100, "the normal size")
    p.w.close()
    # The text size of the system counts too, and the person's own on top of it.
    p.env["RUNE_TEXT_SCALE"] = "1.5"
    p.open()
    p.there("start")
    require(round(p.across()) == 733 and not p.shown(key="side"), f"the system's text size: {p.across()}")
    require(p.kept("zoom") == 100, "the system's text size was kept as the person's")
    p.picture("zoom-system")
    press("cmd+=", 110, 667, False)
    press("cmd+0", 100, 733, False)


SAVED = (
    ("fix the parser", "work", "freehand"),
    ("rename the config module", "work", "freehand"),
    ("why is the build slow", "work", "freehand"),
    ("draw the logo", "site/art", "freehand"),
    ("write the changelog", "site/docs", "freehand"),
    ("count the words", "site/docs", "freehand"),
    ("update the lock file", "work", "freehand"),
    ("move the tests", "work", "freehand"),
    ("PARSER of dates", "site/art", "freehand"),
    ("explain the cache", "work", "second"),
)


def saved(p, said, folder, profile):
    """A session that was held before, by the engine alone."""
    p.server.script.append("Done.")
    engine = engines.Engine(p.options.binary, p.root, p.server, cwd=p.root / folder)
    try:
        engine.open(profile=profile)
        engine.do({"say": said})
        engine.until("turn_ended")
        engine.do("quit")
        engine.until("over")
        engine.ends(0)
    finally:
        engine.close()


def filter_(p):
    """A long list of sessions is narrowed by words, and says so when nothing is left."""
    home = p.root / "home"
    (home / "second.config.toml").write_text(HEADLESS)
    trusted = ""
    for folder in sorted({folder for _, folder, _ in SAVED} - {"work"}):
        (p.root / folder).mkdir(parents=True)
        trusted += f'[projects.{json.dumps(str(p.root / folder))}]\ntrust_level = "trusted"\n'
    (home / "config.toml").write_text((home / "config.toml").read_text() + trusted)

    def rows():
        found = [own for own in p.shown(role="button") if (own["key"] or "").startswith("saved-")]
        return sorted(own["label"].split(",")[0] for own in found)

    def narrowed(words, *left):
        p.tap("filter")
        p.keys(f"text:{words}")
        p.until(lambda: rows() == sorted(left), f"{words!r} to leave {left}, not {rows()}")

    for own in SAVED[:8]:
        saved(p, *own)
    p.open()
    p.until(lambda: len(rows()) == 8, "eight sessions")
    require(not p.shown(key="filter"), "a filter over a few sessions")
    p.w.close()
    for own in SAVED[8:]:
        saved(p, *own)
    p.open()
    p.until(lambda: len(rows()) == 10, "ten sessions")
    p.there("filter")
    # What was asked first, in capitals or not. Escape lists them all again.
    narrowed("parser", "fix the parser", "PARSER of dates")
    if p.options.pictures:
        for look in ("Dark", "Light"):
            p.look(look)
            p.picture(f"filter-wide-{look.lower()}")
    p.tap("filter")
    p.keys("Escape")
    p.until(lambda: len(rows()) == 10, "all of them after Escape")
    require(p.shown(key="filter")[0].get("text", "") == "", "Escape left the words")
    # The folder as it is shown, the profile, and every word of several.
    narrowed("~/SITE/docs", "write the changelog", "count the words")
    p.keys("Escape")
    narrowed("second", "explain the cache")
    p.keys("Escape")
    narrowed("the site", "draw the logo", "write the changelog", "count the words")
    p.keys("Escape")
    # Nothing matches: it says where it looked, and names no session.
    narrowed("nothing like this")
    p.sees("No session matches.")
    p.sees("of the 100 newest sessions")
    p.picture("filter-none")
    p.keys("Escape")
    p.until(lambda: len(rows()) == 10, "all of them again")
    # Tab goes from the filter into the list, and a session that was found opens.
    narrowed("changelog", "write the changelog")
    p.keys("Tab")
    [row] = [own for own in p.shown(role="button") if (own["key"] or "").startswith("saved-")]
    require(row["focused"], f"Tab went elsewhere than to the session that is left: {row}")
    p.keys("Enter")
    p.there("prompt")
    p.sees("Done.")
    require(rows() == ["write the changelog"], "the list forgot the filter")
    # In a narrow window the list lies over the session, with the filter in it. Whoever wrote there
    # as it became narrow has the keys in the message box.
    p.tap("filter")
    p.w("window.resize", width=480, height=760)
    p.gone(key="side")
    p.until(lambda: p.shown(key="prompt")[0]["focused"], "the keys in the message box")
    p.keys("text:x")
    p.until(lambda: p.written() == "x", "what was typed in the message box")
    p.keys("Backspace")
    p.keys("cmd+b")
    p.there("side-over")
    require(rows() == ["write the changelog"], f"the narrow list: {rows()}")
    p.picture("filter-narrow-light")
    # The first Escape empties the filter, the second closes the list.
    p.tap("filter")
    p.keys("Escape")
    p.until(lambda: len(rows()) == 10, "all of them in the narrow list")
    p.keys("Escape")
    p.gone(key="side-over")
    if not p.options.pictures:
        return
    # The same at the largest size, where the list lies over the rest in every window. A wide
    # window has the room for that size.
    p.w("window.resize", width=1100, height=760)
    for _ in range(5):
        p.keys("cmd+=")
    p.until(lambda: p.kept("zoom") == 200, "the largest size")
    for look in ("Dark", "Light"):
        p.look(look)
        for size, width in (("narrow", 480), ("wide", 1100)):
            p.w("window.resize", width=width, height=760)
            p.keys("cmd+b")
            p.there("side-over")
            narrowed("the site", "draw the logo", "write the changelog", "count the words")
            p.picture(f"filter-zoom-{size}-{look.lower()}")
            p.keys("Escape", "Escape")
            p.gone(key="side-over")


def drafts(p):
    """What was written and not sent comes back with its session, and what was sent with the arrow."""
    p.server.script = ["To the first.", "To the second."]
    p.open()
    p.start()
    p.say("first one")
    p.sees("To the first.")
    p.gone(text="Working")
    p.keys("text:half a thought")
    p.tap("new-session")
    p.start()
    require("half a thought" not in p.written(), "a draft went over to another session")
    # The new one has what was said in this folder before.
    p.keys("Up")
    p.until(lambda: p.written() == "first one", "the last message")
    p.keys("Down")
    p.until(lambda: p.written() == "", "an empty box")
    p.quits(lambda: p.keys("cmd+q"))
    kept = p.root / ".local/state/skel-desktop-drafts.json"
    require(kept.stat().st_mode & 0o777 == 0o600, "others may read the drafts")
    p.open()
    p.sees("first one")
    [saved] = [own["key"] for own in p.shown(role="button") if own["key"].startswith("saved-")]
    p.tap(saved)
    p.there("prompt")
    p.until(lambda: p.written() == "half a thought", "the draft")
    p.picture("draft")
    p.keys("Enter")
    p.sees("To the second.")
    p.gone(text="Working")
    p.quits(lambda: p.keys("cmd+q"))
    require(not kept.exists(), "a draft that was sent is still there")


def comments(p):
    """Comments on changed lines go to the model as one message."""
    p.server.script = [{"patch": PATCH, "call_id": "call_1"}, "Changed.", "I will."]
    p.open()
    p.start()
    p.say("change it")
    p.sees("Changed.")
    p.gone(text="Working")
    p.tap("changes-button")
    p.there("changes-panel")
    p.sees("b.txt")
    for line, words in (("df0.n1", "Say three."), ("df1.n1", "Not this file.")):
        # The button shows under the pointer, and only once that has moved.
        row = f"zoom/window/changes-panel/changes-lines/changes-view/scroll-scroll-area/scroll/rows/{line}"
        moves = [{"t": at, "type": "move", "key": row} for at in (0, 0.1)]
        p.w("input", paced=True, events=moves)
        p.w.tap(f"{row}/gutter/plus")
        p.there("note")
        p.picture(f"comment-{line[2]}")
        p.keys(f"text:{words}", "Enter")
        p.gone(key="note")
    p.sees("Send 2 comments")
    # All of the bar above is still in the window.
    [close] = p.shown(key="changes-close")
    require(close["rect"][0] + close["rect"][2] <= 1100, "the changes cannot be closed")
    p.pictures("comments")
    p.tap("notes-send")
    p.sees("I will.")
    said = p.sent("message")[-1]["content"][0]["text"]
    for part in ("a.txt, line 1:", "> two", "Say three.", "b.txt, line 1:", "> new", "Not this file."):
        require(part in said, f"{part!r} is not in {said!r}")


def commits(p):
    """The changes are narrowed, and some of them are committed as they were shown."""
    p.server.script = [{"patch": PATCH, "call_id": "call_1"}, run("printf ' one\\n' > c.txt", "call_2"), "Done."]
    (p.cwd / "c.txt").write_text("one\n")
    for own in (["add", "-A"], ["commit", "-qm", "first"], ["branch", "other"],
                ["config", "user.name", "Ada"], ["config", "user.email", "ada@localhost"]):
        git = ["git", "-c", "user.name=t", "-c", "user.email=t@localhost", *own]
        subprocess.run(git, cwd=p.cwd, env=p.env, check=True)

    def git(*words):
        return subprocess.check_output(["git", *words], cwd=p.cwd, env=p.env, text=True).strip()

    p.open()
    p.start()
    p.say("change them")
    p.sees("Done.")
    p.gone(text="Working")
    p.keys("cmd+d")
    p.sees("0 of 3 viewed")
    p.pictures("commit-closed")
    p.tap("changes-narrow")
    p.picture("changes-narrow-menu")
    p.w.tap([own["path"] for own in p.shown(text="Hide white-space changes")][0])
    p.sees("1 file differs only in white space")
    p.picture("changes-narrowed")
    p.tap("commit-open")
    p.has_keys("commit-message")
    p.keys("text:Say two")
    # What the filter hides is not chosen by itself.
    p.sees("Commit 2 files")
    p.pictures("commit-form")
    p.tap("commit-yes")
    p.sees("2 files committed to master")
    p.picture("commit-done")
    require(git("log", "-1", "--format=%an %s") == "Ada Say two", git("log", "-3"))
    p.tap("commit-place")
    p.picture("commit-branches")
    p.keys("End", "Enter")
    p.until(lambda: git("branch", "--show-current") == "other", "the other branch")
    p.picture("commit-other")
    p.quits(lambda: p.keys("cmd+q"))


def goes_back(p):
    """Back to before a message with its files, an answer once more, a side chat, and what is read
    from the saved sessions."""
    p.server.script = ["The loop never ran.", {"patch": PATCH, "call_id": "call_1"}, run("echo x > made.txt", "call_2"),
                       "Changed both.", "Another way.", "Since **per_week** is empty.", "Once more."]
    for own in (["add", "-A"], ["commit", "-qm", "first"]):
        git = ["git", "-c", "user.name=t", "-c", "user.email=t@localhost", *own]
        subprocess.run(git, cwd=p.cwd, env=p.env, check=True)
    p.open()
    p.start()
    p.say("why does it not run")
    p.sees("The loop never ran.")
    p.gone(text="Working")
    p.say("change both files")
    p.sees("Changed both.")
    p.gone(text="Working")
    row = [own for own in p.shown(text="change both files") if "/timeline/" in own["path"]][0]["rect"]
    p.w("input", events=[{"t": 0, "type": "move", "x": row[0] + 9, "y": row[1] + 9}])
    p.there("rewind-here")
    p.picture("rewind-offered")
    p.keys("text:/rewind", "Enter")
    p.sees("changed by these commands and tools")
    p.sees("These files will be restored")
    p.picture("rewind")
    p.w("window.resize", width=480, height=760)
    p.picture("rewind-narrow")
    p.w("window.resize", width=1100, height=760)
    time.sleep(0.8)
    p.tap("rewind-both")
    p.until(lambda: (p.cwd / "a.txt").read_text() == "one\n", "the file as it was")
    p.until(lambda: p.written() == "change both files", "the words in the message box")
    require(p.made("made.txt"), "it took what a command made")
    p.picture("rewind-after")
    # The old session is still there, and the new one goes on from the first answer.
    p.keys("cmd+a", "text:do it another way", "Enter")
    p.sees("Another way.")
    p.gone(text="Working")
    sent = json.dumps(p.server.requests[-1]["input"])
    require("The loop never ran." in sent and "Changed both." not in sent, "it has another past")

    # A side chat about some words, of which the session hears nothing.
    [words] = [own for own in p.shown(text="Another way.") if "/timeline/" in own["path"]]
    x, y, _, down = words["rect"]
    drag = {"t": 0, "type": "drag", "x": x + 200, "y": y + down / 2, "dx": -200, "dy": 0}
    p.w("input", paced=True, events=[drag])
    p.there("ask-selection")
    p.picture("side-selection")
    p.tap("ask-selection")
    p.has_keys("side-ask")
    p.picture("side-empty")
    p.keys("text:Why is that?", "Enter")
    p.sees("is empty.")
    p.gone(text="Working")
    sent = p.sent("message")[-1]["content"][0]["text"]
    require(sent == "> Another way.\n\nWhy is that?", f"it was asked {sent!r}")
    p.pictures("side-chat")
    p.keys("cmd+w")
    p.there("end-chat-yes")
    p.picture("side-end")
    p.tap("end-chat-yes")
    p.gone(key="side-chat")

    # The last answer once more, without a question since it did nothing but talk.
    p.tap("prompt")
    p.keys("text:/again", "Enter")
    p.sees("Once more.")
    p.gone(text="Working")
    require("Why is that?" not in json.dumps(p.server.requests[-1]["input"]), "the side chat got in")

    p.tap("context")
    p.picture("context-speed")
    p.keys("Escape")
    p.settings("Usage")
    p.there("usage-models")
    p.picture("usage")
    p.w("window.resize", width=480, height=760)
    p.picture("usage-narrow")
    p.w("window.resize", width=1100, height=760)
    p.keys("Escape")
    p.gone(key="settings-close")
    p.keys("cmd+k")
    p.there("palette-input")
    p.keys("text:loop never")
    p.picture("search-offered")
    p.keys("Enter")
    p.sees("Matching sessions")
    p.picture("search-found")
    p.keys("Escape")
    p.gone(key="palette")
    p.tap("prompt")
    p.keys("text:/export", "Enter")
    p.there("export-file")
    p.picture("export")
    p.tap("export-yes")
    p.until(lambda: list(p.cwd.glob("skel-*.md")), "the file")
    p.quits(lambda: p.keys("cmd+q"))


def answers(p):
    """Comments on answers go to the model as one message, and two keys go through what was said."""
    lines = "\n\n".join(f"Line {at}." for at in range(60))
    p.server.script = ["The loop never ran.", lines, "I will."]
    p.open()
    p.start()
    p.say("why")
    p.sees("The loop never ran.")
    p.gone(text="Working")
    # A passage by pointer, from its end to its beginning, and all of the answer by key.
    [words] = [own for own in p.shown(text="The loop never ran.") if "/timeline/" in own["path"]]
    x, y, _, down = words["rect"]
    drag = {"t": 0, "type": "drag", "x": x + 200, "y": y + down / 2, "dx": -200, "dy": 0}
    p.w("input", paced=True, events=[drag])
    p.tap("comment-selection")
    p.there("remark")
    p.keys("text:Say why.", "Enter")
    p.gone(key="remark-box")
    p.keys("cmd+/")
    p.there("remark")
    p.keys("text:Shorter.", "Enter")
    p.sees("Send 2 comments")
    p.pictures("answers")
    p.tap("comments-send")
    p.sees("Line 59.")
    p.gone(text="Working")
    p.gone(key="comments")
    quote = "> The loop never ran.\n\n"
    said = p.sent("message")[-1]["content"][0]["text"]
    want = f"My comments on your answers:\n\nIn your answer:\n{quote}Say why."
    want += f"\n\nOn your whole answer:\n{quote}Shorter."
    require(said == want, f"the message was {said!r}")

    # The message before, the first one, and the end again. What is being written stays.
    p.keys("text:next")
    _, y, _, down = p.shown(key="title")[0]["rect"]

    def on_top(words):
        own = [own for own in p.shown(text=words) if "/timeline/u-" in own["path"]]
        return own and y + down <= own[0]["rect"][1] < y + down + 40

    comments = "My comments on your answers"
    for key, words in (("[", comments), ("[", "why"), ("]", comments)):
        p.keys(f"cmd+{key}")
        p.until(lambda: on_top(words), f"{words!r} at the top")
        p.picture(f"answers-{'before' if key == '[' else 'after'}-{words[0]}")
    p.keys("cmd+]")
    p.until(lambda: not on_top(comments), "the end")
    require(p.written() == "next", f"in the message box is {p.written()!r}")
    p.keys("Enter")
    p.sees("I will.")


def beside(p):
    """What a command prints and a file that an answer names, beside the session and over all of it."""
    (p.cwd / "long.txt").write_text("".join(f"line {n}\n" for n in range(1, 301)))
    patch = "*** Begin Patch\n*** Update File: long.txt\n@@\n-line 200\n+line two hundred\n*** End Patch"
    p.server.script = [
        run("for n in $(seq 40); do echo step $n; sleep 0.1; done", "call_1"),
        "See `long.txt:200`.",
        run("sleep 3", "call_2"),
        {"patch": patch, "call_id": "call_3"},
        run("echo x > one.txt", "call_4", **ESCALATED),
        "Done.",
    ]
    p.open()
    p.start()
    p.say("go")
    p.sees("step 3")

    def body():
        every = p.w("tree")["tree"]["elements"]
        return [own.get("text") for own in every if "/beside-body/" in own["path"]]

    def wide():
        return p.shown(key="changes-panel")[0]["rect"][2]

    p.say("/output")
    p.until(lambda: "step 12" in body(), "the output to be followed")
    p.sees("exit 0")
    p.until(lambda: "step 40" in body(), "all of the output")
    # The link is there once the files of the folder were read.
    p.until(lambda: p.shown(role="link"), "the name of the file to be a link")
    x, y, *_ = p.shown(role="link")[0]["rect"]
    link = {"x": x + 9, "y": y + 9}
    p.w("input", paced=True, events=[{"t": 0, "type": "move", **link}, {"t": 0.1, "type": "click", **link}])
    p.until(lambda: "line 200" in body(), "the file at its line")
    x, y, across, down = p.shown(key="divider")[0]["rect"]
    x, y, before = x + across / 2, y + down / 2, wide()
    moves = [{"t": at / 20, "type": "move", "x": x - 6 * at, "y": y} for at in range(1, 11)]
    down = [{"t": 0, "type": kind, "x": x, "y": y} for kind in ("move", "down")]
    p.w("input", paced=True, events=[*down, *moves, {"t": 0.6, "type": "up", "x": x - 60, "y": y}])
    p.until(lambda: p.kept("right_side"), "the width to be kept")
    require(abs(wide() - before - 60) < 2, f"{before} became {wide()}")
    p.pictures("beside")
    # A question finds the session covered, and no key that was for what covered it answers it.
    p.say("more")
    p.keys("cmd+shift+d")
    p.until(lambda: wide() > 800, "the whole width")
    p.picture("beside-whole", rest=False)
    p.until(lambda: "line two hundred" in body(), "the file to be read again")
    p.there("ask-card")
    p.keys("1", "Enter")
    require(wide() < 800, "it lies over the question")
    time.sleep(0.8)
    require(not p.made("one.txt"), "a key for the file answered")
    p.tap("answer-1")
    p.until(lambda: p.made("one.txt"), "the yes")
    p.sees("Done.")
    p.keys("cmd+d", "cmd+d")
    p.gone(key="changes-panel")


def extras(p):
    """Pastes, messages that wait, the rail, kept prompts, the tree of files, and keys of one's own."""
    (p.cwd / ".gitignore").write_text("hidden/\n")
    for name in ("src/deep/a.rs", "src/b.rs", "hidden/c.rs"):
        (p.cwd / name).parent.mkdir(parents=True, exist_ok=True)
        (p.cwd / name).write_text(f"// {name}\n")
    slow = threading.Event()
    p.server.script = [
        "First.", "Second.", (200, coming(3, "An answer that takes its time.", wait=slow)),
        "Fourth.", run("echo x > one.txt", "call_1", **ESCALATED), "Done.",
    ]
    p.open()
    p.start()
    long = "".join(f"line {at} of what was pasted\n" for at in range(40))
    html = 'See <a href="https://example.com/a">the page</a>.'
    paste = lambda **own: p.w("input", paced=True, events=[{"t": 0, "paste": own}])
    p.tap("prompt")
    p.keys("text:Why?")
    paste(text=long)
    p.there("chip-1")
    paste(text=long[:900])
    p.there("chip-2")
    p.pictures("chips")
    p.w("wait", idle=True, timeout=10)
    p.tap("chip-1")
    p.there("chip-save")
    p.picture("chip-open")
    p.keys("Escape")
    p.gone(key="chip-save")
    p.tap("chip-drop-2")
    p.gone(key="chip-2")
    p.keys("Enter")
    p.sees("First.")
    said = p.sent("message")[-1]["content"][0]["text"]
    require(said == f"Why?\n\n{long.strip()}", f"the message was {said!r}")
    paste(text="See the page.", html=html)
    p.until(lambda: p.written() == "See [the page](https://example.com/a).", "the link")
    p.keys("Enter")
    p.sees("Second.")
    p.gone(text="Working")
    p.say("third")
    p.sees("An answer that takes")
    for words in ("one that waits", "another one", "the last one"):
        p.say(words)
    p.there("held-2")
    p.picture("held", rest=False)
    # Of several the model may read some with the next request. One comes with its own.
    for at in ("2", "1"):
        p.tap(f"held-remove-{at}")
        p.gone(key=f"held-{at}")
    slow.set()
    p.sees("Fourth.")
    p.gone(text="Working")
    p.there("rail")
    p.keys("text:/bookmark", "Enter")
    p.pictures("rail")
    p.keys("cmd+k", "text:page")
    p.sees("Messages in this session")
    p.picture("palette-messages")
    p.keys("Escape")
    p.gone(key="palette-input")
    p.tap("prompt")
    p.keys("text:Look at it twice", "cmd+k", "text:as a prompt", "Enter")
    p.there("prompt-name")
    p.keys("text:twice")
    p.picture("prompt-name")
    p.keys("Enter")
    p.gone(key="prompt-name")
    p.keys("cmd+a", "Backspace", "text:/tw")
    p.sees("Look at it twice")
    p.picture("prompt-offered")
    p.keys("cmd+a", "Backspace", "text:/files", "Enter")
    p.there("tree-0")
    require(not p.shown(text="hidden"), "a folder that Git ignores is there")
    p.tap("tree-0")
    p.sees("deep")
    p.pictures("tree")
    p.tap("tree-2")
    p.there("beside-outside")
    p.pictures("tree-file")
    p.keys("cmd+d", "cmd+d")
    p.say("go on")
    p.sees("or a number")
    p.tap("answer-2")
    p.sees("Done.")
    p.settings("Keys")
    p.picture("keys")
    p.tap("key-change-1")
    p.keys("cmd+n")
    p.there("key-refused")
    p.picture("keys-refused")
    p.keys("cmd+shift+b")
    p.until(lambda: p.kept("keys") == {"Sessions": "mod+shift+b"}, "the keys to be kept")
    p.tap("settings-Prompts")
    p.sees("/twice")
    p.picture("prompts")
    p.tap("settings-General")
    p.reach("set-width/segment2")
    p.until(lambda: p.kept("width") == "Wide", "the width to be kept")
    p.picture("comfort")


def keyboard(p):
    """One whole task by keys alone: a session, an approval, its change with a comment, and out."""
    patch = PATCH.replace("+new", "+new\n+newer")
    p.server.script = [
        run("echo x > one.txt", "call_1", **ESCALATED),
        {"patch": patch, "call_id": "call_2"},
        "Changed.",
        "I will.",
    ]
    p.open()

    def tap(key):
        raise RuntimeError(f"{key} was tapped")

    p.w.tap = tap
    # The window is ready for it: what is written there is the first message, and Enter takes the
    # folder and the profile as they are.
    p.has_keys("prompt")
    p.keys("text:change it", "Enter")
    p.opens()
    p.asked()
    p.has_keys("ask-card")
    p.picture("keyboard-approval")
    p.keys("1")
    p.sees("Changed.")
    p.gone(text="Working")
    require(p.made("one.txt") and p.made("b.txt"), "what it did")
    p.has_keys("prompt")
    # To the second file, and a comment on both of its lines.
    p.keys("cmd+d")
    p.has_keys("changes-lines")
    p.keys("]", "shift+Down")
    p.picture("keyboard-changes")
    p.keys("Enter")
    p.has_keys("note")
    p.keys("text:[c] Why two?", "Enter")
    p.there("note-0")
    p.has_keys("changes-lines")
    p.keys("Tab")
    p.has_keys("note-remove-0")
    p.keys("Tab")
    p.has_keys("notes-send")
    p.keys("Enter")
    p.sees("I will.")
    said = p.sent("message")[-1]["content"][0]["text"]
    require("b.txt, lines 1-2:\n> new\n> newer\n\n[c] Why two?" in said, f"the comment is {said!r}")
    p.has_keys("prompt")
    p.gone(text="Working")
    # Drawn larger, the changes lie over the message box, which can be reached all the same.
    p.keys("cmd+=", "cmd+=", "cmd+=")
    p.has_keys("changes-lines")
    p.keys("cmd+l")
    p.gone(key="changes-panel")
    p.has_keys("prompt")
    p.keys("cmd+0")
    # What the keys are is told by one that is typed as any other.
    p.keys("text:?")
    p.there("keys")
    p.picture("keyboard-keys")
    p.keys("Backspace")
    p.gone(key="keys")
    p.keys("cmd+n")
    p.gone(key="place")
    p.has_keys("prompt")
    p.quits(lambda: p.keys("cmd+q"))


def alerted(p):
    """An approval that waits is shown on the desktop, in words that others may read."""
    found = subprocess.run([sys.executable, "-c", "import gi"], check=False, capture_output=True)
    if found.returncode or not shutil.which("dbus-daemon"):
        print("the desktop alert is not checked: it needs gi and dbus-daemon", file=sys.stderr)
        return
    settings = p.root / "home/config.toml"
    settings.write_text(settings.read_text() + "[tui]\nnotification_condition = 'always'\n")
    told = p.root / "told"
    (p.root / "window.log").touch()
    # A bus of its own that starts no other program.
    (p.root / "bus.conf").write_text(
        f"""<busconfig><type>session</type><listen>unix:dir={p.root}</listen>
        <policy context="default"><allow send_destination="*" eavesdrop="true"/>
        <allow eavesdrop="true"/><allow own="*"/></policy></busconfig>"""
    )
    bus = subprocess.Popen(
        ["dbus-daemon", "--config-file", p.root / "bus.conf", "--nofork", "--print-address"],
        env=p.env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
    )
    desktop = None
    try:
        p.env["DBUS_SESSION_BUS_ADDRESS"] = bus.stdout.readline().strip()
        script = Path(__file__).with_name("desktop_notifications.py")
        desktop = subprocess.Popen([sys.executable, script, str(told)], env=p.env)
        p.until(told.exists, "the desktop")
        p.server.script = [run("echo a-secret > one.txt", "call_1", **ESCALATED), "Fine."]
        p.open()
        p.start()
        p.say("another secret")
        p.asked()
        p.until(lambda: told.read_text(), "an alert")
        said = json.loads(told.read_text().splitlines()[0])
        require(said == ["Skel needs your approval", "work"], f"told {said}")
        time.sleep(1.5)
        require(len(told.read_text().splitlines()) == 1, "told more than once")
        p.keys("Escape")
        p.sees("Fine.")
    finally:
        for own in (desktop, bus):
            if own:
                own.kill()
                own.wait()


CASES = {
    "chat": chat,
    "temporary": temporary,
    "zoom": zoom,
    "filter": filter_,
    "drafts": drafts,
    "comments": comments,
    "answers": answers,
    "beside": beside,
    "extras": extras,
    "keyboard": keyboard,
    "alerted": alerted,
    "approvals": approvals,
    "panels": panels,
    "stuck_panel": stuck_panel,
    "panel_waits": panel_waits,
    "skills": skills,
    "early_keys": early_keys,
    "interrupt": interrupt,
    "background": background,
    "read_only": read_only,
    "lost": lost,
    "outlived": outlived,
    "frozen": frozen,
    "switch": switch,
    "live": live,
    "tidy": tidy,
    "size": size,
    "news": news,
    "menus": menus,
    "folders": folders,
    "providers": providers,
    "trees": trees,
    "apart": apart,
    "undo": undo,
    "commits": commits,
    "goes_back": goes_back,
    "glass": glass,
    "ended": ended,
    "failures": failures,
    "themes": themes,
}


def account(p, case):
    p.open(engine=p.options.claude)
    ready = case in ("ok", "personal", "credits_on")
    if ready:
        p.model("claude")
        p.gone(key="models-input")
    else:
        # The only profile there is, so it is the chosen one, and the settings say the same of it.
        p.settings("Providers")
        p.there("provider-claude")
        p.sees(
            {
                "signed_out": "Signed out",
                "api_key": "can't be used",
                "credits": "credits are on",
            }[case]
        )
        p.picture(f"claude-{case}-settings")
        p.keys("Escape")
        p.gone(key="settings-close")
    if case == "signed_out":
        p.sees("You are signed out")
        p.sees("Sign in with Claude")
        p.pictures("claude-signed-out")
        # They sign in elsewhere, and look again.
        p.there("check-again")
        p.tap("check-again")
        p.sees("You are signed out")
    elif case == "api_key":
        p.sees("This account can't be used")
        p.pictures("claude-wrong-account")
    elif case == "credits":
        p.sees("Usage credits are on")
        p.pictures("claude-credits-on")
    else:
        p.sees("Usage credits are off for this account")
        p.sees("Tick the box above first")
        p.pictures("claude-ready")
        p.tap("start")
        require(not p.shown(key="place"), "it started without the person's word")
        p.tap("confirm")
        p.tap("start")
        p.opens()
        p.say("SCRIPT:" + json.dumps([{"text": "HELLO-35"}]))
        if case == "credits_on":
            p.sees("usage credits are on")
            p.picture("claude-credits-on-later")
            require(not (p.root / "tmp/fixture-requests").exists(), "it asked a model")
        else:
            p.sees("HELLO-35")
            # The turn says one of these for as long as it runs.
            for word in ("Thinking", "Writing", "Working"):
                p.gone(text=word)
            # The next session is another one, and has to be confirmed anew.
            p.tap("new-session")
            p.sees("Tick the box above first")
    if case not in ("ok", "personal", "credits_on"):
        require(not p.shown(key="place"), "there is a session")
        p.tap("start")
        time.sleep(0.5)
        require(not p.shown(key="place"), "it started with an account that does not fit")


ACCOUNTS = ("signed_out", "personal", "api_key", "credits", "credits_on", "ok")


def check(options, display, name):
    begun = time.monotonic()
    server = ThreadingHTTPServer(("127.0.0.1", 0), tui.Model)
    server.daemon_threads = True
    server.script, server.requests, server.arrivals = [], [], []
    threading.Thread(target=server.serve_forever, daemon=True).start()
    person = None
    try:
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            root = Path(tmp).resolve()
            if name.startswith("account:"):
                from verify_skel_claude import configure, settings

                cwd, env = configure(root, False)
                (root / "home/claude.config.toml").write_text(settings(True, cwd))
                env["SKEL_FIXTURE_CASE"] = name.split(":")[1]
                person = Person(options, display, root, server, env, cwd)
            else:
                env = fixture_env(root)
                (root / "env.json").write_text(json.dumps(env))
                cwd = root / "work"
                (cwd / "a.txt").write_text("one\n")
                subprocess.run(["git", "init", "-q"], cwd=cwd, env=env, check=True)
                config = fixture_config(server, "fixture-model", "workspace-write", "on-request")
                config += f'[projects.{json.dumps(str(cwd))}]\ntrust_level = "trusted"\n'
                (root / "home/config.toml").write_text(config)
                (root / "home/freehand.config.toml").write_text(HEADLESS)
                person = Person(options, display, root, server)
            try:
                if name.startswith("account:"):
                    account(person, name.split(":")[1])
                else:
                    CASES[name](person)
            except RuntimeError:
                if person.w and person.w.process.poll() is None:
                    person.picture(f"failed-{name.replace(':', '-')}", rest=False)
                raise
            finally:
                person.close()
    finally:
        server.shutdown()
        server.server_close()
    return {"case": name, "seconds": round(time.monotonic() - begun, 1)}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    parser.add_argument("--window", required=True)
    parser.add_argument("--binary", required=True)
    parser.add_argument("--claude")
    parser.add_argument("--pictures")
    parser.add_argument("--case", action="append")
    options = parser.parse_args()
    for name in ("window", "binary", "claude"):
        if own := getattr(options, name):
            setattr(options, name, str(Path(own).resolve()))
    if options.pictures:
        Path(options.pictures).mkdir(parents=True, exist_ok=True)
    names = options.case or list(CASES)
    if options.claude and not options.case:
        names += [f"account:{name}" for name in ACCOUNTS]
    failed = False

    def one(name):
        # A display each: a compositor gives the keys to one window alone.
        with desktop_display.Display() as display:
            return check(options, display, name)

    with ThreadPoolExecutor(min(5, os.cpu_count() or 2)) as pool:
        running = {name: pool.submit(one, name) for name in names}
        for name, result in running.items():
            error = result.exception()
            failed |= error is not None
            told = {"case": name, "error": str(error)} if error else result.result()
            print(json.dumps(told), flush=True)
    sys.exit(int(failed))


if __name__ == "__main__":
    main()
