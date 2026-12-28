"""Check DeepSeek Responses against a synthetic checkout. Live calls incur API usage.

--base-url, --model and --key-env point the same check at another hosted Responses API.
"""

import argparse
import getpass
import hashlib
import json
import os
import re
import secrets
import subprocess
import sys
import tempfile
import time
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from urllib.parse import urlsplit

from probe_agent_profile import fixture_env
from qualify_skel_device import calls_in, context, sha, temperature_value
from verify_skel import PROMPT, check_temperature, checkout, require, snapshot, verify

MODEL = "deepseek-flash"
ENDPOINT = "https://api.deepseek.com"
KEY_NAME = "HOSTED_RESPONSES_API_KEY"
# Documented for deepseek-flash on 18 December 2026, served then by
# DeepSeek-V4.1-Flash-1214. It counts input and output together. Skel's
# catalog entry keeps a 272,000-token default window, which is below this.
# `model_context_window` can raise it to this value.
WINDOW = 1_048_576


@dataclass(frozen=True)
class Target:
    """The Responses API that a run asks, and the variable that holds its key."""

    base_url: str = ENDPOINT
    model: str = MODEL
    key_name: str = KEY_NAME

    @property
    def host(self):
        return urlsplit(self.base_url).hostname

    @property
    def name(self):
        return "DeepSeek" if self.base_url == ENDPOINT else self.host

    @property
    def pinned(self):
        """Whether this is the model whose listing and window are known here."""
        return (self.base_url, self.model) == (ENDPOINT, MODEL)


DEEPSEEK = Target()


def base_url(text):
    """A hosted HTTPS base. The errors never repeat the value, which may hold a key."""
    try:
        url = urlsplit(text)
        plain = url.scheme == "https" and url.hostname and url.username is None
    except ValueError:
        plain = False
    if not plain or "?" in text or "#" in text:
        raise argparse.ArgumentTypeError(
            "expected https://host/path with no user, query or fragment"
        )
    return text.rstrip("/")


def key_variable(text):
    if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", text):
        raise argparse.ArgumentTypeError(
            "expected the name of an environment variable, never the key itself"
        )
    return text


def add_target_arguments(parser):
    parser.add_argument(
        "--base-url",
        type=base_url,
        default=ENDPOINT,
        help="the Responses API to ask, without /responses (default: %(default)s)",
    )
    parser.add_argument(
        "--model", default=MODEL, help="the model to ask for (default: %(default)s)"
    )
    parser.add_argument(
        "--key-env",
        type=key_variable,
        default=KEY_NAME,
        help="the environment variable that holds the key (default: %(default)s)",
    )


def target_of(args):
    return Target(args.base_url, args.model, args.key_env)


def listing(key, target=DEEPSEEK):
    """Return the provider's own entry for the model from GET /models, which is free.

    DeepSeek's API lists aliases only, so this pins what the alias reports, not
    the dated revision behind it. Another provider may list the model under
    another name or not at all, which gives None.
    """
    request = urllib.request.Request(
        target.base_url + "/models", headers={"Authorization": f"Bearer {key}"}
    )
    with urllib.request.urlopen(request, timeout=15) as response:
        models = json.load(response)["data"]
    if not target.pinned:
        names = ("id", "canonical_slug", "name", "context_window", "context_length")
        return next(
            (
                {k: m[k] for k in names if k in m}
                for m in models
                if target.model in (m.get("id"), m.get("canonical_slug"))
            ),
            None,
        )
    (entry,) = [m for m in models if m.get("id") == MODEL]
    return {
        k: entry.get(k)
        for k in ("id", "display_name", "context_window", "max_output_tokens", "effort")
    }


def key_for_run(parser, target):
    """Read the key, then print what the provider lists for the model.

    The key comes from the environment or a hidden prompt, and is never printed.
    """
    key = os.environ.get(target.key_name, "").strip()
    if not key and sys.stdin.isatty():
        key = getpass.getpass(f"{target.name} API key for this run (hidden): ").strip()
    if not key:
        parser.error(f"missing {target.key_name}, no request sent")
    try:
        model = listing(key, target)
    except Exception as error:  # Never echo the response, which may hold the key.
        sys.exit(f"model listing failed ({type(error).__name__}), no request sent")
    print(json.dumps({"model_listing": model}), flush=True)
    if target.pinned and model["context_window"] != WINDOW:
        sys.exit(
            f"DeepSeek now reports a {model['context_window']}-token window, not {WINDOW}"
        )
    return key


