"""Exercise a hosted Responses provider on a local TLS stand-in for DeepSeek's API."""

import argparse
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

from probe_agent_profile import asks_for_summary, encode, fixture_env
from qualify_skel_deepseek import MODEL
from qualify_skel_deepseek import run as run_trial
from verify_agent_routes import listener
from verify_skel import (
    CHECK,
    PATCH,
    PROMPT,
    check_temperature,
    checkout,
    require,
    snapshot,
    verify,
)
from verify_skel_chat import ChatFixture, fixture_tls

TOKEN = "synthetic-deepseek-only"
OTHER = "synthetic-other-only"
THOUGHT = "fixture reasoning for step "
# The example profile names its provider and its key variable after the service. A
# profile from before 27 December 2026 has the first names: see the "first-names" case.
KEY, FIRST_KEY = "DEEPSEEK_API_KEY", "HOSTED_RESPONSES_API_KEY"
SECRETS = [KEY, FIRST_KEY, "OPENAI_API_KEY", "HOSTED_CHAT_API_KEY"]
COMMANDS = [
    PATCH,
    'test -z "' + "".join(f"${{{name}+x}}" for name in SECRETS) + '" && ' + CHECK,
]
STATUS = {"unauthorized": 401, "bad-request": 400, "outage": 503, "redirect": 307}


