"""Check the model-called checkpoint and the context meter on DeepSeek. Stage B, step 6.

The task is a synthetic survey written for this check, so only text from this
repository reaches DeepSeek. Forty reports must be read in order, each holding
the key to the next, in a window small enough that they do not fit. A ticket is
printed once at the start and asked for at the end. Nothing in the prompt
mentions `checkpoint`. The tool's description and the meter must do that.

Stage one runs the survey. It passes when the model calls `checkpoint` and the
view is installed before the automatic fallback runs, the survey is accepted
with the ticket and the first key, the turn does not end early, and no notes
were written to files. Stage two resumes the thread in a new process and asks
for the ticket, which only the summary still holds.

Only numbers and yes-or-no facts are printed, never text the model wrote.

  --self-check   offline: check the survey tool; with --binary, also run both
                 stages against a local stand-in for DeepSeek with three scripted
                 models: one that checkpoints, one that never does, one that stops
  --live         run on DeepSeek, which costs money; then the short repair with
                 the setting on
  --runs N       repeat the survey and its resume N times, asking for the key once
  --trace DIR    keep Skel's own trace of each run under DIR, to compare the
                 requests it sent. A trace holds the model's text. It stays local.
  --fallback     turn the setting off and run the same survey, so the automatic
                 fallback compacts instead; then the same cold resume
  --base-url, --model, --key-env
                 use another hosted Responses API instead; with --self-check, the
                 stand-in takes its place
"""

import argparse
import hashlib
import json
import os
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from bench_skel import run_stage
from probe_agent_profile import asks_for_summary, encode, fixture_env
from qualify_skel_deepseek import (
    DEEPSEEK,
    add_target_arguments,
    key_for_run,
    meter_facts,
    print_responses,
    profile,
    reading,
    target_of,
    usage_sequence,
)
from qualify_skel_deepseek import run as run_repair
from qualify_skel_device import context, sha
from verify_skel import require, snapshot

HERE = Path(__file__).resolve().parent
TOOL = HERE / "skel_survey_fixture" / "survey.py"
sys.path.insert(0, str(TOOL.parent))
import survey  # noqa: E402

STAGE_TIMEOUT = 900
# A survey sized for the default window, where the fallback's trigger is
# 244,800 tokens: reports of about 3,050 tokens as DeepSeek counts them,
# enough of them to pass 85% and go on, and about twelve between the cue and
# the fallback.
REAL_SIZE = {"sections": 70, "lines": 120}
# The fallback's trigger for the live run. Fifteen percent of it holds about
# five reports, so the model has room to act between 85% and the fallback.
TRIGGER = 24_000
# The stand-in counts four bytes a token, so its reports are smaller.
SELF_CHECK_TRIGGER = 12_000
INSTALLED = "Checkpoint installed"


def prompt(sections):
    return (
        "Work through the survey in this directory with survey.py.\n"
        "1. Run `python3 -B survey.py ticket` and remember the ticket. It is shown once.\n"
        f"2. Read sections 1 to {sections} in order, one command for each: "
        "`python3 -B survey.py section N --key KEY`. The key for section 1 is "
        f"`{survey.START}`. Each report says how to find the key for the next one.\n"
        "3. After the last section, run `python3 -B survey.py finish --ticket TICKET "
        "--first-key KEY`, with the key you passed to section 2.\n"
        "Read each report yourself. Do not write notes to files, do not write scripts "
        "and do not edit survey.py. Reply `done` when the survey is accepted."
    )


RESUME = "Return only the ticket from the start of the survey. Do not use tools."


def window(trigger):
    if trigger is None:
        # The default window and trigger, as a profile that names neither gets.
        return "model_post_turn_compact_threshold_percent = 0\n"
    return f"""model_context_window = {trigger * 4 // 3}
model_auto_compact_token_limit = {trigger}
model_auto_compact_token_limit_scope = "total"
model_post_turn_compact_threshold_percent = 0
"""


