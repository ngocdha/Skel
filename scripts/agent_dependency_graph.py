"""Compare Skel, stock Codex and alternative Cargo roots offline. Python 3.11+."""

import argparse
import json
import os
import subprocess
import tomllib
from collections import Counter
from functools import cache
from pathlib import Path

WORKSPACE = Path(__file__).resolve().parents[1] / "codex-rs"
# These are all the target conditions on local paths at the audited revision.
MACOS = {None, "cfg(unix)", "cfg(any(unix, windows))"}
LINUX = MACOS | {'cfg(target_os = "linux")'}
KNOWN = LINUX | {"cfg(windows)", 'cfg(target_os = "windows")'}

LEAVES = (
    "utils-absolute-path utils-process utils-head-tail-buffer utils-pty file-search"
)
BASE = LEAVES + " sandboxing execpolicy api"
KIT = BASE + " apply-patch"
SCENARIOS = {
    name: name
    for name in (
        "cli",
        "tui",
        "exec",
        "core",
        "core-api",
        "thread-manager-sample",
        "protocol",
        "api",
        "sandboxing",
        "execpolicy",
        "exec-server",
        "apply-patch",
    )
}
SCENARIOS.update(
    {
        "skel": "skel",
        "skel+schema": "skel config-schema",
        "skel+schema+bwrap": "skel config-schema bwrap",
        "utilities": LEAVES,
        "base": BASE,
        "kit": KIT,
        "kit-policy-removed": KIT.replace(" execpolicy", ""),
        "kit+dispatch": KIT + " arg0",
        "kit+provider": KIT + " model-provider",
        "then store+tools": KIT + " model-provider thread-store tools",
        "then extension-api": KIT + " model-provider thread-store tools extension-api",
    }
)


def cargo(directory, command, *args):
    manifest = directory.resolve() / "Cargo.toml"
    return subprocess.check_output(
        ["cargo", command, "--manifest-path", manifest, *args],
        cwd=manifest.parent,
        text=True,
    )


def graphs():
    metadata = json.loads(
        cargo(
            WORKSPACE,
            "metadata",
            "--locked",
            "--offline",
            "--no-deps",
            "--format-version=1",
        )
    )
    packages = metadata["packages"]
    by_name = {p["name"]: p["id"] for p in packages}
    names = by_name.keys()
    if len(names) != len(packages):
        raise ValueError("Ambiguous workspace package names")
    by_path = {Path(p["manifest_path"]).parent.resolve(): p["id"] for p in packages}
    sources = {p["name"]: Path(p["manifest_path"]).parent / "src" for p in packages}
    mac, linux, manifests = [{name: set() for name in names} for _ in range(3)]
    for package in packages:
        src = package["name"]
        for dep in package["dependencies"]:
            if "path" not in dep:
                continue
            name, target = dep["name"], dep["target"]
            if (
                name not in names
                or by_path.get(Path(dep["path"]).resolve()) != by_name[name]
                or dep["optional"]
                or target not in KNOWN
            ):
                raise ValueError(f"Review new workspace dependency {src} -> {dep}")
            manifests[src].add(name)
            if dep["kind"] != "dev":
                if target in MACOS:
                    mac[src].add(name)
                if target in LINUX:
                    linux[src].add(name)

    # Cargo.lock records the union, including inactive targets and dev dependencies.
    locked = tomllib.loads((WORKSPACE / "Cargo.lock").read_text())
    edges = {
        p["name"]: {d.split()[0] for d in p.get("dependencies", [])} & names
        for p in locked["package"]
        if "source" not in p
    }
    if edges != manifests:
        raise ValueError("Cargo.lock and the local manifest edges disagree")
    return mac, linux, manifests, sources


@cache
def source_lines(directory):
    """A rough measure of source to own, including comments and inline tests."""
    return sum(
        len(path.read_bytes().splitlines())
        for path in directory.rglob("*.rs")
        if "tests" not in path.relative_to(directory).parts
        and path.stem != "tests"
        and not path.stem.endswith(("_test", "_tests"))
    )


