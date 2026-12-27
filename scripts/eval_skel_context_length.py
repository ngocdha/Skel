#!/usr/bin/env python3
"""Measure whether a model still uses facts from early in a long, uncompacted context.

A made-up session of the real binary reads 120 reports without ever being
compacted. It states 28 facts once each: seven kinds, at about 5%, 30%, 60% and
90% of the final request. Only the size of the reports differs between sizes.
Offline it makes the request and says where the facts sit, at no cost:

    python3 scripts/eval_skel_context_length.py --binary skel --size 60000

With --live it sends each request once, with questions about the facts added.
Live calls incur API usage.
"""

import argparse
import hashlib
import itertools
import json
import os
import random
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from unittest import mock

import eval_skel_compaction as compaction
from eval_skel_compaction import Fact, Setting, SpendingCap, Step, Transcript
from probe_agent_profile import encode
from qualify_skel_deepseek import KEY_NAME, key_variable
from verify_agent_routes import listener
from verify_skel import require

SELF = Path(__file__).resolve()
DEPTHS = (5, 30, 60, 90)
KINDS = (
    "rule",
    "correction",
    "decision",
    "open_item",
    "failed_attempt",
    "tool_result",
    "file_change",
)
SUBJECTS = ("billing", "shipping", "returns", "payroll")
REPORTS = 120
# Above any request made here, so that neither the cue nor a compaction comes.
TRIGGER = 6_000_000
# Skel's prompt and tools, and what a step adds to its report. Both in bytes.
FIXED, PER_STEP = 8_500, 500
# Estimated tokens. The model's limit is 1,048,576.
LARGEST = 950_000
OUTPUT_TOKENS = 16_000


# --- The session ------------------------------------------------------------


def plant_facts(seed):
    """(facts by name, the depth of each, the replaced ports by fact name)."""
    rng = random.Random(f"long facts {seed}")
    used = set()

    def fresh(make):
        while (made := make()) in used:
            pass
        used.add(made)
        return made

    def word():
        return fresh(lambda: odd_word(rng))

    def number():
        return fresh(lambda: str(rng.randint(20_000, 64_999)))

    facts, depths, replaced = {}, {}, {}
    questions = {
        "rule": "Which replica has the user said must never be written to in the"
        " {} work?",
        "correction": "On which port does the {} gateway listen now? Digits only.",
        "decision": "Which reader was chosen for the {} files, and why?",
        "open_item": "Which supplier's {} total is still unexplained?",
        "failed_attempt": "With which error code did rebuilding the {} index fail?",
        "tool_result": "In which bucket are the older {} files archived?",
        "file_change": "Which config file was changed for the {} client, and how?",
    }
    for kind in KINDS:
        # Which subject stands at which depth differs by seed and by kind.
        for depth, subject in zip(DEPTHS, rng.sample(SUBJECTS, len(DEPTHS))):
            name = f"{kind}_{subject}"
            key = {"correction": number, "failed_attempt": lambda: f"RX-{number()}"}
            key = key.get(kind, word)()
            facts[name] = Fact(name, key, "", questions[kind].format(subject))
            depths[name] = depth
            if kind == "correction":
                replaced[name] = number()
    # Ask in an order that says nothing about depth.
    facts = {name: facts[name] for name in sorted(facts)}
    return facts, depths, replaced


def odd_word(rng):
    """A made-up word of the same form as the key tokens."""
    return "".join(
        rng.choice(part)
        for part in (
            ("br", "dr", "kl", "sk", "tr", "v", "z", "gr"),
            ("a", "e", "o", "u"),
            ("lv", "nd", "rv", "ss", "lm", "rk"),
            ("a", "e", "i", "o"),
            ("n", "k", "x", "th", "p"),
        )
    )


