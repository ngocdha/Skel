"""Exercise built-in Responses using a local TLS terminator and a disposable auth file."""

import argparse
import json
import ssl
import subprocess
import tempfile
from pathlib import Path

from probe_agent_profile import fixture_env, reply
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

TOKEN = "synthetic-responses-only"
OTHER = "synthetic-claude-only"


# An unattended run asks for two minutes after a 503. Core's tests check that with a clock of their own.
STATUS = {"unauthorized": 401, "bad-request": 400, "outage": 502, "redirect": 307}


class HostedResponses(ChatFixture):
    # The CONNECT listener never resolves this name or forwards connections.
    host = "api.openai.com"

    def do_GET(self):
        # Refuse upgrades to exercise the built-in HTTP fallback. Python answers as
        # HTTP/1.0 by default. A WebSocket client takes that for a broken handshake,
        # never sees the 426 and tries again for three seconds.
        self.protocol_version = "HTTP/1.1"
        self.send_error(426)

    def do_POST(self):
        server = self.server
        if self.path != "/v1/responses" or not isinstance(
            self.connection, ssl.SSLSocket
        ):
            self.send_error(400)
            return
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server.requests.append(request)
        index = len(server.requests)
        if server.case in STATUS:
            self.send_response(STATUS[server.case])
            if server.case == "redirect":
                self.send_header("Location", "https://other.invalid/v1/responses")
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"error":{"message":"fixture error"}}')
            return
        commands = [
            PATCH,
            'test -z "${CLAUDE_CODE_OAUTH_TOKEN+x}${ANTHROPIC_API_KEY+x}${ANTHROPIC_AUTH_TOKEN+x}${OPENAI_API_KEY+x}" && '
            + CHECK,
        ]
        if index <= len(commands):
            payload = reply(
                True,
                index,
                call_id=f"call_{index}",
                arguments={"cmd": commands[index - 1]},
            )
        else:
            payload = reply(False, index)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def responses_config(server, env, sandbox, approval, *, trust_ca=True):
    env.update(
        HTTPS_PROXY=f"http://127.0.0.1:{server.server_port}",
        CLAUDE_CODE_OAUTH_TOKEN=OTHER,
        ANTHROPIC_API_KEY=OTHER,
        ANTHROPIC_AUTH_TOKEN=OTHER,
    )
    if trust_ca:
        env["CODEX_CA_CERTIFICATE"] = str(server.ca)
    home = Path(env["SKEL_HOME"])
    (home / "auth.json").write_text(json.dumps({"OPENAI_API_KEY": TOKEN}))
    return f"""model = "fixture-model"
model_provider = "openai"
sandbox_mode = "{sandbox}"
approval_policy = "{approval}"
cli_auth_credentials_store = "file"
check_for_update_on_startup = false
[features]
api_key_model_discovery = false
unbounded_connection_retries = false
"""


