"""Verify a live Unsloth Studio tool round trip using the thin CLI."""

import argparse
import getpass
import json
import os
import secrets
import subprocess
import sys
import tempfile
from pathlib import Path

TOKEN = "UNSLOTH_STUDIO_AUTH_TOKEN"
AGENT = Path(__file__).resolve().parents[1] / ".local-control/bin/local-agent"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=AGENT)
    args = parser.parse_args()
    if not args.binary.is_file():
        parser.error("Build local-agent and supply its path with --binary")
    key = os.environ.get(TOKEN)
    if not key and sys.stdin.isatty():
        key = getpass.getpass("Unsloth Studio API key: ")
    if not key or not key.strip():
        parser.error(f"Set {TOKEN} or run from a terminal")
    challenge = secrets.token_hex(12)
    with tempfile.TemporaryDirectory() as work:
        Path(work, "sample.txt").write_text(challenge + "\n")
        proc = subprocess.run(
            [
                str(args.binary.resolve()),
                "exec",
                "--profile",
                "studio",
                "--ephemeral",
                "--json",
                "Use exec_command to run cat sample.txt. Reply with its contents.",
            ],
            cwd=work,
            check=False,
            env={
                **os.environ,
                TOKEN: key,
                "NO_PROXY": "127.0.0.1,::1",
                "no_proxy": "127.0.0.1,::1",
            },
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
        )
    if proc.returncode:
        sys.exit((proc.stderr or proc.stdout).replace(key, "[redacted]")[-1000:])
    ran = answered = False
    for line in proc.stdout.splitlines():
        event = json.loads(line)
        if event["type"] == "command.finished" and event["data"]["exit_code"] == 0:
            ran = True
        if ran and event["type"] == "message" and challenge in event["data"]["text"]:
            answered = True
        if answered and event["type"] == "turn.completed":
            print(
                "Studio test passed. The model ran a command and returned the file contents."
            )
            return
    sys.exit("No verified command result. Check the loaded model and tool support.")


if __name__ == "__main__":
    main()
