"""Check Skel against an already loaded, pinned llama.cpp server on numeric loopback."""

import argparse
import hashlib
import http.client
import json
import re
import secrets
import shlex
import signal
import subprocess
import tempfile
import time
from pathlib import Path

from probe_agent_profile import fixture_env
from verify_skel import FIXED, checkout, require, snapshot, verify

MODEL = "nanbeige-3b-q4"
DIGEST = "13e6af49c47760a4f05cb438ca6d0828ff351f937e9f3fd78ae87a54b23c67d8"
TEMPLATE = "4a350a1ea24800e2d198557304bbd1c5bc83feecadf8252e7800df87eb050d0d"
INSTRUCTIONS = """You are a coding agent. Use the supplied tools, one at a time. Follow the user's instructions.
Use read to inspect files. Use exec_command for shell commands in the current directory.
Keep edits minimal. Preserve unrelated files. Give a brief final answer."""
READ = "Use the read tool once on ticket.txt. Reply with its contents. Do not run commands, test or inspect other files during this turn."
REPAIR = """Fix increment in counter.py. It must add one. First read counter.py.
Use exec_command to fix the arithmetic expression with sed -i '' (macOS) in counter.py.
Then use exec_command with the standalone command python3 -B test_counter.py and no other shell syntax. Do not change tests or other files. Report the result."""
RECALL = "What was the original ticket? Do not use any tools. Include the exact ticket in your reply."


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def changes(before, after):
    """Identify fixture changes without logging file contents or arbitrary names."""
    result = []
    for path in sorted(before.keys() | after.keys()):
        if before.get(path) == after.get(path):
            continue
        if path not in before:
            kind = "added"
            if re.fullmatch(r"nested/__pycache__/counter\.[\w.-]+\.pyc", path):
                name = "nested/__pycache__/counter.*.pyc"
            else:
                name = (
                    "sha256:"
                    + hashlib.sha256(path.encode(errors="surrogateescape")).hexdigest()
                )
        else:
            kind = "modified" if path in after else "deleted"
            name = path
        change = {"file": name, "change": kind}
        if path == "nested/counter.py" and path in after:
            change["matches_repair"] = after[path] == FIXED.encode()
        result.append(change)
    return result


def command_kind(command):
    """Keep only known command labels. Never log model-supplied arguments."""
    try:
        parts = shlex.split(command)
    except ValueError:
        return "unparseable"
    if parts == ["python3", "-B", "test_counter.py"]:
        return "test-no-bytecode"
    if parts == ["python3", "test_counter.py"]:
        return "test"
    if parts and parts[0] in {
        "ls",
        "pwd",
        "cat",
        "git",
        "sed",
        "python3",
        "apply_patch",
    }:
        return parts[0]
    return "other"


def shell_requests(calls):
    # A sandbox refusal can be recorded without a command.started event.
    for call in calls:
        if call["name"] != "exec_command":
            continue
        try:
            command = json.loads(call["arguments"])["cmd"]
        except (KeyError, ValueError, TypeError):
            command = None
        yield command_kind(command) if isinstance(command, str) else "unparseable"


def get(port, route):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        conn.request("GET", route)
        response = conn.getresponse()
        require(response.status == 200, "llama.cpp", route)
        return json.load(response)
    finally:
        conn.close()


def memory():
    def read(*cmd):
        return subprocess.check_output(cmd, text=True)

    vm = read("vm_stat")
    return {
        "pressure": int(read("sysctl", "-n", "kern.memorystatus_vm_pressure_level")),
        "swap_used_mib": float(
            re.search(r"used =\s*([\d.]+)M", read("sysctl", "-n", "vm.swapusage"))[1]
        ),
        **{
            key.lower(): int(re.search(rf"^{key}:\s*(\d+)", vm, re.MULTILINE)[1])
            for key in ["Pageouts", "Swapins", "Swapouts"]
        },
    }


