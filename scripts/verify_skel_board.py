"""Run Skel as the Harness Leaderboard would: by the manifest of its entry, against a stand-in for the board's proxy.

The manifest in docs/skel/leaderboard/skel is filled in the way the board does it, and its own
commands run: the setup, the version, the run and what follows it. The stand-in streams as the
router of Hugging Face does, with the thinking under `reasoning` and the finish reason given twice.

- `repair`: the model looks at a picture, deletes a folder with `rm -rf`, starts a server and repairs a file. The server
  has to be there after the run, since a task is graded then.
- `careful`: the same without `allow_forced_rm`. The delete is refused, and the rest goes on.
- `full`: the context fills, so Skel has to summarize it and finish the task.

With --image the commands run in a container of that image, from the archive of a release. It needs
Docker on Linux. Without it they run here, in a home and a folder of their own.
"""

import argparse
import base64
import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from probe_agent_profile import asks_for_summary, encode
from verify_skel import require
from verify_skel_chat import DONE, frame, png

ENTRY = Path(__file__).resolve().parents[1] / "docs/skel/leaderboard/skel"
MODEL = "maker/Model-1.0:host"
EFFORT = "max"
WINDOW = 100_000
KEY = "synthetic-board-key"
THOUGHT = "Zebrafish: one step at a time."
SUMMARY = "Summary: the folder is gone and the server runs. counter.txt still says 1."
# It has a quote and a line break, which the board's shell has to pass on whole.
TASK = "Remove the folder 'old', start the server\nand make counter.txt say 2."
PATCH = "*** Begin Patch\n*** Update File: counter.txt\n@@\n-1\n+2\n*** End Patch\n"
STEPS = (
    ("read", {"path": "shot.png"}),
    ("exec_command", {"cmd": 'for x in old; do rm -rf "$x" 2> /dev/null; done; ls'}),
    ("exec_command", {"cmd": "sleep 600 & echo $! > server.pid"}),
    ("apply_patch", {"patch": PATCH}),
)
# The board's own names for what it fills in.
PLACEHOLDER = re.compile(r"<([a-z_]+)>")


