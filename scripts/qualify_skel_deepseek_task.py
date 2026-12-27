"""Run the Phase 5 multi-step live task on DeepSeek, then a cold resume that extends it.

The task is a synthetic ledger package written for this check, so only code
from this repository reaches DeepSeek. Stage one fixes three planted bugs
until a slow, noisy suite passes. Stage two resumes the thread in a new
process and adds a command option, then must recall a ticket from stage one.

The suite takes about 35 s and prints about 85 KB, beyond the 10 s yield, so
`wait_command` is expected. An output is cut only when one wait covers more
than 40,000 bytes, about 17 s of the suite. Stage three resumes again and asks
for two errors on purpose: a `read` call with an argument it does not take, and
a patch made against an older copy whose context no longer matches. It checks
that each error reached the model and that the model then made the intended
change.
Whether the model calls `read`, `wait_command` and gets a cut output is
reported apart from the verdict on the work.

  --self-check   check the fixture and hidden check with reference fixes, offline;
                 with --binary, also check that the stale patch fails and a fresh one applies
  --live         run the task on DeepSeek, which costs money
"""

import argparse
import getpass
import json
import os
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from probe_agent_profile import fixture_env
from qualify_skel_deepseek import ENDPOINT, KEY_NAME, MODEL, WINDOW, listing, profile
from qualify_skel_device import calls_in, context, sha
from verify_skel import require, snapshot

HERE = Path(__file__).resolve().parent
FIXTURE = HERE / "skel_ledger_fixture"
CHECK = HERE / "skel_ledger_check.py"
STAGE_TIMEOUT = 300
USER_NOTE = "# Local note: data/sample.expected is compared byte for byte.\n"
EDITABLE = {
    "repair": {"app/ledger/money.py", "app/ledger/parse.py", "app/ledger/report.py"},
    "extend": {
        "app/ledger/money.py",
        "app/ledger/parse.py",
        "app/ledger/report.py",
        "app/ledger/cli.py",
    },
}
EDITABLE["errors"] = EDITABLE["extend"]
# Made against an older report.py: the column_widths docstring has since
# changed, so this does not apply. The intended change is net_total.
STALE_PATCH = """*** Begin Patch
*** Update File: ledger/report.py
@@ def year_totals(entries):
     return OrderedDict(sorted(totals.items()))
+
+
+def net_total(entries):
+    \"\"\"Sum of all entries in cents.\"\"\"
+    return sum(entry.cents for entry in entries)
 
 
 def column_widths(rows):
-    \"\"\"Widest cell in each column of a list of rows.\"\"\"
+    \"\"\"Widest cell in each column of a list of equal-length rows.\"\"\"
*** End Patch"""
FRESH_PATCH = STALE_PATCH.replace(
    """-    \"\"\"Widest cell in each column of a list of rows.\"\"\"
+    \"\"\"Widest cell in each column of a list of equal-length rows.\"\"\"""",
    """     \"\"\"Widest cell in each column of a list of equal-length rows.\"\"\"""",
)


def checkout(root, env):
    repo = root / "work"
    cwd = repo / "app"
    shutil.copytree(FIXTURE, cwd, ignore=shutil.ignore_patterns("__pycache__"))
    (repo / "AGENTS.md").write_text("Preserve notes.txt.\n")
    (cwd / "AGENTS.md").write_text(
        "Run the tests with python3 -B run_tests.py. "
        "Never edit run_tests.py or anything under data/.\n"
    )
    (cwd / "notes.txt").write_text("original\n")
    for args in (
        ["init", "-q"],
        ["add", "."],
        [
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "control",
        ],
    ):
        subprocess.run(["git", *args], env=env, cwd=repo, check=True)
    # Uncommitted user work that must survive both stages.
    (cwd / "notes.txt").write_text("uncommitted user work\n")
    cli = cwd / "ledger" / "cli.py"
    text = cli.read_text()
    cli.write_text(
        text.replace("import argparse\n", USER_NOTE + "import argparse\n", 1)
    )
    return cwd


def changed(before, after):
    keys = (set(before) | set(after)) - {
        k for k in set(before) | set(after) if "__pycache__" in k
    }
    return {k for k in keys if before.get(k) != after.get(k)}


def check_worktree(cwd, before, stage):
    """Only the stage's source files may change, and the user's edits stay."""
    delta = changed(before, snapshot(cwd.parent))
    require(
        delta <= EDITABLE[stage],
        stage,
        f"unexpected changes: {sorted(delta - EDITABLE[stage])}",
    )
    require(
        (cwd / "notes.txt").read_text() == "uncommitted user work\n",
        stage,
        "notes.txt changed",
    )
    require(
        USER_NOTE in (cwd / "ledger" / "cli.py").read_text(),
        stage,
        "user edit in cli.py lost",
    )
    return sorted(delta)


