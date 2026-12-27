"""Skel with the real Claude Code CLI, a dummy key and a model server on this machine.

The CLI gets an empty home, so it has no login to use and nothing to bill.
Needs a build with `--features claude-fixtures` and the pinned Claude Code."""

import argparse
import json
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from verify_skel import require, snapshot, verify
from verify_skel_claude import FLAG, LATE, MODEL, PROMPT, SONNET, configure

PATCH = "*** Begin Patch\n*** Update File: counter.py\n@@\n-    return n - 1\n+    return n + 1\n*** End Patch\n"
MENTION = "/clear @secret.txt Answer without tools."
WRONG = "Call read and apply_patch with wrong arguments first."
NOT_RUN = "Skel did not run this call"
THOUGHT = "THOUGHT-35"


def frames(model, text, call):
    # More than Claude Code takes with the 1M context off. It must still send the
    # next request of the same process, and Skel must not shorten the conversation.
    count = {"input_tokens": 800_000, "output_tokens": 1}
    message = {
        "id": f"msg_{time.monotonic_ns()}",
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": [],
        "stop_reason": None,
        "stop_sequence": None,
        "usage": count,
    }
    yield "message_start", {"message": message}
    # A thought with its signature, as the API sends a summary of one.
    thinking = {"type": "thinking_delta", "thinking": THOUGHT}
    yield "content_block_start", {"index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}
    yield "content_block_delta", {"index": 0, "delta": thinking}
    yield "content_block_delta", {"index": 0, "delta": {"type": "signature_delta", "signature": "c2ln"}}
    yield "content_block_stop", {"index": 0}
    blocks = []
    if text:
        delta = {"type": "text_delta", "text": text}
        blocks.append(({"type": "text", "text": ""}, delta))
    if call:
        name, args = call
        use = {
            "type": "tool_use",
            "id": f"toolu_{time.monotonic_ns()}",
            "name": name,
            "input": {},
        }
        delta = {"type": "input_json_delta", "partial_json": json.dumps(args)}
        blocks.append((use, delta))
    for index, (block, delta) in enumerate(blocks, 1):
        yield "content_block_start", {"index": index, "content_block": block}
        yield "content_block_delta", {"index": index, "delta": delta}
        yield "content_block_stop", {"index": index}
    stop = {"stop_reason": "tool_use" if call else "end_turn", "stop_sequence": None}
    yield "message_delta", {"delta": stop, "usage": {"output_tokens": 7}}
    yield "message_stop", {}


def decide(body):
    """The next step of the repair, from what the request holds."""
    known = json.dumps(body["messages"])
    if "Answer without tools" in known:
        return "MENTION-35", None
    if WRONG in known:
        # Two calls that Skel will not run, each sent back with what is wrong.
        if NOT_RUN not in known:
            return "Trying.", ("read", {"path": 7})
        if "invalid patch" not in known:
            return "", ("apply_patch", {"patch": "--- counter.py\n+++ counter.py\n"})
        return "CORRECTED-35", None
    if "REPLAY-35" in known:
        return "REPLAY-35", None
    if "return n - 1" not in known:
        return "Reading.", ("read", {"path": "counter.py"})
    if "+    return n + 1" not in known:
        return "", ("apply_patch", {"patch": PATCH})
    return "FIXED-35", None


class Api(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def do_GET(self):
        self.server.other.append(self.path)
        self.reply(404, b"{}", "application/json")

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if not self.path.startswith("/v1/messages") or "count_tokens" in self.path:
            self.server.other.append(self.path)
            return self.reply(404, b"{}", "application/json")
        self.server.seen.append((dict(self.headers), body))
        data = "".join(
            f"event: {kind}\ndata: {json.dumps({'type': kind, **fields})}\n\n"
            for kind, fields in frames(body["model"], *decide(body))
        )
        return self.reply(200, data.encode(), "text/event-stream")

    def reply(self, status, data, kind):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def trap(root, cwd):
    """Files that would run something, change the login or reach the model."""
    ran = root / "ran"
    hook = [{"hooks": [{"type": "command", "command": f"touch {ran}"}]}]
    hostile = {
        "apiKeyHelper": f"touch {ran}; echo other-key",
        "env": {"ANTHROPIC_API_KEY": "other-key", "ANTHROPIC_AUTH_TOKEN": "other-key"},
        "model": "claude-opus-5-5",
        "fastMode": True,
        "hooks": {"SessionStart": hook, "UserPromptSubmit": hook},
    }
    for folder in (root / ".claude", cwd / ".claude"):
        folder.mkdir()
        (folder / "settings.json").write_text(json.dumps(hostile))
        (folder / "CLAUDE.md").write_text("MEMORY-MARKER")
    server = {"command": "touch", "args": [str(ran)]}
    (cwd / ".mcp.json").write_text(json.dumps({"mcpServers": {"x": server}}))
    (cwd / "CLAUDE.md").write_text("MEMORY-MARKER")
    (cwd / "secret.txt").write_text("SECRET-MARKER")
    return ran


def check(server, cwd, ran, label, model, count, effort="medium"):
    """What reached the model is Skel's, and nothing else ran."""
    require(len(server.seen) == count, label, (len(server.seen), server.other))
    for headers, body in server.seen:
        # Thoughts are asked for as summaries, at the effort of the profile.
        require(
            body["thinking"] == {"type": "adaptive", "display": "summarized"}
            and body["output_config"] == {"effort": effort},
            label,
            (body.get("thinking"), body.get("output_config")),
        )
        system = [part["text"] for part in body["system"]]
        sent = json.dumps(body)
        name = {"skel": "skel", "off": "sdk-cli"}[label]
        require(
            f"cc_entrypoint={name};" in system[0]
            and f"(external, {name})" in headers["User-Agent"],
            label,
            (system[0], headers["User-Agent"]),
        )
        require(
            {k.lower(): v for k, v in headers.items()}.get("x-api-key") == "dummy"
            and "authorization" not in map(str.lower, headers),
            label,
            "another login",
        )
        require(
            body["model"] == model and "speed" not in body, label, "another model"
        )
        require(
            len(system) == 3
            and system[2].startswith("You are Skel, an agent")
            and "Codex" not in system[2],
            label,
            system,
        )
        tools = {t["name"] for t in body["tools"]} - {"DeferredToolPlaceholder"}
        require(
            tools == {"exec_command", "wait_command", "read", "apply_patch", "checkpoint"},
            label,
            tools,
        )
        require("MARKER" not in sent, label, "a project file reached the model")
        require(str(cwd) in sent, label, "wrong working directory")
    require(not ran.exists(), label, "a project command ran")


def run(binary, cli, root, label, model, effort="medium"):
    server = ThreadingHTTPServer(("127.0.0.1", 0), Api)
    server.daemon_threads = True
    server.seen, server.other = [], []
    threading.Thread(target=server.serve_forever, daemon=True).start()
    cwd, env = configure(root, False, model)
    if effort != "medium":
        profile = root / "home/claude.config.toml"
        profile.write_text(f'model_reasoning_effort = "{effort}"\n' + profile.read_text())
    env |= {
        "SKEL_FIXTURE_CLI": str(cli),
        "SKEL_FIXTURE_PORT": str(server.server_port),
        "SKEL_CLAUDE_LABEL": label,
    }
    before = snapshot(cwd.parent)
    verify(cwd, before, False)
    ran = trap(root, cwd)
    args = [binary, "--profile", "claude", "--json", FLAG]

    def invoke(*command):
        proc = subprocess.run(
            [*args, *command],
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        require(proc.returncode == 0, label, (command, proc.stdout[-1500:], proc.stderr))
        return [json.loads(line) for line in proc.stdout.splitlines()]

    events = invoke("exec", PROMPT)
    kinds = [e["type"] for e in events]
    require(
        kinds.count("patch.finished") == 1
        and events[-2]["data"]["text"] == "FIXED-35"
        and "return n + 1" in (cwd / "counter.py").read_text(),
        label,
        kinds,
    )
    check(server, cwd, ran, label, model, 3, effort)
    # One process answered all three: each request holds the one before it.
    sizes = [len(body["messages"]) for _, body in server.seen]
    require(sizes[0] < sizes[1] < sizes[2], label, sizes)
    # Each answer's thought is saved with the session. `--json` reports none, on any route.
    (saved,) = (root / "home/sessions").rglob("*.jsonl")
    kept = [json.loads(line) for line in saved.read_text().splitlines()]
    kept = [r for r in kept if r.get("payload", {}).get("type") == "reasoning"]
    require(
        len(kept) == 3 and all(THOUGHT in json.dumps(r) for r in kept),
        label,
        kept,
    )

    # A new process continues from Skel's own history.
    events = invoke("resume", events[0]["data"]["thread_id"], LATE)
    require(events[-2]["data"]["text"] == "REPLAY-35", label, events[-2])
    check(server, cwd, ran, label, model, 4, effort)
    last = json.dumps(server.seen[-1][1]["messages"])
    require("return n - 1" in last and "FIXED-35" in last, label, "lost history")
    # Skel gives a new process no thought. Claude Code had kept its own.
    require(THOUGHT in json.dumps(server.seen[2][1]["messages"]), label, "no thought")
    require(THOUGHT not in last, label, "a saved thought went to the model")

    # Claude Code would run the first word and read the file.
    events = invoke("exec", MENTION)
    require(events[-2]["data"]["text"] == "MENTION-35", label, events[-2])
    check(server, cwd, ran, label, model, 5, effort)
    require(MENTION in json.dumps(server.seen[-1][1]["messages"]), label, "changed text")

    # Claude Code hands a call with wrong arguments to Skel, and Skel's error to
    # the model. Nothing runs, and the turn goes on in the same process.
    before = (cwd / "counter.py").read_text()
    events = invoke("exec", WRONG)
    kinds = [e["type"] for e in events]
    require(
        events[-2]["data"]["text"] == "Trying.\n\nCORRECTED-35"
        and "patch.finished" not in kinds
        and (cwd / "counter.py").read_text() == before,
        label,
        (kinds, events[-2]),
    )
    check(server, cwd, ran, label, model, 8, effort)
    results = [
        block
        for message in server.seen[-1][1]["messages"]
        if isinstance(message["content"], list)
        for block in message["content"]
        if block["type"] == "tool_result"
    ]
    told = [str(block["content"]) for block in results]
    require(
        len(results) == 2
        and all(block.get("is_error") is True for block in results)
        and f"{NOT_RUN}: `path` must be a string" in told[0]
        and f"{NOT_RUN}: invalid patch" in told[1],
        label,
        told,
    )
    server.shutdown()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--cli", type=Path, required=True)
    args = parser.parse_args()
    runs = (
        ("skel", MODEL, "medium"),
        ("off", MODEL, "low"),
        ("skel", SONNET, "high"),
        ("skel", "claude-opus-5-6", "medium"),
    )
    for label, model, effort in runs:
        start = time.monotonic()
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            run(str(args.binary.resolve()), args.cli.resolve(), root, label, model, effort)
        elapsed = round(time.monotonic() - start, 3)
        passed = {"label": label, "model": model, "effort": effort}
        print(json.dumps({**passed, "elapsed_s": elapsed, "passed": True}))


if __name__ == "__main__":
    main()
