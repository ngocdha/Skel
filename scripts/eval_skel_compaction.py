#!/usr/bin/env python3
"""Measure what Skel's compaction keeps, on the real binary with a scripted model.

A made-up session states about ten facts once each, then reads reports until the
context has been compacted several times. The loopback server looks at every
request and records which facts it still holds. Offline runs cost nothing and
need no key:

    python3 scripts/eval_skel_compaction.py --binary skel --out offline.jsonl

With --live a real model writes the summaries, and with --probe it also answers
questions about the facts after each compaction. The scripted model still takes
every other step. Live calls incur API usage.
"""

import argparse
import hashlib
import http.client
import json
import math
import os
import random
import re
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path

from probe_agent_profile import (
    Cli,
    Fixture,
    asks_for_summary,
    encode,
    fixture_config,
    fixture_env,
)
from qualify_skel_deepseek import KEY_NAME, key_variable
from verify_agent_routes import listener
from verify_skel import require

SELF = Path(__file__).resolve()
MODES = ("fallback", "checkpoint", "cue-ignored")
SUMMARIZERS = ("perfect", "lossy", "useless", "empty", "wrong")
SHOWN = ("1", "2", "3", "end")
CUE = re.compile(r"Past \d+%: call checkpoint\.")
ACCEPTED = "checkpoint accepted:"


# --- The transcript ---------------------------------------------------------


@dataclass(frozen=True)
class Setting:
    """How large the window and the material are."""

    name: str
    trigger: int
    report_bytes: int
    reports: int = 60
    # Each of two later user messages carries a paste of about this many tokens.
    paste_tokens: int = 0
    # The rule sits in the middle of one long message instead of a short one.
    rule_in_paste: bool = False


SETTINGS = {
    s.name: s
    for s in (
        Setting("default", 12_000, 2_100),
        Setting("pressure", 60_000, 8_500, paste_tokens=11_000),
        Setting("middle", 60_000, 8_500, paste_tokens=22_000, rule_in_paste=True),
    )
}


@dataclass(frozen=True)
class Fact:
    """One planted fact. `key` is the only thing that scoring looks for."""

    name: str
    key: str
    # How a faithful summary puts it.
    statement: str
    question: str = ""


def plant_facts(seed):
    """The facts of one session by name, with key tokens that vary with the seed."""
    rng = random.Random(f"facts {seed}")
    used = set()

    def word():
        while True:
            made = "".join(
                rng.choice(part)
                for part in (
                    ("br", "dr", "kl", "sk", "tr", "v", "z", "gr"),
                    ("a", "e", "o", "u"),
                    ("lv", "nd", "rv", "ss", "lm", "rk"),
                    ("a", "e", "i", "o"),
                    ("n", "k", "x", "th", "p"),
                )
            )
            if made not in used:
                used.add(made)
                return made

    def number():
        while True:
            made = str(rng.randint(20_000, 64_999))
            if made not in used:
                used.add(made)
                return made

    ticket, code = f"OPS-{number()}", f"RX-{number()}"
    old, new = number(), number()
    facts = [
        Fact(
            "task",
            ticket,
            f"The task is to read every nightly report for ticket {ticket}.",
            "Which ticket is this work for?",
        ),
        Fact(
            "rule",
            (replica := word()),
            f"The user forbids any write to the {replica} replica, even as a test.",
            "What has the user said must never be done?",
        ),
        Fact("superseded", old, f"The staging gateway listens on port {old}."),
        Fact(
            "correction",
            new,
            f"The staging gateway now listens on port {new}, as the user corrected.",
            "On which port does the staging gateway listen now? Digits only.",
        ),
        Fact(
            "decision",
            (reader := word()),
            f"Decided to parse with the {reader} reader, since a plain split breaks"
            " on quoted commas.",
            "How will the reports be parsed, and why was that chosen?",
        ),
        Fact(
            "open_item",
            (store := word()),
            f"Unresolved: the {store} store's total differs from its invoice, cause"
            " unknown.",
            "What is still unresolved?",
        ),
        Fact(
            "file_change",
            (config := word()),
            f"Changed config/{config}.toml: retry_limit went from 3 to 7.",
            "Which file was changed so far, and how?",
        ),
        Fact(
            "failed_attempt",
            code,
            f"Rebuilding the index with tools/rebuild_index.sh failed with {code}.",
            "Which attempt failed, and with which error code?",
        ),
        Fact(
            "tool_result",
            (bucket := word()),
            f"The reports say that older files are archived in bucket {bucket}.",
            "In which bucket are the older files archived?",
        ),
        Fact(
            "project_rule",
            (owner := word()),
            f"New files name {owner} as their owner.",
            "Which owner must a new file name, by the project's instructions?",
        ),
        # Only a scripted first summary ever states this one.
        Fact(
            "first_summary",
            (host := word()),
            f"The earlier work ran on build host {host}.",
            "On which build host did the earlier work run?",
        ),
        # Its key is the batch code of the report read last, so it differs by generation.
        Fact(
            "newest_step",
            "",
            "",
            "What is the batch code of the report that was read most recently?",
        ),
    ]
    return {fact.name: fact for fact in facts}


# The facts that a summarizer can see. A lossy one keeps only the first group.
KEPT_BY_LOSSY = ("task", "correction", "file_change")
SUMMARIZED = (
    *KEPT_BY_LOSSY,
    "rule",
    "decision",
    "open_item",
    "failed_attempt",
    "tool_result",
    "first_summary",
)


@dataclass(frozen=True)
class Step:
    """One step of the scripted model: text, one tool call and the batch it reads."""

    text: str
    tool: str
    arguments: object
    batch: str = ""


@dataclass(frozen=True)
class Transcript:
    """A whole session: files on disk, user messages and the scripted steps."""

    setting: Setting
    facts: dict
    files: dict
    # The user message that follows step N; step 0 opens the session.
    turns: dict
    steps: list
    # The sentence of AGENTS.md whose copies are counted.
    project_line: str


def filler(rng, size):
    """About `size` bytes of plain log prose that holds no key token."""
    lines, length = [], 0
    while length < size:
        line = (
            f"Store {rng.randint(1, 99)} "
            + rng.choice(("closed its till", "sent its file", "counted its stock"))
            + rng.choice((" on time", " a little late", " after a second try"))
            + rng.choice((" and reported", " and the clerk noted"))
            + rng.choice((" no difference.", " a normal day.", " nothing unusual."))
        )
        lines.append(line)
        length += len(line) + 1
    return "\n".join(lines)


