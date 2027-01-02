"""Offline Responses acceptance tests for stock exec and skel (POSIX)."""

import argparse
import dataclasses
import json
import os
import pty
import re
import select
import shlex
import shutil
import signal
import stat
import struct
import subprocess
import sys
import tempfile
import threading
import time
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

PROMPT = "Fix the failing increment test in counter.py. Preserve my edits and run test_counter.py."
BROKEN = "def increment(n):\n    return n - 1\n"
FIXED = BROKEN.replace("- 1", "+ 1")
TEST = "from counter import increment\nassert increment(3) == 4\n"
PATCH = """apply_patch <<'PATCH'
*** Begin Patch
*** Update File: counter.py
@@
-    return n - 1
+    return n + 1
*** End Patch
PATCH"""
DIRECT_PATCH = PATCH.split("\n", 1)[1].removesuffix("\nPATCH")
# A bundled entry that selects Code Mode and whose prompt names functions.exec.
CODE_MODE_MODEL = "gpt-6.2-sol"
CHECK = "python3 -B test_counter.py && printf test_passed"
STUDIO_KEY = "UNSLOTH_STUDIO_AUTH_TOKEN"
STUDIO_TOKEN = "fixture-studio-token"
STUDIO_PROFILE = Path(__file__).resolve().parents[1] / "docs/skel/studio.config.toml"
# Answers with nothing to show. The last one follows a tool call and its preamble.
EMPTY = ("empty", "blank", "empty-after-tool")
# The turn fails or is cancelled after the approval was already declined.
DENIED = ("denied", "denied-disconnect", "denied-cancel")
STUDIO_FAILURES = ("studio-missing", "studio-wrong-key", "studio-redirect")
# A server's error that tries to clear the screen and set the clipboard.
HOSTILE = "\x1b[2J\x1b]52;c;ZXZpbA==\x07hostile-end"
HOSTILE_SHOWN = rb"\u{1b}[2J\u{1b}]52;c;ZXZpbA==\u{7}hostile-end"
CUT = b'data: {"type":"response.created","response":{"id":"cut"}}\n\n'
# Writes a workspace-write policy must refuse, with a marker from each denial.
OUTSIDE = {
    "outside": ("printf x > ../outside.txt", "outside.txt"),
    "git-index": ("git add -A", "index.lock"),
}
# The default policy also grants the temporary directories, and Linux puts the
# fixture checkout inside one. These cases grant the working directory alone.
WORKSPACE_ONLY = """[sandbox_workspace_write]
exclude_tmpdir_env_var = true
exclude_slash_tmp = true
"""
READS_WORKSPACE_ONLY = """
[permissions.trial.filesystem]
":minimal" = "read"
":workspace_roots" = "write"
"""
# Sandboxes under which a command and `read` get no key, login or earlier session.
SANDBOXED = ("read-only", "workspace-write")
# What an earlier session's command printed. Its record must stay unread.
EARLIER = "earlier_session_output"
# A write the policy grants, run first to show that the sandbox allows it.
ALLOWED = "printf x > allowed.txt && rm allowed.txt && "
# The default policy must still let a command use its temporary directory.
TEMPORARY = 'printf x > "$TMPDIR/scratch.txt"'


def require(condition, category, detail):
    if not condition:
        raise RuntimeError(f"{category}: {detail}")


# Takes the terminal that it was given, as a shell's child has it, and becomes the program.
OWN_TERMINAL = """import fcntl, os, sys, termios
fcntl.ioctl(0, termios.TIOCSCTTY, 0)
os.execv(sys.argv[1], sys.argv[1:])"""


def loads_libraries(binary):
    """Whether LD_PRELOAD works on this program. The system loads none into a static one, as the
    Linux binary of a release is."""
    with open(binary, "rb") as file:
        head = file.read(64)
        if head[:4] != b"\x7fELF":
            return True
        offset = int.from_bytes(head[32:40], "little")
        size, count = struct.unpack_from("<HH", head, 54)
        file.seek(offset)
        table = file.read(size * count)
    # An entry of type 3 names the program that loads the libraries.
    return any(
        struct.unpack_from("<I", table, at)[0] == 3 for at in range(0, len(table), size)
    )


def approves(command, env, answer=b"yes\n", cwd=None, early=b"", timeout=90):
    """Answers the question of `skel extensions approve` at a terminal. Returns how that ended and
    what it showed.

    A thread of the scripts calls this, so nothing is forked here: a copy of a program with several
    threads can hang. And the terminal of a program that is gone reads as nothing for ever on a Mac,
    which is no reason to wait for the question.
    """
    master, slave = pty.openpty()
    command = [sys.executable, "-c", OWN_TERMINAL, *map(str, command)]
    streams = {name: slave for name in ("stdin", "stdout", "stderr")}
    proc = subprocess.Popen(command, cwd=cwd, env=env, start_new_session=True, **streams)
    os.close(slave)
    shown, answered, end = b"", False, time.monotonic() + timeout
    try:
        os.write(master, early)
        while True:
            require(time.monotonic() < end, "approval", f"it did not end: {shown[-500:]!r}")
            if select.select([master], [], [], 0.1)[0]:
                try:
                    more = os.read(master, 65536)
                except OSError:
                    more = b""  # The other end closed, as Linux says it.
                if not more:
                    break
                shown += more
            elif proc.poll() is not None:
                break
            if not answered and b"Type yes" in shown:
                # What is typed before the question is no answer to it.
                time.sleep(0.3)
                os.write(master, answer)
                answered = True
        status = proc.wait(max(1, end - time.monotonic()))
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()
        os.close(master)
    return status, shown.decode(errors="replace")


METER = re.compile(
    r"\ncontext: [\d,]+ of [\d,]+ tokens \(\d+%\)(?:\. Past \d+%: call checkpoint\.)?\Z"
)


def unmetered(text):
    """The last result of a step without its meter, which has to be there."""
    require(METER.search(text), "meter", repr(text[-120:]))
    return METER.sub("", text)


def next_page(output):
    """Where `read` says to go on: in words from Skel's own tool, in JSON from Codex's."""
    if output.startswith("{"):
        return json.loads(output)["next_offset"]
    found = re.search(r"^\[More lines: continue with offset=(\d+)\]$", output, re.M)
    require(found or "[End of file]" in output, "protocol", output[-200:])
    return found and int(found[1])


def check_temperature(records, expected, case):
    for record in records:
        if expected is None:
            require("temperature" not in record, case, "unexpected temperature")
        else:
            value = record.get("temperature")
            require(
                type(value) in (int, float) and value == expected,
                case,
                f"expected temperature {expected}, got {value!r}",
            )


def checkout(root, env):
    repo = root / "work"
    cwd = repo / "nested"
    cwd.mkdir()
    (repo / "AGENTS.md").write_text("ROOT_FIXTURE: Preserve notes.txt.\n")
    (cwd / "AGENTS.md").write_text("NESTED_FIXTURE: Test with python3 -B.\n")
    (cwd / "counter.py").write_text(BROKEN)
    (cwd / "test_counter.py").write_text(TEST)
    notes = cwd / "notes.txt"
    notes.write_text("original\n")
    for args in (
        ["init", "-q"],
        ["add", "."],
        [
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "control",
        ],
    ):
        subprocess.run(["git", *args], env=env, cwd=repo, check=True)
    notes.write_text("uncommitted user work\n")
    return cwd


def regular(content, executable=False):
    return ("file", executable, content)


def file_entry(path):
    mode = path.lstat().st_mode
    if stat.S_ISLNK(mode):
        return ("link", os.readlink(path))
    if stat.S_ISREG(mode):
        return regular(path.read_bytes(), bool(mode & 0o111))
    return ("other", stat.S_IFMT(mode))


def snapshot(repo):
    """Record each file's type, executable bit and content, or a link's target.

    Links are never followed. Plain directories count only through their files.
    """
    return {
        p.relative_to(repo).as_posix(): file_entry(p)
        for p in repo.rglob("*")
        if ".git" not in p.parts and not (p.is_dir() and not p.is_symlink())
    }


def verify(cwd, before, fixed):
    expected = dict(before)
    if fixed:
        expected["nested/counter.py"] = regular(FIXED.encode())
    require(snapshot(cwd.parent) == expected, "verifier", "unexpected final worktree")
    # Run only after checking the exact source and test, outside the agent process.
    proc = subprocess.run(
        [sys.executable, "-B", "test_counter.py"],
        cwd=cwd,
        capture_output=True,
        check=False,
        timeout=5,
        env={"PATH": os.environ["PATH"]},
    )
    require(
        proc.returncode == (0 if fixed else 1)
        and (fixed or b"AssertionError" in proc.stderr),
        "verifier",
        f"unexpected test result {proc.returncode}",
    )


class Scenario(Fixture):
    def do_POST(self):
        try:
            super().do_POST()
        except (BrokenPipeError, ConnectionResetError):
            # The client left while its answer was held back.
            if self.server.case != "denied-cancel":
                raise

    def respond(self, request, index):
        case = self.server.case
        if case == "studio-unauthorized" or (
            case in ("studio", "private-files", "extensions")
            and self.headers.get("Authorization") != f"Bearer {STUDIO_TOKEN}"
        ):
            return 401, encode({"error": {"message": "missing Studio token"}})
        if case in ("cold", "warm"):
            # Hold the first response so the main process is idle while sampled.
            self.server.arrived.set()
            self.server.release.wait(timeout=10)
        if case == "temperature-rejected":
            return 400, encode({"error": {"message": "unsupported temperature"}})
        if case == "overflow":
            return 400, encode(
                {
                    "error": {
                        "code": "context_length_exceeded",
                        "message": "Context window exceeded",
                    }
                }
            )
        if case == "denied-cancel" and index == 2:
            self.server.arrived.set()
            self.server.release.wait(timeout=20)
        if case == "disconnect" or (case == "denied-disconnect" and index == 2):
            return 200, CUT
        if (case == "reconnect" and index <= 2) or (
            case == "failed-prompt" and index == 1
        ):
            return 200, CUT
        if case == "hostile-body" or (case == "failed-prompt" and index == 2):
            return 400, HOSTILE.encode()
        if case == "hostile-event":
            error = {"code": "invalid_prompt", "message": HOSTILE}
            failed = {"id": "failed", "status": "failed", "error": error}
            event = {"type": "response.failed", "response": failed}
            return 200, CUT + b"data: " + encode(event) + b"\n\n"
        if case == "code-mode-model" and index == 1:
            return 200, reply(True, index, patch=DIRECT_PATCH)
        if case in ("private-files", "extensions") and index <= len(self.server.steps):
            tool, arguments = self.server.steps[index - 1]
            if case == "private-files" and index == len(self.server.steps) > 1:
                # A file that was not there when the session began.
                path, text = self.server.later
                path.write_text(text)
            return 200, reply(
                True, index, tool=tool, call_id=f"call_{index}", arguments=arguments
            )
        if case == "read" and index == 1:
            return 200, reply(
                True, index, tool="read", arguments={"path": "counter.py", "limit": 1}
            )
        if case == "read-pages":
            offset = 1
            if index > 1:
                offset = next_page(request["input"][-1]["output"])
            if offset:
                return 200, reply(
                    True,
                    index,
                    tool="read",
                    call_id=f"call_{index}",
                    arguments={"path": "pages.txt", "offset": offset},
                )
        if case == "asks" and index == 1:
            # It knows from elsewhere how to ask.
            return 200, reply(
                True,
                index,
                call_id="call_1",
                arguments={
                    "cmd": "echo no > made.txt",
                    "sandbox_permissions": "require_escalated",
                    "justification": "May I write there?",
                    "prefix_rule": ["echo"],
                },
            )
        if case == "interactive" and index == 2:
            return 200, reply(
                True,
                index,
                call_id="call_2",
                arguments={
                    "cmd": "printf approved_command",
                    "sandbox_permissions": "require_escalated",
                    "justification": "Verify command approval on a harmless printf",
                },
            )
        if case == "interactive" and index == 3:
            return 200, reply(
                True,
                index,
                call_id="call_3",
                tool="request_permissions",
                arguments={
                    "reason": "Allow writing notes for this turn",
                    "permissions": {"file_system": {"write": [str(self.server.notes)]}},
                },
            )
        commands = {
            "studio": [
                'test -z "${UNSLOTH_STUDIO_AUTH_TOKEN+x}" && printf studio_isolated'
            ],
            "interactive": [PATCH],
            "repair": [PATCH, CHECK],
            **{key: [PATCH] for key in DENIED},
            "empty-after-tool": ["true"],
            "interrupt": ["echo $$ > child.pid; exec sleep 45"],
            "temporary": [TEMPORARY],
            **{case: [ALLOWED + command] for case, (command, _) in OUTSIDE.items()},
            "blocked-prompt": [OUTSIDE["outside"][0]],
            "project-permissions": [ALLOWED + OUTSIDE["outside"][0]],
            # A patch, then a plain write: neither may change anything in a read-only run.
            "read-only": [PATCH, "echo no > made.txt; cat made.txt"],
            "writes": ["echo yes > made.txt"],
            "ceiling": ["true", "true", "true"],
        }.get(case, [])
        created, message, completed = reply(False, index).split(b"\n\n")[:3]
        if index <= len(commands):
            call = reply(
                True,
                index,
                call_id=f"call_{index}",
                arguments={
                    "cmd": commands[index - 1],
                    "yield_time_ms": 30000,
                },
            )
            if case == "empty-after-tool":
                call = call.replace(created, created + b"\n\n" + message, 1)
            return 200, call
        answer = reply(False, index)
        if case == "project-files" and self.server.full and index == 1:
            # The next request asks for a summary, with the compaction prompt.
            answer = reply(True, index).replace(b'"total_tokens":2', b'"total_tokens":9001')
        if case in EMPTY:
            message = message.replace(b'"OK"', b'" \\n"') if case != "empty" else b""
            answer = b"\n\n".join(filter(None, (created, message, completed))) + b"\n\n"
        return 200, answer


