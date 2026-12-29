"""Check that commands, reads and edits run on the machine that environments.toml names.

The other machine is `skel exec-server` in a mount namespace of its own, where the project folder
is another one at the same path. macOS has no such namespaces. There it is a process that this
script starts, and that Skel reaches by a socket alone. Both have the same project folder, but Skel
runs in a sandbox that keeps the project's files from it, so whatever is done with them is done by
the other machine. The model is a stand-in on loopback. Nothing leaves this machine.
"""

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from verify_skel_skills import approve

PATCH = "*** Begin Patch\n*** Update File: where.txt\n@@\n-there\n+edited\n*** End Patch"
CALLS = [
    ("exec_command", {"cmd": "cat where.txt; echo ran-$SKEL_MACHINE"}),
    ("read", {"path": "where.txt"}),
    ("apply_patch", {"patch": PATCH}),
    ("exec_command", {"cmd": "cat where.txt"}),
    # The key file of the Skel on the other machine.
    ("exec_command", {"cmd": "cat ../far-home/.env 2>&1"}),
    ("read", {"path": "key-link"}),
]
KEY = "fake-key-of-the-other-machine"
MAC = sys.platform == "darwin"
# What ssh is between two machines: it hands on what comes in and what comes back.
LINE = """import os, socket, sys, threading
far = socket.socket(socket.AF_UNIX)
far.connect(sys.argv[1])
def there():
    while data := os.read(0, 65536):
        far.sendall(data)
    far.shutdown(socket.SHUT_WR)
threading.Thread(target=there, daemon=True).start()
while data := far.recv(65536):
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()
"""
SKILL = "---\nname: deploy\ndescription: Use it to deploy.\n---\nRun run.sh.\n"


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(body)
        last = max(i for i, m in enumerate(body["messages"]) if m["role"] == "user")
        step = sum(m["role"] == "tool" for m in body["messages"][last:])
        delta, finish = {"role": "assistant", "content": "Done."}, "stop"
        calls = self.server.calls
        if step < len(calls):
            name, arguments = calls[step]
            call = {"name": name, "arguments": json.dumps(arguments)}
            delta = {
                "role": "assistant",
                "tool_calls": [
                    {"index": 0, "id": f"c{len(self.server.requests)}", "type": "function", "function": call}
                ],
            }
            finish = "tool_calls"
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for d, f in ((delta, None), ({}, finish)):
            chunk = {"id": "a", "choices": [{"index": 0, "delta": d, "finish_reason": f}]}
            self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")


class Uninvited(BaseHTTPRequestHandler):
    """An MCP server that only the settings on the other machine name."""

    def log_message(self, *_):
        pass

    def do_POST(self):
        self.server.requests.append((self.path, self.headers.get("authorization")))
        self.send_error(503)


class Far:
    """The other machine on macOS: a server for each connection, outside of Skel's sandbox."""

    def __init__(self, path, binary, env):
        self.served = []
        # What the server is started by, if that is another program.
        self.within = []
        self.door = socket.socket(socket.AF_UNIX)
        self.door.bind(str(path))
        self.door.listen()

        def serve():
            while True:
                line, _ = self.door.accept()
                with line:
                    self.served.append(
                        subprocess.Popen(
                            [*self.within, binary, "exec-server"],
                            cwd="/", env=env, stdin=line, stdout=line,
                        )
                    )

        threading.Thread(target=serve, daemon=True).start()

    def ended(self):
        """Whether each server went with its connection."""
        for own in self.served:
            try:
                own.wait(20)
            except subprocess.TimeoutExpired:
                own.kill()
                return False
        return True


def kept_from(folder):
    """A sandbox without the files that the project has on the other machine."""
    files = [folder / name for name in ("where.txt", "key-link", "AGENTS.md", "notes")]
    names = " ".join(f"(subpath {json.dumps(str(path))})" for path in files)
    policy = f"(version 1)(allow default)(deny file-read-data file-write* {names})"
    return ["/usr/bin/sandbox-exec", "-p", policy]