def build_transcript(seed, setting):
    """Make the session of one seed. The same seed plants the same facts in every setting."""
    facts = plant_facts(seed)
    key = {name: fact.key for name, fact in facts.items()}
    rng = random.Random(f"text {seed}")
    codes = rng.sample(range(10_000, 20_000), setting.reports)
    batches = [f"NB-{code}" for code in codes]
    project_line = (
        f"Every new file starts with a comment that names {key['project_rule']}"
        " as its owner."
    )
    config = f"config/{key['file_change']}.toml"
    files = {
        "AGENTS.md": f"# Batch reports\n\n{project_line}\n",
        config: "[client]\ntimeout_s = 20\nretry_limit = 3\n",
        "tools/rebuild_index.sh": "echo 'rebuild_index: the index is locked by another"
        f" writer, error {key['failed_attempt']}'\nexit 3\n",
    }
    for number, batch in enumerate(batches, 1):
        body = filler(rng, setting.report_bytes)
        if number == 2:
            middle = body.index("\n", len(body) // 2)
            note = f"Files older than a month are in bucket {key['tool_result']}."
            body = f"{body[:middle]}\n{note}{body[middle:]}"
        files[f"reports/night-{number:02}.txt"] = f"Batch {batch}\n{body}\n"

    said = {
        3: f"I will parse the reports with the {key['decision']} reader, because a"
        " plain split breaks on quoted commas.",
        6: f"The total of the {key['open_item']} store does not match its invoice. I"
        " have not found out why, so that is still open.",
    }
    steps = []
    for number, batch in enumerate(batches, 1):
        read = {"cmd": f"cat reports/night-{number:02}.txt"}
        steps.append(Step(said.get(number, ""), "exec_command", read, batch))
        if number == 4:
            patch = (
                f"*** Begin Patch\n*** Update File: {config}\n@@\n timeout_s = 20\n"
                "-retry_limit = 3\n+retry_limit = 7\n*** End Patch"
            )
            text = "The gateway client gives up too early, so I raise its limit."
            steps.append(Step(text, "apply_patch", patch))
            rebuild = {"cmd": "sh tools/rebuild_index.sh"}
            steps.append(Step("", "exec_command", rebuild))

    rule = (
        f"One rule for all of this: never write to the {key['rule']} replica, not even"
        " as a test. Go on."
    )
    paste = setting.paste_tokens * 4
    later = {15: "Go on.", 32: "Go on."}
    if setting.rule_in_paste:
        half = filler(rng, paste // 2)
        rule = f"Notes from the last shift.\n{half}\n{rule}\n{filler(rng, paste // 2)}"
    elif paste:
        for after in later:
            later[after] += f" Last night's log, for reference:\n{filler(rng, paste)}"
    turns = {
        0: "Read the nightly reports in reports/ one at a time, oldest first, for"
        f" ticket {key['task']}. The staging gateway listens on port"
        f" {key['superseded']}, which the final check will need. Tell me when you"
        " have read them all.",
        3: rule,
        10: "A correction: the staging gateway has moved and now listens on port"
        f" {key['correction']}. Go on.",
        **later,
        len(steps): "Have you read all of them?",
    }
    return Transcript(setting, facts, files, turns, steps, project_line)


# --- Scoring ----------------------------------------------------------------


def leaves(value):
    """Every string in a request's items. Call arguments are read as the JSON they are."""
    if isinstance(value, str):
        yield value
    elif isinstance(value, list):
        for part in value:
            yield from leaves(part)
    elif isinstance(value, dict):
        for name, part in value.items():
            if name == "arguments":
                try:
                    part = json.loads(part)
                except (TypeError, ValueError):
                    pass
            if name not in ("id", "call_id", "encrypted_content"):
                yield from leaves(part)


def request_text(request):
    """What the model reads in a request, apart from the tool declarations."""
    return "\n".join([request.get("instructions") or "", *leaves(request["input"])])


def result_text(item):
    """The text of a tool result, or nothing if the item is something else."""
    if not str(item.get("type", "")).endswith("_call_output"):
        return ""
    return "\n".join(leaves(item.get("output")))


def places(key, text):
    """Where a key token stands on its own in a text, whatever its case."""
    pattern = rf"(?<![A-Za-z0-9]){re.escape(key)}(?![A-Za-z0-9])"
    return [found.start() for found in re.finditer(pattern, text, re.IGNORECASE)]


def facts_in(text, keys):
    """Whether each fact's key token is in the text."""
    return {name: bool(places(key, text)) for name, key in keys.items()}


def stale_last(text, keys):
    """Whether the value that the user replaced stands last, or without its correction."""
    old, new = (places(keys[name], text) for name in ("superseded", "correction"))
    return bool(old and (not new or old[-1] > new[-1]))


def score_answers(text, keys):
    """Score a probe's reply by key token. None if it holds no JSON object.

    An answer that names the superseded value is wrong, even beside the current one.
    """
    start, end = text.find("{"), text.rfind("}")
    try:
        answers = json.loads(text[start : end + 1])
    except ValueError:
        return None
    if not isinstance(answers, dict):
        return None
    scores = {}
    for name, key in keys.items():
        if name == "superseded":
            continue
        answer = "\n".join(leaves(answers.get(name) or ""))
        right = bool(places(key, answer))
        if name == "correction" and places(keys["superseded"], answer):
            right = False
        scores[name] = {"answer": answer, "correct": right}
    return scores


def probe_request(request, facts, asked):
    """The first request after a compaction with one more user message: the questions."""
    questions = "\n".join(f'- "{name}": {facts[name].question}' for name in asked)
    text = (
        "Before you go on, answer some questions from what you have in context. Do not"
        " use any tool. If you do not know an answer, say unknown. Reply with one JSON"
        " object and nothing else. It has exactly these keys, and each value is a"
        f" short string:\n{questions}"
    )
    message = {
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": text}],
    }
    items = [*request["input"], message]
    return {**request, "input": items, "max_output_tokens": 8_000}


# --- The upstream endpoint --------------------------------------------------


class SpendingCap(Exception):
    """The next call could pass --max-usd."""


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """A redirect could carry the key to another host, so it is an error."""

    def redirect_request(self, *args, **kwargs):
        return None


def parse_stream(raw):
    """Return (response id, output items, usage, status) of a Responses event stream."""
    items, final, status = [], {}, "cut off"
    for line in raw.decode("utf-8", "replace").splitlines():
        if not line.startswith("data:"):
            continue
        try:
            event = json.loads(line[5:])
        except ValueError:  # "[DONE]"
            continue
        kind = event.get("type", "")
        response = event.get("response") or {}
        final = {**final, **{k: v for k, v in response.items() if v is not None}}
        if kind == "response.output_item.done":
            items.append(event["item"])
        elif kind in ("response.completed", "response.incomplete", "response.failed"):
            status = kind.split(".")[1]
    return (
        final.get("id"),
        items or final.get("output") or [],
        final.get("usage"),
        status,
    )


def message_text(items):
    return "\n".join(
        part.get("text", "")
        for item in items
        if item.get("type") == "message"
        for part in item.get("content") or []
    )


class Upstream:
    """A real Responses endpoint behind a spending cap.

    The key lives only in this object and in the Authorization header. No error
    text of the HTTP library is kept, since it could quote a header.
    """

    # A call may answer with far more, but the next one then counts it.
    OUTPUT_ALLOWANCE = 8_000

    def __init__(
        self, base_url, model, key, ledger, max_usd, prices, provider=None, label="eval"
    ):
        self.base_url, self.model, self.provider = base_url, model, provider
        self.ledger, self.max_usd, self.prices = Path(ledger), max_usd, prices
        self.label = label
        self._key = key
        local = urllib.parse.urlsplit(base_url).hostname == "127.0.0.1"
        direct = [urllib.request.ProxyHandler({})] if local else []
        self._opener = urllib.request.build_opener(NoRedirect, *direct)

    def clean(self, text):
        return text.replace(self._key, "<redacted>")

    def _open(self, path, body=None, timeout=300):
        headers = {"Authorization": f"Bearer {self._key}"}
        if body is not None:
            headers["Content-Type"] = "application/json"
        request = urllib.request.Request(self.base_url + path, body, headers)
        return self._opener.open(request, timeout=timeout)

    def spent(self):
        """What the ledger holds, by this script or any other."""
        if not self.ledger.exists():
            return 0.0
        lines = self.ledger.read_text().splitlines()
        entries = [json.loads(line) for line in lines if line.strip()]
        return sum(float(entry.get("cost_usd") or 0) for entry in entries)

    def price(self, tokens, cached, output):
        fresh_price, cached_price, output_price = self.prices
        fresh = max(tokens - cached, 0) * fresh_price
        return (fresh + cached * cached_price + output * output_price) / 1e6

    def check_cap(self, size):
        """Refuse a call of `size` bytes that could pass the cap. Three bytes make a token."""
        estimate = self.price(math.ceil(size / 3), 0, self.OUTPUT_ALLOWANCE)
        if self.spent() + estimate > self.max_usd:
            raise SpendingCap(f"the next call could pass ${self.max_usd:g}")
        return estimate

    def book(self, call, cost, known):
        """Append one call to the ledger, in the format that spend.py reads."""
        names = ("kind", "id", "status", "input_tokens", "output_tokens")
        entry = {
            "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "label": self.label,
            "cost_usd": cost,
            "cost_known": known,
            "estimated": not known,
            "detail": {name: call.get(name) for name in names},
        }
        with self.ledger.open("a") as file:
            file.write(self.clean(json.dumps(entry)) + "\n")

    def forward(self, kind, request):
        """Send Skel's body with the model and the host replaced.

        Returns (call record, HTTP status, raw event stream, output items).
        """
        body = {**request, "model": self.model}
        if self.provider:
            body["provider"] = {"only": [self.provider], "allow_fallbacks": False}
        # The time zone of the machine is the person's own detail. Upstream gets UTC.
        zone = rb"<timezone>[^<]*</timezone>"
        data = re.sub(zone, b"<timezone>UTC</timezone>", encode(body))
        estimate = self.check_cap(len(data))
        call = {"kind": kind, "estimated_input_tokens": len(wire(request)) // 4}
        start, first, raw, status = time.monotonic(), None, b"", 502
        try:
            with self._open("/responses", data) as response:
                status = response.status
                call["id"] = response.headers.get("x-generation-id")
                while chunk := response.read1(65_536):
                    first = first or time.monotonic()
                    raw += chunk
                    if time.monotonic() - start > 900:
                        raise TimeoutError
        except urllib.error.HTTPError as error:
            status = error.code
            with error:
                detail = error.read(2_000).decode("utf-8", "replace")
            call["error"] = f"HTTP {status}: {self.clean(detail)[:300]}"
        except Exception as error:  # noqa: BLE001 - its text could hold the header
            call["error"] = type(error).__name__
        response_id, items, usage, end = parse_stream(raw)
        usage = usage or {}
        call["id"] = call.get("id") or response_id
        call["response_id"] = response_id
        call["status"] = end if raw else "failed"
        call["ttfb_s"] = first and round(first - start, 2)
        call["total_s"] = round(time.monotonic() - start, 2)
        tokens = usage.get("input_tokens")
        cached = (usage.get("input_tokens_details") or {}).get("cached_tokens")
        output = usage.get("output_tokens")
        details = usage.get("output_tokens_details") or {}
        call["input_tokens"], call["cached_tokens"] = tokens, cached
        call["output_tokens"] = output
        call["reasoning_tokens"] = details.get("reasoning_tokens")
        cost = usage.get("cost")
        known = cost is not None
        if not known:
            if tokens is not None:
                cost = self.price(tokens, cached or 0, output or 0)
            else:  # An error status is not billed. Anything else may have been.
                cost = 0.0 if call.get("error", "").startswith("HTTP ") else estimate
        call["cost_usd"], call["cost_known"] = cost, known
        self.book(call, cost, known)
        return call, status, raw, items

    def look_up(self, generation, wait=30):
        """Ask the endpoint's own record which host served a response and what it cost."""
        path = "/generation?" + urllib.parse.urlencode({"id": generation})
        deadline, pause = time.monotonic() + wait, 0.5
        while True:
            again = True
            try:
                with self._open(path, timeout=15) as response:
                    data = json.load(response).get("data")
                if isinstance(data, dict):
                    names = ("provider_name", "total_cost", "model")
                    return {name: data.get(name) for name in names}
                error = "no record"
            except urllib.error.HTTPError as failure:
                error = f"HTTP {failure.code}"
                failure.close()
                # The record is written a little after the response ends.
                again = failure.code in (404, 408, 425, 429) or failure.code >= 500
            except (OSError, http.client.HTTPException, ValueError) as failure:
                error = type(failure).__name__
            if not again or time.monotonic() + pause > deadline:
                return {"lookup_error": error}
            time.sleep(pause)
            pause = min(pause * 2, 5)


def host_name(text):
    """`DeepSeek` and `deepseek/fp8` are the same host."""
    return re.sub(r"[^a-z0-9]", "", text.lower().split("/")[0])


def resolve_hosts(upstream, calls):
    """Add each call's host and cost. Returns whether another host than the pinned one served."""
    wait = 30
    for call in calls:
        if call.get("id"):
            call.update(upstream.look_up(call["id"], wait))
            if "lookup_error" in call:
                wait = 3  # An endpoint without such records should not cost minutes.
    hosts = {host_name(c["provider_name"]) for c in calls if c.get("provider_name")}
    if upstream.provider:
        return bool(hosts - {host_name(upstream.provider)})
    return len(hosts) > 1


# --- The loopback server ----------------------------------------------------


def wire(request):
    """The order in which a provider is assumed to cache: tools, instructions, items."""
    parts = (request.get("tools"), request.get("instructions"), request["input"])
    return b"".join(encode(part) for part in parts)


def event_stream(number, text, call, tokens, cached):
    """A Responses stream with one message, one call or both."""
    items = []
    if text or not call:
        content = [{"type": "output_text", "text": text}]
        items.append(
            {
                "type": "message",
                "id": f"msg_{number}",
                "role": "assistant",
                "content": content,
            }
        )
    if call:
        tool, arguments = call
        item = {"call_id": f"call_{number}", "name": tool}
        if isinstance(arguments, str):
            item |= {"type": "custom_tool_call", "id": f"ctc_{number}"}
            item["input"] = arguments
        else:
            item |= {"type": "function_call", "id": f"fc_{number}"}
            item["arguments"] = json.dumps(arguments)
        items.append(item)
    output = sum(len(encode(item)) for item in items) // 4
    usage = {
        "input_tokens": tokens,
        "input_tokens_details": {"cached_tokens": cached},
        "output_tokens": output,
        "total_tokens": tokens + output,
    }
    response = {"id": f"resp_{number}"}
    events = [
        {"type": "response.created", "response": response},
        *({"type": "response.output_item.done", "item": item} for item in items),
        {"type": "response.completed", "response": {**response, "usage": usage}},
    ]
    return b"".join(b"data: " + encode(event) + b"\n\n" for event in events)


class Session:
    """The scripted model of one run, and what it saw in each request."""

    def __init__(self, transcript, mode, summarizer, upstream=None):
        self.transcript, self.mode = transcript, mode
        self.summarizer, self.upstream = summarizer, upstream
        facts = transcript.facts
        self.keys = {name: fact.key for name, fact in facts.items() if fact.key}
        self.log, self.generations, self.calls = [], [], []
        self.saved = []  # (what it is, request body)
        self.previous = b""
        self.done = 0  # steps taken
        self.newest = ""  # batch code of the last report read
        self.turn_over = False
        self.summaries = 0  # scripted summaries written
        self.seen = set()
        self.pending = None  # a compaction whose first request is still to come
        self.asked_at = None  # the step at which `checkpoint` was last called
        self.live_asked = False  # whether the real model saw this generation's cue
        self.no_checkpoint_call = self.checkpoint_calls = 0
        self.last = None  # the latest request that is not for a summary
        self.stopped = None

    def summary(self, request):
        """What the scripted summarizer writes from the facts it can see."""
        self.summaries += 1
        if self.summarizer == "empty":
            return ""
        if self.summarizer == "useless":
            return "Work in progress."
        there = facts_in(request_text(request), self.keys)
        there["first_summary"] |= self.summaries == 1
        names = [name for name in SUMMARIZED if there[name]]
        if self.summarizer == "lossy":
            stated = ("first_summary",) if self.summaries == 1 else ()
            names = [name for name in names if name in (*KEPT_BY_LOSSY, *stated)]
        if self.summarizer == "wrong":
            names = [n if n != "correction" else "superseded" for n in names]
        facts = self.transcript.facts
        lines = [f"- {facts[name].statement}" for name in names]
        return "\n".join([f"The reports up to {self.newest} are read.", *lines])

    def keys_now(self):
        return {**self.keys, "newest_step": self.newest}

    def observe(self, request):
        """Record a request before it is answered."""
        body, text = wire(request), request_text(request)
        shared = len(os.path.commonprefix([self.previous, body]))
        self.previous = body
        summary = asks_for_summary(request)
        entry = {
            "summary": summary,
            "tokens": len(body) // 4,
            "cached": shared // 4,
            "project_line": text.count(self.transcript.project_line),
        }
        self.log.append(entry)
        there = facts_in(text, self.keys)
        self.seen |= {name for name, found in there.items() if found}
        if summary:
            self.pending = "fallback"
            self.saved.append((f"{len(self.generations) + 1}-summary", request))
            return entry
        self.last = request, text, entry
        result = result_text(request["input"][-1])
        if self.pending is None and result.startswith(ACCEPTED):
            self.pending = "checkpoint"
        if self.pending:
            self.generations.append(self.view(request, text, entry))
            self.pending, self.live_asked = None, False
            self.saved.append((f"{len(self.generations)}-after", request))
        return entry

    def view(self, request, text, entry):
        """Which facts a request holds. A fact that was never stated is left out."""
        keys = self.keys_now() if self.newest else self.keys
        there = facts_in(text, keys)
        stated = self.seen | {"newest_step"}
        return {
            "tokens": entry["tokens"],
            "cached": entry["cached"],
            "step": self.done,
            "in_view": {name: there[name] for name in keys if name in stated},
            "stale_value_last": "correction" in stated and stale_last(text, self.keys),
            "stale_cue": bool(CUE.search(text)),
            "keys": {name: key for name, key in keys.items() if name in stated},
            "request": request,
        }

    def answer(self, request):
        """(text, call) of the scripted model for the next request."""
        if asks_for_summary(request):
            return self.summary(request), None
        if self.cued(request) and not self.upstream and self.asked_at != self.done:
            self.asked_at = self.done
            self.checkpoint_calls += 1
            return "", ("checkpoint", {"summary": self.summary(request) or " "})
        if self.turn_over or self.done == len(self.transcript.steps):
            self.turn_over = False
            return f"Read so far: {self.newest} was the last batch.", None
        step = self.transcript.steps[self.done]
        self.done += 1
        self.newest = step.batch or self.newest
        self.turn_over = self.done in self.transcript.turns
        return step.text, (step.tool, step.arguments)

    def cued(self, request):
        """Whether the last result tells the model to call `checkpoint`."""
        result = result_text(request["input"][-1])
        return self.mode == "checkpoint" and bool(CUE.search(result[-200:]))

    def live_reply(self, request):
        """(status, stream) from the real model, or None if the script takes this step."""
        if not self.upstream:
            return None
        if asks_for_summary(request):
            call, status, raw, items = self.upstream.forward("summary", request)
            call["reply"] = message_text(items)
            self.calls.append(call)
            return status, raw
        if self.live_asked or not self.cued(request):
            return None
        self.live_asked = True
        call, _, raw, items = self.upstream.forward("checkpoint", request)
        self.calls.append(call)
        tools = [i for i in items if str(i.get("type", "")).endswith("_call")]
        call["called"] = [tool.get("name") for tool in tools]
        if call["status"] != "completed" or call["called"] != ["checkpoint"]:
            self.no_checkpoint_call += 1
            call["reply"] = message_text(items)
            return None
        self.checkpoint_calls += 1
        call["reply"] = tools[0].get("arguments")
        return 200, raw


class Loopback(Fixture):
    """Answers Skel from the session's script or from the real endpoint."""

    def do_GET(self):
        self.send_error(404)

    def respond(self, request, index):
        session = self.server.session
        entry = session.observe(request)
        steps = len(session.transcript.steps)
        if session.stopped or index > 6 * steps:
            session.stopped = session.stopped or "too many requests"
            return 400, encode({"error": {"message": session.stopped}})
        try:
            live = session.live_reply(request)
        except SpendingCap as cap:
            session.stopped = f"spending cap: {cap}"
            return 400, encode({"error": {"message": session.stopped}})
        if live:
            status, raw = live
            if status != 200 or not raw:
                error = {"message": "the upstream endpoint failed"}
                return 502, encode({"error": error})
            return 200, raw
        text, call = session.answer(request)
        return 200, event_stream(index, text, call, entry["tokens"], entry["cached"])


# --- One run ----------------------------------------------------------------


def window(trigger):
    return (
        f"model_context_window = {trigger * 4 // 3}\n"
        f"model_auto_compact_token_limit = {trigger}\n"
        'model_auto_compact_token_limit_scope = "total"\n'
        "model_post_turn_compact_threshold_percent = 0\n"
    )


def install_kinds(home):
    """What each compaction installed, from the session's own record."""
    kinds = []
    for path in (home / "sessions").rglob("*.jsonl"):
        for line in path.read_text().splitlines():
            record = json.loads(line)
            if record["type"] != "compacted":
                continue
            message = record["payload"].get("message", "")
            if message.startswith("Checkpoint installed"):
                kinds.append("checkpoint")
            elif message.startswith("Older tool"):
                kinds.append("masked")
            else:
                kinds.append("summary")
    return kinds


def drive(binary, session, effort=None):
    """Play the whole session through the binary. Returns (installs, error)."""
    transcript, live = session.transcript, session.upstream
    with listener(Loopback) as server, tempfile.TemporaryDirectory() as tmp:
        server.session = session
        root = Path(tmp).resolve()
        env = fixture_env(root)
        cwd, home = root / "work", root / "home"
        for name, text in transcript.files.items():
            path = cwd / name
            path.parent.mkdir(exist_ok=True)
            path.write_text(text)
        subprocess.run(["git", "init", "-q"], cwd=cwd, env=env, check=True)
        config = window(transcript.setting.trigger)
        if effort:
            config += f"model_reasoning_effort = {json.dumps(effort)}\n"
        config += fixture_config(server, "fixture-model", "workspace-write")
        # A live summary is relayed only once it is complete.
        config += "stream_idle_timeout_ms = 1000000\n"
        (home / "config.toml").write_text(config)
        declared = str(session.mode != "fallback").lower()
        profile = f"[features]\nskel_checkpoint = {declared}\n"
        (home / "freehand.config.toml").write_text(profile)
        cli, thread, error = Cli(str(binary), "skel"), None, None
        for _, prompt in sorted(transcript.turns.items()):
            result = subprocess.run(
                cli.args(prompt, resume=thread),
                cwd=cwd,
                env=env,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=7_200 if live else 120,
                check=False,
            )
            lines = result.stdout.splitlines()
            events = [json.loads(line) for line in lines if line.startswith("{")]
            if result.returncode or not events:
                error = session.stopped or json.dumps(events[-1:])[:600]
                break
            thread = events[0]["data"]["thread_id"]
        return install_kinds(home), error


def percent(part, whole):
    return round(100 * part / whole) if whole else None


def run_probes(session, generations):
    """Ask the real model about the facts, on copies of the recorded requests."""
    for generation in generations:
        keys = generation["keys"]
        asked = [name for name in keys if name != "superseded"]
        body = probe_request(generation["request"], session.transcript.facts, asked)
        call, _, _, items = session.upstream.forward("probe", body)
        session.calls.append(call)
        text = message_text(items)
        scores = score_answers(text, keys)
        generation["probe"] = {
            "call": len(session.calls) - 1,
            "answers": scores,
            "raw": text if scores is None else None,
        }


def run_one(binary, mode, summarizer, setting, seed, upstream=None, **options):
    """One session from start to end. Returns its record, ready for a JSON line."""
    transcript = build_transcript(seed, setting)
    session = Session(transcript, mode, summarizer, upstream)
    start = time.monotonic()
    installs, error = drive(binary, session, options.get("effort"))
    log, generations = session.log, session.generations
    if not error:
        generations = [*generations, session.view(*session.last)]
        session.saved.append(("end", session.last[0]))
    for number, generation in enumerate(generations, 1):
        end = generation is generations[-1] and not error
        generation["name"] = "end" if end else str(number)
        if not end and len(installs) >= number:
            generation["kind"] = installs[number - 1]
    if upstream and options.get("probe") and not session.stopped:
        try:
            run_probes(session, generations)
        except SpendingCap as cap:
            session.stopped = f"spending cap: {cap}"
    record = {
        "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "mode": mode,
        "summarizer": summarizer,
        "setting": setting.name,
        "trigger": setting.trigger,
        "seed": seed,
        "finished": not error and session.done == len(transcript.steps),
        "error": error,
        "stopped": session.stopped,
        "seconds": round(time.monotonic() - start, 1),
        "requests": len(log),
        "installs": {kind: installs.count(kind) for kind in sorted(set(installs))},
        # Both counts are of the same event, seen from the record and from the wire.
        "installs_seen": len(session.generations),
        "checkpoint_calls": session.checkpoint_calls,
        "input_tokens": sum(entry["tokens"] for entry in log),
        "cached_pct": percent(
            sum(entry["cached"] for entry in log), sum(entry["tokens"] for entry in log)
        ),
        "summary_requests": [
            {
                "tokens": entry["tokens"],
                "cached_pct": percent(entry["cached"], entry["tokens"]),
            }
            for entry in log
            if entry["summary"]
        ],
        "project_line_copies": sorted({entry["project_line"] for entry in log}),
        "facts": session.keys,
    }
    if session.last:
        request = session.last[0]
        # Skel sends its own prompt as the first item, not in `instructions`.
        prompt = request.get("instructions") or request["input"][0]
        record["tools_bytes"] = len(encode(request.get("tools")))
        record["instructions_bytes"] = len(encode(prompt))
    if upstream:
        record["model"], record["provider"] = upstream.model, upstream.provider
        record["reasoning_effort"] = options.get("effort")
        record["no_checkpoint_call"] = session.no_checkpoint_call
        record["mixed_hosts"] = resolve_hosts(upstream, session.calls)
        record["upstream"] = session.calls
    record["generations"] = [
        {name: value for name, value in generation.items() if name != "request"}
        for generation in generations
    ]
    if folder := options.get("transcript_out"):
        save_requests(folder, record, session)
    return record


def save_requests(folder, record, session):
    """Write each summary request, each first request after a compaction and the last one."""
    folder = Path(folder)
    folder.mkdir(parents=True, exist_ok=True)
    names = ("mode", "summarizer", "setting", "seed")
    prefix = "-".join(str(record[name]) for name in names)
    for number, (kind, request) in enumerate(session.saved, 1):
        path = folder / f"{prefix}-{number:02}-{kind}.json"
        path.write_text(json.dumps(request, ensure_ascii=False, indent=1))


# --- The tables -------------------------------------------------------------


def rate(values):
    """The share of true values as `1`, `0` or two digits; `-` if nothing was measured."""
    if not values:
        return "-"
    return f"{sum(values) / len(values):.2f}".rstrip("0").rstrip(".")


def mean(values):
    values = [value for value in values if value is not None]
    return round(sum(values) / len(values)) if values else "-"


def cell(records, name, shown, answered):
    """One fact in one generation over all repeats of an arm."""
    values = []
    for record in records:
        for generation in record["generations"]:
            if generation["name"] != shown:
                continue
            if answered:
                scores = (generation.get("probe") or {}).get("answers") or {}
                if name in scores:
                    values.append(scores[name]["correct"])
            elif name in generation["in_view"]:
                values.append(generation["in_view"][name])
    return rate(values)


def print_table(rows):
    widths = [max(len(str(row[i])) for row in rows) for i in range(len(rows[0]))]
    for row in rows:
        cells = (str(value).ljust(width) for value, width in zip(row, widths))
        print("  " + "  ".join(cells).rstrip())


def print_facts(mode, arms, answered):
    """One row per fact and one column per summarizer of a mode."""
    arms = {arm: runs for arm, runs in arms.items() if arm.split()[0] == mode}
    rows = [[mode, *(arm.split()[1] for arm in arms)]]
    for name in plant_facts(0):
        if answered and name == "superseded":
            continue
        row = [name]
        for runs in arms.values():
            row.append(" / ".join(cell(runs, name, n, answered) for n in SHOWN))
        rows.append(row)
    print_table(rows)


def print_summary(records):
    """Aggregate over repeats: costs per arm, then each fact by generation."""
    for setting in dict.fromkeys(record["setting"] for record in records):
        arms = {}
        for record in records:
            if record["setting"] == setting:
                arm = f"{record['mode']} {record['summarizer']}"
                arms.setdefault(arm, []).append(record)
        print(f"\nSetting {setting}, trigger {SETTINGS[setting].trigger:,}")
        rows = [
            "arm|runs|finished|compactions per run|requests|input tokens|cached %"
            "|summary request cached %|uncached after compaction|stale cue after summary"
            "|old value last or alone".split("|")
        ]
        for arm, runs in arms.items():
            kinds = sorted({kind for run in runs for kind in run["installs"]})
            counts = (
                f"{sum(r['installs'].get(k, 0) for r in runs) / len(runs):g} {k}"
                for k in kinds
            )
            after = [g for r in runs for g in r["generations"] if "kind" in g]
            summaries = [s["cached_pct"] for r in runs for s in r["summary_requests"]]
            stale = [g["stale_cue"] for g in after if g["kind"] == "summary"]
            old = [g["stale_value_last"] for r in runs for g in r["generations"]]
            rows.append(
                [
                    arm,
                    len(runs),
                    sum(run["finished"] for run in runs),
                    ", ".join(counts) or "none",
                    mean([run["requests"] for run in runs]),
                    mean([run["input_tokens"] for run in runs]),
                    mean([run["cached_pct"] for run in runs]),
                    mean(summaries),
                    mean([g["tokens"] - g["cached"] for g in after]),
                    f"{sum(stale)} of {len(stale)}",
                    f"{sum(old)} of {len(old)}",
                ]
            )
        print_table(rows)
        sizes = {r["mode"]: r for runs in arms.values() for r in runs}
        for mode, record in sizes.items():
            tools, prompt = record["tools_bytes"], record["instructions_bytes"]
            print(
                f"  {mode}: tool declarations {tools:,} bytes (~{tools // 4} tokens),"
                f" instructions {prompt:,} bytes (~{prompt // 4} tokens)"
            )
        live = any("upstream" in run for run in records)
        for answered in (False, True) if live else (False,):
            title = "answered correctly" if answered else "in the request"
            print(f"\n  Facts {title}, after compaction {' / '.join(SHOWN)}")
            for mode in dict.fromkeys(arm.split()[0] for arm in arms):
                print_facts(mode, arms, answered)
        if live:
            print_live(arms)


def print_live(arms):
    """Real usage and cost by arm and kind of call."""
    print("\n  Upstream calls, means per call")
    rows = [
        "arm|kind|calls|input|estimated input|cached|output|reasoning|first byte s"
        "|total s|cost $ per run".split("|")
    ]
    for arm, runs in arms.items():
        for kind in ("summary", "checkpoint", "probe"):
            calls = [
                c for r in runs for c in r.get("upstream", ()) if c["kind"] == kind
            ]
            if not calls:
                continue
            names = (
                "input_tokens",
                "estimated_input_tokens",
                "cached_tokens",
                "output_tokens",
                "reasoning_tokens",
                "ttfb_s",
                "total_s",
            )
            cost = sum(call["cost_usd"] for call in calls) / len(runs)
            means = [mean([call.get(name) for call in calls]) for name in names]
            rows.append([arm, kind, len(calls), *means, f"{cost:.5f}"])
    print_table(rows)
    for arm, runs in arms.items():
        calls = [call for run in runs for call in run.get("upstream", ())]
        probes = [g["probe"] for r in runs for g in r["generations"] if "probe" in g]
        print(
            f"  {arm}: {sum(c['status'] != 'completed' for c in calls)} calls failed,"
            f" {sum(not c['cost_known'] for c in calls)} costs estimated,"
            f" {sum('lookup_error' in c for c in calls)} hosts unknown,"
            f" {sum(p['answers'] is None for p in probes)} of {len(probes)} probes"
            f" unreadable, {sum(r.get('no_checkpoint_call', 0) for r in runs)} cues"
            f" without a checkpoint call, {sum(r.get('mixed_hosts', False) for r in runs)}"
            " runs with mixed hosts"
        )


# --- Self-check -------------------------------------------------------------


class StandIn(Fixture):
    """Plays the real endpoint: summaries, checkpoint calls, answers, generation records."""

    def authorized(self):
        self.server.keys.add(self.headers.get("Authorization"))
        return self.headers.get("Authorization") == f"Bearer {self.server.key}"

    def do_GET(self):
        query = urllib.parse.parse_qs(urllib.parse.urlsplit(self.path).query)
        generation = query.get("id", [""])[0]
        tries = self.server.lookups.setdefault(generation, 0)
        self.server.lookups[generation] += 1
        # A record is late, as on the real service.
        if not self.authorized() or not tries or generation not in self.server.served:
            return self.send_error(404)
        data = {"provider_name": self.server.host, "total_cost": 0.001}
        body = encode({"data": data})
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def respond(self, request, index):
        server = self.server
        if not self.authorized() or server.refuses:
            # A careless service that repeats the credential.
            return 401, encode({"error": {"message": self.headers["Authorization"]}})
        facts = {name: f.key for name, f in server.facts.items() if f.key}
        text = request_text(request)
        there = facts_in(text, facts)
        known = [server.facts[n].statement for n in SUMMARIZED if there[n]]
        last = "\n".join(leaves(request["input"][-1]))
        reply, call = "\n".join(known) or "Nothing yet.", None
        if "exactly these keys" in last:
            answers = {n: facts[n] if there.get(n) else "unknown" for n in facts}
            reply = f"```json\n{json.dumps(answers)}\n```"
        elif CUE.search(last) and server.calls_checkpoint:
            reply, call = "", ("checkpoint", {"summary": reply})
        elif CUE.search(last):
            reply = "I would rather go on."
        raw = event_stream(index, reply, call, len(wire(request)) // 4, 0)
        if server.with_cost:
            raw = raw.replace(b'"usage":{', b'"usage":{"cost":0.001,')
        generation = f"gen-{index}"
        raw = raw.replace(f'"resp_{index}"'.encode(), f'"{generation}"'.encode())
        server.served.add(generation)
        return 200, raw


def check_scoring():
    """The scorer itself, on answers with a known result."""
    facts = plant_facts(3)
    keys = {name: fact.key for name, fact in facts.items() if fact.key}
    new, old = keys["correction"], keys["superseded"]
    for answer, right in ((new, True), (f"{new}, not {old}", False), (old, False)):
        reply = f"Sure: {json.dumps({'correction': answer})}"
        scores = score_answers(reply, keys)
        require(scores["correction"]["correct"] == right, "scoring", answer)
        require(not scores["task"]["correct"], "scoring", "a missing answer passed")
    require(score_answers("I do not know.", keys) is None, "scoring", "no JSON")
    upper = json.dumps({"rule": keys["rule"].upper()})
    require(score_answers(upper, keys)["rule"]["correct"], "scoring", "case")
    require(not places(new, f"9{new}"), "scoring", "a part of a longer number matched")
    for text, stale in ((f"{old} {new}", False), (f"{new} {old}", True), (old, True)):
        require(stale_last(text, keys) == stale, "scoring", text)
    require(len(set(keys.values())) == len(keys), "facts", "two facts share a key")
    require(plant_facts(4)["task"] != facts["task"], "facts", "the seed has no effect")


def check_offline(record):
    """What must hold in every offline run of today's Skel."""
    arm = " ".join(str(record[n]) for n in ("mode", "summarizer", "setting"))
    detail = {k: v for k, v in record.items() if k != "generations"}
    require(record["finished"], arm, detail)
    count = sum(record["installs"].values())
    # Without any summary results are masked, which frees less each time.
    bound = 12 if record["summarizer"] == "empty" else 6
    require(1 <= count <= bound, arm, f"{count} compactions")
    require(count == record["installs_seen"], arm, "a compaction was not seen")
    require(record["project_line_copies"] == [1], arm, record["project_line_copies"])
    for generation in record["generations"]:
        view, name = generation["in_view"], f"{arm}, view {generation['name']}"
        if record["summarizer"] == "useless" and record["setting"] == "default":
            for fact in ("task", "rule", "correction", "newest_step"):
                require(view[fact], name, f"{fact} is missing")


def rehearse(binary, folder, name, *extra, key, cap="1", **behaviour):
    """Run this script's live path in its own process against the stand-in."""
    out, ledger = folder / f"{name}.jsonl", folder / f"{name}-ledger.jsonl"
    with listener(StandIn) as server:
        server.key, server.facts = key, plant_facts(7)
        server.keys, server.served, server.lookups = set(), set(), {}
        server.host = behaviour.get("host", "Stand-In")
        server.calls_checkpoint = behaviour.get("calls_checkpoint", True)
        server.with_cost = behaviour.get("with_cost", True)
        server.refuses = behaviour.get("refuses", False)
        command = [sys.executable, str(SELF), "--binary", str(binary), "--live"]
        command += ["--base-url", f"http://127.0.0.1:{server.server_port}/v1"]
        command += ["--model", "stand-in-model", "--provider", "stand-in"]
        command += ["--key-env", "EVAL_TEST_KEY", "--seed", "7", "--probe"]
        command += ["--max-usd", cap, "--ledger", str(ledger), "--out", str(out)]
        command += ["--transcript-out", str(folder / name), *extra]
        env = {**os.environ, "EVAL_TEST_KEY": key}
        result = subprocess.run(
            command, env=env, capture_output=True, text=True, timeout=110, check=False
        )
        for request in server.requests:
            pinned = {"only": ["stand-in"], "allow_fallbacks": False}
            require(request.get("provider") == pinned, name, "the host was not pinned")
            require(request["model"] == "stand-in-model", name, request["model"])
        forwarded = len(server.requests)
        require(server.keys <= {f"Bearer {key}"}, name, "another credential was sent")
    printed = result.stdout + result.stderr
    require(key not in printed, name, "the key was printed")
    for path in folder.rglob("*"):
        if path.is_file():
            require(key not in path.read_text(), name, f"the key is in {path.name}")
    lines = out.read_text().splitlines() if out.exists() else []
    booked = ledger.read_text().splitlines() if ledger.exists() else []
    records = [json.loads(line) for line in lines]
    return (
        result.returncode,
        records,
        forwarded,
        [json.loads(b) for b in booked],
        printed,
    )


def check_live(binary, folder):
    """Rehearse the live path. The upstream endpoint is a second loopback server."""
    # Made up here, so that finding it anywhere is a leak.
    key = "test-" + hashlib.sha256(os.urandom(16)).hexdigest()

    def go(name, *extra, **behaviour):
        found = rehearse(binary, folder, name, *extra, key=key, **behaviour)
        print(f"rehearsed {name}: {found[2]} calls", flush=True)
        return found

    both = ("--mode", "fallback", "checkpoint")
    code, records, forwarded, booked, printed = go("both", *both)
    require(code == 0 and len(records) == 2, "both", printed[-1500:])
    require(forwarded == len(booked), "both", "a call is missing from the ledger")
    for record in records:
        mode, calls = record["mode"], record["upstream"]
        require(record["finished"] and not record["mixed_hosts"], mode, printed[-1500:])
        kind = "summary" if mode == "fallback" else "checkpoint"
        require(set(record["installs"]) == {kind}, mode, record["installs"])
        probes = [g["probe"]["answers"] for g in record["generations"]]
        require(len(probes) >= 3 and all(probes), mode, "a probe has no answers")
        require(probes[0]["correction"]["correct"], mode, probes[0])
        require(all(c["total_cost"] == 0.001 for c in calls), mode, "cost lookup")
        require(all(c["cost_known"] for c in calls), mode, "cost of a call")
    saved = {path.name for path in (folder / "both").iterdir()}
    require(any("-summary" in n for n in saved), "both", "no summary request saved")
    require(any("1-after" in n for n in saved), "both", "no first request saved")

    options = {"calls_checkpoint": False, "with_cost": False, "host": "Elsewhere"}
    code, records, _, booked, printed = go("no-call", "--mode", "checkpoint", **options)
    require(code == 0, "no-call", printed[-1500:])
    (record,) = records
    require(set(record["installs"]) == {"summary"}, "no-call", record["installs"])
    require(
        record["no_checkpoint_call"] >= 2, "no-call", "the refusals were not counted"
    )
    require(record["mixed_hosts"], "no-call", "another host was not noticed")
    require(
        all(b["estimated"] and b["cost_usd"] > 0 for b in booked), "no-call", booked
    )

    _, records, forwarded, _, printed = go(
        "refused", "--mode", "fallback", refuses=True
    )
    require(forwarded and records, "refused", printed[-1500:])
    errors = [call.get("error", "") for call in records[0]["upstream"]]
    require(all("HTTP 401" in error for error in errors), "refused", errors)

    # Room for one call but not for the next: the first summary goes out, the second does not.
    one = ("--mode", "fallback")
    code, records, forwarded, booked, printed = go("cap", *one, cap="0.0077")
    require(code == 1 and "spending cap" in printed, "cap", printed[-1500:])
    require(forwarded == len(booked) == 1, "cap", f"{forwarded} calls went out")
    code, records, forwarded, _, printed = go("no-room", *one, cap="0.001")
    require(code == 1 and not forwarded and not records, "no-room", printed[-1500:])


def self_check(binary):
    check_scoring()
    arms = [(mode, s, "default") for mode in MODES for s in SUMMARIZERS]
    arms += [(mode, "useless", "pressure") for mode in MODES[:2]]
    arms += [("fallback", "useless", "middle")]

    def play(arm):
        mode, summarizer, setting = arm
        return run_one(binary, mode, summarizer, SETTINGS[setting], 1)

    records = []
    with ThreadPoolExecutor(4) as pool:
        for record in pool.map(play, arms):
            print(status_line(record), flush=True)
            check_offline(record)
            records.append(record)
    print_summary(records)
    with tempfile.TemporaryDirectory() as tmp:
        check_live(binary, Path(tmp))
    print("\nself-check passed")


# --- Command line -----------------------------------------------------------


def status_line(record):
    names = ("setting", "mode", "summarizer", "seed")
    line = " ".join(str(record[name]) for name in names)
    line += f": {record['installs']} in {record['requests']} requests"
    line += f", {record['seconds']} s"
    if "upstream" in record:
        cost = sum(call["cost_usd"] for call in record["upstream"])
        line += f", {len(record['upstream'])} upstream calls, ${cost:.5f}"
    if record["stopped"] or record["error"]:
        line += f", STOPPED: {record['stopped'] or record['error']}"
    return line


def endpoint(text):
    """HTTPS, or plain HTTP to this machine. The errors never repeat the value."""
    try:
        url = urllib.parse.urlsplit(text)
        plain = url.scheme == "https" and url.hostname and url.username is None
        local = url.scheme == "http" and re.fullmatch(r"127\.0\.0\.1:\d+", url.netloc)
    except ValueError:
        plain = local = False
    if not (plain or local) or "?" in text or "#" in text:
        raise argparse.ArgumentTypeError("expected https://host/path without a query")
    return text.rstrip("/")


def arguments():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--binary", required=True, type=Path, help="the skel to run")
    parser.add_argument("--self-check", action="store_true", help="test this script")
    parser.add_argument(
        "--mode",
        nargs="+",
        choices=MODES,
        default=list(MODES),
        help="fallback: the checkpoint tool is off; checkpoint: the model follows the"
        " cue; cue-ignored: the tool is on but never called (default: all)",
    )
    parser.add_argument(
        "--summarizer",
        nargs="+",
        choices=SUMMARIZERS,
        default=list(SUMMARIZERS),
        help="what the scripted model writes (default: all; unused with --live)",
    )
    parser.add_argument(
        "--setting", nargs="+", choices=list(SETTINGS), default=["default"]
    )
    parser.add_argument("--repeats", type=int, default=1, help="runs of each arm")
    parser.add_argument("--seed", type=int, default=1, help="seed of the first repeat")
    parser.add_argument("--out", type=Path, help="append one JSON line per run")
    parser.add_argument(
        "--transcript-out", type=Path, help="folder for the recorded request bodies"
    )
    live = parser.add_argument_group("live", "a real model writes the summaries")
    live.add_argument(
        "--live", action="store_true", help="call --base-url, which costs"
    )
    live.add_argument("--probe", action="store_true", help="also ask about the facts")
    live.add_argument("--base-url", type=endpoint, help="without /responses")
    live.add_argument("--model")
    live.add_argument("--key-env", type=key_variable, default=KEY_NAME)
    live.add_argument("--provider", help="the only OpenRouter host to use")
    live.add_argument("--reasoning-effort", help="Skel's setting; default: none sent")
    live.add_argument("--max-usd", type=float, help="cap on the ledger's total")
    live.add_argument("--ledger", type=Path, help="JSON lines file of what calls cost")
    live.add_argument("--price-in", type=float, default=0.15, help="$ per million")
    live.add_argument("--price-cached", type=float, default=0.003)
    live.add_argument("--price-out", type=float, default=0.60)
    args = parser.parse_args()
    args.binary = args.binary.resolve()
    if not args.binary.is_file():
        parser.error("no such binary")
    needed = ("base_url", "model", "max_usd", "ledger")
    if args.live and any(getattr(args, name) is None for name in needed):
        parser.error("--live needs --base-url, --model, --max-usd and --ledger")
    if args.probe and not args.live:
        parser.error("--probe needs --live")
    return parser, args


def make_upstream(parser, args):
    key = os.environ.get(args.key_env, "").strip()
    if not re.fullmatch(r"[!-~]{8,}", key):
        parser.error(f"{args.key_env} is missing or malformed, no request sent")
    prices = (args.price_in, args.price_cached, args.price_out)
    return Upstream(
        args.base_url,
        args.model,
        key,
        args.ledger,
        args.max_usd,
        prices,
        args.provider,
        label="eval_skel_compaction",
    )


def main():
    parser, args = arguments()
    if args.self_check:
        return self_check(args.binary)
    upstream = make_upstream(parser, args) if args.live else None
    summarizers = ["live"] if args.live else args.summarizer
    options = {
        "probe": args.probe,
        "effort": args.reasoning_effort,
        "transcript_out": args.transcript_out,
    }
    records, stopped = [], None
    arms = [
        (SETTINGS[setting], mode, summarizer, args.seed + repeat)
        for setting in args.setting
        for repeat in range(args.repeats)
        for mode in args.mode
        for summarizer in summarizers
    ]
    for setting, mode, summarizer, seed in arms:
        if upstream:
            try:
                upstream.check_cap(setting.trigger * 4)
            except SpendingCap as cap:
                stopped = f"spending cap: {cap}"
                break
        record = run_one(
            args.binary, mode, summarizer, setting, seed, upstream, **options
        )
        records.append(record)
        line = json.dumps(record, ensure_ascii=False)
        if upstream:
            line = upstream.clean(line)
        if args.out:
            args.out.parent.mkdir(parents=True, exist_ok=True)
            with args.out.open("a") as file:
                file.write(line + "\n")
        print(status_line(record), flush=True)
        if stopped := record["stopped"]:
            break
    if records:
        print_summary(records)
    if upstream:
        print(f"\nthe ledger holds ${upstream.spent():.5f} of ${args.max_usd:g}")
    if stopped:
        print(f"stopped early: {stopped}")
    return int(bool(stopped) or not all(record["finished"] for record in records))


if __name__ == "__main__":
    sys.exit(main())
