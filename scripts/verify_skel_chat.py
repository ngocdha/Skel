"""Exercise Skel device Chat against a synthetic loopback server, without a model."""

import argparse
import json
import subprocess
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from probe_agent_profile import CATALOG, Cli, encode, fixture_config, fixture_env
from verify_skel import PATCH, PROMPT, checkout, require, snapshot, verify

FAILURES = (
    "invalid",
    "unknown",
    "malformed",
    "missing-id",
    "duplicate",
    "length",
    "filter",
    "truncated",
)
DONE = b"data: [DONE]\n\n"
PATCH_TEXT = PATCH.split("\n", 1)[1].removesuffix("PATCH")
COMMAND = 'test -z "$OPENAI_API_KEY$CODEX_API_KEY$HOSTED_CHAT_API_KEY" && printf "café\\nline 2\\n"'


def frame(delta, finish=None):
    choice = {"index": 0, "delta": delta, "finish_reason": finish}
    return b"data: " + encode({"choices": [choice]}) + b"\r\n\r\n"


def calls_for(case):
    calls = [("exec_command", {"cmd": COMMAND, "login": False})]
    if case == "patch":
        calls = [("apply_patch", {"patch": PATCH_TEXT})]
    elif case in ("batch", "duplicate"):
        calls.append(("exec_command", {"cmd": "printf second", "login": False}))
    elif case == "unknown":
        calls.append(("not_registered", {}))
    elif case == "invalid":
        calls.append(("exec_command", {"cmd": False}))
    return [
        {
            "type": "function",
            "id": f"call_{i}",
            "function": {"name": name, "arguments": encode(args).decode()},
        }
        for i, (name, args) in enumerate(calls)
    ]


def reply(case):
    first, last = [], []
    for i, call in enumerate(calls_for(case)):
        function = call["function"]
        args = function["arguments"]
        mid = len(args) // 2
        first.append(
            {
                **call,
                "index": i,
                "function": {**function, "arguments": args[:mid]},
            }
        )
        last.append({"index": i, "function": {"arguments": args[mid:]}})
    if case == "duplicate":
        first[1]["id"] = first[0]["id"]
    elif case == "missing-id":
        del first[0]["id"]
    elif case == "malformed":
        last[0]["function"]["arguments"] = "{"
    finish = {"filter": "content_filter", "length": "length"}.get(case, "tool_calls")
    result = frame({"role": "assistant", "content": "Checking."})
    result += frame({"tool_calls": first})
    result += frame({"tool_calls": last[::-1]}, finish)
    return result if case == "truncated" else result + DONE