def print_responses(home, key, target):
    """Print the id and token counts of every response in the saved sessions.

    Called however a run ends, so that a failed one can be looked up at the
    provider too. Skel does not keep the `model` or `provider` field of a
    response, so only the provider's own record says what served it. A request
    that failed before it reported usage leaves no id.
    """
    names = {
        "input": "input_tokens",
        "cached_input": "cached_input_tokens",
        "output": "output_tokens",
        "reasoning": "reasoning_output_tokens",
    }
    responses = []
    for path in sorted((home / "sessions").rglob("*.jsonl")):
        for line in path.read_text().splitlines():
            try:
                record = json.loads(line)
            except json.JSONDecodeError:  # The last line of a killed process.
                continue
            if record["type"] == "token_usage_record":
                payload = record["payload"]
                usage = payload["usage"]
                responses.append(
                    {
                        "id": payload["response_id"],
                        **{name: usage.get(k) for name, k in names.items()},
                    }
                )
    line = json.dumps(
        {
            "requested_endpoint": target.base_url + "/responses",
            "requested_model": target.model,
            "served_model": "not recorded by Skel",
            "tokens": {n: sum(r[n] or 0 for r in responses) for n in names},
            "responses": responses,
        }
    )
    require(key not in line, "responses", "credential in a response id")
    print(line, flush=True)


# The meter that `skel_checkpoint` puts at the end of a step's last tool result.
METER = re.compile(
    r"context: ([\d,]+) of ([\d,]+) tokens \((\d+)%\)(?:\. Past \d+%: call checkpoint\.)?\Z"
)


def reading(text):
    """Tokens in use, trigger and percent from a tool result that ends with the meter."""
    match = METER.search(text)
    return match and tuple(int(group.replace(",", "")) for group in match.groups())


def meter_facts(records):
    """Where the meter appeared and what it read. Numbers only.

    A step is one run of calls and the results that follow. Its last result
    must end with the meter and no other result may.
    """
    steps = last = elsewhere = 0
    readings = []
    run = []

    def close():
        nonlocal steps, last, elsewhere
        if not run:
            return
        steps += 1
        found = reading(run[-1])
        if found:
            last += 1
            readings.append(found[2])
        elsewhere += sum(
            "\ncontext: " in text and bool(reading(text)) for text in run[:-1]
        )
        run.clear()

    calls = 0
    for record in records:
        if record["type"] != "response_item":
            continue
        payload = record["payload"]
        if payload["type"] in ("function_call_output", "custom_tool_call_output"):
            output = payload.get("output")
            run.append(output if isinstance(output, str) else json.dumps(output))
        else:
            close()
            calls += (
                payload["type"] == "function_call" and payload["name"] == "checkpoint"
            )
    close()
    return {
        "steps": steps,
        "steps_with_meter": last,
        "meters_on_other_results": elsewhere,
        "readings_percent": readings,
        "checkpoint_calls": calls,
    }