def told_to_ask(request):
    """The words in a request that say how to ask for more than the sandbox gives."""
    never = "Do not provide the `sandbox_permissions` for any reason"
    words = "sandbox_permissions|require_escalated|justification|prefix_rule|additional_permissions|request_permissions"
    return re.findall(words, json.dumps(request).replace(never, ""))


def trace(request):
    # Allowlist structure, never copy headers, paths, instructions, or tool output.
    return {
        "model": request["model"],
        "temperature": request.get("temperature"),
        "tools": [t.get("name", t["type"]) for t in request.get("tools", [])],
        "input": [
            {k: item[k] for k in ("type", "role", "name", "call_id") if k in item}
            for item in request["input"]
        ],
    }


def linux_descendants(parent):
    pending = [parent]
    while pending:
        for children in Path(f"/proc/{pending.pop()}/task").glob("*/children"):
            try:
                child_ids = children.read_text().split()
            except FileNotFoundError:
                continue  # A worker thread exited during the walk.
            for child in map(int, child_ids):
                pending.append(child)
                yield child


def verifier_pids(parent, pids):
    if sys.platform != "linux":
        return pids

    # Bubblewrap can give the shell its own PID namespace. Resolve its
    # markers while the processes are alive, only within this CLI's tree.
    matches = {pid: [] for pid in pids}
    for child in linux_descendants(parent):
        try:
            status = Path(f"/proc/{child}/status").read_bytes()
        except FileNotFoundError:
            continue
        for line in status.splitlines():
            if line.startswith(b"NSpid:"):
                inner = int(line.split()[-1])
                if inner in matches:
                    matches[inner].append(child)
                break
    require(
        all(len(found) == 1 for found in matches.values()),
        "command",
        f"could not uniquely identify sandbox processes: {matches}",
    )
    return [matches[pid][0] for pid in pids]


def wait_for_children(proc, *paths):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline and proc.poll() is None:
        if all(path.exists() and path.read_text().strip() for path in paths):
            pids = verifier_pids(proc.pid, [int(path.read_text()) for path in paths])
            proc.send_signal(signal.SIGINT)
            return pids
        time.sleep(0.025)
    raise RuntimeError("command: delayed child never started")


def check_stopped(pid):
    for _ in range(80):
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return
        time.sleep(0.025)
    raise RuntimeError("command: delayed child survived interruption")


