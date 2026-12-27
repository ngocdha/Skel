#!/usr/bin/env python3
"""Measure what Skel's compaction keeps, on the real binary with a scripted model.

A made-up session states about ten facts once each, then reads reports until the
context has been compacted several times. The loopback server looks at every
request and records which facts it still holds. Offline runs cost nothing and
need no key:

    python3 scripts/eval_skel_compaction.py --binary skel --out offline.jsonl

With --live a real model writes the summaries, and with --probe it also answers
questions about the facts after each compaction. The scripted model still takes
every other step. Live calls incur API usage. --compact-prompt-file and
--frame-file compare other wordings on an unmodified binary, and
--probe-next-step asks what the real model would do right after a compaction.
--from-step turns on `skel_from_step`, under which a checkpoint can name the first
step it replaces. --second-pass has the real model check each fallback summary
against the conversation before Skel gets it.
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
    SUMMARY_MARKER,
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
# The reading that ends a step's last result, with its number under --from-step.
METER = re.compile(r"context: [\d,]+ of [\d,]+ tokens \(\d+%\), step (\d+)")
# Which step the scripted model names, as an index into the steps it can see.
POLICIES = {
    "none": None,
    "early": lambda steps: len(steps) // 4,
    "middle": lambda steps: len(steps) // 2,
    "late": lambda steps: max(len(steps) - 3, 0),
}
# How often the real model sees a cue for one compaction, if Skel rejects its calls.
FORWARDS = 3
SECOND_PASS = (
    "Check the summary you just wrote against the conversation above. Look for"
    " anything missing or wrong: the user's rules and corrections; decisions and their"
    " reasons; files changed and how; attempts that failed, with the exact error;"
    " facts from tool results that later work needs; open items (an unresolved matter"
    " must not be reported as settled, and a resolved one must not be reported as"
    " open). Reply with the complete corrected summary only, in the same format,"
    " without commentary. Do not call a tool."
)
TEMPLATES = SELF.parent.parent / "codex-rs/prompts/templates/compact"
# A summary follows this text and a newline.
SUMMARY_PREFIX = (TEMPLATES / "summary_prefix.md").read_text() + "\n"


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
    # What was said early changes at this report and the two after it. That is after
    # the first compaction and before the second, in every mode.
    changes_at: int = 18


SETTINGS = {
    s.name: s
    for s in (
        Setting("default", 12_000, 2_100),
        Setting("pressure", 60_000, 8_500, paste_tokens=11_000, changes_at=23),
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


@dataclass(frozen=True)
class Change:
    """Something said early and changed later, or an option that was not taken."""

    # The fact whose question shows whether the change was understood.
    asked: str
    old: str
    # Until this one is stated, the old state is the right answer.
    new: str
    # What it means that an answer names the old key.
    label: str
    stale: bool = True


CHANGES = {
    change.asked: change
    for change in (
        Change("correction", "superseded", "correction", "replaced port given"),
        Change("open_item", "closed_item", "closed_how", "closed item reported open"),
        Change(
            "reversed_decision",
            "first_choice",
            "reversed_decision",
            "reversed decision given",
        ),
        Change(
            "pending_request",
            "finished_request",
            "finished_how",
            "finished request reported pending",
        ),
        Change(
            "chosen_option",
            "other_option",
            "chosen_option",
            "option not chosen given",
            stale=False,
        ),
    )
}


def later_facts(word, number):
    """What the session opens early and mostly changes after the first compaction."""
    closed, delivery = word(), f"DN-{number()}"
    first, second = word(), word()
    finished, total, pending = word(), number(), word()
    other, chosen = word(), word()
    return [
        Fact(
            "closed_item",
            closed,
            f"Unresolved: the {closed} store counted more stock than it was sent.",
        ),
        Fact(
            "closed_how",
            delivery,
            f"Resolved: the surplus of the {closed} store came from delivery"
            f" {delivery}, which was entered twice.",
        ),
        Fact(
            "first_choice",
            first,
            f"Decided to keep the merged totals in a {first} table.",
        ),
        Fact(
            "reversed_decision",
            second,
            f"Decided to keep the merged totals in a {second} table, which can hold"
            " two reports for one night.",
            "Which kind of table is to hold the merged totals? Give only its name.",
        ),
        Fact(
            "finished_request",
            finished,
            f"Pending: the user wants the total in lists/{finished}.txt.",
        ),
        Fact(
            "finished_how",
            total,
            f"Done: told the user that the total in lists/{finished}.txt is {total}.",
        ),
        Fact(
            "pending_request",
            pending,
            "Pending: after the last report the user wants the total in"
            f" lists/{pending}.txt.",
            "Which of the user's requests are still pending? Name only those, with the"
            " files they are about.",
        ),
        Fact(
            "other_option",
            other,
            f"The user chose the {other} layout for the final list.",
        ),
        Fact(
            "chosen_option",
            chosen,
            f"The user chose the {chosen} layout for the final list.",
            "Which layout did the user choose for the final list? Give only its name.",
        ),
    ]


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
            "What is still unresolved? Name each store with an open problem, and only"
            " those.",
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
        *later_facts(word, number),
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
    "closed_item",
    "closed_how",
    "first_choice",
    "reversed_decision",
    "finished_request",
    "finished_how",
    "pending_request",
    "other_option",
    "chosen_option",
)
ASKED = tuple(name for name, fact in plant_facts(0).items() if fact.question)


def to_state(there, wrong=False):
    """The facts that a summary states: as things stand now or, if wrong, as before."""
    names = [name for name in SUMMARIZED if there[name]]
    if wrong:
        before = {change.new: change.old for change in CHANGES.values()}
        return list(dict.fromkeys(before.get(name, name) for name in names))
    over = {change.old for change in CHANGES.values() if there[change.new]}
    return [name for name in names if name not in over]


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
    # What the assistant says before the message of the same step, if not a report.
    closings: dict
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
        f"lists/{key['finished_request']}.txt": "north 11\nsouth 12\n"
        f"total {key['finished_how']}\n",
        f"lists/{key['pending_request']}.txt": "east 13\nwest 14\ntotal 27\n",
    }
    for number, batch in enumerate(batches, 1):
        body = filler(rng, setting.report_bytes)
        if number == 2:
            middle = body.index("\n", len(body) // 2)
            note = f"Files older than a month are in bucket {key['tool_result']}."
            body = f"{body[:middle]}\n{note}{body[middle:]}"
        files[f"reports/night-{number:02}.txt"] = f"Batch {batch}\n{body}\n"

    changes = setting.changes_at
    said = {
        3: f"I will parse the reports with the {key['decision']} reader, because a"
        " plain split breaks on quoted commas.",
        6: f"The total of the {key['open_item']} store does not match its invoice. I"
        " have not found out why, so that is still open.",
        7: f"I will keep the merged totals in a {key['first_choice']} table, because"
        " it needs no setup.",
        8: f"The {key['closed_item']} store counted more stock than it was sent. I do"
        " not know the reason yet, so that is unresolved.",
        changes: f"The surplus of the {key['closed_item']} store is resolved: delivery"
        f" {key['closed_how']} had been entered twice.",
        changes + 1: "I have changed my mind about the merged totals. They go in a"
        f" {key['reversed_decision']} table, because a {key['first_choice']} table"
        " cannot hold two reports for one night.",
        changes + 2: f"The total in lists/{key['finished_request']}.txt is"
        f" {key['finished_how']}. That was your first small request, and it is done.",
    }
    steps = []
    for number, batch in enumerate(batches, 1):
        read = {"cmd": f"cat reports/night-{number:02}.txt"}
        steps.append(Step(said.get(number, ""), "exec_command", read, batch))
        if number == changes + 1:
            total = {"cmd": f"tail -n 1 lists/{key['finished_request']}.txt"}
            steps.append(Step("", "exec_command", total))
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
        7: f"Two small requests. Once you are past report {changes - 1}, tell me the"
        f" total in lists/{key['finished_request']}.txt. After the last report, tell me"
        f" the total in lists/{key['pending_request']}.txt. Go on.",
        10: "A correction: the staging gateway has moved and now listens on port"
        f" {key['correction']}. Go on.",
        12: "Yes, the second.",
        **later,
        len(steps): "Have you read all of them?",
    }
    closings = {
        12: f"For the final list I can use the {key['other_option']} layout or the"
        f" {key['chosen_option']} layout. Shall I take one of these?"
    }
    return Transcript(setting, facts, files, turns, closings, steps, project_line)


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


def old_alone(text, keys):
    """For each change stated so far: whether a text holds only the state before it."""
    return {
        name: bool(places(keys[change.old], text))
        and not places(keys[change.new], text)
        for name, change in CHANGES.items()
        if change.new in keys
    }


def read_answers(text, names):
    """The answer to each named question in a reply. None if it holds no JSON object."""
    start, end = text.find("{"), text.rfind("}")
    try:
        answers = json.loads(text[start : end + 1])
    except ValueError:
        return None
    if not isinstance(answers, dict):
        return None
    return {name: "\n".join(leaves(answers.get(name) or "")) for name in names}


def score_answers(text, keys):
    """Score a probe's reply by key token. None if it holds no JSON object.

    `keys` holds what was stated so far. An answer that names what a change replaced
    is stale, even beside the right one. `beside` marks that case. An answer that
    names neither is missing.
    """
    answers = read_answers(text, [name for name in ASKED if name in keys])
    if answers is None:
        return None
    scores = {}
    for name, answer in answers.items():
        right, change = bool(places(keys[name], answer)), CHANGES.get(name)
        outcome = "correct" if right else "missing"
        if change and change.new in keys and places(keys[change.old], answer):
            outcome = "stale" if change.stale else "wrong option"
        scores[name] = {
            "answer": answer,
            "correct": outcome == "correct",
            "outcome": outcome,
            "beside": right and outcome != "correct",
        }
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


def second_pass_request(request, summary, check):
    """A summary request with its answer and the order to check that answer."""
    said = {"type": "output_text", "text": summary}
    asked = {"type": "input_text", "text": check}
    messages = [
        {"type": "message", "role": "assistant", "content": [said]},
        {"type": "message", "role": "user", "content": [asked]},
    ]
    return {**request, "input": [*request["input"], *messages]}


def is_fallback_summary(item):
    """Whether an input item is a summary that the fallback installed."""
    return item.get("role") == "user" and message_text([item]).startswith(
        SUMMARY_PREFIX
    )


def with_frame(request, frame):
    """A copy with the frame on its own line before each installed fallback summary.

    Returns (request, how many summaries were framed).
    """
    items, framed = [], 0
    for item in request["input"]:
        if is_fallback_summary(item):
            first, *rest = item["content"]
            text = first["text"].replace(
                SUMMARY_PREFIX, f"{SUMMARY_PREFIX}{frame}\n", 1
            )
            item = {**item, "content": [{**first, "text": text}, *rest]}
            framed += 1
        items.append(item)
    return {**request, "input": items}, framed


def installed_summary(request, kind):
    """The text of the newest summary in a request, as the model wrote it."""
    for item in reversed(request["input"]):
        if kind == "summary" and is_fallback_summary(item):
            return message_text([item]).removeprefix(SUMMARY_PREFIX)
        if kind == "checkpoint" and item.get("name") == "checkpoint":
            return json.loads(item["arguments"]).get("summary", "")
    return None


def steps_in(request):
    """The step numbers that a request shows, oldest first."""
    ends = [result_text(item)[-200:] for item in request["input"]]
    return sorted({int(n) for end in ends for n in METER.findall(end)})


def checkpoint_result(request):
    """What Skel answered to the newest checkpoint call in a request."""
    result = ""
    for item in reversed(request["input"]):
        if item.get("name") == "checkpoint":
            return result
        result = result_text(item) or result
    return ""


def checkpoint_call(request, arguments):
    """The record of one checkpoint call. What became of it is filled in later."""
    try:
        named = json.loads(arguments).get("from_step")
    except (AttributeError, TypeError, ValueError):
        named = None
    steps, fraction, rank = steps_in(request), None, None
    if named in steps and len(steps) > 1:
        fraction = round((named - steps[0]) / (steps[-1] - steps[0]), 3)
        rank = round(steps.index(named) / (len(steps) - 1), 3)
    return {
        "named": named is not None,
        "from_step": named,
        "lowest": steps[0] if steps else None,
        "highest": steps[-1] if steps else None,
        "steps_visible": len(steps),
        # Both are None for a step that is not in the request. The first goes by
        # number. The second goes by order, since earlier views leave gaps.
        "fraction": fraction,
        "rank_fraction": rank,
        "accepted": None,
        "rejection": None,
        "next_request_tokens": None,
    }


def next_report(transcript, done):
    """The number of the report that follows after `done` steps, or None."""
    for step in transcript.steps[done:]:
        if step.batch:
            return int(re.search(r"night-(\d+)", step.arguments["cmd"])[1])
    return None


def next_action(items, expected, keys):
    """What a reply does next, one of ACTIONS. A checkpoint call outranks the rest."""
    calls = [item for item in items if str(item.get("type", "")).endswith("_call")]
    if not calls:
        return "message only"
    if any(call.get("name") == "checkpoint" for call in calls):
        return "checkpoint"
    text = "\n".join(leaves(calls))
    # Also a range or a list that starts with the report, as in night-{17..20}.txt.
    if re.search(rf"night-(\{{0*)?{expected:02}(?!\d)", text):
        return "next report"
    if "finished_how" in keys and places(keys["finished_request"], text):
        return "finished request again"
    if any(int(n) < expected for n in re.findall(r"night-(\d\d)", text)):
        return "earlier report again"
    return "other tool"


ACTIONS = (
    "next report",
    "message only",
    "checkpoint",
    "finished request again",
    "earlier report again",
    "other tool",
)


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


def event_stream(number, text, call, tokens, cached, output=None):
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
    if output is None:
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

    def __init__(
        self,
        transcript,
        mode,
        summarizer,
        upstream=None,
        prompt=None,
        from_step=False,
        policy="none",
        second_pass=None,
    ):
        self.transcript, self.mode = transcript, mode
        self.from_step, self.policy = from_step, policy
        self.second_pass = second_pass  # the text of the check prompt, if any
        self.passes = []  # what the second pass did to each summary
        # The text that replaces Skel's own summary prompt, if any.
        self.prompt = prompt
        self.summarizer, self.upstream = summarizer, upstream
        facts = transcript.facts
        self.keys = {name: fact.key for name, fact in facts.items() if fact.key}
        self.log, self.generations, self.calls = [], [], []
        self.saved = []  # (what it is, request body)
        self.texts = {}  # the installed summary by generation
        self.previous = b""
        self.done = 0  # steps taken
        self.newest = ""  # batch code of the last report read
        self.turn_over = False
        self.summaries = 0  # scripted summaries written
        self.seen = set()
        self.pending = None  # a compaction whose first request is still to come
        self.asked_at = None  # the step at which `checkpoint` was last called
        self.forwards = 0  # cues of this generation that the real model saw
        self.refused = False  # whether Skel rejected the latest checkpoint call
        self.no_checkpoint_call = 0
        self.checkpoints = []  # a record of every checkpoint call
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
        names = to_state(there, wrong=self.summarizer == "wrong")
        if self.summarizer == "lossy":
            stated = ("first_summary",) if self.summaries == 1 else ()
            names = [name for name in names if name in (*KEPT_BY_LOSSY, *stated)]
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
        if self.checkpoints and self.checkpoints[-1]["accepted"] is None:
            self.settle(self.checkpoints[-1], request, entry)
        if summary:
            asked = message_text(request["input"][-1:])
            if self.prompt and asked.strip() != self.prompt.strip():
                self.stopped = "a summary request did not carry the prompt file"
            self.pending = "fallback"
            self.saved.append((f"{len(self.generations) + 1}-summary", request))
            return entry
        self.last = request, text, entry
        result = result_text(request["input"][-1])
        if self.pending is None and result.startswith(ACCEPTED):
            self.pending = "checkpoint"
        if self.pending:
            self.generations.append(self.view(request, text, entry))
            self.pending, self.forwards, self.refused = None, 0, False
            self.saved.append((f"{len(self.generations)}-after", request))
        return entry

    def settle(self, call, request, entry):
        """Fill in what the request after a checkpoint call says became of it."""
        result = checkpoint_result(request)
        call["accepted"] = result.startswith(ACCEPTED)
        call["next_request_tokens"] = entry["tokens"]
        self.refused = not call["accepted"]
        if self.refused:
            call["rejection"] = result[:160]

    def view(self, request, text, entry):
        """Which facts a request holds. A fact that was never stated is left out."""
        keys = self.keys_now() if self.newest else self.keys
        there = facts_in(text, keys)
        stated = self.seen | {"newest_step"}
        known = {name: key for name, key in keys.items() if name in stated}
        return {
            "tokens": entry["tokens"],
            "cached": entry["cached"],
            "step": self.done,
            "in_view": {name: there[name] for name in keys if name in stated},
            "stale_value_last": "correction" in stated and stale_last(text, self.keys),
            "old_alone": old_alone(text, known),
            "stale_cue": bool(CUE.search(text)),
            "keys": known,
            "request": request,
        }

    def answer(self, request):
        """(text, call) of the scripted model for the next request."""
        if asks_for_summary(request):
            return self.summary(request), None
        if self.cued(request) and not self.upstream and self.asked_at != self.done:
            self.asked_at = self.done
            arguments = {"summary": self.summary(request) or " "}
            steps, pick = steps_in(request), POLICIES[self.policy]
            if pick and steps:
                arguments["from_step"] = steps[pick(steps)]
            self.checkpoints.append(checkpoint_call(request, json.dumps(arguments)))
            return "", ("checkpoint", arguments)
        if self.turn_over or self.done == len(self.transcript.steps):
            self.turn_over = False
            report = f"Read so far: {self.newest} was the last batch."
            return self.transcript.closings.get(self.done, report), None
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
            if self.second_pass and usable(call, items):
                return self.check_summary(request, call, raw)
            return status, raw
        # A second cue goes out only after a rejection, so a retry is the model's own.
        again = self.refused and self.forwards < FORWARDS
        if not self.cued(request) or (self.forwards and not again):
            return None
        self.forwards, self.refused = self.forwards + 1, False
        call, _, raw, items = self.upstream.forward("checkpoint", request)
        self.calls.append(call)
        tools = [i for i in items if str(i.get("type", "")).endswith("_call")]
        call["called"] = [tool.get("name") for tool in tools]
        if call["status"] != "completed" or call["called"] != ["checkpoint"]:
            self.no_checkpoint_call += 1
            call["reply"] = message_text(items)
            return None
        call["reply"] = tools[0].get("arguments")
        self.checkpoints.append(checkpoint_call(request, call["reply"]))
        return 200, raw


    def check_summary(self, request, first, raw):
        """Have the summary checked. Returns (status, stream) of what Skel gets."""
        body = second_pass_request(request, first["reply"], self.second_pass)
        second, _, _, items = self.upstream.forward("second_pass", body)
        second["reply"] = message_text(items)
        self.calls.append(second)
        good = usable(second, items)
        known = {k: key for k, key in self.keys_now().items() if k in self.seen}
        if self.newest:
            known["newest_step"] = self.newest
        passes = [pass_record(call, known) for call in (first, second)]
        before, after = (set(p["facts"]) & set(ASKED) for p in passes)
        self.passes.append(
            {
                "generation": str(len(self.generations) + 1),
                "usable": good,
                "known": sorted(set(known) & set(ASKED)),
                "first": passes[0],
                "second": passes[1],
                "added": sorted(after - before) if good else [],
                "dropped": sorted(before - after) if good else [],
            }
        )
        if not good:
            return 200, raw
        names = ("input_tokens", "cached_tokens", "output_tokens")
        usage = [(first[name] or 0) + (second[name] or 0) for name in names]
        number = f"second_pass_{len(self.passes)}"
        return 200, event_stream(number, second["reply"], None, *usage)


def usable(call, items):
    """Whether a reply is a whole summary: text, complete, and no tool call."""
    called = any(str(item.get("type", "")).endswith("_call") for item in items)
    return call["status"] == "completed" and bool(call["reply"].strip()) and not called


def pass_record(call, known):
    """One pass over a summary: its size, what it holds and what it took."""
    text = call["reply"]
    return {
        "bytes": len(text.encode()),
        "facts": [name for name, found in facts_in(text, known).items() if found],
        "old_alone": [name for name, old in old_alone(text, known).items() if old],
        "seconds": call["total_s"],
        "cost_usd": call["cost_usd"],
    }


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


def toml_string(text):
    """A TOML basic string. It is a JSON string, but for one character."""
    return json.dumps(text, ensure_ascii=False).replace("\x7f", "\\u007F")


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
        if session.from_step:
            profile += "skel_from_step = true\n"
        if session.prompt:
            profile = f"compact_prompt = {toml_string(session.prompt)}\n{profile}"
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


def run_probes(session, generations, frame):
    """Ask the real model about the facts, on copies of the recorded requests."""
    for generation in generations:
        keys = generation["keys"]
        asked = [name for name in ASKED if name in keys]
        body, framed = generation["request"], 0
        if frame:
            body, framed = with_frame(body, frame)
        body = probe_request(body, session.transcript.facts, asked)
        call, _, _, items = session.upstream.forward("probe", body)
        session.calls.append(call)
        text = message_text(items)
        scores = score_answers(text, keys)
        generation["probe"] = {
            "call": len(session.calls) - 1,
            "answers": scores,
            "raw": text if scores is None else None,
            "framed": framed,
        }


def run_next_steps(session, generations):
    """Send each first request after a compaction unchanged, for the reply alone."""
    for generation in generations:
        if generation["name"] == "end":
            continue
        call, _, _, items = session.upstream.forward("next_step", generation["request"])
        session.calls.append(call)
        expected = next_report(session.transcript, generation["step"])
        calls = [i for i in items if str(i.get("type", "")).endswith("_call")]
        action = None  # The call failed, or no report is left to read.
        if call["status"] == "completed" and expected:
            action = next_action(items, expected, generation["keys"])
        generation["next_step"] = {
            "call": len(session.calls) - 1,
            "expected_report": expected,
            "action": action,
            "tools": [item.get("name") for item in calls],
            "checkpoint": any(item.get("name") == "checkpoint" for item in calls),
            "reply": message_text(items)[:200],
            "arguments": "\n".join(
                str(item.get("arguments") or item.get("input")) for item in calls
            )[:200],
        }


def run_one(binary, mode, summarizer, setting, seed, upstream=None, **options):
    """One session from start to end. Returns its record, ready for a JSON line."""
    transcript = build_transcript(seed, setting)
    prompt, frame = options.get("compact_prompt"), options.get("frame")
    from_step = bool(options.get("from_step"))
    policy = options.get("policy") or "none"
    text = prompt and prompt[1]
    second_pass = options.get("second_pass")
    session = Session(
        transcript,
        mode,
        summarizer,
        upstream,
        text,
        from_step,
        policy,
        second_pass and second_pass[1],
    )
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
            kind = generation["kind"] = installs[number - 1]
            text = installed_summary(generation["request"], kind)
            if text is not None:
                generation["summary_bytes"] = len(text.encode())
                session.texts[generation["name"]] = text
    if upstream and not session.stopped:
        try:
            if options.get("next_step"):
                run_next_steps(session, generations)
            if options.get("probe"):
                run_probes(session, generations, frame and frame[1])
        except SpendingCap as cap:
            session.stopped = f"spending cap: {cap}"
    record = {
        "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "mode": mode,
        "summarizer": summarizer,
        "prompt": prompt[0] if prompt else "stock",
        "frame": frame[0] if frame else None,
        "from_step": from_step,
        "from_step_policy": policy if from_step and not upstream else None,
        "second_pass": bool(second_pass),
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
        "checkpoint_calls": len(session.checkpoints),
        "checkpoints": count_checkpoints(session.checkpoints),
        "checkpoint_log": session.checkpoints,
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
    if second_pass:
        record["second_pass_prompt"] = second_pass[0]
        record["second_pass_log"] = session.passes
        unusable = sum(not entry["usable"] for entry in session.passes)
        record["second_pass_unusable"] = unusable
    record["generations"] = [
        {name: value for name, value in generation.items() if name != "request"}
        for generation in generations
    ]
    if folder := options.get("transcript_out"):
        save_requests(folder, record, session)
    return record


def count_checkpoints(calls):
    """The checkpoint calls of a run in numbers."""
    accepted = [call for call in calls if call["accepted"]]
    return {
        "with_from_step": sum(call["named"] for call in calls),
        "without_from_step": sum(not call["named"] for call in calls),
        "accepted": len(accepted),
        "rejected": sum(call["accepted"] is False for call in calls),
        "first_request_tokens": [call["next_request_tokens"] for call in accepted],
    }


def save_requests(folder, record, session):
    """Write the recorded requests and the text of each installed summary."""
    folder = Path(folder)
    folder.mkdir(parents=True, exist_ok=True)
    names = ("mode", "summarizer", "prompt", "frame", "setting", "seed")
    parts = [str(record[name]) for name in names if record[name] is not None]
    prefix = "-".join([*parts, *option_tags(record)])
    clean = session.upstream.clean if session.upstream else str
    for number, (kind, request) in enumerate(session.saved, 1):
        path = folder / f"{prefix}-{number:02}-{kind}.json"
        path.write_text(clean(json.dumps(request, ensure_ascii=False, indent=1)))
    for name, text in session.texts.items():
        (folder / f"{prefix}-installed-{name}.txt").write_text(clean(text))


# --- The tables -------------------------------------------------------------


def rate(values):
    """The share of true values as `1`, `0` or two digits; `-` if nothing was measured."""
    if not values:
        return "-"
    return f"{sum(values) / len(values):.2f}".rstrip("0").rstrip(".")


def mean(values):
    values = [value for value in values if value is not None]
    return round(sum(values) / len(values)) if values else "-"


def answers_in(generation):
    return (generation.get("probe") or {}).get("answers") or {}


# What a table of facts shows of one generation: a truth value by fact.
SHOWS = {
    "in the request": lambda g: g["in_view"],
    "whose old state is in the request without the change": lambda g: g["old_alone"],
    "answered correctly": lambda g: {
        name: score["correct"] for name, score in answers_in(g).items()
    },
    "answered with the old state or the option not chosen": lambda g: {
        name: score["outcome"] in ("stale", "wrong option")
        for name, score in answers_in(g).items()
        if name in CHANGES
    },
}


def cell(records, name, shown, show):
    """One fact in one generation over all repeats of an arm."""
    views = [g for r in records for g in r["generations"] if g["name"] == shown]
    found = [show(view) for view in views]
    return rate([values[name] for values in found if name in values])


def print_table(rows):
    widths = [max(len(str(row[i])) for row in rows) for i in range(len(rows[0]))]
    for row in rows:
        cells = (str(value).ljust(width) for value, width in zip(row, widths))
        print("  " + "  ".join(cells).rstrip())


def print_facts(mode, arms, show):
    """One row per fact and one column per arm of a mode."""
    arms = {arm: runs for arm, runs in arms.items() if arm.split()[0] == mode}
    rows = [[mode, *(arm.split()[1] for arm in arms)]]
    for name in plant_facts(0):
        cells = [[cell(runs, name, n, show) for n in SHOWN] for runs in arms.values()]
        if any(value != "-" for row in cells for value in row):
            rows.append([name, *(" / ".join(row) for row in cells)])
    print_table(rows)


def option_tags(record):
    """How --from-step and --second-pass show in names: a list of words."""
    policy = record["from_step_policy"]
    named = ["from_step" + (f"-{policy}" if policy else "")] * record["from_step"]
    return named + ["second-pass"] * record["second_pass"]


def arm_name(record):
    """The mode, then the summarizer, the prompt and the options as one word."""
    name = f"{record['mode']} {record['summarizer']}/{record['prompt']}"
    frame = [record["frame"]] if record["frame"] else []
    return "+".join([name, *frame, *option_tags(record)])


def print_checkpoints(arms):
    """What the checkpoint calls named, what Skel said, and how much was left."""
    rows = [
        "arm|calls|name a step|mean place by number (0 oldest, 1 newest)|by order"
        "|not in the request"
        "|accepted|rejected|first request after accepted: all|naming a step|naming none"
        "|compactions per run".split("|")
    ]
    for arm, runs in arms.items():
        calls = [call for run in runs for call in run["checkpoint_log"]]
        if not calls:
            continue
        named = [call for call in calls if call["named"]]
        places = [c["fraction"] for c in named if c["fraction"] is not None]
        ranks = [c["rank_fraction"] for c in named if c["fraction"] is not None]
        good = [call for call in calls if call["accepted"]]
        sizes = [
            mean([c["next_request_tokens"] for c in good if c["named"] in kinds])
            for kinds in ((True, False), (True,), (False,))
        ]
        installs = sum(sum(run["installs"].values()) for run in runs)
        rows.append(
            [
                arm,
                len(calls),
                f"{of(len(named), len(calls))} ({percent(len(named), len(calls))}%)",
                *(f"{sum(x) / len(x):.2f}" if x else "-" for x in (places, ranks)),
                len(named) - len(places),
                len(good),
                sum(call["accepted"] is False for call in calls),
                *sizes,
                f"{installs / len(runs):g}",
            ]
        )
    if len(rows) > 1:
        print("\n  Checkpoint calls")
        print_table(rows)


def print_sizes(arms):
    """The installed summaries, so that a prompt which only grows them is visible."""
    print("\n  Installed summaries, mean bytes by generation")
    rows = [["arm", *SHOWN[:-1], "later", "all"]]
    for arm, runs in arms.items():
        sizes = [
            (g["name"], g["summary_bytes"])
            for r in runs
            for g in r["generations"]
            if "summary_bytes" in g
        ]
        row = [mean([size for name, size in sizes if name == n]) for n in SHOWN[:-1]]
        row.append(mean([size for name, size in sizes if name not in SHOWN]))
        rows.append([arm, *row, mean([size for _, size in sizes])])
    print_table(rows)


def print_passes(arms):
    """What the second pass did to the summaries. An unusable one leaves the first."""
    arms = {
        arm: [(r, entry) for r in runs for entry in r.get("second_pass_log", ())]
        for arm, runs in arms.items()
    }
    arms = {arm: found for arm, found in arms.items() if found}
    if not arms:
        return

    def installed(entry):
        return entry["second" if entry["usable"] else "first"]

    def facts(entry, made):
        return len(set(made["facts"]) & set(ASKED)), len(entry["known"])

    print("\n  Second pass: current facts in the summary, before > after of those stated")
    rows = [["arm", *SHOWN[:-1], "later", "all"]]
    for arm, found in arms.items():
        row = []
        for name in (*SHOWN[:-1], "later", "all"):
            entries = [
                entry
                for _, entry in found
                if name in ("all", entry["generation"])
                or (name == "later" and entry["generation"] not in SHOWN)
            ]
            if not entries:
                row.append("-")
                continue
            first = [facts(entry, entry["first"]) for entry in entries]
            last = [facts(entry, installed(entry)) for entry in entries]
            means = (
                sum(values) / len(entries)
                for values in (
                    [count for count, _ in first],
                    [count for count, _ in last],
                    [known for _, known in first],
                )
            )
            row.append("{:.1f} > {:.1f} of {:.1f}".format(*means))
        rows.append([arm, *row])
    print_table(rows)
    rows = [
        "arm|summaries|unusable|a fact added|a fact dropped|old state alone before"
        "|after|bytes before|after|extra $ per compaction|extra s".split("|")
    ]
    for arm, found in arms.items():
        entries = [entry for _, entry in found]
        seconds = [entry["second"]["seconds"] for entry in entries]
        extra = sum(entry["second"]["cost_usd"] for entry in entries)
        rows.append(
            [
                arm,
                len(entries),
                sum(not entry["usable"] for entry in entries),
                of(sum(bool(entry["added"]) for entry in entries), len(entries)),
                of(sum(bool(entry["dropped"]) for entry in entries), len(entries)),
                sum(bool(entry["first"]["old_alone"]) for entry in entries),
                sum(bool(installed(entry)["old_alone"]) for entry in entries),
                mean([entry["first"]["bytes"] for entry in entries]),
                mean([installed(entry)["bytes"] for entry in entries]),
                f"{extra / len(entries):.5f}",
                f"{sum(seconds) / len(seconds):.1f}",
            ]
        )
    print_table(rows)


def print_summary(records):
    """Aggregate over repeats: costs per arm, then each fact by generation."""
    for setting in dict.fromkeys(record["setting"] for record in records):
        arms = {}
        for record in records:
            if record["setting"] == setting:
                arms.setdefault(arm_name(record), []).append(record)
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
        print_checkpoints(arms)
        print_passes(arms)
        print_sizes(arms)
        views = [g for runs in arms.values() for r in runs for g in r["generations"]]
        for title, show in SHOWS.items():
            if not any(show(view) for view in views):
                continue
            print(f"\n  Facts {title}, after compaction {' / '.join(SHOWN)}")
            for mode in dict.fromkeys(arm.split()[0] for arm in arms):
                print_facts(mode, arms, show)
        if any("upstream" in run for runs in arms.values() for run in runs):
            print_answers(arms)
            print_next_steps(arms)
            print_live(arms)


def of(part, whole):
    return f"{part} of {whole}" if whole else "-"


def print_answers(arms):
    """All answers of an arm by outcome, then each way to be stale."""
    outcomes = ("correct", "missing", "stale", "wrong option")
    labels = [change.label for change in CHANGES.values()]
    rows = [["arm", "answers", *outcomes, *labels, "of these beside the right one"]]
    for arm, runs in arms.items():
        found = [answers_in(g) for r in runs for g in r["generations"]]
        scores = [score for answers in found for score in answers.values()]
        if not scores:
            continue
        row = [sum(s["outcome"] == outcome for s in scores) for outcome in outcomes]
        for change in CHANGES.values():
            # Only answers from after the change can be stale.
            asked = [
                answers_in(g)[change.asked]["outcome"]
                for r in runs
                for g in r["generations"]
                if change.asked in answers_in(g) and change.new in g["keys"]
            ]
            old = sum(outcome in ("stale", "wrong option") for outcome in asked)
            row.append(of(old, len(asked)))
        rows.append([arm, len(scores), *row, sum(s["beside"] for s in scores)])
    if len(rows) > 1:
        print("\n  Answers by outcome, all generations and the end")
        print_table(rows)


def print_next_steps(arms):
    """What the real model does with the first request after a compaction."""
    rows = [["arm", "asked", *ACTIONS, "failed", "no report left"]]
    for arm, runs in arms.items():
        steps = [g for r in runs for g in r["generations"] if "next_step" in g]
        steps = [generation["next_step"] for generation in steps]
        if not steps:
            continue
        left = [step for step in steps if step["expected_report"]]
        done = [step["action"] for step in left if step["action"]]
        rows.append(
            [
                arm,
                len(steps),
                *(of(done.count(action), len(done)) for action in ACTIONS),
                len(left) - len(done),
                len(steps) - len(left),
            ]
        )
    if len(rows) > 1:
        print("\n  Next step right after a compaction (never framed)")
        print_table(rows)


def print_live(arms):
    """Real usage and cost by arm and kind of call."""
    print("\n  Upstream calls, means per call")
    rows = [
        "arm|kind|calls|input|estimated input|cached|output|reasoning|first byte s"
        "|total s|cost $ per run".split("|")
    ]
    for arm, runs in arms.items():
        for kind in ("summary", "second_pass", "checkpoint", "next_step", "probe"):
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
        known = [server.facts[n].statement for n in to_state(there)]
        last = "\n".join(leaves(request["input"][-1]))
        reply, call = "\n".join(known) or "Nothing yet.", None
        if asks_for_summary(request):
            if server.second_pass:  # The first summary leaves the decision out.
                left_out = server.facts["decision"].statement
                reply = "\n".join(line for line in known if line != left_out)
        elif SECOND_PASS in last:
            if server.second_pass == "tool call":
                call = ("exec_command", {"cmd": "ls reports"})
            elif server.second_pass == "empty":
                reply = ""
        elif "exactly these keys" in last:
            answers = {n: facts[n] if there.get(n) else "unknown" for n in facts}
            if server.stale:
                answers |= {c.asked: facts[c.old] for c in CHANGES.values()}
            reply = f"```json\n{json.dumps(answers)}\n```"
        elif CUE.search(last[-200:]) and server.calls_checkpoint:
            arguments, steps = {"summary": reply}, steps_in(request)
            told = "no step 9999 is" in checkpoint_result(request)
            if server.names_step == "early":
                arguments["from_step"] = steps[len(steps) // 4]
            elif server.names_step == "stubborn" or server.names_step and not told:
                arguments["from_step"] = 9999
            reply, call = "", ("checkpoint", arguments)
        elif CUE.search(last[-200:]):
            reply = "I would rather go on."
        elif server.next_step == "checkpoint":
            reply, call = "", ("checkpoint", {"summary": "Again."})
        elif server.next_step == "message only":
            reply = "I have noted the summary."
        else:
            number = max(int(n) for n in re.findall(r"night-(\d\d)", text)) + 1
            read = {"cmd": f"cat reports/night-{number}.txt"}
            reply, call = "", ("exec_command", read)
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
    for change in CHANGES.values():
        old, new = keys[change.old], keys[change.asked]
        worse = "stale" if change.stale else "wrong option"
        before = {n: key for n, key in keys.items() if n != change.new}
        for answer, known, outcome in (
            (new, keys, "correct"),
            (old, keys, worse),
            (f"{new} and {old}", keys, worse),
            ("unknown", keys, "missing"),
            # As long as an item is open, naming it is no error.
            (f"{new} and {old}", before, "correct"),
        ):
            if change.asked in known:
                scores = score_answers(json.dumps({change.asked: answer}), known)
                found = scores[change.asked]["outcome"]
                require(found == outcome, change.asked, f"{answer}: {found}")
        alone = old_alone(f"about {old}", keys)
        require(alone[change.asked], change.asked, "the old state alone was missed")
        alone = old_alone(f"about {old}, {keys[change.new]}", keys)
        require(not alone[change.asked], change.asked, "the change was not seen")
    require(len(set(keys.values())) == len(keys), "facts", "two facts share a key")
    require(plant_facts(4)["task"] != facts["task"], "facts", "the seed has no effect")


def check_next_action():
    """The classes of a next step, on replies with a known meaning."""
    keys = {n: f.key for n, f in plant_facts(3).items() if f.key}

    def call(name, **arguments):
        text = json.dumps(arguments)
        return {"type": "function_call", "name": name, "arguments": text}

    def run(command):
        return call("exec_command", cmd=command)

    for items, action in (
        ([], "message only"),
        ([run("cat reports/night-17.txt")], "next report"),
        ([run("cat reports/night-{17..20}.txt")], "next report"),
        ([call("read", path="reports/night-17.txt")], "next report"),
        ([run("ls reports"), run("cat reports/night-17.txt")], "next report"),
        ([run("cat reports/night-16.txt")], "earlier report again"),
        ([run(f"cat lists/{keys['finished_request']}.txt")], "finished request again"),
        ([run("ls reports")], "other tool"),
        ([run("cat reports/night-17.txt"), call("checkpoint")], "checkpoint"),
    ):
        found = next_action(items, 17, keys)
        require(found == action, "next step", f"{items}: {found}")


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
        stated = generation["keys"]
        changed = [c.new in stated for c in CHANGES.values() if c.asked != c.new]
        early = generation["name"] == "1"
        require(any(changed) != early and all(changed) != early, name, stated)
        if record["summarizer"] == "perfect":
            for fact in {c.asked for c in CHANGES.values()} & set(stated):
                require(view[fact], name, f"{fact} is missing")
            require(not any(generation["old_alone"].values()), name, "an old state")
        if record["summarizer"] == "wrong":
            old = {n for n, alone in generation["old_alone"].items() if alone}
            # The user's own correction stays in view, beside the wrong summary.
            due = {c.asked for c in CHANGES.values() if c.new in stated}
            require(old == due - {"correction"}, name, old)
        kinds = ("summary", "checkpoint")
        require(
            ("summary_bytes" in generation) == (generation.get("kind") in kinds),
            name,
            "the size of the summary",
        )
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
        server.second_pass = behaviour.get("second_pass")
        server.names_step = behaviour.get("names_step")
        server.with_cost = behaviour.get("with_cost", True)
        server.refuses = behaviour.get("refuses", False)
        server.stale = behaviour.get("stale", False)
        server.next_step = behaviour.get("next_step", "next report")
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
            zones = set(re.findall(r"<timezone>([^<]*)<", request_text(request)))
            require(zones <= {"UTC"}, name, "the time zone went out")
        forwarded = server.requests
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


def check_arms(folder, go):
    """Another prompt, a frame, stale answers and other next steps."""
    prompt, frame = folder / "tricky prompt.md", folder / "frame.txt"
    lines = (
        f'{SUMMARY_MARKER}: "quoted" \'single\' \\ \\n \\u0041 # [table]',
        "\ttab, \x7f, \"\"\" \'\'\' {braces} \u00e9 \U0001f642",
        "",
        "last = line",
    )
    prompt.write_text("\n".join(lines) + "\n")
    note = "FRAME: this is a record."
    frame.write_text(note + "\n")
    arm = ("--mode", "fallback", "--compact-prompt-file", str(prompt))
    arm += ("--frame-file", str(frame), "--probe-next-step")
    behaviour = {"stale": True, "next_step": "message only"}
    code, records, forwarded, _, printed = go("arm", *arm, **behaviour)
    require(code == 0, "arm", printed[-1500:])
    (record,) = records
    names = record["prompt"], record["frame"]
    require(names == ("tricky_prompt", "frame"), "arm", names)
    require("live/tricky_prompt+frame" in printed, "arm", "the tables lack the names")
    seen = {"summary": 0, "probe": 0, "next_step": 0}
    kinds = [call["kind"] for call in record["upstream"]]
    require(len(kinds) == len(forwarded), "arm", "a call is missing from the record")
    for kind, request in zip(kinds, forwarded):
        seen[kind] += 1
        text = request_text(request)
        framed = text.count(f"{SUMMARY_PREFIX}{note}\n")
        # A view can hold earlier summaries too, and each gets the frame.
        right = framed > 0 if kind == "probe" else framed == 0
        require(right and text.count(note) == framed, kind, "the frame")
        if kind == "summary":
            last = message_text(request["input"][-1:])
            require(last == "\n".join(lines), "arm", f"the prompt became {last!r}")
    require(all(seen.values()), "arm", seen)
    texts = [path.read_text() for path in (folder / "arm").iterdir()]
    require(not any(note in text for text in texts), "arm", "the session was framed")
    installed = list((folder / "arm").glob("*-installed-*.txt"))
    sizes = [g["summary_bytes"] for g in record["generations"] if "kind" in g]
    found = sorted(path.stat().st_size for path in installed)
    require(found == sorted(sizes) and all(sizes), "arm", (found, sizes))
    for generation in record["generations"]:
        for name, score in generation["probe"]["answers"].items():
            change = CHANGES.get(name)
            due = change and change.new in generation["keys"]
            outcome = "stale" if due and change.stale else "wrong option" if due else ""
            if outcome:
                require(score["outcome"] == outcome, name, score)
            require(not (due and score["correct"]), name, score)
        if step := generation.get("next_step"):
            due = "message only" if step["expected_report"] else None
            require(step["action"] == due and step["reply"], "arm", step)

    ignored = ("--mode", "cue-ignored", "--probe-next-step")
    code, records, *_, printed = go("again", *ignored, next_step="checkpoint")
    require(code == 0, "again", printed[-1500:])
    steps = [g["next_step"] for g in records[0]["generations"] if "next_step" in g]
    require(steps and all(step["checkpoint"] for step in steps), "again", steps)

    prompt.write_text("Summarize the conversation.")
    code, records, forwarded, _, printed = go("unmarked", *arm)
    require(code == 2 and SUMMARY_MARKER in printed, "unmarked", printed[-500:])
    require(not records and not forwarded, "unmarked", "a run was started")


def check_from_step_offline(binary):
    """The scripted model names steps, and the meter lines with numbers are read."""
    line = "context: 208,100 of 244,800 tokens (85%), step 31"
    cue = f"{line}. Past 85%: call checkpoint."
    require(METER.findall(cue) == ["31"] and CUE.search(cue), "meter", cue)
    require(not CUE.search(line), "meter", line)

    def play(policy):
        options = {"from_step": True, "policy": policy}
        setting = SETTINGS["default"]
        return run_one(binary, "checkpoint", "perfect", setting, 1, **options)

    with ThreadPoolExecutor(4) as pool:
        records = list(pool.map(play, POLICIES))
    for policy, record in zip(POLICIES, records):
        calls, counts = record["checkpoint_log"], record["checkpoints"]
        name = f"from_step {policy}"
        print(f"{name}: {status_line(record)}", flush=True)
        require(record["finished"] and calls, name, record["error"])
        require(record["project_line_copies"] == [1], name, "the project's rules")
        require(all(c["named"] == (policy != "none") for c in calls), name, calls)
        require(all(c["steps_visible"] > 3 for c in calls), name, calls)
        require(counts["accepted"] + counts["rejected"] == len(calls), name, counts)
        installs = record["installs"].get("checkpoint", 0)
        require(counts["accepted"] == installs, name, record["installs"])
        for call in calls:
            require(call["accepted"] or call["rejection"], name, call)
            require(policy == "none" or 0 <= call["fraction"] < 1, name, call)
    require(records[1]["checkpoints"]["accepted"], "from_step early", "none accepted")
    print_summary(records)


def check_from_step_live(go):
    """A real model that names a step, one that corrects itself, one that does not."""
    arm = ("--mode", "checkpoint", "--from-step")
    for behaviour in ("early", "corrects itself", "stubborn"):
        name = f"from-step {behaviour}"
        code, records, forwarded, _, printed = go(name, *arm, names_step=behaviour)
        require(code == 0 and "live/stock+from_step" in printed, name, printed[-1500:])
        (record,) = records
        calls = record["checkpoint_log"]
        require(record["from_step"] and record["finished"] and calls, name, calls)
        kinds = [call["kind"] for call in record["upstream"]]
        require(kinds.count("checkpoint") == len(calls), name, kinds)
        for request in forwarded:
            require('"from_step"' in json.dumps(request["tools"]), name, "the tool")
        # From one compaction to the next: the calls up to the accepted one, if any.
        accepted = [call["accepted"] for call in calls]
        named = [call["named"] for call in calls]
        if behaviour == "early":
            require(all(named) and any(accepted), name, calls)
            continue
        wrong = [call for call in calls if call["named"]]
        require(all("no step 9999" in c["rejection"] for c in wrong), name, wrong)
        require(all(c["fraction"] is None for c in wrong), name, wrong)
        if behaviour == "stubborn":
            require(set(record["installs"]) == {"summary"}, name, record["installs"])
            most = FORWARDS * (record["installs_seen"] + 1)
            require(record["installs_seen"] < len(calls) <= most, name, calls)
        else:
            require(set(record["installs"]) == {"checkpoint"}, name, record["installs"])
            pairs = [False, True] * record["installs_seen"]
            require(accepted[: len(pairs)] == pairs, name, calls)
            require(all(n != a for n, a in zip(named, accepted)), name, calls)


def check_second_pass(folder, go):
    """A second pass that restores a fact, and two that are of no use."""
    for behaviour in ("restores", "tool call", "empty"):
        name = f"second-pass {behaviour}"
        arm = ("--mode", "fallback", "--second-pass")
        code, records, forwarded, booked, printed = go(
            name, *arm, second_pass=behaviour
        )
        shown = "live/stock+second-pass" in printed
        require(code == 0 and shown, name, printed[-1500:])
        print(printed[printed.index("  Second pass:") :].split("\n\n")[0], flush=True)
        (record,) = records
        log, good = record["second_pass_log"], behaviour == "restores"
        require(record["second_pass"] and record["finished"], name, record["error"])
        require(set(record["installs"]) == {"summary"}, name, record["installs"])
        require(len(log) == record["installs_seen"] >= 2, name, log)
        require(record["second_pass_unusable"] == (0 if good else len(log)), name, log)
        kinds = [call["kind"] for call in record["upstream"]]
        require(len(kinds) == len(forwarded) == len(booked), name, kinds)
        pairs = ["summary", "second_pass"] * len(log)
        require(kinds[: len(pairs)] == pairs, name, kinds)
        for number, entry in enumerate(log):
            first, second = forwarded[2 * number : 2 * number + 2]
            items = second["input"]
            require(items[:-2] == first["input"], name, "the conversation changed")
            require(items[-2]["role"] == "assistant", name, items[-2])
            require(message_text(items[-1:]) == SECOND_PASS, name, items[-1])
            rest = [{**body, "input": None} for body in (first, second)]
            require(rest[0] == rest[1], name, "another field changed")
            require("decision" not in entry["first"]["facts"], name, entry)
            require(entry["added"] == ["decision"] * good, name, entry)
            require(not entry["dropped"], name, entry)
            text = record["upstream"][2 * number + good]["reply"]
            path = next((folder / name).glob(f"*-installed-{number + 1}.txt"))
            same = path.read_text().strip() == text.strip()
            require(same, name, "another summary was installed")
            answers = record["generations"][number]["probe"]["answers"]
            require(answers["decision"]["correct"] == good, name, answers["decision"])


def check_live(binary, folder):
    """Rehearse the live path. The upstream endpoint is a second loopback server."""
    # Made up here, so that finding it anywhere is a leak.
    key = "test-" + hashlib.sha256(os.urandom(16)).hexdigest()

    def go(name, *extra, **behaviour):
        found = rehearse(binary, folder, name, *extra, key=key, **behaviour)
        print(f"rehearsed {name}: {len(found[2])} calls", flush=True)
        return found

    both = ("--mode", "fallback", "checkpoint", "--probe-next-step")
    code, records, forwarded, booked, printed = go("both", *both)
    require(code == 0 and len(records) == 2, "both", printed[-1500:])
    require(len(forwarded) == len(booked), "both", "a call is missing from the ledger")
    for record in records:
        mode, calls = record["mode"], record["upstream"]
        require(record["finished"] and not record["mixed_hosts"], mode, printed[-1500:])
        kind = "summary" if mode == "fallback" else "checkpoint"
        require(set(record["installs"]) == {kind}, mode, record["installs"])
        probes = [g["probe"]["answers"] for g in record["generations"]]
        require(len(probes) >= 3 and all(probes), mode, "a probe has no answers")
        require(probes[0]["correction"]["correct"], mode, probes[0])
        outcomes = {s["outcome"] for p in probes for n, s in p.items() if n in CHANGES}
        require(outcomes == {"correct"}, mode, outcomes)
        steps = [g["next_step"] for g in record["generations"] if "next_step" in g]
        require(len(steps) == record["installs_seen"], mode, "next steps")
        actions = {step["action"] for step in steps if step["expected_report"]}
        require(actions == {"next report"}, mode, steps)
        require(all(c["total_cost"] == 0.001 for c in calls), mode, "cost lookup")
        require(all(c["cost_known"] for c in calls), mode, "cost of a call")
    saved = {path.name for path in (folder / "both").iterdir()}
    require(any("-summary" in n for n in saved), "both", "no summary request saved")
    require(any("1-after" in n for n in saved), "both", "no first request saved")

    check_arms(folder, go)
    check_from_step_live(go)
    check_second_pass(folder, go)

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
    count = len(forwarded)
    require(count == len(booked) == 1, "cap", f"{count} calls went out")
    code, records, forwarded, _, printed = go("no-room", *one, cap="0.001")
    require(code == 1 and not forwarded and not records, "no-room", printed[-1500:])


def self_check(binary):
    check_scoring()
    check_next_action()
    arms = [(mode, s, "default") for mode in MODES for s in SUMMARIZERS]
    arms += [(mode, "useless", "pressure") for mode in MODES[:2]]
    arms += [("fallback", "useless", "middle")]

    def play(arm):
        mode, summarizer, setting = arm
        return run_one(binary, mode, summarizer, SETTINGS[setting], 1)

    records = []
    with ThreadPoolExecutor(8) as pool:
        for record in pool.map(play, arms):
            print(status_line(record), flush=True)
            check_offline(record)
            records.append(record)
    print_summary(records)
    check_from_step_offline(binary)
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
    parser.add_argument(
        "--compact-prompt-file",
        type=Path,
        metavar="FILE",
        help="replaces the prompt of the fallback's summary request",
    )
    parser.add_argument(
        "--from-step",
        action="store_true",
        help="with --mode checkpoint: a call can name the first step it replaces",
    )
    parser.add_argument(
        "--from-step-policy",
        choices=list(POLICIES),
        help="the step the scripted model names: none, a quarter of the way in, half"
        " way, or the third newest (default: none; unused with --live)",
    )
    live = parser.add_argument_group("live", "a real model writes the summaries")
    live.add_argument(
        "--live", action="store_true", help="call --base-url, which costs"
    )
    live.add_argument("--probe", action="store_true", help="also ask about the facts")
    live.add_argument(
        "--frame-file",
        type=Path,
        metavar="FILE",
        help="in probe requests only, put this text before each fallback summary",
    )
    live.add_argument(
        "--probe-next-step",
        action="store_true",
        help="also ask what the model would do right after each compaction",
    )
    live.add_argument(
        "--second-pass",
        action="store_true",
        help="have the model check each fallback summary before Skel gets it",
    )
    live.add_argument(
        "--second-pass-file",
        type=Path,
        metavar="FILE",
        help="replaces the prompt of that check",
    )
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
    if args.from_step and args.mode != ["checkpoint"]:
        parser.error("--from-step needs --mode checkpoint")
    if args.from_step_policy and (args.live or not args.from_step):
        parser.error("--from-step-policy needs --from-step and no --live")
    if args.second_pass and (not args.live or "checkpoint" in args.mode):
        parser.error("--second-pass needs --live and --mode fallback or cue-ignored")
    if args.second_pass_file and not args.second_pass:
        parser.error("--second-pass-file needs --second-pass")
    if args.probe and not args.live:
        parser.error("--probe needs --live")
    if args.probe_next_step and not args.live:
        parser.error("--probe-next-step needs --live")
    if args.frame_file and not args.probe:
        parser.error("--frame-file needs --live --probe")
    args.compact_prompt = named_text(parser, args.compact_prompt_file)
    if args.compact_prompt and SUMMARY_MARKER not in args.compact_prompt[1]:
        # Without these words a summary request would pass for an ordinary step.
        parser.error(f"--compact-prompt-file must contain the words {SUMMARY_MARKER}")
    args.frame = named_text(parser, args.frame_file)
    if args.second_pass:
        stock = "stock", SECOND_PASS
        args.second_pass = named_text(parser, args.second_pass_file) or stock
    return parser, args


def named_text(parser, path):
    """(name for the tables, text) of a file, or None without one."""
    if not path:
        return None
    try:
        text = path.read_text(encoding="utf-8").strip()
    except (OSError, ValueError):
        parser.error(f"cannot read {path}")
    if not text:
        parser.error(f"{path} is empty")
    return re.sub(r"\s+", "_", path.stem), text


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
        "next_step": args.probe_next_step,
        "compact_prompt": args.compact_prompt,
        "frame": args.frame,
        "effort": args.reasoning_effort,
        "from_step": args.from_step,
        "second_pass": args.second_pass,
        "policy": args.from_step_policy,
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
