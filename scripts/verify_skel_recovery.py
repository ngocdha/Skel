"""Qualify local compaction, context recovery and restart without a live model."""

import argparse
import json
import os
import pty
import signal
import ssl
import subprocess
import tempfile
from pathlib import Path

from probe_agent_profile import Cli, encode, fixture_config, fixture_env
from verify_agent_routes import listener
from verify_skel import (
    BROKEN,
    PATCH,
    PROMPT,
    check_stopped,
    checkout,
    require,
    snapshot,
    verify,
    wait_for_child,
    wait_for_terminal,
)
from verify_skel_chat import (
    DONE,
    HOST,
    TOKEN,
    ChatFixture,
    fixture_tls,
    frame,
    hosted_config,
)

TASK = "Investigate the broken counter. Keep my unrelated changes."
LATE = "Do not fix the counter yet. Show the diff and the failing check."
SUMMARY = "Investigation in progress."
MARKER = "# inspected once"
PREPARE = [("prepare", f"printf '{MARKER}\\n' >> counter.py")]
EVIDENCE = [("diff", "git diff -- counter.py"), ("test", "python3 -B test_counter.py")]
INTERRUPT = [
    *PREPARE,
    ("sleep", "sleep 45 & echo $! > grandchild.pid; echo $$ > child.pid; wait"),
    ("after", "printf 'unexpected write' >> counter.py"),
]
WINDOW = """model_context_window = 16384
model_auto_compact_token_limit = 12288
model_auto_compact_token_limit_scope = "total"
model_post_turn_compact_threshold_percent = 0
"""
# A failed patch is returned to the model. Its final text can still complete
# the turn. Independently verify both the tool result and the worktree.
APPROVALS = {
    "approve": 0,
    "deny": 3,
    "cancel": 130,
    "batch-deny": 3,
    "stale": 0,
    "symlink": 0,
}
EDITED = BROKEN.replace("n - 1", "n - 2")
# The fallback model reserves 5% of this window. Chat estimates four bytes
# per token over the entire JSON request, including the catalog.
CHAT_LIMIT = (16384 * 95 // 100) * 4
CASES = (
    "threshold",
    "overflow",
    "repeated",
    "summary-overflow",
    "invalid-summary",
    "interrupt",
    *APPROVALS,
)


def output(chat, index, text, calls=(), tokens=100):
    """Emit equivalent native steps, including a message alongside the tool group."""
    functions = [
        {
            "id": key,
            "type": "function",
            "function": {
                "name": "exec_command",
                "arguments": encode(
                    {"cmd": cmd, "login": False, "yield_time_ms": 30000}
                ).decode(),
            },
        }
        for key, cmd in calls
    ]
    if chat:
        delta = {"content": text}
        if functions:
            delta["tool_calls"] = [dict(f, index=i) for i, f in enumerate(functions)]
        return (
            frame(delta, "tool_calls" if functions else "stop")
            + b"data: "
            + encode(
                {
                    "choices": [],
                    "usage": {
                        "prompt_tokens": tokens,
                        "completion_tokens": 1,
                        "total_tokens": tokens + 1,
                    },
                }
            )
            + b"\n\n"
            + DONE
        )
    rid = f"resp_{index}"
    items = (
        [
            {
                "type": "message",
                "id": f"msg_{index}",
                "role": "assistant",
                "content": [{"type": "output_text", "text": text}],
            }
        ]
        if text
        else []
    )
    items += [
        {
            "type": "function_call",
            "id": "fc_" + f["id"],
            "call_id": f["id"],
            **f["function"],
        }
        for f in functions
    ]
    events = [
        {"type": "response.created", "response": {"id": rid}},
        *({"type": "response.output_item.done", "item": item} for item in items),
        {
            "type": "response.completed",
            "response": {
                "id": rid,
                "usage": {
                    "input_tokens": tokens,
                    "output_tokens": 1,
                    "total_tokens": tokens + 1,
                },
            },
        },
    ]
    return b"".join(b"data: " + encode(event) + b"\n\n" for event in events)


class RecoveryFixture(ChatFixture):
    def do_POST(self):
        server = self.server
        expected = "/v1/chat/completions" if server.chat else "/v1/responses"
        if (
            self.path != expected
            or isinstance(self.connection, ssl.SSLSocket) != server.hosted
            or self.headers.get_all("Authorization", [])
            != ([f"Bearer {TOKEN}"] if server.hosted else [])
        ):
            self.send_error(403)
            return
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server.requests.append(request)
        index = len(server.requests)
        case = server.case
        status = 200
        if case in APPROVALS:
            payload = (
                output(server.chat, index, "Fixing.", [("patch", PATCH)])
                if index == 1
                else output(server.chat, index, "OK")
            )
        elif case == "interrupt":
            payload = (
                output(server.chat, index, "Starting.", INTERRUPT)
                if index == 1
                else output(server.chat, index, "OK")
            )
        elif index == 1:
            payload = output(server.chat, index, "Preparing.", PREPARE)
        elif case == "estimate" and index == 2:
            # The next generation must be stopped before it reaches the
            # listener. Compaction has room because it omits the catalog.
            fill = CHAT_LIMIT - len(encode(request)) + 256
            payload = output(True, index, "Earlier observation." + "x" * fill)
        elif case == "estimate":
            payload = output(True, index, "OK" if request.get("tools") else SUMMARY)
        elif index == 2:
            payload = output(
                server.chat, index, "Ready." + " Earlier observation." * 300
            )
        elif index == 3:
            payload = output(
                server.chat,
                index,
                "Checking.",
                EVIDENCE,
                12500 if case == "threshold" else 100,
            )
        elif (
            (index == 4 and case != "threshold")
            or (index == 5 and case == "summary-overflow")
            or (index == 6 and case == "repeated")
        ):
            status = 400
            payload = encode(
                {
                    "error": {
                        "code": "context_length_exceeded",
                        "message": "Context window exceeded",
                    }
                }
            )
        elif not request.get("tools"):
            if case == "invalid-summary":
                payload = output(server.chat, index, "", PREPARE)
            else:
                payload = output(server.chat, index, SUMMARY)
        else:
            payload = output(server.chat, index, "OK")
        self.send_response(status)
        self.send_header(
            "Content-Type", "text/event-stream" if status == 200 else "application/json"
        )
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def configure(server, root):
    env = fixture_env(root)
    cwd = checkout(root, env)
    policy = (
        ("read-only", "on-request")
        if server.case in APPROVALS
        else ("workspace-write", "never")
    )
    config = WINDOW + fixture_config(server, "fixture-model", *policy)
    if server.chat:
        config = config.replace('"responses"', '"chat"')
    if server.hosted:
        config = hosted_config(server, config, env)
    home = root / "home"
    (home / "config.toml").write_text(config)
    (home / "freehand.config.toml").write_text("")
    return env, cwd


def evidence(request, chat, *, compacted=False):
    items = request["messages" if chat else "input"]
    results = results_for(request)
    if chat:
        group = [i for i in items if i.get("tool_calls") or i.get("role") == "tool"]
        calls = [c["id"] for i in group for c in i.get("tool_calls", [])]
        require(
            len(group) >= 3 and group[-3].get("content") == "Checking.",
            "assistant message",
            str(calls),
        )
    else:
        group = [i for i in items if i.get("call_id")]
        calls = [i["call_id"] for i in group if i["type"] == "function_call"]
    ids = [key for key, _ in EVIDENCE]
    expected = ids if compacted else ["prepare", *ids]
    require(
        calls == expected
        and [key for key, _ in results] == expected
        and "+" + MARKER in results[-2][1]
        and "AssertionError" in results[-1][1]
        and "exited with code 1" in results[-1][1],
        "incomplete evidence",
        str((calls, results))[-850:],
    )
    return group[-3 if chat else -4 :]


def check_damaged_checkpoint(cli, server, env, cwd, thread, path):
    original = path.read_text()
    records = list(map(json.loads, original.splitlines()))
    (checkpoint,) = [r["payload"] for r in records if r["type"] == "compacted"]
    (call,) = [
        i
        for i in checkpoint["replacement_history"]
        if i.get("call_id") == "diff" and i["type"] == "function_call"
    ]
    call["arguments"] = '{"cmd":"changed"}'
    damaged = "".join(json.dumps(r) + "\n" for r in records)
    path.write_text(damaged)
    attempts = len(server.attempts)
    failure = subprocess.run(
        cli.args("Resume.", resume=thread),
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=20,
        check=False,
    )
    require(
        failure.returncode == 1
        and not failure.stdout
        and "argument digest changed" in failure.stderr
        and len(server.attempts) == attempts
        and path.read_text() == damaged,
        "unsafe checkpoint replay",
        failure.stderr[-500:],
    )
    path.write_text(original)


def interrupt(cli, server, env, cwd, expected):
    with subprocess.Popen(
        cli.args(TASK),
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    ) as proc:
        try:
            child = wait_for_child(proc, cwd / "child.pid")
            out, err = proc.communicate(timeout=18)
        except BaseException:
            proc.kill()
            raise
    events = list(map(json.loads, out.splitlines()))
    require(
        proc.returncode == 130
        and events[-1]["type"] == "turn.cancelled"
        and len(server.requests) == 1,
        "interrupt",
        err[-500:] + out[-500:],
    )
    check_stopped(child)
    check_stopped(int((cwd / "grandchild.pid").read_text()))
    for name in ("child.pid", "grandchild.pid"):
        expected["nested/" + name] = (cwd / name).read_bytes()
    return events[0]["data"]["thread_id"]


def approval(cli, server, env, cwd, case):
    if case == "batch-deny":
        proc = subprocess.run(
            cli.args(PROMPT),
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=20,
            check=False,
        )
        require(
            proc.returncode == 3
            and json.loads(proc.stdout.splitlines()[-1])["type"] == "turn.denied",
            "unattended approval",
            proc.stderr[-500:],
        )
    else:
        master, slave = pty.openpty()
        try:
            with subprocess.Popen(
                [cli.binary, "--profile", "freehand"],
                cwd=cwd,
                env=env,
                stdin=slave,
                stdout=slave,
                stderr=slave,
            ) as proc:
                try:
                    os.write(master, (PROMPT + "\n").encode())
                    wait_for_terminal(proc, master, b"[y/N]", b"Allow patch?")
                    if case == "cancel":
                        proc.send_signal(signal.SIGINT)
                    elif case == "deny":
                        os.write(master, b"n\n")
                    else:
                        target = cwd / "counter.py"
                        if case == "stale":
                            target.write_text(EDITED)
                        if case == "symlink":
                            # Keep both ends of the link in the disposable fixture.
                            other = cwd.parent / "other.py"
                            target.rename(other)
                            target.symlink_to(other)
                        os.write(master, b"y\n")
                        wait_for_terminal(proc, master, b"OK", b"OK")
                        os.write(master, b"\n")
                    require(proc.wait(timeout=18) == APPROVALS[case], "approval", case)
                except BaseException:
                    proc.kill()
                    raise
        finally:
            os.close(master)
            os.close(slave)
    require(
        len(server.requests) == (1 if case == "cancel" else 2),
        "approval follow-up",
        case,
    )
    (path,) = (Path(env["SKEL_HOME"]) / "sessions").rglob("*.jsonl")
    records = list(map(json.loads, path.read_text().splitlines()))
    entries = [
        r["metadata"]["tool_journal"]
        for r in records
        if "tool_journal" in r.get("metadata", {})
    ]
    require(
        [(e["call_id"], e["outcome"]) for e in entries]
        == [("patch", False), ("patch", True)],
        "approval journal",
        case,
    )
    return records[0]["payload"]["id"]


def results_for(request):
    return [
        (i["tool_call_id"], i["content"])
        for i in request.get("messages", [])
        if i.get("role") == "tool"
    ] + [
        (i["call_id"], str(i["output"]))
        for i in request.get("input", [])
        if i.get("type") == "function_call_output"
    ]


def check(cli, server, case, root):
    server.case = case
    server.requests.clear()
    server.attempts.clear()
    env, cwd = configure(server, root)
    expected = snapshot(cwd.parent)
    if case not in APPROVALS:
        expected["nested/counter.py"] += (MARKER + "\n").encode()
    if case == "stale":
        expected["nested/counter.py"] = EDITED.encode()
    if case == "symlink":
        expected["other.py"] = BROKEN.encode()

    def verify_checkout():
        if case == "symlink":
            target = cwd / "counter.py"
            require(
                target.is_symlink() and target.readlink() == cwd.parent / "other.py",
                "patch replaced symlink",
                case,
            )
        verify(cwd, expected, case == "approve")

    def run(prompt, thread=None, failure=False):
        proc = subprocess.run(
            cli.args(prompt, resume=thread),
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=20,
            check=False,
        )
        kinds = [json.loads(line)["type"] for line in proc.stdout.splitlines()]
        require(
            proc.returncode == int(failure)
            and kinds
            and kinds[-1] == ("turn.failed" if failure else "turn.completed"),
            "completion",
            f"{case}: {proc.stderr[-500:]} {proc.stdout[-800:]}",
        )
        verify_checkout()
        return json.loads(proc.stdout.splitlines()[0])["data"]["thread_id"]

    if case in APPROVALS:
        thread = approval(cli, server, env, cwd, case)
        verify_checkout()
        count = len(server.requests)
        require(
            run("Confirm what happened.", thread) == thread
            and len(server.requests) == count + 1,
            "approval resume",
            case,
        )
        results = results_for(server.requests[-1])
        markers = {
            "cancel": ("aborted",),
            "approve": ("counter.py",),
            "stale": ("failed",),
            "symlink": ("failed", "symlink", "symbolic link"),
        }.get(case, ("reject", "denied"))
        require(
            len(results) == 1
            and results[0][0] == "patch"
            and any(marker in results[0][1].lower() for marker in markers),
            "approval replay",
            str(results)[-500:],
        )
        return
    if case == "interrupt":
        thread = interrupt(cli, server, env, cwd, expected)
        require(
            run("Report what was interrupted.", thread) == thread
            and len(server.requests) == 2,
            "resume after interrupt",
            case,
        )
        results = results_for(server.requests[-1])
        require(
            [key for key, _ in results] == [key for key, _ in INTERRUPT]
            and "exited with code 0" in results[0][1]
            and "aborted by user" in results[1][1]
            and "aborted before dispatch" in results[2][1],
            "interrupt replay",
            str(results)[-1100:],
        )
        return
    thread = run(TASK)
    failure = case in ("repeated", "summary-overflow", "invalid-summary")
    require(run(LATE, thread, failure) == thread, "resume", case)
    requests = server.requests
    if case == "estimate":
        require(
            len(requests) == 4
            and not requests[2].get("tools")
            and LATE in str(requests[2])
            and "Earlier observation." in str(requests[2])
            and requests[3]["tools"] == requests[0]["tools"]
            and all(t in str(requests[3]) for t in (TASK, LATE, SUMMARY))
            and "Earlier observation." not in str(requests[3])
            and all(len(encode(r)) <= CHAT_LIMIT for r in requests),
            "local context estimate",
            str([len(encode(r)) for r in requests]),
        )
        return
    summary_index = 3 if case == "threshold" else 4
    rejected = case in ("summary-overflow", "invalid-summary")
    require(
        len(requests) == summary_index + (1 if rejected else 2)
        and [i for i, r in enumerate(requests) if not r.get("tools")]
        == [summary_index],
        "recovery budget",
        str([len(r.get("tools", [])) for r in requests]),
    )
    summary = requests[summary_index]
    group = evidence(summary, server.chat)
    require(
        all(s in str(summary) for s in [TASK, LATE, "Earlier observation."]),
        "missing history at compaction",
        case,
    )
    (path,) = (root / "home/sessions").rglob("*.jsonl")
    records = list(map(json.loads, path.read_text().splitlines()))
    require(
        sum(r["type"] == "compacted" for r in records) == int(not rejected)
        and sum("tool_journal" in r.get("metadata", {}) for r in records) == 6,
        "checkpoint",
        case,
    )
    if not failure:
        if case == "threshold":
            check_damaged_checkpoint(cli, server, env, cwd, thread, path)
        require(
            run("Confirm the findings.", thread) == thread
            and len(requests) == summary_index + 3,
            "cold resume",
            case,
        )
    for request in requests[summary_index + 1 :]:
        require(
            all(s in str(request) for s in [TASK, LATE, SUMMARY])
            and "Earlier observation." not in str(request)
            and request["tools"] == requests[0]["tools"]
            and evidence(request, server.chat, compacted=True) == group,
            "compacted replay",
            case,
        )
    require(
        "tool_journal" not in str(requests)
        and TOKEN not in path.read_text()
        and all(
            method == "POST"
            or (server.hosted and method == "CONNECT" and path == f"{HOST}:443")
            for method, path, _, _ in server.attempts
        ),
        "unexpected traffic",
        case,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--case", choices=(*CASES, "estimate"))
    args = parser.parse_args()
    cli = Cli(str(args.binary.resolve()), "skel")
    with tempfile.TemporaryDirectory() as certs, listener(RecoveryFixture) as server:
        server.tls = fixture_tls(Path(certs))
        server.ca = Path(certs) / "ca.pem"
        for route in ("device-responses", "device", "hosted-chat"):
            server.hosted = route == "hosted-chat"
            server.chat = route != "device-responses"
            cases = (*CASES, "estimate") if server.chat else CASES
            for case in cases:
                if args.case and case != args.case:
                    continue
                with tempfile.TemporaryDirectory() as tmp:
                    check(cli, server, case, Path(tmp).resolve())
                print(f"{route} {case} passed", flush=True)
