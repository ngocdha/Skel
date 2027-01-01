"""Claude Code session, replay and fail-closed checks. Offline unless explicitly requested."""

import argparse
import json
import os
import pty
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from types import SimpleNamespace

from probe_agent_profile import fixture_env
from verify_skel import (
    checkout,
    patch_prompt,
    require,
    snapshot,
    verify,
    wait_for_terminal,
)
from verify_skel_detach import ask, the_socket
from verify_skel_tui import OVER, READY, STOPPED, Session

PROFILE = Path(__file__).resolve().parents[1] / "docs/skel/claude.config.toml"
MODEL = "claude-haiku-5-5"
SONNET = "claude-sonnet-5-6"
FLAG = "--verified-credits-disabled"
PROMPT = """Repair increment in counter.py. The test expects increment(3) == 4 but got 2.
First use read on counter.py. Then use apply_patch to change only the subtraction to addition.
Preserve my other edits. Do not use shell tools. The host independently runs the tests.
Once the patch succeeds, return exactly FIXED-35 in the final answer field."""
# Refused before a session starts, and before a prompt is sent.
NOT_STARTED = (
    "wrong-model",
    "endpoint",
    "env-key",
    "other-provider",
    "attestation",
    "label",
    "wrong-effort",
    "api_key",
    "signed_out",
    "expired",
    "credits",
)
NOTHING_SENT = ("credits_on", "credits_can_pay", "credits_odd")
# Claude Code has no usage page, which says nothing about credits.
NO_PAGE = ("credits_unknown", "usage_unavailable")
# The patch comes with a wrong argument first. Skel sends it back, and the repair goes on.
SENT_BACK = ("schema", "duplicate_key", "wrong_type")
# Claude Code answers these calls itself and asks the model again.
ALONE = ("unknown", "native")
LATE = "The independent test passed. Without calling tools again, return exactly REPLAY-35 in the final answer field."


def configure(root, live, model=MODEL):
    env = fixture_env(root)
    cwd = checkout(root, env)
    home = root / "home"
    for key in ("NO_PROXY", "HTTP_PROXY", "HTTPS_PROXY"):
        env.pop(key)
    if live:
        # Provider variables stay, to check that none of them reaches Claude Code.
        env = {**os.environ, **env, "HOME": os.environ["HOME"]}
    # The prompt and tools are the ones a person gets.
    (home / "config.toml").write_text(f"""
[shell_environment_policy]
inherit = "none"
set = {{ HOME = {json.dumps(str(root))}, PATH = "/usr/bin:/bin" }}
""")
    profile = settings(False, cwd).replace(MODEL, model)
    (home / "claude.config.toml").write_text(profile)
    return cwd, env


def settings(approve, cwd):
    # The checkout's root instructions sit above the nested working directory.
    text = PROFILE.read_text().replace(
        "[permissions.project.filesystem]",
        f'[permissions.project.filesystem]\n{json.dumps(str(cwd.parent))} = "read"',
    )
    if not approve:
        text = text.replace(
            '":workspace_roots" = "read"', '":workspace_roots" = "write"'
        ).replace('"on-request"', '"never"')
    return text


def cancel(cmd, env, cwd, root, sig=signal.SIGINT):
    marker = root / "tmp/fixture-child"
    with subprocess.Popen(
        cmd,
        env=env,
        cwd=cwd,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    ) as proc:
        end = time.monotonic() + 15
        while not marker.is_file() and time.monotonic() < end and proc.poll() is None:
            time.sleep(0.05)
        proc.send_signal(sig)
        out, err = proc.communicate(timeout=12)
        lines = out.splitlines()
        last = json.loads(lines[-1]) if lines else {}
        # SIGTERM is handled as Ctrl-C is: the last record says so, exit 130.
        require(
            marker.is_file()
            and last.get("type") == "turn.cancelled"
            and proc.returncode == 130,
            signal.Signals(sig).name,
            err,
        )
    pid = int(marker.read_text())
    for _ in range(50):
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return lines
        time.sleep(0.05)
    raise RuntimeError("cancelled CLI descendant survived")


def interactive(binary, env, cwd, case, model):
    profile = settings(True, cwd).replace(MODEL, model)
    (Path(env["SKEL_HOME"]) / "claude.config.toml").write_text(profile)
    interactive_repair([binary, "--profile", "claude", FLAG], env, cwd, case)


