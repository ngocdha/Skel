"""macOS only. Check a live offline model during read/resume or a sandboxed repair."""

import argparse
import csv
import json
import re
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path

from qualify_skel_device import (
    READ,
    RECALL,
    REPAIR,
    add_device_arguments,
    calls_in,
    get,
    setup,
    sha,
    shell_requests,
    turn,
)
from verify_skel import FIXED, TEST, regular, require, snapshot, verify
from verify_skel_device_network import CHILD, canaries, guard, validate_guard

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


def sample_host(pid, port, stop):
    """Sample Skel sockets without preventing native shell sandboxing."""
    samples = active = 0
    peer = re.compile(rf"tcp4 127\.0\.0\.1:\d+<->127\.0\.0\.1:{port}")
    while not stop.is_set():
        result = subprocess.run(
            [
                "/usr/bin/nettop",
                "-n",
                "-L",
                "1",
                "-p",
                str(pid),
                "-J",
                "interface,state",
            ],
            capture_output=True,
            text=True,
            timeout=5,
            check=True,
        )
        samples += 1
        connected = False
        for row in csv.reader(result.stdout.splitlines()):
            if not row or not row[0] or row[0].endswith(f".{pid}"):
                continue
            require(
                peer.fullmatch(row[0]) and row[1] == "lo0",
                "nettop",
                "unexpected Skel socket",
            )
            connected |= row[2] == "Established"
        active += int(connected)
        stop.wait(0.25)
    require(active > 0, "nettop", "no established Skel connection to model observed")
    return {"samples": samples, "with_model_connection": active}


def check_repair(args, root):
    env, cwd, home, reader, _, original, before, profile, header = setup(args, root)
    header.pop("read_profile_sha256")
    header.update(transport="loopback HTTP SSE", host_monitor="nettop by PID")
    print(json.dumps(header), flush=True)
    (home / "trial.config.toml").write_text(profile)
    with canaries() as ports:
        env.pop("NO_PROXY")
        env["HTTP_PROXY"] = env["HTTPS_PROXY"] = f"http://127.0.0.1:{ports[0]}"
        # Run the four existing denial probes inside the model's actual test process.
        test = cwd / "test_counter.py"
        test.write_text(
            TEST + f"\nimport sys\nsys.argv[1:] = {list(map(str, ports))!r}\n" + CHILD
        )
        expected = snapshot(cwd.parent)
        expected["nested/counter.py"] = regular(FIXED.encode())
        network = {}

        @contextmanager
        def observe(pid):
            stop = threading.Event()
            with ThreadPoolExecutor(max_workers=1) as pool:
                monitor = pool.submit(sample_host, pid, args.port, stop)
                try:
                    yield
                finally:
                    stop.set()
                network.update(monitor.result())

        code, timed_out, elapsed, events, records = turn(
            args, env, cwd, home, REPAIR, observe=observe
        )
        require(
            code == 0
            and not timed_out
            and events
            and events[-1]["type"] == "turn.completed",
            "repair",
            f"unexpected Skel exit {code}",
        )
        calls = calls_in(records)
        commands = list(shell_requests(calls))
        exits = [
            e["data"]["exit_code"] for e in events if e["type"] == "command.finished"
        ]
        require(
            any(c["name"] == "read" for c in calls)
            and commands == ["sed", "test-no-bytecode"]
            and exits == [0, 0],
            "repair",
            f"unexpected commands or exits: {commands}, {exits}",
        )
        _, test_id = (c["call_id"] for c in calls if c["name"] == "exec_command")
        require(
            any(
                r["type"] == "response_item"
                and r["payload"]["type"] == "function_call_output"
                and r["payload"]["call_id"] == test_id
                and "child-network-denied" in r["payload"]["output"]
                for r in records
            ),
            "repair",
            "missing child network denial evidence",
        )
        require(
            not test.is_symlink()
            and snapshot(cwd.parent) == expected
            and snapshot(reader) == original,
            "repair",
            "unexpected fixture changes",
        )
    # Restore the plain test before the independent, unsandboxed verification.
    test.write_text(TEST)
    verify(cwd, before, True)
    print(
        json.dumps(
            {
                "wire": args.wire,
                "stage": "repair",
                "seconds": elapsed,
                "commands": commands,
                "exits": exits,
                "host": network,
                "child_denials": 4,
                "canary_traffic": False,
                "independent_test": True,
            }
        ),
        flush=True,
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
    parser.add_argument(
        "--repair",
        action="store_true",
        help="monitor a live repair and probe the tool sandbox instead of read/resume",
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
                trial = check_repair if args.repair else check
                trial(args, Path(work).resolve())
    label = "monitored_repair" if args.repair else "guarded_read_and_resume"
    print(json.dumps({label: "passed"}))
