"""Check what the commands of a session reach of the network, and the login that they never see.

A stand-in for a model server has the real sandbox run commands. A planted `gh` gives a token, and a small
web server on this machine is the only site. Nothing else is contacted, so the swap of the token at GitHub is
not checked here: the unit tests of `codex-network-proxy` do that.

    python3 scripts/verify_skel_network.py --binary codex-rs/target/debug/skel
"""

import argparse
import json
import os
import subprocess
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler
from http.server import ThreadingHTTPServer
from pathlib import Path

from probe_agent_profile import fixture_env
from verify_agent_routes import listener
from verify_skel_own_server import OwnServer


def require(holds, detail):
    if not holds:
        raise AssertionError(str(detail)[-3000:])


TOKEN = "gho_PLANTEDplantedPLANTEDplanted0123456789"
# The planted `gh` is below `/tmp`, and has to be where no command can write.
OWN = "[sandbox_workspace_write]\nexclude_slash_tmp = true\n"
NETWORK = OWN + "network_access = true\n"
USES = '[skel]\ncommands_may_use = ["github"]\n'
SHOW = (
    'echo "token ${GH_TOKEN:-none}"; '
    "printf 'protocol=https\\nhost=github.com\\n\\n' | GIT_TERMINAL_PROMPT=0 git credential fill; env"
)


class Model(OwnServer):
    """Has one command run, and then answers."""

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        came = time.monotonic()
        self.server.requests.append(request)
        said = "Done."
        if self.server.script:
            said = {"cmd": self.server.script.pop(0), "yield_time_ms": 20000}
        body = "".join(self.as_responses(said)).replace('"name": "apply_patch"', '"name": "exec_command"')
        self.server.times.append((came, time.monotonic()))
        self.answer(200, body, "text/event-stream")


