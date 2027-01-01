"""Compare two Skel builds on the benchmark's tasks with a real model. It costs money.

    python3 scripts/bench_compare.py --before OLD/skel --after NEW/skel --dry-run
    python3 scripts/bench_compare.py --before OLD/skel --after NEW/skel

Both builds ask one model on one OpenRouter host. The attempts come in pairs, one
of each build on the same task, in random order. bench_meter.py prices each
request at its worst before it leaves, and nothing leaves that could pass the
ceiling: $1.00 for the whole comparison, however often it is continued.

The key is read from HOSTED_RESPONSES_API_KEY. Only the meter has it: an agent
gets a stand-in, and the key is put in as a request leaves for OpenRouter. What
the model wrote runs in a sandbox, also when it is checked, and nothing is sent
where that sandbox does not start. So this needs Linux with bubblewrap.

Ctrl+C stops it, and the same command goes on from there. When all pairs are in
the ledger the command only prints the summary. --dry-run reads OpenRouter's
public price list, prints the plan and asks no model. docs/skel/benchmark.md says
how to read the result.
"""

import argparse
import ctypes
import fcntl
import json
import math
import os
import random
import re
import secrets
import statistics
import sys
import threading
import time
from dataclasses import dataclass, field
from decimal import ROUND_CEILING, Decimal
from pathlib import Path

from bench_meter import NANO, Prices, Upstream, nano, price, reserve
from bench_skel import (
    FEATURES,
    GRACE,
    MANIFEST,
    Arm,
    box_problem,
    build_sha256,
    load,
    run,
    signals,
    validate,
)
from probe_agent_profile import encode
from qualify_skel_deepseek import KEY_NAME, Target

OPENROUTER = Upstream("https", "openrouter.ai", 443)
API = "/api/v1"
MODEL = "deepseek/deepseek-v4.1-flash"
# DeepSeek's own host is closed to the account by its data setting. This one has served it.
PROVIDER = "relace"
LEDGER = Path.home() / ".cache/skel-compare/ledger.jsonl"
# Without the user's own word for more, a comparison may cost this.
CEILING = 1.00
# What a reply may take, put in every request. Without it each would reserve the model's own cap,
# near a million tokens. An earlier repair took under 3,000 in all its replies together.
OUTPUT_CAP = 32_000
# This many pairs in a row without a result end the run.
LOST_PAIRS = 2
# A repair of this package took 60 s and these tokens, and another 80 s and about as many, on
# DeepSeek's own host. docs/skel/deepseek-live.jsonl has both.
EARLIER = {"input": 121_433, "cached_input": 99_712, "output": 2_848}
EARLIER_SECONDS = 70
# A gap counts when chance alone would give it, or a larger one, at most this often.
CHANCE = 0.05
SIDES = ("before", "after")
# What the agent gets in place of the key, new in each run. The key is put in only where this was.
STAND_IN = secrets.token_hex(24)
# Fields that could add another model, a tool that costs or another way to choose a host.
LEFT_OUT = ("models", "plugins", "route", "transforms", "preset")


@dataclass(frozen=True)
class Pinned(Upstream):
    """OpenRouter with the model's host pinned, and the key that only leaves here."""

    key: str = field(default="", repr=False)
    model: str = MODEL
    provider: str = PROVIDER

    def prepare(self, path, body):
        try:
            request = json.loads(body)
        except ValueError:
            return None
        if path != f"{API}/responses" or not isinstance(request, dict):
            return None
        if request.get("model") != self.model:
            return None
        for name in LEFT_OUT:
            request.pop(name, None)
        request["provider"] = {"only": [self.provider], "allow_fallbacks": False}
        cap = request.get("max_output_tokens")
        own = type(cap) is int and 0 < cap < OUTPUT_CAP
        request["max_output_tokens"] = cap if own else OUTPUT_CAP
        # The time zone of the machine is the person's own detail.
        zone = rb"<timezone>[^<]*</timezone>"
        return re.sub(zone, b"<timezone>UTC</timezone>", encode(request))

    def knows(self, headers):
        sent = headers.get_all("Authorization") or []
        own = f"Bearer {STAND_IN}".encode()
        return len(sent) == 1 and secrets.compare_digest(sent[0].encode(), own)

    def header(self, name, value):
        own = {"authorization": f"Bearer {self.key}", "host": self.host}
        return own.get(name.lower(), value)


def is_openrouter_key(key):
    """The variable can hold the key of another service, which is none of OpenRouter's business. And
    one with a line break in it would be told in the error of whoever refuses it."""
    return re.fullmatch(r"sk-or-[A-Za-z0-9_-]+", key) is not None


