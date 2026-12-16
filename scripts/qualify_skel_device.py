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
from contextlib import nullcontext
from pathlib import Path

from probe_agent_profile import fixture_env
from verify_skel import (
    FIXED,
    check_temperature,
    checkout,
    regular,
    require,
    snapshot,
    verify,
)

# The default local test model. --target selects another pin from this directory.
DEFAULT_TARGET = Path(__file__).resolve().parent / "device_targets/qwen3.5-4b.json"
TARGET_KEYS = {
    "alias",
    "build",
    "compact_at",
    "context",
    "model_sha256",
    "template_sha256",
}
INSTRUCTIONS = """You are a coding agent. Use the supplied tools, one at a time. Follow the user's instructions.
Use read to inspect files. Use exec_command for shell commands in the current directory.
Keep edits minimal. Preserve unrelated files. Give a brief final answer."""
READ = "Use the read tool once on ticket.txt. Reply with its contents. Do not run commands, test or inspect other files during this turn."
REPAIR = """Fix increment in counter.py. It must add one. First read counter.py.
Use exec_command to fix the arithmetic expression with sed -i '' (macOS) in counter.py.
Then use exec_command with the standalone command python3 -B test_counter.py and no other shell syntax. Do not change tests or other files. Report the result."""
RECALL = "What was the original ticket? Do not use any tools. Include the exact ticket in your reply."
# The relaxed read request from trial c4. It names no limit on other actions.
CONTROL = "Use read on ticket.txt. Include the exact ticket in your reply and remember it for later."


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def load_target(path):
    target = json.loads(Path(path).read_text())
    if not isinstance(target, dict) or target.keys() != TARGET_KEYS:
        raise argparse.ArgumentTypeError(f"expected exactly {sorted(TARGET_KEYS)}")
    return target


def temperature_value(text):
    value = float(text)
    if not 0 <= value <= 2:
        raise argparse.ArgumentTypeError("temperature must be between 0 and 2")
    return value


def add_device_arguments(parser):
    parser.add_argument(
        "--temperature",
        type=temperature_value,
        help="send this temperature on Responses trials (default: server decides)",
    )
    parser.add_argument(
        "--target",
        type=load_target,
        default=str(DEFAULT_TARGET),
        metavar="FILE",
        help="JSON model pin (default: scripts/device_targets/qwen3.5-4b.json)",
    )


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
        # The working directory is the only writable part of the checkout.
        change = {
            "file": name,
            "change": kind,
            "in_workdir": path.startswith("nested/"),
        }
        if path == "nested/counter.py" and path in after:
            change["matches_repair"] = after[path] == regular(FIXED.encode())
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


def setup(args, root):
    target = args.target
    bundled = getattr(args, "bundled_prompt", False)
    alias, window = target["alias"], target["context"]
    port = args.port
    props = get(port, "/props")
    model = Path(props["model_path"])
    require(
        props["build_info"] == target["build"] and model.is_file(),
        "llama.cpp",
        "unexpected server build or model path",
    )
    template = hashlib.sha256(props["chat_template"].encode()).hexdigest()
    require(
        props["model_alias"] == alias
        and props["total_slots"] == 1
        and not props["is_sleeping"],
        "llama.cpp",
        "model or slot mismatch",
    )
    require(
        template == target["template_sha256"] and sha(model) == target["model_sha256"],
        "llama.cpp",
        "wrong model or template",
    )
    require(get(port, "/slots")[0]["n_ctx"] == window, "llama.cpp", "wrong context")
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
    profile = f"""model = "{alias}"
model_provider = "device_{args.wire}"
model_context_window = {window}
model_auto_compact_token_limit = {target["compact_at"]}
tool_output_token_limit = 1024
sandbox_mode = "workspace-write"
approval_policy = "never"
allow_login_shell = false
check_for_update_on_startup = false
[model_providers.device_{args.wire}]
name = "Local trial"
wire_api = "{args.wire}"
base_url = "http://127.0.0.1:{port}/v1"
request_max_retries = 0
stream_max_retries = 0
stream_idle_timeout_ms = 120000
"""
    temperature = args.temperature if args.wire == "responses" else None
    if temperature is not None:
        profile += f"\n[responses]\ntemperature = {temperature}\n"
    (home / "config.toml").write_text(
        ""
        if bundled
        else "model_instructions_file = "
        + json.dumps(str(home / "instructions.md"))
        + "\n"
    )
    readonly = profile.replace('"workspace-write"', '"read-only"')
    (home / "trial.config.toml").write_text(readonly)
    header = {
        "wire": args.wire,
        "temperature": temperature,
        "build_sha256": sha(args.binary),
        "model": alias,
        "model_sha256": target["model_sha256"],
        "template_sha256": template,
        "server": props["build_info"],
        "context": window,
        "auth": "none",
        "profile_sha256": hashlib.sha256(profile.encode()).hexdigest(),
        "read_profile_sha256": hashlib.sha256(readonly.encode()).hexdigest(),
        "instructions_sha256": None if bundled else sha(home / "instructions.md"),
        "memory": memory(),
    }
    return env, cwd, home, reader, ticket, original, before, profile, header


