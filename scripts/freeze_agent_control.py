"""Record the original Cargo graph and binary identities before changing the workspace."""

import argparse
import hashlib
import json
import shutil
import subprocess
import tempfile
from pathlib import Path

import agent_dependency_graph as graph


def identity(path):
    return {
        "path": str(path),
        "bytes": path.stat().st_size,
        "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--binary", type=Path, default=shutil.which("codex"))
    parser.add_argument("--helper", type=Path, action="append", default=[])
    args = parser.parse_args()
    output = args.output
    output.mkdir(exist_ok=True, parents=True)
    root = graph.WORKSPACE.parent

    def run(*cmd):
        return subprocess.check_output(cmd, cwd=root, text=True).strip()

    mac, linux, manifests, sources = graph.graphs()
    members = {
        name: str(path.parent.relative_to(graph.WORKSPACE))
        for name, path in sorted(sources.items())
    }
    roots = ["codex-cli", "codex-exec", "codex-thread-manager-sample", "codex-core"]
    inventory = {
        "revision": run("git", "rev-parse", "HEAD"),
        "rustc": run("rustc", "-Vv").splitlines(),
        "cargo": run("cargo", "-V"),
        "lock_sha256": identity(graph.WORKSPACE / "Cargo.lock")["sha256"],
        "members": members,
        "closures": {
            name: {
                target: sorted(graph.reachable(edges, [name]))
                for target, edges in [
                    ("aarch64-apple-darwin", mac),
                    ("x86_64-unknown-linux-gnu", linux),
                    ("all_manifests_including_tests", manifests),
                ]
            }
            for name in roots
        },
    }
    if args.binary:
        with tempfile.TemporaryDirectory() as home:
            version = run("env", f"CODEX_HOME={home}", args.binary, "--version")
        inventory["installed"] = dict(identity(Path(args.binary)), version=version)
    inventory["helpers"] = [identity(path) for path in args.helper]
    (output / "inventory.json").write_text(json.dumps(inventory, indent=2) + "\n")
    (output / "graph.txt").write_text(run("python3", graph.__file__) + "\n")


if __name__ == "__main__":
    main()