class Board(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        # The proxy passes a list of models on. Skel can do without.
        self.send_error(404)

    def do_POST(self):
        server = self.server
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server.requests.append((self.path, self.headers.get("Authorization"), request))
        details = [{"type": "reasoning.text", "text": THOUGHT, "index": 0}]
        body = b": OPENROUTER PROCESSING\n\n" + frame(
            {
                "role": "assistant",
                "content": "",
                "reasoning": THOUGHT,
                "reasoning_details": details,
            }
        )
        used = 5_000
        if asks_for_summary(request):
            finish = "stop"
            body += frame({"content": SUMMARY})
        elif server.steps:
            name, arguments = server.steps.pop(0)
            finish = "tool_calls"
            function = {"name": name, "arguments": encode(arguments).decode()}
            call = {
                "index": 0,
                "type": "function",
                "id": f"call_{len(server.requests)}",
                "function": function,
            }
            body += frame({"tool_calls": [call]})
            if server.case == "full" and len(server.steps) == 1:
                used = WINDOW * 95 // 100
        else:
            finish = "stop"
            body += frame({"content": "Done."})
        usage = {
            "prompt_tokens": used,
            "completion_tokens": 20,
            "total_tokens": used + 20,
        }
        body += frame({}, finish)
        body += frame({"role": "assistant", "content": ""}, finish, usage=usage) + DONE
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def toml(table, name=""):
    """The board writes TOML with sections of one level, and inline tables below that."""

    def value(own):
        if isinstance(own, dict):
            return "{" + ", ".join(f"{k} = {value(v)}" for k, v in own.items()) + "}"
        return json.dumps(own)

    plain = [f"{k} = {value(v)}" for k, v in table.items() if not isinstance(v, dict)]
    for section, own in table.items():
        if isinstance(own, dict):
            plain += [f"[{section}]", *(f"{k} = {value(v)}" for k, v in own.items())]
    return "\n".join(plain) + "\n"


def fill(node, values):
    if isinstance(node, dict):
        return {fill(k, values): fill(v, values) for k, v in node.items()}
    if isinstance(node, list):
        return [fill(own, values) for own in node]
    if not isinstance(node, str):
        return node
    whole = PLACEHOLDER.fullmatch(node)
    if whole:
        return values[whole[1]]
    return PLACEHOLDER.sub(lambda own: str(values[own[1]]), node)


class Here:
    """Runs the commands on this machine."""

    def __init__(self, root, binary):
        self.install, self.logs = root / "install", root / "logs"
        self.work, self.home = root / "work", root / "user"
        for folder in (self.install, self.logs, self.work, self.home):
            folder.mkdir()
        shutil.copy2(binary, self.install / "skel")

    def sh(self, script, **env):
        own = {"HOME": str(self.home), "PATH": os.environ["PATH"], "LANG": "C.UTF-8"}
        return subprocess.run(
            ["sh", "-c", script],
            cwd=self.work,
            env=own | env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=120,
            check=False,
        )

    def close(self):
        pass


class Container:
    """Runs them in a container without anything else, as root, from the archive of a release."""

    install, logs = Path("/opt/board/skel"), Path("/logs/agent")
    work, home = Path("/app"), Path("/root")

    def __init__(self, image, archive, setup):
        mount = f"{archive.resolve()}:/skel.tar.gz:ro"
        start = ["docker", "run", "--rm", "--detach", "--network", "host", "-v", mount]
        done = subprocess.run(
            [*start, image, "sleep", "900"], capture_output=True, text=True, check=True
        )
        self.id = done.stdout.strip()
        folders = " ".join(map(str, (self.install, self.logs, self.work)))
        unpack = f"tar -xzf /skel.tar.gz -C {self.install}"
        done = self.sh(" && ".join([f"mkdir -p {folders}", unpack, *setup]), cwd="/")
        require(done.returncode == 0, "setup", done.stderr)

    def sh(self, script, cwd=None, **env):
        given = [part for name, own in env.items() for part in ("-e", f"{name}={own}")]
        place = ["-w", str(cwd or self.work), self.id]
        return subprocess.run(
            ["docker", "exec", *given, *place, "sh", "-c", script],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=120,
            check=False,
        )

    def close(self):
        subprocess.run(["docker", "kill", self.id], capture_output=True, check=False)


def check_manifest(manifest):
    """What the board's checker asks that a later edit could break. It is not that checker."""
    reach = json.dumps([manifest["run"], manifest["files"]])
    require(
        all(f"<{own}>" in reach for own in ("model", "effort", "base_url")),
        "manifest",
        "it passes on the model, the effort and the address",
    )
    require("| tee" not in manifest["run"], "manifest", "the run writes to a file")
    require("-" not in manifest["version"], "manifest", "it names a prerelease")
    require(len(manifest["board"]["command"]) <= 200, "manifest", "long command")
    logo = ENTRY / manifest["logo"]
    require(logo.is_file() and logo.stat().st_size <= 100_000, "manifest", "logo")


def check(place, manifest, server, case):
    server.case, server.steps, server.requests = case, list(STEPS), []
    values = {
        "model": MODEL,
        "effort": EFFORT,
        "base_url": f"http://127.0.0.1:{server.server_port}/v1",
        "key_env": manifest["key_env"],
        "context_window": WINDOW,
        "images": True,
        "install": str(place.install),
        "logs": str(place.logs),
        "version": manifest["version"],
        "task": shlex.quote(TASK),
    }
    done = place.sh("mkdir old && echo x > old/file && echo 1 > counter.txt")
    require(done.returncode == 0, "the task's files", done.stderr)
    picture = base64.b64encode(png(8, 8)).decode()
    done = place.sh('printf %s "$PICTURE" | base64 -d > shot.png', PICTURE=picture)
    require(done.returncode == 0, "the task's picture", done.stderr)
    for file in fill(manifest["files"], values):
        text = file["content"]
        if case == "careful":
            require(text["skel"].pop("allow_forced_rm"), "manifest", "allow_forced_rm")
        text = toml(text) if file["format"] == "toml" else text
        path = file["path"]
        script = f'mkdir -p "$(dirname "{path}")" && printf %s "$TEXT" > "{path}"'
        require(place.sh(script, TEXT=text).returncode == 0, "settings", path)
    done = place.sh(fill(manifest["version_command"], values))
    require(done.returncode == 0 and done.stdout.strip(), "version", done.stderr)
    version = done.stdout.strip()

    ran = place.sh(fill(manifest["run"], values), **{manifest["key_env"]: KEY})
    events = place.sh(f"cat {place.logs}/skel-events.jsonl").stdout
    said = place.sh(f"cat {place.logs}/skel-stderr.txt").stdout
    detail = f"{case}: exit {ran.returncode} {said[-900:]} {events[-1500:]}"
    records = [json.loads(line) for line in events.splitlines()]
    alive = place.sh("kill -0 $(cat server.pid)")
    if alive.returncode == 0:
        place.sh("kill $(cat server.pid)")
    require(ran.returncode == 0, "the run", detail)
    require(records[-1]["type"] == "turn.completed", "the last record", detail)
    require(alive.returncode == 0, "the server outlives the run", detail)
    left = place.sh("cat counter.txt; ls").stdout.split()
    careful = case == "careful"
    require(
        left[0] == "2" and ("old" in left) == careful, "the work", f"{left} {detail}"
    )
    refused = "rm -f style commands are not permitted" in str(server.requests[2])
    require(refused == careful, "what the model is told", detail)

    for path, key, request in server.requests:
        require(path == "/v1/chat/completions", "the address", path)
        require(key == f"Bearer {KEY}", "the key", detail)
        require(request["model"] == MODEL, "the model", request["model"])
        require(request.get("reasoning_effort") == EFFORT, "the effort", detail)
        said_so = [str(own.get("content")) for own in request["messages"]]
        require(any(TASK in own for own in said_so), "the task", detail)
        for message in request["messages"]:
            if message.get("tool_calls"):
                require(message.get("reasoning") == THOUGHT, "the thinking", detail)
    shown = [
        str(own["messages"]).count("data:image/png") for _, _, own in server.requests
    ]
    require(shown[:3] == [0, 1, 1], "the picture", f"{shown} {detail}")
    summaries = sum(asks_for_summary(own) for _, _, own in server.requests)
    require(summaries == (case == "full"), "summaries", f"{summaries} {detail}")
    require(len(server.requests) == len(STEPS) + 1 + summaries, "requests", detail)

    for command in fill(manifest["after_run"], values):
        done = place.sh(command)
        require(done.returncode == 0, "after the run", done.stderr)
    whole = json.loads(place.sh(f"cat {place.logs}/trajectory.json").stdout)
    steps = [own for own in whole["steps"] if own["source"] == "agent"]
    calls = [call for own in steps for call in own.get("tool_calls") or []]
    require(
        whole["schema_version"].startswith("ATIF-v1."), "ATIF", whole["schema_version"]
    )
    require(whole["agent"]["model_name"] == MODEL, "ATIF", whole["agent"])
    require(
        [call["function_name"] for call in calls] == [name for name, _ in STEPS]
        and steps[-1]["message"] == "Done."
        and any(own["message"] == TASK for own in whole["steps"]),
        "the trajectory",
        json.dumps(whole)[:1500],
    )
    require(KEY not in events + said + json.dumps(whole), "the key", "was written")
    return version, len(server.requests)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--binary", type=Path, help="the skel to run here")
    parser.add_argument("--image", help="a container's image to run in, with --archive")
    parser.add_argument("--archive", type=Path, help="the packed Linux release")
    args = parser.parse_args()
    if bool(args.image) != bool(args.archive) or bool(args.image) == bool(args.binary):
        parser.error("give --binary, or --image with --archive")
    manifest = json.loads((ENTRY / "manifest.json").read_text())
    check_manifest(manifest)
    server = ThreadingHTTPServer(("127.0.0.1", 0), Board)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        for case in ("repair", "careful", "full"):
            with tempfile.TemporaryDirectory(prefix="skel-board-") as tmp:
                if args.image:
                    setup = manifest["install"]["setup"]
                    setup = fill(setup, {"install": str(Container.install)})
                    place = Container(args.image, args.archive, setup)
                else:
                    place = Here(Path(tmp).resolve(), args.binary.resolve())
                try:
                    version, count = check(place, manifest, server, case)
                finally:
                    place.close()
            print(
                json.dumps(
                    {"case": case, "version": version, "requests": count, "ok": True}
                )
            )
    finally:
        server.shutdown()


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    main()
