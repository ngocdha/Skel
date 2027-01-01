"""Exercise skel protocol selection against isolated loopback listeners."""

import argparse
import fcntl
import json
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import contextmanager
from http.server import ThreadingHTTPServer
from pathlib import Path

from probe_agent_profile import Cli, Fixture, fixture_config, fixture_env, reply
from verify_skel import checkout, require, trace


# A private address that only the network namespace of `check_network` has.
NETWORK = "10.203.0.113"


# What a project's settings that would send a session elsewhere are refused with: by Skel, or by the
# engine as it reads them.
REDIRECTED = ("would change the profile's", "redirects the selected provider")


class Recorder(Fixture):
    # Count every attempt, including discovery, WebSocket upgrades, proxy
    # requests and paths the Responses fixture would otherwise discard.
    def parse_request(self):
        if not super().parse_request():
            return False
        # A session asks its own server once how large the context is, and sends it no key for that.
        if (self.command, self.path) == ("GET", "/v1/models"):
            return "Authorization" not in self.headers
        self.server.attempts.append((self.command, self.path))
        return True

    def do_POST(self):
        if self.server.redirect:
            self.send_response(307)
            self.send_header("Location", self.server.redirect)
            self.end_headers()
            return
        super().do_POST()

    def respond(self, request, index):
        self.server.headers_seen.append(
            (
                self.headers.get_content_type(),
                self.headers.get("Accept"),
                "Authorization" in self.headers,
            )
        )
        if index == 1:
            command = (
                'test -z "${HOSTED_CHAT_API_KEY+x}${OPENAI_API_KEY+x}${CODEX_API_KEY+x}${CODEX_ACCESS_TOKEN+x}" '
                "&& printf profile_smoke"
            )
            return 200, reply(True, index, arguments={"cmd": command})
        return 200, reply(False, index)


# Terminal events that do not complete the response they end.
ENDINGS = {
    "interrupted": (
        "response.incomplete",
        {"status": "incomplete", "incomplete_details": {"reason": "interrupted"}},
    ),
    "unfinished-response": ("response.completed", {"status": "incomplete"}),
    "changed-id": ("response.completed", {"id": "resp_other"}),
    "length": (
        "response.incomplete",
        {
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"},
        },
    ),
}
# The reason each damaged answer must report. "@" places the damage before or
# after a valid call.
DAMAGED = {
    # Chat says "duplicate tool call ID"; Responses, since PR #22, says the
    # step "has a tool call with a missing or duplicate call ID".
    "duplicate": "duplicate",
    "malformed": "invalid JSON tool arguments",
    "interrupted": "interrupted",
    "unfinished-response": "unfinished response",
    "changed-id": "response ID changed",
    "length": "max_output_tokens",
    **{
        f"{fault}@{place}": reason
        for fault, reason in (
            ("bad-frame", "unreadable stream event"),
            ("bad-item", "unreadable output item"),
            ("missing-id", "unreadable output item"),
            ("refusal", "unreadable output item"),
            ("unfinished-call", "unfinished output item"),
        )
        for place in ("first", "last")
    },
}


def damaged_reply(fault, index):
    """A complete answer whose valid call must not run because of one fault."""
    events = reply(
        True, index, arguments={"cmd": "printf x >> sentinel"}
    ).split(b"\n\n")
    fault, _, place = fault.partition("@")
    end = json.loads(events[2].removeprefix(b"data: "))
    if fault in ENDINGS:
        kind, changes = ENDINGS[fault]
        end["type"] = kind
        end["response"].update(changes)
        events[2] = b"data: " + json.dumps(end).encode()
        return b"\n\n".join(events)
    # Deliver a valid call next to an inadmissible one.
    other = json.loads(events[1].removeprefix(b"data: "))
    other["item"]["id"] = "fc_other"
    if fault != "duplicate":
        other["item"]["call_id"] = "other"
    if fault == "malformed":
        other["item"]["arguments"] = "{"
    elif fault == "bad-item":
        other["item"]["name"] = None
    elif fault == "missing-id":
        del other["item"]["call_id"]
    elif fault == "unfinished-call":
        other["item"]["status"] = "incomplete"
    elif fault == "refusal":
        other["item"] = {
            "type": "message",
            "id": "msg_other",
            "role": "assistant",
            "content": [{"type": "refusal", "refusal": "no"}],
        }
    frame = json.dumps(other).encode()
    if fault == "bad-frame":
        frame = frame[:60]
    events.insert(1 if place == "first" else 2, b"data: " + frame)
    return b"\n\n".join(events)


class BrokenBatch(Recorder):
    """Close the stream after a valid call, before the terminal event."""

    def respond(self, request, index):
        if index > 1:
            return 200, reply(False, index)
        events = reply(
            True, index, arguments={"cmd": "printf x >> sentinel"}
        ).split(b"\n\n")
        return 200, b"\n\n".join(events[:2]) + b"\n\n"


class CrashRecorder(Recorder):
    def respond(self, request, index):
        if index == 1:
            return 200, reply(
                True,
                index,
                arguments={
                    "cmd": "printf x >> sentinel; sleep 3",
                    "yield_time_ms": 10000,
                },
            )
        if index > 2:
            return 200, reply(False, index)
        # Even a new ID must not allow the ambiguous write to repeat.
        return 200, reply(
            True,
            index,
            call_id="new_id",
            arguments={"cmd": "printf x >> sentinel"},
        )