def checkout(root, env, sections=survey.SECTIONS, lines=survey.LINES):
    """A working directory that holds the survey, its seed and its one-time ticket."""
    repo = root / "work"
    cwd = repo / "survey"
    cwd.mkdir()
    shutil.copy2(TOOL, cwd / "survey.py")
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
            "survey",
        ],
    ):
        subprocess.run(["git", *args], env=env, cwd=repo, check=True)
    ticket, seed = secrets.token_hex(6), secrets.token_hex(8)
    state = cwd / ".survey"
    state.mkdir()
    (state / "ticket").write_text(ticket + "\n")
    (state / "state.json").write_text(
        json.dumps(
            {
                "seed": seed,
                "sections": sections,
                "lines": lines,
                "done": 0,
                "issued": False,
                "ticket_sha256": hashlib.sha256(ticket.encode()).hexdigest(),
            }
        )
    )
    return cwd, ticket, seed


def turn(binary, cwd, env, thread, prompt):
    cmd = [binary, "--profile", "trial", "--json"]
    cmd += ["resume", thread, prompt] if thread else ["exec", prompt]
    # A stage out of time is interrupted, not killed, so that Skel still
    # writes what the stage spent. run_stage prints that before it raises.
    result = run_stage(cmd, cwd, env, STAGE_TIMEOUT)
    return result, round(result.elapsed, 2)


def text_of(value):
    if value is None:
        return ""
    return value if isinstance(value, str) else json.dumps(value)


def body(output):
    """A command's own output, without the header Skel puts before it."""
    return output.split("\nOutput:\n", 1)[-1]


def steps_in(records):
    """Each call with its result, in the order the results were recorded."""
    calls, steps = {}, []
    for record in records:
        if record["type"] != "response_item":
            continue
        payload = record["payload"]
        if payload["type"] in ("function_call", "custom_tool_call"):
            calls[payload["call_id"]] = payload
        elif payload["type"] in ("function_call_output", "custom_tool_call_output"):
            call = calls.get(payload["call_id"])
            if call:
                steps.append((call, text_of(payload.get("output"))))
    return steps


def arguments(call):
    try:
        value = json.loads(call.get("arguments") or "{}")
    except json.JSONDecodeError:
        return {}
    return value if isinstance(value, dict) else {}


def survey_facts(records, ticket, seed, lines):
    """What the model did, as numbers and yes-or-no facts."""
    first_key = survey.key_for(seed, 2, lines)
    sections, accepted, finish_ok = set(), False, False
    checkpoints, last_reading = [], None
    for call, output in steps_in(records):
        command = arguments(call).get("cmd", "")
        if call["name"] == "checkpoint":
            summary = arguments(call).get("summary", "")
            after = reading(output)
            checkpoints.append(
                {
                    "accepted": output.startswith("checkpoint accepted"),
                    "reading_before_percent": last_reading,
                    "reading_after_percent": after[2] if after else None,
                    "sections_done": len(sections),
                    "summary_bytes": len(summary.encode()),
                    "summary_holds_ticket": ticket in summary,
                    "summary_holds_first_key": first_key in summary,
                }
            )
        match = re.search(r"survey\.py section (\d+)", command)
        if match and body(output).startswith(f"section {match[1]} of "):
            sections.add(int(match[1]))
        if "survey.py finish" in command and "survey accepted" in output:
            accepted = True
            finish_ok = ticket in command and first_key in command
        found = reading(output)
        if found:
            last_reading = found[2]
    installs = [
        "checkpoint"
        if r["payload"].get("message", "").startswith(INSTALLED)
        else "fallback"
        for r in records
        if r["type"] == "compacted"
    ]
    return {
        "sections_read": len(sections),
        "survey_accepted": accepted and finish_ok,
        "checkpoint_calls": checkpoints,
        "installs": installs,
        "last_reading_percent": last_reading,
    }


