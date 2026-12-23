#!/usr/bin/env python3
"""Regenerate codex-rs/models-manager/popular-models.json.

Run it by hand and review the diff before committing. Nothing fetches this data
at build time or while Skel runs, so a session's window cannot change under it.

A model earns its place by use. Models are ranked by the tokens OpenRouter
served in the last week, all variants together, and added from the top until the
catalog holds TARGET models. Each entry's `reason` records its rank. Models that
cannot run an agent, with text in and out and tools, are not ranked.

Limits come from models.dev. Hosts share model names and disagree about them,
and Skel looks a model up by name alone, so an entry takes what most hosts say:

- `window` is the input limit where a host publishes one, else the context. On
  a tie the smaller wins.
- `max_window` is the largest any host publishes.
- `images` needs more than half of the hosts to accept them.

models.json holds the entries checked by hand. Skel searches it first, so names
it already matches are left out here. A model it knows by one name can still
gain its other names. To correct a model, add it there and say in the commit
where the numbers come from.
"""

import argparse
from collections import Counter
from collections import defaultdict
import json
from pathlib import Path
import re
import sys
import urllib.request

SOURCES = {
    # What https://openrouter.ai/rankings shows. Undocumented, so it may move.
    "rankings.json": "https://openrouter.ai/api/frontend/v1/rankings/models?view=week",
    "openrouter.json": "https://openrouter.ai/api/v1/models",
    "models-dev.json": "https://models.dev/api.json",
}
CRATE = Path(__file__).resolve().parents[1] / "codex-rs/models-manager"
CHECKED = CRATE / "models.json"
OUTPUT = CRATE / "popular-models.json"
TARGET = 100


def load(folder):
    """Read every source, or stop. A partial catalog would drop models."""
    data = {}
    for name, url in SOURCES.items():
        if folder:
            raw = (folder / name).read_bytes()
        else:
            # Some hosts refuse urllib's default agent.
            request = urllib.request.Request(
                url, headers={"User-Agent": "model-catalog-update/1"}
            )
            with urllib.request.urlopen(request, timeout=60) as response:
                raw = response.read()
        data[name] = json.loads(raw)
    return data


def window(model):
    """Return how many tokens of input a host accepts, or None."""
    limit = model.get("limit") or {}
    sizes = [limit.get(key) for key in ("context", "input")]
    return min((size for size in sizes if size), default=None)


def usable(model):
    """Whether a models.dev entry can run an agent."""
    modalities = model["modalities"]
    return (
        model.get("tool_call") is True
        and "text" in modalities["input"]
        and "text" in modalities["output"]
        and window(model) is not None
    )


def matches_checked(name, checked):
    """Mirror find_model_from_candidates in models-manager/src/manager.rs."""
    if name.startswith(checked):
        return True
    namespace, slash, rest = name.partition("/")
    return bool(
        slash
        and "/" not in rest
        and re.fullmatch(r"[A-Za-z0-9_-]+", namespace)
        and rest.startswith(checked)
    )


def ranked(rankings, openrouter):
    """Yield OpenRouter's entry and weekly tokens for each model, most used first."""
    entries = {}
    for model in openrouter["data"]:
        # Variants such as :free and :batch share a slug. Keep the plain ID.
        model = {**model, "id": model["id"].partition(":")[0]}
        entries.setdefault(model["canonical_slug"], model)
    tokens = Counter()
    for row in rankings["data"]:
        tokens[row["model_permaslug"]] += (
            row["total_prompt_tokens"] + row["total_completion_tokens"]
        )
    for slug, count in tokens.most_common():
        if slug in entries:
            yield entries[slug], count


def names_of(entry, models_dev):
    """The IDs OpenRouter, the Hugging Face Hub and the lab itself use."""
    names = [entry["id"]]
    if entry.get("hugging_face_id"):
        names.append(entry["hugging_face_id"])
    listed = models_dev["openrouter"]["models"].get(entry["id"], {})
    lab, _, model = listed.get("canonical_model_id", "").partition("/")
    if model in models_dev.get(lab, {}).get("models", {}):
        names.append(model)
    return list(dict.fromkeys(names))


def build(data, checked):
    models_dev = data["models-dev.json"]
    hosts = defaultdict(list)
    for provider in models_dev.values():
        for name, model in provider["models"].items():
            if usable(model):
                hosts[name].append(model)

    week = max(row["date"] for row in data["rankings.json"]["data"])[:10]
    catalog, taken, count, rank = [], set(), len(checked), 0
    # One model, two names: DeepSeek's own and the Hub's.
    count -= {"deepseek-flash", "deepseek-ai/DeepSeek-V4.1-Flash"} <= set(checked)
    for entry, tokens in ranked(data["rankings.json"], data["openrouter.json"]):
        names = names_of(entry, models_dev)
        published = [model for name in names for model in hosts[name]]
        if "tools" not in entry["supported_parameters"] or not published:
            continue
        rank += 1
        known = any(matches_checked(name, checked) for name in names)
        if not known and count >= TARGET:
            break
        new = [n for n in names if n not in taken and not matches_checked(n, checked)]
        if not new:
            continue
        taken.update(new)
        count += not known
        sizes = Counter(window(model) for model in published)
        most = max(sizes.values())
        images = sum("image" in m["modalities"]["input"] for m in published)
        catalog.append(
            {
                "name": entry["name"].split(": ")[-1].removesuffix("(free)").strip(),
                "reason": f"No. {rank} on OpenRouter, {tokens / 1e12:.2f}T tokens "
                f"in the week to {week}",
                "names": new,
                "window": min(size for size, n in sizes.items() if n == most),
                "max_window": max(sizes),
                "images": images * 2 > len(published),
            }
        )
    if count < TARGET:
        sys.exit(f"found only {count} models; {OUTPUT.name} is unchanged")
    return catalog


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--sources",
        type=Path,
        help=f"folder with saved copies ({', '.join(SOURCES)}) to use instead of "
        "downloading them",
    )
    args = parser.parse_args()
    checked = tuple(
        model["slug"] for model in json.loads(CHECKED.read_text())["models"]
    )
    catalog = build(load(args.sources), checked)
    old = json.loads(OUTPUT.read_text()) if OUTPUT.exists() else []
    OUTPUT.write_text(json.dumps(catalog, indent=2, ensure_ascii=False) + "\n")
    before, after = ({n for m in c for n in m["names"]} for c in (old, catalog))
    print(f"{len(catalog)} entries, {len(after)} names")
    for label, names in (("added", after - before), ("removed", before - after)):
        print(f"{label}: {', '.join(sorted(names)) or 'none'}")


if __name__ == "__main__":
    main()