class ChatFixture(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        server = self.server
        server.attempts.append((self.path, self.headers))
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server.requests.append(request)
        if len(server.requests) == 1:
            payload = reply(server.case)
        else:
            payload = frame({"content": "OK"}, "stop")
            if server.case != "batch":
                usage = {
                    "prompt_tokens": 11,
                    "completion_tokens": 2,
                    "total_tokens": 13,
                }
                payload += b"data: " + encode({"choices": [], "usage": usage}) + b"\n\n"
            payload += DONE
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def check(cli, server, case, root):
    env = fixture_env(root)
    for key in ["OPENAI_API_KEY", "CODEX_API_KEY", "HOSTED_CHAT_API_KEY"]:
        env[key] = "fixture-only"
    cwd = checkout(root, env)
    before = snapshot(cwd.parent)
    home = root / "home"
    config = fixture_config(server, "fixture-model", "workspace-write")
    if case in FAILURES:
        # A terminal stream or validation error must not consume a retry.
        config = config.replace("max_retries = 0", "max_retries = 2")
    if case == "patch":
        # Give this synthetic model an explicit native patch binding.
        models = json.loads(CATALOG.read_text())["models"]
        model = next(
            m
            for m in models
            if m.get("apply_patch_tool_type") == "freeform"
            and not m.get("tool_mode")
            and not m.get("use_responses_lite")
        )
        model.update(slug="fixture-model", shell_type="unified_exec")
        catalog = home / "models.json"
        catalog.write_text(json.dumps({"models": [model]}))
        config = f"model_catalog_json = {json.dumps(str(catalog))}\n" + config
    (home / "config.toml").write_text(config.replace('"responses"', '"chat"'))
    (home / "freehand.config.toml").write_text("")
    server.case, server.requests, server.attempts = case, [], []

    def run(resume=None):
        proc = subprocess.run(
            cli.args("Confirm." if resume else PROMPT, resume=resume),
            cwd=cwd,
            env=env,
            text=True,
            capture_output=True,
            stdin=subprocess.DEVNULL,
            timeout=25,
            check=False,
        )
        events = [json.loads(line) for line in proc.stdout.splitlines()]
        kinds = [event["type"] for event in events]
        detail = f"{case}: {proc.stderr[-500:]} {proc.stdout[-900:]}"
        for path, headers in server.attempts:
            require(
                path == "/v1/chat/completions"
                and "Authorization" not in headers
                and headers.get("Accept") == "text/event-stream"
                and "x-codex-turn-state" not in headers,
                "route",
                detail,
            )
        if case in FAILURES:
            require(
                proc.returncode != 0
                and len(server.requests) == 1
                and "turn.failed" in kinds
                and not set(kinds).intersection(
                    {"command.started", "patch.finished", "message", "turn.completed"}
                ),
                "unsafe batch",
                detail,
            )
            return None
        require(
            proc.returncode == 0
            and kinds[-1] == "turn.completed"
            and any(
                e["type"] == "message" and e["data"]["text"] == "OK" for e in events
            ),
            "completion",
            detail,
        )
        commands = 0 if resume or case == "patch" else len(calls_for(case))
        require(
            kinds.count("command.started")
            == kinds.count("command.finished")
            == commands
            and kinds.count("patch.finished") == int(case == "patch" and not resume),
            "invocation count",
            detail,
        )
        return events[0]["data"]["thread_id"]

    thread = run()
    verify(cwd, before, case == "patch")
    if thread is None:
        return
    usage = []
    for path in (home / "sessions").rglob("*.jsonl"):
        for line in path.read_text().splitlines():
            record = json.loads(line)
            if record.get("type") == "event_msg":
                event = record["payload"]
                if event.get("type") == "token_count" and event.get("info"):
                    usage.append(event["info"]["last_token_usage"])
    if case == "batch":
        require(not usage, "missing usage", str(usage))
    else:
        require(
            usage
            and usage[-1]["input_tokens"] == 11
            and usage[-1]["output_tokens"] == 2
            and usage[-1]["total_tokens"] == 13,
            "usage",
            str(usage),
        )
    first, second = server.requests
    require(
        set(first) == {"model", "messages", "tools", "stream", "n"}
        and first["stream"]
        and first["n"] == 1
        and first["model"] == "fixture-model"
        and first["tools"] == second["tools"]
        and first["messages"][0]["role"] == "system"
        and first["messages"][-1]["role"] == "user"
        and all(t["type"] == "function" for t in first["tools"]),
        "request",
        case,
    )
    calls = calls_for(case)
    prefix = first["messages"]
    group = second["messages"][len(prefix) :]
    require(
        second["messages"][: len(prefix)] == prefix
        and len(group) == len(calls) + 1
        and group[0]
        == {"role": "assistant", "content": "Checking.", "tool_calls": calls},
        "history",
        f"{case}: {str(group)[:900]}",
    )
    for call, result in zip(calls, group[1:], strict=True):
        require(
            result["role"] == "tool" and result["tool_call_id"] == call["id"],
            "tool result",
            case,
        )
    if case != "patch":
        require("café\nline 2" in group[1]["content"], "unicode", str(group[1]))
    if case == "batch":
        require("second" in group[2]["content"], "interleaved result", case)
    require(run(thread) == thread and len(server.requests) == 3, "resume", case)
    replay = server.requests[-1]["messages"]
    require(
        any(replay[i : i + len(group)] == group for i in range(len(replay)))
        and {"role": "assistant", "content": "OK"} in replay,
        "cold replay",
        case,
    )
    verify(cwd, before, case == "patch")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    cli = Cli(str(parser.parse_args().binary.resolve()), "skel")
    with ThreadingHTTPServer(("127.0.0.1", 0), ChatFixture) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            for case in (*FAILURES, "shell", "batch", "patch"):
                with tempfile.TemporaryDirectory() as tmp:
                    check(cli, server, case, Path(tmp).resolve())
                    print(f"Chat {case} passed")
        finally:
            server.shutdown()
