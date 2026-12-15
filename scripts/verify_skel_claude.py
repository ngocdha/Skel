"""Claude Code proposal, replay and fail-closed checks. Offline unless explicitly requested."""

import argparse
import json
import os
import pty
import signal
import subprocess
import tempfile
import time
from pathlib import Path

from probe_agent_profile import fixture_env
from verify_skel import checkout, require, snapshot, verify, wait_for_terminal

PROFILE = Path(__file__).resolve().parents[1] / "docs/skel/claude.config.toml"
MODEL = "claude-haiku-5-5"
FLAG = "--verified-team-credits-disabled"
PROMPT = """Repair increment in counter.py. The test expects increment(3) == 4 but got 2.
First use read on counter.py. Then use apply_patch to change only the subtraction to addition.
Preserve my other edits. Do not use shell tools. The host independently runs the tests.
Once the patch succeeds, return exactly FIXED-35 in the final answer field."""
LATE = "The independent test passed. Without calling tools again, return exactly REPLAY-35 in the final answer field."


def configure(root, live):
    env = fixture_env(root)
    cwd = checkout(root, env)
    home = root / "home"
    for key in ("NO_PROXY", "HTTP_PROXY", "HTTPS_PROXY"):
        env.pop(key)
    if live:
        # Preserve provider variables so the adapter can reject conflicting auth.
        env = {**os.environ, **env, "HOME": os.environ["HOME"]}
    instructions = home / "instructions.md"
    instructions.write_text(
        "You are a coding agent. Follow project instructions. Use only the requested read and apply_patch functions. Preserve unrelated edits."
    )
    (
        home / "config.toml"
    ).write_text(f"""model_instructions_file = {json.dumps(str(instructions))}
[shell_environment_policy]
inherit = "none"
set = {{ HOME = {json.dumps(str(root))}, PATH = "/usr/bin:/bin" }}
""")
    (home / "claude.config.toml").write_text(
        PROFILE.read_text()
        .replace('"read-only"', '"workspace-write"')
        .replace('"on-request"', '"never"')
    )
    return cwd, env


def cancel(cmd, env, cwd, root):
    marker = root / "tmp/fixture-child"
    with subprocess.Popen(
        cmd,
        env=env,
        cwd=cwd,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    ) as proc:
        end = time.monotonic() + 15
        while not marker.is_file() and time.monotonic() < end and proc.poll() is None:
            time.sleep(0.05)
        proc.send_signal(signal.SIGINT)
        out, err = proc.communicate(timeout=12)
        require(
            marker.is_file() and "turn.cancelled" in out and proc.returncode != 0,
            "cancel",
            err,
        )
    pid = int(marker.read_text())
    for _ in range(50):
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return
        time.sleep(0.05)
    raise RuntimeError("cancelled CLI descendant survived")


def interactive(binary, env, cwd, case):
    (Path(env["SKEL_HOME"]) / "claude.config.toml").write_text(PROFILE.read_text())
    interactive_repair([binary, "--profile", "claude", FLAG], env, cwd, case)


def interactive_repair(args, env, cwd, case):
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(
            args,
            cwd=cwd,
            env=env,
            stdin=slave,
            stdout=slave,
            stderr=slave,
        ) as proc:
            try:
                os.write(master, (" ".join(PROMPT.splitlines()) + "\n").encode())
                data = wait_for_terminal(
                    proc, master, b"[y/N]", b"Allow patch?", timeout=120
                )
                request = json.loads(
                    data.rsplit(b"Allow patch?", 1)[1].split(b"[y/N]")[0]
                )
                changes = request["changes"]
                target = str(cwd / "counter.py")
                require(
                    list(changes) == [target] and not request.get("grant_root"),
                    case,
                    "unexpected approval scope",
                )
                edit = changes[target]
                diff = [
                    line
                    for line in edit["unified_diff"].splitlines()
                    if line.startswith(("+", "-"))
                ]
                require(
                    edit["type"] == "update"
                    and not edit.get("move_path")
                    and diff == ["-    return n - 1", "+    return n + 1"],
                    case,
                    diff,
                )
                if case == "cancel-approval":
                    proc.send_signal(signal.SIGINT)
                elif case == "deny":
                    os.write(master, b"n\n")
                else:
                    os.write(master, b"y\n")
                    wait_for_terminal(
                        proc, master, b"FIXED-35", b"FIXED-35", timeout=70
                    )
                    os.write(master, b"\n")
                require(
                    proc.wait(timeout=65)
                    == {"approve": 0, "deny": 3, "cancel-approval": 130}[case],
                    case,
                    "terminal outcome",
                )
            except BaseException:
                if proc.poll() is None:
                    proc.send_signal(signal.SIGINT)
                raise
    finally:
        os.close(master)
        os.close(slave)


