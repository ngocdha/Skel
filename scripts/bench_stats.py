"""Score a benchmark ledger against the release rule of Skel's first plan (docs/skel-plan.md at e046a03a1e).

  python3 scripts/bench_stats.py LEDGER --control ARM --candidate ARM --seed N

Pure functions over the attempt lines that bench_skel.py writes. Nothing
here runs a model or reads a clock.

Attempts are paired by task and repetition. An attempt labelled
`fail-environment` or `stopped-ceiling` is not scored, and its pair is
dropped with it, so both arms are always scored on the same cells. Each
repetition is scored alone: there is no best-of-two. A timed-out attempt
counts its time limit as its elapsed time. An attempt whose spend is only
an upper bound counts as unknown spend: a control charged a whole reserve
for a cut-off request would make the candidate look cheap.

Intervals come from 10,000 resamples of whole tasks, drawn within each
family, from a seed that is printed with the result. The gates are the
plan's: the lower 95% bound of the pass-rate difference at least -3 points,
and the lower bound of the throughput ratio at least 1.15 or the upper
bound of the spend-per-pass ratio at most 0.80. A cost win may lose at most
5% throughput and no win may slow the 95th percentile by more than 10%:
these two are checked on the point estimate. When no task differs between
the arms the result is `inconclusive`, whatever the other numbers say.
"""

import argparse
import json
import math
import random
import sys
from pathlib import Path

RESAMPLES = 10_000
SCORED = ("pass", "fail-capability", "fail-time-limit")
UNSCORED = ("fail-environment", "stopped-ceiling")
PASS_RATE_POINTS = -3.0
THROUGHPUT_RATIO = 1.15
SPEND_RATIO = 0.80
COST_WIN_THROUGHPUT = 0.95
P95_RATIO = 1.10
UNAVAILABLE = "unavailable"


def ledger(lines):
    """One run's attempt rows, why it halted, and how many attempts it skipped."""
    rows = [json.loads(line) for line in lines if line.strip()]
    kinds = {}
    for row in rows:
        kinds.setdefault(row.get("record"), []).append(row)
    if len(kinds.get("run", [])) != 1:
        # The cells of a second run would replace the first one's.
        raise ValueError(
            f"the ledger holds {len(kinds.get('run', []))} runs; score one run at a time"
        )
    end = kinds.get("end", [{"halted": "no end record"}])[-1]
    return kinds.get("attempt", []), end["halted"], len(kinds.get("skipped", []))


def final_round(rows):
    """Keep each cell's last round: a rerun replaces what it reran."""
    last = {}
    for row in rows:
        cell = (row["task"], row["repetition"])
        last[cell] = max(last.get(cell, 0), row.get("round", 0))
    return [
        row
        for row in rows
        if row.get("round", 0) == last[(row["task"], row["repetition"])]
    ]


def elapsed(row):
    """Seconds from launch through the verifier. A timeout counts as its cap."""
    if row["label"] == "fail-time-limit":
        return float(row["time_limit_s"])
    return float(row["elapsed_s"])


def pair(rows, control, candidate):
    """Cells scored in both arms, by task, and what was left out."""
    by_cell = {}
    for row in final_round(rows):
        if row["arm"] in (control, candidate):
            by_cell.setdefault((row["task"], row["repetition"]), {})[row["arm"]] = row
    tasks, excluded, dropped = {}, [], []
    for (task, repetition), arms in sorted(by_cell.items()):
        unscored = [r for r in arms.values() if r["label"] not in SCORED]
        excluded += [
            {
                "arm": r["arm"],
                "task": task,
                "repetition": repetition,
                "label": r["label"],
            }
            for r in unscored
        ]
        if unscored or len(arms) != 2:
            dropped.append({"task": task, "repetition": repetition})
            continue
        family = arms[control]["family"]
        tasks.setdefault(task, {"family": family, "cells": []})["cells"].append(arms)
    return tasks, excluded, dropped


