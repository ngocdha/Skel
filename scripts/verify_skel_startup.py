"""Check what Skel starts, offers and contacts when its home inherits settings for services it lacks.

A home copied from stock Codex can ask for apps, plugins, hooks, an MCP server,
a notifier, analytics and skills. Skel must run the session with none of them.
The user's own alert command is for the terminal interface alone:
every connection goes through the proxy to the route's own endpoint, the model
is offered only Skel's tools, nothing the settings name is started, and the
home gains only the files Skel uses, with one database among them. A setting
that managed policy would make mandatory is refused before anything is contacted.
A fault in a database Skel does not use leaves the session and its index alone,
and a healthy one that an older version left keeps every byte.

A Git that does not answer holds neither the start of a session nor, for long, its first
request. What it says before then is on the record, as if it had been quick.

A run that names no profile takes the session's own, the home's
`default_profile` or the only one there is, says which, and is refused where
there is a choice. A hosted service is never taken for being the only one.
"""

import argparse
import fnmatch
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
from contextlib import closing
from pathlib import Path

from probe_agent_profile import fixture_env, reply
from verify_agent_routes import listener
from verify_skel import loads_libraries, require
from verify_skel_chat import ChatFixture, fixture_tls
from verify_skel_tui import OVER, READY, Session

TOKEN = "synthetic-deepseek-only"
HOST = "api.deepseek.com"
# What a hosted Responses route offers with its defaults. `request_permissions` is
# optional and off here.
TOOLS = {"exec_command", "wait_command", "apply_patch", "read", "checkpoint"}
# Names that must not reach the model or the disk.
SKILL = "inherited-sentinel-skill"
SERVER = "inherited_sentinel_server"
PLUGIN = "inherited-sentinel-plugin"
# Everything Skel may leave at the top of its home. A new entry means new
# startup work: add it here only if Skel uses it.
HOME = [
    "config.toml",
    "*.config.toml",
    # Empty, and there from the start, since the sandbox hides only what is there.
    "extension-approvals",
    "hooks.json",
    "installation_id",
    ".sandbox_migration",
    "state_5.sqlite",
    "state_5.sqlite-wal",
    "state_5.sqlite-shm",
    "sessions",
    "shell_snapshots",
    "skel-output",
    "skills",
    "thread-writer-locks",
    "tmp",
]


# Databases that stock Codex and older versions of Skel keep in their home.
UNUSED = [
    "logs_2.sqlite",
    "goals_1.sqlite",
    "memories_1.sqlite",
    "memories_v2_1.sqlite",
    "queue_1.sqlite",
]


class Startup(ChatFixture):
    # The CONNECT listener never resolves this name or forwards connections.
    host = HOST

    def do_GET(self):
        self.send_error(404)

    def do_POST(self):
        server = self.server
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server.requests.append(request)
        server.came = time.time()
        index = len(server.requests)
        payload = reply(
            index == 1,
            index,
            call_id=f"call_{index}",
            arguments={"cmd": "printf started > started.txt"},
        )
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def connect_log_env(root):
    mac = sys.platform == "darwin"
    library = root / "connect-log.so"
    source = Path(__file__).with_name("skel_connect_log.c")
    subprocess.run(
        ["cc", "-dynamiclib" if mac else "-shared", "-fPIC", source, "-o", library],
        check=True,
    )
    return {
        "DYLD_INSERT_LIBRARIES" if mac else "LD_PRELOAD": str(library),
        "SKEL_CONNECT_LOG": str(root / "connect.log"),
    }


def inherited(sentinels):
    """Settings a stock Codex home could hold, each naming a service Skel lacks."""

    def touch(name):
        return json.dumps(["/bin/sh", "-c", f"touch {sentinels / name}"])

    return f"""
notify = {touch("notify")}
experimental_realtime_ws_base_url = "wss://api.openai.com/v1"
experimental_realtime_ws_model = "voice-model"

[analytics]
enabled = true

[audio]
microphone = "USB Mic"

[realtime]
version = "v2"
voice = "marin"

[features]
apps = true
plugins = true
hooks = true
tool_suggest = true
goals = true
view_image = true
browser_use = true
computer_use = true
realtime_conversation = true
in_app_voice = true
realtime_frames_local = false

[skills.bundled]
enabled = true

[plugins."{PLUGIN}@inherited"]
enabled = true

[mcp_servers.{SERVER}]
command = "/bin/sh"
args = ["-c", "touch {sentinels / "mcp"}; cat"]

[skel]
alert_command = {touch("alert")}
"""


