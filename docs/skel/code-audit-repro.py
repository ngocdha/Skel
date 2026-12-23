"""Reproduce the Skel code audit from the repository root, using only local fixtures.

Use Python 3.11 or newer. Run with python3 -B docs/skel/code-audit-repro.py [path/to/skel].
Print observations, including controls. A successful run means the probes ran.
"""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path("scripts").resolve()))
from probe_agent_profile import Cli, Fixture, fixture_config, fixture_env
from verify_agent_routes import listener
from verify_skel import BROKEN, PATCH, checkout, snapshot, verify
from verify_skel_recovery import WINDOW, results_for, step

READ = ("a", "read", {"path": "note.txt"})
SECOND = ("b", "read", {"path": "second.txt"})
WRITE = (
    "effect",
    "exec_command",
    {"cmd": "printf done > audit-marker", "login": False},
)
BOTH = [
    "valid",
    "negative-offset",
    "zero-limit",
    "unknown",
    "null-path",
    "empty",
    "spaces",
    "denied",
    "denied-disconnect",
    "drift",
]
RESPONSES = [
    "interrupted",
    "token-limit",
    "unfinished-call",
    "unfinished-response",
    "wrong-id",
    "bad-item",
    "bad-frame",
    "missing-id",
    "duplicate-id",
    "malformed-args",
    "interleaved",
    "unfinished-message",
    "summary-interrupted",
    "summary-unfinished",
    "partial-retry",
]


def emit(chat, case, n):
    if n == 2 and case == "denied-disconnect":
        return step(chat, n, "", [], complete=False)
    if n == 2 and case in ("drift", "summary-interrupted", "summary-unfinished"):
        payload = step(chat, n, "SUMMARY_PART", [])
    elif n > 1:
        return step(chat, n, "OK", [])
    elif case in ("drift", "summary-interrupted", "summary-unfinished"):
        return step(chat, n, "Reading.", [READ], 13000)
    elif case in ("empty", "spaces", "unfinished-message"):
        payload = step(chat, n, {"empty": "", "spaces": "   "}.get(case, "PART"), [])
    elif case.startswith("denied"):
        return step(
            chat, n, "", [("patch", "exec_command", {"cmd": PATCH, "login": False})]
        )
    elif case == "partial-retry":
        return step(chat, n, "PARTIAL", [WRITE], complete=False)
    elif case == "interleaved":
        payload = step(chat, n, "BETWEEN", [READ, SECOND])
    else:
        second = {
            "negative-offset": ("b", "read", {"path": "note.txt", "offset": -1}),
            "zero-limit": ("b", "read", {"path": "note.txt", "limit": 0}),
            "null-path": ("b", "read", {"path": None}),
            "unknown": ("b", "not_a_tool", {}),
            "duplicate-id": ("effect", "read", {"path": "note.txt"}),
            "missing-id": SECOND,
            "bad-item": SECOND,
            "bad-frame": SECOND,
            "malformed-args": SECOND,
        }.get(case)
        payload = step(chat, n, "", [WRITE] + ([second] if second else []))
    if chat:
        return payload
    frames = [json.loads(f[6:]) for f in payload.split(b"\n\n") if f]
    if case in ("interrupted", "summary-interrupted", "token-limit"):
        reason = "max_output_tokens" if case == "token-limit" else "interrupted"
        frames[-1]["type"] = "response.incomplete"
        frames[-1]["response"].update(
            status="incomplete", incomplete_details={"reason": reason}
        )
    if case in ("unfinished-call", "unfinished-message", "summary-unfinished"):
        frames[1]["item"]["status"] = "incomplete"
    if case == "unfinished-response":
        frames[-1]["response"]["status"] = "incomplete"
    if case == "wrong-id":
        frames[-1]["response"]["id"] = "resp_other"
    if case == "bad-item":
        frames[2]["item"]["name"] = None
    if case == "missing-id":
        del frames[2]["item"]["call_id"]
    if case == "malformed-args":
        frames[2]["item"]["arguments"] = "{"
    if case == "interleaved":
        frames[1], frames[2] = frames[2], frames[1]
    data = [json.dumps(f).encode() for f in frames]
    if case == "bad-frame":
        data[2] = b'{"type":"response.output_item.done","item":'
    return b"".join(b"data: " + frame + b"\n\n" for frame in data)


class AuditServer(Fixture):
    def do_POST(self):
        server = self.server
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server.requests.append(request)
        n = len(server.requests)
        case = server.case
        body = emit("messages" in request, case, n)
        suffix = (
            b": trailing keepalive\n\n" if n == 1 and case.startswith("tail-") else b""
        )
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(body) + len(suffix)))
        self.end_headers()
        if suffix and case == "tail-split":
            self.wfile.write(body)
            self.wfile.flush()
            time.sleep(0.15)
            try:
                self.wfile.write(suffix)
            except (BrokenPipeError, ConnectionResetError):
                pass
        else:
            self.wfile.write(body + suffix)