def totals(cells, arm):
    """One arm's sums over paired cells."""
    rows = [cell[arm] for cell in cells]
    spends = [
        row.get("spend_usd") if row.get("spend_exact", True) else None for row in rows
    ]
    return {
        "attempts": len(rows),
        "passes": sum(row["label"] == "pass" for row in rows),
        "elapsed": sum(elapsed(row) for row in rows),
        # Every failure charged its cap, so giving up early gains nothing.
        "capped": sum(
            elapsed(row) if row["label"] == "pass" else float(row["time_limit_s"])
            for row in rows
        ),
        "spend": None if any(s is None for s in spends) else sum(spends),
    }


def add(left, right):
    spend = (
        None
        if left["spend"] is None or right["spend"] is None
        else left["spend"] + right["spend"]
    )
    return {
        **{k: left[k] + right[k] for k in ("attempts", "passes", "elapsed", "capped")},
        "spend": spend,
    }


ZERO = {"attempts": 0, "passes": 0, "elapsed": 0.0, "capped": 0.0, "spend": 0.0}


def throughput(total, key="elapsed"):
    """Verified passes per hour of everything the arm ran, failures included."""
    return 3600 * total["passes"] / total[key] if total[key] else 0.0


def spend_per_pass(total):
    """Dollars per verified pass. With no pass there is no finite cost."""
    if total["spend"] is None or not total["passes"]:
        return UNAVAILABLE
    return total["spend"] / total["passes"]


def ratio(candidate, control):
    """candidate / control, infinite over zero, undefined for zero over zero."""
    if control:
        return candidate / control
    return math.inf if candidate else None


def percentile(values, percent):
    """Nearest rank, as probe_agent_profile.py reports p50 and p95."""
    ordered = sorted(values)
    return ordered[max(0, math.ceil(percent * len(ordered) / 100) - 1)]


def interval(estimate, samples):
    samples = [s for s in samples if s is not None]
    if estimate is None or not samples:
        return UNAVAILABLE
    return {
        "estimate": estimate,
        "low": percentile(samples, 2.5),
        "high": percentile(samples, 97.5),
    }


def measures(per_task, control, candidate, resample=False):
    """The three paired comparisons for one choice of tasks, with repeats.

    An estimate against an arm that never passed has no value. Inside a
    resample the same case counts as its limit instead, so that it still
    widens the interval.
    """
    a = b = ZERO
    difference = 0.0
    for sums in per_task:
        a, b = add(a, sums[control]), add(b, sums[candidate])
        difference += (
            sums[candidate]["passes"] / sums[candidate]["attempts"]
            - sums[control]["passes"] / sums[control]["attempts"]
        )
    speed_a, speed_b = throughput(a), throughput(b)
    cost_a, cost_b = spend_per_pass(a), spend_per_pass(b)
    if not resample:
        speed = speed_b / speed_a if speed_a else None
        known = UNAVAILABLE not in (cost_a, cost_b) and cost_a
        cost = cost_b / cost_a if known else None
    else:
        speed = ratio(speed_b, speed_a)
        if a["spend"] is None or b["spend"] is None or cost_a == cost_b == UNAVAILABLE:
            cost = None
        elif UNAVAILABLE in (cost_a, cost_b):
            cost = math.inf if cost_b == UNAVAILABLE else 0.0
        else:
            cost = ratio(cost_b, cost_a)
    return {
        "difference": 100 * difference / len(per_task),
        "throughput": speed,
        "cost": cost,
    }


def shown(value):
    """A result as JSON can hold it: no infinity."""
    if isinstance(value, dict):
        return {key: shown(item) for key, item in value.items()}
    return "unbounded" if value == math.inf else value