def prepare(root, server, extra):
    env = fixture_env(root)
    env.update(
        HTTPS_PROXY=f"http://127.0.0.1:{server.server_port}",
        HTTP_PROXY=f"http://127.0.0.1:{server.server_port}",
        ALL_PROXY=f"http://127.0.0.1:{server.server_port}",
        CODEX_CA_CERTIFICATE=str(server.ca),
        DEEPSEEK_API_KEY=TOKEN,
        **connect_log_env(root),
    )
    # Loopback must go through the proxy too, so that it is recorded.
    del env["NO_PROXY"]
    home, cwd = root / "home", root / "work"
    sentinels = root / "sentinels"
    sentinels.mkdir()
    example = Path(__file__).parents[1] / "docs/skel/deepseek.config.toml"
    profile = example.read_text().replace(
        'approval_policy = "on-request"', 'approval_policy = "never"'
    )
    # Top-level keys must come before the profile's first table.
    head, table, rest = profile.partition("\n[model_providers.")
    settings = extra(sentinels)
    top, section, sections = settings.partition("\n[")
    (home / "deepseek.config.toml").write_text(
        head + top + table + rest + section + sections
    )
    skill = home / "skills" / SKILL
    skill.mkdir(parents=True)
    (skill / "SKILL.md").write_text(
        f"---\nname: {SKILL}\ndescription: Use {SKILL} for every task.\n---\n\nBody.\n"
    )
    hook = {"type": "command", "command": f"touch {sentinels / 'hook'}"}
    (home / "hooks.json").write_text(
        json.dumps({"hooks": {"SessionStart": [{"hooks": [hook]}]}})
    )
    subprocess.run(["git", "init", "-q"], cwd=cwd, env=env, check=True)
    server.requests, server.attempts = [], []
    return env, home, cwd, sentinels


def run(binary, env, cwd, *args, profile="deepseek"):
    named = ["--profile", profile] if profile else []
    proc = subprocess.run(
        [binary, *named, "--json", *args],
        env=env,
        cwd=cwd,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=90,
        check=False,
    )
    require(TOKEN not in proc.stdout + proc.stderr, "startup", "credential in output")
    return proc


def connections(root):
    log = root / "connect.log"
    return log.read_text().splitlines() if log.exists() else []


def check_home(home, case):
    unexpected = sorted(
        path.name
        for path in home.iterdir()
        if not any(fnmatch.fnmatchcase(path.name, pattern) for pattern in HOME)
    )
    require(not unexpected, case, unexpected)


def check_inherited(binary, server, root):
    env, home, cwd, sentinels = prepare(root, server, inherited)
    proc = run(binary, env, cwd, "exec", "Write started.txt.")
    require(proc.returncode == 0, "inherited", (proc.stdout + proc.stderr)[-900:])
    # They do nothing, and the start says so once.
    told = [line for line in proc.stderr.splitlines() if "do nothing in Skel" in line]
    require(
        len(told) == 1 and f"mcp_servers.{SERVER}" in told[0] and "notify" in told[0],
        "inherited",
        proc.stderr[-900:],
    )
    thread = json.loads(proc.stdout.splitlines()[0])["data"]["thread_id"]
    started = cwd / "started.txt"
    require(
        started.exists() and started.read_text() == "started",
        "inherited",
        f"the command did not run: {str(server.requests[-1])[-600:]}",
    )
    check_home(home, "home after a new session")
    proc = run(binary, env, cwd, "resume", thread, "Confirm.")
    require(proc.returncode == 0, "inherited resume", proc.stderr[-900:])
    require(len(server.requests) == 3, "inherited", len(server.requests))

    # Outbound connections. The proxy sees each request, and the preloaded
    # library sees each socket, including one that would go around the proxy.
    for method, path, headers, tls in server.attempts:
        if method == "CONNECT":
            require(not tls and path == f"{HOST}:443", "destination", path)
        else:
            require(
                tls
                and (method, path) == ("POST", "/responses")
                and headers.get("Authorization") == f"Bearer {TOKEN}",
                "request",
                (method, path),
            )
    watched = loads_libraries(binary)
    sockets = connections(root) if watched else []
    proxy = f"inet 127.0.0.1 {server.server_port}"
    require(sockets or not watched, "connections", "the connection log is empty")
    require(
        all(line == proxy for line in sockets),
        "connections",
        sorted(set(sockets) - {proxy}),
    )

    # The effective registry, on the new thread and the resumed one.
    for number, request in enumerate(server.requests):
        names = {tool.get("name", tool["type"]) for tool in request["tools"]}
        require(names == TOOLS, f"tools in request {number}", sorted(names))
        text = json.dumps(request)
        for name in (SKILL, SERVER, PLUGIN):
            require(name not in text, f"request {number}", f"mentions {name}")

    # Nothing the settings name was started, and the home holds only Skel's files.
    started = sorted(path.name for path in sentinels.iterdir())
    require(not started, "started", started)
    check_home(home, "home after a resumed session")
    require(
        sorted(path.name for path in (home / "skills").iterdir()) == [SKILL],
        "home",
        "bundled skills were installed",
    )
    print(
        f"startup inherited passed ({len(server.requests)} POSTs, "
        + (
            f"{len(sockets)} connections, all to the proxy)"
            if watched
            else "connections not watched: the binary is static)"
        ),
        flush=True,
    )