@contextmanager
def listener(handler=Recorder, address="127.0.0.1"):
    with ThreadingHTTPServer((address, 0), handler) as server:
        server.requests, server.arrivals, server.attempts = [], [], []
        server.redirect, server.headers_seen = None, []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            yield server
        finally:
            server.shutdown()


def check_identity(cli):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        env = fixture_env(root)
        env.pop("SKEL_HOME")
        stock = root / ".codex"
        stock.mkdir()
        env["CODEX_HOME"] = env["CODEX_SQLITE_HOME"] = str(stock)
        env["LOCAL_AGENT_HOME"] = str(root / ".local-agent")

        def help_with(**overrides):
            return subprocess.run(
                [cli.binary, "--help"],
                check=False,
                cwd=root,
                env={**env, **overrides},
                capture_output=True,
                text=True,
                timeout=15,
            )

        result = help_with()
        require(
            result.returncode == 0
            and "Usage: skel" in result.stdout
            and "SKEL_HOME" in result.stdout
            and (root / ".skel").is_dir()
            and not (root / ".local-agent").exists(),
            "startup",
            result.stderr or result.stdout,
        )
        custom = root / "custom"
        require(
            help_with(SKEL_HOME=str(custom)).returncode == 0 and custom.is_dir(),
            "startup",
            "absolute SKEL_HOME ignored",
        )
        for invalid in ["relative", str(stock)]:
            result = help_with(SKEL_HOME=invalid)
            require(
                result.returncode != 0 and "skel:" in result.stderr,
                "startup",
                f"unexpected result for SKEL_HOME={invalid}: {result.stderr}",
            )
        require(not any(stock.iterdir()), "startup", "stock home modified")
        # A rejected home must not be created, even when no stock home exists.
        stock.rmdir()
        alias = root / "alias"
        alias.symlink_to(root, target_is_directory=True)
        for invalid in [
            stock / "child",
            root / ".CODEX" / "child",
            alias / ".codex" / "child",
        ]:
            result = help_with(SKEL_HOME=str(invalid))
            require(
                result.returncode == 2
                and "outside ~/.codex" in result.stderr
                and not invalid.parent.exists(),
                "startup",
                f"created a rejected home {invalid}: {result.stderr}",
            )