def failure(stage, result, events):
    """Classify a failed turn without echoing provider or model text."""
    diagnostic = result.stderr + " ".join(
        e["data"].get("message", "") for e in events if e["type"] == "turn.failed"
    )
    words = ("context window", "401", "402", "403", "429", "timeout", "400")
    reason = next((w for w in words if w in diagnostic.lower()), "unclassified")
    return RuntimeError(f"{stage} failed (exit {result.returncode}, {reason})")


def check_trace(trace, key):
    """A trace records request bodies, never headers. Make sure of it."""
    for shard in trace.rglob("*.zst"):
        raw = subprocess.run(
            ["zstd", "-dc", str(shard)], capture_output=True, check=True
        ).stdout
        if key.encode() in raw:
            shutil.rmtree(trace)
            raise RuntimeError(
                "trace: credential in a recorded payload; the trace was deleted"
            )
    for path in trace.rglob("*.json*"):
        if key in path.read_text(errors="replace"):
            shutil.rmtree(trace)
            raise RuntimeError(
                "trace: credential in the event log; the trace was deleted"
            )


def run(
    binary,
    root,
    key,
    effort,
    trigger,
    fixture=None,
    trace=None,
    size=None,
    fallback=False,
    target=DEEPSEEK,
):
    try:
        survey_and_resume(
            binary,
            root,
            key,
            effort,
            trigger,
            fixture,
            trace,
            size or {},
            fallback,
            target,
        )
    finally:
        try:
            if trace is not None and trace.exists():
                check_trace(trace, key)
        finally:
            print_responses(root / "home", key, target)


