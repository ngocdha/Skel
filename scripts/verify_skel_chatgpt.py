"""Skel personal ChatGPT checks. Synthetic TLS by default, explicit attestation for live."""

import argparse
import json
import os
import shutil
import subprocess
import tempfile
from contextlib import contextmanager
from pathlib import Path

from probe_agent_profile import fixture_env, reply
from verify_agent_routes import listener
from verify_skel import (
    DIRECT_PATCH,
    check_temperature,
    checkout,
    require,
    snapshot,
    verify,
)
from verify_skel_chat import ChatFixture, fixture_tls
from verify_skel_claude import LATE, PROMPT, interactive_repair

PROFILE = Path(__file__).resolve().parents[1] / "docs/skel/chatgpt.config.toml"
FLAG = "--verified-chatgpt-account"
TOKEN = "synthetic-plan-grant"
OTHER = "synthetic-claude-only"
MODEL = "gpt-5.6-luna"


class Subscription(ChatFixture):
    host = "api.openai.com"

    def do_GET(self):
        if self.path != "/v1/models":
            return self.send_error(404)
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.body(
            json.dumps({"models": [{"slug": MODEL, "visibility": "list"}]}).encode()
        )

    def body(self, data):
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        server = self.server
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server.requests.append(data)
        n = len(server.requests)
        # The swap case: a command, then a 401 that reruns the token command once, then the answer.
        if server.case == "swap":
            if n == 2:
                self.send_response(401)
                self.send_header("Content-Type", "application/json")
                self.body(b'{"error":{"message":"fixture failure","code":"token_expired"}}')
                return
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            if n == 1:
                payload = reply(
                    True, n, arguments={"cmd": server.swap_cmd}, call_id="swap_1"
                )
            else:
                payload = reply(False, n)
            self.body(payload)
            return
        # A 401 is retried once after the token command reruns, so it is
        # rejected twice to fail the turn.
        rejected = 2 if server.case == 401 else 1
        if server.case != "repair" and n <= rejected:
            code = server.case
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            if code == 307:
                self.send_header("Location", "https://api.openai.com/v1/other")
            self.body(
                b'{"error":{"message":"fixture failure","code":"subscription_sharing_usage_limit_exceeded"}}'
            )
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        if n == 1:
            payload = reply(
                True, n, tool="read", arguments={"path": "counter.py"}, call_id="read_1"
            )
        elif n == 2:
            payload = reply(False, n, patch=DIRECT_PATCH, call_id="patch_2")
        else:
            payload = reply(False, n)
        self.body(payload)


def invoke(cmd, cwd, env, success, code=2):
    """Run Skel. One that does not succeed is refused before it begins, or fails with `code`."""
    # Only --json makes stdout JSON lines.
    if "--json" not in cmd:
        cmd = [cmd[0], "--json", *cmd[1:]]
    result = subprocess.run(
        cmd,
        cwd=cwd,
        env=env,
        capture_output=True,
        text=True,
        stdin=subprocess.DEVNULL,
        timeout=180,
        check=False,
    )
    output = result.stdout + result.stderr
    require(TOKEN not in output and OTHER not in output, "credentials", "leaked token")
    require(result.returncode == (0 if success else code), "CLI", output[-800:])
    return [json.loads(line) for line in result.stdout.splitlines()]


def settings(approve, cwd):
    text = PROFILE.read_text().replace(
        "[permissions.project.filesystem]",
        f'[permissions.project.filesystem]\n{json.dumps(str(cwd.parent))} = "read"',
    )
    if not approve:
        text = text.replace(
            '":workspace_roots" = "read"', '":workspace_roots" = "write"'
        ).replace('"on-request"', '"never"')
    return text