def check(binary, server, root, case):
    env = fixture_env(root)
    cwd = checkout(root, env)
    before = snapshot(cwd.parent)
    config = responses_config(
        server, env, "workspace-write", "never", trust_ca=case != "untrusted-ca"
    )
    home = root / "home"
    (home / "config.toml").write_text(config)
    temperature = 0 if case in ("repair", "bad-request", "outage") else None
    (home / "hosted.config.toml").write_text(
        f"responses.temperature = {temperature}" if temperature is not None else ""
    )
    auth = home / "auth.json"
    if case == "missing-key":
        auth.unlink()
        # Keys for the other routes must not be used instead.
        env.update(HOSTED_RESPONSES_API_KEY=OTHER, HOSTED_CHAT_API_KEY=OTHER)
    server.case = case
    server.rejected_tls = False
    server.requests, server.attempts = [], []

    def run(*args):
        proc = subprocess.run(
            [binary, "--profile", "hosted", "--json", *args],
            env=env,
            cwd=cwd,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        out = proc.stdout + proc.stderr
        require(TOKEN not in out and OTHER not in out, case, "credential in output")
        require((proc.returncode == 0) == (case == "repair"), case, out[-600:])
        return [json.loads(s) for s in proc.stdout.splitlines()]

    def saw_test():
        return any(
            item.get("type") == "function_call_output"
            and item.get("call_id") == "call_2"
            and "test_passed" in str(item.get("output"))
            for item in server.requests[-1]["input"]
        )

    events = run("exec", PROMPT)
    verify(cwd, before, case == "repair")
    if case == "repair":
        thread = events[0]["data"]["thread_id"]
        require(
            len(server.requests) == 3 and saw_test(),
            case,
            "missing test",
        )
        # OpenAI alone is told of the checkout, once Git has answered.
        told = server.requests[-1]["client_metadata"]["x-codex-turn-metadata"]
        (checkout_told,) = json.loads(told)["workspaces"]
        require(checkout_told == str(cwd.parent), case, checkout_told)
        auth.write_text(json.dumps({"OPENAI_API_KEY": TOKEN + "-rotated"}))
        events = run("resume", thread, "Confirm without changing files.")
        require(
            events[0]["data"]["thread_id"] == thread
            and len(server.requests) == 4
            and saw_test(),
            case,
            "replay",
        )
        verify(cwd, before, True)
        (history,) = (home / "sessions").rglob("*.jsonl")
        text = history.read_text()
        route = json.loads(text.splitlines()[0])["payload"]["route"]
        require(
            route["provider"] == "openai"
            and route["base_url"] == "https://api.openai.com/v1"
            and TOKEN not in text
            and OTHER not in text,
            case,
            "route or secrets",
        )
    elif case == "missing-key":
        require(not server.attempts, case, "connected without a key")
    elif case == "untrusted-ca":
        require(
            server.rejected_tls and not server.requests,
            case,
            "certificate accepted or no handshake",
        )
    else:
        require(
            (
                2 <= len(server.requests) <= 6
                if case in ("outage", "redirect")
                else len(server.requests) == 1
            )
            and events[-1]["type"] == "turn.failed",
            case,
            (len(server.requests), events[-1]["type"] if events else "startup failure"),
        )
    posts = 0
    for method, path, headers, tls in server.attempts:
        require(OTHER not in str(headers), case, "other credentials")
        if method == "CONNECT":
            require(
                not tls
                and path == f"{server.RequestHandlerClass.host}:443"
                and "Authorization" not in headers,
                case,
                "proxy destination or auth",
            )
        elif method == "GET":
            require(
                tls
                and path == "/v1/responses"
                and headers.get("Upgrade", "").lower() == "websocket"
                and headers.get("Authorization")
                == "Bearer " + TOKEN + ("-rotated" if posts == 3 else ""),
                case,
                "invalid WebSocket upgrade",
            )
        else:
            posts += 1
            require(
                tls
                and method == "POST"
                and path == "/v1/responses"
                and headers.get("Authorization")
                == "Bearer "
                + TOKEN
                + ("-rotated" if posts == 4 and case == "repair" else ""),
                case,
                (method, path),
            )
    require(
        posts == len(server.requests)
        and OTHER not in str(server.requests)
        and TOKEN not in str(server.requests),
        case,
        "requests or credentials",
    )
    upgrades = sum(method == "GET" for method, *_ in server.attempts)
    require(upgrades <= posts, case, "tried a refused upgrade again")
    check_temperature(server.requests, temperature, case)
    print(f"hosted Responses {case} passed ({posts} POSTs)", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as certs, listener(HostedResponses) as server:
        server.hosted = True
        server.tls = fixture_tls(Path(certs), host=HostedResponses.host)
        server.ca = Path(certs) / "ca.pem"
        for case in ["repair", *STATUS, "untrusted-ca", "missing-key"]:
            with tempfile.TemporaryDirectory() as temp:
                check(args.binary.resolve(), server, Path(temp).resolve(), case)