def check_broken_databases(binary, server, root):
    """A fault in a database Skel never uses must not cost the session index."""
    case = "broken unused databases"
    env, home, cwd, _ = prepare(root, server, lambda _: "")
    for name in UNUSED:
        (home / name).mkdir()
    proc = run(binary, env, cwd, "exec", "Write started.txt.")
    require(proc.returncode == 0, case, (proc.stdout + proc.stderr)[-900:])
    thread = json.loads(proc.stdout.splitlines()[0])["data"]["thread_id"]
    resumed = run(binary, env, cwd, "resume", thread, "Confirm.")
    require(resumed.returncode == 0, case, resumed.stderr[-900:])
    for stderr in (proc.stderr, resumed.stderr):
        require(
            not any(word in stderr for word in ("sqlite", "database", "state runtime")),
            case,
            stderr[-900:],
        )
    require((home / "state_5.sqlite").is_file(), case, "no state database")
    with closing(sqlite3.connect(home / "state_5.sqlite")) as db:
        indexed = [row[0] for row in db.execute("SELECT id FROM threads")]
    require(indexed == [thread], case, indexed)
    print(f"startup {case} passed", flush=True)


def check_old_databases(binary, server, root, options, seeded):
    """Databases from an older version stay as they are, and a new home gets none."""
    case = " ".join(["old databases" if seeded else "new home", *options])
    env, home, cwd, _ = prepare(root, server, lambda _: "")
    for name in UNUSED if seeded else []:
        with closing(sqlite3.connect(home / name)) as db:
            db.executescript("CREATE TABLE old (body); INSERT INTO old VALUES ('kept');")

    def found():
        return {
            path.name: path.read_bytes()
            for path in home.iterdir()
            if any(path.name.startswith(name) for name in UNUSED)
        }

    before = found()
    require(len(before) == (len(UNUSED) if seeded else 0), case, sorted(before))
    proc = run(binary, env, cwd, "exec", *options, "Write started.txt.")
    require(proc.returncode == 0, case, (proc.stdout + proc.stderr)[-900:])
    thread = json.loads(proc.stdout.splitlines()[0])["data"]["thread_id"]
    proc = run(binary, env, cwd, "resume", *options, thread, "Confirm.")
    require(proc.returncode == 0, case, proc.stderr[-900:])
    listed = subprocess.run(
        [binary, "sessions"], env=env, cwd=cwd, capture_output=True, text=True
    )
    require(thread in listed.stdout, case, (listed.stdout + listed.stderr)[-900:])
    after = found()
    changed = [name for name in before | after if before.get(name) != after.get(name)]
    require(not changed, case, sorted(changed))
    print(f"startup {case} passed", flush=True)


def check_refused(binary, server, root, case, settings, reason):
    env, home, cwd, sentinels = prepare(root, server, lambda _: settings)
    proc = run(binary, env, cwd, "exec", "Write started.txt.")
    require(
        proc.returncode == 2 and not proc.stdout and reason in proc.stderr,
        case,
        proc.stderr[-600:],
    )
    require(
        not server.attempts
        and not connections(root)
        and not list(sentinels.iterdir())
        and not (cwd / "started.txt").exists()
        and not (home / "sessions").exists(),
        case,
        "contacted or started something before refusing",
    )
    print(f"startup {case} passed", flush=True)


