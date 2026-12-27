"""Check that Skel saves cut shell output, names it only when readable, and removes it at exit.

Runs Skel with `skel_tools` against the local TLS stand-in for DeepSeek, so
nothing leaves the machine. The scripted model runs a command that prints
30,000 lines, then counts the lines of the saved file from the shell. That is
about 290 KB: a shell result stops at 40 KB by default, and the model's own
limit, which follows its window, is 100 KB at most. A model whose window is a
guess gets 20 KB.
"""

import argparse
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

import verify_skel_custom_responses as fixture
from probe_agent_profile import fixture_env
from verify_agent_routes import listener
from verify_skel import require
from verify_skel_chat import fixture_tls

LONG = "i=1; while [ $i -le 30000 ]; do echo row-$i; i=$((i+1)); done"
COUNT = 'wc -l < "$(ls "${CODEX_HOME:-$HOME/home}"/skel-output/*/call_1-*.txt)"; echo saved-check-done'
MARKER = (
    r"\[… lines (\d+)-(\d+) of 30000 omitted; full output: (\S+\.txt)\. "
    r"Read it with offset=(\d+) limit=(\d+) or search it with rg -n …\]"
)
SANDBOXES = {
    # The standard workspace sandbox can read CODEX_HOME, so the file is named.
    "workspace-write": 'sandbox_mode = "workspace-write"',
    # A profile that cannot read CODEX_HOME must not be told about the file.
    "restricted": 'default_permissions = "trial"\n'
    "[permissions.trial.filesystem]\n"
    '":minimal" = "read"\n'
    '":workspace_roots" = "write"',
}


def run(binary, server, case, model=fixture.MODEL):
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp).resolve()
        env = fixture_env(root)
        work = root / "work"
        subprocess.run(["git", "init", "-q"], cwd=work, env=env, check=True)
        home = root / "home"
        for name in ("NO_PROXY", "HTTP_PROXY"):
            env.pop(name)
        env.update(
            HTTPS_PROXY=f"http://127.0.0.1:{server.server_port}",
            CODEX_CA_CERTIFICATE=str(server.ca),
            HOSTED_RESPONSES_API_KEY=fixture.TOKEN,
        )
        (home / "trial.config.toml").write_text(
            f"""model = "{model}"
model_provider = "hosted_responses"
approval_policy = "never"
check_for_update_on_startup = false
{SANDBOXES.get(case, SANDBOXES["workspace-write"])}
[model_providers.hosted_responses]
name = "DeepSeek"
base_url = "https://api.deepseek.com"
env_key = "HOSTED_RESPONSES_API_KEY"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0
[features]
skel_checkpoint = false
"""
        )
        (home / "config.toml").write_text("")
        server.case, server.requests, server.attempts = "saved-output", [], []
        result = subprocess.run(
            [binary, "--profile", "trial", "--json", "exec", "go"],
            cwd=work,
            env=env,
            capture_output=True,
            text=True,
            timeout=120,
            check=False,
        )
        require(result.returncode == 0, case, f"exit {result.returncode}")
        outputs = {
            item["call_id"]: item["output"]
            if isinstance(item["output"], str)
            else json.dumps(item["output"])
            for request in server.requests
            for item in request["input"]
            if item.get("type") == "function_call_output"
        }
        for saved in (root / "home" / "skel-output", root / "tmp" / "skel-output"):
            left = (
                [p for p in saved.rglob("*") if p.is_file()] if saved.exists() else []
            )
            require(
                not left,
                case,
                f"saved output left after exit in {saved}: {len(left)} files",
            )
        page = next(
            int(size[1])
            for tool in server.requests[0]["tools"]
            if tool.get("name") == "read"
            and (size := re.search(r"up to (\d+) bytes", tool["description"]))
        )
        return outputs, page


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    binary = str(args.binary.resolve())
    os.umask(0o077)
    fixture.COMMANDS[:] = [LONG, COUNT]
    with tempfile.TemporaryDirectory() as certs, listener(fixture.DeepSeek) as server:
        server.hosted = True
        server.tls = fixture_tls(Path(certs), host=fixture.DeepSeek.host)
        server.ca = Path(certs) / "ca.pem"

        outputs, page = run(binary, server, "workspace-write")
        require(
            page == 100_000,
            "workspace-write",
            f"a listed million-token model reads {page}-byte pages",
        )
        match = re.search(MARKER, outputs["call_1"])
        require(match, "workspace-write", "marker does not name the saved file")
        first, last, offset, limit = (int(match[n]) for n in (1, 2, 4, 5))
        require(
            offset == first and limit == last - first + 1,
            "workspace-write",
            "offset and limit are not the range of the omitted lines",
        )
        shown = outputs["call_1"].split("Output:\n", 1)[1]
        require(
            30_000 < len(shown) <= 40_000,
            "workspace-write",
            f"a shell result of {len(shown)} bytes is not the default 40 KB",
        )
        require(
            re.search(r"/home/skel-output/[^/]+/call_1-[0-9a-f]{16}\.txt$", match[3]),
            "workspace-write",
            "unexpected saved path",
        )
        require(
            "30000\nsaved-check-done" in outputs["call_2"],
            "workspace-write",
            "the shell could not read all 30,000 lines from the saved file",
        )
        print("saved-output workspace-write passed", flush=True)

        outputs, _ = run(binary, server, "restricted")
        require(
            re.search(r"\[… lines \d+-\d+ of 30000 omitted …\]", outputs["call_1"]),
            "restricted",
            "marker names a file the sandbox hides",
        )
        print("saved-output restricted passed", flush=True)

        # Skel assumes 272,000 tokens for this one. That must not read as a known window.
        outputs, page = run(binary, server, "guessed-window", "unlisted-model")
        shown = outputs["call_1"].split("Output:\n", 1)[1]
        require(
            page == 20_000 and 15_000 < len(shown) <= 20_000,
            "guessed-window",
            f"a page of {page} and a shell result of {len(shown)} bytes, not 20 KB",
        )
        print("saved-output guessed-window passed", flush=True)


if __name__ == "__main__":
    main()