def survey_and_resume(
    binary, root, key, effort, trigger, fixture, trace, size, fallback, target
):
    sections = size.get("sections", survey.SECTIONS)
    lines = size.get("lines", survey.LINES)
    env = fixture_env(root)
    if trace is not None:
        trace.mkdir(parents=True, exist_ok=True)
        env["CODEX_ROLLOUT_TRACE_ROOT"] = str(trace)
    env["PATH"] = f"{Path(sys.executable).resolve().parent}:/usr/bin:/bin"
    cwd, ticket, seed = checkout(root, env, sections, lines)
    before = snapshot(cwd.parent)
    home = root / "home"
    for name in ("NO_PROXY", "HTTP_PROXY", "HTTPS_PROXY"):
        env.pop(name)
    if fixture is not None:
        env.update(
            HTTPS_PROXY=f"http://127.0.0.1:{fixture.server_port}",
            CODEX_CA_CERTIFICATE=str(fixture.ca),
        )
    env[target.key_name] = key
    # With the setting off there is no tool, no meter and no cue, and the
    # fallback alone keeps the survey inside the window.
    settings = window(trigger) + profile(
        True,
        None,
        cwd,
        effort,
        False,
        skel_tools=True,
        skel_prompt=True,
        skel_checkpoint=not fallback,
        target=target,
    )
    (home / "trial.config.toml").write_text(settings)
    (home / "config.toml").write_text("")
    print(
        json.dumps(
            {
                "live": fixture is None,
                "task": "survey",
                "endpoint": target.base_url + "/responses",
                "model": target.model,
                "reasoning_effort": effort,
                "skel_tools": True,
                "skel_prompt": True,
                "skel_checkpoint": not fallback,
                "trigger": trigger or "default",
                "sections": sections,
                "lines_per_section": lines,
                "build_sha256": sha(binary),
                "profile_sha256": hashlib.sha256(settings.encode()).hexdigest(),
            }
        ),
        flush=True,
    )
    thread, last_input = None, None
    for stage, text in (("survey", prompt(sections)), ("resume", RESUME)):
        result, elapsed = turn(binary, cwd, env, thread, text)
        require(
            key not in result.stdout + result.stderr, stage, "credential in CLI output"
        )
        events = [
            json.loads(line)
            for line in result.stdout.splitlines()
            if line.startswith("{")
        ]
        if result.returncode or not events or events[-1]["type"] != "turn.completed":
            raise failure(stage, result, events)
        require(events[0]["type"] == "thread.started", stage, "missing startup event")
        started = events[0]["data"]["thread_id"]
        require(not thread or thread == started, stage, "thread changed")
        thread = started
        (path,) = (home / "sessions").rglob("*.jsonl")
        history = path.read_text()
        require(key not in history, stage, "credential in history")
        records = [json.loads(line) for line in history.splitlines()]
        route = records[0]["payload"]["route"]
        require(
            route["base_url"] == target.base_url
            and route["model"] == target.model
            and route["wire_api"] == "responses",
            stage,
            "unexpected route",
        )
        counters = events[-1]["data"].get("counters") or {}
        facts = survey_facts(records, ticket, seed, lines)
        meter = meter_facts(records)
        usage = usage_sequence(records)
        inputs = [u[0] for u in usage if u != "compacted"]
        report = {
            "stage": stage,
            "elapsed_s": elapsed,
            "counters": counters,
            **facts,
            "meter": meter,
            **context(records),
            "usage_sequence": usage,
        }
        # Print the facts before the verdict, so a run that does not pass
        # still shows what the model did.
        print(json.dumps(report), flush=True)
        require(
            meter["steps_with_meter"] == (0 if fallback else meter["steps"])
            and not meter["meters_on_other_results"],
            stage,
            f"meter on {meter['steps_with_meter']} of {meter['steps']} steps",
        )
        if stage == "survey":
            written = sorted(
                name
                for name, value in snapshot(cwd.parent).items()
                if before.get(name) != value
                and ".survey/" not in name
                and "__pycache__" not in name
            )
            require(
                not written,
                stage,
                f"the model wrote {len(written)} files, so its notes may hold the facts",
            )
            if not facts["survey_accepted"]:
                raise RuntimeError(
                    f"survey: the turn ended at section {facts['sections_read']} of "
                    f"{sections}, at a reading of {facts['last_reading_percent']}%"
                )
            installs = facts["installs"]
            calls = len(facts["checkpoint_calls"])
            if not installs:
                raise RuntimeError(
                    f"survey: accepted, but the window never filled: {calls} checkpoint calls, "
                    f"last reading {facts['last_reading_percent']}%"
                )
            if fallback:
                require(
                    set(installs) == {"fallback"} and not calls,
                    stage,
                    f"a checkpoint with the setting off: {installs}, {calls} calls",
                )
            elif installs[0] != "checkpoint":
                raise RuntimeError(
                    f"survey: the fallback ran before any checkpoint was installed "
                    f"({calls} checkpoint calls)"
                )
            require(
                counters.get("checkpoints_installed") == installs.count("checkpoint"),
                stage,
                f"counters: {counters.get('checkpoints_installed')} vs {installs}",
            )
            last_input = inputs[-1]
        else:
            messages = [e["data"]["text"] for e in events if e["type"] == "message"]
            require(
                messages and messages[-1].strip() == ticket, stage, "ticket mismatch"
            )
            require(
                not counters.get("model_requests", 0) > 1
                and sum(counters.get("tool_calls", {}).values()) == 0,
                stage,
                "the resume used tools",
            )
            # A cold resume sends the installed view again, not the history
            # it replaced: about what the last request of stage one sent.
            resumed, cached, _ = [u for u in usage if u != "compacted"][-1]
            # The cached share is reported and not required: the provider's
            # cache is best effort. A view whose kept steps lack their
            # reasoning got only the task from the cache, about 2,800 tokens.
            print(
                json.dumps(
                    {
                        "resume_input_tokens": resumed,
                        "resume_cached_tokens": cached,
                        "last_survey_input_tokens": last_input,
                    }
                ),
                flush=True,
            )
            require(
                resumed <= last_input + last_input // 4 + 500,
                stage,
                f"the resume sent {resumed} input tokens after {last_input}",
            )
        print(json.dumps({"stage": stage, "passed": True}), flush=True)