def interactive_repair(args, env, cwd, case):
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(
            args,
            cwd=cwd,
            env=env,
            stdin=slave,
            stdout=slave,
            stderr=slave,
        ) as proc:
            try:
                os.write(master, (" ".join(PROMPT.splitlines()) + "\n").encode())
                data = wait_for_terminal(
                    proc, master, b"[y/N]", b"Allow patch?", timeout=120
                )
                patch_prompt(data, cwd / "counter.py")
                if case == "cancel-approval":
                    proc.send_signal(signal.SIGINT)
                elif case == "deny":
                    os.write(master, b"n\n")
                else:
                    os.write(master, b"y\n")
                    wait_for_terminal(
                        proc, master, b"FIXED-35", b"FIXED-35", timeout=70
                    )
                    os.write(master, b"\n")
                require(
                    proc.wait(timeout=65)
                    == {"approve": 0, "deny": 3, "cancel-approval": 130}[case],
                    case,
                    "terminal outcome",
                )
            except BaseException:
                if proc.poll() is None:
                    proc.send_signal(signal.SIGINT)
                raise
    finally:
        os.close(master)
        os.close(slave)


def terminal(binary, root):
    """A whole session at the terminal: one process until something ends it."""
    cwd, env = configure(root, False)
    env["SKEL_FIXTURE_CASE"] = "ok"
    (root / "env.json").write_text(json.dumps(env))

    def counts():
        logs = [root / "tmp" / f"fixture-{name}" for name in ("invocations", "requests")]
        return [len(log.read_text().splitlines()) if log.exists() else 0 for log in logs]

    def last():
        lines = (root / "tmp/fixture-requests").read_text().splitlines()
        return json.dumps(json.loads(lines[-1])["context"])

    def say(text, *steps, until=OVER):
        s.forget()
        s.say("SCRIPT:" + json.dumps(steps))
        s.until(text, until)
        s.pump(0.3)

    def expect(processes, requests, when):
        # What a prompt says is on the screen before Claude Code has it, which can take a while.
        end = time.monotonic() + 10
        while counts() != [processes, requests] and time.monotonic() < end:
            s.pump(0.05)
        require(counts() == [processes, requests], when, counts())

    s = Session(
        SimpleNamespace(binary=binary), root, None, [FLAG], profile="claude", cwd=cwd
    )
    try:
        s.until(READY)
        command = {"cmd": "echo > runs; sleep 2; echo ran-$((30 + 5))"}
        slow = {"text": "Started-35.", "calls": [["s", "exec_command", command]]}
        say("Started-35.", slow, {"text": "UNSTEERED-35"}, until="sleep 2")
        # The prompt itself shows those words. A message that comes before the command starts keeps
        # it from running, as it should.
        end = time.monotonic() + 20
        while not (cwd / "runs").exists() and time.monotonic() < end:
            s.pump(0.05)
        require((cwd / "runs").exists(), "steering", "the command did not start")
        expect(1, 1, "while a command runs")
        say("STEERED-35", {"text": "STEERED-35"})
        expect(1, 2, "steering joins the running turn")
        # The command goes on, and the model knows how to come back to it.
        require("session ID" in last(), "steering", "the command was lost")
        say("SECOND-35", {"text": "SECOND-35"})
        expect(1, 3, "a second prompt stays in the process")

        # A thought shows as it is written, stays in the transcript, and opens.
        say("THIRD-35", {"text": "THIRD-35", "thoughts": ["PONDER-35 " + "x" * 300]})
        expect(1, 4, "a thought")
        require(re.search(r"Thought.* · PONDER-35", s.text), "thought", s.text[-600:])
        s.forget()
        s.key("\x0f")
        s.until("x" * 60)
        s.key("\x0f")
        s.pump(0.3)

        # The tools stay when read-only is switched, and so does the process. A call of one that it
        # rules out is refused.
        made = cwd / "made.txt"
        patch = {"patch": f"*** Begin Patch\n*** Add File: {made.name}\n+x\n*** End Patch"}
        for count, mode in ((6, "on"), (8, "off")):
            s.key("\x1b[Z")
            s.until(f"Read-only is {mode}")
            s.pump(0.3)
            say(f"NOW-{mode}", {"calls": [[mode, "apply_patch", patch]]}, {"text": f"NOW-{mode}"})
            expect(1, count, f"read-only is turned {mode}")
            require(made.exists() == (mode == "off"), f"read-only {mode}", last()[-900:])
            require(f"Read-only mode is {mode}" in last(), f"read-only {mode}", last()[-900:])
            refused = "apply_patch: not run, because read-only mode is on" in last()
            require(refused, f"read-only {mode}", last()[-900:])

        s.forget()
        s.say("/compact")
        s.until("Compacted", OVER)
        s.pump(0.3)
        expect(2, 9, "a compaction is a process of its own")
        say("THIRD-35", {"text": "THIRD-35"})
        expect(3, 10, "the compacted history starts another")
        # Core keeps the latest work word for word beside the summary.
        require("SUMMARY-35" in last(), "compaction", "the summary was lost")

        s.forget()
        s.say("SCRIPT:" + json.dumps([{"text": "NEVER-35", "fault": "hang"}]))
        end = time.monotonic() + 10
        marker = root / "tmp/fixture-child"
        while not marker.is_file() and time.monotonic() < end:
            s.pump(0.05)
        s.key("\x1b")
        s.until(STOPPED)
        s.pump(0.5)
        expect(3, 11, "a stopped answer")
        say("FOURTH-35", {"text": "FOURTH-35"})
        expect(4, 12, "a stop ends the process, and the next prompt starts one")
        require("SUMMARY-35" in last(), "stop", "the history was lost")
        # Thoughts are the person's. No process was given one.
        sent = (root / "tmp/fixture-requests").read_text()
        # The prompt that scripts PONDER-35 is the person's own, so look for the others.
        require("SHOWN-" not in sent, "thought", "a thought went to a model")
        s.leave()
    finally:
        s.close()
    require(not (root / "tmp/orphan").exists(), "terminal", "a child outlived its stop")