def run(binary, root, case, live):
    cwd, env = configure(root, live)
    before = snapshot(cwd.parent)
    verify(cwd, before, False)
    home = root / "home"
    if not live:
        env["SKEL_FIXTURE_CASE"] = case
    if case in ("wrong-model", "endpoint", "env-key", "other-provider"):
        profile = home / "claude.config.toml"
        settings = profile.read_text()
        profile.write_text(
            {
                "wrong-model": settings.replace(MODEL, "other"),
                "endpoint": settings.replace(
                    "claude-code://team", "http://127.0.0.1:1/v1"
                ),
                "env-key": settings + 'env_key = "ANTHROPIC_API_KEY"\n',
                "other-provider": settings.replace(
                    'model_provider = "claude_code"', 'model_provider = "openai"'
                ),
            }[case]
        )
    if case == "conflict":
        env["ANTHROPIC_API_KEY"] = "synthetic-secret"
    args = [binary, "--profile", "claude", "--json"]
    if case != "attestation":
        args.append(FLAG)
    if case in ("approve", "deny", "cancel-approval"):
        interactive(binary, env, cwd, case)
        verify(cwd, before, case == "approve")
        (path,) = (home / "sessions").rglob("*.jsonl")
        entries = [
            r["metadata"]["tool_journal"]
            for r in map(json.loads, path.read_text().splitlines())
            if "tool_journal" in r.get("metadata", {})
        ]
        require(
            [e["outcome"] for e in entries] == [False, True, False, True],
            case,
            "journal mismatch",
        )
        return
    cmd = [*args, "exec", PROMPT]
    if case == "cancel":
        cancel(cmd, env, cwd, root)
        verify(cwd, before, False)
        return

    def invoke(command, success):
        proc = subprocess.run(
            command,
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=240 if live else 30,
            check=False,
        )
        output = proc.stdout + proc.stderr
        require(
            "synthetic-secret" not in output
            and "fixture@example.invalid" not in output,
            case,
            "credential leak",
        )
        events = [json.loads(line) for line in proc.stdout.splitlines()]
        require((proc.returncode == 0) == success, case, output[-1200:])
        return events

    ok = case == "ok"
    events = invoke(cmd, ok)
    kinds = [e["type"] for e in events]
    log = root / "tmp/fixture-invocations"
    if not live:
        count = len(log.read_text().splitlines()) if log.exists() else 0
        expected = (
            0
            if case
            in (
                "wrong-model",
                "endpoint",
                "env-key",
                "other-provider",
                "attestation",
                "conflict",
                "api_key",
                "signed_out",
                "expired",
                "credits",
            )
            else 1
            if case == "managed_account"
            else 3
            if ok
            else 2
        )
        require(count == expected, case, (count, expected, kinds))
    verify(cwd, before, ok)
    if not ok:
        require(
            "turn.completed" not in kinds and "patch.finished" not in kinds, case, kinds
        )
        if case != "quota":
            return
        require("quota" in events[-1]["data"]["message"], case, kinds)
    else:
        require(
            kinds.count("patch.finished") == 1
            and "command.started" not in kinds
            and events[-2]["data"]["text"] == "FIXED-35"
            and kinds[-1] == "turn.completed",
            case,
            kinds,
        )
    thread = events[0]["data"]["thread_id"]
    (path,) = (home / "sessions").rglob("*.jsonl")
    history = path.read_text()
    require(
        "claude_code_proposal" in history
        and "fixture@example.invalid" not in history
        and "synthetic-secret" not in history
        and '"name":"read"' in history,
        case,
        "missing route or read",
    )
    if not live:
        env["SKEL_FIXTURE_CASE"] = "other_seat"
        invoke([*args, "resume", thread, LATE], False)
        require(
            path.read_text() == history and len(log.read_text().splitlines()) == count,
            case,
            "seat change",
        )
        env["SKEL_FIXTURE_CASE"] = "ok"
    events = invoke(
        [*args, "resume", thread, LATE if ok else "Continue the repair."], True
    )
    kinds = [e["type"] for e in events]
    require(
        kinds.count("patch.finished") == int(not ok)
        and "command.started" not in kinds
        and events[-2]["data"]["text"] == ("REPLAY-35" if ok else "FIXED-35")
        and kinds[-1] == "turn.completed",
        case,
        kinds,
    )
    verify(cwd, before, True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--case", choices=["ok", "approve"])
    parser.add_argument("--live", action="store_true")
    parser.add_argument(FLAG, action="store_true")
    args = parser.parse_args()
    if args.live != args.verified_team_credits_disabled:
        parser.error("live requires current Team seat verification")
    cases = ["ok", "approve"]
    if not args.live:
        cases += [
            "deny",
            "cancel-approval",
            "wrong-model",
            "endpoint",
            "env-key",
            "other-provider",
            "attestation",
            "conflict",
            "api_key",
            "signed_out",
            "expired",
            "credits",
            "managed_account",
            "truncated",
            "duplicate",
            "duplicate_id",
            "duplicate_action",
            "schema",
            "unknown",
            "native",
            "auth",
            "quota",
            "overage",
            "cancel",
        ]
    for case in [args.case] if args.case else cases:
        start = time.monotonic()
        with tempfile.TemporaryDirectory() as temp:
            run(str(args.binary.resolve()), Path(temp).resolve(), case, args.live)
        print(
            json.dumps(
                {
                    "case": case,
                    "live": args.live,
                    "transport": "claude_code_proposal",
                    "model": MODEL,
                    "effort": "medium",
                    "elapsed_s": round(time.monotonic() - start, 3),
                    "passed": True,
                }
            ),
            flush=True,
        )


if __name__ == "__main__":
    main()