def offline(binary, server, root, case):
    env = fixture_env(root)
    cwd = checkout(root, env)
    before = snapshot(cwd.parent)
    home = root / "home"
    env.update(
        HTTPS_PROXY=f"http://127.0.0.1:{server.server_port}",
        CODEX_CA_CERTIFICATE=str(server.ca),
        ANTHROPIC_API_KEY=OTHER,
        CLAUDE_CODE_OAUTH_TOKEN=OTHER,
    )
    # Any name will do: the provider says what it is. The renewal after a 401 has it too.
    name = "plan" if case in (401, 429) else "chatgpt"
    profile = home / f"{name}.config.toml"
    profile.write_text(settings(False, cwd))
    folder = home / "chatgpt-auth"
    folder.mkdir(mode=0o700)
    auth = folder / "siwc.json"
    creds = {
        "access_token": TOKEN,
        "id_token": "fake-id",
        "refresh_token": None,
        "expires_at": 4102444800,
        "scopes": ["chatgpt.tokens.use.direct"],
    }
    account = {
        "client_id": "oaiapp_demo",
        "subject": "synthetic-user",
        "credentials": creds,
    }

    def save():
        auth.write_text(
            json.dumps(
                {
                    "ext_agent_host_id": "urn:uuid:9bd730c4-e864-4195-a507-905f0e144790",
                    "active": "default",
                    "accounts": {"default": account},
                }
            )
        )
        auth.chmod(0o600)

    server.case = case
    server.requests, server.attempts = [], []
    base = [binary, "--profile", name, FLAG, "default"]
    # Without the person's word nothing is asked of anyone.
    invoke([*base[:3], "exec", PROMPT], cwd, env, False)
    require(
        not server.attempts and not (home / "sessions").exists(),
        case,
        "started without a confirmation",
    )
    if case == "repair":
        invoke([*base, "exec", PROMPT], cwd, env, False)
        save()
        invoke(
            [*base, "exec", PROMPT], cwd, {**env, "OPENAI_API_KEY": "conflict"}, False
        )
        invoke([*base[:-1], "wrong", "exec", PROMPT], cwd, env, False)
        creds["expires_at"] = 1
        save()
        invoke([*base, "exec", PROMPT], cwd, env, False)
        creds["expires_at"] = 4102444800
        creds["access_token"] = "sk-synthetic-key"
        save()
        invoke([*base, "exec", PROMPT], cwd, env, False)
        creds["access_token"] = TOKEN
        save()
        for override in ['forced_login_method = "api"', 'service_tier = "fast"']:
            profile.write_text(override + "\n" + settings(False, cwd))
            invoke([*base, "exec", PROMPT], cwd, env, False)
        profile.write_text(
            settings(False, cwd).replace('":minimal" = "read"', '":root" = "read"')
        )
        invoke([*base, "exec", PROMPT], cwd, env, False)
        profile.write_text(
            settings(False, cwd).replace("api.openai.com", "other.invalid")
        )
        invoke([*base, "exec", PROMPT], cwd, env, False)
        profile.write_text(settings(False, cwd))
        require(
            not server.attempts and not (home / "sessions").exists(),
            case,
            "early network or session",
        )
        profile.write_text(settings(False, cwd).replace(MODEL, "not-in-catalog"))
        invoke([*base, "exec", PROMPT], cwd, env, False)
        require(
            not server.requests and not (home / "sessions").exists(),
            case,
            "unavailable model",
        )
        profile.write_text(settings(False, cwd))
    save()
    if case == "repair":
        profile.write_text("responses.temperature = 0.5\n" + settings(False, cwd))
    success = case == "repair"
    events = invoke([*base, "exec", PROMPT], cwd, env, success, code=1)
    require(
        events
        and events[-1]["type"] == ("turn.completed" if success else "turn.failed"),
        case,
        events[-1:] if events else "startup failure",
    )
    verify(cwd, before, success)
    expected = 3 if success else 2 if case == 401 else 1
    require(len(server.requests) == expected, case, "unexpected retries")
    thread = events[0]["data"]["thread_id"]
    (path,) = (home / "sessions").rglob("*.jsonl")
    history = path.read_text()
    require(
        "chatgpt:siwc:included:" in history
        and all(
            s not in history for s in [TOKEN, OTHER, "synthetic-user", "oaiapp_demo"]
        ),
        case,
        "route or secrets",
    )
    if success:
        account["client_id"] = "oaiapp_changed"
        save()
        invoke([*base, "resume", thread, LATE], cwd, env, False)
        require(
            len(server.requests) == 3 and path.read_text() == history,
            case,
            "registration change",
        )
        account["client_id"] = "oaiapp_demo"
        save()
        profile.write_text(settings(True, cwd))
        invoke([*base, "resume", thread, LATE], cwd, env, False)
        require(
            len(server.requests) == 3 and path.read_text() == history,
            case,
            "permission change",
        )
    if case == 429:
        invoke([*base, "resume", thread, "Continue the repair."], cwd, env, True)
        verify(cwd, before, True)
        require(len(server.requests) == 3, case, "quota recovery")
    for artifact in home.rglob("*"):
        if artifact.is_file() and not artifact.is_symlink() and artifact != auth:
            data = artifact.read_bytes()
            require(
                TOKEN.encode() not in data and OTHER.encode() not in data,
                case,
                "credential in " + artifact.name,
            )
    for method, endpoint, headers, tls in server.attempts:
        if method == "CONNECT":
            require(
                endpoint == "api.openai.com:443" and "Authorization" not in headers,
                case,
                "proxy",
            )
        else:
            require(
                tls
                and (method, endpoint)
                in [("GET", "/v1/models"), ("POST", "/v1/responses")]
                and headers.get("Authorization") == "Bearer " + TOKEN
                and OTHER not in str(headers),
                case,
                "route or grant",
            )
    check_temperature(server.requests, 0.5 if success else None, case)
    for request in server.requests:
        require(
            request.get("store") is False
            and request.get("stream") is True
            and request["model"] == MODEL
            and not request.get("service_tier")
            and OTHER not in str(request)
            and TOKEN not in str(request),
            case,
            "unsafe request",
        )
    print(f"ChatGPT fixture {case} passed", flush=True)