def versions(binary, root):
    """A session goes on after Skel moved to another version of Claude Code, and nowhere else."""
    cwd, env = configure(root, False)
    env["SKEL_FIXTURE_CASE"] = "ok"
    home, started = root / "home", root / "tmp/fixture-invocations"
    args = [binary, "--profile", "claude", FLAG]

    def run(*more):
        return subprocess.run(
            [*args, *more],
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )

    def step(text):
        return "SCRIPT:" + json.dumps([{"text": text}])

    first = run("--json", "exec", step("FIRST-35"))
    require(first.returncode == 0, "version", first.stderr)
    thread = json.loads(first.stdout.splitlines()[0])["data"]["thread_id"]
    (path,) = (home / "sessions").rglob("*.jsonl")
    head, rest = path.read_text().split("\n", 1)
    route = json.loads(head)["payload"]["route"]
    require(route["base_url"] == "claude-code://team", "version", route["base_url"])
    now = route["policy"]["parts"]["Claude Code version"]

    def saved(address, version):
        """The session as another version saved it."""
        meta = json.loads(head)
        own = meta["payload"]["route"]
        own["base_url"] = address
        del own["policy"]["parts"]["Claude Code version"]
        if version:
            own["policy"]["parts"]["Claude Code version"] = version
        path.write_text(json.dumps(meta) + "\n" + rest)

    # Until 27 December 2026 the address had the version.
    for address, version in (
        ("claude-code://team/2.1.346", None),
        ("claude-code://team", "2.1.354"),
    ):
        saved(address, version)
        done = run("--json", "resume", thread, step("AGAIN-35"))
        require(done.returncode == 0 and "AGAIN-35" in done.stdout, address, done.stderr)
        said = (
            f"started with Claude Code {version or '2.1.346'} and continues with {now}"
        )
        require(done.stderr.count(said) == 1, address, done.stderr)
    (root / "env.json").write_text(json.dumps(env))
    cli = SimpleNamespace(binary=binary)
    s = Session(cli, root, None, [FLAG, "resume", thread], profile="claude", cwd=cwd)
    try:
        s.until(READY, "started with Claude Code 2.1.354")
        s.leave()
    finally:
        s.close()
    saved("claude-code://team", now)
    done = run("--json", "resume", thread, step("AGAIN-35"))
    require(done.returncode == 0 and "began under" not in done.stderr, now, done.stderr)
    saved("claude-code://other/2.1.346", None)
    before = started.read_text(), path.read_text()
    done = run("--json", "resume", thread, step("AGAIN-35"))
    require(
        done.returncode == 2
        and "Changed: server address (was " in done.stderr
        and before == (started.read_text(), path.read_text()),
        "another address",
        done.stderr,
    )