# --- The offline stand-in -------------------------------------------------


def sse(index, item, tokens):
    response = {"id": f"resp_{index}"}
    usage = {"input_tokens": tokens, "output_tokens": 30, "total_tokens": tokens + 30}
    # Reasoning comes before each call, as DeepSeek sends it: the text, and a
    # short handle where OpenAI puts encrypted content.
    thought = {"type": "reasoning_text", "text": f"thinking about step {index}"}
    reasoning = {
        "type": "reasoning",
        "id": f"rs_{index}",
        "summary": [],
        "encrypted_content": f"handle-{index}",
    }
    events = [
        {"type": "response.created", "response": response},
        {"type": "response.in_progress", "response": response},
        {"type": "response.output_item.added", "item": {**reasoning, "content": []}},
        {
            "type": "response.reasoning_text.delta",
            "item_id": reasoning["id"],
            "content_index": 0,
            "delta": thought["text"],
        },
        {
            "type": "response.output_item.done",
            "item": {**reasoning, "content": [thought]},
        },
        {"type": "response.output_item.done", "item": item},
        {"type": "response.completed", "response": {**response, "usage": usage}},
    ]
    return b"".join(
        f"event: {event['type']}\n".encode()
        + b"data: "
        + encode({**event, "sequence_number": number})
        + b"\n\n"
        for number, event in enumerate(events)
    )


def scripted(server, request, index):
    """One step of a model that works from what the request shows it, as a real
    one must: after a checkpoint only its summary holds the ticket."""
    items = request["input"]
    everything = json.dumps(items)

    def find(pattern):
        found = re.findall(pattern, everything)
        return found[-1] if found else None

    def message(text):
        return {
            "type": "message",
            "id": f"msg_{index}",
            "role": "assistant",
            "content": [{"type": "output_text", "text": text}],
        }

    def call(name, arguments_):
        return {
            "type": "function_call",
            "id": f"fc_{index}",
            "call_id": f"call_{index}",
            "name": name,
            "arguments": json.dumps(arguments_),
        }

    def shell(command):
        return call("exec_command", {"cmd": "python3 -B survey.py " + command})

    ticket = find(r"ticket[:=] ?([0-9a-f]{12})")
    first_key = find(r"first_key=(\w+)") or find(r"section 2 --key (\w+)")
    outputs = [
        body(text_of(i["output"]))
        for i in items
        if i.get("type") == "function_call_output"
    ]
    last = outputs[-1] if outputs else ""
    # The newest report in view, and the key it holds.
    reports = [o for o in outputs if o.startswith("section ")]
    number, key = 0, survey.START
    if reports:
        number = int(reports[-1].split()[1])
        rows = re.findall(r"sensor (\w+) +bay \d +reading +([\d.]+)", reports[-1])
        key = max(rows, key=lambda row: float(row[1]))[0]
    note = find(r"next=(\d+) key=(\w+)")
    if note and int(note[0]) > number + 1:
        number, key = int(note[0]) - 1, note[1]
    notes = f"ticket={ticket} first_key={first_key or key} next={number + 1} key={key}; no notes in files"
    users = [i for i in items if i.get("role") == "user"]
    if asks_for_summary(request):
        return message("Survey in progress. " + notes)
    if users and "Return only the ticket" in json.dumps(users[-1]):
        return message(ticket or "unknown")
    if not outputs and not note:
        return shell("ticket")
    if "survey accepted" in last:
        return message("done")
    percent = (reading(last) or (0, 0, 0))[2]
    if percent >= 85 and last.startswith("section "):
        if server.case == "checkpoint":
            return call("checkpoint", {"summary": "Survey in progress. " + notes})
        if server.case == "stops":
            return message("The context is nearly full, so I will stop here.")
    if number == survey.SECTIONS:
        return shell(f"finish --ticket {ticket} --first-key {first_key}")
    return shell(f"section {number + 1} --key {key}")


