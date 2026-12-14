"""macOS only. Exercise device startup, a read, outage and cold resume under Seatbelt."""

import argparse
import errno
import json
import subprocess
import sys
import tempfile
from pathlib import Path

from probe_agent_profile import Cli, fixture_config, fixture_env, reply
from verify_agent_routes import Recorder, listener
from verify_skel import checkout, require, snapshot
from verify_skel_chat import DONE, frame
from verify_skel_recovery import output


class Device(Recorder):
    def do_POST(self):
        server = self.server
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server.requests.append(request)
        n = len(server.requests)
        if server.outage:
            self.send_error(503)
            return
        if n == 1:
            args = {"path": "notes.txt"}
            if server.chat:
                call = {
                    "type": "function",
                    "index": 0,
                    "id": "read-note",
                    "function": {"name": "read", "arguments": json.dumps(args)},
                }
                payload = frame({"tool_calls": [call]}, "tool_calls") + DONE
            else:
                payload = reply(
                    True, n, tool="read", arguments=args, call_id="read-note"
                )
        else:
            payload = output(server.chat, n, "OK")
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def check(cli, root, wire):
    with listener(Device) as server, listener() as canary:
        server.chat = wire == "chat"
        server.outage = False
        env = fixture_env(root)
        cwd = checkout(root, env)
        before = snapshot(cwd.parent)
        env.pop("NO_PROXY")
        env["HTTP_PROXY"] = env["HTTPS_PROXY"] = (
            f"http://127.0.0.1:{canary.server_port}"
        )
        env["CODEX_OSS_BASE_URL"] = env["HTTPS_PROXY"] + "/v1"
        env["OPENAI_API_KEY"] = "synthetic-device-secret"
        env["CLAUDE_CODE_OAUTH_TOKEN"] = "synthetic-device-secret"
        config = fixture_config(server, "fixture-model").replace(
            '"responses"', f'"{wire}"'
        )
        (root / "home/config.toml").write_text(config)
        (root / "home/freehand.config.toml").write_text("")
        profile = f"""(version 1)
(allow default)
(deny network-outbound (remote ip "*:*"))
(allow network-outbound (remote ip "localhost:{server.server_port}"))"""

        def start(args):
            return subprocess.run(
                ["/usr/bin/sandbox-exec", "-p", profile, *args],
                cwd=cwd,
                env=env,
                stdin=subprocess.DEVNULL,
                text=True,
                capture_output=True,
                timeout=25,
                check=False,
            )

        # Verify actual denial using another listening loopback port. No external probe.
        negative = start(
            [
                sys.executable,
                "-ISB",
                "-c",
                f'import socket; print(socket.socket().connect_ex(("127.0.0.1",{canary.server_port})))',
            ]
        )
        require(
            negative.returncode == 0
            and int(negative.stdout) in (errno.EPERM, errno.EACCES),
            wire,
            "canary was not blocked",
        )

        def turn(prompt, thread=None):
            proc = start(cli.args(prompt, resume=thread))
            events = [json.loads(line) for line in proc.stdout.splitlines()]
            require(
                "synthetic-device-secret"
                not in proc.stdout + proc.stderr + str(server.requests),
                wire,
                "credential leaked",
            )
            require(
                (proc.returncode == 1 if server.outage else proc.returncode == 0)
                and events
                and events[-1]["type"]
                == ("turn.failed" if server.outage else "turn.completed"),
                wire,
                proc.stderr[-500:],
            )
            return events[0]["data"]["thread_id"]

        thread = turn("Read notes.txt. Retain marker ACORN.")
        require(
            len(server.requests) == 2
            and "uncommitted user work" in str(server.requests[-1]),
            wire,
            "missing read result",
        )
        server.outage = True
        require(
            turn("Check outage.", thread) == thread and len(server.requests) == 3,
            wire,
            "unexpected outage retry",
        )
        server.outage = False
        require(
            turn("Resume now.", thread) == thread and len(server.requests) == 4,
            wire,
            "resume changed thread",
        )
        replay = str(server.requests[-1])
        require(
            "ACORN" in replay and "uncommitted user work" in replay,
            wire,
            "lost original input or result",
        )
        path = "/v1/chat/completions" if server.chat else "/v1/responses"
        require(
            not canary.attempts and server.attempts == [("POST", path)] * 4,
            wire,
            server.attempts,
        )
        require(snapshot(cwd.parent) == before, wire, "unexpected workspace write")
        print(
            f"{wire} passed with one allowed loopback port, four model POSTs and no proxy requests"
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("macOS Seatbelt required")
    for wire in ["responses", "chat"]:
        with tempfile.TemporaryDirectory() as tmp:
            check(Cli(str(args.binary.resolve()), "skel"), Path(tmp).resolve(), wire)