def names(binary, root):
    """A Claude profile of any name: each way in wants the person's word before anything starts."""
    cwd, env = configure(root, False, SONNET)
    env["SKEL_FIXTURE_CASE"] = "ok"
    env["TERM"] = "xterm-256color"
    home, log = root / "home", root / "tmp/fixture-starts"
    # Beside the one that is called `claude`, on another model.
    own, other = home / "sonnet.config.toml", home / "claude.config.toml"
    other.rename(own)
    text = own.read_text()
    other.write_text(text.replace(SONNET, MODEL))
    (root / "env.json").write_text(json.dumps(env))
    # The other machine of `--ssh` is this one, reached through a stand-in for `ssh`.
    here, far = root / "here", root / "far"
    for folder in (here, far):
        folder.mkdir()
    fake = here / "ssh"
    source = Path(__file__).with_name("skel_fake_ssh.py")
    fake.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{source}" "$@"\n')
    fake.chmod(0o755)
    (far / "skel").symlink_to(binary)
    there = ("SKEL_HOME", "TMPDIR", "LANG", "SKEL_FIXTURE_CASE")
    settings = {"shell": "/bin/sh", "path": f"{far}:/usr/bin:/bin"}
    settings["env"] = {name: env[name] for name in there}
    (root / "ssh.json").write_text(json.dumps(settings))
    ssh = {"PATH": f"{here}:{env['PATH']}", "FAKE_SSH": str(root)}
    cli = SimpleNamespace(binary=binary)

    def starts():
        return len(log.read_text().splitlines()) if log.exists() else 0

    def requests():
        return len((root / "tmp/fixture-requests").read_text().splitlines())

    def files():
        return {path: path.read_text() for path in home.rglob("sessions/**/*.jsonl")}

    def at_terminal(*arguments, profile="sonnet", more=None):
        return Session(cli, root, None, arguments, profile=profile, cwd=cwd, env=more)

    def refused(way, *arguments, terminal=True, why=FLAG, **options):
        before = starts(), files()
        if terminal:
            s = at_terminal(*arguments, **options)
            try:
                s.exit(2)
                said = re.sub(r"\s+", " ", s.text)
            finally:
                s.close()
        else:
            done = unattended(*arguments, **options)
            require(done.returncode == 2 and not done.stdout, way, done.stdout)
            said = done.stderr
        require(why in said, way, said[-600:])
        require((starts(), files()) == before, way, "something was started")

    def unattended(*arguments, profile="sonnet", more=None):
        return subprocess.run(
            [binary, *(["--profile", profile] if profile else []), *arguments],
            cwd=cwd,
            env={**env, **(more or {})},
            input="",
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )

    def begins(way, *arguments, **options):
        """With the word it starts Claude Code, so what `refused` counts does count it."""
        before = starts()
        s = at_terminal(FLAG, *arguments, **options)
        try:
            if "--plain" in arguments:
                # It starts the session once it has something to send.
                s.key(step + "\n")
                s.until(re.compile("^NAMED-35", re.MULTILINE))
            else:
                s.until(READY)
            require(starts() > before, way, "no start was counted")
            s.key("\x04")
            end = time.monotonic() + 20
            while s.proc.poll() is None and time.monotonic() < end:
                s.pump(0.05)
            require(s.proc.poll() is not None, way, "it did not end")
        finally:
            s.close()

    step = "SCRIPT:" + json.dumps([{"text": "NAMED-35"}])
    done = unattended(FLAG, "--json", "exec", step)
    require(done.returncode == 0 and "NAMED-35" in done.stdout, "exec", done.stderr)
    require(starts() > 0, "exec", "no start was counted")
    thread = json.loads(done.stdout.splitlines()[0])["data"]["thread_id"]
    done = unattended(FLAG, "--json", "resume", thread, step)
    require(done.returncode == 0 and "NAMED-35" in done.stdout, "resume", done.stderr)

    over_ssh = ("--ssh", "box", "--cd", str(cwd))
    ways = {
        "terminal": ((), {}),
        "plain": (("--plain",), {}),
        "resume": (("resume", thread), {}),
        "resume the latest": (("resume",), {}),
        "ssh": (over_ssh, {"more": ssh}),
        "ssh, resume": ((*over_ssh, "resume", thread), {"more": ssh}),
    }
    for way, (arguments, options) in ways.items():
        refused(way, *arguments, **options)
        begins(way, *arguments, **options)
    refused("exec", "exec", step, terminal=False)
    refused("exec, JSON", "--json", "exec", step, terminal=False)
    refused("resume, unattended", "resume", thread, step, terminal=False)
    refused("detachable", "--detachable")
    refused("detachable, resume", "--detachable", "resume", thread)
    # Neither the session's record nor the person's default says it for them.
    shared = home / "config.toml"
    before = shared.read_text()
    unnamed = {"profile": None}
    for way, default, arguments in (
        ("default", '[skel]\ndefault_profile = "sonnet"\n', ()),
        ("record", "", ("resume", thread)),
        ("record of the latest", "", ("resume",)),
    ):
        shared.write_text(before + default)
        refused(f"{way}, no name", *arguments, **unnamed)
        refused(f"{way}, no name, detachable", "--detachable", *arguments, **unnamed)
        if arguments != ("resume",):
            more = (*(arguments or ("exec",)), step)
            refused(f"{way}, unattended", *more, terminal=False, **unnamed)
        begins(f"{way}, no name", *arguments, **unnamed)
    shared.write_text(before)
    own.rename(home / "sonnet.aside")
    # The only profile left is a hosted service's, which has to be named, with the word or not.
    for word in ((), (FLAG,)):
        refused("only, no name", *word, why="--profile claude is required", **unnamed)
    (home / "sonnet.aside").rename(own)
    # `skel sessions` tells it of the profile, by the session's provider.
    listed = unattended("sessions", profile="sonnet").stdout
    require(f"sonnet also needs {FLAG}" in listed, "sessions", listed)

    # A session that runs is known by what it is, and not by what its file says now.
    s = at_terminal(FLAG, "--detachable")
    sessions, running = [s], None
    try:
        s.until(READY)
        s.say(step)
        s.until("NAMED-35", OVER)
        running, path = the_socket(s)
        # An earlier Skel knows such a profile only by the name `claude`, so it asks nobody and
        # says nothing. The session itself does not let it in, nor its prompt.
        asked = requests()
        visit = {"want": "attach", "profile": "sonnet", "take_over": True, "prompt": step}
        for more in ({}, {"confirmed": {"credits": False}}):
            connection, reply = ask(path, {**visit, **more})
            connection.close()
            require(reply["answer"] == "other_wire", "earlier Skel", reply)
            require("--verified option" in reply["version"], "earlier Skel", reply)
        s.pump(1)
        require(s.proc.poll() is None, "earlier Skel", "it took the session")
        require(requests() == asked > 0, "earlier Skel", "its prompt went to the model")
        device = (
            'model = "m"\nmodel_provider = "own"\n[model_providers.own]\nname = "own"\n'
            'base_url = "http://127.0.0.1:1/v1"\n'
        )
        move = ("resume", "--take-over", running)
        for now in (text, device, "model = ["):
            own.write_text(now)
            refused("attach", *move)
            sessions[-1].pump(0.5)
            require(sessions[-1].proc.poll() is None, "attach", "it took the session")
            sessions.append(at_terminal(FLAG, *move))
            sessions[-1].until("NAMED-35", READY)
            sessions[-2].exit(1)
        # With another profile it is the wrong session, and not the word that is missing.
        refused("attach, other profile", *move, profile="claude", why="with --profile sonnet")
        # The word is of no use where nothing of Claude's is.
        own.write_text(device)
        refused("a device profile", FLAG, why="is only for a profile")
        refused("a device profile", FLAG, "exec", "hi", terminal=False, why="is only for")
        # It becomes Claude's after the first look at it. With --worktree a start runs `git` then.
        between = root / "between"
        between.mkdir()
        (between / "sonnet").write_text(text)
        git = between / "git"
        git.write_text(
            f'#!/bin/sh\ncp "{between}/sonnet" "{own}"\nexec "{shutil.which("git")}" "$@"\n'
        )
        git.chmod(0o755)
        branch = subprocess.check_output(
            ["git", "branch", "--show-current"], cwd=cwd, env=env, text=True
        ).strip()
        changed = {"PATH": f"{between}:{env['PATH']}"}
        refused("changed since", "--worktree", branch, "exec", step, terminal=False, more=changed)
    finally:
        if running:
            subprocess.run(
                [binary, "stop", running],
                env=env,
                cwd=cwd,
                check=False,
                capture_output=True,
            )
        for one in sessions:
            one.close()


