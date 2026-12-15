"""macOS only. Run a pinned offline model server and read/resume under Seatbelt."""

import argparse
import json
import signal
import socket
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

from qualify_skel_device import (
    READ,
    RECALL,
    add_device_arguments,
    calls_in,
    get,
    setup,
    sha,
    turn,
)
from verify_skel import require, snapshot
from verify_skel_device_network import canaries, guard, validate_guard

SERVER = "ce4429db70553c8e5c3e9ac536443b290ccaea37895d3a790e51938e6eb8ed9c"


@contextmanager
def offline_server(args, root):
    require(sha(args.server) == SERVER, "server", "unexpected llama-server binary")
    require(sha(args.model) == args.target["model_sha256"], "server", "unexpected GGUF")
    (root / "tmp").mkdir()
    env = {"PATH": "/usr/bin:/bin", "HOME": str(root), "TMPDIR": str(root / "tmp")}
    with canaries() as ports:
        validate_guard(guard(), ports, env)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    cmd = [
        *guard(),
        str(args.server),
        "--offline",
        "--host",
        "127.0.0.1",
        "--port",
        str(port),
        "--model",
        str(args.model),
        "--alias",
        args.target["alias"],
        "--ctx-size",
        str(args.target["context"]),
        "--parallel",
        "1",
        "--jinja",
        "--no-webui",
        "--no-context-shift",
        "--reasoning",
        "off",
        "--temp",
        "0",
        "--seed",
        "35",
        "--n-predict",
        "768",
    ]
    with subprocess.Popen(
        cmd,
        cwd=root,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    ) as proc:
        try:
            deadline = time.monotonic() + 120
            while True:
                require(
                    proc.poll() is None, "server", f"unexpected exit {proc.returncode}"
                )
                require(time.monotonic() < deadline, "server", "startup timed out")
                try:
                    if get(port, "/health").get("status") == "ok":
                        break
                except (ConnectionError, TimeoutError, RuntimeError):
                    pass
                time.sleep(0.25)
            print(
                json.dumps(
                    {"server_sha256": SERVER, "server_guard": "deny outbound IP"}
                ),
                flush=True,
            )
            yield port
            require(proc.poll() is None, "server", f"unexpected exit {proc.returncode}")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
                    raise
    require(
        proc.returncode in (0, -signal.SIGTERM),
        "server",
        f"shutdown exit {proc.returncode}",
    )


def check(args, root):
    env, cwd, home, reader, ticket, original, before, _, header = setup(args, root)
    header.pop("profile_sha256")  # This trial uses only the read-only profile.
    header.update(transport="loopback HTTP SSE", host_guard="model TCP port only")
    print(json.dumps(header), flush=True)
    prefix = guard(args.port)
    with canaries() as ports:
        validate_guard(prefix, ports, env)
        env.pop("NO_PROXY")
        env["HTTP_PROXY"] = env["HTTPS_PROXY"] = f"http://127.0.0.1:{ports[0]}"
        thread = None
        for stage, prompt in [("read", READ), ("resume", RECALL)]:
            code, timed_out, elapsed, events, records = turn(
                args, env, reader, home, prompt, thread, prefix=prefix
            )
            require(
                code == 0
                and not timed_out
                and events
                and events[0]["type"] == "thread.started"
                and events[-1]["type"] == "turn.completed",
                stage,
                f"unexpected Skel exit {code}",
            )
            current = events[0]["data"]["thread_id"]
            require(thread is None or current == thread, stage, "thread changed")
            thread = current
            tools = [call["name"] for call in calls_in(records)]
            require(tools == ["read"], stage, "expected exactly one cumulative read")
            require(
                any(
                    e["type"] == "message" and ticket in e["data"]["text"]
                    for e in events
                ),
                stage,
                "missing ticket",
            )
            require(
                snapshot(reader) == original and snapshot(cwd.parent) == before,
                stage,
                "unexpected write",
            )
            print(
                json.dumps(
                    {
                        "wire": args.wire,
                        "stage": stage,
                        "seconds": elapsed,
                        "cumulative_tools": tools,
                        "recall": True,
                    }
                ),
                flush=True,
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ["binary", "server", "model"]:
        parser.add_argument(
            f"--{name}",
            type=lambda path: Path(path).resolve(strict=True),
            required=True,
        )
    add_device_arguments(parser)
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("macOS Seatbelt required")
    with (
        tempfile.TemporaryDirectory() as temp,
        offline_server(args, Path(temp).resolve()) as args.port,
    ):
        for args.wire in ["responses", "chat"]:
            with tempfile.TemporaryDirectory() as work:
                check(args, Path(work).resolve())
    print(json.dumps({"guarded_read_and_resume": "passed"}))