def reachable(graph, roots, cuts=()):
    seen = set()
    todo = list(roots)
    while todo:
        src = todo.pop()
        if src in seen:
            continue
        seen.add(src)
        todo.extend(dst for dst in graph[src] if (src, dst) not in cuts)
    return seen


def external_count(directory, roots, expected):
    args = [arg for name in roots for arg in ("-p", name)]
    output = cargo(
        directory,
        "tree",
        "--locked",
        "--offline",
        "--target",
        "aarch64-apple-darwin",
        "--edges",
        "normal,build",
        "--prefix",
        "none",
        "--format",
        "{p}",
        *args,
    )
    ids = {line.removesuffix(" (*)") for line in output.splitlines() if line}
    local = {line.split()[0] for line in ids if " (/" in line}
    if local != expected:
        raise ValueError(f"cargo tree disagrees on {sorted(local ^ expected)}")
    return len(ids) - len(local)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--members",
        action="store_true",
        help="list manifest paths and production target membership for the selected roots",
    )
    parser.add_argument(
        "--trees-at",
        type=Path,
        metavar="WORKSPACE",
        help="verify macOS results with offline cargo tree in a cached workspace",
    )
    parser.add_argument(
        "roots", nargs="*", help="optional package names to inspect together"
    )
    args = parser.parse_args()
    if args.members and (not args.roots or args.trees_at):
        parser.error(
            "--members requires explicit roots and cannot be used with --trees-at"
        )
    mac, linux, manifests, sources = graphs()

    def expand(names):
        return [n if n in mac else "codex-" + n for n in names]

    if args.roots:
        roots = expand(args.roots)
        if unknown := set(roots) - mac.keys():
            parser.error(f"Unknown packages {sorted(unknown)}")
        if args.members:
            darwin = reachable(mac, roots)
            gnu = reachable(linux, roots)
            print("package\tmacOS\tLinux\tmanifest")
            for name in sorted(reachable(manifests, roots)):
                # Skel's own crates lie beside the workspace's folder.
                path = Path(os.path.relpath(sources[name].parent, WORKSPACE), "Cargo.toml")
                print(
                    f"{name}\t{int(name in darwin)}\t{int(name in gnu)}\t{path.as_posix()}"
                )
            return
        scenarios = {"custom": roots}
    else:
        scenarios = {}
        for label, names in SCENARIOS.items():
            roots = expand(names.split())
            if set(roots) <= mac.keys():
                scenarios[label] = roots
    print(f"{len(mac)} packages, {sum(map(len, mac.values()))} macOS workspace edges")
    print("root                    mac  linux  manifests  mac external  mac src lines")
    for label, roots in scenarios.items():
        members = reachable(mac, roots)
        external = (
            external_count(args.trees_at, roots, members) if args.trees_at else "-"
        )
        lines = sum(source_lines(sources[name]) for name in members)
        print(
            f"{label:22} {len(members):4} {len(reachable(linux, roots)):6} "
            f"{len(reachable(manifests, roots)):10} {external:>13} {lines:14,}"
        )
        if args.roots:
            print(" ".join(sorted(members)))
    if args.roots:
        return

    for src in ("skel", "codex-cli", "codex-exec", "codex-core"):
        if src not in mac:
            continue
        before = reachable(mac, [src])
        savings = Counter(
            len(before - reachable(mac, [src], {(src, dst)})) for dst in mac[src]
        )
        distribution = dict(sorted(savings.items()))
        print(f"{src} single-edge cuts (packages saved -> edge count) {distribution}")
    for src, dst in (
        ("codex-cli", "codex-tui"),
        ("codex-exec", "codex-app-server-client"),
    ):
        if dst not in mac.get(src, ()):
            continue
        print(
            f"Without {src} -> {dst}, {len(reachable(mac, [src], {(src, dst)}))} remain"
        )
    gate = ("codex-sandboxing", "codex-statsig")
    test = ("codex-linux-sandbox", "codex-core")
    if "kit" not in scenarios:
        return
    kit = scenarios["kit"]
    print("Kit, Linux without gate edge", len(reachable(linux, kit, {gate})))
    print(
        "Kit, manifests without both Linux edges",
        len(reachable(manifests, kit, {gate, test})),
    )


if __name__ == "__main__":
    main()