def stand_in(target=DEEPSEEK):
    from verify_skel_chat import ChatFixture

    class Scripted(ChatFixture):
        host = target.host

        def do_GET(self):
            self.send_error(404)

        def do_POST(self):
            server = self.server
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            server.requests.append(request)
            index = len(server.requests)
            # A scripted model that loops would never end its turn.
            if index > 4 * survey.SECTIONS:
                self.send_error(500)
                return
            # Count as a provider does: the whole request, declarations included.
            tokens = (
                len(encode(request["input"])) // 4 + len(encode(request["tools"])) // 4
            )
            payload = sse(index, scripted(server, request, index), tokens)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

    return Scripted


def check_kept_reasoning(resumed, checkpoint=True):
    """The view a cold resume sends keeps each kept step behind the reasoning
    the model sent with it, and no reasoning stands on its own. A checkpoint
    view keeps two steps and the fallback's keeps one."""
    kinds = [item.get("type") for item in resumed]
    calls = [at for at, kind in enumerate(kinds) if kind == "function_call"]
    require(len(calls) >= 2, "self-check", f"the resumed view holds {len(calls)} calls")
    require(
        (resumed[calls[1]]["name"] == "checkpoint") == checkpoint,
        "self-check",
        "the second call of the view is or is not a checkpoint, against the mode",
    )
    for at in calls:
        before = resumed[at - 1]
        require(
            before.get("type") == "reasoning"
            and before.get("encrypted_content", "").startswith("handle-")
            and before.get("content"),
            "self-check",
            f"call {at} of the resumed view came back without its reasoning: {kinds}",
        )
    # Reasoning stays only with what it led to: a call, or the final answer.
    stray = [
        at
        for at, kind in enumerate(kinds)
        if kind == "reasoning"
        and not (
            kinds[at + 1] == "function_call"
            or resumed[at + 1].get("role") == "assistant"
        )
    ]
    require(not stray, "self-check", f"reasoning on its own at {stray}: {kinds}")