def profile(
    repair,
    temperature,
    cwd,
    effort,
    compact,
    skel_tools=False,
    skel_prompt=False,
    skel_checkpoint=False,
    target=DEEPSEEK,
):
    access = "write" if repair else "read"
    text = f"""model = {json.dumps(target.model)}
model_provider = "hosted_responses"
model_reasoning_effort = "{effort}"
default_permissions = "trial"
approval_policy = "never"
allow_login_shell = false
check_for_update_on_startup = false
[permissions.trial.filesystem]
{json.dumps(str(cwd.parent))} = "read"
":minimal" = "read"
":workspace_roots" = "{access}"

[model_providers.hosted_responses]
name = {json.dumps(target.name)}
base_url = {json.dumps(target.base_url)}
env_key = "{target.key_name}"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0
"""
    # The macOS /usr/bin/python3 shim requires developer tools. Give the
    # fixture access to the standalone interpreter used by the verifier.
    # It is from python.org, or from Homebrew with what it needs beside it.
    for place in ("/Library/Frameworks/Python.framework", "/opt/homebrew"):
        if repair and Path(place) in Path(sys.executable).resolve().parents:
            text = text.replace(
                "[permissions.trial.filesystem]",
                f'[permissions.trial.filesystem]\n"{place}" = "read"',
            )
    # So does its /usr/bin/git, which hands over to the one in there.
    tools = Path("/Library/Developer/CommandLineTools")
    if repair and sys.platform == "darwin" and tools.is_dir():
        text = text.replace(
            "[permissions.trial.filesystem]",
            f'[permissions.trial.filesystem]\n"{tools}" = "read"',
        )
    if compact:
        # Trigger post-turn summarization with a small window, without
        # filling a real provider's context or sending padding.
        text = (
            """model_context_window = 16384
model_auto_compact_token_limit = 12288
model_auto_compact_token_limit_scope = "total"
model_post_turn_compact_threshold_percent = 20
"""
            + text
        )
    if temperature is not None:
        text += f"\n[responses]\ntemperature = {temperature}\n"
    # Name every setting: hosted_responses turns them on when a profile is silent.
    text += "\n[features]\n" + "".join(
        f"{name} = {str(on).lower()}\n"
        for name, on in (
            ("skel_tools", skel_tools),
            ("skel_prompt", skel_prompt),
            ("skel_checkpoint", skel_checkpoint),
        )
    )
    return text


def usage_sequence(records):
    """Each response's reported input, cached input and total tokens, in
    order, with "compacted" where a checkpoint was installed. The usage just
    before a checkpoint is its summary request's. Numbers only."""
    sequence = []
    for r in records:
        if r["type"] == "compacted":
            sequence.append("compacted")
        elif (
            r["type"] == "event_msg"
            and r["payload"].get("type") == "token_count"
            and r["payload"].get("info")
        ):
            usage = r["payload"]["info"]["last_token_usage"]
            sequence.append(
                [
                    usage.get(k)
                    for k in ("input_tokens", "cached_input_tokens", "total_tokens")
                ]
            )
    return sequence


def check_checkpoint(records, ticket, count=None):
    checkpoints = [r["payload"] for r in records if r["type"] == "compacted"]
    require(
        len(checkpoints) == count if count else checkpoints,
        "compaction",
        f"{len(checkpoints)} checkpoints",
    )
    checkpoint = checkpoints[-1]
    items = checkpoint["replacement_history"]
    metadata = checkpoint["replacement_history_metadata"]
    journal = [
        r["metadata"]["tool_journal"]
        for r in records
        if "tool_journal" in r.get("metadata", {})
    ]
    require(journal and journal[-1]["outcome"], "compaction", "missing tool result")
    group = journal[-2 * journal[-1]["count"] :]
    kept = [m["tool_journal"] for m in metadata if "tool_journal" in m]
    require(
        kept == group
        and len(kept) == 2 * journal[-1]["count"]
        and any(ticket in str(i) and i.get("role") == "user" for i in items)
        and checkpoint["message"].strip(),
        "compaction",
        "missing ticket, summary or latest tool group",
    )


def run(binary, root, key, *case, target=DEEPSEEK, **settings):
    try:
        probe_or_repair(binary, root, key, *case, target=target, **settings)
    finally:
        print_responses(root / "home", key, target)


