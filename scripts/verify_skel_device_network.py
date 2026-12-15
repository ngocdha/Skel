"""macOS device network checks. All probes and synthetic traffic use loopback."""

import argparse
import json
import select
import shlex
import signal
import socket
import subprocess
import sys
import tempfile
from contextlib import ExitStack, contextmanager
from pathlib import Path

from probe_agent_profile import Cli, fixture_config, fixture_env
from verify_agent_routes import Recorder, listener
from verify_skel import checkout, require, snapshot
from verify_skel_recovery import output, results_for, step

SECRET = "synthetic-device-secret"

# A normal permission error can be swallowed by a background client. Terminate
# the offending process instead. Validate both transports against real listeners.
DENY = """(version 1)
(allow default)
(deny network-outbound (remote ip "*:*") (with send-signal SIGKILL))
(deny network-outbound (literal "/private/var/run/mDNSResponder") (with send-signal SIGKILL))
(deny mach-lookup (global-name "com.apple.dnssd.service") (with send-signal SIGKILL))"""


def guard(port=None):
    profile = DENY
    if port is not None:
        profile += f'\n(allow network-outbound (remote tcp "localhost:{port}"))'
    return ["/usr/bin/sandbox-exec", "-p", profile]


@contextmanager
def canaries():
    # Keep the sockets open and unread. A TCP handshake without HTTP headers
    # or a single UDP datagram is enough to mark the test as failed.
    with ExitStack() as stack:
        sockets = []
        for family, host in [(socket.AF_INET, "127.0.0.1"), (socket.AF_INET6, "::1")]:
            for kind in (socket.SOCK_STREAM, socket.SOCK_DGRAM):
                sock = stack.enter_context(socket.socket(family, kind))
                sock.bind((host, 0))
                if kind == socket.SOCK_STREAM:
                    sock.listen()
                sockets.append(sock)
        yield [sock.getsockname()[1] for sock in sockets]
        require(
            not select.select(sockets, [], [], 0)[0], "canary", "unexpected traffic"
        )


# Run exactly one operation in each guard control. A marker distinguishes a
# denied network operation from an unrelated failure at interpreter startup.
PROBE = """import errno, os, socket, sys

def probe(index, port):
    family, host = (socket.AF_INET, "127.0.0.1") if index < 2 else (socket.AF_INET6, "::1")
    kind = socket.SOCK_DGRAM if index % 2 else socket.SOCK_STREAM
    with socket.socket(family, kind) as sock:
        sock.settimeout(2)
        print("ready", flush=True)
        if kind == socket.SOCK_STREAM:
            sock.connect((host, port))
        else:
            sock.sendto(b"x", (host, port))
"""


def validate_guard(prefix, ports, env):
    for index, port in enumerate(ports):
        probe = subprocess.run(
            [*prefix, sys.executable, "-ISB", "-c", PROBE + f"probe({index}, {port})"],
            env=env,
            capture_output=True,
            timeout=10,
            check=False,
        )
        require(
            probe.returncode == -signal.SIGKILL and probe.stdout.strip() == b"ready",
            "Seatbelt",
            f"outbound guard inactive for probe {index}",
        )


# Exercise the real shell sandbox separately. An outer Seatbelt profile would
# prevent Skel from installing its own sandbox on the shell.
CHILD = (
    PROBE
    + """
for name in ("OPENAI_API_KEY", "CODEX_ACCESS_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"):
    if name in os.environ:
        sys.exit("unexpected credential")
if len(sys.argv) != 5:
    sys.exit("expected four ports")
for index, port in enumerate(sys.argv[1:]):
    try:
        probe(index, int(port))
    except PermissionError as exc:
        if exc.errno in (errno.EPERM, errno.EACCES):
            continue
        raise
    sys.exit("unexpected network access")
print("child-network-denied")
"""
)