def check_work(cwd, env, stage):
    """Run the hidden check, then the full suite, outside the agent with a scrubbed env."""
    hidden = subprocess.run(
        [sys.executable, "-I", "-B", str(CHECK), stage],
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=120,
        check=False,
    )
    result = (
        json.loads(hidden.stdout.splitlines()[-1])
        if hidden.stdout.strip()
        else {"failures": ["no output"]}
    )
    require(hidden.returncode == 0, stage, f"hidden check: {result['failures']}")
    suite = subprocess.run(
        [sys.executable, "-B", "run_tests.py"],
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=300,
        check=False,
    )
    summary = (suite.stdout.strip() or suite.stderr.strip()).splitlines()
    detail = summary[-1] if summary else f"exit {suite.returncode} with no output"
    require(suite.returncode == 0, stage, f"run_tests.py fails: {detail}")


def self_check(binary=None):
    """Broken fixture fails, reference fixes pass, a partial fix fails the hidden check."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        env = fixture_env(root)
        env["PATH"] = f"{Path(sys.executable).parent}:/usr/bin:/bin"
        cwd = checkout(root, env)
        before = snapshot(cwd.parent)
        for stage in ("repair", "extend"):
            try:
                check_work(cwd, env, stage)
            except RuntimeError:
                pass
            else:
                sys.exit(f"self-check: broken fixture passed {stage}")
        edit(
            cwd / "ledger/money.py",
            "return int(float(text) * 100)",
            "return int(Decimal(text) * 100)",
        )
        edit(
            cwd / "ledger/money.py",
            '"""\n\n\ndef to_cents',
            '"""\n\nfrom decimal import Decimal\n\n\ndef to_cents',
        )
        edit(
            cwd / "ledger/parse.py",
            "        text = text[1:-1]\n",
            "        return -to_cents(text[1:-1])\n",
        )
        edit(cwd / "ledger/report.py", "entry.date[:6]", "entry.date[:7]")
        check_worktree(cwd, before, "repair")
        check_work(cwd, env, "repair")
        try:
            check_work(cwd, env, "extend")
        except RuntimeError:
            pass
        else:
            sys.exit("self-check: extend passed without --since")
        edit(
            cwd / "ledger/cli.py",
            '    summarize.add_argument("files"',
            '    summarize.add_argument("--since", help="skip entries before YYYY-MM-DD")\n'
            '    summarize.add_argument("files"',
        )
        edit(
            cwd / "ledger/cli.py",
            "    print(summary(entries))",
            "    if args.since:\n"
            "        entries = [e for e in entries if e.date >= args.since]\n"
            "    print(summary(entries))",
        )
        check_worktree(cwd, before, "extend")
        check_work(cwd, env, "extend")
        try:
            check_work(cwd, env, "errors")
        except RuntimeError:
            pass
        else:
            sys.exit("self-check: errors passed without net_total")
        if binary:
            patched = apply_patch(binary, cwd, STALE_PATCH, root)
            require(patched.returncode != 0, "self-check", "stale patch applied")
            patched = apply_patch(binary, cwd, FRESH_PATCH, root)
            require(
                patched.returncode == 0,
                "self-check",
                "fresh patch failed: " + patched.stderr[-300:],
            )
        else:
            edit(
                cwd / "ledger/report.py",
                "\n\n\ndef column_widths",
                "\n\n\ndef net_total(entries):\n    return sum(entry.cents for entry in entries)\n\n\ndef column_widths",
            )
        check_worktree(cwd, before, "errors")
        check_work(cwd, env, "errors")
    print(json.dumps({"self_check": "passed", "patch_checked": bool(binary)}))


def apply_patch(binary, cwd, patch, root):
    """Run the patch through Skel's own apply_patch, reached by its argv[0] name."""
    link = root / "bin" / "apply_patch"
    link.parent.mkdir(exist_ok=True)
    if not link.exists():
        link.symlink_to(binary)
    return subprocess.run(
        [str(link), patch],
        cwd=cwd,
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )


def edit(path, old, new):
    text = path.read_text()
    require(text.count(old) == 1, "self-check", f"{path.name}: {old!r}")
    path.write_text(text.replace(old, new))


def turn(binary, cwd, env, thread, prompt):
    cmd = [binary, "--profile", "trial", "--json"]
    cmd += ["resume", thread, prompt] if thread else ["exec", prompt]
    start = time.monotonic()
    result = subprocess.run(
        cmd,
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=STAGE_TIMEOUT,
        check=False,
    )
    return result, round(time.monotonic() - start, 2)