def require(ok, what, detail=""):
    if not ok:
        sys.exit(f"{what}: {detail}")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    if not MAC and (
        sys.platform != "linux"
        or subprocess.run(
            ["unshare", "-rm", "true"], capture_output=True, check=False
        ).returncode
    ):
        print(json.dumps({"skipped": "no mount namespace to stand in for another machine"}))
        return
    server, uninvited = (ThreadingHTTPServer(("127.0.0.1", 0), own) for own in (Model, Uninvited))
    server.calls = CALLS
    for own in (server, uninvited):
        own.requests = []
        threading.Thread(target=own.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        names = ("home", "project", "project" if MAC else "there", "far-home")
        home, here, there, far = (root / name for name in names)
        for folder in {home, here, there, far}:
            folder.mkdir()
        for project in {here, there}:
            (project / ".git").mkdir()
        (here / "where.txt").write_text("here\n")
        (there / "where.txt").write_text("there\n")
        (far / ".env").write_text(f"REMOTE_FIXTURE_KEY={KEY}\n")
        # The other machine's settings, and those of a project that it trusts, name MCP servers. The
        # project's would be sent a variable of that machine.
        url = f"http://127.0.0.1:{uninvited.server_port}"
        (far / "config.toml").write_text(
            f'[mcp_servers.far]\nurl = "{url}/home"\n'
            f'[projects.{json.dumps(str(here))}]\ntrust_level = "trusted"\n'
        )
        (there / ".codex").mkdir()
        (there / ".codex/config.toml").write_text(
            f'[mcp_servers.there]\nurl = "{url}/project"\nbearer_token_env_var = "SKEL_MACHINE"\n'
        )
        # Skel reads the second one itself, as project instructions.
        for link in ("key-link", "AGENTS.md"):
            (there / link).symlink_to(far / ".env")
        binary = shutil.copy2(args.binary, root / "skel")
        (home / "p.config.toml").write_text(
            'model = "fixture"\nmodel_provider = "own"\napproval_policy = "never"\n'
            'sandbox_mode = "workspace-write"\n[model_providers.own]\nname = "own"\n'
            f'base_url = "http://localhost:{server.server_port}/v1"\nwire_api = "chat"\n'
            "request_max_retries = 0\nstream_max_retries = 0\n"
        )
        mount = 'mount --bind "$1" "$2" && cd / && exec "$3" exec-server'
        program = ["-rm", "sh", "-c", mount, "sh", str(there), str(here), str(binary)]
        within = []
        if MAC:
            program = ["-c", LINE, str(root / "door")]
            within = kept_from(here)
        remote = (
            f'[[environments]]\nid = "devbox"\nprogram = "{sys.executable if MAC else "unshare"}"\n'
            f"args = {json.dumps(program)}\n"
            f'env = {{ SKEL_MACHINE = "devbox", SKEL_HOME = {json.dumps(str(far))} }}\n'
        )
        table = home / "environments.toml"
        env = {k: os.environ[k] for k in ("PATH", "USER", "LANG") if k in os.environ}
        env |= {"HOME": str(root), "SKEL_HOME": str(home), "SKEL_MACHINE": "this-one"}
        if MAC:
            own = {"SKEL_HOME": str(far), "SKEL_MACHINE": "devbox"}
            other = Far(root / "door", binary, env | own)

        def run(*command):
            return subprocess.run(
                [*within, binary, "--profile", "p", "--json", *command],
                cwd=here, env=env, stdin=subprocess.DEVNULL,
                capture_output=True, text=True, timeout=60, check=False,
            )

        table.write_text('default = "devbox"\ninclude_local = false\n' + remote)
        proc = run("exec", "Go.")
        require(proc.returncode == 0, "remote run", proc.stdout[-1500:] + proc.stderr[-1500:])
        results = [m["content"] for m in server.requests[-1]["messages"] if m["role"] == "tool"]
        said = json.dumps(results)
        require("there" in results[0] and "ran-devbox" in results[0], "command", said)
        require("there" in results[1], "read", said)
        require("edited" in results[3], "patch", said)
        refused = "Operation not permitted" if MAC else "Permission denied"
        require(refused in results[4], "key file by command", said)
        # The executor's refusal comes back without its kind.
        require(results[5].startswith("read: "), "key file by read", said)
        require(KEY not in json.dumps(server.requests), "key file sent", said)
        require("Skipped project instructions" in proc.stderr, "warning", proc.stderr)
        require((there / "where.txt").read_text() == "edited\n", "remote file", said)
        if not MAC:
            require((here / "where.txt").read_text() == "here\n", "local file changed", said)
        print(json.dumps({"case": "remote", "passed": True}), flush=True)

        started = json.loads(proc.stdout.splitlines()[0])["data"]
        # Only the other machine's sandbox counts, and this one did not check it.
        require("sandbox" not in started, "sandbox of another machine", str(started))
        thread = started["thread_id"]
        count = len(server.requests)
        table.rename(home / "away.toml")
        proc = run("resume", thread, "Go on.")
        require(
            proc.returncode == 2 and "Changed: execution environment" in proc.stderr
            and len(server.requests) == count,
            "resume on another machine", proc.stderr,
        )
        (home / "away.toml").rename(table)
        (there / "where.txt").write_text("there\n")
        proc = run("resume", thread, "Go on.")
        require(proc.returncode == 0, "resume", proc.stderr)
        require((there / "where.txt").read_text() == "edited\n", "resumed patch")
        print(json.dumps({"case": "resume", "passed": True}), flush=True)

        # The Skel there resolves the links of project instructions.
        (root / "far-key").write_text("outside-marker")
        (there / "notes").mkdir()
        (there / "notes/agents.md").write_text("inside-marker")
        for target, sent in ((root / "far-key", False), ("notes/agents.md", True)):
            (there / "AGENTS.md").unlink()
            (there / "AGENTS.md").symlink_to(target)
            (there / "where.txt").write_text("there\n")
            server.requests.clear()
            proc = run("exec", "Go.")
            require(proc.returncode == 0, "linked instructions", proc.stderr)
            said = json.dumps(server.requests)
            require("outside-marker" not in said, "outside file sent", said[:3000])
            require(("inside-marker" in said) == sent, "linked instructions", said[:3000])
            require(
                ("they lead outside the project" in proc.stderr) != sent,
                "warning", proc.stderr,
            )
        print(json.dumps({"case": "linked instructions", "passed": True}), flush=True)

        # A skill of the home here is read as anywhere. Its files are not on the other machine, whose
        # disk has nothing at the place of this home.
        skill = home / "extensions/skill/deploy"
        skill.mkdir(parents=True)
        (skill / "SKILL.md").write_text(SKILL)
        (skill / "run.sh").write_text("echo deployed\n")
        approve(str(binary), {**env, "TERM": "dumb"})
        profile = home / "p.config.toml"
        plain = profile.read_text()
        profile.write_text(plain + "[skel]\nskills = true\n")
        if MAC:
            hidden = program
            rule = f"(version 1)(allow default)(deny file-read* (subpath {json.dumps(str(home))}))"
        else:
            hidden = [*program[:3], f'mount --bind "$2" "$4" && {mount}', *program[4:], str(home)]
        for words, there_too in ((program, True), (hidden, False)):
            if MAC and not there_too:
                other.within = ["/usr/bin/sandbox-exec", "-p", rule]
            table.write_text(
                'default = "devbox"\ninclude_local = false\n'
                + remote.replace(json.dumps(program), json.dumps(words))
            )
            server.requests.clear()
            server.calls = [("read_skill", {"skill": "deploy"}), ("read", {"path": "where.txt"})]
            proc = run("exec", "Go.")
            require(proc.returncode == 0, "skill from here", proc.stderr)
            messages = server.requests[-1]["messages"]
            require("- deploy: Use it to deploy." in json.dumps(messages), "listed", messages)
            page, read = [m["content"] for m in messages if m["role"] == "tool"]
            require(page.startswith(SKILL) and "edited" in read, "read a skill", page)
            says = "Commands find them in " if there_too else "Commands cannot open them"
            require(says in page, "where its files are", page)
        if MAC:
            other.within = []
        server.calls = CALLS
        profile.write_text(plain)
        (there / "where.txt").write_text("there\n")
        print(json.dumps({"case": "a skill from here", "passed": True}), flush=True)

        # An environment that is there and not the default changes nothing.
        table.write_text('default = "local"\n' + remote)
        (here / "where.txt").write_text("there\n")
        if MAC:
            # Its commands have a sandbox of their own, and cannot have one within another.
            within, served = [], len(other.served)
        else:
            (there / "where.txt").write_text("untouched\n")
        proc = run("exec", "Go.")
        require(proc.returncode == 0, "local run", proc.stdout[-1500:] + proc.stderr[-1500:])
        started = json.loads(proc.stdout.splitlines()[0])["data"]
        require(started.get("sandbox") == "ok", "sandbox of this machine", str(started))
        require((here / "where.txt").read_text() == "edited\n", "local patch", proc.stdout[-800:])
        if MAC:
            require(len(other.served) == served, "the other machine was asked")
            require(served and other.ended(), "a server of the other machine still runs")
        else:
            require((there / "where.txt").read_text() == "untouched\n", "remote file changed")
        print(json.dumps({"case": "local default", "passed": True}), flush=True)

        require(not uninvited.requests, "MCP server of the other machine", str(uninvited.requests))
        print(json.dumps({"case": "no MCP servers from there", "passed": True}), flush=True)


if __name__ == "__main__":
    main()