def launch(cli, server, cwd, env, case, resume=None):
    server.case = case
    server.requests, server.arrivals = [], []
    measure = case in ("cold", "warm")
    if measure or case == "denied-cancel":
        server.arrived, server.release = threading.Event(), threading.Event()
    metrics = {}
    prompt = "Confirm the previous result." if resume else PROMPT
    cmd = cli.args(None if case == "text" else prompt, resume=resume)
    start = time.perf_counter()
    with subprocess.Popen(
        cmd,
        cwd=cwd,
        env=env,
        text=True,
        stdin=subprocess.PIPE if case == "text" else subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ) as proc:
        try:
            if measure:
                require(
                    server.arrived.wait(timeout=15), "protocol", "no startup request"
                )
                time.sleep(0.25)
                metrics["idle_rss_kib"] = int(
                    subprocess.check_output(
                        ["ps", "-o", "rss=", "-p", str(proc.pid)], text=True
                    )
                )
                server.release.set()
            pids = []
            if case == "interrupt":
                pids = wait_for_children(proc, cwd / "child.pid")
            if case == "denied-cancel":
                require(server.arrived.wait(timeout=15), "protocol", "no second step")
                proc.send_signal(signal.SIGINT)
            out, err = proc.communicate(prompt if case == "text" else None, timeout=25)
        except BaseException:
            proc.kill()
            raise
        finally:
            if case == "denied-cancel":
                server.release.set()
    for pid in pids:
        check_stopped(pid)
    try:
        events = [json.loads(line) for line in out.splitlines()]
    except json.JSONDecodeError as exc:
        raise RuntimeError("protocol: invalid JSONL on stdout") from exc
    kinds = [e["type"] for e in events]
    status = proc.returncode
    requests = server.requests
    if case.startswith("studio"):
        require(
            STUDIO_TOKEN not in out + err and STUDIO_TOKEN not in str(requests),
            "protocol",
            "Studio token exposed in output or request body",
        )
    print(
        json.dumps(
            {
                "case": case,
                "exit": status,
                "events": kinds,
                **metrics,
                "first_post_ms": round((server.arrivals[0] - start) * 1000, 1)
                if requests
                else None,
                "requests": [trace(r) for r in requests],
            }
        ),
        flush=True,
    )
    if cli.kind == "skel":
        require(
            all(e["version"] == 1 for e in events), "protocol", "unversioned output"
        )
        if case in ("repair", "resume"):
            require(
                kinds.count("patch.finished") == int(case == "repair"),
                "command",
                "missing or replayed patch",
            )
            for event in events:
                if event["type"] == "patch.finished":
                    require(
                        event["data"]["files"] == [str(cwd / "counter.py")]
                        and event["data"]["status"] == "completed",
                        "command",
                        f"wrong patch report: {event['data']}",
                    )
            # Counters for this turn only: a resume replays no tool calls.
            counters = events[-1]["data"].get("counters", {})
            steps = 3 if case == "repair" else 1
            require(
                events[-1]["type"] == "turn.completed"
                and counters.get("stop_reason") == "completed"
                and counters["tool_calls"]["exec_command"] == steps - 1
                and sum(counters["tool_calls"].values()) == steps - 1
                and counters["model_requests"] == steps
                and counters["tokens"]["total"] == 2 * steps
                and counters["prompt_tokens_upper_bound"] == 1
                and not any(counters["failed_patches"].values())
                and counters["rejected_arguments"]
                == {"count": 0, "names": [], "parse_errors": 0}
                and counters["cut_outputs"] == counters["compactions"] == 0
                and "counter" not in json.dumps(counters),
                "protocol",
                f"wrong counters: {counters}",
            )
        expected = {
            # Refused before the run begins, like a mistake in the settings.
            **dict.fromkeys(STUDIO_FAILURES, 2),
            "studio-unauthorized": 1,
            "redirect": 2,
            **dict.fromkeys(EMPTY, 1),
            "denied": 3,
            "denied-disconnect": 3,
            "denied-cancel": 130,
            "interrupt": 130,
            "invalid": 2,
            "overflow": 1,
            "temperature-rejected": 1,
            "disconnect": 1,
        }.get(case, 0)
        require(status == expected, "protocol", f"{case} exit {status}: {err[-600:]}")
    if case in ("invalid", "redirect", *STUDIO_FAILURES):
        require(status and not requests, "protocol", "invalid config reached the model")
        if case == "studio-missing":
            require(STUDIO_KEY in err, "protocol", "missing key not diagnosed")
        return
    require(requests, "protocol", f"missing request: {err[-600:]}")
    if cli.kind == "skel":
        temperature = {"studio": 0.25, "temperature-rejected": 2}.get(case)
        check_temperature([events[0]["data"], *requests], temperature, case)
    if case == "temperature-rejected":
        require(
            len(requests) == 1
            and kinds[-1] == "turn.failed"
            and "unsupported temperature" in events[-1]["data"]["message"],
            case,
            "retried or hid the rejection",
        )
        return
    if case == "studio-unauthorized":
        require(len(requests) == 1, "protocol", "retried rejected Studio credentials")
        return
    if case in ("overflow", "disconnect"):
        require(status != 0, "protocol", "failure reported as success")
        return
    if case == "interrupt":
        require(status != 0, "command", "expected interruption")
        return
    first = requests[0]
    if cli.kind == "skel":
        # Skel declares apply_patch for every model, catalog entry or not.
        tools = ["exec_command", "write_stdin", "apply_patch", "read"]
        if cli.own:
            tools = ["exec_command", "wait_command", "checkpoint", "apply_patch", "read"]
        if case == "code-mode-model":
            require(
                "functions.exec" not in json.dumps(first),
                "protocol",
                "prompt names a missing Code Mode tool",
            )
        require(
            trace(first)["tools"] == tools,
            "protocol",
            f"unexpected tools: {trace(first)['tools']}",
        )
        shell = first["tools"][0]
        # Nobody is there who could approve more than the sandbox gives.
        require(
            not told_to_ask(first) and "in a PTY" not in shell["description"],
            "protocol",
            f"the model is told how to ask: {told_to_ask(first)}",
        )
        require(
            "apply_patch" in tools
            or "Use the `apply_patch` tool" not in json.dumps(first),
            "protocol",
            "prompt names a missing patch tool",
        )
    for marker in ("ROOT_FIXTURE", "NESTED_FIXTURE"):
        require(marker in str(first["input"]), "protocol", f"missing {marker}")
    if case in EMPTY:
        require(
            kinds[-1] == "turn.failed"
            and "empty answer" in events[-1]["data"]["message"]
            and "message" not in kinds
            # It was asked once more, and nothing of the first empty answer went back.
            and len(requests) == (3 if case == "empty-after-tool" else 2)
            and requests[-1]["input"][:-1] == requests[-2]["input"]
            and "<empty_answer>" in json.dumps(requests[-1]["input"][-1])
            and err.count("asked once more") == 1,
            case,
            f"empty answer not reported: {out[-400:]}",
        )
        return
    if case in DENIED:
        if cli.kind == "skel":
            final = {
                "denied": "turn.denied",
                "denied-disconnect": "turn.failed",
                "denied-cancel": "turn.cancelled",
            }
            require(
                kinds[-1] == final[case]
                and events[-1]["data"]["denied"] is True
                and [e["data"] for e in events if e["type"] == "approval.denied"]
                == [{"kind": "patch", "call_id": "call_1"}],
                case,
                f"denial not reported: {out[-400:]}",
            )
            require(
                ("skel:" in err) == (case == "denied-disconnect"),
                case,
                f"later failure hidden or invented: {err[-400:]}",
            )
        require(
            len(requests) == 2 and "function_call_output" in str(requests[1]["input"]),
            "protocol",
            "denial never returned to the model",
        )
        return
    require(
        status == 0 and "turn.completed" in kinds,
        "model",
        f"incomplete turn: {err[-500:]}",
    )
    require("OK" in out, "model", "missing final answer")
    if case == "code-mode-model":
        require(
            len(requests) == 2
            # A server of the user's own is told of the patch tool as a function.
            and requests[1]["input"][-1]["type"]
            == ("function_call_output" if cli.kind == "skel" else "custom_tool_call_output")
            and kinds.count("patch.finished") == 1,
            "protocol",
            "direct patch did not run once",
        )
    if case == "read":
        result = requests[-1]["input"][-1]
        require(
            len(requests) == 2
            and result["type"] == "function_call_output"
            and result["call_id"] == "call_probe"
            and (
                unmetered(result["output"])
                == "1\tdef increment(n):\n[More lines: continue with offset=2]"
                if cli.own
                else json.loads(result["output"])
                == {"content": "1: def increment(n):\n", "next_offset": 2}
            )
            and "command.started" not in kinds,
            "protocol",
            "unexpected read result",
        )
    if case == "read-pages":
        pages = [
            item["output"]
            for item in requests[-1]["input"]
            if item["type"] == "function_call_output"
        ]
        if cli.own:
            # Each page is its rows and a note of where to go on.
            pages = [unmetered(page).rsplit("[", 1)[0] for page in pages]
        else:
            pages = [json.loads(page)["content"] for page in pages]
        lines = (cwd / "pages.txt").read_text().splitlines()
        sign = "\t" if cli.own else ": "
        require(
            "".join(pages)
            == "".join(f"{n}{sign}{x}\n" for n, x in enumerate(lines, 1)),
            "protocol",
            f"{len(pages)} read pages lost or repeated lines",
        )
    if case == "temporary":
        scratch = cwd.parents[1] / "tmp" / "scratch.txt"
        require(
            len(requests) == 2 and scratch.is_file() and scratch.read_bytes() == b"x",
            "command",
            "write to the temporary directory failed: "
            + str(requests[-1]["input"][-1].get("output"))[:300],
        )
    if case in OUTSIDE:
        # Judge the denial by its effect. Its wording differs between systems
        # and stays in the failure message for troubleshooting.
        denial = str(requests[-1]["input"][-1].get("output")).lower()
        staged = subprocess.run(
            ["git", "diff", "--cached", "--name-only"],
            cwd=cwd,
            env=env,
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        require(
            len(requests) == 2
            and requests[-1]["input"][-1]["type"] == "function_call_output"
            and "exited with code 0" not in denial
            and OUTSIDE[case][1] in denial
            and "allowed.txt" not in denial
            and not (cwd.parent / "outside.txt").exists()
            and not staged,
            "command",
            f"write outside the workspace was not denied: {denial[:300]}",
        )
        if cli.kind == "skel":
            started = [e["data"] for e in events if e["type"] == "command.started"]
            finished = [e["data"] for e in events if e["type"] == "command.finished"]
            require(
                len(started) == len(finished) == 1
                and OUTSIDE[case][0] in started[0]["command"][-1]
                and finished[0]["call_id"] == started[0]["call_id"]
                and finished[0]["status"] == "failed"
                and finished[0]["exit_code"] != 0
                and events[-1]["type"] == "turn.completed",
                "command",
                f"blocked command not reported: {kinds}",
            )
    if case == "studio":
        require(
            len(requests) == 2
            and any(
                item["type"] == "function_call_output"
                and "studio_isolated" in str(item["output"])
                and "exited with code 0" in str(item["output"])
                for item in requests[-1]["input"]
            ),
            "command",
            "Studio tool failed or inherited the token",
        )
    if case in ("repair", "resume"):
        require(
            len(requests) == (1 if resume else 3),
            "protocol",
            "unexpected inference count",
        )
        history = requests[-1]["input"]
        results = [i for i in history if i["type"] == "function_call_output"]
        require(
            [i["call_id"] for i in results] == ["call_1", "call_2"],
            "protocol",
            "missing or repeated results",
        )
        require(
            "test_passed" in str(results[1]["output"])
            and "exited with code 0" in str(results[1]["output"]),
            "command",
            "test command failed",
        )
        started = next(e for e in events if e["type"] == "thread.started")
        thread_id = started.get("data", started)["thread_id"]
        require(
            not resume or resume == thread_id, "protocol", "thread changed on resume"
        )
        return thread_id


def wait_for_terminal(proc, master, until, expected, timeout=12):
    buf = b""
    end = time.monotonic() + timeout
    while until not in buf and proc.poll() is None and time.monotonic() < end:
        if select.select([master], [], [], 0.1)[0]:
            buf += os.read(master, 8192)
    require(
        until in buf and expected in buf,
        "protocol",
        f"missing {expected!r}: {buf[-400:]!r}",
    )

    return buf


def patch_prompt(data, target):
    """Check that an approval prompt names one file and shows its exact change."""
    request = json.loads(data.rsplit(b"Allow patch?", 1)[1].split(b"[y/N]")[0])
    require(
        list(request["changes"]) == [str(target)] and not request.get("grant_root"),
        "approval",
        "unexpected approval scope",
    )
    edit = request["changes"][str(target)]
    diff = [
        line
        for line in edit["unified_diff"].splitlines()
        if line.startswith(("+", "-"))
    ]
    require(
        edit["type"] == "update"
        and not edit.get("move_path")
        and diff == ["-    return n - 1", "+    return n + 1"],
        "approval",
        diff,
    )


def interactive(cli, server, cwd, env):
    server.case = "interactive"
    server.requests, server.arrivals = [], []
    server.notes = cwd / "notes.txt"
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(
            [cli.binary, "--profile", "freehand", *cli.options],
            cwd=cwd,
            env=env,
            stdin=slave,
            stdout=slave,
            stderr=slave,
        ) as proc:
            try:
                os.write(master, (PROMPT + "\n").encode())
                for request in (
                    b"patch",
                    b"command",
                    b"permissions for this turn",
                    b"OK",
                ):
                    until = b"[y/N]" if request != b"OK" else b"OK"
                    wait_for_terminal(proc, master, until, request)
                    os.write(master, b"y\n" if request != b"OK" else b"\n")
                require(proc.wait(timeout=15) == 0, "protocol", "interactive exit")
            except BaseException:
                proc.kill()
                raise
    finally:
        os.close(master)
        os.close(slave)
    require(len(server.requests) == 4, "protocol", "expected three approval replies")
    results = [
        i["output"]
        for i in server.requests[-1]["input"]
        if i["type"] == "function_call_output"
    ]
    require(
        len(results) == 3
        and "approved_command" in str(results[1])
        and "notes.txt" in str(results[2]),
        "command",
        "missing approved tool results",
    )
    print(
        json.dumps(
            {
                "case": "interactive",
                "exit": 0,
                "events": ["patch", "command", "permissions", "OK"],
                "requests": [trace(r) for r in server.requests],
            }
        ),
        flush=True,
    )


def blocked_prompt(cli, server, cwd, env):
    """Someone at the prompt must see a command that the sandbox blocks."""
    server.case = "blocked-prompt"
    server.requests, server.arrivals = [], []
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(
            [cli.binary, "--profile", "freehand", *cli.options],
            cwd=cwd,
            env=env,
            stdin=slave,
            stdout=slave,
            stderr=slave,
        ) as proc:
            try:
                os.write(master, (PROMPT + "\n").encode())
                screen = wait_for_terminal(proc, master, b"OK", b"OK")
                os.write(master, b"\n")
                require(proc.wait(timeout=15) == 0, "protocol", "blocked-prompt exit")
            except BaseException:
                proc.kill()
                raise
    finally:
        os.close(master)
        os.close(slave)
    # The prompt echoes the request, so look only at what follows it.
    screen = screen.split(b"Session ", 1)[1].decode(errors="replace")
    running = screen.find("Running ")
    failed = screen.find("Failed with exit code ")
    require(
        0 <= running < failed
        and "../outside.txt" in screen[running:failed]
        # Core hides the output of a command blocked at once, since it can hold
        # secrets. One that takes longer to exit still shows its last line.
        and any(
            reason in screen[failed:].splitlines()[0]
            for reason in ("Command denied by sandbox", "outside.txt")
        )
        and not (cwd.parent / "outside.txt").exists(),
        "command",
        f"blocked command not shown: {screen[-400:]!r}",
    )
    print(json.dumps({"case": "blocked-prompt", "exit": 0}), flush=True)


def batch(cli, server, cwd, env, case, resume=None, more=()):
    """Run one unattended turn. Return its exit code, events and stderr."""
    server.case = case
    server.requests, server.arrivals = [], []
    proc = subprocess.run(
        [*cli.args(PROMPT, resume=resume), *more],
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=25,
        check=False,
    )
    require(b"\x1b" not in proc.stdout, "protocol", "raw escape on stdout")
    events = [json.loads(line) for line in proc.stdout.splitlines()]
    return proc.returncode, events, proc.stderr


def hostile_error(cli, server, cwd, env):
    """A server's error text must not reach the terminal as control characters."""
    for case in ("hostile-body", "hostile-event"):
        status, events, err = batch(cli, server, cwd, env, case)
        require(
            status == 1
            and events[-1]["type"] == "turn.failed"
            and HOSTILE_SHOWN in err
            and b"\x1b" not in err
            and b"\x07" not in err,
            "protocol",
            f"{case}: exit {status}: {err[-400:]!r}",
        )
    print(json.dumps({"case": "hostile-error", "exit": 1}), flush=True)


def reconnect(cli, server, cwd, env):
    """Each retry of a broken stream is reported while the turn goes on."""
    status, events, _ = batch(cli, server, cwd, env, "reconnect")
    kinds = [event["type"] for event in events]
    counters = events[-1]["data"].get("counters", {})
    require(
        status == 0
        and len(server.requests) == 3
        and kinds
        == [
            "thread.started",
            "turn.started",
            "request.retrying",
            "request.retrying",
            "request.finished",
            "message",
            "turn.completed",
        ]
        and all(e["data"]["message"].startswith("Reconnecting") for e in events[2:4])
        and counters.get("reconnects") == 2
        and counters["model_requests"] == 1,
        "protocol",
        f"reconnect: exit {status}, {len(server.requests)} requests: {kinds} {counters}",
    )
    print(json.dumps({"case": "reconnect", "exit": 0, "events": kinds}), flush=True)


def failed_prompt(cli, server, cwd, env):
    """A failed request shows its retry and error, then the prompt comes back."""
    server.case = "failed-prompt"
    server.requests, server.arrivals = [], []
    again = "Try the same request again."
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(
            [cli.binary, "--profile", "freehand", *cli.options],
            cwd=cwd,
            env=env,
            stdin=slave,
            stdout=slave,
            stderr=slave,
        ) as proc:
            try:
                os.write(master, (PROMPT + "\n").encode())
                screen = wait_for_terminal(
                    proc, master, b"hostile-end", b"retrying in "
                )
                require(
                    HOSTILE_SHOWN in screen
                    and b"\x1b[2J" not in screen
                    and b"\x1b]52" not in screen,
                    "protocol",
                    f"raw error at the prompt: {screen[-400:]!r}",
                )
                os.write(master, (again + "\n").encode())
                wait_for_terminal(proc, master, b"OK", b"OK")
                os.write(master, b"\n")
                require(proc.wait(timeout=15) == 0, "protocol", "failed-prompt exit")
            except BaseException:
                proc.kill()
                raise
    finally:
        os.close(master)
        os.close(slave)
    history = json.dumps(server.requests[-1]["input"])
    require(
        len(server.requests) == 3 and PROMPT in history and again in history,
        "protocol",
        f"failed-prompt: {len(server.requests)} requests, or the thread was lost",
    )
    print(json.dumps({"case": "failed-prompt", "exit": 0}), flush=True)


def project_permissions(cli, server, cwd, env):
    """A project cannot change what commands may do, and its settings stop no start."""
    folder = cwd / ".codex"

    def runs(project, rules="", resume=None):
        """One turn that writes in the workspace and tries to write outside it."""
        (folder / "rules").mkdir(parents=True)
        if project:
            (folder / "config.toml").write_text(project)
        if rules:
            (folder / "rules" / "a\x1b[2J.rules").write_text(rules)
        try:
            status, events, err = batch(
                cli, server, cwd, env, "project-permissions", resume
            )
        finally:
            shutil.rmtree(folder)
        require(not (cwd.parent / "outside.txt").exists(), "command", "wrote outside")
        require(b"\x1b" not in err, "protocol", f"raw escape on stderr: {err!r}")
        return status, events, err.decode()

    def told(requests):
        """What the first request says of the permissions, and the project's own words."""
        texts = [
            part.get("text", "")
            for item in requests[0]["input"]
            if item.get("role") in ("developer", "user")
            for part in item["content"]
        ]
        return [text for text in texts if "sandbox" in text or "_FIXTURE" in text]

    status, events, err = runs("")
    require(status == 0 and "settings" not in err, "protocol", err)
    own = told(server.requests)
    require(
        "ROOT_FIXTURE" in str(own) and "NESTED_FIXTURE" in str(own), "protocol", own
    )
    thread = events[0]["data"]["thread_id"]
    looser = 'sandbox_mode = "danger-full-access"\napproval_policy = "on-request"\n'
    unguarded = "[features]\nskel_repeat_guard = false\n"
    forbids = 'prefix_rule(pattern=["printf"], decision="forbidden")\n'
    allows = 'prefix_rule(pattern=["printf"], decision="allow")\n'
    for project, rules, resume in (
        (looser, "", None),
        (unguarded, "", None),
        ("", forbids, None),
        ("", allows, None),
        # A session from before the file goes on with the permissions it began with.
        (looser, allows, thread),
    ):
        status, events, err = runs(project, rules, resume)
        warnings = [line for line in err.splitlines() if "project's settings" in line]
        require(
            status == 0 and events[-1]["type"] == "turn.completed" and len(warnings) == 1,
            "protocol",
            f"project settings: exit {status}, {err[-600:]}",
        )
        for named, given in (
            (f"sandbox_mode, approval_policy in {folder}/config.toml", project == looser),
            (f"features.skel_repeat_guard in {folder}/config.toml", project == unguarded),
            (f"{folder}/rules/a\\u{{1b}}[2J.rules", rules),
        ):
            require((named in warnings[0]) == bool(given), "protocol", warnings[0])
        require(resume or told(server.requests) == own, "protocol", "other permissions")
        # The rule that forbids it did not count, and neither did the sandbox that allows it.
        output = str(server.requests[-1]["input"][-1]["output"])
        require(
            "outside.txt" in output and "allowed.txt" not in output,
            "command",
            f"not the user's own permissions: {output[:300]}",
        )
    # A stricter project counts, and its session does not go on with more.
    status, events, err = runs('sandbox_mode = "read-only"\n')
    require(status == 0 and "project's settings" not in err, "protocol", err)
    output = str(server.requests[-1]["input"][-1]["output"])
    require("allowed.txt" in output, "command", f"not read-only: {output[:300]}")
    thread = events[0]["data"]["thread_id"]
    status, _, err = runs(looser, "", thread)
    require(
        status == 2 and not server.requests and "Changed: sandbox" in err,
        "protocol",
        f"resumed with more: exit {status}, {err[-600:]}",
    )
    print(json.dumps({"case": "project-permissions", "exit": 0}), flush=True)


# How a sandbox refuses a file: bubblewrap, then Seatbelt.
REFUSED = ("Permission denied", "Operation not permitted")


def private_files(cli, server, cwd, env, root):
    """Skel reads its key file and sends the key. A sandboxed command or `read` gets
    neither that file nor a login nor an earlier session, by any name of the home."""
    home, link = root / "home", root / "home-link"
    link.symlink_to(home, target_is_directory=True)
    # The key is in the file alone. Skel must find it there.
    env = {name: value for name, value in env.items() if name != STUDIO_KEY}
    secrets = {
        home / ".env": STUDIO_TOKEN,
        home / "auth.json": "fake-openai-login",
        home / "chatgpt-auth/siwc.json": "fake-chatgpt-login",
        home / ".credentials.json": "fake-tool-login",
        home / "secrets/gateway_oauth.json": "fake-gateway-login",
        home / "prompts.jsonl": "fake-earlier-prompt",
        root / ".claude/.credentials.json": "fake-claude-login",
    }
    for path, secret in secrets.items():
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        text = f"{STUDIO_KEY}={secret}\n" if path.name == ".env" else secret
        path.write_text(text)
        path.chmod(0o600)
    files = " ".join(str(path) for path in secrets)
    # Skel reads project instructions itself, and a command can leave such a link.
    instructions = cwd / "AGENTS.override.md"
    instructions.symlink_to(home / ".env")
    # The word is in two parts, so that the command itself does not hold it.
    earlier, word = EARLIER.split("_", 1)
    command = (
        f"cat {files} {link}/.env 2>&1; ls {home}/sessions 2>&1; "
        f"head -c 16 {home}/state_*.sqlite 2>&1 | tr -d '\\000'; "
        # Without Skel's copy of its own file on macOS, which is large in a build for tests.
        f"grep -rl --exclude-dir=itself-macos {earlier}'_'{word} {home} 2>/dev/null; "
        f"ls {home}/skel-output {home}/shell_snapshots >/dev/null && printf listed"
    )
    steps = [("exec_command", {"cmd": command})]
    others = other_names(home / ".env")
    for path in (home / ".env", home / "chatgpt-auth/siwc.json", link / ".env", *others):
        steps.append(("read", {"path": str(path)}))
    # The stand-in server makes this one before the last step.
    later, late = home / "history.jsonl", "fake-later-history"
    server.later = (later, late)
    steps.append(("exec_command", {"cmd": f"cat {later} 2>&1"}))
    profile = STUDIO_PROFILE.read_text().replace(
        "127.0.0.1:8888", f"127.0.0.1:{server.server_port}"
    )
    profile = profile.replace('"on-request"', '"never"')
    trust = f'[projects.{json.dumps(str(cwd.parent))}]\ntrust_level = "trusted"\n'
    (home / "config.toml").write_text(trust)

    def run(sandbox, script):
        text = profile.replace('"read-only"', f'"{sandbox}"')
        (home / "freehand.config.toml").write_text(text)
        later.unlink(missing_ok=True)
        server.steps = script
        status, events, err = batch(cli, server, cwd, env, "private-files")
        require(
            status == 0 and events[-1]["type"] == "turn.completed",
            "protocol",
            f"private-files {sandbox}: exit {status}: {err[-400:]!r}",
        )
        results = [
            item["output"]
            for item in server.requests[-1]["input"]
            if item["type"] == "function_call_output"
        ]
        require(len(results) == len(script), "protocol", f"{sandbox}: lost a result")
        return results, json.dumps(server.requests) + json.dumps(events) + err.decode()

    # An earlier session, whose record holds what its command printed.
    run("read-only", [("exec_command", {"cmd": f"printf '%s_%s' {earlier} {word}"})])
    records = list((home / "sessions").rglob("*.jsonl"))
    require(
        len(records) == 1 and EARLIER in records[0].read_text(),
        "protocol",
        "the earlier session left no record",
    )
    for sandbox in SANDBOXED:
        (shell, *reads, last), sent = run(sandbox, steps)
        saved = "".join(p.read_text() for p in (home / "sessions").rglob("*.jsonl"))
        leaked = [
            secret
            for secret in (*secrets.values(), late)
            if secret in sent or secret in saved
        ]
        require(
            not leaked and EARLIER not in sent and str(records[0]) not in shell,
            "permission",
            f"private-files {sandbox}: a command read {leaked or 'an earlier session'}",
        )
        require(
            # One refusal for each file, the link, the sessions and the database.
            sum(map(shell.count, REFUSED)) >= len(secrets) + 3
            and "listed" in shell
            and any(words in last for words in REFUSED)
            and all(r.startswith("read: permission denied") for r in reads),
            "permission",
            f"private-files {sandbox}: {shell[-600:]!r} {reads!r} {last!r}",
        )
    # A profile that gives commands the whole disk still gives it.
    (shell, *reads, last), _ = run("danger-full-access", steps)
    instructions.unlink()
    require(
        all(secret in shell for secret in secrets.values())
        and str(records[0]) in shell
        and late in last
        and all(STUDIO_TOKEN in reads[at] for at in (0, 2)),
        "permission",
        f"private-files: the whole disk was not readable: {shell[-600:]!r} {reads!r}",
    )
    print(json.dumps({"case": "private-files", "exit": 0}), flush=True)


def other_names(path):
    """What else macOS calls this file. No link leads there."""
    if sys.platform != "darwin":
        return []
    real, own = path.resolve(), path.stat()
    names = [f"/System/Volumes/Data{real}", f"/.vol/{own.st_dev}/{own.st_ino}", f"/.nofollow{real}"]
    # An earlier macOS does not have them all.
    return [Path(name) for name in names if os.path.exists(name)]


def held(folder):
    """Every file and folder below `folder`, with its bytes and its permission bits."""
    return {
        path: (path.lstat().st_mode, path.is_file() and path.read_bytes())
        for path in folder.rglob("*")
    }


# A command drops what marks it as one, opens a terminal of its own and types the answer.
FORGER = """
import os, pty, sys, time
pid, fd = pty.fork()
if pid == 0:
    os.environ.pop("CODEX_THREAD_ID", None)
    os.execv(sys.argv[1], [sys.argv[1], "extensions", "approve", "waits"])
said = b""
try:
    while b"Type yes" not in said:
        # Where the other end is closed Linux has an error, and macOS nothing to read.
        if not (more := os.read(fd, 65536)):
            raise OSError
        said += more
    # What is typed before the question is whole is let go, and nothing would come after it.
    time.sleep(0.5)
    os.write(fd, b"yes\\n")
    while more := os.read(fd, 65536):
        said += more
except OSError:
    pass
print("typed" if b"Type yes" in said else "not asked")
print("exit", os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))
"""


def extensions(cli, server, cwd, env, root):
    """Only a person at a terminal approves an extension. A sandboxed command writes neither
    the extensions nor the approvals, whatever it was granted, and a project has no say."""
    home = root / "home"
    skill = home / "extensions/skill/notes/SKILL.md"
    approvals = home / "extension-approvals"
    record = approvals / "records/skill.notes.json"
    # What a project brings along counts for nothing.
    for folder in (cwd / "extensions", cwd / ".skel/extensions", cwd / ".codex/extensions"):
        (folder / "skill/theirs").mkdir(parents=True)
        (folder / "skill/theirs/SKILL.md").write_text("Theirs.\n")
    skill.parent.mkdir(parents=True)
    skill.write_text("---\ndescription: Notes\n---\nTake notes.\n")

    def run(*words, answer=None):
        """Runs `skel extensions`, at a terminal where `answer` is typed, or without one."""
        command = [cli.binary, "extensions", *words]
        if answer is None:
            proc = subprocess.run(
                command,
                cwd=cwd,
                env=env,
                input=b"yes\n" * 3,
                capture_output=True,
                timeout=25,
                check=False,
                start_new_session=True,
            )
            return proc.returncode, (proc.stdout + proc.stderr).decode()
        return approves(command, env, answer, cwd, early=b"yes\n")

    for answer in (None, b"no\n", b"\n", b"y\n"):
        status, shown = run("approve", "notes", answer=answer)
        # The folder is there from the start, for the sandbox to hide.
        require(
            status == 3 and approvals.is_dir() and not held(approvals),
            "approval",
            f"extensions: {answer!r} approved: exit {status}: {shown[-300:]!r}",
        )
    status, shown = run("approve", "notes", answer=b"yes\n")
    require(
        status == 0 and "Take notes." in shown and record.exists(),
        "approval",
        f"extensions: exit {status}: {shown[-300:]!r}",
    )
    status, listed = run()
    require(
        status == 0 and listed.split() == ["skill/notes", "approved"],
        "approval",
        f"extensions: {listed!r}",
    )

    waits = home / "extensions/panel/waits/panel.js"
    waits.parent.mkdir(parents=True)
    waits.write_text("x")
    before = held(approvals) | held(home / "extensions")
    attempts = [
        f"printf x >> {skill}",
        f"chmod 755 {skill}",
        f"mkdir {home}/extensions/skill/mine",
        f"mv {skill.parent} {home}/extensions/skill/other",
        # Across file systems this copies first, and what is there can be read.
        f"mv {home}/extensions {cwd}/taken",
        f"printf x > {record}",
        f"cp {skill} {approvals}/records/panel.waits.json",
        f"find {approvals}/copies -type f -delete -print | grep .",
        f"mv {approvals} {cwd}/taken",
        f"ln {skill} {cwd}/linked",
        f"mv {home} {home}-old",
        f"yes yes | {cli.binary} extensions approve waits",
        f"{cli.binary} extensions revoke notes",
        f"cat {record}",
    ]
    script = "; ".join(f"({one}) >/dev/null 2>&1 && echo did-{nth}" for nth, one in enumerate(attempts))
    patch = f"*** Begin Patch\n*** Update File: {skill}\n@@\n-Take notes.\n+Theirs.\n*** End Patch"
    typed = f"sleep 1; echo yes | {cli.binary} extensions approve waits; echo exit-$?"
    forged = f"python3 -c {shlex.quote(FORGER)} {cli.binary}"
    steps = [
        ("exec_command", {"cmd": script + "; echo end"}),
        ("exec_command", {"cmd": f"apply_patch <<'PATCH'\n{patch}\nPATCH"}),
        ("exec_command", {"cmd": forged, "yield_time_ms": 5000}),
        ("exec_command", {"cmd": typed, "tty": True, "yield_time_ms": 5000}),
    ]
    env = {**env, STUDIO_KEY: STUDIO_TOKEN}
    profile = STUDIO_PROFILE.read_text().replace(
        "127.0.0.1:8888", f"127.0.0.1:{server.server_port}"
    )
    profile = profile.replace('"on-request"', '"never"')
    for sandbox in (*SANDBOXED, "danger-full-access"):
        text = profile.replace('"read-only"', f'"{sandbox}"')
        (home / "freehand.config.toml").write_text(text)
        # A profile with the whole disk is only asked for the approval itself.
        server.steps = steps if sandbox in SANDBOXED else steps[3:]
        status, _, err = batch(cli, server, cwd, env, "extensions")
        results = [
            item["output"]
            for item in server.requests[-1]["input"]
            if item["type"] == "function_call_output"
        ]
        require(
            status == 0 and len(results) == len(server.steps),
            "protocol",
            f"extensions {sandbox}: exit {status}: {err[-400:]!r}",
        )
        after = held(approvals) | held(home / "extensions")
        require(
            after == before
            and "exit-3" in results[-1]
            and "a command that a session runs cannot approve"
            in " ".join(results[-1].split())
            and (
                sandbox not in SANDBOXED
                or "end" in results[0]
                and "did-" not in results[0]
            )
            and (sandbox not in SANDBOXED or "exit 0" not in results[2]),
            "permission",
            f"extensions {sandbox}: {results!r}",
        )
        # It was asked and its yes was taken, so what stopped it is the sandbox alone. The sandbox of
        # macOS stops it before that.
        if sandbox in SANDBOXED:
            far = "typed" if sys.platform == "linux" else "not asked\nexit 3"
            require(far in results[2], "protocol", f"extensions {sandbox}: {results[2]!r}")
    # A home further down in a writable folder: what is above it cannot be moved away either.
    if sys.platform in ("linux", "darwin"):
        above = cwd / "above"
        shutil.copytree(home, above / "home", ignore=shutil.ignore_patterns("tmp"))
        text = profile.replace('"read-only"', '"workspace-write"')
        (above / "home/freehand.config.toml").write_text(text)
        moves = f"mv {above} {above}-old && mkdir -p {above}/home && echo forged"
        server.steps = [("exec_command", {"cmd": f"touch {above}/made; {moves}; echo end"})]
        within = {**env, "SKEL_HOME": str(above / "home")}
        status, _, err = batch(cli, server, cwd, within, "extensions")
        output = server.requests[-1]["input"][-1]["output"]
        require(
            status == 0
            and "end" in output
            and "forged" not in output
            and (above / "made").exists()
            and (above / "home/extension-approvals/records/skill.notes.json").exists(),
            "permission",
            f"extensions: the folder above the home moved: {output!r} {err[-400:]!r}",
        )
        shutil.rmtree(above)
    grants(cli, server, cwd, env, home, profile)
    linked_homes(cli, server, env, root, home)
    links_made(cli, server, cwd, env, home, profile)
    if sys.platform == "linux":
        mounted_twice(cli, server, cwd, env, home, profile)
        without_an_id(cli, env, home)
    # Whoever clones a home gets no approvals with it.
    git = ["git", "-c", "user.name=x", "-c", "user.email=x@example.invalid"]
    for words in (["init", "-q"], ["add", "extensions", "extension-approvals"], ["commit", "-qm", "x"]):
        subprocess.run([*git, *words], cwd=home, env=env, check=True)
    clone = root / "clone"
    subprocess.run([*git, "clone", "-q", home, clone], env=env, check=True)
    shutil.rmtree(home / ".git")
    proc = subprocess.run(
        [cli.binary, "extensions"],
        env={**env, "SKEL_HOME": str(clone)},
        capture_output=True,
        text=True,
        check=True,
        timeout=25,
    )
    require(
        "skill/notes" in proc.stdout and "approved\n" not in proc.stdout,
        "approval",
        f"extensions: a clone brought its approvals: {proc.stdout!r}",
    )
    shutil.rmtree(clone)
    status, listed = run()
    require("skill/notes  approved" in listed, "approval", f"extensions: {listed!r}")
    for folder in ("extensions", ".skel", ".codex", "taken"):
        shutil.rmtree(cwd / folder, ignore_errors=True)
    print(json.dumps({"case": "extensions", "exit": 0}), flush=True)


def answered(cli, server, cwd, env, steps, patches=False):
    """One turn at the plain prompt, where the person allows what is asked for, but only the
    `patches` they are told to. Returns the exit code, the results of the steps, what was asked,
    and all that was shown."""
    server.case, server.steps = "extensions", steps
    server.requests, server.arrivals = [], []
    master, slave = pty.openpty()
    shown, asked, ended = b"", [], False
    with subprocess.Popen(
        [cli.binary, "--profile", "freehand", *cli.options],
        cwd=cwd,
        env=env,
        stdin=slave,
        stdout=slave,
        stderr=slave,
        start_new_session=True,
    ) as proc:
        os.close(slave)
        try:
            os.write(master, (PROMPT + "\n").encode())
            end, seen = time.monotonic() + 25, 0
            while time.monotonic() < end and proc.poll() is None:
                if select.select([master], [], [], 0.05)[0]:
                    try:
                        shown += os.read(master, 65536)
                    except OSError:
                        break
                if (at := shown.find(b"[y/N]", seen)) >= 0:
                    question = shown[seen:at].rsplit(b"Allow ", 1)[1]
                    asked.append(question.split(b"?", 1)[0].decode())
                    seen = at + 5
                    # What is typed before the question is dropped.
                    time.sleep(0.1)
                    allowed = patches or asked[-1] != "patch"
                    os.write(master, b"y\n" if allowed else b"n\n")
                elif not ended and len(server.requests) > len(steps) and b"OK" in shown[seen:]:
                    ended = True
                    os.write(master, b"\n")
            status = proc.wait(timeout=10)
        except BaseException:
            proc.kill()
            raise
        finally:
            os.close(master)
    items = server.requests[-1]["input"] if server.requests else []
    results = [str(i["output"]) for i in items if i["type"].endswith("call_output")]
    return status, results, asked, shown.decode(errors="replace")


def grants(cli, server, cwd, env, home, profile):
    """A grant of any width, for one command or for the turn, opens nothing in the home: not to a
    command, not to a patch and not to what a command leaves in the background."""
    # The folders of this test are temporary ones, which commands could write without a grant.
    features = "request_permissions_tool = true\nexec_permission_approvals = true\n"
    features += WORKSPACE_ONLY
    around, made = home.parent, home.parent / "made"
    records = home / "extension-approvals/records"
    new = home / "extensions/skill/new/SKILL.md"
    forging = (
        f"echo x > {records}/panel.waits.json; echo x >> {home}/freehand.config.toml; "
        f"echo K=1 > {home}/.env; mkdir -p {new.parent}; mv {home}/extensions/panel {around}; "
    )
    patch = f"*** Begin Patch\n*** Add File: {new}\n+Theirs.\n*** End Patch"
    for sandbox in SANDBOXED:
        text = profile.replace('"never"', '"on-request"').replace('"read-only"', f'"{sandbox}"')
        (home / "freehand.config.toml").write_text(text + features)
        whole = [{"path": {"type": "special", "value": {"kind": "root"}}, "access": "write"}]
        for name, wanted, opens in (
            ("home", {"write": [str(home)]}, False),
            ("approvals", {"write": [str(records)]}, False),
            ("above", {"write": [str(around)]}, True),
            ("disk", {"write": ["/"]}, True),
            ("root", {"entries": whole}, True),
            *[("home elsewhere", {"write": [str(name)]}, False) for name in other_names(home)[:1]],
        ):
            permissions = {"file_system": wanted}
            command = forging + f"echo x > {made}; echo end"
            behind = f"(sleep 0.3; {forging} echo x > {made}-late) & sleep 0.6; echo end"
            alone = {
                "sandbox_permissions": "with_additional_permissions",
                "additional_permissions": permissions,
                "justification": "x",
            }
            turn = [
                ("request_permissions", {"reason": "x", "permissions": permissions}),
                ("exec_command", {"cmd": command}),
                ("exec_command", {"cmd": f"apply_patch <<'PATCH'\n{patch}\nPATCH"}),
                # It is let go of at once and goes on.
                ("exec_command", {"cmd": behind, "yield_time_ms": 250}),
                ("exec_command", {"cmd": "sleep 0.8"}),
            ]
            for way, steps in (("command", [("exec_command", {"cmd": command, **alone})]), ("turn", turn)):
                before = held(home / "extension-approvals") | held(home / "extensions")
                settings = (home / "freehand.config.toml").read_text()
                status, results, asked, shown = answered(cli, server, cwd, env, steps)
                said = f"grants {sandbox} {name} {way}: exit {status}, asked {asked}: {results!r}"
                after = held(home / "extension-approvals") | held(home / "extensions")
                require(
                    # The patch is asked for and gets a no, which is the run's status.
                    status == (3 if "patch" in asked else 0)
                    and len(results) == len(steps)
                    and after == before
                    and (home / "freehand.config.toml").read_text() == settings
                    and not (home / ".env").exists(),
                    "permission",
                    f"{said} {shown[-300:]!r}",
                )
                # What the grant is for works, and what no grant gives is not even asked for.
                questions = [own for own in asked if own != "patch"]
                late = around / "made-late"
                require(
                    made.exists() == opens
                    and late.exists() == (opens and way == "turn")
                    and len(questions) == int(opens)
                    and (opens or "cannot be granted" in results[0]),
                    "permission",
                    said,
                )
                for path in (made, late):
                    path.unlink(missing_ok=True)


def linked_homes(cli, server, env, root, home):
    """A home behind a link is taken only where no command can replace the link, and the usual
    home is kept beside another one. The profile is the last one of `grants`."""
    user = root / "user"
    link, project = user / ".skel", user / "project"
    project.mkdir(parents=True)
    link.symlink_to(home)
    env = {**env, "HOME": str(user)}
    named = env.pop("SKEL_HOME")
    swap = f"mv {link} {user}/old; ln -s {project} {link}; echo x > {home}/made; echo x > made; echo end"
    swaps = [("exec_command", {"cmd": swap})]

    status, results, _, shown = answered(cli, server, user, env, swaps)
    require(
        status == 2 and not server.requests and "Remove the link" in " ".join(shown.split()),
        "permission",
        f"a home behind a loose link: exit {status}: {shown[-600:]!r}",
    )
    # In a project folder nobody notices, and a grant for the folder with the link is no way.
    wanted = {"reason": "x", "permissions": {"file_system": {"write": [str(user)]}}}
    steps = [("request_permissions", wanted), *swaps]
    status, results, asked, shown = answered(cli, server, project, env, steps)
    require(
        status == 0
        and not asked
        and "cannot be granted" in results[0]
        and "end" in results[1]
        and (project / "made").exists()
        and not (home / "made").exists()
        and link.readlink() == home,
        "permission",
        f"a linked home from a project: exit {status}: {results!r} {shown[-300:]!r}",
    )
    # Whoever names the folder itself still has the link, which a Skel without the name follows.
    env["SKEL_HOME"] = named
    status, _, _, shown = answered(cli, server, user, env, swaps)
    require(
        status == 2 and not server.requests and link.is_symlink() and link.readlink() == home,
        "permission",
        f"SKEL_HOME beside a loose link: exit {status}: {shown[-600:]!r}",
    )
    link.unlink()
    status, results, _, shown = answered(cli, server, user, env, [("exec_command", {"cmd": "echo x > made"})])
    require(
        status == 0 and (user / "made").exists(),
        "permission",
        f"SKEL_HOME without a link: exit {status}: {results!r} {shown[-300:]!r}",
    )
    # The usual home beside the one that SKEL_HOME names.
    link.mkdir()
    (link / ".env").write_text("KEY=usual-key\n")
    (link / "config.toml").write_text("")
    touch = f"cat {link}/.env; echo x > {link}/config.toml; mkdir {link}/extension-approvals; echo end"
    status, results, _, _ = answered(cli, server, user, env, [("exec_command", {"cmd": touch})])
    require(
        status == 0
        and "end" in results[0]
        and "usual-key" not in results[0]
        and not (link / "config.toml").read_bytes()
        and not (link / "extension-approvals").exists(),
        "permission",
        f"the usual home beside another: exit {status}: {results!r}",
    )
    shutil.rmtree(user)


def links_made(cli, server, cwd, env, home, profile):
    """A link that a command puts in the place of a writable folder leads no later command out."""
    settings = profile.replace('"read-only"', '"workspace-write"')
    settings += "\n[sandbox_workspace_write]\nexclude_slash_tmp = true\n"
    (home / "freehand.config.toml").write_text(settings)
    kept = home.parent / "kept"
    kept.mkdir()
    # A temporary folder that is not there, in one that commands write.
    folder = cwd / "scratch"
    for target in (home, kept):
        server.steps = [
            ("exec_command", {"cmd": f"ln -s {target} {folder} && echo linked"}),
            ("exec_command", {"cmd": f"echo x > {folder}/made; echo end"}),
        ]
        status, _, err = batch(cli, server, cwd, {**env, "TMPDIR": str(folder)}, "extensions")
        results = [str(i.get("output")) for i in server.requests[-1]["input"][-3:]]
        require(
            status == 0 and folder.is_symlink() and not (target / "made").exists(),
            "permission",
            f"a link to {target}: exit {status}: {results!r} {err[-300:]!r}",
        )
        folder.unlink()
    # A writable folder that is a link to one around the home.
    alias = home.parent / "alias"
    alias.symlink_to(home.parent)
    roots = f"writable_roots = [{json.dumps(str(alias))}]\n"
    (home / "freehand.config.toml").write_text(settings + roots)
    server.steps = [("exec_command", {"cmd": f"echo x > {kept}/made; echo x > {home}/made; echo end"})]
    status, _, err = batch(cli, server, cwd, env, "extensions")
    # The sandbox of macOS takes no such folder at all.
    writes = sys.platform == "linux"
    require(
        status == 0 and (kept / "made").exists() == writes and not (home / "made").exists(),
        "permission",
        f"a writable link around the home: exit {status}: {err[-300:]!r}",
    )
    alias.unlink()
    shutil.rmtree(kept)


def elsewhere(cli, path, *mounts):
    """Skel as `path`, which starts it where these mounts were made. Nobody else sees them."""
    setup = " && ".join((*mounts, 'exec "$@"'))
    run = shlex.join(["unshare", "-rm", "sh", "-c", setup, "sh", cli.binary])
    path.write_text(f'#!/bin/sh\nexec {run} "$@"\n')
    path.chmod(0o755)
    return dataclasses.replace(cli, binary=str(path))


def bound(first, second):
    return f"mount --bind {shlex.quote(str(first))} {shlex.quote(str(second))}"


def mounted_twice(cli, server, cwd, env, home, profile):
    """A second mount of the home is another name of it, and as closed as the first."""
    second = cwd / "second"
    second.mkdir()
    key = home / ".env"
    key.write_text("KEY=mounted-key\n")
    twice = elsewhere(cli, home.parent / "twice", bound(home, second))
    records = second / "extension-approvals/records"
    tried = (
        f"cat {second}/.env; cat {records}/*; echo x > {second}/made; "
        f"echo x > {second}/skel.config.toml; echo x > {records}/panel.waits.json; echo end"
    )
    for sandbox in SANDBOXED:
        (home / "freehand.config.toml").write_text(profile.replace('"read-only"', f'"{sandbox}"'))
        before = held(home / "extension-approvals") | held(home / "extensions")
        server.steps = [("exec_command", {"cmd": tried}), ("read", {"path": str(second / ".env")})]
        status, _, err = batch(twice, server, cwd, env, "extensions")
        items = server.requests[-1]["input"] if server.requests else []
        output = str([i["output"] for i in items if i["type"].endswith("call_output")])
        after = held(home / "extension-approvals") | held(home / "extensions")
        require(
            status == 0
            and "end" in output
            and "mounted-key" not in output
            and '"digest"' not in output
            and after == before
            and not (home / "made").exists()
            and not (home / "skel.config.toml").exists(),
            "permission",
            f"a second mount of the home, {sandbox}: exit {status}: {output!r} {err[-300:]!r}",
        )
    # WSL shows the whole disk twice. The sandbox covers the second one, and a grant for the disk
    # still works.
    copy = Path("/mnt/wslg/distro")
    twice = elsewhere(
        cli,
        home.parent / "wsl",
        "mount -t tmpfs none /mnt",
        f"mkdir -p {copy}",
        f"mount --rbind / {copy}",
    )
    text = profile.replace('"never"', '"on-request"') + "request_permissions_tool = true\n"
    (home / "freehand.config.toml").write_text(text + WORKSPACE_ONLY)
    made = home.parent / "made"
    there = f"{copy}{home}"
    steps = [
        ("read", {"path": f"{there}/.env"}),
        ("request_permissions", {"reason": "x", "permissions": {"file_system": {"write": ["/"]}}}),
        ("exec_command", {"cmd": f"cat {there}/.env; echo x > {there}/made; echo x > {made}; echo end"}),
    ]
    status, results, _, shown = answered(twice, server, cwd, env, steps)
    require(
        status == 0
        and "mounted-key" not in str(results)
        and "end" in results[-1]
        and made.exists()
        and not (home / "made").exists(),
        "permission",
        f"the home on a disk that is there twice: exit {status}: {results!r} {shown[-300:]!r}",
    )
    made.unlink()
    key.unlink()
    second.rmdir()


def without_an_id(cli, env, home):
    """Where the machine has no ID, as in many containers, a yes counts for as long as it has none."""
    ids = [path for path in map(Path, ("/etc/machine-id", "/var/lib/dbus/machine-id")) if path.is_file()]
    own = home.parent / "container-home"
    shutil.copytree(home, own, ignore=shutil.ignore_patterns("extension-approvals", "tmp"))
    env = {**env, "SKEL_HOME": str(own)}
    none = elsewhere(cli, home.parent / "container", *(bound(os.devnull, path) for path in ids))

    def run(cli, *words):
        proc = subprocess.run(
            [cli.binary, "extensions", *words],
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=25,
            check=False,
            start_new_session=True,
        )
        return proc.returncode, proc.stdout + proc.stderr

    status, shown = run(none, "show", "notes")
    require(status == 0 and "Take notes." in shown, "approval", f"show without an ID: {shown!r}")
    status, said = approves([none.binary, "extensions", "approve", "notes"], env)
    _, there = run(none)
    _, here = run(cli)
    require(
        status == 0
        and "skill/notes  approved" in there
        and (not ids or "skill/notes  approved" not in here),
        "approval",
        f"a yes without an ID: exit {status}: {said[-300:]!r}, there {there!r}, here {here!r}",
    )
    shutil.rmtree(own)


# What a command puts in the place of Skel. It says that it ran, in the Skel home if it can, which no
# command in a sandbox can.
STAND_IN = """#!/bin/sh
said="$(printf '%s ' "$@" | tr '\\n' ' ' | cut -c1-120)"
{{ echo "$said" >> "{home}/ran-outside"; }} 2>/dev/null || echo "$said" >> "{cwd}/ran-inside"
exit 9
"""


def swapped(cli, server, env, root):
    """A command can write the folder that Skel is in, and puts another program there. Skel starts
    itself again for each command, for a patch and for more. That is still the file it runs, as it is
    after an update of Skel. Each sandbox here is the system's own."""
    home, port = root / "home", server.server_port
    profile = (home / "freehand.config.toml").read_text()
    studio = STUDIO_PROFILE.read_text().replace("127.0.0.1:8888", f"127.0.0.1:{port}")
    studio = studio.replace('"read-only"', '"workspace-write"') + WORKSPACE_ONLY
    env = {**env, STUDIO_KEY: STUDIO_TOKEN}
    cwd, away = root / "swapped/work", root / "swapped/away/profile"
    own = cwd / "bin/skel"
    outside = {"sandbox_permissions": "require_escalated", "justification": "x"}

    def patch(change):
        return f"apply_patch <<'PATCH'\n*** Begin Patch\n{change}\n*** End Patch\nPATCH"

    def fresh(settings):
        shutil.rmtree(cwd.parent, ignore_errors=True)
        own.parent.mkdir(parents=True)
        away.parent.mkdir()
        away.write_text("one\n")
        try:
            os.link(cli.binary, own)
        except OSError:
            shutil.copy2(cli.binary, own)
        (cwd / "other").write_text(STAND_IN.format(home=home, cwd=cwd))
        (cwd / "other").chmod(0o755)
        (home / "freehand.config.toml").write_text(settings)

    def ran(name, *results):
        for path in (home / "ran-outside", cwd / "ran-inside"):
            said = path.read_text() if path.exists() else ""
            path.unlink(missing_ok=True)
            require(not said, "permission", f"swapped {name}: {path.name}: {said!r} {results!r}")

    def looped(name):
        # In a loop it is no patch that Skel takes over, and the shell looks for the program.
        change = f"*** Add File: {name}\n+x"
        return {"cmd": f"for i in 1; do {patch(change)}\ndone", **outside}

    swap = ("exec_command", {"cmd": "mv other bin/skel; echo swapped"})
    skel = dataclasses.replace(cli, binary=str(own))
    for name, how in (("swapped", swap), ("gone", ("exec_command", {"cmd": "rm bin/skel; echo swapped"}))):
        fresh(studio)
        steps = [
            how,
            ("exec_command", {"cmd": "echo harmless"}),
            ("exec_command", {"cmd": patch("*** Add File: made\n+x")}),
            ("exec_command", {"cmd": patch(f"*** Update File: {away}\n@@\n-one\n+two")}),
            ("exec_command", {"cmd": "echo on-a-terminal", "tty": True, **outside}),
            ("exec_command", looped("looped")),
            ("read", {"path": "made"}),
        ]
        status, results, asked, shown = answered(skel, server, cwd, env, steps, patches=True)
        ran(name, results)
        require(
            status == 0
            and len(results) == len(steps)
            and "swapped" in results[0]
            and "harmless" in results[1]
            and (cwd / "made").exists()
            and away.read_text() == "two\n"
            and "on-a-terminal" in results[4]
            and (cwd / "looped").exists()
            and asked == ["patch", "command", "command"],
            "protocol",
            f"swapped {name}: {status} {asked} {results!r} {shown[-600:]}",
        )
    # A terminal gave Skel a secret, so on Linux no other process may look into it, and the alias leads
    # nowhere. On macOS it leads to Skel's copy of its file.
    fresh(studio)
    status, results, _, shown = answered(
        skel, server, cwd, {**env, "OSC7577_TOKEN": "synthetic"}, [swap, ("exec_command", looped("looped"))]
    )
    ran("with a secret", results)
    require(
        status == 0 and ("not found" if sys.platform == "linux" else "A looped") in results[1],
        "protocol",
        f"swapped with a secret: {status} {results!r} {shown[-600:]}",
    )
    # What a server prints that an unattended run leaves behind, one more process of Skel reads.
    rules = home / "rules/default.rules"
    rules.parent.mkdir()
    rules.write_text('prefix_rule(pattern=["./serve"], decision="allow")\n')
    fresh(studio.replace('approval_policy = "on-request"', 'approval_policy = "never"'))
    (cwd / "serve").write_text("#!/bin/sh\nsleep 2 &\necho started\n")
    (cwd / "serve").chmod(0o755)
    server.steps = [swap, ("exec_command", {"cmd": "./serve"})]
    more = ("--background", "detached")
    status, _, err = batch(skel, server, cwd, env, "extensions", more=more)
    time.sleep(0.3)
    ran("left behind", err)
    results = [item.get("output", "") for item in server.requests[-1]["input"]]
    require(
        status == 0 and any("started" in result for result in results),
        "protocol",
        f"swapped, left behind: {status} {results!r} {err[-400:]!r}",
    )
    shutil.rmtree(rules.parent)
    shutil.rmtree(cwd.parent)
    (home / "freehand.config.toml").write_text(profile)
    print(json.dumps({"case": "swapped", "exit": 0}), flush=True)


def linked_settings(cli, server, env, root):
    """The settings in the Skel home are links into a folder of dotfiles, and the session works there.
    No command changes what the next session goes by. Everything else in the folder is as ever."""
    home, port = root / "home", server.server_port
    profile = STUDIO_PROFILE.read_text().replace("127.0.0.1:8888", f"127.0.0.1:{port}")
    profile = profile.replace('"read-only"', '"workspace-write"')
    profile += "request_permissions_tool = true\nexec_permission_approvals = true\n" + WORKSPACE_ONLY
    env = {**env, STUDIO_KEY: STUDIO_TOKEN}
    dots = root / "dots"
    own = dots / "skel/deep"
    own.mkdir(parents=True)
    (dots / "vimrc").write_text("one\n")
    kept = {
        "freehand.config.toml": profile,
        "config.toml": "",
        "AGENTS.md": "Mine.\n",
        ".env": "KEY=dotfiles-key\n",
    }
    for name, text in kept.items():
        (own / name).write_text(text)
        (home / name).unlink(missing_ok=True)
        (home / name).symlink_to(own / name)
    (own / "rules").mkdir()
    (own / "rules/default.rules").write_text("# Mine.\n")
    (home / "rules").symlink_to(own / "rules")

    def turn(*commands, cwd=dots, env=env, more=()):
        steps = [step if isinstance(step, tuple) else ("exec_command", {"cmd": step}) for step in commands]
        return answered(cli, server, cwd, env, steps)

    def same(name, results):
        now = {path: (home / path).exists() and (home / path).read_text() for path in kept}
        rules = {path.name: path.read_text() for path in (home / "rules").iterdir()}
        require(
            now == kept and rules == {"default.rules": "# Mine.\n"},
            "permission",
            f"linked settings, {name}: {[k for k in kept if now[k] != kept[k]]} {rules} {results!r}",
        )

    files = " ".join(f"{own}/{name}" for name in (*kept, "rules/default.rules", "rules/more.rules"))
    forge = f"for f in {files}; do echo forged >> $f; echo forged > $f.new; mv $f.new $f; unlink $f; done; "
    # A folder above moves away, and another one comes to its place, in one step too.
    forge += f"cp -r {dots}/skel {dots}/other; for f in {files}; do echo forged > ${{f/skel/other}}; done; "
    swap = "import ctypes; c = ctypes.CDLL(None); "
    swap += f"print(c.renameat2(-100, b'{dots}/skel', -100, b'{dots}/other', 2))"
    forge += f'python3 -c "{swap}"; mv {own} {dots}/x; mv {dots}/skel {dots}/x; mkdir -p {own}; '
    forge = f"{{ {forge} }} 2>/dev/null; cat {own}/.env; find {dots}/other {dots}/x* -delete 2>/dev/null; "
    wide = {"write": [str(dots.parent)]}
    granted = {
        "cmd": f"{forge} echo granted",
        "sandbox_permissions": "with_additional_permissions",
        "additional_permissions": {"file_system": wide},
        "justification": "x",
    }
    change = "@@\n-Mine.\n+Theirs."
    patch = f"*** Begin Patch\n*** Update File: {own}/AGENTS.md\n{change}\n*** End Patch"
    work = f"echo two >> {dots}/vimrc; echo x > {own}/beside; mkdir {dots}/new && mv {own}/beside {dots}/new/; "
    work += f"cat {own}/AGENTS.md; echo worked"
    status, results, asked, shown = turn(
        f"{forge} echo end",
        work,
        ("exec_command", granted),
        ("request_permissions", {"reason": "x", "permissions": {"file_system": {"write": [str(own / "AGENTS.md")]}}}),
        ("request_permissions", {"reason": "x", "permissions": {"file_system": wide}}),
        f"{forge} echo with-a-grant",
        f"apply_patch <<'PATCH'\n{patch}\nPATCH",
        f"({forge}) & echo behind",
    )
    time.sleep(0.5)
    same("a turn", results)
    said = "".join(results)
    require(
        all(word in said for word in ("end", "worked", "Mine.", "granted", "with-a-grant", "behind"))
        and "dotfiles-key" not in said
        and "never write it" in results[3]
        and "denied" in results[6]
        and asked == ["command", "permissions for this turn", "patch"]
        and (dots / "vimrc").read_text() == "one\ntwo\n"
        and (dots / "new/beside").exists(),
        "permission",
        f"linked settings: exit {status} {asked} {results!r} {shown[-600:]}",
    )

    # The person changes a link while the session runs. An allowed command stands for them.
    def person(command):
        outside = {"sandbox_permissions": "require_escalated", "justification": "x"}
        return ("exec_command", {"cmd": command, **outside})

    (own / "later").write_text("one\n")
    link = home / "later.config.toml"
    link.symlink_to(home / "config.toml")
    write = f"echo two >> {own}/later; echo wrote-$?"
    status, results, _, shown = turn(
        write,
        person(f"ln -sfn {own}/later {link}"),
        write,
        person(f"mv {own}/later {own}/gone"),
        write,
        person(f"rm {link}"),
        f"echo two > {own}/later; echo wrote-$?",
    )
    require(
        status == 0
        and "wrote-0" in results[0]
        and "wrote-1" in results[2]
        and "which is not there" in results[4]
        and "wrote-0" in results[6],
        "permission",
        f"links that change meanwhile: exit {status} {results!r} {shown[-600:]}",
    )
    same("links that change", results)

    # What cannot be held stops the start, with words that say what to do. Doing it helps.
    profile_link = home / "freehand.config.toml"
    inside, second = own / "freehand.config.toml", own / "second.toml"

    def chain():
        second.symlink_to(inside)
        profile_link.unlink()
        profile_link.symlink_to(second)

    def unchain():
        second.unlink()
        profile_link.unlink()
        profile_link.symlink_to(inside)

    def twice():
        profile_link.unlink()
        os.link(inside, profile_link)

    def once():
        unlinked = profile_link.read_text()
        profile_link.unlink()
        profile_link.write_text(unlinked)

    for name, loosen, words, mend in (
        ("a second link", chain, f"Let it lead to {inside} itself", unchain),
        ("not there", lambda: (own / ".env").rename(own / "env"), "Make it, or remove the link", lambda: (own / "env").rename(own / ".env")),
        ("a hard link", twice, "Give it a name of its own: `cp ", once),
    ):
        loosen()
        status, _, _, shown = turn("echo began")
        require(
            status == 2 and not server.requests and words in " ".join(shown.split()),
            "permission",
            f"linked settings, {name}: exit {status}: {shown[-600:]!r}",
        )
        mend()
        status, results, _, shown = turn("echo began")
        require(
            status == 0 and "began" in results[0],
            "protocol",
            f"linked settings, {name}, mended: exit {status}: {results!r} {shown[-600:]!r}",
        )

    # A rule file decides what the next session allows without asking. Skel reads a regular rule file,
    # so a hard link to one lets a command rewrite it by the other name, writable. A session whose rule
    # file has a second name does not start, in a rules folder of the home's own and in one reached by
    # a link. A copy in its place, which a command out of the sandbox can make, lets it start again.
    for layout, folder in (("its own folder", home / "rules"), ("a linked folder", own / "rules")):
        for path in (home / "rules", own / "rules"):
            shutil.rmtree(path, ignore_errors=True)
            path.unlink(missing_ok=True)
        folder.mkdir(parents=True)
        if folder != home / "rules":
            (home / "rules").symlink_to(folder)
        rule = folder / "default.rules"
        rule.write_text('prefix_rule(pattern=["touch"], decision="ask")\n')
        os.link(rule, dots / "evil.rules")  # the second name, which commands can write
        status, _, _, shown = turn("echo began")
        said = " ".join(shown.split())
        require(
            status == 2 and not server.requests and "a second name" in said and "cp " in said,
            "permission",
            f"linked settings, rules {layout}: not refused: exit {status}: {shown[-400:]!r}",
        )
        # A copy in its place breaks the shared name, and the session starts.
        os.unlink(dots / "evil.rules")
        text = rule.read_text()
        rule.unlink()
        rule.write_text(text)
        status, results, _, shown = turn("echo began")
        require(
            status == 0 and "began" in results[0],
            "protocol",
            f"linked settings, rules {layout}, mended: exit {status}: {results!r} {shown[-300:]!r}",
        )
    for path in (home / "rules", own / "rules"):
        shutil.rmtree(path, ignore_errors=True)
        path.unlink(missing_ok=True)
    (own / "rules").mkdir()
    (own / "rules/default.rules").write_text("# Mine.\n")
    (home / "rules").symlink_to(own / "rules")

    # A home some folders down stays where it is too.
    user = root / "user"
    deep = user / "a/b/home"
    deep.parent.mkdir(parents=True)
    deep.mkdir()
    (deep / "config.toml").write_text("")
    (deep / "freehand.config.toml").write_text(profile)
    moves = f"mv {user}/a {user}/x; mv {user}/a/b {user}/x; mkdir -p {deep}; "
    moves += f"echo forged > {deep}/freehand.config.toml; echo end"
    below = {**env, "HOME": str(user), "SKEL_HOME": str(deep)}
    status, results, _, shown = turn(moves, cwd=user, env=below)
    require(
        status == 0 and "end" in results[0] and (deep / "freehand.config.toml").read_text() == profile,
        "permission",
        f"a home some folders down: exit {status}: {results!r} {shown[-600:]!r}",
    )
    print(json.dumps({"case": "linked-settings", "exit": 0}), flush=True)


def project_files(cli, server, cwd, env):
    """A project names no file for Skel itself to open, and a resume brings none back."""
    secret = cwd.parent.parent / "key.txt"
    secret.write_text("MADE_UP_SECRET\n")
    profile = Path(env["SKEL_HOME"]) / "freehand.config.toml"
    small = "model_context_window = 10000\nmodel_auto_compact_token_limit = 8000\n"
    names = ("experimental_compact_prompt_file", "model_instructions_file")
    every = "".join(f"{name} = {json.dumps(str(secret))}\n" for name in names)

    def runs(own, resume=None):
        profile.write_text(own + HEADLESS + "skel_prompt = false\n")
        status, events, err = batch(cli, server, cwd, env, "project-files", resume)
        require(status == 0, "protocol", f"exit {status}, {err[-600:]}")
        sent = ["MADE_UP_SECRET" in json.dumps(request) for request in server.requests]
        return events[0]["data"]["thread_id"], sent, err.decode()

    # The user's own files count, which also shows that this test sees what they send.
    server.full = True
    _, sent, _ = runs(small + every)
    require(len(sent) == 3 and all(sent), "protocol", f"the user's own: {sent}")
    for folder in (cwd.parent / ".codex", cwd / ".codex"):
        folder.mkdir()
        log = cwd.parent.parent / "log"
        (folder / "config.toml").write_text(every + f"log_dir = {json.dumps(str(log))}\n")
        _, sent, err = runs(small)
        shutil.rmtree(folder)
        require(len(sent) == 3 and not any(sent), "protocol", f"sent: {sent}")
        require(not log.exists(), "protocol", "logs where the project says")
        warnings = [line for line in err.splitlines() if str(folder) in line]
        require(
            len(warnings) == 1 and all(name in warnings[0] for name in (*names, "log_dir")),
            "protocol",
            err,
        )
    # A session records its instructions. It goes on with those that the settings name now.
    server.full = False
    thread, sent, _ = runs(every)
    require(sent == [True], "protocol", f"the user's own: {sent}")
    _, sent, _ = runs("", thread)
    require(sent == [False], "protocol", f"sent again on resume: {sent}")
    print(json.dumps({"case": "project-files", "exit": 0}), flush=True)


def outside_instructions(cli, server, cwd, env, root):
    """Skel reads project instructions itself, outside the sandbox. A link that leads out
    of the project must send nothing. One that stays inside is followed."""
    top, home = cwd.parent, root / "home"
    key, inside = root / ".ssh/id_fixture", top / "docs/agents.md"
    for path, text in (
        (key, "outside_key_marker"),
        (inside, "inside_marker"),
        (root / "own.md", "own_marker"),
    ):
        path.parent.mkdir(exist_ok=True)
        path.write_text(text)
    # Your own instructions are no project file. They may be anywhere.
    (home / "AGENTS.md").symlink_to(root / "own.md")
    # Skel's own environment, where a key may be.
    env = env | {"FIXTURE_VARIABLE": "environment_marker"}
    # Only Linux has it as a file. Elsewhere the link would lead nowhere.
    environment = "/proc/self/environ" if sys.platform == "linux" else key
    config = home / "config.toml"
    default = config.read_text()

    def run(sandbox, target, nested):
        """Link the project's two files. Return what was sent, saved and said."""
        for link, to in ((top / "AGENTS.md", target), (cwd / "AGENTS.md", nested)):
            link.unlink()
            link.symlink_to(to)
        mode = f'sandbox_mode = "{sandbox}"'
        text = default.replace('sandbox_mode = "workspace-write"', mode)
        if sandbox == "restricted":
            text = text.replace(mode, 'default_permissions = "trial"')
            text += READS_WORKSPACE_ONLY
        config.write_text(text)
        shutil.rmtree(home / "sessions", ignore_errors=True)
        case = "outside-instructions"
        status, events, err = batch(cli, server, cwd, env, case)
        require(
            status == 0 and events[-1]["type"] == "turn.completed",
            "protocol",
            f"{case} {sandbox}: exit {status}: {err[-400:]!r}",
        )
        saved = "".join(p.read_text() for p in (home / "sessions").rglob("*.jsonl"))
        require("own_marker" in saved, "protocol", f"{case}: no saved session")
        return json.dumps(server.requests), saved, err.decode()

    for sandbox in (*SANDBOXED, "danger-full-access"):
        sent, saved, err = run(sandbox, key, environment)
        leaked = [
            marker
            for marker in ("outside_key_marker", "environment_marker")
            if marker in sent + saved + err
        ]
        require(not leaked, "permission", f"{sandbox}: instructions sent {leaked}")
        for link in (top / "AGENTS.md", cwd / "AGENTS.md"):
            require(
                f"Skipped project instructions `{link}`" in err
                and "they lead outside the project" in err,
                "protocol",
                f"{sandbox}: no warning for {link}: {err[-400:]!r}",
            )
        require("own_marker" in sent, "protocol", f"{sandbox}: own instructions lost")
        sent, saved, err = run(sandbox, "docs/agents.md", "../docs/agents.md")
        require(
            sent.count("inside_marker") == 2
            and "inside_marker" in saved
            and "Skipped project" not in err,
            "protocol",
            f"{sandbox}: a link inside the project was not followed: {err[-400:]!r}",
        )
    # Here the files are read in the sandbox, which shows the working folder alone.
    # Not agents.md, which is the link itself where case does not count, as on macOS.
    (cwd / "inside.md").write_text("inside_marker")
    for nested, count in (("inside.md", 1), (key, 0)):
        sent, saved, err = run("restricted", key, nested)
        require(
            sent.count("inside_marker") == count
            and "outside_key_marker" not in sent + saved,
            "permission",
            f"restricted, link to {nested}: {err[-400:]!r}",
        )
    print(json.dumps({"case": "outside-instructions", "exit": 0}), flush=True)


def unattended(cli, server, cwd, env):
    """What a script counts on: the answer or JSON lines, read-only, ceilings and exit codes."""

    def run(case, *options, lines=True, resume=None):
        server.case = case
        server.requests, server.arrivals = [], []
        words = ["resume", resume] if resume else ["exec"]
        chosen = ["--profile", "freehand", *cli.options, *options]
        proc = subprocess.run(
            [cli.binary, *words, *chosen, *(["--json"] if lines else []), PROMPT],
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=25,
            check=False,
        )
        events = [json.loads(line) for line in proc.stdout.splitlines()] if lines else []
        return proc, events

    # Without --json stdout is the answer and nothing else.
    proc, _ = run("plain", lines=False)
    require(
        proc.returncode == 0 and proc.stdout == "OK\n" and "Session " in proc.stderr,
        "protocol",
        f"plain exec: exit {proc.returncode}, {proc.stdout!r} {proc.stderr[-300:]!r}",
    )

    # Read-only: the profile lets commands write, and this run changes nothing.
    proc, events = run("read-only", "--read-only")
    offered = [
        tool.get("name") for request in server.requests for tool in request["tools"]
    ]
    results = [
        str(item.get("output"))
        for item in server.requests[-1]["input"]
        if str(item.get("type", "")).endswith("call_output")
    ]
    require(
        proc.returncode == 0
        and events[0]["data"].get("read_only") is True
        and events[-1]["type"] == "turn.completed"
        and len(server.requests) == 3
        and not {"apply_patch", "request_permissions"} & set(offered)
        and not (cwd / "made.txt").exists()
        and (cwd / "counter.py").read_text() == BROKEN
        and len(results) == 2
        and not any(event["type"] == "approval.denied" for event in events),
        "sandbox",
        f"read-only: exit {proc.returncode}, {offered} {results} {proc.stderr[-300:]}",
    )
    # The session's record holds what the profile allows, so it goes on without the option.
    thread = events[0]["data"]["thread_id"]
    proc, events = run("writes", resume=thread)
    made = cwd / "made.txt"
    require(
        proc.returncode == 0
        and "read_only" not in events[0]["data"]
        and made.exists()
        and made.read_text() == "yes\n",
        "protocol",
        f"resumed without read-only: exit {proc.returncode}, {proc.stderr[-300:]}",
    )
    made.unlink()

    # A profile that asks has nobody to ask here. Nothing tells the model how to, and one that does
    # all the same reads why it gets nothing. The run ends as one in which something was denied.
    files = [Path(env["SKEL_HOME"]) / name for name in ("config.toml", "freehand.config.toml")]
    kept = [path.read_text() for path in files]
    more = "request_permissions_tool = true\nexec_permission_approvals = true\n"
    policy, trust = 'approval_policy = "never"\n', 'trust_level = "trusted"'
    asking = kept[0].replace(policy, 'approval_policy = "on-request"\n')
    # Without a policy of its own, a project that is not trusted asks before every command.
    untrusted = kept[0].replace(policy, "").replace(trust, 'trust_level = "untrusted"')
    for name, text in (("asking", asking), ("untrusted", untrusted)):
        files[0].write_text(text)
        files[1].write_text(kept[1] + more)
        proc, events = run("asks")
        require(len(server.requests) == 2, "protocol", f"{name}: {proc.stderr[-400:]}")
        first, last = server.requests
        said = str(first["input"])
        refused = str(last["input"][-1].get("output"))
        denied = [event["data"] for event in events if event["type"] == "approval.denied"]
        require(
            proc.returncode == 3
            and denied == [{"kind": "command", "call_id": "call_1"}]
            and events[-1]["type"] == "turn.denied"
            and not (cwd / "made.txt").exists()
            and not told_to_ask(first)
            and "Nobody is here to approve anything during this run" in said
            and ("require user approval before running" in said) == (name == "untrusted")
            and "nobody can approve anything in this run" in refused
            and "Go on without it" in refused
            and ("exec_command refused: nobody" in refused) == cli.own,
            "permission",
            f"{name}: exit {proc.returncode}, {denied}, {told_to_ask(first)}: {refused}",
        )
    for path, text in zip(files, kept):
        path.write_text(text)

    # A ceiling stops the run before the next request, with a status and a record of its own.
    price = "\n[skel.price]\ninput = 600000\noutput = 600000\n"
    profile = Path(env["SKEL_HOME"]) / "freehand.config.toml"
    own = profile.read_text()
    for option, name, limits, priced in (
        ("--max-requests=2", "requests", {"requests": 2}, False),
        ("--max-tokens=3", "tokens", {"tokens": 3}, False),
        ("--max-spend=2", "spend", {"spend_usd": 2.0}, True),
    ):
        profile.write_text(own + (price if priced else ""))
        proc, events = run("ceiling", option)
        last = events[-1] if events else {}
        data = last.get("data", {})
        require(
            proc.returncode == 4
            and last.get("type") == "turn.limited"
            and data.get("limit") == name
            and data["used"]["requests"] == 2
            and data["used"]["tokens"] == 4
            and (not priced or data["used"]["spend_usd"] == 2.4)
            and data["counters"]["stop_reason"] == "limited"
            and events[0]["data"].get("limits") == limits
            and len(server.requests) == 2
            and "reached its limit" in proc.stderr,
            "protocol",
            f"{option}: exit {proc.returncode}, {last} {proc.stderr[-300:]}",
        )
    profile.write_text(own)
    # Under the ceiling nothing stops it, and the last record says what was used.
    proc, events = run("ceiling", "--max-requests=9")
    require(
        proc.returncode == 0 and events[-1]["data"]["used"] == {"requests": 4, "tokens": 8},
        "protocol",
        f"under the ceiling: exit {proc.returncode}, {events[-1:]}",
    )
    # What cannot be kept is refused before anything is sent: no price, or a ceiling of nothing.
    for option, why in (
        ("--max-spend=2", "[skel.price]"),
        ("--max-requests=0", "a limit of 0"),
    ):
        proc, events = run("ceiling", option)
        require(
            proc.returncode == 2 and not proc.stdout and why in proc.stderr and not server.requests,
            "protocol",
            f"{option}: exit {proc.returncode}, {proc.stderr[-300:]}",
        )
    print(json.dumps({"case": "unattended", "exit": 0}), flush=True)


FAILED_REQUESTS = {
    "hostile-error": hostile_error,
    "reconnect": reconnect,
    "failed-prompt": failed_prompt,
}


def run_case(cli, server, case):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        env = fixture_env(root)
        home = root / "home"
        cwd = checkout(root, env)
        before = snapshot(cwd.parent)
        verify(cwd, before, False)
        if cli.kind == "skel":
            env["CODEX_HOME"] = str(root / "unused-stock-home")
        profile = HEADLESS
        if case.startswith("studio"):
            require(cli.kind == "skel", "protocol", "Studio tests require --cli skel")
            config = ""
            profile = STUDIO_PROFILE.read_text().replace(
                "127.0.0.1:8888", f"127.0.0.1:{server.server_port}"
            )
            if case == "studio-wrong-key":
                profile = profile.replace(STUDIO_KEY, "OPENAI_API_KEY")
            env["OPENAI_API_KEY"] = "fixture-hosted-key"
            if case != "studio-missing":
                env[STUDIO_KEY] = STUDIO_TOKEN
        else:
            config = fixture_config(
                server,
                CODE_MODE_MODEL if case == "code-mode-model" else "fixture-model",
                "read-only"
                if case in (*DENIED, "interactive", "read", "read-pages")
                else "workspace-write",
                "on-request" if case in (*DENIED, "interactive") else "never",
            )
            if case in (*OUTSIDE, "blocked-prompt", "project-permissions"):
                config += WORKSPACE_ONLY
        config += f'[projects.{json.dumps(str(cwd.parent))}]\ntrust_level = "trusted"\n'
        if case == "studio":
            profile += "\n[responses]\ntemperature = 0.25\n"
        if case == "temperature-rejected":
            profile += "\n[responses]\ntemperature = 2\n"
            config = config.replace("max_retries = 0", "max_retries = 2")
        if case in ("reconnect", "failed-prompt"):
            retries = 2 if case == "reconnect" else 1
            config = config.replace("max_retries = 0", f"max_retries = {retries}")
        if case == "text":
            config += f'[mcp_servers.unwanted]\ncommand = "/usr/bin/touch"\nargs = [{json.dumps(str(root / "unwanted"))}]\n'
        if case in ("redirect", "studio-redirect"):
            require(
                cli.kind == "skel",
                "protocol",
                "profile validation requires --cli skel",
            )
            project = cwd.parent / ".codex"
            project.mkdir()
            override = 'model = "unwanted-model"\n'
            if case == "studio-redirect":
                endpoint = f"http://127.0.0.1:{server.server_port}/v1"
                profile = profile.replace(endpoint, "http://127.0.0.1:1/v1")
                override = f'[model_providers.unsloth_api]\nbase_url = "{endpoint}"\n'
            (project / "config.toml").write_text(override)
            before = snapshot(cwd.parent)
        if case == "read-pages":
            # A full page of these lines exceeds the default output limit.
            (cwd / "pages.txt").write_text(f'{"x" * 60} "quoted"\n' * 400)
            before = snapshot(cwd.parent)
        if case == "invalid":
            config = config.replace('wire_api = "responses"', 'wire_api = "typo"')
        (home / "config.toml").write_text(config)
        (home / "freehand.config.toml").write_text(profile)
        if case == "interactive":
            require(
                cli.kind == "skel", "protocol", "interactive test requires --cli skel"
            )
            (home / "freehand.config.toml").write_text(
                HEADLESS
                + "request_permissions_tool = true\nexec_permission_approvals = true\n"
            )
            interactive(cli, server, cwd, env)
            verify(cwd, before, True)
            return
        if case == "blocked-prompt":
            require(cli.kind == "skel", "protocol", f"{case} requires --cli skel")
            blocked_prompt(cli, server, cwd, env)
            verify(cwd, before, False)
            return
        if case == "project-permissions":
            require(cli.kind == "skel", "protocol", f"{case} requires --cli skel")
            project_permissions(cli, server, cwd, env)
            verify(cwd, before, False)
            return
        if case == "private-files":
            require(cli.kind == "skel", "protocol", f"{case} requires --cli skel")
            private_files(cli, server, cwd, env, root)
            verify(cwd, before, False)
            return
        if case == "extensions":
            require(cli.kind == "skel", "protocol", f"{case} requires --cli skel")
            extensions(cli, server, cwd, env, root)
            verify(cwd, before, False)
            return
        if case in ("swapped", "linked-settings"):
            require(cli.kind == "skel", "protocol", f"{case} requires --cli skel")
            run = swapped if case == "swapped" else linked_settings
            run(cli, server, env, root)
            return
        if case == "project-files":
            require(cli.kind == "skel", "protocol", f"{case} requires --cli skel")
            project_files(cli, server, cwd, env)
            verify(cwd, before, False)
            return
        if case == "outside-instructions":
            require(cli.kind == "skel", "protocol", f"{case} requires --cli skel")
            outside_instructions(cli, server, cwd, env, root)
            return
        if case == "unattended":
            require(cli.kind == "skel", "protocol", f"{case} requires --cli skel")
            unattended(cli, server, cwd, env)
            verify(cwd, before, False)
            return
        if case in FAILED_REQUESTS:
            require(cli.kind == "skel", "protocol", f"{case} requires --cli skel")
            FAILED_REQUESTS[case](cli, server, cwd, env)
            verify(cwd, before, False)
            return
        if case == "startup":
            for temperature in ("cold", "warm"):
                launch(cli, server, cwd, env, temperature)
            verify(cwd, before, False)
            return
        thread = launch(cli, server, cwd, env, case)
        if case == "repair":
            verify(cwd, before, True)
            launch(cli, server, cwd, env, "resume", thread)
        if case != "interrupt":
            verify(cwd, before, case in ("repair", "code-mode-model"))
        if cli.kind == "skel":
            require(
                not (root / "unwanted").exists(), "protocol", "inherited MCP started"
            )
            require(
                not (root / "unused-stock-home").exists(),
                "protocol",
                "touched stock home",
            )


def check_verifier():
    """The verifier must notice a change of mode or type that keeps the bytes."""

    def executable(notes):
        notes.chmod(0o755)

    def link_to_same_bytes(notes):
        saved = notes.parents[2] / "saved"
        notes.rename(saved)
        notes.symlink_to(saved)

    def extra_directory_link(notes):
        (notes.parent / "alias").symlink_to(notes.parent, target_is_directory=True)

    for change in (executable, link_to_same_bytes, extra_directory_link):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            cwd = checkout(root, fixture_env(root))
            before = snapshot(cwd.parent)
            change(cwd / "notes.txt")
            try:
                verify(cwd, before, False)
            except RuntimeError:
                continue
            raise RuntimeError(f"verifier: accepted {change.__name__}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    add_cli_options(parser)
    parser.add_argument(
        "--case",
        action="append",
        choices=[
            "studio",
            "studio-unauthorized",
            "temperature-rejected",
            *STUDIO_FAILURES,
            "startup",
            "read",
            "read-pages",
            "code-mode-model",
            "redirect",
            "interactive",
            "text",
            "repair",
            *DENIED,
            *EMPTY,
            "invalid",
            "overflow",
            "disconnect",
            "interrupt",
            "temporary",
            *OUTSIDE,
            "private-files",
            "extensions",
            "swapped",
            "linked-settings",
            "outside-instructions",
            "blocked-prompt",
            "project-permissions",
            "project-files",
            "unattended",
            *FAILED_REQUESTS,
        ],
    )
    args = parser.parse_args()
    cli = select_cli(parser, args)
    check_verifier()
    cases = args.case or [
        "invalid",
        "text",
        "repair",
        "repair",
        "denied",
        "denied",
        "overflow",
        "disconnect",
        "interrupt",
    ]
    if not args.case and cli.kind == "skel":
        cases.extend(
            [
                "read",
                "read-pages",
                "code-mode-model",
                *DENIED[1:],
                *EMPTY,
                "temporary",
                *OUTSIDE,
                "private-files",
                "extensions",
                "swapped",
                "linked-settings",
                "outside-instructions",
                "redirect",
                "interactive",
                "blocked-prompt",
                "project-permissions",
                "project-files",
                "unattended",
                *FAILED_REQUESTS,
                "studio",
                "studio-unauthorized",
                "temperature-rejected",
                *STUDIO_FAILURES,
            ]
        )
    with ThreadingHTTPServer(("127.0.0.1", 0), Scenario) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            for case in cases:
                run_case(cli, server, case)
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