def stream(index, answer="OK", *, probe=False, compact=False):
    thought = {"type": "reasoning_text", "text": f"{THOUGHT}{index}"}
    reasoning = {"type": "reasoning", "id": f"rs_{index}", "summary": []}
    if not probe and index <= len(COMMANDS):
        item = {
            "type": "function_call",
            "id": f"fc_{index}",
            "call_id": f"call_{index}",
            "name": "exec_command",
            "arguments": json.dumps({"cmd": COMMANDS[index - 1]}),
        }
    else:
        item = {
            "type": "message",
            "id": f"msg_{index}",
            "role": "assistant",
            "content": [{"type": "output_text", "text": answer}],
        }
    response = {"id": f"resp_{index}"}
    usage = {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
    events = [
        {"type": "response.created", "response": response},
        {"type": "response.in_progress", "response": response},
        {"type": "response.output_item.added", "item": {**reasoning, "content": []}},
        {
            "type": "response.reasoning_text.delta",
            "item_id": reasoning["id"],
            "content_index": 0,
            "delta": thought["text"],
        },
        {
            "type": "response.output_item.done",
            "item": {**reasoning, "content": [thought]},
        },
        {"type": "response.output_item.done", "item": item},
        {"type": "response.completed", "response": {**response, "usage": usage}},
    ]
    if compact:
        # Non-thinking trial. Cross the post-turn threshold on the repair,
        # then again on resume to exercise the second checkpoint.
        events = [events[0], events[1], events[-2], events[-1]]
        usage.update(input_tokens=5000, total_tokens=5001)
    # DeepSeek ends with response.completed and never sends [DONE].
    return b"".join(
        f"event: {event['type']}\n".encode()
        + b"data: "
        + encode({**event, "sequence_number": number})
        + b"\n\n"
        for number, event in enumerate(events)
    )


class DeepSeek(ChatFixture):
    # The CONNECT listener never resolves this name or forwards connections.
    host = "api.deepseek.com"

    def do_GET(self):
        self.send_error(404)

    def do_POST(self):
        server = self.server
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server.requests.append(request)
        unsupported = any(
            tool["type"] == "custom" and tool["name"] != "apply_patch"
            for tool in request["tools"]
        )
        status = STATUS.get(server.case, 400 if unsupported else 200)
        if status == 200:
            answer = "OK"
            if server.case.startswith("trial-"):
                match = re.search(
                    r"(?:Reply with only |Remember the ticket )([a-f0-9]{12})",
                    json.dumps(request["input"]),
                )
                if match:
                    answer = match[1]
            mime = "text/event-stream"
            payload = stream(
                len(server.requests),
                "Repair completed." if asks_for_summary(request) else answer,
                probe=server.case == "trial-probe",
                compact=server.case == "trial-compact",
            )
        else:
            mime, payload = "application/json", b'{"error":{"message":"fixture error"}}'
        self.send_response(status)
        if status == 307:
            self.send_header("Location", "https://other.invalid/responses")
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def check_changed_profile(binary, server, env, cwd, home, thread, key, provider):
    """A saved conversation keeps its provider, address, key variable and model."""
    profile = home / "deepseek.config.toml"
    original = profile.read_text()
    (history,) = (home / "sessions").rglob("*.jsonl")
    before = history.read_bytes()
    attempts = len(server.attempts)
    renamed = original.replace(f'"{provider}"', '"renamed"')
    renamed = renamed.replace(f"model_providers.{provider}", "model_providers.renamed")
    for text, why in (
        (
            original.replace("api.deepseek.com", "other.invalid"),
            "Changed: server address",
        ),
        (original.replace(MODEL, "other-model"), "Changed: model"),
        # Another variable may hold another account's key, or another service's.
        (
            original.replace(f'"{key}"', '"MOVED_API_KEY"'),
            "Changed: credential source",
        ),
        # A provider of another name does not take the first name's variable either.
        (
            renamed,
            "Changed: provider" if key == KEY else "this service and no other",
        ),
    ):
        require(text != original, why, "profile not changed")
        profile.write_text(text)
        proc = subprocess.run(
            [binary, "--profile", "deepseek", "--json", "resume", thread, "Continue."],
            env={**env, "MOVED_API_KEY": OTHER},
            cwd=cwd,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
        profile.write_text(original)
        require(
            proc.returncode == 2
            and not proc.stdout
            and why in proc.stderr
            and TOKEN not in proc.stderr
            and OTHER not in proc.stderr
            and len(server.attempts) == attempts
            and history.read_bytes() == before,
            "changed profile",
            (why, proc.stderr[-500:]),
        )


def check(binary, server, root, case, save):
    first = case == "first-names"
    key, other = (FIRST_KEY, KEY) if first else (KEY, FIRST_KEY)
    provider = "hosted_responses" if first else "deepseek"
    env = fixture_env(root)
    # Another service's key is exported too, as when two profiles share a shell.
    env.update(
        HTTPS_PROXY=f"http://127.0.0.1:{server.server_port}",
        HOSTED_CHAT_API_KEY=OTHER,
        OPENAI_API_KEY=OTHER,
        **{key: TOKEN, other: OTHER},
    )
    if case != "untrusted-ca":
        env["CODEX_CA_CERTIFICATE"] = str(server.ca)
    if case == "missing-key":
        del env[key]
    cwd = checkout(root, env)
    before = snapshot(cwd.parent)
    home = root / "home"
    temperature = 0 if case in ("repair", "bad-request", "outage") else None
    (home / "config.toml").write_text(
        f"responses.temperature = {temperature}" if temperature is not None else ""
    )
    example = Path(__file__).parents[1] / "docs/skel/deepseek.config.toml"
    example = example.read_text()
    require(
        'model_provider = "deepseek"' in example and f'env_key = "{KEY}"' in example,
        case,
        "the example profile no longer names its own provider and key",
    )
    if first:
        example = example.replace('"deepseek"', '"hosted_responses"')
        example = example.replace(
            "model_providers.deepseek", "model_providers.hosted_responses"
        )
        example = example.replace(KEY, FIRST_KEY)
    (home / "deepseek.config.toml").write_text(
        example.replace('approval_policy = "on-request"', 'approval_policy = "never"')
        # The provider's table is the last one. One retry keeps the outage case short.
        + "stream_max_retries = 1\n"
        # These cases check the Phase 4 behavior, which the route no longer defaults to.
        + "\n[features]\nskel_tools = false\nskel_prompt = false\nskel_checkpoint = false\n"
    )
    server.case, server.rejected_tls = case, False
    server.requests, server.attempts = [], []

    def run(*args):
        proc = subprocess.run(
            [binary, "--profile", "deepseek", "--json", *args],
            env=env,
            cwd=cwd,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=90,
            check=False,
        )
        out = proc.stdout + proc.stderr
        require(TOKEN not in out and OTHER not in out, case, "credential in output")
        require((proc.returncode == 0) == repair, case, out[-900:])
        return [json.loads(line) for line in proc.stdout.splitlines()]

    repair = case in ("repair", "first-names")
    events = run("exec", PROMPT)
    verify(cwd, before, repair)
    if repair:
        require(len(server.requests) == 3, case, "unexpected request count")
        thread = events[0]["data"]["thread_id"]
        env[key] = TOKEN + "-rotated"
        run("resume", thread, "Confirm without changing files.")
        verify(cwd, before, True)
        require(len(server.requests) == 4, case, "unexpected resume count")
        check_changed_profile(binary, server, env, cwd, home, thread, key, provider)
        for number, request in enumerate(server.requests):
            items = request["input"]
            # No stored state: every request carries the whole history,
            # with the plain-text thinking the provider streamed earlier.
            thoughts = [
                part["text"]
                for item in items
                if item["type"] == "reasoning"
                for part in item.get("content") or []
            ]
            require(
                thoughts == [f"{THOUGHT}{i + 1}" for i in range(number)],
                case,
                ("thinking not returned", number, thoughts),
            )
            # Thinking stays directly before the call it led to.
            steps = [
                item["type"]
                for item in items
                if item["type"].startswith(("reasoning", "function_call"))
            ]
            group = ["reasoning", "function_call", "function_call_output"]
            expected = group * min(number, len(COMMANDS))
            expected += ["reasoning"] * max(0, number - len(COMMANDS))
            require(steps == expected, case, ("history order", number, steps))
            require(
                request["store"] is False
                and "previous_response_id" not in request
                and "client_metadata" not in request
                and any(PROMPT in str(item) for item in items),
                case,
                "history",
            )
        require("test_passed" in str(server.requests[-1]["input"]), case, "replay")
        (history,) = (home / "sessions").rglob("*.jsonl")
        text = history.read_text()
        route = json.loads(text.splitlines()[0])["payload"]["route"]
        require(
            route["provider"] == provider
            and route["base_url"] == "https://api.deepseek.com"
            and route["credential_source"] == f"env:{key}"
            and TOKEN not in text
            and OTHER not in text,
            case,
            ("route or secrets", route),
        )
        if save and not first:
            headers = [dict(h) for m, _, h, _ in server.attempts if m == "POST"]
            save.write_text(
                json.dumps({"requests": server.requests, "headers": headers}, indent=1)
            )
    elif case == "missing-key":
        # The other service's key is still exported, and is not sent in its place.
        require(not server.attempts, case, "connected without a key")
    elif case == "untrusted-ca":
        require(
            server.rejected_tls
            and not server.requests
            and events[-1]["type"] == "turn.failed"
            # Opening and the one stream retry. Neither may try another address.
            and len(server.attempts) == 2,
            case,
            ("TLS", len(server.attempts)),
        )
    else:
        count = len(server.requests)
        # One retry for an outage. A redirect retries the same address and is
        # never followed, which the CONNECT check below confirms.
        require(
            count == (2 if case in ("outage", "redirect") else 1)
            and events[-1]["type"] == "turn.failed",
            case,
            count,
        )
    for number, (method, path, headers, tls) in enumerate(server.attempts):
        require(OTHER not in str(headers), case, "other credentials")
        require("x-codex-turn-metadata" not in headers, case, "checkout metadata")
        if method == "CONNECT":
            require(
                not tls
                and path == f"{DeepSeek.host}:443"
                and "Authorization" not in headers,
                case,
                "proxy destination or auth",
            )
        else:
            require(
                tls
                and (method, path) == ("POST", "/responses")
                and headers.get("Authorization", "").startswith("Bearer " + TOKEN),
                case,
                (number, method, path),
            )
    require(
        TOKEN not in str(server.requests) and OTHER not in str(server.requests),
        case,
        "credentials in a request body",
    )
    check_temperature(server.requests, temperature, case)
    print(f"hosted Responses {case} passed ({len(server.requests)} POSTs)", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--save", type=Path, help="write the repair requests here")
    args = parser.parse_args()
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as certs, listener(DeepSeek) as server:
        server.hosted = True
        server.tls = fixture_tls(Path(certs), host=DeepSeek.host)
        server.ca = Path(certs) / "ca.pem"
        for case in ["repair", "first-names", *STATUS, "untrusted-ca", "missing-key"]:
            with tempfile.TemporaryDirectory() as temp:
                root = Path(temp).resolve()
                check(args.binary.resolve(), server, root, case, args.save)
        for case, temperature in [
            ("trial-probe", None),
            ("trial-probe", 0.0),
            ("trial-repair", 0.0),
            ("trial-compact", 0.0),
            # The same repair with the meter on every step and `checkpoint` declared.
            ("trial-meter", 0.0),
        ]:
            server.case = case
            repair = case != "trial-probe"
            compact = case == "trial-compact"
            effort = "none" if compact else "high"
            server.requests, server.attempts = [], []
            with tempfile.TemporaryDirectory() as temp:
                run_trial(
                    args.binary.resolve(),
                    Path(temp).resolve(),
                    TOKEN,
                    temperature,
                    repair,
                    effort=effort,
                    compact=compact,
                    fixture=server,
                    skel_checkpoint=case == "trial-meter",
                )
            declared = ["checkpoint" in str(r["tools"]) for r in server.requests]
            require(
                declared == [case == "trial-meter"] * len(declared),
                case,
                "checkpoint declared with the wrong setting",
            )
            require(
                [not asks_for_summary(r) for r in server.requests]
                == (
                    [True, True, True, False, True, False]
                    if compact
                    else [True] * (4 if repair else 1)
                ),
                case,
                "unexpected generation or summary request",
            )
            require(
                all(r["reasoning"]["effort"] == effort for r in server.requests),
                case,
                "reasoning changed",
            )
            check_temperature(server.requests, temperature, server.case)
            require(TOKEN not in str(server.requests), server.case, "credential leak")