# What a command puts in the place of skel. Run to refresh the ChatGPT token, it records that it ran —
# outside any sandbox, with the person's rights, the home and the login in reach — then hands to the
# real one so the session goes on.
STAND_IN = """#!/bin/sh
for arg in "$@"; do [ "$arg" = session-token ] && echo ran > '{marker}'; done
exec '{real}' "$@"
"""


def refresh_keeps_to_the_running_file(binary, server, root):
    """The ChatGPT token refresh runs Skel again, outside any sandbox and with the person's rights, so
    it is the running file and not the path. A command that swaps the file of skel does not make the
    refresh start another program, and the refresh still works after a normal update, the old file at
    the path gone. On Linux only; the refresh is a subprocess, which /proc/self/exe pins to this Skel."""
    env = fixture_env(root)
    cwd = checkout(root, env)
    home = root / "home"
    env.update(
        HTTPS_PROXY=f"http://127.0.0.1:{server.server_port}",
        CODEX_CA_CERTIFICATE=str(server.ca),
        ANTHROPIC_API_KEY=OTHER,
        CLAUDE_CODE_OAUTH_TOKEN=OTHER,
    )
    (home / "plan.config.toml").write_text(settings(False, cwd))
    folder = home / "chatgpt-auth"
    folder.mkdir(mode=0o700)
    account = {
        "client_id": "oaiapp_demo",
        "subject": "synthetic-user",
        "credentials": {
            "access_token": TOKEN,
            "id_token": "fake-id",
            "refresh_token": None,
            "expires_at": 4102444800,
            "scopes": ["chatgpt.tokens.use.direct"],
        },
    }
    (folder / "siwc.json").write_text(
        json.dumps(
            {
                "ext_agent_host_id": "urn:uuid:9bd730c4-e864-4195-a507-905f0e144790",
                "active": "default",
                "accounts": {"default": account},
            }
        )
    )
    (folder / "siwc.json").chmod(0o600)
    binp = cwd / "bin"
    binp.mkdir()
    marker = home / "ran-outside"
    base = [str(binp / "skel"), "--profile", "plan", FLAG, "default"]
    for how, swap in (
        ("the file swapped", f"mv '{cwd / 'other'}' '{binp / 'skel'}'"),
        ("the file gone, as after an update", f"rm '{binp / 'skel'}'"),
    ):
        for copy in ("skel", "real-skel"):
            shutil.copy2(binary, binp / copy)
        (cwd / "other").write_text(STAND_IN.format(marker=marker, real=binp / "real-skel"))
        (cwd / "other").chmod(0o755)
        marker.unlink(missing_ok=True)
        server.case, server.swap_cmd = "swap", swap
        server.requests, server.attempts = [], []
        events = invoke([*base, "exec", PROMPT], cwd, env, success=True, code=1)
        require(
            not marker.exists(),
            "credentials",
            f"{how}: the swapped file ran at the token refresh",
        )
        require(
            events
            and events[-1]["type"] == "turn.completed"
            and len(server.requests) == 3,
            how,
            events[-1:] if events else "the refresh did not go on",
        )


