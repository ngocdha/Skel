"""Check that nothing heavy or foreign is part of what `cargo build --locked -p skel` compiles.

    python3 scripts/check_skel_graph.py
    python3 scripts/check_skel_graph.py --self-check

It follows Skel's normal and build dependencies, on every platform, and fails on a package from
`desktop/`, `third_party/` or any other place outside `codex-rs` and `skel`, on one that
`Cargo.lock` lacks, and on the desktop window's and WezTerm's crates by name, wherever they come
from. It names the package and the chain that leads to it. It builds nothing, but Cargo may
download locked crates.

report_skel_build.py reports every other change of the package list, and fails on none.
"""

import argparse
import json
import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
HEAVY = re.compile(r"rune|opencode|psychoscript|session-view|wezterm", re.I)


def problem(package, locked, root):
    """What is wrong with a package that Skel reaches, or None."""
    name, source = package["name"], package["source"]
    if HEAVY.match(name):
        return "a crate of the desktop window or of WezTerm"
    # Only a package from a path has no source.
    if source is None:
        manifest = Path(package["manifest_path"])
        for folder in ("desktop", "third_party"):
            if manifest.is_relative_to(root / folder):
                return f"it lies in {folder}/"
        if not any(manifest.is_relative_to(root / folder) for folder in ("codex-rs", "skel")):
            return f"it lies outside codex-rs and skel, at {manifest}"
    elif (name, package["version"], source) not in locked:
        return f"Cargo.lock has no {package['version']} from {source}"
    return None


def check(metadata, lock, root=ROOT):
    """The number of packages Skel reaches, and a line for each that it must not."""
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node["deps"] for node in metadata["resolve"]["nodes"]}
    locked = {(p["name"], p["version"], p.get("source")) for p in lock["package"]}
    start = next(
        key for key, p in packages.items() if p["name"] == "skel" and not p["source"]
    )
    # Breadth first, so that the chain to a package is a shortest one.
    chains, todo, found = {start: ["skel"]}, [start], []
    for key in todo:
        if wrong := problem(packages[key], locked, root):
            found.append(f"{' -> '.join(chains[key])}: {wrong}")
            # What it brings along is not worth a line each.
            continue
        for dep in nodes[key]:
            kinds = {kind["kind"] for kind in dep["dep_kinds"]}
            if kinds != {"dev"} and dep["pkg"] not in chains:
                chains[dep["pkg"]] = [*chains[key], packages[dep["pkg"]]["name"]]
                todo.append(dep["pkg"])
    return len(chains), found


def self_check():
    """Made-up graphs, each with one thing wrong or nothing."""
    root = Path("/repo")
    registry = "registry+https://github.com/rust-lang/crates.io-index"
    git = "git+https://example.invalid/repo?rev=1#1"

    def graph(name, source=None, folder="codex-rs/x", kind=None, locked=True):
        """Skel uses `middle`, which uses one more package in the way that `kind` says."""

        def package(name, source, folder):
            manifest = str(root / folder / "Cargo.toml")
            own = {"name": name, "version": "1.0.0", "source": source}
            return {"id": name, "manifest_path": manifest, **own}

        def uses(name, kind=None):
            return [{"pkg": name, "dep_kinds": [{"kind": kind, "target": None}]}]

        packages = [
            package("skel", None, "skel/cli"),
            package("middle", None, "codex-rs/middle"),
            package(name, source, folder),
        ]
        nodes = [
            {"id": "skel", "deps": uses("middle")},
            {"id": "middle", "deps": uses(name, kind)},
            {"id": name, "deps": []},
        ]
        lock = {"package": packages if locked else packages[:2]}
        return {"packages": packages, "resolve": {"nodes": nodes}}, lock

    outside = "../home/.cargo/x"
    for wanted, case in (
        (None, graph("serde", registry, outside)),
        (None, graph("serde", git, outside)),
        (None, graph("own")),
        (None, graph("own", folder="skel/x")),
        # A test may use what the program may not.
        (None, graph("rune", git, outside, kind="dev")),
        ("lies in desktop/", graph("innocent", folder="desktop/x")),
        ("lies in third_party/", graph("innocent", folder="third_party/x")),
        ("lies in third_party/", graph("innocent", folder="third_party/x", kind="build")),
        ("lies outside codex-rs and skel", graph("innocent", folder="tools/x")),
        # The name begins like the folder's and is another's.
        ("lies outside codex-rs and skel", graph("innocent", folder="codex-rs-2/x")),
        ("lies outside codex-rs and skel", graph("innocent", folder="skel-2/x")),
        ("Cargo.lock has no 1.0.0", graph("serde", registry, outside, locked=False)),
        ("desktop window", graph("rune", git, outside)),
        ("desktop window", graph("rune-kit-core", git, outside, kind="build")),
        ("desktop window", graph("opencode-ui", git, outside)),
        ("desktop window", graph("psychoscript", git, outside)),
        ("desktop window", graph("session-view", git, outside)),
        ("WezTerm", graph("wezterm-term", registry, outside)),
    ):
        found = check(*case, root)[1]
        name = case[0]["packages"][2]["name"]
        if wanted is None:
            assert not found, (name, found)
        else:
            assert len(found) == 1 and wanted in found[0], (name, wanted, found)
            assert found[0].startswith(f"skel -> middle -> {name}: "), found
    print("Every planted package was found, and nothing else")


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument(
        "--self-check",
        action="store_true",
        help="show on made-up graphs that each kind of package is found",
    )
    parser.add_argument(
        "--offline", action="store_true", help="do not let Cargo download crates"
    )
    args = parser.parse_args()
    if args.self_check:
        self_check()
        return 0
    command = ["cargo", "metadata", "--locked", "--format-version", "1"]
    metadata = json.loads(
        subprocess.run(
            command + ["--offline"] * args.offline,
            cwd=ROOT / "codex-rs",
            check=True,
            stdout=subprocess.PIPE,
        ).stdout
    )
    lock = tomllib.loads((ROOT / "codex-rs/Cargo.lock").read_text(encoding="utf-8"))
    count, found = check(metadata, lock)
    for line in found:
        print(line)
    print(f"Skel reaches {count} packages, {len(found)} of which it must not")
    return int(bool(found))


if __name__ == "__main__":
    sys.exit(main())