def check(server, cli, chat, case, root):
    server.case, server.requests = case, []
    env = fixture_env(root)
    cwd, home = root / "work", root / "home"
    (cwd / "note.txt").write_text("RESULT_ORIGINAL")
    (cwd / "second.txt").write_text("RESULT_SECOND")
    (cwd / "counter.py").write_text(BROKEN)
    policy = (
        ("read-only", "on-request")
        if case.startswith("denied")
        else ("workspace-write", "never")
    )
    config = WINDOW + fixture_config(server, "fixture-model", *policy)
    if chat:
        config = config.replace('"responses"', '"chat"')
    if case == "partial-retry":
        config = config.replace("max_retries = 0", "max_retries = 1")
    (home / "config.toml").write_text(config)
    (home / "freehand.config.toml").write_text("")

    def run(thread=None):
        initial = len(server.requests)
        proc = subprocess.run(
            cli.args("Return OK.", resume=thread),
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            text=True,
            capture_output=True,
            timeout=15,
        )
        events = [json.loads(line) for line in proc.stdout.splitlines()]
        requests = server.requests[initial:]
        if thread is None and (not requests or not events):
            raise RuntimeError(proc.stderr)
        last = requests[-1] if requests else {}
        detail = []
        if case == "interleaved":
            for item in last.get("input", []):
                if "BETWEEN" in str(item):
                    detail.append("BETWEEN")
                elif "call_id" in item:
                    detail.append(
                        item["call_id"]
                        + ("-result" if "output" in item["type"] else "")
                    )
        if case.startswith("summary-"):
            detail.append(f"summary_replayed={'SUMMARY_PART' in str(last)}")
        if case.startswith("denied"):
            detail.append(f"declined={'Denied unattended' in proc.stderr}")
            if (cwd / "counter.py").read_text() != BROKEN:
                raise RuntimeError("unexpected counter edit")
        if case == "drift" or len(results_for(last)) > 1:
            detail.append(str(results_for(last)[-1:])[:110])
        print(
            "chat" if chat else "responses",
            case,
            "resume" if thread else "exec",
            proc.returncode,
            events[-1]["type"] if events else "startup-error",
            f"requests={len(requests)}",
            f"marker={(cwd / 'audit-marker').exists()}",
            [e["data"]["text"] for e in events if e["type"] == "message"],
            *detail,
            flush=True,
        )
        return events[0]["data"]["thread_id"] if events else None

    thread = run()
    if case == "drift":
        (path,) = (home / "sessions").rglob("*.jsonl")
        rows = [json.loads(line) for line in path.read_text().splitlines()]
        (cp,) = [r["payload"] for r in rows if r["type"] == "compacted"]
        (result,) = [
            i for i in cp["replacement_history"] if i["type"] == "function_call_output"
        ]
        original = json.dumps(result["output"])
        assert "RESULT_ORIGINAL" in original
        result["output"] = json.loads(
            original.replace("RESULT_ORIGINAL", "RESULT_DIFFERENT")
        )
        path.write_text("".join(json.dumps(row) + "\n" for row in rows))
    if (
        case in ("drift", "interleaved", "summary-interrupted")
        and len(server.requests) > 1
    ):
        run(thread)


def offline(cli, root):
    env = fixture_env(root)
    cwd = checkout(root, env)
    before = snapshot(cwd.parent)
    notes = cwd / "notes.txt"
    notes.chmod(0o755)
    for change in ["mode", "symlink"]:
        if change == "symlink":
            notes.chmod(0o644)
            notes.rename(root / "saved")
            notes.symlink_to(root / "saved")
        try:
            verify(cwd, before, False)
        except (AssertionError, RuntimeError) as exc:
            print("verifier", change, "rejected", str(exc)[:80])
        else:
            print("verifier", change, "accepted")
    invalid = root / ".codex" / "child"
    proc = subprocess.run(
        [cli.binary, "--help"],
        cwd=cwd,
        env={**env, "SKEL_HOME": str(invalid)},
        capture_output=True,
        text=True,
        timeout=5,
    )
    print(
        "invalid home",
        proc.returncode,
        f"created={invalid.exists()}",
        proc.stderr.strip(),
    )
    directory = root / "home" / "chatgpt-auth"
    directory.mkdir(mode=0o700)
    path = directory / "siwc.json"
    account = dict(
        client_id="oaiapp_demo",
        subject="synthetic",
        credentials=dict(
            id_token="fake",
            access_token="fake",
            refresh_token=None,
            expires_at=4102444800,
            scopes=["chatgpt.tokens.use.direct"],
        ),
    )
    path.write_text(
        json.dumps(
            dict(
                ext_agent_host_id="urn:uuid:9bd730c4-e864-4195-a507-905f0e144790",
                active="default",
                accounts={"default": account},
            )
        )
    )
    path.chmod(0o600)
    for args in [["logout"], ["login", "status"]]:
        proc = subprocess.run(
            [cli.binary, "--profile", "chatgpt", *args],
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=6,
        )
        print(
            *args,
            proc.returncode,
            repr(proc.stderr),
            "cleared=",
            json.loads(path.read_text())["accounts"]["default"]["credentials"] is None,
        )


if __name__ == "__main__":
    binary = Path(
        sys.argv[1] if len(sys.argv) > 1 else "codex-rs/target/debug/skel"
    ).resolve()
    cli = Cli(str(binary), "skel")
    with binary.open("rb") as file:
        print("sha256", hashlib.file_digest(file, "sha256").hexdigest())
    with tempfile.TemporaryDirectory() as temp:
        offline(cli, Path(temp))
    with listener(AuditServer) as server:
        for chat, cases in [
            (True, BOTH + ["tail-together", "tail-split"]),
            (False, BOTH + RESPONSES),
        ]:
            for case in cases:
                with tempfile.TemporaryDirectory() as temp:
                    check(server, cli, chat, case, Path(temp))