def run(args, root):
    port = args.port
    props = get(port, "/props")
    model = Path(props["model_path"])
    require(
        props["build_info"] == "b13171-d967bd480" and model.is_file(),
        "llama.cpp",
        "unexpected server build or model path",
    )
    template = hashlib.sha256(props["chat_template"].encode()).hexdigest()
    require(
        props["model_alias"] == MODEL
        and props["total_slots"] == 1
        and not props["is_sleeping"],
        "llama.cpp",
        "model or slot mismatch",
    )
    require(
        template == TEMPLATE and sha(model) == DIGEST,
        "llama.cpp",
        "wrong model or template",
    )
    require(get(port, "/slots")[0]["n_ctx"] == 8192, "llama.cpp", "wrong context")
    env = fixture_env(root)
    cwd = checkout(root, env)
    home = root / "home"
    ticket = "ticket-" + secrets.token_hex(5)
    reader = root / "read-only"
    reader.mkdir()
    (reader / "ticket.txt").write_text(ticket + "\n")
    original = snapshot(reader)
    before = snapshot(cwd.parent)
    verify(cwd, before, False)
    (home / "instructions.md").write_text(INSTRUCTIONS)
    profile = f"""model = "{MODEL}"
model_provider = "device_{args.wire}"
model_context_window = 8192
model_auto_compact_token_limit = 6144
tool_output_token_limit = 1024
sandbox_mode = "workspace-write"
approval_policy = "never"
allow_login_shell = false
check_for_update_on_startup = false
[model_providers.device_{args.wire}]
name = "Nanbeige local"
wire_api = "{args.wire}"
base_url = "http://127.0.0.1:{port}/v1"
request_max_retries = 0
stream_max_retries = 0
stream_idle_timeout_ms = 120000
"""
    (home / "config.toml").write_text(
        "model_instructions_file = " + json.dumps(str(home / "instructions.md")) + "\n"
    )
    readonly = profile.replace('"workspace-write"', '"read-only"')
    (home / "trial.config.toml").write_text(readonly)
    print(
        json.dumps(
            {
                "wire": args.wire,
                "build_sha256": sha(args.binary),
                "model": MODEL,
                "model_sha256": DIGEST,
                "template_sha256": template,
                "server": props["build_info"],
                "context": 8192,
                "auth": "none",
                "profile_sha256": hashlib.sha256(profile.encode()).hexdigest(),
                "read_profile_sha256": hashlib.sha256(readonly.encode()).hexdigest(),
                "instructions_sha256": sha(home / "instructions.md"),
                "memory": memory(),
            }
        ),
        flush=True,
    )
    thread = None
    previous = []
    for stage, prompt in [("read", READ), ("repair", REPAIR), ("resume", RECALL)]:
        if stage == "repair":
            thread = None
            ticket = "ticket-" + secrets.token_hex(5)
            prompt += f" Remember ticket {ticket} for later."
            (home / "trial.config.toml").write_text(profile)
        cmd = [str(args.binary), "--profile", "trial", "--json"]
        cmd += ["resume", thread, prompt] if thread else ["exec", prompt]
        start = time.monotonic()
        with subprocess.Popen(
            cmd,
            cwd=reader if stage == "read" else cwd,
            env=env,
            text=True,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        ) as proc:
            try:
                out, err = proc.communicate(timeout=240)
            except subprocess.TimeoutExpired:
                proc.send_signal(signal.SIGINT)
                out, err = proc.communicate(timeout=20)
        events = [json.loads(line) for line in out.splitlines()]
        if not events or proc.returncode:
            print(err[-500:], flush=True)
        require(
            events and events[0]["type"] == "thread.started", stage, "startup failed"
        )
        current = events[0]["data"]["thread_id"]
        (path,) = (home / "sessions").rglob(f"*{current}*.jsonl")
        records = list(map(json.loads, path.read_text().splitlines()))
        requests = [
            r["payload"]
            for r in records
            if r["type"] == "response_item"
            and r["payload"]["type"] in ("function_call", "custom_tool_call")
        ]
        calls = [request["name"] for request in requests]
        answer = next((e["data"]["text"] for e in events if e["type"] == "message"), "")
        commands = [
            e["data"]["exit_code"] for e in events if e["type"] == "command.finished"
        ]
        check_ids = {
            e["data"]["call_id"]
            for e in events
            if e["type"] == "command.started"
            and command_kind(e["data"]["command"][-1]) == "test-no-bytecode"
        }
        tested = any(
            e["type"] == "command.finished"
            and e["data"]["call_id"] in check_ids
            and e["data"]["exit_code"] == 0
            for e in events
        )
        recalled = ticket in answer
        print(
            json.dumps(
                {
                    "stage": stage,
                    "wire": args.wire,
                    "elapsed_s": round(time.monotonic() - start, 2),
                    "events": [e["type"] for e in events],
                    "commands": commands,
                    "cumulative_shell_requests": list(shell_requests(requests)),
                    "checkout_changes": changes(before, snapshot(cwd.parent)),
                    "reader_changes": changes(original, snapshot(reader)),
                    "cumulative_tools": calls,
                    "recall": recalled,
                    "ticket_alone": answer.strip() == ticket,
                    "tested": tested,
                    "memory": memory(),
                }
            ),
            flush=True,
        )
        require(
            proc.returncode == 0 and events[-1]["type"] == "turn.completed",
            stage,
            "turn failed",
        )
        require(thread is None or current == thread, stage, "thread changed")
        thread = current
        require(snapshot(reader) == original, stage, "read fixture changed")
        verify(cwd, before, stage != "read")
        if stage == "read":
            require(
                calls == ["read"] and recalled,
                stage,
                "unverified file read",
            )
        elif stage == "repair":
            require(
                tested and "read" in calls, stage, "missing read or successful test"
            )
            previous = calls
        else:
            require(
                calls == previous and recalled,
                stage,
                "incorrect recall or repeated action",
            )
    print(json.dumps({"wire": args.wire, "passed": True}), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--wire", choices=["chat", "responses"], required=True)
    args = parser.parse_args()
    args.binary = args.binary.resolve()
    with tempfile.TemporaryDirectory() as tmp:
        run(args, Path(tmp).resolve())