def check_chatgpt(cli, proxy):
    """Check production CLI isolation. Never give the binary a usable credential."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        env = fixture_env(root)
        home = root / "home"
        stock = root / ".codex"
        (stock / "sessions").mkdir(parents=True)
        env["CODEX_HOME"] = env["CODEX_SQLITE_HOME"] = str(stock)
        env["HTTPS_PROXY"] = f"http://127.0.0.1:{proxy.server_port}"
        proxy.attempts.clear()
        markers = [
            stock / "auth.json",
            stock / "sessions" / "old.jsonl",
            home / "auth.json",
        ]
        for marker in markers:
            marker.write_text("secret-sentinel")

        def run(args, message, success=False, **overrides):
            # A login that fails is the command's own failure. A run is refused before it begins.
            refused = 1 if args[0] in ("login", "logout") else 2
            result = subprocess.run(
                [cli.binary, "--profile", "chatgpt", *args],
                cwd=root / "work",
                env={**env, **overrides},
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=15,
                check=False,
            )
            require(
                result.returncode == (0 if success else refused)
                and message in result.stderr
                and "secret" not in result.stderr
                and not result.stdout
                and not proxy.attempts,
                "chatgpt",
                f"unexpected output or network activity for {args[0]} ({result.returncode})",
            )

        status = ["login", "status"]
        verify = ["login", "verify"]
        run(status, "Sign in with")
        run(verify, "Sign in with")
        run(["login"], "in a terminal")
        for name in [
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "CODEX_REFRESH_TOKEN_URL_OVERRIDE",
            "CODEX_REVOKE_TOKEN_URL_OVERRIDE",
            "CODEX_APP_SERVER_LOGIN_CLIENT_ID",
            "OPENAI_BASE_URL",
        ]:
            run(verify, f"{name} is set", **{name: "secret-override"})

        legacy = home / "chatgpt-auth" / "auth.json"
        legacy.write_text("secret-sentinel")
        markers.append(legacy)
        run(status, "Sign in with")
        run(verify, "Sign in with")
        auth = home / "chatgpt-auth" / "siwc.json"
        auth.symlink_to(markers[0])
        run(["logout"], "regular file")
        run(verify, "regular file")
        auth.unlink()
        auth.hardlink_to(markers[0])
        run(["logout"], "hard link")
        auth.unlink()

        data = {
            "ext_agent_host_id": "urn:uuid:9bd730c4-e864-4195-a507-905f0e144790",
            "active": "work",
            "accounts": {
                "work": {
                    "client_id": "dynamic_agent_client",
                    "subject": "secret-user",
                    "credentials": {
                        "access_token": "secret-access",
                        "id_token": "secret-id",
                        "refresh_token": None,
                        "expires_at": 1,
                        "scopes": ["openid"],
                    },
                },
            },
        }
        auth.write_text(json.dumps(data))
        auth.chmod(0o600)
        run(verify, "is damaged")
        data["accounts"]["work"]["client_id"] = "oaiapp_demo"
        auth.write_text(json.dumps(data))
        run(verify, "have not allowed Skel")
        run(["login", "--account", "work", "status"], "token expired", success=True)
        run(["login", "--account", "another", "status"], "Sign in with")
        run(status, "token expired", success=True)
        # Without a profile there is nothing to start, whatever its name would be.
        run(["exec", "secret-prompt"], "missing profile")
        own = Path(__file__).resolve().parents[1] / "docs/skel/chatgpt.config.toml"
        (home / "chatgpt.config.toml").write_text(own.read_text())
        run(["exec", "secret-prompt"], "uses a ChatGPT plan")
        run(
            ["resume", "12345678-1234-1234-1234-123456789012", "secret-prompt"],
            "uses a ChatGPT plan",
        )
        run(["logout"], "Signed out", success=True)
        run(status, "Sign in with")
        require(
            json.loads(auth.read_text())
            == {
                **data,
                "accounts": {"work": {**data["accounts"]["work"], "credentials": None}},
            }
            and auth.stat().st_mode & 0o777 == 0o600
            and not (home / "sessions").exists()
            and all(marker.read_text() == "secret-sentinel" for marker in markers),
            "chatgpt",
            "unexpected change to credentials or sessions",
        )


def check_resume(cli, server, other):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        env = fixture_env(root)
        cwd = checkout(root, env)
        home = root / "home"
        env["OPENAI_API_KEY"] = env["CODEX_API_KEY"] = "synthetic-only"
        env["HTTPS_PROXY"] = f"http://127.0.0.1:{other.server_port}"
        base = fixture_config(server, "fixture-model")
        for name in ("freehand", "alias"):
            (home / f"{name}.config.toml").write_text("")
        # Known by its provider.
        own = Path(__file__).resolve().parents[1] / "docs/skel/chatgpt.config.toml"
        (home / "plan.config.toml").write_text(own.read_text())
        server.requests.clear()

        def run(config, thread=None, profile="freehand", confirm=False, error=None):
            (home / "config.toml").write_text(config)
            server.attempts.clear()
            other.attempts.clear()
            args = cli.args("Confirm." if thread else "Resume marker", resume=thread)
            args[args.index("freehand")] = profile
            if confirm:
                args.insert(2, "--confirm-legacy-route")
            proc = subprocess.run(
                args,
                cwd=cwd,
                env=env,
                capture_output=True,
                text=True,
                stdin=subprocess.DEVNULL,
                timeout=20,
                check=False,
            )
            require(not other.attempts, "unexpected destination", str(other.attempts))
            if error:
                require(
                    proc.returncode == 2
                    and error in proc.stderr
                    and not server.attempts
                    and not proc.stdout,
                    "unsafe resume",
                    f"{error}: {proc.stderr[-500:]} {server.attempts}",
                )
                # The words are for a person, without the kind of error the store has.
                require(
                    "invalid thread-store request" not in proc.stderr,
                    "refusal",
                    proc.stderr[-500:],
                )
                return None
            require(
                proc.returncode == 0
                and server.attempts
                == [("POST", "/v1/responses")] * (1 if thread else 2),
                "resume",
                proc.stderr[-500:],
            )
            return json.loads(proc.stdout.splitlines()[0])["data"]["thread_id"]

        run(base, profile="plan", error="uses a ChatGPT plan")
        thread = run(base)
        (path,) = (home / "sessions").rglob("*.jsonl")
        original = path.read_text()
        first, suffix = original.split("\n", 1)
        header = json.loads(first)
        route = header["payload"]["route"]
        require(
            route["version"] == 3
            and route["provider"] == "fixture"
            and route["profile"] == "freehand"
            and route["model"] == "fixture-model"
            and route["wire_api"] == "responses"
            and route["base_url"] == f"http://127.0.0.1:{server.server_port}/v1"
            and route["credential_source"] == "none"
            and len(route["policy_sha256"]) == 64
            and "synthetic-only" not in original,
            "route metadata",
            "missing or unsafe route",
        )
        records = [json.loads(line) for line in original.splitlines()]
        intent, result = [r for r in records if "tool_journal" in r.get("metadata", {})]
        entry = intent["metadata"]["tool_journal"]
        require(
            entry["version"] == 1
            and entry["turn"]
            and entry["step"]
            and entry["count"] == 1
            and entry["index"] == 0
            and entry["call_id"] == intent["payload"]["call_id"]
            and len(entry["digest"]) == 64
            and not entry["outcome"]
            and result["metadata"]["tool_journal"] == {**entry, "outcome": True}
            and "tool_journal" not in str(server.requests),
            "journal",
            "invalid intent or outcome",
        )
        # A cold restart immediately after the result should replay the
        # recorded pair in the first request without rerunning the command.
        prefix = records[: records.index(result) + 1]
        path.write_text("".join(json.dumps(r) + "\n" for r in prefix))
        require(run(base, thread) == thread, "result recovery", "thread changed")
        replay = [
            r
            for r in server.requests[-1]["input"]
            if r.get("call_id") == entry["call_id"]
        ]
        require(
            [r["type"] for r in replay] == ["function_call", "function_call_output"]
            and "profile_smoke" in str(replay[-1]["output"])
            and path.read_text().count('"tool_journal"') == 2,
            "result recovery",
            "missing or repeated call/result",
        )
        # Compaction cannot hide an unfinished call from the journal scan.
        checkpoint = {
            "type": "compacted",
            "timestamp": result["timestamp"],
            "payload": {
                "message": "summary",
                "window_number": 2,
                "replacement_history": [],
            },
        }
        path.write_text(
            "".join(json.dumps(r) + "\n" for r in [*prefix[:-1], checkpoint])
        )
        # Lock ownership precedes the scan, even for an unsafe prefix.
        lock = home / "thread-writer-locks" / f"{thread}.lock"
        with lock.open("a") as writer:
            fcntl.flock(writer, fcntl.LOCK_EX)
            run(base, thread, error="already has an active writer")
        run(base, thread, error="uncertain tool outcome")
        # A line cut off mid-write was never acknowledged, so resume skips it
        # and the writer truncates it before appending. A complete line that
        # does not parse is skipped too, unless it may be a journal record
        # that was acknowledged and later damaged.
        torn = '{"type":"response_item"'
        path.write_text(original + torn)
        require(run(base, thread) == thread, "torn tail", "thread changed")
        repaired = path.read_text()
        require(
            repaired.startswith(original)
            and all(json.loads(line) for line in repaired.splitlines()),
            "torn tail",
            "the torn line was not truncated",
        )
        unreadable = '{"type":"response_item",}\n'
        path.write_text(original + unreadable)
        require(run(base, thread) == thread, "unreadable line", "thread changed")
        require(
            path.read_text().startswith(original + unreadable),
            "unreadable line",
            "a complete line was rewritten",
        )
        path.write_text(
            original + '{"type":"response_item","metadata":{"tool_journal":}}\n'
        )
        run(base, thread, error="damaged tool journal record")
        intent["payload"]["arguments"] = '{"cmd":"changed"}'
        path.write_text("".join(json.dumps(r) + "\n" for r in records))
        run(base, thread, confirm=True, error="argument digest changed")
        path.write_text(original)
        mismatch = "a session can only be resumed with the settings it started with"
        for changed in (
            base.replace(f":{server.server_port}/", f":{other.server_port}/"),
            base.replace('"responses"', '"chat"'),
            base.replace('"read-only"', '"workspace-write"'),
            "allow_login_shell = false\n" + base,
        ):
            run(changed, thread, confirm=True, error=mismatch)
        model = "Changed: model (was fixture-model, now different). Restore"
        run(base.replace("fixture-model", "different"), thread, error=model)
        require(
            path.read_text() == original, "resume", "rejected resume changed history"
        )
        # Neither the profile's name nor the size of a tool's output is part of the
        # route, and approvals may come to ask more.
        for changed, name in (
            (base, "alias"),
            ("tool_output_token_limit = 4000\n" + base, "freehand"),
            (base.replace('"never"', '"on-request"'), "freehand"),
        ):
            require(run(changed, thread, profile=name) == thread, "harmless change", name)
            path.write_text(original)
        # The window is not part of the route. A catalog update can change it.
        require(
            run("model_context_window = 200000\n" + base, thread) == thread
            and "Resume marker" in str(server.requests[-1]["input"]),
            "changed window",
            "failed to restore history",
        )
        path.write_text(original)
        # A session that asked more does not go on with a profile that asks less.
        parts = route["policy"]["parts"]
        require(parts["approval policy"] == '"never"', "route metadata", parts)
        parts["approval policy"] = '"on-request"'
        path.write_text(json.dumps(header) + "\n" + suffix)
        less = (
            "skel: a session can only be resumed with the settings it started with. Changed: "
            "approval policy (was on-request, now never, which may ask you less often). "
            "Restore them, or start a new session"
        )
        run(base, thread, confirm=True, error=less)
        parts["approval policy"] = '"never"'
        route["version"] += 1
        path.write_text(json.dumps(header) + "\n" + suffix)
        run(base, thread, confirm=True, error="incompatible version of Skel")
        del header["payload"]["route"]
        path.write_text(json.dumps(header) + "\n" + suffix)
        run(base, thread, error="no recorded route")
        require(
            run(base, thread, confirm=True) == thread
            and "Resume marker" in str(server.requests[-1]["input"]),
            "legacy resume",
            "failed to restore explicitly confirmed history",
        )
        run(base, thread, error="no recorded route")


def stable(request):
    """Serialize a request without the Git details in its metadata.

    Skel collects those in the background, so a fast build can send its first
    attempt before they are ready and its retry after.
    """
    metadata = dict(request["client_metadata"])
    turn = json.loads(metadata["x-codex-turn-metadata"])
    turn.pop("workspaces", None)
    metadata["x-codex-turn-metadata"] = turn
    return json.dumps({**request, "client_metadata": metadata}, sort_keys=True)


def check_broken_batches(cli):
    with listener(BrokenBatch) as server, tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        env = fixture_env(root)
        cwd = checkout(root, env)
        home = root / "home"
        config = fixture_config(server, "fixture-model", "workspace-write")
        (home / "freehand.config.toml").write_text("")
        # verify_skel_recovery.py covers answers that end but are damaged.
        for retry in (False, True):
            (home / "config.toml").write_text(
                config.replace("max_retries = 0", "max_retries = 1")
                if retry
                else config
            )
            server.requests.clear()
            result = subprocess.run(
                cli.args("Check batch."),
                cwd=cwd,
                env=env,
                stdin=subprocess.DEVNULL,
                text=True,
                capture_output=True,
                timeout=20,
                check=False,
            )
            require(
                result.returncode == (0 if retry else 1)
                and len(server.requests) == (2 if retry else 1)
                and (not retry or len({stable(r) for r in server.requests}) == 1)
                and ("turn.completed" if retry else "turn.failed") in result.stdout
                and "command.started" not in result.stdout
                and not (cwd / "sentinel").exists(),
                "unsafe Responses batch",
                f"{retry}: {result.stderr[-300:]} {result.stdout[-500:]}",
            )

        paths = list((home / "sessions").rglob("*.jsonl"))
        require(len(paths) == 2, "missing batch rollout", str(len(paths)))
        for path in paths:
            check_no_calls(path)


def check_no_calls(path):
    for line in path.read_text().splitlines():
        record = json.loads(line)
        require(
            "tool_journal" not in record.get("metadata", {})
            and not (
                record["type"] == "response_item" and "call_id" in record["payload"]
            ),
            "discarded call persisted",
            line[:300],
        )


def check_crash(cli):
    with listener(CrashRecorder) as server, tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        env = fixture_env(root)
        cwd = checkout(root, env)
        home = root / "home"
        (home / "config.toml").write_text(
            fixture_config(server, "fixture-model", "workspace-write")
        )
        (home / "freehand.config.toml").write_text("")
        sentinel = cwd / "sentinel"
        with subprocess.Popen(
            cli.args("Append one marker."),
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        ) as proc:
            try:
                deadline = time.monotonic() + 15
                while time.monotonic() < deadline and proc.poll() is None:
                    if sentinel.exists() and sentinel.read_bytes() == b"x":
                        break
                    time.sleep(0.02)
                else:
                    raise RuntimeError("crash fixture did not observe the write")
            finally:
                proc.kill()
                proc.communicate(timeout=10)
        (path,) = (home / "sessions").rglob("*.jsonl")
        original = path.read_text()
        records = [json.loads(line) for line in original.splitlines()]
        thread = records[0]["payload"]["id"]
        entries = [
            r["metadata"]["tool_journal"]
            for r in records
            if "tool_journal" in r.get("metadata", {})
        ]
        require(
            len(entries) == 1 and not entries[0]["outcome"],
            "crash",
            "missing durable intent",
        )
        for confirm in (False, True):
            args = cli.args("Continue.", resume=thread)
            if confirm:
                args.insert(2, "--confirm-legacy-route")
            proc = subprocess.run(
                args,
                cwd=cwd,
                env=env,
                stdin=subprocess.DEVNULL,
                text=True,
                capture_output=True,
                timeout=20,
                check=False,
            )
            require(
                proc.returncode != 0
                and "uncertain tool outcome" in proc.stderr
                and len(server.attempts) == 1
                and sentinel.read_bytes() == b"x"
                and path.read_text() == original,
                "crash recovery",
                f"{proc.stderr[-700:]} {server.attempts}",
            )


def check_routes(cli, server, proxy):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        env = fixture_env(root)
        cwd = checkout(root, env)
        home = root / "home"
        env.pop("NO_PROXY")
        env["HTTP_PROXY"] = env["HTTPS_PROXY"] = f"http://127.0.0.1:{proxy.server_port}"
        for key in ["OPENAI_API_KEY", "CODEX_API_KEY"]:
            env[key] = "fixture-only"
        env["CODEX_OSS_BASE_URL"] = env["HTTP_PROXY"] + "/v1"
        base = fixture_config(server, "fixture-model")
        trust = f'[projects.{json.dumps(str(cwd.parent))}]\ntrust_level = "trusted"\n'
        # The provider's table stays last, so that a case can add to it.
        base = base.replace("[analytics]", trust + "[analytics]")
        project = cwd.parent / ".codex"
        project.mkdir()
        endpoint = f"http://127.0.0.1:{server.server_port}/v1"
        chat = base.replace('wire_api = "responses"', 'wire_api = "chat"')
        hosted = (
            chat.replace('"fixture"', '"hosted_chat"')
            .replace("model_providers.fixture", "model_providers.hosted_chat")
            .replace(endpoint, "https://chat.fixture.invalid/v1")
        )
        hosted = hosted.replace(
            'wire_api = "chat"', 'wire_api = "chat"\nenv_key = "HOSTED_CHAT_API_KEY"'
        )

        # A hosted service under a name and a key variable of its own.
        named = (
            hosted.replace('"hosted_chat"', '"kimi"')
            .replace("model_providers.hosted_chat", "model_providers.kimi")
            .replace("HOSTED_CHAT_API_KEY", "KIMI_API_KEY")
        )

        def run(config, profile="", override=""):
            server.requests.clear()
            server.attempts.clear()
            server.headers_seen.clear()
            (home / "config.toml").write_text(config)
            (home / "freehand.config.toml").write_text(profile)
            (project / "config.toml").write_text(override)
            result = subprocess.run(
                cli.args("Run the probe", ephemeral=True),
                check=False,
                cwd=cwd,
                env=env,
                text=True,
                capture_output=True,
                timeout=20,
                stdin=subprocess.DEVNULL,
            )
            require(
                not proxy.attempts, "protocol", "used inherited proxy or OSS override"
            )
            return result

        provider = (
            f'[model_providers.fixture]\nname = "fixture"\nbase_url = "{endpoint}"\n'
        )
        for config, profile, override, error in [
            (hosted, "", "", "HOSTED_CHAT_API_KEY"),
            (hosted, "[features]\nincremental_tools = true", "", "incremental_tools"),
            (hosted, 'model_reasoning_summary = "auto"', "", "reasoning"),
            (
                hosted.replace("https://chat.fixture.invalid/v1", endpoint),
                "",
                "",
                "HTTPS",
            ),
            (
                hosted.replace("/v1", "/v1/chat/completions"),
                "",
                "",
                "start with https://",
            ),
            (
                hosted,
                "",
                '[model_providers.hosted_chat]\nname = "fixture"\nbase_url = "https://other.invalid/v1"\nwire_api = "chat"\nenv_key = "HOSTED_CHAT_API_KEY"',
                REDIRECTED,
            ),
            (hosted, "", "model = 'different'", REDIRECTED),
            (hosted, "", "model_context_window = 1024", REDIRECTED),
            (chat, 'model_reasoning_summary = "auto"', "", "reasoning"),
            (
                hosted.replace("HOSTED_CHAT_API_KEY", "OPENAI_API_KEY"),
                "",
                "",
                "HOSTED_CHAT_API_KEY",
            ),
            # Its key is unset here. The other keys in the environment are not taken
            # for it.
            (named, "", "", "KIMI_API_KEY"),
            *[
                (
                    named.replace("KIMI_API_KEY", key),
                    "",
                    "",
                    "this service and no other",
                )
                for key in ("OPENAI_API_KEY", "HOSTED_CHAT_API_KEY", "openai_api_key")
            ],
            (
                named.replace('env_key = "KIMI_API_KEY"', ""),
                "",
                "",
                "address of a hosted service",
            ),
            (named.replace("https://", "http://"), "", "", "is not an address"),
            (named, 'model_reasoning_summary = "auto"', "", "reasoning"),
            (
                named,
                "",
                '[model_providers.kimi]\nname = "fixture"\nbase_url = "https://other.invalid/v1"\nwire_api = "chat"\nenv_key = "KIMI_API_KEY"',
                REDIRECTED,
            ),
            (
                named,
                "",
                '[model_providers.kimi]\nname = "fixture"\nbase_url = "https://chat.fixture.invalid/v1"\nwire_api = "chat"\nenv_key = "CODEX_API_KEY"',
                REDIRECTED,
            ),
            (
                chat,
                "[responses]\nprocess_mode = 'streaming'",
                "",
                "settings of the Responses API",
            ),
            (chat, "responses.temperature = 0", "", "Responses"),
            (hosted, "responses.temperature = 0", "", "Responses"),
            (base, "", "responses.temperature = 0.25", "responses.temperature"),
            *[
                (base, f"responses.temperature = {value}", "", "temperature")
                for value in ["-0.1", "2.01", "nan", "inf"]
            ],
            (base, 'responses.temperature = "0.5"', "", "invalid type"),
            (base.replace('"responses"', '"typo"'), "", "", "typo"),
            # An HTTPS address on a public name is a hosted service, which needs a key
            # variable.
            (
                base.replace(endpoint, "https://api.openai.com/v1"),
                "",
                "",
                "address of a hosted service",
            ),
            # Neither a public address nor a name is a server on the user's network, and
            # that one takes no other service's key.
            *[
                (base.replace("127.0.0.1", host), "", "", "is not an address")
                for host in ("192.0.2.10", "gpubox.lan", "[::ffff:10.203.0.113]")
            ],
            (
                base.replace("127.0.0.1", NETWORK) + 'env_key = "OPENAI_API_KEY"\n',
                "",
                "",
                "key of a hosted service",
            ),
            (
                base,
                "",
                provider.replace("127.0.0.1", NETWORK),
                REDIRECTED,
            ),
            (base.replace("fixture-model", "fixture:cloud"), "", "", "cloud"),
            (base, "[features]\nincremental_tools = true", "", "incremental_tools"),
            (base, "[features]\ncode_mode = true", "", "code_mode"),
            *[
                (config, *layers, "does not support features.token_budget")
                for config in (base, chat, hosted)
                for layers in [
                    ("[features]\ntoken_budget = true", ""),
                    ("[features.token_budget]\nenabled = true", ""),
                    ("", "[features]\ntoken_budget = true"),
                ]
            ],
            (
                base,
                "[features]\ncontext_management = true",
                "",
                "does not support features.context_management",
            ),
            (base, "model_context_window = 0", "", "model_context_window"),
            (
                base,
                "[responses]\nprocess_mode = 'streaming'",
                "",
                "after_complete_response",
            ),
            (
                base,
                "[features]\nrespect_system_proxy = true",
                "",
                "respect_system_proxy",
            ),
            (
                base,
                "model_provider = 'openai'",
                "model_provider = 'fixture'",
                REDIRECTED,
            ),
            (
                base,
                "",
                "openai_base_url = 'https://unapproved.invalid/v1'",
                REDIRECTED,
            ),
            (base, "", "model_context_window = 2048", REDIRECTED),
            (base, "", provider + "wire_api = 'chat'", REDIRECTED),
            (
                base,
                "",
                provider.replace(endpoint, env["CODEX_OSS_BASE_URL"]),
                REDIRECTED,
            ),
            (
                base,
                "",
                provider + "env_key = 'OPENAI_API_KEY'",
                REDIRECTED,
            ),
            (base, "model_provider = 'ollama-chat'", "", "ollama-chat"),
            (
                base,
                provider + "supports_websockets = true",
                "",
                "WebSockets",
            ),
            (
                base,
                provider + "capabilities.remote_compaction = 'v2'",
                "",
                "remote_compaction",
            ),
        ]:
            result = run(config, profile, override)
            require(
                result.returncode == 2
                and not server.attempts
                and not result.stdout
                and any(
                    own in result.stderr
                    for own in ([error] if isinstance(error, str) else error)
                ),
                "protocol",
                f"expected {error!r} before startup: {result.stderr[-400:]} {server.attempts}",
            )

        # Count the complete serialized request including the tool catalog.
        # A small window must fail locally even for a short user message.
        result = run(chat, "model_context_window = 256")
        require(
            result.returncode == 1
            and not server.attempts
            and "context estimate" in result.stdout + result.stderr,
            "protocol",
            f"Chat request cap ignored: {result.stderr[-400:]} {server.attempts}",
        )

        # A redirect back to the exact approved URL must also be rejected.
        server.redirect = endpoint + "/responses"
        result = run(base)
        expected = [("POST", "/v1/responses")]
        require(
            result.returncode == 1 and server.attempts == expected,
            "protocol",
            "followed redirect",
        )
        server.redirect = endpoint + "/chat/completions"
        result = run(chat)
        require(
            result.returncode == 1
            and server.attempts == [("POST", "/v1/chat/completions")],
            "protocol",
            f"unexpected Chat redirect behavior: {result.stderr[-500:]} {server.attempts}",
        )
        server.redirect = None
        # A server that is not running fails the turn without another destination.
        with socket.socket() as closed:
            closed.bind(("127.0.0.1", 0))
            down = f"http://127.0.0.1:{closed.getsockname()[1]}/v1"
            for config in (base, chat):
                result = run(config.replace(endpoint, down))
                require(
                    result.returncode == 1
                    and "turn.failed" in result.stdout
                    and not server.attempts,
                    "protocol",
                    f"unavailable server: {result.stdout[-400:]} {server.attempts}",
                )
        env["HOSTED_CHAT_API_KEY"] = "fixture-only"
        env["CODEX_ACCESS_TOKEN"] = "synthetic-only"
        for config in [base, base.replace('wire_api = "responses"', "")]:
            result = run(config)
            require(result.returncode == 0, "protocol", result.stderr[-500:])
            require(server.attempts == expected * 2, "protocol", str(server.attempts))
            require(
                server.headers_seen
                == [("application/json", "text/event-stream", False)] * 2,
                "protocol",
                f"unexpected headers: {server.headers_seen}",
            )
            first, second = server.requests
            require(
                all(
                    r["stream"]
                    and not r.get("store")
                    and "previous_response_id" not in r
                    for r in server.requests
                )
                and trace(first)["tools"]
                == ["exec_command", "wait_command", "checkpoint", "apply_patch", "read"]
                and first["tools"] == second["tools"]
                and first.get("instructions") == second.get("instructions")
                and first["input"][0].get("role") == "developer"
                and first["input"][1].get("role") == "user"
                and first["input"] == second["input"][:-2]
                and trace(second)["input"][-2:]
                == [
                    {
                        "type": "function_call",
                        "name": "exec_command",
                        "call_id": "call_probe",
                    },
                    {"type": "function_call_output", "call_id": "call_probe"},
                ]
                and "printf profile_smoke" in second["input"][-2]["arguments"]
                and "profile_smoke" in str(second["input"][-1]["output"]),
                "protocol",
                "invalid full-history Responses tool round trip",
            )


class NetworkServer(Recorder):
    """Keep every header and body, to compare the network route with the device's."""

    def respond(self, request, index):
        self.server.headers_seen.append(self.headers)
        if index == 1:
            command = 'printf "key is ${GPU_KEY-hidden}"'
            return 200, reply(True, index, arguments={"cmd": command})
        return 200, reply(False, index)