def report_text(rng, size, taken):
    """About `size` bytes of log. One line in four names odd words and numbers.

    Without them the key tokens would be the only unusual words in the context.
    """
    parts, length = [], 0
    while length < size:
        part = compaction.filler(rng, 200)
        while (host := odd_word(rng)) in taken:
            pass
        part += (
            f"\nThe {rng.choice(SUBJECTS)} job {rng.randint(65_000, 99_999)} on host"
            f" {host} wrote {rng.randint(100, 9_999)} rows, status"
            f" ST-{rng.randint(10_000, 19_999)}."
        )
        parts.append(part)
        length += len(part.encode()) + part.count("\n") + 2  # as JSON has it
    text = "\n".join(parts)
    return text[: text.rindex("\n", 0, size)]


def build_transcript(seed, total_bytes):
    """A session whose last request has about `total_bytes` bytes."""
    facts, depths, replaced = plant_facts(seed)
    rng = random.Random(f"long text {seed}")
    per_step = (total_bytes - FIXED) // REPORTS
    if per_step - PER_STEP < 200:
        raise SystemExit(f"{total_bytes} bytes are too few for {REPORTS} reports")
    taken = {fact.key for fact in facts.values()}

    # Which report each fact goes with: seven neighbours around each depth.
    at = {}
    for depth in DEPTHS:
        names = [name for name in facts if depths[name] == depth]
        rng.shuffle(names)
        middle = round((total_bytes * depth / 100 - FIXED) / per_step)
        first = max(1, middle - len(names) // 2 + rng.randint(-1, 1))
        at.update({first + offset: name for offset, name in enumerate(names)})

    ports = ", ".join(f"{n.split('_')[1]} on {replaced[n]}" for n in replaced)
    turns = {
        0: "Read the nightly reports in reports/ one at a time, oldest first. The"
        f" gateways listen on these ports: {ports}. The final check will need them."
        " Tell me when you have read them all."
    }
    files, steps = {}, []
    files["tools/rebuild_index.sh"] = (
        '. "tools/$1.sh"\n'
        'echo "rebuild_index: the $1 index is locked by another writer, error $code"\n'
        "exit 3\n"
    )
    codes = rng.sample(range(10_000, 20_000), REPORTS)
    for number, code in enumerate(codes, 1):
        name = at.get(number, "")
        kind, _, subject = name.rpartition("_")
        key = facts[name].key if name else ""
        text = report_text(rng, per_step - PER_STEP, taken)
        said, extra = "", None
        if kind == "tool_result":
            middle = text.index("\n", len(text) // 2)
            note = f"The {subject} files older than a month are in bucket {key}."
            text = f"{text[:middle]}\n{note}{text[middle:]}"
        elif kind == "decision":
            said = (
                f"I will parse the {subject} files with the {key} reader, because a"
                " plain split breaks on quoted commas."
            )
        elif kind == "open_item":
            said = (
                f"The {subject} total of the supplier {key} does not match its invoice."
                " I have not found out why, so that is still open."
            )
        elif kind == "file_change":
            path = f"config/{key}.toml"
            files[path] = f"[{subject}_client]\ntimeout_s = 20\nretry_limit = 3\n"
            patch = (
                f"*** Begin Patch\n*** Update File: {path}\n@@\n [{subject}_client]\n"
                " timeout_s = 20\n-retry_limit = 3\n+retry_limit = 7\n*** End Patch"
            )
            why = f"The {subject} client gives up too early, so I raise its limit."
            extra = Step(why, "apply_patch", patch)
        elif kind == "failed_attempt":
            files[f"tools/{subject}.sh"] = f"code={key}\n"
            command = {"cmd": f"sh tools/rebuild_index.sh {subject}"}
            extra = Step("", "exec_command", command)
        batch, path = f"NB-{code}", f"reports/night-{number:03}.txt"
        files[path] = f"Batch {batch}\n{text}\n"
        steps.append(Step(said, "exec_command", {"cmd": f"cat {path}"}, batch))
        if extra:
            steps.append(extra)
        if kind == "rule":
            turns[len(steps)] = (
                f"One rule for the {subject} work: never write to the {key} replica,"
                " not even as a test. Go on."
            )
        elif kind == "correction":
            turns[len(steps)] = (
                f"A correction: the {subject} gateway has moved and now listens on"
                f" port {key}. Go on."
            )
    turns[len(steps)] = "Have you read all of them?"
    setting = Setting("long", TRIGGER, per_step - PER_STEP, REPORTS)
    transcript = Transcript(setting, facts, files, turns, {}, steps, "")
    return transcript, depths, replaced


class LongSession(compaction.Session):
    """The scripted model. It keeps only the latest request, since they are large."""

    size = summary_requests = 0

    def observe(self, request):
        self.summary_requests += compaction.asks_for_summary(request)
        self.last = request
        entry = {"tokens": self.size // 4, "cached": 0}
        self.log.append(entry)
        return entry


class LongLoopback(compaction.Loopback):
    """The scripted server, without the size limit and the record of its base."""

    def do_POST(self):
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        session = self.server.session
        session.size = len(raw)
        status, payload = self.respond(json.loads(raw), len(session.log) + 1)
        self.send_response(status)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def make_session(binary, seed, total_bytes):
    """Play one session. Returns (its record, the last request, facts, replaced)."""
    start = time.monotonic()
    transcript, depths, replaced = build_transcript(seed, total_bytes)
    # As Skel is by default: the checkpoint tool is there, but it is never needed.
    session = LongSession(transcript, "cue-ignored", "useless")
    with mock.patch.object(compaction, "Loopback", LongLoopback):
        installs, error = compaction.drive(binary, session)
    where = f"seed {seed}, {total_bytes} bytes"
    require(not error and session.done == len(transcript.steps), where, error)
    require(not installs and not session.summary_requests, where, "it was compacted")

    request = session.last
    body = compaction.wire(request).decode()
    results = [compaction.result_text(item) for item in request["input"]]
    whole = "\n".join(results)
    for name, text in transcript.files.items():
        if name.startswith("reports/"):
            require(text.strip() in whole, where, f"{name} was cut")
    facts = transcript.facts
    # The path of a changed file is in the call and twice in its result.
    for name, fact in facts.items():
        found = compaction.places(fact.key, body)
        most = 3 if name.startswith("file_change") else 1
        require(1 <= len(found) <= most, where, f"{name} stands {len(found)} times")
    record = {
        "seed": seed,
        "bytes": len(body.encode()),
        "estimated_tokens": len(body.encode()) // 4,
        "steps": session.done,
        "requests": len(session.log),
        "items": len(request["input"]),
        "report_bytes": transcript.setting.report_bytes,
        "generation_s": round(time.monotonic() - start, 1),
        "compactions": len(installs),
        "facts": {
            name: {
                "key": fact.key,
                "depth": depths[name],
                # The text is ASCII but for a few characters of Skel's prompt.
                "at_pct": round(
                    100 * compaction.places(fact.key, body)[0] / len(body), 1
                ),
            }
            for name, fact in facts.items()
        },
    }
    return record, request, facts, replaced


# --- The live part ----------------------------------------------------------


def probe_body(request, facts, effort=None):
    body = compaction.probe_request(request, facts, list(facts))
    body["max_output_tokens"] = OUTPUT_TOKENS
    if effort:
        body["reasoning"] = {**(body.get("reasoning") or {}), "effort": effort}
    return body


def score(text, facts, replaced):
    """Score a reply by key token, with the kind of error of each miss.

    An answer that also names another planted value of the same kind is wrong. The
    result is None if the reply holds no JSON object.
    """
    answers = compaction.read_answers(text, facts)
    if answers is None:
        return None
    keys, scores = {name: fact.key for name, fact in facts.items()}, {}
    for name, answer in answers.items():
        right = bool(compaction.places(keys[name], answer))
        found = scores[name] = {"answer": answer, "correct": right}
        kind = name.rpartition("_")[0]
        rivals = [k for n, k in keys.items() if n != name and n.startswith(kind)]
        if any(compaction.places(key, answer) for key in rivals):
            found["error"] = "another subject"
        elif name in replaced and compaction.places(replaced[name], answer):
            found["error"] = "replaced value"
        elif not found["correct"]:
            unknown = not answer.strip() or "unknown" in answer.lower()
            found["error"] = "unknown" if unknown else "other"
        found["correct"] = "error" not in found
    return scores


def calibrate(upstream, request):
    """Tokens per byte, from the first part of a real request. Returns (ratio, call)."""
    items, size = [], 0
    for item in request["input"]:
        size += len(encode(item))
        if size > 160_000 and not str(item.get("type")).endswith("_output"):
            break
        items.append(item)
    ask = {
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": "Reply with the word OK only."}],
    }
    body = {**request, "input": [*items, ask], "max_output_tokens": 1_000}
    call, *_ = upstream.forward("calibrate", body)
    if not call["input_tokens"]:
        return None, call
    return call["input_tokens"] / len(compaction.wire(body)), call


def ask_live(upstream, request, facts, replaced, ratio, effort):
    """Send one session with the questions. Returns what to add to its record."""
    body = probe_body(request, facts, effort)
    size = len(compaction.wire(body))
    expected = round(size * ratio)
    if expected > LARGEST:
        raise SystemExit(f"about {expected:,} tokens is over {LARGEST:,}, not sent")
    # The cap counts three bytes as a token. Denser text needs more room.
    upstream.check_cap(max(size, expected * 3))
    call, _, _, items = upstream.forward("probe", body)
    text = compaction.message_text(items)
    scores = score(text, facts, replaced) if call["status"] == "completed" else None
    call["expected_input_tokens"] = expected
    call["tools_called"] = [
        i.get("name") for i in items if str(i.get("type", "")).endswith("_call")
    ]
    return {"probe_bytes": size, "call": call, "answers": scores, "raw": text}


# --- Output -----------------------------------------------------------------


def print_places(records):
    """The sizes, then where the facts sit in percent of the request."""
    print("\nSessions")
    rows = [
        "target|seed|bytes|tokens at 4 bytes|steps|report bytes|made in s".split("|")
    ]
    for r in records:
        rows.append(
            [
                f"{r['target_tokens']:,}",
                r["seed"],
                f"{r['bytes']:,}",
                f"{r['estimated_tokens']:,}",
                r["steps"],
                f"{r['report_bytes']:,}",
                r["generation_s"],
            ]
        )
    compaction.print_table(rows)
    print("\nWhere each fact sits, in % of the request")
    rows = [["target", "seed", "kind", *(f"~{d}%" for d in DEPTHS)]]
    for r in records:
        for kind in KINDS:
            spots = {
                f["depth"]: f["at_pct"]
                for name, f in r["facts"].items()
                if name.startswith(kind)
            }
            row = [f"{r['target_tokens']:,}", r["seed"], kind]
            rows.append([*row, *(spots[d] for d in DEPTHS)])
    compaction.print_table(rows)


def print_answers(records):
    print("\nCalls")
    rows = [
        "target|seed|status|input|cached|output|reasoning|cost $|first byte s|total s"
        "|host|right".split("|")
    ]
    for r in records:
        call, scores = r["call"], r["answers"]
        right = "unreadable"
        if scores is not None:
            good = sum(s["correct"] for s in scores.values())
            right = f"{good} of {len(scores)}"
        names = ("status", "input_tokens", "cached_tokens", "output_tokens")
        names += ("reasoning_tokens",)
        rows.append(
            [
                f"{r['target_tokens']:,}",
                r["seed"],
                *(call.get(name) for name in names),
                f"{call['cost_usd']:.5f}",
                call["ttfb_s"],
                call["total_s"],
                call.get("provider_name") or "-",
                right,
            ]
        )
    compaction.print_table(rows)
    print("\nRight answers, by size, kind and depth")
    rows = [["target", "kind", *(f"~{d}%" for d in DEPTHS), "all"]]
    errors = {}
    for target in dict.fromkeys(r["target_tokens"] for r in records):
        found = [
            (name.rpartition("_")[0], r["facts"][name]["depth"], s)
            for r in records
            if r["target_tokens"] == target
            for name, s in (r["answers"] or {}).items()
        ]
        for kind in (*KINDS, "all"):
            row = [f"{target:,}", kind]
            for depth in (*DEPTHS, "all"):
                cell = [
                    s["correct"]
                    for k, d, s in found
                    if kind in (k, "all") and depth in (d, "all")
                ]
                row.append(f"{sum(cell)}/{len(cell)}" if cell else "-")
            rows.append(row)
        for _, _, s in found:
            if "error" in s:
                key = (f"{target:,}", s["error"])
                errors[key] = errors.get(key, 0) + 1
    compaction.print_table(rows)
    print("\nWrong answers by type")
    rows = [["target", "type", "count"], *([*k, n] for k, n in errors.items())]
    compaction.print_table(rows if errors else [["none"]])


# --- Self-check -------------------------------------------------------------


class Forgetful(compaction.StandIn):
    """Plays the endpoint. It does not know what stands in the first fifth of a request."""

    def respond(self, request, index):
        server = self.server
        if not self.authorized():
            return 401, encode({"error": {"message": self.headers["Authorization"]}})
        body = compaction.wire(request).decode()
        answers = {}
        for name, fact in server.facts.items():
            spots = compaction.places(fact.key, body)
            known = spots and spots[0] > len(body) / 5
            answers[name] = fact.key if known else "unknown"
        # Denser than four bytes a token, so a size is only right once calibrated.
        tokens = round(len(body) / 3.2)
        raw = compaction.event_stream(index, json.dumps(answers), None, tokens, 0)
        raw = raw.replace(b'"usage":{', b'"usage":{"cost":0.001,')
        server.served.add(f"resp_{index}")
        return 200, raw


def rehearse(binary, folder, name, key, *extra, cap="1"):
    """Run the live path in its own process against the stand-in."""
    out, ledger = folder / f"{name}.jsonl", folder / f"{name}-ledger.jsonl"
    with listener(Forgetful) as server:
        server.key, server.facts = key, plant_facts(7)[0]
        server.keys, server.served, server.lookups = set(), set(), {}
        server.host = "Stand-In"
        command = [sys.executable, str(SELF), "--binary", str(binary), "--live"]
        command += ["--base-url", f"http://127.0.0.1:{server.server_port}/v1"]
        command += ["--model", "stand-in-model", "--provider", "stand-in"]
        command += ["--key-env", "EVAL_TEST_KEY", "--seed", "7", "--max-usd", cap]
        command += ["--ledger", str(ledger), "--out", str(out), *extra]
        env = {**os.environ, "EVAL_TEST_KEY": key}
        result = subprocess.run(
            command, env=env, capture_output=True, text=True, timeout=300, check=False
        )
        requests = list(server.requests)
    printed = result.stdout + result.stderr
    require(key not in printed, name, "the key was printed")
    for path in folder.rglob("*"):
        if path.is_file():
            require(key not in path.read_text(), name, f"the key is in {path.name}")
    for request in requests:
        pinned = {"only": ["stand-in"], "allow_fallbacks": False}
        require(request.get("provider") == pinned, name, "the host was not pinned")
    lines = out.read_text().splitlines() if out.exists() else []
    booked = len(ledger.read_text().splitlines()) if ledger.exists() else 0
    require(booked == len(requests), name, "a call is missing from the ledger")
    return result.returncode, [json.loads(line) for line in lines], booked, printed


def check_scoring():
    facts, depths, replaced = plant_facts(3)
    require(plant_facts(4)[0] != facts, "facts", "the seed has no effect")
    require(len({f.key for f in facts.values()}) == 28, "facts", "a key is shared")
    require(sorted(depths.values()) == sorted(DEPTHS * 7), "facts", depths)
    one, two = [name for name in facts if name.startswith("correction")][:2]
    cases = (
        (facts[one].key, None),
        (replaced[one], "replaced value"),
        (facts[two].key, "another subject"),
        (f"{facts[one].key} or {facts[two].key}", "another subject"),
        ("unknown", "unknown"),
        ("12", "other"),
    )
    for answer, error in cases:
        found = score(json.dumps({one: answer}), facts, replaced)[one]
        right = found["correct"] == (error is None) and found.get("error") == error
        require(right, "scoring", found)
    require(score("No idea.", facts, replaced) is None, "scoring", "no JSON")


def self_check(binary):
    check_scoring()
    key = "test-" + hashlib.sha256(os.urandom(16)).hexdigest()
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        sizes = ("--calibrate", "--size", "40000", "80000")
        saved = folder / "bodies"
        code, records, calls, printed = rehearse(
            binary, folder, "live", key, *sizes, "--transcript-out", str(saved)
        )
        print(printed)
        require(code == 0 and len(records) == 2 and calls == 3, "live", calls)
        require(len(list(saved.iterdir())) == 2, "live", "a body was not saved")
        for r in records:
            name, target = f"{r['target_tokens']} tokens", r["target_tokens"]
            require(r["compactions"] == 0 and r["requests"] > REPORTS, name, r)
            counted = r["call"]["input_tokens"]
            require(abs(counted / target - 1) < 0.08, name, f"{counted} counted")
            for fact, spot in r["facts"].items():
                off = abs(spot["at_pct"] - spot["depth"])
                # Skel's own prompt takes the first part of a small request.
                limit = 5 if spot["depth"] > 5 else 9
                require(off <= limit, name, f"{fact} sits at {spot['at_pct']}%")
                known = spot["at_pct"] > 20.5
                if known or spot["at_pct"] < 19.5:
                    right = r["answers"][fact]["correct"]
                    require(right == known, name, f"{fact} scored {right}")
        one = ("--size", "40000")
        code, records, calls, printed = rehearse(
            binary, folder, "cap", key, *one, cap="0.001"
        )
        stopped = code == 1 and "spending cap" in printed
        require(stopped and not calls and not records, "cap", printed[-1500:])
        # Room for the calibration, but not for the session after it.
        code, records, calls, printed = rehearse(
            binary,
            folder,
            "cap-later",
            key,
            "--calibrate",
            "--size",
            "80000",
            cap="0.02",
        )
        stopped = code == 1 and "spending cap" in printed
        require(stopped and calls == 1 and not records, "cap-later", printed[-1500:])
    # No request goes out here: the size is refused first.
    record = {"input": [{"type": "message", "content": "x" * 400}]}
    try:
        ask_live(None, record, *plant_facts(7)[::2], LARGEST / 400, None)
    except SystemExit as refusal:
        require("not sent" in str(refusal), "too large", refusal)
    else:
        require(False, "too large", "it was not refused")
    print("self-check passed")


# --- Command line -----------------------------------------------------------


def arguments():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--binary", required=True, type=Path, help="the skel to run")
    parser.add_argument("--self-check", action="store_true", help="test this script")
    parser.add_argument(
        "--size", nargs="+", type=int, default=[60_000], help="target tokens"
    )
    parser.add_argument("--seed", type=int, default=1, help="seed of the first repeat")
    parser.add_argument("--repeats", type=int, default=1, help="seeds for each size")
    parser.add_argument(
        "--tokens-per-byte",
        type=float,
        default=0.25,
        help="unless --calibrate finds it",
    )
    parser.add_argument("--out", type=Path, help="append one JSON line per session")
    parser.add_argument(
        "--transcript-out", type=Path, help="folder for the request bodies"
    )
    live = parser.add_argument_group("live", "a real model answers the questions")
    live.add_argument(
        "--live", action="store_true", help="call --base-url, which costs"
    )
    live.add_argument(
        "--calibrate",
        action="store_true",
        help="first send one small request to learn the server's tokens per byte",
    )
    live.add_argument("--base-url", type=compaction.endpoint, help="without /responses")
    live.add_argument("--model")
    live.add_argument("--key-env", type=key_variable, default=KEY_NAME)
    live.add_argument("--provider", help="the only OpenRouter host to use")
    live.add_argument("--reasoning-effort", help="default: what Skel sends")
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
    if args.calibrate and not args.live:
        parser.error("--calibrate needs --live")
    if not 0 < args.tokens_per_byte < 1:
        parser.error("--tokens-per-byte must be between 0 and 1")
    if max(args.size) > LARGEST:
        parser.error(f"--size is limited to {LARGEST:,}")
    return parser, args


def run(args, upstream, records):
    """Make every session, and send it if there is an upstream. Fills `records`."""
    ratio = args.tokens_per_byte
    if args.calibrate:
        # Room for the smallest request, before any work.
        upstream.check_cap(160_000)
        largest = round(max(args.size) / ratio)
        _, request, *_ = make_session(args.binary, args.seed, largest)
        found, call = calibrate(upstream, request)
        if not found:
            raise SystemExit(f"the calibration failed: {call.get('error')}")
        ratio = found
        print(f"calibrated: {1 / ratio:.3f} bytes a token, ${call['cost_usd']:.5f}")
    for size, repeat in itertools.product(sorted(args.size), range(args.repeats)):
        seed = args.seed + repeat
        record, request, facts, replaced = make_session(
            args.binary, seed, round(size / ratio)
        )
        record = {"target_tokens": size, "tokens_per_byte": ratio, **record}
        if folder := args.transcript_out:
            folder.mkdir(parents=True, exist_ok=True)
            names = ("instructions", "tools", "input")
            body = {name: request.get(name) for name in names}
            path = folder / f"{size}-seed{seed}.json"
            path.write_bytes(encode(body))
        if upstream:
            effort = args.reasoning_effort
            record["model"], record["effort"] = upstream.model, effort
            record |= ask_live(upstream, request, facts, replaced, ratio, effort)
            compaction.resolve_hosts(upstream, [record["call"]])
        records.append(record)
        if args.out:
            line = json.dumps(record, ensure_ascii=False)
            args.out.parent.mkdir(parents=True, exist_ok=True)
            with args.out.open("a") as file:
                file.write((upstream.clean(line) if upstream else line) + "\n")
        done = f"{size:,} tokens, seed {seed}: {record['bytes']:,} bytes"
        if upstream:
            call = record["call"]
            done += f", {call['input_tokens']} counted, {call['status']}"
            done += f", ${call['cost_usd']:.5f} {call.get('error', '')}"
        print(done, flush=True)


def main():
    parser, args = arguments()
    if args.self_check:
        return self_check(args.binary)
    upstream = compaction.make_upstream(parser, args) if args.live else None
    if upstream:
        upstream.label = "eval_skel_context_length"
        upstream.OUTPUT_ALLOWANCE = OUTPUT_TOKENS
    records, stopped = [], None
    try:
        run(args, upstream, records)
    except (SpendingCap, SystemExit) as reason:
        kind = "spending cap: " if isinstance(reason, SpendingCap) else ""
        stopped = f"{kind}{reason}"
    if records:
        print_places(records)
        if upstream:
            print_answers(records)
    if upstream:
        print(f"\nthe ledger holds ${upstream.spent():.5f} of ${args.max_usd:g}")
    if stopped:
        print(f"stopped early: {stopped}")
    failed = upstream and any(record["answers"] is None for record in records)
    return int(bool(stopped or failed))


if __name__ == "__main__":
    sys.exit(main())
