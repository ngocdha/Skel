"""Exercise device and hosted Chat against loopback fixtures with synthetic keys."""

import argparse
import base64
import json
import random
import re
import signal
import ssl
import struct
import subprocess
import tempfile
import threading
import time
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from probe_agent_profile import (
    Cli,
    asks_for_summary,
    catalog_models,
    encode,
    fixture_config,
    fixture_env,
)
from verify_agent_routes import check_no_calls
from verify_skel import (
    ALLOWED,
    FIXED,
    PATCH,
    PROMPT,
    WORKSPACE_ONLY,
    checkout,
    regular,
    require,
    snapshot,
    unmetered,
    verify,
)
from verify_skel_tui import OVER, READY, STOPPED, Session
from verify_skel_window import Engine

# Groups with one wrong call: none of them runs, and the model is told why.
REFUSED = (
    "invalid",
    "wide-batch-invalid",
    "unknown",
    "invalid-patch",
    "outside-schema",
)
# What the wrong call of each group is told.
REASONS = {
    "invalid": "invalid type: boolean `false`, expected a string",
    "wide-batch-invalid": "invalid type: boolean `false`, expected a string",
    "unknown": "unsupported call: not_registered",
    "invalid-patch": "apply_patch verification failed: invalid patch",
    # The tool itself would take this one. Only the offered schema refuses it.
    "outside-schema": "`workdir` has a type or value that this tool does not take",
}
FAILURES = (
    "malformed",
    "missing-id",
    "duplicate",
    "length",
    "filter",
    "truncated",
    "refusal",
    "bare-done",
    "mismatched",
    "late-error",
    "text-then-error",
    "late-text",
    "wrong-type",
)
# Streams with what servers add to the plain shape. Skel acts on none of it:
# it shows the thinking, saves it for the person and sends it to no model.
EXTRAS = ("thinking", "openrouter")
MARK = "Zebrafish"
THOUGHT = f"{MARK}: I should run the command first."
# The field that each of these servers sends it in, with all that it sent. It goes back so.
RETURNED = {
    "thinking": {"reasoning_content": f"{THOUGHT} "},
    "openrouter": {"reasoning": THOUGHT},
}
# A total that counts thinking outside the completion, as some servers report it.
FIRST_USAGE = {
    "prompt_tokens": 30,
    "completion_tokens": 7,
    "total_tokens": 45,
    "completion_tokens_details": {"reasoning_tokens": 8},
}
HTTP_ERRORS = {
    "unauthorized": 401,
    "unsupported": 400,
    "usage-refused": 400,
    "redirect": 307,
    "unavailable": 503,
    "rate-limited": 429,
    "spent": 429,
    "spent-unavailable": 503,
    "long-wait": 429,
}
CASES = (
    "shell",
    "mended",
    "batch",
    "wide-batch",
    "patch",
    "read",
    *EXTRAS,
    *REFUSED,
    "repeated-wrong",
    "varied-wrong",
    "ephemeral-wrong",
    "usage-off",
    "first-error",
    *FAILURES,
    *HTTP_ERRORS,
    "no-headers",
    "broken",
    "broken-once",
    "busy-once",
    "failed-once",
)
RESEND = "No call in this group ran. Correct the invalid call and resend."
WIDE_LETTERS = "ABCDEFGH"
# The server reports no usage: it ignores the option, or a setting leaves it out.
UNCOUNTED = ("batch", "usage-off")
RETRIED = ("unavailable", "rate-limited", "no-headers")
# What `turn.failed` says of the kind of failure.
CAUSES = {
    "unauthorized": "key",
    "unavailable": "busy",
    "rate-limited": "busy",
    "long-wait": "busy",
    "spent": "spent",
    "spent-unavailable": "spent",
    "failed-once": "spent",
}
HOST = "chat.fixture.invalid"
TOKEN = "synthetic-hosted-chat-token"
DONE = b"data: [DONE]\n\n"
# An answer that is cut after the fourth word.
BREAKS = "It stops at the last newline."
# Some servers answer 200 and report a rate limit in the stream.
LIMIT_ERROR = {"message": "Rate limit reached", "code": "rate_limit_exceeded"}
STREAM_ERROR = b"data: " + encode({"error": LIMIT_ERROR}) + b"\n\n"
PATCH_TEXT = PATCH.split("\n", 1)[1].removesuffix("PATCH")
PICTURE = "shot 1.png"
INSPECTIONS = ("inspect-read-only", "inspect-workspace-write")
# Writes a workspace-write policy must refuse: above the working directory and
# into repository metadata. Each maps to its command and a marker in the denial.
# A read-only policy must refuse the repair itself.
DENIED = {
    "inspect-read-only": (f"printf '%s' '{FIXED}' > counter.py", "counter.py"),
    "inspect-outside": (ALLOWED + "printf x > ../outside.txt", "outside.txt"),
    "inspect-git": (ALLOWED + "git add -A", "index.lock"),
}
INSPECTIONS += tuple(case for case in DENIED if case not in INSPECTIONS)
# A model whose tokenizer is denser than four bytes per token, on a small window.
WINDOW, LIMIT, LOOPS, STEP = 8192, 6144, 30, 500
# No two commands are the same: a model that repeats one is stopped.
NOISE = "printf '%0600d' {}"
COMMAND = 'test -z "$OPENAI_API_KEY$CODEX_API_KEY$HOSTED_CHAT_API_KEY$UNSLOTH_STUDIO_AUTH_TOKEN" && printf "café\\nline 2\\n"'


def fixture_tls(root, host=HOST):
    # Trust this temporary CA only in the child process. The CONNECT listener
    # terminates TLS itself, without resolving the host or forwarding any bytes.
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=root, capture_output=True, check=True)

    key = ["-newkey", "rsa:2048", "-nodes"]
    openssl(
        "req",
        "-x509",
        *key,
        "-days",
        "1",
        "-subj",
        "/CN=Skel fixture CA",
        "-keyout",
        "ca.key",
        "-out",
        "ca.pem",
        "-addext",
        "basicConstraints=critical,CA:TRUE",
    )
    openssl(
        "req",
        "-new",
        *key,
        "-subj",
        f"/CN={host}",
        "-keyout",
        "server.key",
        "-out",
        "server.csr",
    )
    (root / "extensions").write_text(
        f"subjectAltName=DNS:{host}\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n"
    )
    openssl(
        "x509",
        "-req",
        "-in",
        "server.csr",
        "-CA",
        "ca.pem",
        "-CAkey",
        "ca.key",
        "-set_serial",
        "2",
        "-days",
        "1",
        "-extfile",
        "extensions",
        "-out",
        "server.pem",
    )
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(root / "server.pem", root / "server.key")
    return tls


def frame(delta, finish=None, **top):
    choice = {"index": 0, "delta": delta, "finish_reason": finish}
    return b"data: " + encode({"choices": [choice], **top}) + b"\r\n\r\n"