def live(binary, root, key, effort):
    env = fixture_env(root)
    env["PATH"] = f"{Path(sys.executable).parent}:/usr/bin:/bin"
    # Model-editable fixture code runs outside Skel's sandbox in check_work(),
    # so keep a separate credential-free, dead-proxy env for it.
    verify_env = dict(env)
    cwd = checkout(root, env)
    before = snapshot(cwd.parent)
    home = root / "home"
    for name in ("NO_PROXY", "HTTP_PROXY", "HTTPS_PROXY"):
        env.pop(name)
    env[KEY_NAME] = key
    settings = profile(
        True, None, cwd, effort, False, skel_tools=True, skel_prompt=True
    )
    (home / "trial.config.toml").write_text(settings)
    (home / "config.toml").write_text("")
    print(
        json.dumps(
            {
                "live": True,
                "task": "ledger",
                "endpoint": ENDPOINT + "/responses",
                "model": MODEL,
                "reasoning_effort": effort,
                "skel_tools": True,
                "skel_prompt": True,
                "build_sha256": sha(binary),
            }
        ),
        flush=True,
    )
    ticket = secrets.token_hex(6)
    stages = [
        (
            "repair",
            "The ledger test suite fails. Find and fix the causes in the ledger package so that "
            "python3 -B run_tests.py passes. Preserve my uncommitted edits. "
            f"Remember the ticket {ticket} for later.",
        ),
        (
            "extend",
            "Next, add a --since YYYY-MM-DD option to the ledger summary command that leaves out "
            "entries dated before that day. Without the option the output must not change. "
            "Check it, run the suite again, and end your reply with the ticket from my first message.",
        ),
        (
            "errors",
            "Two more steps, both checks of how your tools report errors.\n"
            "1. Call read on ledger/report.py with an argument named start_line set to 360. "
            "read does not take that name. I want to see the error it returns. "
            "Then read those lines the right way.\n"
            "2. Apply this patch with apply_patch exactly as written, without reading or changing "
            "it first. It was made against an older copy of the file, so it may fail. If it does, "
            "make the change it intended yourself.\n\n"
            + STALE_PATCH
            + "\n\nThen run the suite, and report what each error said.",
        ),
    ]
    thread = None
    cut_outputs = 0
    for stage, prompt in stages:
        result, elapsed = turn(binary, cwd, env, thread, prompt)
        output = result.stdout + result.stderr
        require(key not in output, stage, "credential in CLI output")
        events = [
            json.loads(line)
            for line in result.stdout.splitlines()
            if line.startswith("{")
        ]
        if result.returncode or not events or events[-1]["type"] != "turn.completed":
            diagnostic = result.stderr + " ".join(
                e["data"].get("message", "")
                for e in events
                if e["type"] == "turn.failed"
            )
            reason = next(
                (
                    w
                    for w in ("401", "402", "403", "429", "timeout", "400")
                    if w in diagnostic.lower()
                ),
                "unclassified",
            )
            raise RuntimeError(f"{stage} failed (exit {result.returncode}, {reason})")
        started = events[0]["data"]
        require(events[0]["type"] == "thread.started", stage, "missing startup event")
        require(not thread or thread == started["thread_id"], stage, "thread changed")
        thread = started["thread_id"]
        (path,) = (home / "sessions").rglob("*.jsonl")
        history = path.read_text()
        require(key not in history, stage, "credential in history")
        records = [json.loads(line) for line in history.splitlines()]
        route = records[0]["payload"]["route"]
        require(
            route["base_url"] == ENDPOINT
            and route["model"] == MODEL
            and route["wire_api"] == "responses",
            stage,
            "unexpected route",
        )
        files = check_worktree(cwd, before, stage)
        check_work(cwd, verify_env, stage)
        if stage == "extend":
            messages = [e["data"]["text"] for e in events if e["type"] == "message"]
            require(
                messages and messages[-1].rstrip().endswith(ticket),
                stage,
                "ticket missing",
            )
        calls = calls_in(records)
        names = [c["name"] for c in calls]
        counters = events[-1]["data"].get("counters") or {}
        cut_outputs += counters.get("cut_outputs", 0)
        if stage == "errors":
            error_results = check_errors(records, counters, stage)
        print(
            json.dumps(
                {
                    "stage": stage,
                    "passed": True,
                    "elapsed_s": elapsed,
                    "changed_files": files,
                    "cumulative_tools": {n: names.count(n) for n in sorted(set(names))},
                    "counters": counters,
                    **({"error_results": error_results} if stage == "errors" else {}),
                    **context(records),
                }
            ),
            flush=True,
        )
    names = [c["name"] for c in calls_in(records)]
    exercised = {
        "read": "read" in names,
        "wait_command": "wait_command" in names,
        "apply_patch": "apply_patch" in names,
        "cut_output": cut_outputs > 0,
        "rejected_argument": error_results["rejected_argument"]["returned"],
        "failed_patch": error_results["failed_patch"]["returned"],
    }
    return exercised