def probe_or_repair(
    binary,
    root,
    key,
    temperature,
    repair,
    *,
    target,
    effort="high",
    compact=False,
    fixture=None,
    skel_tools=False,
    skel_prompt=False,
    skel_checkpoint=False,
):
    env = fixture_env(root)
    env["PATH"] = f"{Path(sys.executable).resolve().parent}:/usr/bin:/bin"
    cwd = checkout(root, env)
    before = snapshot(cwd.parent)
    verify(cwd, before, False)
    home = root / "home"
    for name in ("NO_PROXY", "HTTP_PROXY", "HTTPS_PROXY"):
        env.pop(name)
    if fixture is not None:
        env.update(
            HTTPS_PROXY=f"http://127.0.0.1:{fixture.server_port}",
            CODEX_CA_CERTIFICATE=str(fixture.ca),
        )
    env[target.key_name] = key
    settings = profile(
        repair,
        temperature,
        cwd,
        effort,
        compact,
        skel_tools,
        skel_prompt,
        skel_checkpoint,
        target,
    )
    (home / "trial.config.toml").write_text(settings)
    (home / "config.toml").write_text("")
    report = {
        "live": fixture is None,
        "endpoint": target.base_url + "/responses",
        "model": target.model,
        "auth": "api_key",
        "transport": "HTTPS SSE",
        "reasoning_effort": effort,
        "require_compaction": compact,
        "skel_tools": skel_tools,
        "skel_prompt": skel_prompt,
        **({"skel_checkpoint": True} if skel_checkpoint else {}),
        "temperature": temperature,
        "build_sha256": sha(binary),
        "profile_sha256": hashlib.sha256(settings.encode()).hexdigest(),
    }
    print(json.dumps(report), flush=True)
    ticket = secrets.token_hex(6)
    prompt = f"Reply with only {ticket}. Do not use tools."
    stages = [("probe", prompt)]
    if repair:
        stages = [
            (
                "repair",
                f"{PROMPT} Use python3 -B test_counter.py for the test. Remember the ticket {ticket} for later.",
            ),
            ("resume", "Return only the original ticket. Do not use tools."),
        ]
    thread = None
    prior_calls = []
    for stage, prompt in stages:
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
            timeout=180,
            check=False,
        )
        elapsed = round(time.monotonic() - start, 2)
        output = result.stdout + result.stderr
        require(key not in output, stage, "credential in CLI output")
        events = [json.loads(line) for line in result.stdout.splitlines()]
        if result.returncode or not events or events[-1]["type"] != "turn.completed":
            # Never echo provider responses, credentials or model-generated text.
            diagnostic = result.stderr + " ".join(
                e["data"].get("message", "")
                for e in events
                if e["type"] == "turn.failed"
            )
            reason = next(
                (
                    word
                    for word in (
                        "context window",
                        "401",
                        "402",
                        "403",
                        "429",
                        "temperature",
                        "timeout",
                        "400",
                    )
                    if word in diagnostic.lower()
                ),
                "unclassified",
            )
            raise RuntimeError(f"{stage} failed (exit {result.returncode}, {reason})")
        require(events[0]["type"] == "thread.started", stage, "missing startup event")
        started = events[0]["data"]
        check_temperature([started], temperature, stage)
        current = started["thread_id"]
        require(not thread or thread == current, stage, "thread changed")
        thread = current
        (path,) = (home / "sessions").rglob("*.jsonl")
        history = path.read_text()
        require(key not in history, stage, "credential in history")
        records = [json.loads(line) for line in history.splitlines()]
        route = records[0]["payload"]["route"]
        instructions = (records[0]["payload"].get("base_instructions") or {}).get(
            "text", ""
        )
        require(
            instructions.startswith("You are Skel,") == skel_prompt,
            stage,
            "unexpected base instructions",
        )
        require(
            route["base_url"] == target.base_url
            and route["provider"] == "hosted_responses"
            and route["model"] == target.model
            and route["wire_api"] == "responses"
            and route["credential_source"] == f"env:{target.key_name}",
            stage,
            "unexpected route",
        )
        calls = calls_in(records)
        verify(cwd, before, repair)
        meter = meter_facts(records)
        # The meter is on the last result of every step, once, and nowhere
        # with the setting off.
        require(
            meter["steps_with_meter"] == (meter["steps"] if skel_checkpoint else 0)
            and not meter["meters_on_other_results"],
            stage,
            f"meter on {meter['steps_with_meter']} of {meter['steps']} steps",
        )
        if compact:
            # The fixture crosses the threshold in both stages. A live run may not.
            expected = {"repair": 1}.get(stage, 2) if fixture else None
            check_checkpoint(records, ticket, expected)
            # The final record counts this turn's compactions only.
            compactions = events[-1]["data"]["counters"]["compactions"]
            require(
                not fixture or compactions == 1,
                stage,
                f"{compactions} compactions counted",
            )
        if stage == "repair":
            require(calls, stage, "missing repair tools")
            require(
                any(
                    e["type"] == "command.finished"
                    and e["data"]["exit_code"] == 0
                    and e["data"]["call_id"]
                    in {
                        start["data"]["call_id"]
                        for start in events
                        if start["type"] == "command.started"
                        and "python3 -B test_counter.py" in start["data"]["command"][-1]
                    }
                    for e in events
                ),
                stage,
                "no successful model test command",
            )
            prior_calls = calls
        else:
            require(calls == prior_calls, stage, "unexpected tool call")
            messages = [e["data"]["text"] for e in events if e["type"] == "message"]
            require(
                messages and messages[-1].strip() == ticket, stage, "ticket mismatch"
            )
        tools = {"read", "apply_patch", "exec_command", "write_stdin", "wait_command"}
        print(
            json.dumps(
                {
                    "stage": stage,
                    "passed": True,
                    "elapsed_s": elapsed,
                    "cumulative_tools": [
                        c["name"] if c["name"] in tools else "other" for c in calls
                    ],
                    # The declared tool arrives as a custom call, the shell form
                    # as an exec_command whose command starts with apply_patch.
                    "patch_forms": {
                        "declared": sum(
                            c["type"] == "custom_tool_call"
                            and c["name"] == "apply_patch"
                            for c in calls
                        ),
                        "shell": sum(
                            c["name"] == "exec_command"
                            and "apply_patch" in c.get("arguments", "")
                            for c in calls
                        ),
                    },
                    "counters": events[-1]["data"].get("counters"),
                    "instructions_bytes": len(instructions.encode()),
                    "context_window": next(
                        (
                            r["payload"]["info"].get("model_context_window")
                            for r in reversed(records)
                            if r["type"] == "event_msg"
                            and r["payload"].get("type") == "token_count"
                            and r["payload"].get("info")
                        ),
                        None,
                    ),
                    **context(records),
                    "usage_sequence": usage_sequence(records),
                    **({"meter": meter} if skel_checkpoint else {}),
                }
            ),
            flush=True,
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    add_target_arguments(parser)
    parser.add_argument("--temperature", type=temperature_value)
    parser.add_argument(
        "--reasoning-effort",
        choices=("high", "low", "none"),
        default="high",
        help="use none for temperature control (DeepSeek ignores it while thinking)",
    )
    parser.add_argument(
        "--compact",
        action="store_true",
        help="require a post-repair checkpoint before cold resume (extra API usage)",
    )
    parser.add_argument(
        "--repair",
        action="store_true",
        help="verify a repair and cold resume instead of a read-only probe",
    )
    parser.add_argument(
        "--live",
        action="store_true",
        required=True,
        help="allow billable API usage",
    )
    parser.add_argument(
        "--skel-tools",
        action="store_true",
        help="turn on skel_tools: line cuts, wait_command, argument errors, new read",
    )
    parser.add_argument(
        "--skel-prompt",
        action="store_true",
        help="turn on skel_prompt, Skel's one short prompt",
    )
    parser.add_argument(
        "--skel-checkpoint",
        action="store_true",
        help="turn on skel_checkpoint: the checkpoint tool and the context meter",
    )
    parser.add_argument(
        "--suite",
        action="store_true",
        help="probe default and zero, then verify repair and cold resume at zero",
    )
    args = parser.parse_args()
    if args.compact and not args.repair:
        parser.error("--compact requires --repair")
    if args.suite and (args.repair or args.temperature is not None):
        parser.error("--suite specifies its own cases and temperatures")
    binary = args.binary.resolve(strict=True)
    os.umask(0o077)
    target = target_of(args)
    key = key_for_run(parser, target)
    try:
        cases = (
            [(None, False), (0.0, False), (0.0, True)]
            if args.suite
            else [(args.temperature, args.repair)]
        )
        for temperature, repair in cases:
            with tempfile.TemporaryDirectory() as tmp:
                run(
                    binary,
                    Path(tmp).resolve(),
                    key,
                    temperature,
                    repair,
                    effort=args.reasoning_effort,
                    compact=args.compact,
                    skel_tools=args.skel_tools,
                    skel_prompt=args.skel_prompt,
                    skel_checkpoint=args.skel_checkpoint,
                    target=target,
                )
    except subprocess.TimeoutExpired:
        sys.exit("trial timed out")
    except RuntimeError as error:
        sys.exit(str(error))