PR_GET_DUMPABLE, PR_SET_DUMPABLE = 3, 4


def hide():
    """Close this process's memory and first variables, which hold the key, to the user's others."""
    prctl = ctypes.CDLL(None, use_errno=True).prctl
    if prctl(PR_SET_DUMPABLE, 0, 0, 0, 0) or prctl(PR_GET_DUMPABLE, 0, 0, 0, 0):
        sys.exit("this process cannot be hidden from others. Nothing was sent")


def price_list(site, model):
    """The hosts of `model` with their prices, from OpenRouter's public list. No key is sent."""
    conn = site.connect()
    try:
        conn.request(
            "GET",
            f"{API}/models/{model}/endpoints",
            headers={"User-Agent": "bench-compare"},
        )
        response = conn.getresponse()
        if response.status != 200:
            sys.exit(f"OpenRouter's price list answered {response.status} for {model}")
        return json.loads(response.read())["data"]["endpoints"]
    finally:
        conn.close()


def prices_of(endpoints, provider, model):
    """The price table for `provider`: the highest rate it lists for any hour, rounded up."""
    own = [
        e
        for e in endpoints
        if e["tag"].split("/")[0] == provider or e["tag"] == provider
    ]
    if not own:
        hosts = ", ".join(sorted({e["tag"].split("/")[0] for e in endpoints}))
        sys.exit(
            f"{provider} does not serve {model} now. --provider can be one of: {hosts}"
        )
    names = {
        "prompt": "input_uncached",
        "input_cache_read": "input_cached",
        "completion": "output",
    }
    rates = dict.fromkeys(names.values(), Decimal(0))
    for endpoint in own:
        supported = endpoint.get("supported_parameters") or []
        if not {"tools", "max_tokens"} <= set(supported):
            sys.exit(
                f"{endpoint['tag']} does not list tools and max_tokens, which this needs"
            )
        pricing = endpoint["pricing"]
        for table in (pricing, *(pricing.get("overrides") or [])):
            # A host that lists no price for cached tokens charges the full one.
            table = {"input_cache_read": table.get("prompt", 0), **table}
            for name, amount in table.items():
                if name in names:
                    rate = Decimal(str(amount)) * NANO
                    whole = rate.to_integral_value(ROUND_CEILING)
                    rates[names[name]] = max(rates[names[name]], whole)
                elif name in ("request", "input_cache_write", "internal_reasoning"):
                    if Decimal(str(amount)):
                        sys.exit(
                            f"{endpoint['tag']} charges for {name}, which the meter cannot price"
                        )
    if not rates["input_uncached"] or not rates["output"]:
        sys.exit(f"{provider} lists no price for {model}")
    return {
        "model": model,
        "dated": time.strftime("%Y-%m-%d", time.gmtime()),
        "source": f"OpenRouter's public list, {', '.join(e['tag'] for e in own)}",
        "confirmed": True,
        "usd_per_million": {name: float(rate / 1000) for name, rate in rates.items()},
        "max_output_tokens": OUTPUT_CAP,
    }


