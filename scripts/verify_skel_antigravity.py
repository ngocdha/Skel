"""The Antigravity route from end to end, with a program that stands in for agy. Always offline."""

import argparse
import json
import subprocess
import sys
import tempfile
from pathlib import Path

from probe_agent_profile import fixture_env
from verify_skel import checkout, require, snapshot, verify

ROOT = Path(__file__).resolve().parents[1]
PROFILE = ROOT / "docs/skel/antigravity.config.toml"
CASES = ("whole_repair", "whole_read_only", "limit", "team", "signed_out", "foreign", "old", "missing", "open")


def run(binary, root, case):
    env = fixture_env(root)
    cwd = checkout(root, env)
    before = snapshot(cwd.parent)
    home = root / "home"
    folder = root / "agy-fixture"
    folder.mkdir()
    (folder / "case").write_text(case)
    if case != "missing":
        agy = folder / "agy"
        agy.write_text(
            "#!/usr/bin/python3 -ISB\n" + (ROOT / "skel/antigravity/src/fake.py").read_text()
        )
        agy.chmod(0o755)
    env["SKEL_FIXTURE_AGY"] = str(folder)
    # None of these may reach the program.
    env["SECRET_KEY"] = env["GEMINI_API_KEY"] = "synthetic-secret"
    text = PROFILE.read_text().replace(
        "[permissions.project.filesystem]",
        f'[permissions.project.filesystem]\n{json.dumps(str(cwd.parent))} = "read"',
    )
    text = text.replace('"on-request"', '"never"')
    if case != "whole_read_only":
        text = text.replace('":workspace_roots" = "read"', '":workspace_roots" = "write"')
    if case == "open":
        text = text.replace('default_permissions = "project"', 'sandbox_mode = "read-only"')
    (home / "antigravity.config.toml").write_text(text)
    args = [binary, "--profile", "antigravity", "--json"]

    def invoke(*more, good):
        proc = subprocess.run(
            [*args, *more],
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=40,
            check=False,
        )
        output = proc.stdout + proc.stderr
        require("synthetic-secret" not in output, case, "credential leak")
        require((proc.returncode == 0) == good, case, output[-1500:])
        return [json.loads(line) for line in proc.stdout.splitlines()], output

    whole = case.startswith("whole_")
    private = home / "antigravity"
    events, output = invoke("exec", "Repair increment in counter.py.", good=whole)
    verify(cwd, before, case == "whole_repair")
    require(not private.exists() or not any(private.iterdir()), case, "a folder is left")
    if not whole:
        why = {
            "limit": "quota is used up, and Skel lets it spend no AI credits. It resets in 2h.",
            "team": "only a personal Google AI plan",
            "signed_out": "Run `agy login`",
            "foreign": "a tool that is not Skel's",
            "old": "Skel works with agy 1.6.7",
            "missing": "could not find agy",
            "open": "excluding its login",
        }[case]
        require(why in output, case, output[-1500:])
        return
    answer = "FIXED-35" if case == "whole_repair" else "REFUSED-35"
    require(answer in output, case, output[-1500:])
    if case == "whole_repair":
        thread = events[0]["data"]["thread_id"]
        _, output = invoke("resume", thread, "Without tools, go on.", good=True)
        require("REPLAY-35" in output, case, output[-1500:])
        (saved,) = (home / "sessions").rglob("*.jsonl")
        require('"antigravity:plan"' in saved.read_text(), case, "route not saved")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--case", choices=CASES)
    args = parser.parse_args()
    binary = args.binary.resolve()
    for case in [args.case] if args.case else CASES:
        # A socket is made in here, whose path may have 104 bytes on a Mac. Its own folder is too deep.
        with tempfile.TemporaryDirectory(dir="/var/tmp") as tmp:
            run(binary, Path(tmp).resolve(), case)
        print(f"PASS antigravity {case}", file=sys.stderr)


if __name__ == "__main__":
    main()