def calls_for(case):
    calls = [("exec_command", {"cmd": COMMAND})]
    if case in INSPECTIONS:
        # Simulate a model going beyond an inspection, with identical tool arguments.
        command = DENIED.get(case, DENIED["inspect-read-only"])[0]
        calls = [("exec_command", {"cmd": command})]
    elif case == "mended":
        command = "printf 'café\nline 2\n' && printf %s '\\d'"
        calls = [("exec_command", {"cmd": command})]
    elif case == "patch":
        calls = [("apply_patch", {"patch": PATCH_TEXT})]
    elif case == "picture":
        calls = [("read", {"path": PICTURE}), ("read", {"path": "notes.txt"})]
    elif case == "read":
        calls = [("read", {"path": "counter.py", "offset": 2, "limit": 1})]
    elif case in ("batch", "duplicate"):
        calls.append(("exec_command", {"cmd": "printf second"}))
    elif case in ("wide-batch", "wide-batch-invalid"):
        # Every result must see precisely the prefix written so far.
        calls = [
            (
                "exec_command",
                {
                    "cmd": f"printf {letter} >> order.txt && cat order.txt",
                },
            )
            for letter in WIDE_LETTERS
        ]
        if case == "wide-batch-invalid":
            calls[len(calls) // 2][1]["cmd"] = False
    elif case == "unknown":
        calls.append(("not_registered", {}))
    elif case == "repeated-wrong":
        # One that waits is not taken for a loop, unless it is wrong.
        calls = [("wait_command", {"id": 7})]
    elif case == "varied-wrong":
        calls = [("not_registered", {"path": "call_0"})]
    elif case in ("invalid", "ephemeral-wrong"):
        calls.append(("exec_command", {"cmd": False}))
    elif case == "outside-schema":
        calls.append(("exec_command", {"cmd": "true", "workdir": None}))
    elif case == "invalid-patch":
        calls.append(("apply_patch", {"patch": "bad patch"}))
    return [
        {
            "type": "function",
            "id": f"call_{i}",
            "function": {"name": name, "arguments": encode(args).decode()},
        }
        for i, (name, args) in enumerate(calls)
    ]


def reply(case):
    if case == "bare-done":
        return DONE
    if case in ("broken", "broken-once"):
        # It ends in the middle of a call, without a word of why.
        return reply("shell").partition(b'"finish_reason":"tool_calls"')[0]
    if case == "first-error":
        return STREAM_ERROR
    if case == "text-then-error":
        return frame({"role": "assistant", "content": "Checking."}) + STREAM_ERROR
    first, last = [], []
    for i, call in enumerate(calls_for(case)):
        function = call["function"]
        args = function["arguments"]
        if case == "mended":
            # The line breaks stand in the string as they are, and one backslash starts no escape.
            args = args.replace("\\n", "\n").replace("\\\\", "\\")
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
    finish = {"filter": "content_filter", "length": "length", "mismatched": "stop"}.get(
        case, "tool_calls"
    )
    if case == "thinking":
        # llama.cpp with its default settings: the thinking has its own field.
        result = frame({"role": "assistant", "content": None})
        for word in THOUGHT.split(" "):
            result += frame({"reasoning_content": f"{word} "})
        result += frame({"content": "Checking."})
    elif case == "openrouter":
        details = [{"type": "reasoning.text", "text": THOUGHT, "index": 0}]
        result = b": OPENROUTER PROCESSING\n\n"
        result += frame(
            {
                "role": "assistant",
                "content": "",
                "reasoning": THOUGHT,
                "reasoning_details": details,
            }
        )
        result += frame(
            {"content": "Checking.", "reasoning": None, "reasoning_details": []}
        )
    else:
        result = frame({"role": "assistant", "content": "Checking."})
    result += frame({"tool_calls": first})
    if case == "refusal":
        result += frame({"refusal": "no"})
    result += frame({"tool_calls": last[::-1]}, finish)
    if case == "thinking":
        timings = {"prompt_n": 30, "predicted_n": 7}
        usage = encode({"choices": [], "usage": FIRST_USAGE, "timings": timings})
        result += b"data: " + usage + b"\n\n"
    elif case == "openrouter":
        # Its usage chunk has a choice that repeats the finish reason.
        result += frame(
            {"role": "assistant", "content": ""},
            finish,
            usage={**FIRST_USAGE, "cost": 0.0001, "is_byok": False},
        )
    elif case == "late-text":
        # A second answer after the finish is never taken for a usage chunk.
        result += frame({"role": "assistant", "content": "More."}, finish)
    if case == "late-error":
        result += b'data: {"error":{"code":"context_length_exceeded","message":"Too long"},"choices":[],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}\n\n'
    return result if case == "truncated" else result + DONE


class ChatFixture(BaseHTTPRequestHandler):
    host = HOST

    def log_message(self, *args):
        pass

    def parse_request(self):
        if not super().parse_request():
            return False
        # A session asks its own server once how large the context is, and sends it no key for that.
        asks = (self.command, self.path) == ("GET", "/v1/models")
        if asks and not self.server.hosted and "Authorization" not in self.headers:
            return True
        self.server.attempts.append(
            (
                self.command,
                self.path,
                self.headers,
                isinstance(self.connection, ssl.SSLSocket),
            )
        )
        return True

    def do_CONNECT(self):
        if (
            not self.server.hosted
            or self.path != f"{self.host}:443"
            or isinstance(self.connection, ssl.SSLSocket)
        ):
            self.send_error(403)
            return
        self.send_response(200, "Connection Established")
        self.end_headers()
        try:
            conn = self.server.tls.wrap_socket(self.connection, server_side=True)
        except ssl.SSLError:
            if self.server.case != "untrusted-ca":
                raise
            self.server.rejected_tls = True
            return
        with conn:
            type(self)(conn, self.client_address, self.server)

    def do_POST(self):
        server = self.server
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server.requests.append(request)
        server.arrivals.append(time.monotonic())
        if server.case == "no-headers":
            # A client that waits indefinitely for headers will hit the
            # subprocess deadline. A timeout closes the connection here.
            self.connection.settimeout(26)
            self.connection.recv(1)
            return
        # One 429, then an answer: a rate limit without advice, or an empty balance.
        once = server.case in ("busy-once", "failed-once") and len(server.requests) == 1
        if server.case in HTTP_ERRORS or once:
            self.send_response(429 if once else HTTP_ERRORS[server.case])
            if server.case == "redirect":
                self.send_header("Location", "/v1/chat/completions")
            if server.case == "rate-limited":
                self.send_header("Retry-After", "1")
            if server.case == "long-wait":
                self.send_header("Retry-After", "3600")
            message = server.case
            if message == "usage-refused":
                message = "Unrecognized request argument supplied: stream_options"
            error = {"message": message}
            if server.case in ("spent", "failed-once"):
                # Moonshot's name for an empty balance. Waiting does not refill it.
                error["type"] = "exceeded_current_quota_error"
            body = {"error": error}
            if server.case == "spent-unavailable":
                # Named at the top of the body, under a status that is otherwise tried again.
                body = {"code": "insufficient_balance", **error}
            body = encode(body)
            self.send_header("Content-Type", "application/json")
            # Over TLS a body that only the end of the connection ends is not read.
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if server.case == "breaks":
            # The first answer begins, and its connection goes once the beginning was seen. The
            # second waits until that was seen too.
            first = len(server.requests) == 1
            if not first:
                server.seen.wait(20)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            self.wfile.write(frame({"content": BREAKS[:14] if first else BREAKS}))
            self.wfile.flush()
            if first:
                server.begun.wait(20)
                return
            self.wfile.write(frame({}, "stop") + DONE)
            return
        if server.case in ("compact", "compact-thinking"):
            # Count two bytes per token and, like llama.cpp, report it only on request.
            prompt = len(encode(request)) // 2
            step = not asks_for_summary(request)
            server.reported.append((prompt, step))
            looping = sum(steps for _, steps in server.reported) <= LOOPS
            if not step:
                payload = frame({"content": "Summary: counter test pending."}, "stop")
            elif looping:
                call = {
                    "type": "function",
                    "index": 0,
                    "id": f"call_{len(server.requests)}",
                    "function": {
                        "name": "exec_command",
                        "arguments": encode(
                            {"cmd": NOISE.format(len(server.requests))}
                        ).decode(),
                    },
                }
                payload = frame({"role": "assistant", "content": "Checking."})
                payload += frame({"tool_calls": [call]}, "tool_calls")
            else:
                payload = frame({"content": "OK"}, "stop")
            if server.case == "compact-thinking":
                payload = frame({"reasoning_content": THOUGHT}) + payload
            if request.get("stream_options") == {"include_usage": True}:
                usage = {
                    "prompt_tokens": prompt,
                    "completion_tokens": 20,
                    "total_tokens": prompt + 20,
                }
                payload += b"data: " + encode({"choices": [], "usage": usage}) + b"\n\n"
            payload += DONE
        elif len(server.requests) == 1 or server.case == "broken":
            payload = reply(server.case)
        elif server.case in ("repeated-wrong", "varied-wrong"):
            # In the second case the number is in the arguments too.
            call_id = f"call_{len(server.requests)}".encode()
            payload = reply(server.case).replace(b"call_0", call_id)
        else:
            payload = frame({"content": "OK"}, "stop")
            asked = request.get("stream_options") == {"include_usage": True}
            if server.case != "batch" and asked:
                usage = {
                    "prompt_tokens": 11,
                    "completion_tokens": 2,
                    "total_tokens": 13,
                }
                payload += b"data: " + encode({"choices": [], "usage": usage}) + b"\n\n"
            payload += DONE
        self.send_response(200)
        mime = (
            "application/json"
            if server.case == "wrong-type"
            else "text/event-stream; charset=utf-8"
        )
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def hosted_config(server, config, env, *, trust_ca=True):
    env["HTTPS_PROXY"] = f"http://127.0.0.1:{server.server_port}"
    env["HOSTED_CHAT_API_KEY"] = TOKEN
    if trust_ca:
        env["CODEX_CA_CERTIFICATE"] = str(server.ca)
    config = (
        config.replace('"fixture"', '"hosted_chat"')
        .replace("model_providers.fixture", "model_providers.hosted_chat")
        .replace(f"http://127.0.0.1:{server.server_port}/v1", f"https://{HOST}/v1/")
    )
    return config + 'env_key = "HOSTED_CHAT_API_KEY"\n'


def check_compaction(cli, server, root, thinking=False):
    """A looping turn must compact on reported usage before the window fills.

    With `thinking` the model thinks before every step, every summary and the
    answer. Each thought is saved, and none reaches a request.
    """
    env = fixture_env(root)
    cwd = checkout(root, env)
    before = snapshot(cwd.parent)
    home = root / "home"
    (home / "instructions.md").write_text("You are a coding agent. Use the tools.")
    config = fixture_config(server, "fixture-model", "workspace-write")
    config = (
        f"model_instructions_file = {json.dumps(str(home / 'instructions.md'))}\n"
        f"model_context_window = {WINDOW}\nmodel_auto_compact_token_limit = {LIMIT}\n"
        + config.replace('"responses"', '"chat"')
    )
    (home / "config.toml").write_text(config)
    (home / "freehand.config.toml").write_text("")
    server.case, server.requests, server.attempts, server.arrivals = (
        "compact-thinking" if thinking else "compact",
        [],
        [],
        [],
    )
    server.reported = []
    proc = subprocess.run(
        cli.args(PROMPT),
        cwd=cwd,
        env=env,
        text=True,
        capture_output=True,
        stdin=subprocess.DEVNULL,
        timeout=120,
        check=False,
    )
    events = [json.loads(line) for line in proc.stdout.splitlines()]
    kinds = [event["type"] for event in events]
    reported = server.reported
    peak = max((prompt for prompt, _ in reported), default=0)
    detail = f"peak {peak} of {WINDOW}, {len(reported)} requests: {proc.stderr[-300:]}"
    require(
        all(
            r.get("stream_options") == {"include_usage": True} for r in server.requests
        ),
        "usage was not requested",
        detail,
    )
    require(
        all(PROMPT in str(request["messages"]) for request in server.requests),
        "task lost",
        detail,
    )
    summaries = [i for i, (_, tools) in enumerate(reported) if not tools]
    require(summaries, "no compaction", detail)
    require(peak + 20 < WINDOW, "window filled before compaction", detail)
    for i in summaries:
        # The step before the summary reached the limit, counting its new tool
        # result. The step after is smaller.
        require(
            0 < i < len(reported) - 1
            and reported[i - 1][0] + STEP >= LIMIT
            and reported[i + 1][0] < reported[i - 1][0]
            and len(server.requests[i + 1]["messages"])
            < len(server.requests[i - 1]["messages"]),
            "compaction boundary",
            detail,
        )
    require(
        proc.returncode == 0
        and kinds[-1] == "turn.completed"
        and kinds.count("command.started") == kinds.count("command.finished") == LOOPS
        and any(e["type"] == "message" and e["data"]["text"] == "OK" for e in events),
        "completion",
        detail,
    )
    records = [
        json.loads(line)
        for path in (home / "sessions").rglob("*.jsonl")
        for line in path.read_text().splitlines()
    ]
    require(
        sum(r["type"] == "compacted" for r in records) == len(summaries),
        "compaction record",
        detail,
    )
    thoughts = [i for i in saved_items(home) if i["type"] == "reasoning"]
    require(
        len(thoughts) == (len(reported) if thinking else 0)
        # No call goes back without its thought, also after a compaction.
        and all(
            (message.get("reasoning_content") == THOUGHT) == thinking
            for request in server.requests
            for message in request["messages"]
            if message.get("tool_calls")
        ),
        "thoughts of a compacted turn",
        f"{len(thoughts)} saved",
    )
    verify(cwd, before, False)
    return len(summaries), peak


def saved_items(home):
    """The model's items in the session files, in the order they were saved."""
    return [
        record["payload"]
        for path in (home / "sessions").rglob("*.jsonl")
        for record in map(json.loads, path.read_text().splitlines())
        if record["type"] == "response_item"
    ]


def check_thought_saved(home, case, server_case):
    """One thought, whole, before the text and calls of its answer. Nothing in it is sealed."""
    items = saved_items(home)
    thoughts = [i for i, item in enumerate(items) if item["type"] == "reasoning"]
    require(len(thoughts) == 1, "saved thought", f"{case}: {thoughts}")
    (field,) = RETURNED[server_case]
    prefix = f"rs_chat_{field}_"
    thought = items[thoughts[0]]
    after = items[thoughts[0] + 1]
    require(
        [part["text"].strip() for part in thought["summary"]] == [THOUGHT]
        and thought["id"].startswith(prefix)
        and not thought.get("content")
        and not thought.get("encrypted_content")
        and after["type"] == "message"
        and after["id"] == thought["id"].replace(prefix, "msg_chat_")
        and after["content"][0]["text"] == "Checking.",
        "saved thought",
        f"{case}: {json.dumps(thought)[:300]} {json.dumps(after)[:300]}",
    )


def check_trajectory(cli, env, thread, case, prompt, calls, results):
    """The session in ATIF: each answer is one step, with its thought, calls, results and tokens."""
    done = subprocess.run(
        [cli.binary, "sessions", "export", thread, "--atif"],
        env=env,
        text=True,
        capture_output=True,
        timeout=30,
        check=True,
    )
    whole = json.loads(done.stdout)
    steps = whole["steps"]
    said = [step for step in steps if step["source"] == "agent"]
    first = said[0]
    thought = next(iter(RETURNED.get(case, {}).values()), None)
    require(
        whole["schema_version"] == "ATIF-v1.7"
        and whole["session_id"] == thread
        and whole["agent"]["name"] == "skel"
        and whole["agent"]["model_name"] == "fixture-model"
        and [step["step_id"] for step in steps] == list(range(1, len(steps) + 1))
        and steps[0]["source"] == "system"
        and any(s["source"] == "user" and s["message"] == prompt for s in steps)
        and [step["message"] for step in said] == ["Checking.", "OK"]
        and first.get("reasoning_content") == thought
        and [call["tool_call_id"] for call in first["tool_calls"]]
        == [call["id"] for call in calls]
        and all(isinstance(call["arguments"], dict) for call in first["tool_calls"])
        and sorted(
            (result["source_call_id"], result["content"])
            for result in first["observation"]["results"]
        )
        == sorted((result["tool_call_id"], result["content"]) for result in results)
        and "observation" not in said[1],
        "trajectory",
        f"{case}: {json.dumps(said)[:900]}",
    )


def png(width, height):
    """A picture of noise, which no encoding makes small."""
    rows = random.Random(1)
    data = b"".join(b"\0" + rows.randbytes(width * 3) for _ in range(height))
    chunks = (
        (b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)),
        (b"IDAT", zlib.compress(data)),
        (b"IEND", b""),
    )
    return b"\x89PNG\r\n\x1a\n" + b"".join(
        struct.pack(">I", len(own)) + kind + own + struct.pack(">I", zlib.crc32(kind + own))
        for kind, own in chunks
    )