class Ledger:
    """The records of a comparison, from every time it ran. One process at a time has it."""

    def __init__(self, path):
        path.parent.mkdir(parents=True, exist_ok=True)
        self.path, self.lock = path, threading.Lock()
        self.file = open(path, "a+b")
        try:
            fcntl.flock(self.file, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            sys.exit(f"another comparison is writing {path}")
        self.file.seek(0)
        text = self.file.read()
        if text and not text.endswith(b"\n"):
            # The last run died in the middle of a line.
            self.file.write(b"\n")
            self.file.flush()
        self.began = f"{time.time_ns():x}"

    def records(self):
        found = []
        for line in self.path.read_bytes().split(b"\n"):
            try:
                found.append(json.loads(line))
            except ValueError:
                # Empty, or cut off. What is held for a request is on disk before it leaves, so
                # no request is missed.
                continue
        return found

    def write(self, record):
        with self.lock:
            self.file.write(json.dumps(record, sort_keys=True).encode() + b"\n")
            self.file.flush()
            os.fsync(self.file.fileno())

    def journal(self, pair):
        """What the meter tells of each request of a pair."""

        def note(number, held, charge):
            request = f"{self.began}.{pair}.{number}"
            amount = held if charge is None else charge
            self.write({"record": "request", "request": request, "nano_usd": amount})

        return note


def spent(records):
    """Nano-dollars of every request: its charge, or what was held for one that has none."""
    last = {r["request"]: r["nano_usd"] for r in records if r["record"] == "request"}
    return sum(last.values())


def pairs(records):
    """The last attempts of each pair that gives a result, and the pairs that gave none."""
    found, now = {}, None
    for record in records:
        if record["record"] == "pair":
            now = (record["task"], record["repetition"])
            found[now] = {}
        elif record["record"] == "attempt" and now:
            # A later round of a pair takes the place of the one before.
            found[now][record["arm"]] = record
    unfit = ("fail-environment", "stopped-ceiling")
    scored = {}
    for name, rows in found.items():
        whole = (
            set(rows) == set(SIDES) and len({r["round"] for r in rows.values()}) == 1
        )
        judged = whole and not any(r["label"] in unfit for r in rows.values())
        # Where the host answered neither build, the pair says nothing of them.
        if judged and any(r["tokens"]["output"] for r in rows.values()):
            scored[name] = rows
    return scored, set(found) - set(scored)


def plan(tasks, repetitions, seed):
    """Every task once in random order, then again. So a run that ends early is balanced."""
    rng = random.Random(seed)
    for repetition in range(1, repetitions + 1):
        for task in rng.sample(tasks, len(tasks)):
            yield task, repetition


def compare(ledger, head, arms, tasks, base, prices, upstream, ceiling, before_attempt):
    """Run the pairs that the ledger lacks. Returns why it stopped, or None at the end."""
    stop, lost = [], 0
    with signals(lambda *_: stop.append(True)):
        todo = list(plan(tasks, head["repetitions"], head["seed"]))
        for number, (task, repetition) in enumerate(todo, 1):
            records = ledger.records()
            if (task["id"], repetition) in pairs(records)[0]:
                continue
            if stop:
                return "interrupted"
            left = nano(ceiling) - spent(records)
            if left <= 0:
                return "spend-ceiling"
            ledger.write(
                {"record": "pair", "task": task["id"], "repetition": repetition}
            )
            done = run(
                [task],
                arms,
                ledger.path,
                base=base,
                prices=prices,
                ceiling_usd=left / NANO,
                upstream=upstream,
                key=STAND_IN,
                seed=f"{head['seed']}.{number}",
                host=OPENROUTER.host,
                journal=ledger.journal(number),
                before_attempt=before_attempt,
            )
            records = ledger.records()
            said = ", ".join(
                f"{r['arm']} {r['label']} ({r['reason']})" for r in done["rows"]
            )
            dollars = spent(records) / NANO
            print(
                f"{number}/{len(todo)} {task['id']}: {said}. ${dollars:.4f} so far",
                flush=True,
            )
            if done["halted"]:
                return done["halted"]
            lost = 0 if (task["id"], repetition) in pairs(records)[0] else lost + 1
            if lost == LOST_PAIRS:
                return "no-results"
    return None


def at_least(count, of, rate=0.5):
    """How often `count` or more of `of` come up, each with the chance `rate`."""
    chances = (
        math.comb(of, n) * rate**n * (1 - rate) ** (of - n)
        for n in range(count, of + 1)
    )
    return sum(chances)


def unseen_drop(count):
    """The smallest real drop in passes that `count` pairs show four times in five, or None.

    It is the best case: `after` never passes where `before` fails.
    """
    needed = next((n for n in range(1, count + 1) if at_least(n, n) <= CHANCE), None)
    drops = (
        percent
        for percent in range(1, 101)
        if needed and at_least(needed, count, percent / 100) >= 0.8
    )
    return next(drops, None)


def flips(gaps, rounds=10_000):
    """How often a sum this far from 0 comes up when each gap could as well have the other sign."""
    rng, size = random.Random(1), abs(sum(gaps))
    hits = sum(
        abs(sum(rng.choice((g, -g)) for g in gaps)) >= size for _ in range(rounds)
    )
    return (hits + 1) / (rounds + 1)


def verdict(scored):
    """What the pairs show, in sentences, and what they cannot show."""
    count = len(scored)
    if not count:
        return ["No pair has a result, so this says nothing."]
    passed = {
        name: {s: rows[s]["label"] == "pass" for s in SIDES}
        for name, rows in scored.items()
    }
    lost = sum(p["before"] and not p["after"] for p in passed.values())
    won = sum(p["after"] and not p["before"] for p in passed.values())
    said = [
        f"Only `before` passed in {lost} of {count} pairs, and only `after` in {won}."
    ]
    for worse, more, fewer in (("less", lost, won), ("more", won, lost)):
        chance = at_least(more, more + fewer)
        if more > fewer and chance <= CHANCE:
            said.append(
                f"`after` passes {worse} often: chance alone gives such a gap in {chance:.1%} of runs."
            )
            break
    else:
        drop = unseen_drop(count)
        limit = (
            f"a real drop of less than about {drop} points"
            if drop
            else "even a total loss"
        )
        said.append(
            "That is no more than chance gives, so it shows neither better nor worse answers. "
            f"It doesn't show that they are equal: {count} pairs can easily miss {limit}."
        )
    both = [rows for name, rows in scored.items() if all(passed[name].values())]
    asked = {s: [rows[s]["requests"] for rows in both] for s in SIDES}
    gaps = [b - a for a, b in zip(asked["before"], asked["after"])]
    # With fewer pairs not even one-sided gaps are beyond chance.
    if len(both) < 6:
        said.append(
            "Too few pairs passed on both sides to compare the number of requests."
        )
    elif not any(gaps):
        said.append(
            "Where both passed, both took the same number of requests in every pair."
        )
    else:
        mean = {s: statistics.mean(asked[s]) for s in SIDES}
        where = f"Where both passed, a task took {mean['before']:.1f} requests before and {mean['after']:.1f} after"
        chance = flips(gaps)
        if chance <= CHANCE:
            said.append(
                f"{where}: chance alone gives such a gap in {chance:.1%} of runs."
            )
        else:
            least = 2.8 * statistics.stdev(gaps) / math.sqrt(len(gaps)) / mean["before"]
            said.append(
                f"{where}, which is no more than chance gives. A change of less than about "
                f"{least:.0%} can easily be missed."
            )
    said.append(
        "The tasks are small repairs of one Python package. Other work can differ."
    )
    return said


def summary(head, records):
    """The table and the sentences under it."""
    scored, unscored = pairs(records)
    total = head["repetitions"] * len(head["tasks"])
    lines = [
        f"{'task':<24}{'build':<8}{'passes':>8}{'requests':>10}{'input':>9}{'cached':>8}{'output':>8}{'price':>10}{'seconds':>9}"
    ]
    for task in (*head["tasks"], None):
        rows = [own for (name, _), own in scored.items() if task in (name, None)]
        for side in SIDES if rows else ():
            own = [r[side] for r in rows]
            used = {
                b: [r["tokens"][b] for r in own]
                for b in ("input", "cached_input", "output")
            }
            exact = [
                r["spend_usd"]
                for r in own
                if r["spend_exact"] and r["spend_usd"] is not None
            ]
            share = sum(used["cached_input"]) / max(sum(used["input"]), 1)
            middle = statistics.median
            lines.append(
                f"{task or 'all':<24}{side:<8}"
                f"{sum(r['label'] == 'pass' for r in own):>4}/{len(own):<3}"
                f"{middle(r['requests'] for r in own):>10g}{middle(used['input']):>9,.0f}{share:>8.0%}"
                f"{middle(used['output']):>8,.0f}"
                f"{f'${middle(exact):.4f}' if exact else 'unknown':>10}"
                f"{middle(r['agent_s'] for r in own):>9.0f}"
            )
    lines += [
        "",
        "Requests, tokens, price and seconds are medians of an attempt. `cached` is the share of all input. "
        "One task has few attempts, so gaps between two of its rows are mostly chance.",
        f"{len(scored)} of {total} pairs have a result, {len(unscored)} were left without one. "
        f"All requests: at most ${spent(records) / NANO:.4f}.",
    ]
    if len(scored) < total:
        lines.append(
            "The comparison is not complete: read the following as a first look."
        )
    return "\n".join(lines + ["", *verdict(scored)])


def show_plan(head, prices, tasks, ceiling, used):
    count = 2 * head["repetitions"] * len(tasks)
    rates = prices["usd_per_million"]
    longest = (
        2
        * head["repetitions"]
        * sum(t["time_limit_s"] + GRACE + t["verifier_time_limit_s"] for t in tasks)
    )
    likely = count * price(EARLIER, Prices(prices)) / NANO
    one = reserve(100_000, Prices(prices), OUTPUT_CAP) / NANO
    print(
        f"{head['model']} on {head['provider']} alone, per million tokens: "
        f"${rates['input_uncached']:g} input, ${rates['input_cached']:g} cached, ${rates['output']:g} output\n"
        f"{count} attempts: {len(tasks)} tasks, {head['repetitions']} times, with each build\n"
        f"At worst ${ceiling:.2f} in all, ${used / NANO:.4f} of it spent before. A request of 100 kB "
        f"counts as ${one:.4f} until its real price is known\n"
        f"If each takes what two did on DeepSeek's own host: about ${likely:.2f} and "
        f"{count * EARLIER_SECONDS / 3600:.1f} hours. The time limits allow {longest / 3600:.1f} hours",
        flush=True,
    )


def main(argv=None, site=OPENROUTER, before_attempt=None):
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument(
        "--before", type=Path, required=True, help="the older Skel binary"
    )
    parser.add_argument(
        "--after", type=Path, required=True, help="the newer Skel binary"
    )
    parser.add_argument(
        "--dry-run", action="store_true", help="print the plan, ask no model"
    )
    parser.add_argument(
        "--ledger", type=Path, default=LEDGER, help="default: %(default)s"
    )
    parser.add_argument(
        "--repetitions",
        type=int,
        default=10,
        help="of each task and build (default: %(default)s)",
    )
    parser.add_argument(
        "--ceiling",
        type=float,
        default=CEILING,
        help="dollars for all of it (default: %(default)s)",
    )
    parser.add_argument(
        "--over-a-dollar",
        action="store_true",
        help=f"allow a --ceiling over ${CEILING:.2f}",
    )
    parser.add_argument(
        "--model", default=MODEL, help="OpenRouter's name of it (default: %(default)s)"
    )
    parser.add_argument(
        "--provider",
        default=PROVIDER,
        help="the one OpenRouter host to use (default: %(default)s)",
    )
    args = parser.parse_args(argv)
    os.umask(0o077)
    if problem := box_problem():
        sys.exit(f"{problem}. Nothing was sent")
    hide()
    if not 0 < args.ceiling < float("inf") or args.repetitions < 1:
        parser.error("--ceiling and --repetitions must be over 0")
    if args.ceiling > CEILING and not args.over_a_dollar:
        parser.error(f"--ceiling over ${CEILING:.2f} needs --over-a-dollar too")
    if not re.fullmatch(r"[\w.-]+/[\w.:-]+", args.model, re.ASCII):
        parser.error("--model needs OpenRouter's name, such as " + MODEL)
    binaries = {side: getattr(args, side).resolve() for side in SIDES}
    builds = {side: build_sha256(str(binary)) for side, binary in binaries.items()}
    for side in SIDES:
        if not builds[side]:
            parser.error(f"--{side}: there is no file {binaries[side]}")
    if builds["before"] == builds["after"]:
        parser.error("--before and --after are the same build")
    manifest, base = load(MANIFEST)
    if problems := validate(manifest, base):
        sys.exit("\n".join(problems))
    tasks = manifest["tasks"]
    head = {
        "record": "compare",
        "version": 1,
        "builds": builds,
        "model": args.model,
        "provider": args.provider,
        "repetitions": args.repetitions,
        "tasks": [task["id"] for task in tasks],
        "output_cap": OUTPUT_CAP,
    }
    if args.dry_run:
        records = []
        if args.ledger.exists():
            records = Ledger(args.ledger).records()
        ledger = None
    else:
        ledger = Ledger(args.ledger)
        records = ledger.records()
    if records:
        begun = records[0]
        differ = [name for name in head if begun.get(name) != head[name]]
        if differ:
            sys.exit(
                f"{args.ledger} is of another comparison: {', '.join(differ)} differ. "
                "Name another file with --ledger"
            )
        head = begun
        if len(pairs(records)[0]) == head["repetitions"] * len(tasks):
            print(summary(head, records))
            return 0
    prices = prices_of(price_list(site, args.model), args.provider, args.model)
    show_plan(head, prices, tasks, args.ceiling, spent(records))
    if args.dry_run:
        print("Nothing was asked of the model.")
        return 0
    # Not left where anything that this starts could find it.
    key = os.environ.pop(KEY_NAME, "").strip()
    if not key:
        sys.exit(f"{KEY_NAME} is not set. Nothing was asked of the model")
    if not is_openrouter_key(key):
        sys.exit(f"{KEY_NAME} holds no OpenRouter key. Nothing was asked of the model")
    if not records:
        head["seed"] = random.SystemRandom().randrange(1 << 32)
        ledger.write(head)
    target = Target(f"https://{OPENROUTER.host}{API}", args.model, KEY_NAME)
    features = {**FEATURES, "skel_checkpoint": True}
    arms = [Arm(side, str(binaries[side]), features, target=target) for side in SIDES]
    upstream = Pinned(
        site.scheme,
        site.host,
        site.port,
        key=key,
        model=args.model,
        provider=args.provider,
    )
    why = compare(
        ledger, head, arms, tasks, base, prices, upstream, args.ceiling, before_attempt
    )
    print("\n" + summary(head, ledger.records()))
    if why:
        print(f"Stopped early: {why}. The same command goes on from here.")
    return 1 if why else 0


if __name__ == "__main__":
    sys.exit(main())