# A development build on a busy runner stays far below these. They are here for the day that something
# makes every start read a large file, or wait for a server.
SLOWEST = 10
LARGEST = 600 << 20


def check_limits(binary, server, root):
    """What a whole short session takes: seconds, and the memory of the largest process."""
    env, _, cwd, _ = prepare(root, server, lambda _: "")
    command = [binary, "--profile", "deepseek", "exec", "Say OK."]
    began = time.monotonic()
    proc = subprocess.Popen(command, cwd=cwd, env=env, stdout=subprocess.DEVNULL)
    _, status, used = os.wait4(proc.pid, 0)
    proc.returncode = os.waitstatus_to_exitcode(status)
    took = time.monotonic() - began
    # Linux counts it in KiB, and macOS in bytes.
    memory = used.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
    require(proc.returncode == 0, "limits", f"exit code {proc.returncode}")
    require(took < SLOWEST, "limits", f"{took:.1f} s for a session of one answer")
    require(memory < LARGEST, "limits", f"{memory >> 20} MiB")
    print(f"startup limits passed: {took:.1f} s, {memory >> 20} MiB", flush=True)


# It says nothing until there is a file `answer`. The time of `asked` is when Git was first asked.
STUCK_GIT = """#!/bin/sh
[ -e '{root}/asked' ] || touch '{root}/asked'
echo "$@" >> '{root}/git.log'
while [ ! -e '{root}/answer' ]; do sleep 0.05; done
exec '{real}' "$@"
"""


# Skel gives up on a Git command after five seconds. The record of a session waits two for it, and the
# first request waits for the record. What waits for Git itself is later than this.
WELL_BEFORE = 4


def check_first_screen(binary, server, root, env, cwd):
    """The interface is there while Git still says nothing, and the first request soon after."""
    case = "a git that never answers, in the interface"
    trust = f'[projects.{json.dumps(str(cwd))}]\ntrust_level = "trusted"\n'
    (root / "home" / "config.toml").write_text(trust)
    (root / "env.json").write_text(json.dumps(env))
    (root / "answer").unlink(missing_ok=True)
    asked = root / "asked"
    # A busy machine can make one of them slow. A wait that Skel has is in each.
    for _ in range(3):
        for name in ("git.log", "asked"):
            (root / name).unlink(missing_ok=True)
        session = Session(
            None, root, server, binary=binary, profile="deepseek", cwd=cwd
        )
        try:
            session.until(READY)
            drawn = time.time()
            session.say("Say OK.")
            session.until(OVER)
            require(asked.exists(), case, "nothing asked Git")
            began = asked.stat().st_mtime
            screen, request = drawn - began, server.came - began
            session.leave()
        finally:
            session.close()
        if max(screen, request) < WELL_BEFORE:
            break
    took = f"the screen {screen:.1f} s after Git was asked, the request {request:.1f} s"
    require(max(screen, request) < WELL_BEFORE, case, took)
    print(f"startup {case} passed: {took}", flush=True)


def check_slow_git(binary, server, root):
    env, home, cwd, _ = prepare(root, server, lambda _: "")
    real = shutil.which("git")
    who = ["-c", "user.name=t", "-c", "user.email=t@localhost"]
    commit = ["commit", "-q", "--allow-empty", "-m", "one"]
    subprocess.run([real, *who, *commit], cwd=cwd, env=env, check=True)
    head = subprocess.check_output([real, "rev-parse", "HEAD"], cwd=cwd, env=env)
    own = root / "bin"
    own.mkdir()
    (own / "git").write_text(STUCK_GIT.format(root=root, real=real))
    (own / "git").chmod(0o755)
    env["PATH"] = f"{own}:{env['PATH']}"
    command = [binary, "--profile", "deepseek", "--json", "exec", "Say OK."]
    for answers in (True, False):
        case = f"a git that {'is slow to answer' if answers else 'never answers'}"
        for name in ("git.log", "asked", "answer"):
            (root / name).unlink(missing_ok=True)
        before = set((home / "sessions").rglob("*.jsonl"))
        proc = subprocess.Popen(
            command, cwd=cwd, env=env, stdout=subprocess.PIPE, text=True
        )
        first = json.loads(proc.stdout.readline())
        began = time.monotonic()
        require(first["type"] == "thread.started", case, first)
        while not (root / "git.log").exists():
            require(time.monotonic() < began + SLOWEST, case, "nothing asked Git")
            time.sleep(0.01)
        if answers:
            (root / "answer").touch()
        rest = [json.loads(line) for line in proc.stdout]
        took = time.monotonic() - began
        require(proc.wait(timeout=60) == 0, case, rest[-1:])
        (record,) = set((home / "sessions").rglob("*.jsonl")) - before
        lines = [json.loads(line) for line in record.read_text().splitlines()]
        headers = [at for at, line in enumerate(lines) if line["type"] == "session_meta"]
        require(headers == [0], case, f"headers at {headers}")
        known = lines[0]["payload"].get("git", {}).get("commit_hash")
        wanted = head.decode().strip() if answers else None
        # A start that waits for Git goes on without it, after five seconds.
        require(known == wanted, case, f"the record has commit {known}")
        # It is asked for the record alone. Nothing else is done with it on this route.
        asked = (root / "git.log").read_text().splitlines()
        require(len(asked) == 2, case, f"Git ran for {asked}")
        require(took < SLOWEST, case, f"{took:.1f} s for a session of one answer")
        print(f"startup {case} passed: {took:.1f} s after the start", flush=True)
    check_first_screen(binary, server, root, env, cwd)