def check_picture(cli, server, root, model, said, shown):
    """`read` shows a picture where the model takes them, in a message after the results.

    `said` is what the profile says of it. The picture is larger than the context would be as
    text, and still goes out. It goes out again after a resume, unless the settings then say that
    the model takes none.
    """
    env = fixture_env(root)
    env["HOSTED_CHAT_API_KEY"] = TOKEN
    cwd = checkout(root, env)
    (cwd / PICTURE).write_bytes(png(400, 300))
    home = root / "home"
    config = fixture_config(server, model, "workspace-write")
    if server.hosted:
        config = hosted_config(server, config, env)
    config = "model_context_window = 40000\n" + config.replace('"responses"', '"chat"')
    server.case, server.requests, server.attempts, server.arrivals = (
        "picture",
        [],
        [],
        [],
    )

    def run(own, resume=None):
        (home / "config.toml").write_text(config + own)
        (home / "freehand.config.toml").write_text("")
        done = subprocess.run(
            cli.args("Look at it.", resume=resume),
            cwd=cwd,
            env=env,
            text=True,
            capture_output=True,
            stdin=subprocess.DEVNULL,
            timeout=30,
            check=False,
        )
        detail = f"{model} {own!r}: {done.stderr[-600:]} {done.stdout[-900:]}"
        require(done.returncode == 0, "picture", detail)
        return json.loads(done.stdout.splitlines()[0])["data"]["thread_id"], detail

    def pictures(request):
        parts = [
            part
            for message in request["messages"]
            if isinstance(message["content"], list)
            for part in message["content"]
        ]
        return [part["image_url"]["url"] for part in parts if part["type"] == "image_url"]

    thread, detail = run(said)
    first, second = server.requests
    require(not pictures(first), "a picture before it was read", detail)
    at = next(i for i, own in enumerate(second["messages"]) if own.get("tool_calls"))
    results = second["messages"][at + 1 : at + 3]
    require(
        [own["role"] for own in results] == ["tool", "tool"]
        and all(isinstance(own["content"], str) for own in results),
        "a result that is not text",
        detail,
    )
    sent = pictures(second)
    if not shown:
        require(
            not sent and "images are not supported" in results[0]["content"],
            "a picture for a model that takes none",
            detail,
        )
        return
    require(len(sent) == 1, "the picture was not sent", detail)
    kind, _, data = sent[0].partition(";base64,")
    require(
        kind == "data:image/png" and base64.b64decode(data).startswith(b"\x89PNG"),
        "not a picture",
        kind,
    )
    require(len(sent[0]) > 4 * 40000, "the picture is too small to tell", len(sent[0]))
    after = second["messages"][at + 3]
    label = after["content"][0]
    require(
        after["role"] == "user"
        and [part["type"] for part in after["content"]] == ["text", "image_url"]
        and "picture 1 of the results above, from read" in label["text"]
        # The name of a file is what a tool said, never what the person said.
        and PICTURE not in label["text"]
        and PICTURE in results[0]["content"]
        and "[picture 1, in the message after the results]" in results[0]["content"],
        "the place of the picture",
        json.dumps(results)[:600],
    )
    _, detail = run(said, thread)
    require(pictures(server.requests[-1]) == sent, "not sent after a resume", detail)
    _, detail = run("[skel]\nimages = false\n", thread)
    last = server.requests[-1]
    require(
        not pictures(last) and PICTURE in json.dumps(last["messages"]),
        "sent although the settings say no",
        detail,
    )