class Site(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", "8")
        self.end_headers()
        self.wfile.write(b"the site")


@contextmanager
def at_home(binary, gh=f"echo {TOKEN}", startup=""):
    """A Skel home of its own. Gives a function that runs Skel there with a profile, and its files."""
    with listener(Model) as server, tempfile.TemporaryDirectory() as temp:
        server.requests, server.times, server.context = [], [], 32768
        root = Path(temp).resolve()
        env = fixture_env(root)
        tools = root / "tools"
        tools.mkdir()
        (tools / "gh").write_text(f"#!/bin/sh\n{gh}\n")
        (tools / "gh").chmod(0o755)
        env["PATH"] = f"{tools}:{os.environ['PATH']}"
        env["SHELL"] = "/bin/bash"
        for name in ("HTTP_PROXY", "HTTPS_PROXY"):
            del env[name]
        for name in (".bash_profile", ".bashrc", ".profile"):
            (Path(env["HOME"]) / name).write_text(startup)

        def skel(more, script, *words):
            server.script = script
            server.requests.clear()
            server.times.clear()
            (root / "home/own.config.toml").write_text(
                'model = "small"\nmodel_provider = "own"\nmodel_context_window = 32768\n'
                'sandbox_mode = "workspace-write"\napproval_policy = "never"\n'
                '[model_providers.own]\nname = "own"\nrequest_max_retries = 0\n'
                f'base_url = "http://127.0.0.1:{server.server_port}/v1"\nwire_api = "responses"\n{more}'
            )
            return subprocess.run(
                [binary, "--profile", "own", "--json", *words],
                cwd=root / "work",
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
                check=False,
            )

        yield skel, server, root / "home"


def ran(binary, command, more, *options, **own):
    """What the model reads of `command`, and all that the session wrote anywhere."""
    with at_home(binary, **own) as (skel, server, home):
        run = skel(more, [command], *options, "exec", "Go.")
        require(len(server.requests) == 2, f"{len(server.requests)} requests: {run.stderr[-900:]}")
        outputs = [own for own in server.requests[1]["input"] if own["type"] == "function_call_output"]
        saved = [own.read_bytes() for own in home.rglob("*") if own.is_file()]
        wrote = json.dumps(server.requests).encode() + run.stdout.encode() + run.stderr.encode()
        return outputs[0]["output"], run.stderr, b"".join([wrote, *saved])


def lent(binary):
    """A command gets a token that is worth nothing, also where a startup file has the real one."""
    startup = f"export GH_TOKEN={TOKEN}\nexport GIT_CONFIG_COUNT=0\n"
    seen = "; echo; cat /proc/[0-9]*/cmdline | tr '\\0' ' ' | grep -c 'gho[_]' | sed 's/^/words: /'"
    said, _, wrote = ran(binary, SHOW + seen, NETWORK + USES, startup=startup)
    # Everybody on this machine can read the words of a command.
    require("words: 0" in said, said)
    require("token gho_onloan" in said, said)
    require("username=x-access-token\npassword=gho_onloan" in said, said)
    require(TOKEN.encode() not in wrote, "the real token is somewhere")


def no_network(binary):
    """Without the network there is no proxy, and so no token of any kind."""
    for more, options in ((OWN + USES, []), (NETWORK + USES, ["--read-only"])):
        said, warned, wrote = ran(binary, SHOW, more, *options)
        require("token none" in said and "onloan" not in said, said)
        require(TOKEN.encode() not in wrote, "the real token is somewhere")
        require(bool(options) or "commands_may_use: no effect" in warned, warned)


def no_login(binary):
    """Without a login the session runs, and says so."""
    said, warned, _ = ran(binary, SHOW, NETWORK + USES, gh="echo secret words >&2; exit 1")
    require("token none" in said, said)
    require("gh auth login" in warned and "secret words" not in warned, warned)


def sites(binary):
    """A site that is not listed is an error of that request, and the command runs on."""
    with ThreadingHTTPServer(("127.0.0.1", 0), Site) as web:
        threading.Thread(target=web.serve_forever, daemon=True).start()
        get = "curl -sS -m 5 --noproxy '' "
        ask = (
            f"{get} https://blocked.example/; echo; {get} http://other.example/; echo; "
            f"{get} http://localhost:{web.server_port}/; echo; "
            f"curl -sS -m 5 --noproxy '*' http://127.0.0.1:{web.server_port}/ || echo no way around"
        )
        listed = '[skel]\nsites = ["localhost"]\n'
        said, _, _ = ran(binary, ask, NETWORK + listed)
        require("the site" in said and "Process exited with code 0" in said, said)
        require("did not let it reach blocked.example, other.example" in said, said)
        # A program that does not ask the proxy reaches nothing at all.
        require("no way around" in said, said)
        # Commands talk to a server that they start themselves, whatever is listed.
        other = '[skel]\nsites = ["site.example"]\n'
        own = (
            "python3 -m http.server 8124 --bind 127.0.0.1 >/dev/null 2>&1 & sleep 1; "
            "curl -sS -m 5 -o /dev/null -w '%{http_code} own\\n' http://127.0.0.1:8124/; kill $!; "
        )
        said, _, _ = ran(binary, own + ask, NETWORK + other)
        require("200 own" in said and "the site" not in said, said)
        # Nor does the proxy give the network to commands that have none.
        for more, options in ((OWN + listed, []), (NETWORK + listed, ["--read-only"])):
            said, _, _ = ran(binary, ask, more, *options)
            require("the site" not in said, said)
        web.shutdown()


def all_sites(binary):
    """With a login alone, commands reach what they did, also a server of their own."""
    with ThreadingHTTPServer(("127.0.0.1", 0), Site) as web:
        threading.Thread(target=web.serve_forever, daemon=True).start()
        own = "python3 -m http.server 8123 --bind 127.0.0.1 >/dev/null 2>&1 & sleep 1; "
        ask = (
            f"{own} curl -sS -m 5 -o /dev/null -w '%{{http_code}} own\\n' http://127.0.0.1:8123/; kill $!; "
            f"curl -sS -m 5 --noproxy '' http://localhost:{web.server_port}/"
        )
        said, _, _ = ran(binary, ask, NETWORK + USES)
        require("200 own" in said and "the site" in said, said)
        web.shutdown()


def resumed(binary):
    """A session does not resume with more of the network than it had, unless the person listed more."""
    listed = '[skel]\nsites = ["a.example", "b.example"]\n'
    more = '[skel]\nsites = ["a.example", "b.example", "c.example"]\n'
    with at_home(binary) as (skel, server, _):

        def begins(settings):
            run = skel(settings, [], "exec", "Go.")
            require(run.returncode == 0, run.stderr)
            return json.loads(run.stdout.splitlines()[0])["data"]["thread_id"]

        thread = begins(NETWORK + listed)
        gone = skel(NETWORK, [], "resume", thread, "Again.")
        require(gone.returncode == 2 and not server.requests, f"{gone.returncode}: {gone.stderr}")
        require("sites (was a.example b.example, now every site)" in gone.stderr, gone.stderr)
        grown = skel(NETWORK + more, [], "resume", thread, "Again.")
        require(grown.returncode == 0 and len(server.requests) == 1, grown.stderr)
        require("can now also reach c.example" in grown.stderr, grown.stderr)
        for settings in (NETWORK + listed, OWN):
            same = skel(settings, [], "resume", thread, "Again.")
            require(same.returncode == 0 and "can now also reach" not in same.stderr, same.stderr)
        # One that began without a list goes on with one, and without.
        thread = begins(NETWORK)
        for settings in (NETWORK + listed, NETWORK):
            run = skel(settings, [], "resume", thread, "Again.")
            require(run.returncode == 0, run.stderr)


COMMANDS = 8
# What `sites` may add to the quickest step, in seconds. The proxy waits up to 0.1 for a late refusal.
ADDED = 0.06


def no_fixed_wait(binary):
    """A list of sites adds no wait to each command that asks for nothing.

    The quickest step of each side counts, since a busy machine only makes steps slower, and a
    fixed wait is in every one. The sides take turns, in one environment.
    """
    listed = '[skel]\nsites = ["site.example"]\n'
    steps = {"": [], listed: []}
    with at_home(binary) as (skel, server, _):
        for _ in range(3):
            for more, own in steps.items():
                run = skel(NETWORK + more, [f"echo {n}" for n in range(COMMANDS)], "exec", "Go.")
                # Nothing but the answers of the commands was sent, each with one request.
                require(run.returncode == 0, run.stderr)
                require(len(server.requests) == COMMANDS + 1, len(server.requests))
                own += [
                    came - answered
                    for (_, answered), (came, _) in zip(server.times, server.times[1:])
                ]
            without, within = (min(own) for own in steps.values())
            if within - without < ADDED:
                return
    raise AssertionError(f"{within:.3f} s for a step with `sites`, {without:.3f} s without")


CASES = [lent, no_network, no_login, sites, all_sites, resumed, no_fixed_wait]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--case", choices=[own.__name__ for own in CASES], action="append")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    wanted = [own for own in CASES if not args.case or own.__name__ in args.case]
    with ThreadPoolExecutor() as pool:
        running = [(own, pool.submit(own, binary)) for own in wanted]
        failed = 0
        for own, done in running:
            why = done.exception()
            failed += why is not None
            print(f"{'FAILED' if why else 'ok':<7}{own.__name__}{f': {why}' if why else ''}")
    raise SystemExit(bool(failed))


if __name__ == "__main__":
    main()