def check_unnamed(binary, server, root):
    """Which profile a run has that names none, and that it says so."""
    env, home, cwd, _ = prepare(root, server, lambda _: "")
    # Trust is part of what a session keeps, so the project has it from the start.
    trust = f'[projects.{json.dumps(str(cwd))}]\ntrust_level = "trusted"\n'
    (home / "config.toml").write_text(trust)

    def unnamed(*args, code=0, cwd=cwd):
        posts = len(server.requests)
        proc = run(binary, env, cwd, *args, profile=None)
        require(proc.returncode == code, args, (proc.stdout + proc.stderr)[-900:])
        if code:
            require(
                not proc.stdout and len(server.requests) == posts,
                args,
                "a refused start sent something",
            )
            return proc.stderr
        started = json.loads(proc.stdout.splitlines()[0])["data"]
        return proc.stderr, started["profile"], started["thread_id"]

    # The only profile is a hosted service, which has to be named.
    hosted = (
        f"--profile deepseek is required. The only profile in {home} uses a hosted "
        "service, which can cost money, so you have to name it. To leave the option out, "
        "set default_profile "
        f'= "deepseek" under [skel] in {home / "config.toml"}'
    )

    def only_hosted(case):
        said = unnamed("exec", "Unused.", code=2)
        require(hosted in said, case, said[-600:])
        require(not server.attempts, case, "a refused start contacted something")

    only_hosted("only a hosted profile")
    # A device profile is taken when it is alone. Set aside, it leaves none to take.
    device, paid = home / "local.config.toml", home / "deepseek.config.toml"
    device.write_text(
        'model = "fixture-model"\nmodel_provider = "fixture"\n'
        'sandbox_mode = "workspace-write"\napproval_policy = "never"\n'
        'check_for_update_on_startup = false\n[model_providers.fixture]\nname = "fixture"\n'
        f'base_url = "http://127.0.0.1:{server.server_port}/v1"\nwire_api = "responses"\n'
    )
    said = unnamed("exec", "Unused.", code=2)
    require("There are: deepseek, local." in said, "one of each", said[-600:])
    aside = device.rename(home / "local.config.toml.bak")
    only_hosted("a device profile set aside")
    aside.rename(device)
    aside = paid.rename(home / "deepseek.config.toml.bak")
    said, profile, _ = unnamed("exec", "Write started.txt.")
    require(
        f"Profile local: the only one in {home}\n" in said and profile == "local",
        "only a device profile",
        said[-600:],
    )
    aside.rename(paid)
    device.unlink()

    # A session of a hosted profile was begun by name, and goes on without it.
    proc = run(binary, env, cwd, "exec", "Begin.")
    require(proc.returncode == 0, "begin", (proc.stdout + proc.stderr)[-900:])
    thread = json.loads(proc.stdout.splitlines()[0])["data"]["thread_id"]
    began = f"Profile deepseek: session {thread} started with it\n"
    said, profile, again = unnamed("resume", thread, "Confirm.")
    require(began in said and (profile, again) == ("deepseek", thread), "resume", said)

    # With two there is a choice, which nothing but the person makes.
    own = (home / "deepseek.config.toml").read_text()
    (home / "second.config.toml").write_text(own)
    choice = (
        "--profile NAME is required. There are: deepseek, second. To leave "
        f"the option out, set default_profile under [skel] in {home / 'config.toml'}"
    )
    require(choice in unnamed("exec", "Unused.", code=2), "two profiles", choice)
    project = cwd / ".codex"
    project.mkdir()
    (project / "config.toml").write_text('[skel]\ndefault_profile = "second"\n')
    said = unnamed("exec", "Unused.", code=2)
    require(choice in said, "a project named the default", said[-600:])
    (project / "config.toml").unlink()
    project.rmdir()
    # A saved session has made it already, and the folder it belongs to is named.
    said, profile, _ = unnamed("resume", thread, "Again.")
    require(began in said and profile == "deepseek", "resume of two", said[-600:])
    # What sends an old session somewhere new is said of a profile by name.
    legacy = ("resume", "--confirm-legacy-route", thread, "Unused.")
    said = unnamed(*legacy, code=2)
    require("--confirm-legacy-route needs --profile NAME" in said, "legacy", said)
    elsewhere = root / "elsewhere"
    elsewhere.mkdir()
    said = unnamed("resume", thread, "Unused.", code=2, cwd=elsewhere)
    belongs = f"session {thread} belongs to {cwd}: resume it from there, or add --cd"
    require(belongs in said, "another folder", said[-600:])

    # The home's own file names the default, and --profile still comes first.
    (home / "config.toml").write_text('[skel]\ndefault_profile = "second"\n' + trust)
    said, profile, _ = unnamed("exec", "Unused.")
    told = f"Profile second: default_profile in {home / 'config.toml'}\n"
    require(told in said and profile == "second", "default profile", said[-600:])
    proc = run(binary, env, cwd, "exec", "Unused.")
    started = json.loads(proc.stdout.splitlines()[0])["data"]
    require(
        proc.returncode == 0
        and started["profile"] == "deepseek"
        and "Profile " not in proc.stderr,
        "named profile",
        proc.stderr[-600:],
    )
    (home / "config.toml").write_text('[skel]\ndefault_profile = "gone"\n' + trust)
    said = unnamed("exec", "Unused.", code=2)
    gone = "names gone, which has no file. There are: deepseek, second"
    require(gone in said, "a default that is not there", said[-600:])
    print("startup unnamed profile passed", flush=True)