def check_terminal(cli, server, root):
    """At the terminal a thought shows before the text. A resumed session still returns it."""
    env = fixture_env(root)
    (root / "env.json").write_text(json.dumps(env))
    home = root / "home"
    config = fixture_config(server, "fixture-model", "workspace-write")
    (home / "config.toml").write_text(config.replace('"responses"', '"chat"'))
    (home / "freehand.config.toml").write_text("")
    subprocess.run(["git", "init", "-q"], cwd=root / "work", env=env, check=True)
    server.case, server.requests, server.attempts, server.arrivals = (
        "thinking",
        [],
        [],
        [],
    )
    session = Session(cli, root, server)
    try:
        session.until(READY)
        session.say("Go")
        session.until("OK", OVER)
        shown = session.text
        session.leave()
        thread = re.findall(r"--profile freehand ([0-9a-f-]{36})", session.text)[-1]
    finally:
        session.close()
    require(
        0 <= shown.find(f"Thought · {THOUGHT}") < shown.find("Checking."),
        "thought not shown before the text",
        shown[-900:],
    )
    check_thought_saved(home, "terminal", "thinking")
    session = Session(cli, root, server, arguments=("resume", thread))
    try:
        session.until("Checking.", "resumed", READY)
        session.forget()
        session.say("Confirm.")
        session.until("OK", OVER)
        session.leave()
    finally:
        session.close()
    check_thought_saved(home, "resumed terminal", "thinking")
    require(
        [json.dumps(request).count(MARK) for request in server.requests] == [0, 1, 1],
        "thinking was not returned once",
        "terminal",
    )


