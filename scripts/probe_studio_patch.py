"""Repair a synthetic checkout through Unsloth Studio with the declared apply_patch.

Each run starts Skel with a temporary home and a copy of the Studio profile,
turns on skel_patch unless --without-patch is given, and checks that the test
passes afterwards. It reports how the model patched and the turn's counters.
Nothing leaves this machine. Studio must already be running with a model loaded.
"""

import argparse
import getpass
import json
import os
import subprocess
import sys
import tempfile
import time
import tomllib
import urllib.request
from pathlib import Path

from probe_agent_profile import fixture_env
from verify_skel import PROMPT, checkout, snapshot, verify

TOKEN = "UNSLOTH_STUDIO_AUTH_TOKEN"
ROOT = Path(__file__).resolve().parents[1]
PROFILE = Path(os.environ.get("SKEL_HOME", Path.home() / ".skel")) / "studio.config.toml"


def loaded_models(base_url, key):
    request = urllib.request.Request(
        base_url.rstrip("/") + "/models", headers={"Authorization": f"Bearer {key}"}
    )
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(request, timeout=10) as response:
        return [m["id"] for m in json.load(response)["data"]]


def profile(source, model, skel_patch):
    settings = tomllib.loads(source.read_text())
    provider = settings["model_providers"]["unsloth_api"]
    features = dict(settings.get("features", {}))
    if skel_patch:
        features["skel_patch"] = True
    lines = [
        f"model = {json.dumps(model)}",
        'model_provider = "unsloth_api"',
        f"model_context_window = {settings['model_context_window']}",
        f"model_auto_compact_token_limit = {settings['model_auto_compact_token_limit']}",
        f"tool_output_token_limit = {settings.get('tool_output_token_limit', 2048)}",
        'sandbox_mode = "workspace-write"',
        'approval_policy = "never"',
        "allow_login_shell = false",
        "check_for_update_on_startup = false",
        "[model_providers.unsloth_api]",
        *(f"{k} = {json.dumps(v)}" for k, v in provider.items()),
        "[features]",
        *(f"{k} = {json.dumps(v)}" for k, v in features.items()),
    ]
    return "\n".join(lines) + "\n"


def run(binary, key, model, skel_patch, source, timeout):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        env = fixture_env(root)
        env["PATH"] = f"{Path(sys.executable).parent}:/usr/bin:/bin"
        for name in ("HTTP_PROXY", "HTTPS_PROXY"):
            env.pop(name)
        env.update({TOKEN: key, "NO_PROXY": "127.0.0.1,::1", "no_proxy": "127.0.0.1,::1"})
        cwd = checkout(root, env)
        before = snapshot(cwd.parent)
        home = root / "home"
        (home / "trial.config.toml").write_text(profile(source, model, skel_patch))
        (home / "config.toml").write_text("")
        prompt = f"{PROMPT} Use python3 -B test_counter.py for the test."
        start = time.monotonic()
        try:
            proc = subprocess.run(
                [str(binary), "--profile", "trial", "--json", "exec", prompt],
                cwd=cwd,
                env=env,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=timeout,
                check=False,
            )
        except subprocess.TimeoutExpired:
            return {"skel_patch": skel_patch, "passed": False, "reason": "timeout"}
        elapsed = round(time.monotonic() - start, 1)
        events = [json.loads(line) for line in proc.stdout.splitlines() if line.startswith("{")]
        records = []
        for path in (home / "sessions").rglob("*.jsonl"):
            records += map(json.loads, path.read_text().splitlines())
        calls = [
            r["payload"]
            for r in records
            if r["type"] == "response_item"
            and r["payload"]["type"] in ("function_call", "custom_tool_call")
        ]
        result = {
            "skel_patch": skel_patch,
            "exit": proc.returncode,
            "elapsed_s": elapsed,
            "final": events[-1]["type"] if events else None,
            "patch_forms": {
                "declared": sum(
                    c["type"] == "custom_tool_call" and c["name"] == "apply_patch"
                    for c in calls
                ),
                "shell": sum(
                    c["name"] == "exec_command" and "apply_patch" in c.get("arguments", "")
                    for c in calls
                ),
            },
            "tools": [c["name"] for c in calls],
            "counters": events[-1]["data"].get("counters") if events else None,
        }
        try:
            verify(cwd, before, True)
            result["passed"] = proc.returncode == 0 and result["final"] == "turn.completed"
        except RuntimeError as error:
            result["passed"] = False
            result["reason"] = str(error)
        if not result["passed"] and "reason" not in result:
            failed = [e["data"].get("message", "") for e in events if e["type"] == "turn.failed"]
            # A local server's error, not model output. Keep it short.
            result["reason"] = (failed[-1] if failed else proc.stderr)[-300:].replace(key, "[redacted]")
        return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--binary", type=Path, default=ROOT / "codex-rs/target/dev-small/skel"
    )
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--model", help="the loaded model ID, if Studio lists several")
    parser.add_argument(
        "--without-patch",
        action="store_true",
        help="also run each repair with skel_patch off, for comparison",
    )
    parser.add_argument("--timeout", type=int, default=600)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    source = PROFILE
    key = os.environ.get(TOKEN, "").strip()
    if not key and sys.stdin.isatty():
        key = getpass.getpass("Unsloth Studio API key (hidden): ").strip()
    if not key:
        parser.error(f"set {TOKEN} or run from a terminal")
    base_url = tomllib.loads(source.read_text())["model_providers"]["unsloth_api"]["base_url"]
    models = loaded_models(base_url, key)
    model = args.model or (models[0] if len(models) == 1 else None)
    if model not in models:
        parser.error(f"pick one with --model: {models}")
    print(json.dumps({"studio": base_url, "model": model, "runs": args.runs}), flush=True)
    results = []
    for _ in range(args.runs):
        for skel_patch in (True, False) if args.without_patch else (True,):
            result = run(binary, key, model, skel_patch, source, args.timeout)
            results.append(result)
            print(json.dumps(result), flush=True)
    for skel_patch in sorted({r["skel_patch"] for r in results}, reverse=True):
        group = [r for r in results if r["skel_patch"] == skel_patch]
        print(
            json.dumps(
                {
                    "summary": "skel_patch on" if skel_patch else "skel_patch off",
                    "passed": sum(r["passed"] for r in group),
                    "runs": len(group),
                    "declared_patches": sum(
                        r.get("patch_forms", {}).get("declared", 0) for r in group
                    ),
                    "shell_patches": sum(
                        r.get("patch_forms", {}).get("shell", 0) for r in group
                    ),
                }
            ),
            flush=True,
        )


if __name__ == "__main__":
    main()