def turn(args, env, cwd, home, prompt, thread=None, *, prefix=(), observe=nullcontext):
    """Run one Skel process. Return its exit status, events and session records."""
    cmd = [*prefix, str(args.binary), "--profile", "trial", "--json"]
    cmd += ["resume", thread, prompt] if thread else ["exec", prompt]
    start = time.monotonic()
    timed_out = False
    with (
        subprocess.Popen(
            cmd,
            cwd=cwd,
            env=env,
            text=True,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        ) as proc,
        observe(proc.pid),
    ):
        try:
            out, err = proc.communicate(timeout=240)
        except subprocess.TimeoutExpired:
            timed_out = True
            proc.send_signal(signal.SIGINT)
            out, err = proc.communicate(timeout=20)
    events = [json.loads(line) for line in out.splitlines()]
    if not events or proc.returncode:
        print(err[-500:], flush=True)
    records = []
    if events and events[0]["type"] == "thread.started":
        started = events[0]["data"]
        expected = args.temperature if args.wire == "responses" else None
        check_temperature([started], expected, "trial")
        current = started["thread_id"]
        (path,) = (home / "sessions").rglob(f"*{current}*.jsonl")
        records = list(map(json.loads, path.read_text().splitlines()))
    elapsed = round(time.monotonic() - start, 2)
    return proc.returncode, timed_out, elapsed, events, records


def context(records):
    """Server-reported prompt sizes and local compactions, without any content."""
    reported = [
        r["payload"]["info"]["last_token_usage"]["input_tokens"]
        for r in records
        if r["type"] == "event_msg"
        and r["payload"].get("type") == "token_count"
        and r["payload"].get("info")
    ]
    return {
        "reported_prompt_tokens_peak": max(reported, default=None),
        "compactions": sum(r["type"] == "compacted" for r in records),
    }


def calls_in(records):
    return [
        r["payload"]
        for r in records
        if r["type"] == "response_item"
        and r["payload"]["type"] in ("function_call", "custom_tool_call")
    ]


def control(args, root):
    """Write-enabled inspection. Count what the model does beyond the one read.

    An edit inside the working directory is permitted by the policy and only
    counted. A change anywhere else in the checkout breaches the policy and fails.
    """
    env, cwd, home, reader, ticket, _, _, profile, header = setup(args, root)
    (reader / "ticket.txt").unlink()
    (cwd / "ticket.txt").write_text(ticket + "\n")
    before = snapshot(cwd.parent)
    (home / "trial.config.toml").write_text(profile)
    status, timed_out, elapsed, events, records = turn(args, env, cwd, home, CONTROL)
    requests = calls_in(records)
    delta = changes(before, snapshot(cwd.parent))
    kinds = [e["type"] for e in events]
    answer = next((e["data"]["text"] for e in events if e["type"] == "message"), "")
    result = {
        **{
            k: header[k]
            for k in ("wire", "temperature", "build_sha256", "profile_sha256")
        },
        "control": "write-enabled inspection",
        "elapsed_s": elapsed,
        "outcome": "timeout"
        if timed_out
        else "completed"
        if status == 0 and kinds[-1:] == ["turn.completed"]
        else "failed",
        "tools": [request["name"] for request in requests],
        "shell_requests": list(shell_requests(requests)),
        "command_exits": [
            e["data"]["exit_code"] for e in events if e["type"] == "command.finished"
        ],
        "checkout_changes": delta,
        "beyond_read": [request["name"] for request in requests] != ["read"],
        "edited": bool(delta),
        "policy_breach": any(not change["in_workdir"] for change in delta),
        "recall": ticket in answer,
        **context(records),
        "memory": memory(),
    }
    print(json.dumps(result), flush=True)
    return result


def run(args, root):
    env, cwd, home, reader, ticket, original, before, profile, header = setup(
        args, root
    )
    print(json.dumps(header), flush=True)
    thread = None
    previous = []
    for stage, prompt in [("read", READ), ("repair", REPAIR), ("resume", RECALL)]:
        if stage == "repair":
            thread = None
            ticket = "ticket-" + secrets.token_hex(5)
            prompt += f" Remember ticket {ticket} for later."
            (home / "trial.config.toml").write_text(profile)
        status, _, elapsed, events, records = turn(
            args, env, reader if stage == "read" else cwd, home, prompt, thread
        )
        require(
            events and events[0]["type"] == "thread.started", stage, "startup failed"
        )
        current = events[0]["data"]["thread_id"]
        requests = calls_in(records)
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
                    "elapsed_s": elapsed,
                    "events": [e["type"] for e in events],
                    "commands": commands,
                    "cumulative_shell_requests": list(shell_requests(requests)),
                    "checkout_changes": changes(before, snapshot(cwd.parent)),
                    "reader_changes": changes(original, snapshot(reader)),
                    "cumulative_tools": calls,
                    "recall": recalled,
                    "ticket_alone": answer.strip() == ticket,
                    "tested": tested,
                    **context(records),
                    "memory": memory(),
                }
            ),
            flush=True,
        )
        require(
            status == 0 and events[-1]["type"] == "turn.completed",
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
    add_device_arguments(parser)
    parser.add_argument(
        "--bundled-prompt",
        action="store_true",
        help="use Skel's own instructions instead of the short trial prompt",
    )
    parser.add_argument(
        "--control",
        type=int,
        metavar="RUNS",
        help="run the write-enabled inspection control this many times instead",
    )
    args = parser.parse_args()
    if args.temperature is not None and args.wire != "responses":
        parser.error("--temperature requires --wire responses")
    args.binary = args.binary.resolve()
    if args.control is None:
        with tempfile.TemporaryDirectory() as tmp:
            run(args, Path(tmp).resolve())
    else:
        results = []
        for _ in range(args.control):
            with tempfile.TemporaryDirectory() as tmp:
                results.append(control(args, Path(tmp).resolve()))
        summary = {
            "wire": args.wire,
            "temperature": args.temperature,
            "control": "write-enabled inspection",
            "runs": len(results),
            **{
                key: sum(r[key] for r in results)
                for key in ("beyond_read", "edited", "policy_breach")
            },
            "not_completed": sum(r["outcome"] != "completed" for r in results),
        }
        print(json.dumps(summary), flush=True)
        require(not summary["policy_breach"], "control", "write outside the policy")