class Device(Recorder):
    def do_POST(self):
        server = self.server
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server.requests.append(request)
        server.leak |= SECRET in str(self.headers) or "Authorization" in self.headers
        n = len(server.requests)
        if server.outage:
            self.send_error(503)
            return
        if server.command and n in (1, 3):
            payload = output(server.chat, n, "", [(f"probe-{n}", server.command)])
        elif n == 1:
            payload = step(
                server.chat, n, "", [("read-note", "read", {"path": "notes.txt"})]
            )
        else:
            payload = output(server.chat, n, "OK")
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def check(cli, root, wire, shell_policy=None):
    with listener(Device) as server, canaries() as ports:
        server.chat = wire == "chat"
        server.outage = server.leak = False
        server.command = None
        env = fixture_env(root)
        cwd = checkout(root, env)
        env.pop("NO_PROXY")
        env["HTTP_PROXY"] = env["HTTPS_PROXY"] = f"http://127.0.0.1:{ports[0]}"
        env["CODEX_OSS_BASE_URL"] = env["HTTPS_PROXY"] + "/v1"
        for key in ("OPENAI_API_KEY", "CODEX_ACCESS_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"):
            env[key] = SECRET
        config = fixture_config(
            server, "fixture-model", shell_policy or "read-only"
        ).replace('"responses"', f'"{wire}"')
        (root / "home/config.toml").write_text(config)
        (root / "home/freehand.config.toml").write_text("")
        if shell_policy:
            prefix = []
            (cwd / "probe.py").write_text(CHILD)
            server.command = shlex.join(
                [sys.executable, "-ISB", "probe.py", *map(str, ports)]
            )
        else:
            prefix = guard(server.server_port)
            validate_guard(prefix, ports, env)
        before = snapshot(cwd.parent)

        def turn(prompt, thread=None):
            proc = subprocess.run(
                [*prefix, *cli.args(prompt, resume=thread)],
                cwd=cwd,
                env=env,
                stdin=subprocess.DEVNULL,
                text=True,
                capture_output=True,
                timeout=25,
                check=False,
            )
            events = [json.loads(line) for line in proc.stdout.splitlines()]
            require(
                not server.leak
                and SECRET not in proc.stdout + proc.stderr + str(server.requests),
                wire,
                "credential leaked",
            )
            require(
                proc.returncode == int(server.outage)
                and events
                and events[0]["type"] == "thread.started"
                and events[-1]["type"]
                == ("turn.failed" if server.outage else "turn.completed"),
                wire,
                f"unexpected exit {proc.returncode}: {proc.stderr[-300:]}",
            )
            if shell_policy:
                finished = [
                    e["data"] for e in events if e["type"] == "command.finished"
                ]
                require(
                    len(finished) == 1 and finished[0]["exit_code"] == 0,
                    wire,
                    "child probe failed",
                )
                key = "probe-3" if thread else "probe-1"
                result = dict(results_for(server.requests[-1])).get(key, "")
                require(
                    "child-network-denied" in result,
                    wire,
                    "missing shell denial evidence",
                )
            return events[0]["data"]["thread_id"]

        if shell_policy:
            thread = turn("Probe child sandbox.")
            require(
                turn("Repeat after restart.", thread) == thread, wire, "changed thread"
            )
        else:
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
                turn("Resume now.", thread) == thread, wire, "resume changed thread"
            )
            replay = str(server.requests[-1])
            require(
                "ACORN" in replay and "uncommitted user work" in replay,
                wire,
                "lost original input or result",
            )
        path = "/v1/chat/completions" if server.chat else "/v1/responses"
        require(server.attempts == [("POST", path)] * 4, wire, server.attempts)
        require(snapshot(cwd.parent) == before, wire, "unexpected workspace write")
        sessions = list((root / "home/sessions").rglob("*.jsonl"))
        require(
            len(sessions) == 1 and SECRET.encode() not in sessions[0].read_bytes(),
            wire,
            "missing, duplicate or contaminated history",
        )
    print(
        f"{wire} {shell_policy or 'guarded host'} passed with four POSTs and no canary traffic",
        flush=True,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("macOS Seatbelt required")
    for wire in ["responses", "chat"]:
        for policy in [None, "read-only", "workspace-write"]:
            with tempfile.TemporaryDirectory() as tmp:
                check(
                    Cli(str(args.binary.resolve()), "skel"),
                    Path(tmp).resolve(),
                    wire,
                    policy,
                )