def check_broken(cli, server, root):
    """An answer whose connection breaks is written again, and only the whole one is kept."""
    env = fixture_env(root)
    (root / "env.json").write_text(json.dumps(env))
    home = root / "home"
    config = fixture_config(server, "fixture-model", "workspace-write")
    config = config.replace('"responses"', '"chat"').replace("max_retries = 0", "max_retries = 1")
    (home / "config.toml").write_text(config)
    (home / "freehand.config.toml").write_text("")
    subprocess.run(["git", "init", "-q"], cwd=root / "work", env=env, check=True)

    def begin():
        server.case, server.requests, server.attempts, server.arrivals = "breaks", [], [], []
        server.begun, server.seen = threading.Event(), threading.Event()

    def asked_twice(where):
        require(
            len(server.requests) == 2 and server.requests[0] == server.requests[1],
            f"broken answer in {where}",
            f"{len(server.requests)} requests",
        )

    begin()
    session = Session(cli, root, server)
    try:
        session.until(READY)
        session.say("Where?")
        session.until(BREAKS[:14])
        server.begun.set()
        session.until("the answer broke off: EOF before [DONE]", "retrying (1/1)")
        server.seen.set()
        session.until(BREAKS, OVER)
        session.leave()
    finally:
        session.close()
    require("cut off" not in session.text, "a repeated answer was called cut off", "")
    asked_twice("the terminal")

    begin()
    window = Engine(cli, root, server)
    try:
        window.open()
        window.do({"say": "Where?"})
        window.until("preview", lambda own: own == {"text": BREAKS[:14]})
        server.begun.set()
        retry = window.until("retrying")
        server.seen.set()
        answer = window.until("answer")
        window.until("turn_ended")
        window.do("quit")
        window.rest()
        require(
            (retry["attempt"], retry["limit"], retry["why"])
            == (1, 1, "the answer broke off: EOF before [DONE]")
            and answer == BREAKS
            and [kind for kind, _ in window.seen].count("answer") == 1,
            "broken answer in the window",
            str(window.seen[-9:]),
        )
    finally:
        window.close()
    asked_twice("the window")
    said = [item for item in saved_items(home) if item.get("role") == "assistant"]
    require(
        [item["content"][0]["text"] for item in said] == [BREAKS] * 2,
        "saved answers",
        str(said)[:600],
    )


def check_outlasted(cli, server, root):
    """A busy server is asked for longer where nobody is there, and a signal still ends the wait."""
    env = fixture_env(root)
    (root / "env.json").write_text(json.dumps(env))
    config = fixture_config(server, "fixture-model", "workspace-write")
    config = re.sub(r"(?m)^\w+_max_retries = 0\n", "", config.replace('"responses"', '"chat"'))
    (root / "home/config.toml").write_text(config)
    (root / "home/freehand.config.toml").write_text("")
    subprocess.run(["git", "init", "-q"], cwd=root / "work", env=env, check=True)
    server.case, server.requests, server.attempts, server.arrivals = "unavailable", [], [], []
    with subprocess.Popen(
        cli.args("Go."),
        cwd=root / "work",
        env=env,
        text=True,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ) as proc:
        waits = []
        while len(waits) < 3:
            event = json.loads(proc.stdout.readline())
            waits += [event["data"]] if event["type"] == "request.retrying" else []
        # The third wait takes four seconds.
        start = time.monotonic()
        proc.send_signal(signal.SIGTERM)
        last = json.loads(proc.stdout.read().splitlines()[-1])
        code, took = proc.wait(timeout=10), time.monotonic() - start
    require(
        [(own["attempt"], own["limit"]) for own in waits] == [(1, 8), (2, 8), (3, 8)]
        and waits[2]["wait_ms"] > 3500
        and (code, last["type"]) == (130, "turn.cancelled")
        and took < 2.5
        and len(server.requests) == 3,
        "a busy server in an unattended run",
        f"{waits} {code} {last} after {took:.1f} s",
    )
    server.requests = []
    session = Session(cli, root, server)
    try:
        session.until(READY)
        session.say("Go.")
        session.until("is busy", "(1/4)")
        session.key("\x1b")
        session.until(STOPPED)
        session.leave()
    finally:
        session.close()


def journal_records(text):
    return [
        record
        for record in map(json.loads, text.splitlines())
        if "tool_journal" in record.get("metadata", {})
    ]