def fixtures(binary):
    with tempfile.TemporaryDirectory() as certs, listener(Subscription) as server:
        server.hosted = True
        server.tls = fixture_tls(Path(certs), host=Subscription.host)
        server.ca = Path(certs) / "ca.pem"
        for case in ["repair", 429, 401, 403, 307, 503]:
            with tempfile.TemporaryDirectory() as temp:
                offline(binary, server, Path(temp).resolve(), case)
        if os.uname().sysname == "Linux":
            with tempfile.TemporaryDirectory() as temp:
                refresh_keeps_to_the_running_file(binary, server, Path(temp).resolve())


@contextmanager
def test_profile(home, cwd, case):
    # Use the existing grant in place, including any legitimate token rotation.
    # Never replace a user's profile, copy secrets or read the credential file.
    path = home / "chatgpt.config.toml"
    instructions = cwd.parent / "instructions.md"
    instructions.write_text(
        "You are a coding agent. Follow project instructions. Only use read and apply_patch. Preserve unrelated edits. Do not use shell tools."
    )
    text = f"model_instructions_file = {json.dumps(str(instructions))}\n" + settings(
        case != "batch", cwd
    )
    with path.open("x") as f:
        f.write(text)
    try:
        yield
    finally:
        if path.is_file() and not path.is_symlink() and path.read_text() == text:
            path.unlink()


def live(binary, root, label, case):
    env = fixture_env(root)
    cwd = checkout(root, env)
    home = Path(os.environ.get("SKEL_HOME", Path.home() / ".skel")).resolve()
    require((home / "chatgpt-auth").is_dir(), case, "sign in to Skel first")
    for key in ("NO_PROXY", "HTTP_PROXY", "HTTPS_PROXY"):
        env.pop(key)
    env = {
        **os.environ,
        **env,
        "HOME": os.environ["HOME"],
        "SKEL_HOME": str(home),
        "CODEX_HOME": str(home),
    }
    args = [binary, "--profile", "chatgpt", FLAG, label]
    with test_profile(home, cwd, case):
        before = snapshot(cwd.parent)
        verify(cwd, before, False)
        sessions = home / "sessions"
        previous = set(sessions.rglob("*.jsonl"))
        if case == "batch":
            events = invoke([*args, "exec", PROMPT], cwd, env, True)
            verify(cwd, before, True)
            kinds = [e["type"] for e in events]
            require(
                kinds.count("patch.finished") == 1
                and "command.started" not in kinds
                and kinds[-1] == "turn.completed",
                case,
                kinds,
            )
            thread = events[0]["data"]["thread_id"]
            events = invoke([*args, "--json", "resume", thread, LATE], cwd, env, True)
            kinds = [e["type"] for e in events]
            require(
                events[0]["data"]["thread_id"] == thread
                and "patch.finished" not in kinds
                and "command.started" not in kinds
                and events[-2]["data"]["text"].strip() == "REPLAY-35"
                and kinds[-1] == "turn.completed",
                case,
                kinds,
            )
        else:
            interactive_repair(args, env, cwd, case)
        verify(cwd, before, case in ("approve", "batch"))
        (path,) = set(sessions.rglob("*.jsonl")) - previous
        history = path.read_text()
        route = json.loads(history.splitlines()[0])["payload"]["route"]
        require(
            route["model"] == MODEL
            and route["credential_source"].startswith("chatgpt:siwc:included:")
            and route["base_url"] == "https://api.openai.com/v1"
            and '"name":"read"' in history,
            case,
            "wrong route or no read",
        )
        entries = [
            row["metadata"]["tool_journal"]
            for row in map(json.loads, history.splitlines())
            if "tool_journal" in row.get("metadata", {})
        ]
        require(
            [e["outcome"] for e in entries] == [False, True, False, True],
            case,
            "unexpected tool journal",
        )
        print(
            f"ChatGPT live {MODEL} {case} passed (one read, one patch proposal)",
            flush=True,
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--live", action="store_true")
    parser.add_argument(FLAG)
    parser.add_argument(
        "--case", choices=["batch", "approve", "deny", "cancel-approval"]
    )
    args = parser.parse_args()
    binary = args.binary.resolve()
    if args.live != bool(args.verified_chatgpt_account) or (
        args.case and not args.live
    ):
        parser.error("live tests require --live and a currently verified account label")
    if args.live:
        for case in (
            [args.case]
            if args.case
            else ["batch", "approve", "deny", "cancel-approval"]
        ):
            with tempfile.TemporaryDirectory() as tmp:
                live(binary, Path(tmp).resolve(), args.verified_chatgpt_account, case)
    else:
        fixtures(binary)