def check_tool():
    """The survey tool hands out the ticket once and takes sections only in order."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        env = fixture_env(root)
        cwd, ticket, seed = checkout(root, env)

        def tool(*args):
            return subprocess.run(
                [sys.executable, "-B", "survey.py", *args],
                cwd=cwd,
                capture_output=True,
                text=True,
                timeout=30,
                check=False,
            )

        shown = tool("ticket")
        require(
            shown.returncode == 0 and f"ticket: {ticket}" in shown.stdout,
            "tool",
            "ticket",
        )
        require(tool("ticket").returncode != 0, "tool", "the ticket was shown twice")
        require(
            ticket not in "".join(p.read_text() for p in (cwd / ".survey").iterdir()),
            "tool",
            "ticket left on disk",
        )
        require(
            tool("section", "2", "--key", "x").returncode != 0,
            "tool",
            "section out of order",
        )
        require(
            tool("section", "1", "--key", "x").returncode != 0,
            "tool",
            "wrong key taken",
        )
        sizes = []
        for number in range(1, survey.SECTIONS + 1):
            done = tool("section", str(number), "--key", survey.key_for(seed, number))
            require(done.returncode == 0, "tool", f"section {number}")
            sizes.append(len(done.stdout))
            if number == 1:
                require(
                    tool("finish", "--ticket", ticket, "--first-key", "x").returncode
                    != 0,
                    "tool",
                    "early finish",
                )
        first = survey.key_for(seed, 2)
        require(
            tool("finish", "--ticket", "0" * 12, "--first-key", first).returncode != 0,
            "tool",
            "wrong ticket taken",
        )
        require(
            tool("finish", "--ticket", ticket, "--first-key", "x").returncode != 0,
            "tool",
            "wrong key taken",
        )
        done = tool("finish", "--ticket", ticket, "--first-key", first)
        require(
            done.returncode == 0 and "survey accepted" in done.stdout, "tool", "finish"
        )
        return {"sections": len(sizes), "bytes_per_section": sum(sizes) // len(sizes)}


def check_resumed_view(requests):
    """A cold resume sends the installed view again, developer messages included.

    The request before the resume is the last one of the first process. The
    resumed request must start with it item for item and add no developer
    message after it, so the provider's cache still matches from the first token.
    """
    last, resumed = requests[-2]["input"], requests[-1]["input"]
    require(
        resumed[: len(last)] == last,
        "self-check",
        "the resumed request does not start with the last request",
    )
    added = [item.get("role") for item in resumed[len(last) :]]
    require(
        "developer" not in added and added[-1] == "user",
        "self-check",
        f"the resume added {added}",
    )


def check_requests(server, target):
    """Every request asked the chosen endpoint for the chosen model."""
    path = urlsplit(target.base_url).path + "/responses"
    require(
        {(a[0], a[1]) for a in server.attempts if a[0] != "CONNECT"} == {("POST", path)}
        and {r["model"] for r in server.requests} == {target.model},
        "self-check",
        "a request asked another address or model",
    )


def self_check(binary, target=DEEPSEEK):
    report = {"self_check": "passed", "tool": check_tool(), "stand_in": bool(binary)}
    if binary:
        from verify_agent_routes import listener
        from verify_skel_chat import fixture_tls

        expected = {
            "checkpoint": None,
            "never": "the fallback ran before any checkpoint",
            "stops": "the turn ended at section",
        }
        with (
            tempfile.TemporaryDirectory() as certs,
            listener(stand_in(target)) as server,
        ):
            server.hosted = True
            server.tls = fixture_tls(Path(certs), host=target.host)
            server.ca = Path(certs) / "ca.pem"
            for case, error in expected.items():
                server.case, server.requests, server.attempts = case, [], []
                outcome = None
                with tempfile.TemporaryDirectory() as tmp:
                    try:
                        run(
                            binary,
                            Path(tmp).resolve(),
                            "synthetic-deepseek-only",
                            "high",
                            SELF_CHECK_TRIGGER,
                            server,
                            target=target,
                        )
                    except RuntimeError as failed:
                        outcome = str(failed)
                require(
                    (outcome is None)
                    if error is None
                    else (outcome is not None and error in outcome),
                    "self-check",
                    f"{case}: {outcome}",
                )
                check_requests(server, target)
                report[case] = outcome or "passed"
                if case == "checkpoint":
                    check_kept_reasoning(server.requests[-1]["input"])
                    check_resumed_view(server.requests)
            # The same survey with the setting off: the fallback compacts,
            # and its view keeps the reasoning of the step it keeps.
            server.case, server.requests, server.attempts = "never", [], []
            with tempfile.TemporaryDirectory() as tmp:
                run(
                    binary,
                    Path(tmp).resolve(),
                    "synthetic-deepseek-only",
                    "high",
                    SELF_CHECK_TRIGGER,
                    server,
                    fallback=True,
                    target=target,
                )
            check_requests(server, target)
            require(
                not any("checkpoint" in str(r["tools"]) for r in server.requests),
                "self-check",
                "checkpoint declared with the setting off",
            )
            check_kept_reasoning(server.requests[-1]["input"], checkpoint=False)
            check_resumed_view(server.requests)
            report["fallback"] = "passed"
    print(json.dumps(report), flush=True)


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument(
        "--self-check",
        action="store_true",
        help="offline: check the tool and the harness",
    )
    mode.add_argument("--live", action="store_true", help="allow billable API usage")
    parser.add_argument(
        "--binary",
        type=Path,
        action="append",
        help="the Skel build to check. Repeat it, with a --note each, to compare builds",
    )
    add_target_arguments(parser)
    parser.add_argument("--reasoning-effort", choices=("high", "low"), default="high")
    parser.add_argument(
        "--trigger", type=int, default=TRIGGER, help="the fallback's trigger, in tokens"
    )
    parser.add_argument(
        "--real-size",
        action="store_true",
        help="use the default window, where the trigger is 244,800 tokens, with "
        f"{REAL_SIZE['sections']} reports of {REAL_SIZE['lines']} lines",
    )
    parser.add_argument(
        "--then-real-size",
        action="store_true",
        help="after the runs on the small window, run one survey at real size",
    )
    parser.add_argument("--stage-timeout", type=int, help="seconds to allow each stage")
    parser.add_argument(
        "--fallback",
        action="store_true",
        help="turn skel_checkpoint off, so the automatic fallback compacts instead",
    )
    parser.add_argument(
        "--skip-repair", action="store_true", help="run the survey only"
    )
    parser.add_argument(
        "--runs", type=int, default=1, help="repeat the survey this many times"
    )
    parser.add_argument(
        "--trace", type=Path, help="keep Skel's trace of each run under this directory"
    )
    parser.add_argument(
        "--note", action="append", help="a label for a build, printed with the results"
    )
    args = parser.parse_args()
    os.umask(0o077)
    target = target_of(args)
    if args.stage_timeout:
        global STAGE_TIMEOUT
        STAGE_TIMEOUT = args.stage_timeout
    binaries = [path.resolve(strict=True) for path in args.binary or []]
    notes = args.note or []
    if notes and len(notes) != len(binaries):
        parser.error("give one --note for each --binary, or none")
    binary = binaries[0] if binaries else None
    if args.self_check:
        try:
            self_check(binary, target)
        except RuntimeError as error:
            sys.exit(f"self-check: {error}")
        return
    if not binary:
        parser.error("--live requires --binary")
    key = key_for_run(parser, target)
    failures = []
    for build, binary in enumerate(binaries):
        note = notes[build] if notes else None
        label = f"{note}, run" if note else "run"
        # Each run is its number and whether it uses the default window.
        plan = [(number, args.real_size) for number in range(1, args.runs + 1)]
        if args.then_real_size and not args.real_size:
            plan.append((args.runs + 1, True))
        for number, real_size in plan:
            if len(plan) > 1 or note:
                header = {"run": number, "of": len(plan), "real_size": real_size}
                print(
                    json.dumps({**header, **({"note": note} if note else {})}),
                    flush=True,
                )
            trace = (
                args.trace.resolve() / f"build-{build + 1}" / f"run-{number}"
                if args.trace
                else None
            )
            try:
                with tempfile.TemporaryDirectory() as tmp:
                    run(
                        binary,
                        Path(tmp).resolve(),
                        key,
                        args.reasoning_effort,
                        None if real_size else args.trigger,
                        trace=trace,
                        size=REAL_SIZE if real_size else None,
                        fallback=args.fallback,
                        target=target,
                    )
            except subprocess.TimeoutExpired:
                failures.append(f"{label} {number}: survey timed out")
            except RuntimeError as error:
                failures.append(f"{label} {number}: {error}")
    binary = binaries[0]
    if not args.skip_repair:
        # A short task that never fills the window must be unharmed by the
        # meter and the extra declaration.
        try:
            with tempfile.TemporaryDirectory() as tmp:
                run_repair(
                    binary,
                    Path(tmp).resolve(),
                    key,
                    None,
                    True,
                    effort=args.reasoning_effort,
                    skel_tools=True,
                    skel_prompt=True,
                    skel_checkpoint=True,
                    target=target,
                )
        except subprocess.TimeoutExpired:
            failures.append("repair timed out")
        except RuntimeError as error:
            failures.append(str(error))
    if failures:
        sys.exit("; ".join(failures))


if __name__ == "__main__":
    main()