def run(binary, root, case, live, model=MODEL):
    if case == "names":
        return names(binary, root)
    if case == "terminal":
        return terminal(binary, root)
    if case == "versions":
        return versions(binary, root)
    model = SONNET if case == "sonnet" else model
    cwd, env = configure(root, live, model)
    before = snapshot(cwd.parent)
    verify(cwd, before, False)
    home = root / "home"
    if not live:
        env["SKEL_FIXTURE_CASE"] = "ok" if case in ("sonnet", "effort", "conflict") else case
    if case in ("effort", "wrong-effort"):
        profile = home / "claude.config.toml"
        effort = "high" if case == "effort" else "xhigh"
        profile.write_text(f'model_reasoning_effort = "{effort}"\n' + profile.read_text())
    if case in ("wrong-model", "endpoint", "env-key", "other-provider"):
        profile = home / "claude.config.toml"
        settings = profile.read_text()
        profile.write_text(
            {
                "wrong-model": settings.replace(MODEL, "other"),
                "endpoint": settings.replace(
                    "claude-code://team", "http://127.0.0.1:1/v1"
                ),
                "env-key": settings + 'env_key = "ANTHROPIC_API_KEY"\n',
                "other-provider": settings.replace(
                    'model_provider = "claude_code"', 'model_provider = "openai"'
                ),
            }[case]
        )
    if case == "conflict":
        env["ANTHROPIC_API_KEY"] = "synthetic-secret"
    if case == "label":
        env["SKEL_CLAUDE_LABEL"] = "t3-code"
    args = [binary, "--profile", "claude", "--json"]
    if case != "attestation":
        args.append(FLAG)
    if case in ("approve", "deny", "cancel-approval"):
        interactive(binary, env, cwd, case, model)
        verify(cwd, before, case == "approve")
        (path,) = (home / "sessions").rglob("*.jsonl")
        entries = [
            r["metadata"]["tool_journal"]
            for r in map(json.loads, path.read_text().splitlines())
            if "tool_journal" in r.get("metadata", {})
        ]
        require(
            [e["outcome"] for e in entries] == [False, True, False, True],
            case,
            "journal mismatch",
        )
        return
    cmd = [*args, "exec", PROMPT]
    def invoke(command, success):
        proc = subprocess.run(
            command,
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=240 if live else 30,
            check=False,
        )
        output = proc.stdout + proc.stderr
        require(
            "synthetic-secret" not in output
            and "fixture@example.invalid" not in output,
            case,
            "credential leak",
        )
        events = [json.loads(line) for line in proc.stdout.splitlines()]
        require((proc.returncode == 0) == success, case, output[-1200:])
        return events

    if case in ("cancel", "terminate"):
        if not live:
            env["SKEL_FIXTURE_CASE"] = "cancel"
        sig = signal.SIGTERM if case == "terminate" else signal.SIGINT
        lines = cancel(cmd, env, cwd, root, sig)
        verify(cwd, before, False)
        # The stopped process is gone, and Skel's history is enough to go on.
        env["SKEL_FIXTURE_CASE"] = "ok"
        thread = json.loads(lines[0])["data"]["thread_id"]
        events = invoke([*args, "resume", thread, "Continue the repair."], True)
        require(events[-2]["data"]["text"] == "FIXED-35", case, "resume")
        verify(cwd, before, True)
        return

    ok = case in ("ok", "sonnet", "effort", "conflict", *NO_PAGE, *SENT_BACK)
    events = invoke(cmd, ok)
    kinds = [e["type"] for e in events]

    def count(name):
        path = root / "tmp" / name
        return len(path.read_text().splitlines()) if path.exists() else 0

    # Processes started, and model requests they made.
    processes, requests = count("fixture-invocations"), count("fixture-requests")
    if not live:
        expected = (
            (0, 0)
            if case in NOT_STARTED
            else (1, 0)
            if case in NOTHING_SENT
            else (1, 4)
            if case in SENT_BACK
            else (1, 3)
            if ok or case in ALONE
            else (1, 2)
        )
        require((processes, requests) == expected, case, (processes, requests, kinds))
    verify(cwd, before, ok)
    if not ok:
        require(
            "turn.completed" not in kinds and "patch.finished" not in kinds, case, kinds
        )
        if case in NOTHING_SENT:
            # The message says which it was: credits that are on, or a page not read.
            said = events[-1]["data"]["message"]
            unread = case == "credits_odd"
            require(
                "Nothing was sent" in said
                and ("could not read" in said) == unread
                and ("credits are on" in said) != unread,
                case,
                events[-1],
            )
        if case in ALONE:
            require("answered it" in events[-1]["data"]["message"], case, events[-1])
        if case == "overloaded":
            require("overloaded" in events[-1]["data"]["message"], case, events[-1])
        if case != "quota":
            return
        require(
            "five-hour usage limit is reached" in events[-1]["data"]["message"],
            case,
            events[-1],
        )
    else:
        require(
            kinds.count("patch.finished") == 1
            and "command.started" not in kinds
            and events[-2]["data"]["text"] == "FIXED-35"
            and kinds[-1] == "turn.completed",
            case,
            kinds,
        )
    thread = events[0]["data"]["thread_id"]
    (path,) = (home / "sessions").rglob("*.jsonl")
    history = path.read_text()
    require(
        "claude_code_session" in history
        and "fixture@example.invalid" not in history
        and "synthetic-secret" not in history
        and (live or "SHOWN-\\n\\nTHOUGHT" in history)
        and model in history
        and '"name":"read"' in history,
        case,
        "missing route or read",
    )
    if not live:
        env["SKEL_FIXTURE_CASE"] = "other_seat"
        invoke([*args, "resume", thread, LATE], False)
        require(
            path.read_text() == history and count("fixture-invocations") == processes,
            case,
            "seat change",
        )
        env["SKEL_FIXTURE_CASE"] = "ok"
    events = invoke(
        [*args, "resume", thread, LATE if ok else "Continue the repair."], True
    )
    kinds = [e["type"] for e in events]
    require(
        kinds.count("patch.finished") == int(not ok)
        and "command.started" not in kinds
        and events[-2]["data"]["text"] == ("REPLAY-35" if ok else "FIXED-35")
        and kinds[-1] == "turn.completed",
        case,
        kinds,
    )
    verify(cwd, before, True)
    if live:
        return
    # A thought is kept for the person and sent to no model, also after a resume.
    requests = (root / "tmp/fixture-requests").read_text()
    require("SHOWN-" not in requests, case, "a thought went to a model")
    efforts = {json.loads(line)["effort"] for line in requests.splitlines()}
    require(efforts == {"high" if case == "effort" else "medium"}, case, efforts)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--case", choices=["ok", "approve", "terminal", "versions", "names"])
    parser.add_argument("--live", action="store_true")
    parser.add_argument("--model", choices=[MODEL, SONNET], default=MODEL)
    parser.add_argument(FLAG, action="store_true")
    args = parser.parse_args()
    if args.live != args.verified_credits_disabled:
        parser.error("live requires a check that credits are off")
    cases = ["ok", "approve"]
    if not args.live:
        cases += [
            "sonnet",
            "effort",
            *NO_PAGE,
            # Another provider's key is set. Claude Code does not get it.
            "conflict",
            "terminal",
            "versions",
            "names",
            "deny",
            "cancel-approval",
            *NOT_STARTED,
            *NOTHING_SENT,
            "truncated",
            "garbage",
            "duplicate_field",
            "duplicate_id",
            *SENT_BACK,
            *ALONE,
            "max_tokens",
            "auth",
            "overloaded",
            "quota",
            "overage",
            "overage_in_use",
            "cancel",
            "terminate",
        ]
    for case in [args.case] if args.case else cases:
        start = time.monotonic()
        with tempfile.TemporaryDirectory() as temp:
            run(str(args.binary.resolve()), Path(temp).resolve(), case, args.live, args.model)
        print(
            json.dumps(
                {
                    "case": case,
                    "live": args.live,
                    "transport": "claude_code_session",
                    "model": SONNET if case == "sonnet" else args.model,
                    "effort": "medium",
                    "elapsed_s": round(time.monotonic() - start, 3),
                    "passed": True,
                }
            ),
            flush=True,
        )


if __name__ == "__main__":
    main()