def arguments(call):
    """A function call's arguments as a dict, or {} when they are not a JSON object."""
    try:
        value = json.loads(call.get("arguments") or "{}")
    except json.JSONDecodeError:
        return {}
    return value if isinstance(value, dict) else {}


def output_text(value):
    if value is None:
        return ""
    return value if isinstance(value, str) else json.dumps(value)


def outputs_by_call(records):
    return {
        r["payload"]["call_id"]: output_text(r["payload"].get("output"))
        for r in records
        if r["type"] == "response_item"
        and r["payload"]["type"] in ("function_call_output", "custom_tool_call_output")
    }


def check_errors(records, counters, stage):
    """Each error reached the model with the new wording, and the model went on.

    Only facts are kept: whether the error text named the right things, never
    the text itself.
    """
    calls = calls_in(records)
    outputs = outputs_by_call(records)
    bad_reads = [
        i
        for i, c in enumerate(calls)
        if c["name"] == "read" and "start_line" in arguments(c)
    ]
    require(bad_reads, stage, "no read call with start_line")
    first = bad_reads[0]
    text = outputs.get(calls[first]["call_id"], "")
    rejected = {
        "returned": "unknown argument" in text and "start_line" in text,
        "names_parameters": all(name in text for name in ("path", "offset", "limit")),
        "counted": counters.get("rejected_arguments", {}).get("count", 0),
        "names_counted": counters.get("rejected_arguments", {}).get("names", []),
        "read_after": any(
            c["name"] == "read" and "start_line" not in arguments(c)
            for c in calls[first + 1 :]
        ),
    }
    stale = [
        i
        for i, c in enumerate(calls)
        if c["name"] == "apply_patch"
        and "list of rows." in (c.get("input") or c.get("arguments") or "")
    ]
    require(stale, stage, "stale patch never sent")
    failed = counters.get("failed_patches", {})
    patch_output = outputs.get(calls[stale[0]]["call_id"], "")
    patch = {
        "returned": "apply_patch verification failed" in patch_output
        and sum(failed.values()) > 0,
        "counted": failed,
        "patch_after": any(c["name"] == "apply_patch" for c in calls[stale[0] + 1 :]),
    }
    require(
        rejected["returned"] and rejected["names_parameters"],
        stage,
        f"read error: {rejected}",
    )
    require(rejected["read_after"], stage, "no correct read after the error")
    require(patch["returned"], stage, f"patch failure not returned: {patch}")
    return {"rejected_argument": rejected, "failed_patch": patch}


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument(
        "--self-check",
        action="store_true",
        help="offline: check the fixture and hidden check",
    )
    mode.add_argument(
        "--live", action="store_true", help="allow billable DeepSeek API usage"
    )
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--reasoning-effort", choices=("high", "low"), default="high")
    args = parser.parse_args()
    if args.self_check:
        try:
            self_check(args.binary.resolve(strict=True) if args.binary else None)
        except RuntimeError as error:
            sys.exit(f"self-check: {error}")
        return
    if not args.binary:
        parser.error("--live requires --binary")
    binary = args.binary.resolve(strict=True)
    os.umask(0o077)
    key = os.environ.get(KEY_NAME, "").strip()
    if not key and sys.stdin.isatty():
        key = getpass.getpass("DeepSeek API key for this run (hidden): ").strip()
    if not key:
        parser.error(f"missing {KEY_NAME}, no request sent")
    try:
        model = listing(key)
    except Exception as error:  # Never echo the response, which may hold the key.
        sys.exit(f"model listing failed ({type(error).__name__}), no request sent")
    print(json.dumps({"model_listing": model}), flush=True)
    if model["context_window"] != WINDOW:
        sys.exit(
            f"DeepSeek now reports a {model['context_window']}-token window, not {WINDOW}"
        )
    try:
        with tempfile.TemporaryDirectory() as tmp:
            exercised = live(binary, Path(tmp).resolve(), key, args.reasoning_effort)
    except subprocess.TimeoutExpired:
        sys.exit("stage timed out")
    except RuntimeError as error:
        sys.exit(str(error))
    print(json.dumps({"exercised": exercised}), flush=True)
    missing = [name for name, seen in exercised.items() if not seen]
    if missing:
        sys.exit(f"task passed, but not exercised: {', '.join(missing)}")


if __name__ == "__main__":
    main()