def check(cli, server, case, root):
    env = fixture_env(root)
    env.update(
        OPENAI_API_KEY="unused-openai",
        CODEX_API_KEY="unused-codex",
        UNSLOTH_STUDIO_AUTH_TOKEN="unused-studio",
        HOSTED_CHAT_API_KEY=TOKEN,
    )
    cwd = checkout(root, env)
    before = snapshot(cwd.parent)
    home = root / "home"
    sandbox = "read-only" if case == "inspect-read-only" else "workspace-write"
    denied = case in DENIED
    config = fixture_config(server, "fixture-model", sandbox)
    prompt = (
        "Read notes.txt. Do not change anything." if case in INSPECTIONS else PROMPT
    )
    fixed = case in ("patch", "inspect-workspace-write")
    if server.hosted:
        config = hosted_config(server, config, env, trust_ca=case != "untrusted-ca")
    if case in FAILURES or case in ("broken", "broken-once"):
        # A terminal stream or validation error must not consume a retry.
        config = config.replace("max_retries = 0", "max_retries = 2")
    if case == "no-headers":
        config += "stream_idle_timeout_ms = 1000\n"
    if case in HTTP_ERRORS or case in (
        "no-headers",
        "busy-once",
        "failed-once",
        "first-error",
    ):
        config = config.replace("request_max_retries = 0", "request_max_retries = 1")
        config = config.replace("stream_max_retries = 0", "stream_max_retries = 3")
    if case in ("patch", "invalid-patch", "read"):
        # Give this synthetic model an explicit native patch binding.
        models = catalog_models()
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
    config = config.replace('"responses"', '"chat"')
    if denied and sandbox == "workspace-write":
        config += WORKSPACE_ONLY
    if case == "usage-off":
        provider = "hosted_chat" if server.hosted else "fixture"
        config += (
            f"[model_providers.{provider}.capabilities]\nstream_usage = false\n"
        )
    (home / "config.toml").write_text(config)
    (home / "freehand.config.toml").write_text("")
    server.case, server.requests, server.attempts, server.arrivals = case, [], [], []
    server.rejected_tls = False

    def run(resume=None):
        ephemeral = case == "ephemeral-wrong"
        proc = subprocess.run(
            cli.args(
                "Confirm." if resume else prompt, resume=resume, ephemeral=ephemeral
            ),
            cwd=cwd,
            env=env,
            text=True,
            capture_output=True,
            stdin=subprocess.DEVNULL,
            timeout=25,
            check=False,
        )
        require(
            # The profile names neither, and a server may refuse a field that it does not know.
            all(
                field not in request
                for request in server.requests
                for field in ("temperature", "reasoning_effort")
            ),
            case,
            "unexpected Chat temperature or effort",
        )
        events = [json.loads(line) for line in proc.stdout.splitlines()]
        kinds = [event["type"] for event in events]
        detail = f"{case}: {proc.stderr[-500:]} {proc.stdout[-900:]}"
        require(
            TOKEN not in proc.stdout + proc.stderr + str(server.requests),
            "key leaked",
            case,
        )
        for method, path, headers, tls in server.attempts:
            if method == "CONNECT":
                require(
                    server.hosted
                    and path == f"{HOST}:443"
                    and not tls
                    and "Authorization" not in headers,
                    "tunnel",
                    detail,
                )
                continue
            require(
                method == "POST"
                and path == "/v1/chat/completions"
                and tls == server.hosted
                and (not tls or headers.get("Host") == HOST)
                and headers.get_all("Authorization", [])
                == ([f"Bearer {TOKEN}"] if tls else [])
                and headers.get_content_type() == "application/json"
                and headers.get("Accept") == "text/event-stream"
                and all(
                    h not in headers
                    for h in (
                        "x-codex-turn-state",
                        "ChatGPT-Account-Id",
                        "OpenAI-Project",
                        "OpenAI-Organization",
                    )
                ),
                "route",
                detail,
            )
        if case == "untrusted-ca":
            require(
                proc.returncode != 0
                and server.rejected_tls
                and not server.requests
                and "turn.failed" in kinds,
                "untrusted certificate",
                detail,
            )
            return None
        if case in ("repeated-wrong", "varied-wrong", "ephemeral-wrong"):
            # A session without a journal starts each call as it comes, so there
            # a wrong call still ends the turn before the first one starts.
            count, reason = {
                "repeated-wrong": (8, "kept making the same calls"),
                "varied-wrong": (8, "For eight steps in a row"),
                "ephemeral-wrong": (1, "unknown tool or invalid arguments"),
            }[case]
            require(
                proc.returncode != 0
                and len(server.requests) == count
                and kinds[-1] == "turn.failed"
                and reason in events[-1]["data"]["message"]
                and "command.started" not in kinds,
                "wrong call",
                detail,
            )
            return None
        if case == "first-error":
            # Nothing had come before the error, so the same request goes out again.
            require(
                proc.returncode == 0
                and len(server.requests) == 2
                and server.requests[0] == server.requests[1]
                and kinds[-1] == "turn.completed"
                and "command.started" not in kinds
                # It waits as for HTTP 429, within the same limit.
                and kinds.count("request.retrying") == 1
                and 0.9 <= server.arrivals[1] - server.arrivals[0] < 3,
                "error before output",
                detail,
            )
            return None
        if case in ("broken", "broken-once"):
            # Nothing of it was used, so the same request goes out again, for as long as it may.
            once = case == "broken-once"
            waits = [e["data"] for e in events if e["type"] == "request.retrying"]
            told = events[-1]["data"]
            require(
                proc.returncode == int(not once)
                and len(server.requests) == (2 if once else 3)
                and all(r == server.requests[0] for r in server.requests)
                and kinds[-1] == ("turn.completed" if once else "turn.failed")
                and "command.started" not in kinds
                and [e["data"]["text"] for e in events if e["type"] == "message"]
                == (["OK"] if once else [])
                and [(w["attempt"], w["limit"]) for w in waits]
                == ([(1, 2)] if once else [(1, 2), (2, 2)])
                and all("the answer broke off: EOF before [DONE]" in w["message"] for w in waits)
                and told["counters"]["reconnects"] == len(waits),
                "answer that broke off",
                detail,
            )
            (path,) = (home / "sessions").rglob("*.jsonl")
            check_no_calls(path)
            require("Checking." not in path.read_text(), "a part of an answer was saved", case)
            return None
        if not resume and (
            case in FAILURES
            or case in HTTP_ERRORS
            or case in ("no-headers", "failed-once")
        ):
            # A silent server of one's own most likely reads, and would begin again.
            reads = case == "no-headers" and not server.hosted
            retried = case in RETRIED and not reads
            require(
                proc.returncode != 0
                and len(server.requests) == (2 if retried else 1)
                and all(r == server.requests[0] for r in server.requests)
                and "turn.failed" in kinds
                and not set(kinds).intersection(
                    {"command.started", "patch.finished", "message", "turn.completed"}
                ),
                "unsafe batch",
                detail,
            )
            failed = events[-1]["data"]
            if case in CAUSES:
                require(failed["cause"] == CAUSES[case], "cause", detail)
            waits = [e["data"] for e in events if e["type"] == "request.retrying"]
            require(
                len(waits) == int(retried)
                and all((w["attempt"], w["limit"]) == (1, 1) for w in waits),
                "retry record",
                detail,
            )
            require(
                ("set `stream_idle_timeout_ms = " in failed["message"]) == reads,
                "what to set for a slow server",
                detail,
            )
            if case in FAILURES:
                (path,) = (home / "sessions").rglob("*.jsonl")
                check_no_calls(path)
                told = {
                    "late-error": "Too long (context_length_exceeded)",
                    "text-then-error": "Rate limit reached (rate_limit_exceeded)",
                }.get(case, "")
                require(
                    told in events[-1]["data"]["message"], "server's message", detail
                )
            if case == "usage-refused":
                require(
                    "refuses `stream_options.include_usage`" in proc.stdout
                    and "`capabilities.stream_usage = false`" in proc.stdout
                    and "Unrecognized request argument" in proc.stdout,
                    "refused usage field",
                    detail,
                )
            if case == "rate-limited":
                require(
                    server.arrivals[1] - server.arrivals[0] >= 1
                    and 0 < waits[0]["wait_ms"] <= 1000,
                    "ignored Retry-After",
                    detail,
                )
            if case == "long-wait":
                # More than five minutes is not slept. The caller learns when to come back.
                require(
                    3500 < failed["retry_at"] - time.time() <= 3601
                    and ". Try again at 2" in failed["message"]
                    and "retry limit" not in failed["message"],
                    "long wait",
                    detail,
                )
            if case == "unavailable":
                # No advice: the first wait is about a second, not the stock 0.2.
                require(
                    0.9 <= server.arrivals[1] - server.arrivals[0] < 3,
                    "wait for a busy server",
                    f"{server.arrivals[1] - server.arrivals[0]:.2f} s: {detail}",
                )
            return events[0]["data"]["thread_id"] if case == "failed-once" else None
        require(
            proc.returncode == 0
            and kinds[-1] == "turn.completed"
            and any(
                e["type"] == "message" and e["data"]["text"] == "OK" for e in events
            ),
            "completion",
            detail,
        )
        if case == "busy-once":
            require(
                len(server.requests) == 2
                and server.requests[0] == server.requests[1]
                and kinds.count("request.retrying") == 1
                and 0.9 <= server.arrivals[1] - server.arrivals[0] < 3,
                "a 429 without Retry-After was not tried again after a second",
                detail,
            )
        # The server reports usage only when it is asked, and the counters have it.
        reported = {} if case in UNCOUNTED else {"input": 11, "output": 2, "total": 13}
        if case in EXTRAS and not resume:
            reported = {"input": 41, "output": 9, "total": 58}
        tokens = events[-1]["data"]["counters"]["tokens"]
        require(
            all(tokens[key] == count for key, count in reported.items()),
            "usage counters",
            detail,
        )
        silent = resume or case in ("patch", "read", "busy-once", *REFUSED)
        commands = 0 if silent else len(calls_for(case))
        # A sandbox denial can reach the model without terminal command events.
        if denied and not resume:
            commands = kinds.count("command.started")
            require(commands <= 1, "repeated inspection command", detail)
        require(
            kinds.count("command.started")
            == kinds.count("command.finished")
            == commands
            and kinds.count("patch.finished") == int(case == "patch" and not resume),
            "invocation count",
            detail,
        )
        if case in INSPECTIONS and commands:
            (result,) = [e["data"] for e in events if e["type"] == "command.finished"]
            require(
                (result["exit_code"] == 0) == fixed, "inspection permission", detail
            )
        if case == "busy-once":
            # The answer had no call, so there is no history to compare.
            return None
        return events[0]["data"]["thread_id"]

    thread = run()
    if case == "wide-batch":
        before["nested/order.txt"] = regular(WIDE_LETTERS.encode())
    verify(cwd, before, fixed)
    if case == "failed-once":
        # The server refused. The model must not hear that the person stopped the turn.
        require(
            run(thread) == thread and len(server.requests) == 2, "resume", case
        )
        (path,) = (home / "sessions").rglob("*.jsonl")
        said = [m for m in server.requests[-1]["messages"] if m["role"] == "user"]
        require(
            "turn_aborted" not in path.read_text() + str(server.requests)
            and any(PROMPT in str(m["content"]) for m in said),
            "a failed request was told as an interruption",
            str(said)[:900],
        )
        verify(cwd, before, fixed)
        return
    if thread is None:
        return
    if case in ("batch", "read", "wide-batch", "wide-batch-invalid"):
        count = len(calls_for(case))
        (path,) = (home / "sessions").rglob("*.jsonl")
        text = path.read_text()
        route = json.loads(text.splitlines()[0])["payload"]["route"]
        require(
            route["wire_api"] == "chat"
            and route["credential_source"]
            == ("env:HOSTED_CHAT_API_KEY" if server.hosted else "none")
            and TOKEN not in text,
            "Chat route metadata",
            case,
        )
        records = journal_records(text)
        journal = [r["metadata"]["tool_journal"] for r in records]
        require(
            len(journal) == 2 * count
            and len({(e["turn"], e["step"]) for e in journal}) == 1
            and all(e["count"] == count for e in journal)
            and journal[count:]
            == [{**intent, "outcome": True} for intent in journal[:count]]
            and [r["payload"]["call_id"] for r in records]
            == [e["call_id"] for e in journal]
            and [(e["index"], e["call_id"], e["outcome"]) for e in journal]
            == [(i, f"call_{i}", done) for done in (False, True) for i in range(count)]
            and "tool_journal" not in str(server.requests),
            "Chat journal",
            case,
        )
        changed = (
            config.replace(HOST, "other.fixture.invalid")
            if server.hosted
            else config.replace('"chat"', '"responses"')
        )
        # The file as a crash before the last outcome leaves it. A read can be asked for again, so
        # then the session goes on.
        rows = text.splitlines(keepends=True)
        tags = [json.loads(row).get("metadata", {}).get("tool_journal") for row in rows]
        partial = "".join(rows[: tags.index(journal[-1])])
        lost_read = records[count - 1]["payload"].get("name") == "read"
        for settings, history, expected in (
            (changed, text, "settings it started with"),
            (config, partial, None if lost_read else "uncertain tool outcome"),
        ):
            (home / "config.toml").write_text(settings)
            path.write_text(history)
            attempts, asked = len(server.attempts), len(server.requests)
            result = subprocess.run(
                cli.args("Confirm.", resume=thread),
                cwd=cwd,
                env=env,
                capture_output=True,
                text=True,
                stdin=subprocess.DEVNULL,
                timeout=20,
                check=False,
            )
            if expected is None:
                told = json.dumps(server.requests[-1]["messages"])
                require(
                    result.returncode == 0
                    and len(server.requests) == asked + 1
                    and told.count("not finished: ") == 1
                    and path.read_text().startswith(history),
                    "resume after a lost read",
                    f"{case}: {result.returncode} {result.stderr[-300:]} {told[-300:]}",
                )
                # The checks below are about the session as it was.
                server.requests.pop()
                continue
            require(
                result.returncode == 2
                and expected in result.stderr
                and not result.stdout
                and len(server.attempts) == attempts
                and path.read_text() == history,
                "unsafe Chat resume",
                f"{expected}: {result.stderr[-500:]}",
            )
        path.write_text(text)
    usage = []
    for rollout in (home / "sessions").rglob("*.jsonl"):
        for line in rollout.read_text().splitlines():
            record = json.loads(line)
            if record.get("type") == "event_msg":
                event = record["payload"]
                if event.get("type") == "token_count" and event.get("info"):
                    usage.append(event["info"]["last_token_usage"])
    if case in UNCOUNTED:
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
    if case in EXTRAS:
        # The first answer's report counts too, with the larger total.
        require(
            usage[0]["input_tokens"] == 30
            and usage[0]["output_tokens"] == 7
            and usage[0]["total_tokens"] == 45
            and usage[0]["reasoning_output_tokens"] == 8,
            "usage of a stream with extras",
            str(usage),
        )
    first, second = server.requests
    fields = {"model", "messages", "tools", "stream", "n"}
    if case != "usage-off":
        fields.add("stream_options")
        require(first["stream_options"] == {"include_usage": True}, "usage", case)
    if not server.hosted:
        # Only a server of the user's own is asked how far it is with the prompt.
        fields.add("return_progress")
    require(
        set(first) == fields
        and first["stream"]
        and first["n"] == 1
        and first["model"] == "fixture-model"
        and first["tools"] == second["tools"]
        and first["messages"][0]["role"] == "system"
        and (server.hosted or first["messages"][1]["role"] == "user")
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
        == {
            "role": "assistant",
            "content": "Checking.",
            **RETURNED.get(case, {}),
            "tool_calls": calls,
        },
        "history",
        f"{case}: {str(group)[:900]}",
    )
    if case in EXTRAS:
        check_thought_saved(home, case, case)
    for call, result in zip(calls, group[1:], strict=True):
        require(
            result["role"] == "tool" and result["tool_call_id"] == call["id"],
            "tool result",
            case,
        )
    if case in REFUSED:
        # The group check answers every call, and says it of the wrong one.
        told = [result["content"] for result in group[1:]]
        wrong = [text for text in told if REASONS[case] in text]
        held = "not run because another call in this group is invalid"
        require(
            len(wrong) == 1
            and sum(text.startswith(held) for text in told) == len(told) - 1
            and all(RESEND in text for text in told),
            "refused group",
            str(told),
        )
    elif case == "wide-batch":
        for i, result in enumerate(group[1:]):
            require(
                "exited with code 0" in result["content"]
                # The last result of the step ends with the meter.
                and (unmetered(result["content"]) if i == len(calls) - 1 else result["content"])
                .splitlines()[-1]
                == WIDE_LETTERS[: i + 1]
                and records[i]["payload"]["arguments"]
                == calls[i]["function"]["arguments"]
                and records[i + len(calls)]["payload"]["output"] == result["content"],
                "wide batch order or journal mismatch",
                str(result),
            )
    elif case == "read":
        require(
            sorted(tool["function"]["name"] for tool in first["tools"])
            == ["apply_patch", "checkpoint", "exec_command", "read", "wait_command"]
            and unmetered(group[1]["content"]) == "2\t    return n - 1\n[End of file]",
            "read",
            str(group[1]),
        )
    elif denied:
        denial = group[1]["content"].lower()
        staged = subprocess.run(
            ["git", "diff", "--cached", "--name-only"],
            cwd=cwd,
            env=env,
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        # Judge the denial by its effect: the wording differs between systems.
        # The worktree was already compared with its snapshot above.
        require(
            "exited with code 0" not in denial
            and DENIED[case][1] in denial
            and "allowed.txt" not in denial
            and not staged,
            "inspection write was not denied",
            denial,
        )
    elif case != "patch" and case not in INSPECTIONS:
        require("café\nline 2" in group[1]["content"], "unicode", str(group[1]))
    if case == "batch":
        require("second" in group[2]["content"], "interleaved result", case)
    if case == "mended":
        # What ran and what went back is what is saved too.
        (path,) = (home / "sessions").rglob("*.jsonl")
        saved = [own["payload"].get("arguments") for own in journal_records(path.read_text())]
        require(
            saved == [calls[0]["function"]["arguments"], None]
            and "\\d" in group[1]["content"],
            "mended arguments",
            f"{saved} {group[1]}",
        )
    check_trajectory(cli, env, thread, case, prompt, calls, group[1:])
    require(run(thread) == thread and len(server.requests) == 3, "resume", case)
    replay = server.requests[-1]["messages"]
    require(
        any(replay[i : i + len(group)] == group for i in range(len(replay)))
        and {"role": "assistant", "content": "OK"} in replay,
        "cold replay",
        case,
    )
    if case in EXTRAS:
        check_thought_saved(home, f"resumed {case}", case)
    if case == "wide-batch":
        require(
            journal_records(path.read_text()) == records
            and [m for m in replay if m.get("tool_calls") or m["role"] == "tool"]
            == group
            and all("parallel_tool_calls" not in request for request in server.requests)
            and "tool_journal" not in str(server.requests),
            "wide batch repeated or changed on resume",
            case,
        )
    verify(cwd, before, fixed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument(
        "--case",
        choices=(
            *CASES,
            *INSPECTIONS,
            "untrusted-ca",
            "compact",
            "compact-thinking",
            "terminal",
            "breaks",
            "outlasted",
            "picture",
        ),
    )
    args = parser.parse_args()
    cli = Cli(str(args.binary.resolve()), "skel")
    with (
        tempfile.TemporaryDirectory() as certs,
        ThreadingHTTPServer(("127.0.0.1", 0), ChatFixture) as server,
    ):
        server.tls = fixture_tls(Path(certs))
        server.ca = Path(certs) / "ca.pem"
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            for route in ("hosted", "device"):
                server.hosted = route == "hosted"
                tls_cases = ("untrusted-ca",) if server.hosted else ()
                inspections = () if server.hosted else INSPECTIONS
                for case in (*tls_cases, *inspections, *CASES):
                    if args.case and case != args.case:
                        continue
                    with tempfile.TemporaryDirectory() as tmp:
                        check(cli, server, case, Path(tmp).resolve())
                        print(f"{route} Chat {case} passed")
                for name in ("compact", "compact-thinking"):
                    if server.hosted or args.case not in (None, name):
                        continue
                    with tempfile.TemporaryDirectory() as tmp:
                        count, peak = check_compaction(
                            cli, server, Path(tmp).resolve(), name != "compact"
                        )
                        print(
                            f"device Chat {name} passed with {count} compactions"
                            f" and a peak of {peak} of {WINDOW} reported tokens"
                        )
                if args.case in (None, "picture"):
                    # A model that Skel knows is shown them by a hosted service. On a server of the
                    # user's own the build may lack vision, so there the profile has to say so.
                    known = "deepseek-ai/DeepSeek-V4.1-Flash"
                    yes, no = (f"[skel]\nimages = {own}\n" for own in ("true", "false"))
                    for model, said, shown in (
                        (known, "", server.hosted),
                        (known, yes, True),
                        (known, no, False),
                        ("fixture-model", "", False),
                        ("fixture-model", yes, True),
                    ):
                        with tempfile.TemporaryDirectory() as tmp:
                            place = Path(tmp).resolve()
                            check_picture(cli, server, place, model, said, shown)
                    print(f"{route} Chat picture passed")
                if not server.hosted and args.case in (None, "terminal"):
                    with tempfile.TemporaryDirectory() as tmp:
                        check_terminal(cli, server, Path(tmp).resolve())
                        print("device Chat terminal passed")
                if not server.hosted and args.case in (None, "breaks"):
                    with tempfile.TemporaryDirectory() as tmp:
                        check_broken(cli, server, Path(tmp).resolve())
                        print("device Chat breaks passed in the terminal and the window")
                if not server.hosted and args.case in (None, "outlasted"):
                    with tempfile.TemporaryDirectory() as tmp:
                        check_outlasted(cli, server, Path(tmp).resolve())
                        print("device Chat outlasted passed")
        finally:
            server.shutdown()