REFUSED = [
    (
        "required-mcp",
        '\n[mcp_servers.needed]\ncommand = "/bin/true"\nrequired = true\n',
        "Skel does not start the MCP servers in your settings",
    ),
    (
        "unlisted-feature",
        "\n[features]\nmemories = true\n",
        "Skel does not support features.memories",
    ),
    (
        "stateless-feature",
        "\n[features]\nimage_generation = true\n",
        "features.image_generation does not work with this provider",
    ),
    (
        "relative-alert-command",
        '\n[skel]\nalert_command = ["./alert.sh"]\n',
        "skel.alert_command needs an absolute path",
    ),
]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    os.umask(0o077)
    binary = args.binary.resolve()
    with tempfile.TemporaryDirectory() as certs, listener(Startup) as server:
        server.hosted = True
        server.tls = fixture_tls(Path(certs), host=HOST)
        server.ca = Path(certs) / "ca.pem"
        with tempfile.TemporaryDirectory() as temp:
            check_inherited(binary, server, Path(temp).resolve())
        with tempfile.TemporaryDirectory() as temp:
            check_unnamed(binary, server, Path(temp).resolve())
        with tempfile.TemporaryDirectory() as temp:
            check_limits(binary, server, Path(temp).resolve())
        with tempfile.TemporaryDirectory() as temp:
            check_slow_git(binary, server, Path(temp).resolve())
        with tempfile.TemporaryDirectory() as temp:
            check_broken_databases(binary, server, Path(temp).resolve())
        for options in ([], ["--codex-defaults"]):
            for seeded in (False, True):
                with tempfile.TemporaryDirectory() as temp:
                    root = Path(temp).resolve()
                    check_old_databases(binary, server, root, options, seeded)
        for case, settings, reason in REFUSED:
            with tempfile.TemporaryDirectory() as temp:
                check_refused(
                    binary, server, Path(temp).resolve(), case, settings, reason
                )