def check_network(cli):
    """A model server at a private address. Runs in a network namespace of its own."""
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    subprocess.run(["ip", "addr", "add", f"{NETWORK}/32", "dev", "lo"], check=True)
    with (
        listener(NetworkServer, NETWORK) as server,
        listener(NetworkServer) as device,
        listener() as proxy,
        tempfile.TemporaryDirectory() as tmp,
    ):
        root = Path(tmp).resolve()
        env = fixture_env(root)
        cwd = checkout(root, env)
        home = root / "home"
        (home / "freehand.config.toml").write_text("")
        env.pop("NO_PROXY")
        env["HTTP_PROXY"] = env["HTTPS_PROXY"] = f"http://127.0.0.1:{proxy.server_port}"
        env["ALL_PROXY"] = env["HTTP_PROXY"]
        env["GPU_KEY"], env["OPENAI_API_KEY"] = "synthetic-gpu", "synthetic-other"
        env["DEEPSEEK_API_KEY"] = "synthetic-deepseek"
        here = fixture_config(device, "fixture-model")
        there = fixture_config(server, "fixture-model").replace("127.0.0.1", NETWORK)
        keyed = there + 'env_key = "GPU_KEY"\n'

        def run(config, resume=None):
            for each in (server, device):
                each.requests.clear()
                each.attempts.clear()
                each.headers_seen.clear()
            (home / "config.toml").write_text(config)
            result = subprocess.run(
                cli.args("Run the probe", resume=resume),
                check=False,
                cwd=cwd,
                env=env,
                text=True,
                capture_output=True,
                timeout=30,
                stdin=subprocess.DEVNULL,
            )
            require(not proxy.attempts, "network", "used an inherited proxy")
            return result

        def names(seen):
            return {name.lower() for headers in seen for name in headers}

        def complete(config, used, other):
            result = run(config)
            require(
                result.returncode == 0
                and used.attempts == [("POST", "/v1/responses")] * 2
                and not other.attempts
                # The variable that the profile names is kept from commands.
                and ("key is hidden" if config == keyed else "key is synthetic-gpu")
                in str(used.requests[1]["input"][-1]["output"]),
                "network",
                f"{result.stderr[-500:]} {used.attempts} {other.attempts}",
            )
            data = json.loads(result.stdout.splitlines()[0])["data"]
            return data, result.stderr, names(used.headers_seen)

        data, errors, device_headers = complete(here, device, server)
        require(
            "server" not in data and "your network" not in errors,
            "network",
            "a device server was said to be elsewhere",
        )
        started = data["thread_id"]
        words = "another machine on your network, and plain HTTP is not encrypted"
        threads = []
        for config, key in ((there, None), (keyed, "Bearer synthetic-gpu")):
            data, errors, headers = complete(config, server, device)
            require(
                data["server"] == words
                and errors.count(words) == 1
                and ("and the key" in errors) == bool(key)
                and "device" not in data["server"],
                "network",
                f"where the model is was not said: {data} {errors}",
            )
            require(
                all(h.get("Authorization") == key for h in server.headers_seen)
                and headers - {"authorization"} <= device_headers
                and not any(r.get("client_metadata") for r in server.requests),
                "network",
                f"sent more than a device server gets: {headers - device_headers}",
            )
            threads.append(data["thread_id"])
        # A session stays with its kind of server, its address and its key.
        for thread, config, changed in (
            (started, there, "server address"),
            (threads[0], here, "server address"),
            (threads[0], keyed, "credential source"),
            (threads[1], there, "credential source"),
        ):
            result = run(config, resume=thread)
            require(
                result.returncode == 2
                and changed in result.stderr
                and not server.attempts
                and not device.attempts,
                "network",
                f"resumed elsewhere: {result.stderr[-500:]}",
            )
        result = run(there, resume=threads[0])
        require(result.returncode == 0, "network", result.stderr[-500:])
        # A redirect is refused on both wires, back to the approved URL or to the device.
        for wire, path in (("responses", "responses"), ("chat", "chat/completions")):
            for target in (server, device):
                host, port = target.server_address
                server.redirect = f"http://{host}:{port}/v1/{path}"
                config = there.replace('wire_api = "responses"', f'wire_api = "{wire}"')
                result = run(config)
                require(
                    result.returncode == 1
                    and server.attempts == [("POST", f"/v1/{path}")]
                    and not device.attempts,
                    "network",
                    f"followed a redirect: {server.attempts} {device.attempts}",
                )
        # A server of the user's own never gets the key of a hosted service, as from a
        # profile that was copied with only its address changed.
        server.redirect = device.redirect = None
        example = Path(__file__).parents[1] / "docs/skel/deepseek.config.toml"
        (home / "deepseek.config.toml").write_text(example.read_text())
        for config in (here, there):
            result = run(config + 'env_key = "DEEPSEEK_API_KEY"\n')
            require(
                result.returncode == 2
                and "deepseek.config.toml already uses for api.deepseek.com"
                in result.stderr
                and "synthetic" not in result.stderr
                and not server.attempts
                and not device.attempts,
                "network",
                f"took another server's key: {result.stderr[-500:]}",
            )
        complete(keyed, server, device)
    print("Network route checks passed")


def in_namespace(binary):
    """Run `check_network` where a private address can be had without anybody's network."""
    isolated = ["unshare", "--user", "--map-root-user", "--net"]
    tools = shutil.which("unshare") and shutil.which("ip")
    if not tools or subprocess.run([*isolated, "true"], check=False).returncode:
        # The unit tests in config.rs and route.rs still cover the rules.
        print("Network route not run: it needs Linux, ip and an unprivileged unshare")
        return
    command = [*isolated, sys.executable, __file__, "--binary", binary, "--network"]
    subprocess.run(command, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--network", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    cli = Cli(str(args.binary.resolve()), "skel")
    if args.network:
        check_network(cli)
        sys.exit()
    check_identity(cli)
    check_crash(cli)
    check_broken_batches(cli)
    with listener() as server, listener() as proxy:
        check_chatgpt(cli, proxy)
        check_routes(cli, server, proxy)
        check_resume(cli, server, proxy)
    in_namespace(cli.binary)
    print("Route checks passed")