def verdict(rows, control, candidate, seed, primary="throughput", resamples=RESAMPLES):
    """Every gate with its numbers, and whether a claim may be published."""
    tasks, excluded, dropped = pair(rows, control, candidate)
    result = {
        "control": control,
        "candidate": candidate,
        "primary": primary,
        "seed": seed,
        "resamples": resamples,
        "tasks": len(tasks),
        "not_scored": excluded,
        "dropped_cells": dropped,
    }
    if not tasks:
        return {**result, "verdict": "inconclusive", "reason": "no paired task"}
    sums = {
        name: {arm: totals(task["cells"], arm) for arm in (control, candidate)}
        for name, task in tasks.items()
    }
    families = {}
    for name, task in sorted(tasks.items()):
        families.setdefault(task["family"], []).append(name)
    whole = {
        arm: [cell[arm] for task in tasks.values() for cell in task["cells"]]
        for arm in (control, candidate)
    }
    arms = {}
    for arm in (control, candidate):
        total = ZERO
        for name in tasks:
            total = add(total, sums[name][arm])
        arms[arm] = {
            "attempts": total["attempts"],
            "passes": total["passes"],
            "pass_fraction": total["passes"] / total["attempts"],
            "throughput_per_hour": throughput(total),
            "throughput_failures_at_cap": throughput(total, "capped"),
            "spend_usd": UNAVAILABLE if total["spend"] is None else total["spend"],
            "spend_per_pass_usd": spend_per_pass(total),
            "p95_elapsed_s": percentile([elapsed(r) for r in whole[arm]], 95),
        }

    def fraction(name, arm):
        return sums[name][arm]["passes"] / sums[name][arm]["attempts"]

    signs = [
        (fraction(n, candidate) > fraction(n, control))
        - (fraction(n, candidate) < fraction(n, control))
        for n in tasks
    ]
    point = measures(list(sums.values()), control, candidate)
    rng = random.Random(seed)
    drawn = {"difference": [], "throughput": [], "cost": []}
    for _ in range(resamples):
        chosen = [
            sums[name]
            for members in families.values()
            for name in rng.choices(members, k=len(members))
        ]
        for key, value in measures(chosen, control, candidate, True).items():
            drawn[key].append(value)
    difference = interval(point["difference"], drawn["difference"])
    speed = interval(point["throughput"], drawn["throughput"])
    cost = interval(point["cost"], drawn["cost"])
    p95 = ratio(arms[candidate]["p95_elapsed_s"], arms[control]["p95_elapsed_s"])
    gates = {
        "quality": difference["low"] >= PASS_RATE_POINTS,
        "throughput": speed != UNAVAILABLE and speed["low"] >= THROUGHPUT_RATIO,
        "cost": UNAVAILABLE
        if cost == UNAVAILABLE
        else (
            cost["high"] <= SPEND_RATIO
            and speed != UNAVAILABLE
            and speed["estimate"] >= COST_WIN_THROUGHPUT
        ),
        "p95": p95 is not None and p95 <= P95_RATIO,
    }
    discordant = sum(sign != 0 for sign in signs)
    if not discordant:
        outcome = "inconclusive"
    elif gates["quality"] and gates["p95"] and gates[primary] is True:
        outcome = "claim"
    else:
        outcome = "no-claim"
    failures = [
        {
            "arm": arm,
            "task": row["task"],
            "repetition": row["repetition"],
            "label": row["label"],
            "reason": row.get("reason"),
        }
        for arm in (control, candidate)
        for row in whole[arm]
        if row["label"] != "pass"
    ]
    return {
        **result,
        "arms": arms,
        "failures": failures,
        "wins": signs.count(1),
        "ties": signs.count(0),
        "losses": signs.count(-1),
        "discordant_tasks": discordant,
        "pass_rate_difference_points": difference,
        "throughput_ratio": shown(speed),
        "spend_per_pass_ratio": shown(cost),
        "p95_ratio": UNAVAILABLE if p95 is None else shown(p95),
        "family_difference_points": {
            family: measures([sums[n] for n in members], control, candidate)[
                "difference"
            ]
            for family, members in families.items()
        },
        "gates": gates,
        "verdict": outcome,
    }


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("ledger", type=Path)
    parser.add_argument("--control", required=True)
    parser.add_argument("--candidate", required=True)
    parser.add_argument("--seed", type=int, required=True)
    parser.add_argument(
        "--primary", choices=("throughput", "cost"), default="throughput"
    )
    args = parser.parse_args()
    try:
        rows, halted, skipped = ledger(args.ledger.read_text().splitlines())
    except (OSError, ValueError) as error:
        sys.exit(f"{args.ledger}: {error}")
    arms = {row["arm"] for row in rows}
    for name in (args.control, args.candidate):
        if name not in arms:
            sys.exit(f"{args.ledger}: no attempt of an arm named {name}")
    result = verdict(rows, args.control, args.candidate, args.seed, args.primary)
    json.dump({"halted": halted, "skipped": skipped, **result}, sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    main()
