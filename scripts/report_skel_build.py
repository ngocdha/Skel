"""Report what a Skel build costs: graph drift, size, build times, startup and idle memory.

It prints a Markdown report, which CI adds to the run summary. A build that is
measured with its `--archive` is one to release, and has LIMITS: over one of
them this returns 1. No other number fails, and no other build has a limit.

    python3 scripts/report_skel_build.py --build          # time the release build
    python3 scripts/report_skel_build.py --rebuild --binary codex-rs/target/release/skel

`--out FILE` keeps the numbers as JSON, and a later run with the same file adds
to them, so CI can time the build first and measure the binary after packing it.
"""

import argparse
import difflib
import json
import os
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from probe_agent_profile import Fixture, fixture_config, fixture_env, reply
from verify_agent_routes import listener

ROOT = Path(__file__).resolve().parents[1]
WORKSPACE = ROOT / "codex-rs"
MEMBERS = ROOT / "docs/skel/skel-members.tsv"
# The file whose change stands for a one-line edit to Skel itself.
TOUCHED = ROOT / "skel/cli/src/main.rs"
RUNS = 5
# The most that a build to release may take, in MiB, and what it took on 1 January 2027. Time has no
# limit, since it depends on the machine. Raise one only for a change that is worth it, and say which.
LIMITS = {
    # Target: {what: (limit, measured)}. Memory is the median while a session waits on the model.
    "x86_64-unknown-linux-musl": {"binary": (130, 107.6), "memory": (80, 50.0)},
    "aarch64-apple-darwin": {"binary": (105, 86.7), "memory": (70, 42.2)},
}
# How long the session waits on the model before its memory is read.
SETTLE = 2.0


def build_target():
    """What Cargo builds for: the host, unless the environment names another target."""
    if named := os.environ.get("CARGO_BUILD_TARGET"):
        return named
    verbose = subprocess.check_output(["rustc", "-vV"], cwd=WORKSPACE, text=True)
    return next(
        line.split()[1] for line in verbose.splitlines() if line.startswith("host:")
    )


def graph(offline):
    """Compare the packages Skel reaches with the recorded list, and count them."""
    script = Path(__file__).with_name("agent_dependency_graph.py")
    now = subprocess.check_output(
        [sys.executable, script, "--members", "skel"], text=True
    ).splitlines()
    recorded = MEMBERS.read_text().splitlines()
    drift = [
        line
        for line in difflib.unified_diff(recorded, now, lineterm="", n=0)
        if line[:1] in "+-" and line[:3] not in ("+++", "---")
    ]
    target = build_target()
    tree = subprocess.check_output(
        [
            "cargo",
            "tree",
            "--locked",
            *(["--offline"] if offline else []),
            "-p",
            "skel",
            "--target",
            target,
            "--edges",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ],
        cwd=WORKSPACE,
        text=True,
    )
    packages = {line.removesuffix(" (*)") for line in tree.splitlines() if line}
    local = sum(" (/" in package for package in packages)
    return {
        "target": target,
        "drift": drift,
        "local_packages": local,
        "external_packages": len(packages) - local,
    }


def build(offline):
    """Time `cargo build --release` as the workspace stands. Returns seconds."""
    start = time.monotonic()
    subprocess.run(
        [
            "cargo",
            "build",
            "--release",
            "--locked",
            *(["--offline"] if offline else []),
            "-p",
            "skel",
        ],
        cwd=WORKSPACE,
        check=True,
    )
    return round(time.monotonic() - start, 1)


class Held(Fixture):
    """Answer once the measurement is taken, so the session waits on the model."""

    def respond(self, request, index):
        self.server.arrived.set()
        self.server.release.wait(timeout=60)
        return 200, reply(False, index)


def resident_kib(pid):
    out = subprocess.run(
        ["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True
    ).stdout.strip()
    return int(out) if out else None


def session(binary, server, root):
    """One run: seconds from launch to the first request, and memory while waiting."""
    env = fixture_env(root)
    (root / "home" / "bench.config.toml").write_text(
        fixture_config(server, "fixture-model")
    )
    server.arrived, server.release = threading.Event(), threading.Event()
    server.requests.clear()
    start = time.perf_counter()
    proc = subprocess.Popen(
        [binary, "--profile", "bench", "--json", "exec", "Reply with OK."],
        env=env,
        cwd=root / "work",
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        if not server.arrived.wait(timeout=60):
            proc.kill()
            raise RuntimeError(f"no request arrived: {proc.communicate()[1][-600:]}")
        startup = time.perf_counter() - start
        time.sleep(SETTLE)
        memory = resident_kib(proc.pid)
    finally:
        server.release.set()
    out, err = proc.communicate(timeout=60)
    if proc.returncode != 0 or memory is None:
        raise RuntimeError(f"session failed: {(out + err)[-600:]}")
    return startup, memory


def runtime(binary):
    version = []
    for _ in range(RUNS):
        start = time.perf_counter()
        subprocess.run([binary, "--version"], capture_output=True, check=True)
        version.append(time.perf_counter() - start)
    startups, memories = [], []
    with listener(Held) as server:
        for _ in range(RUNS):
            with tempfile.TemporaryDirectory() as temp:
                startup, memory = session(binary, server, Path(temp).resolve())
            startups.append(startup)
            memories.append(memory)
    return {
        "runs": RUNS,
        "version_ms": round(statistics.median(version) * 1000, 1),
        "startup_ms": round(statistics.median(startups) * 1000),
        "startup_ms_max": round(max(startups) * 1000),
        "idle_rss_mib": round(statistics.median(memories) / 1024, 1),
        "idle_rss_mib_max": round(max(memories) / 1024, 1),
    }


def over_limits(report):
    """What a build to release takes too much of, in words."""
    took = {
        "binary": report["binary_bytes"] / 2**20,
        "memory": report["runtime"]["idle_rss_mib"],
    }
    names = {"binary": "The binary", "memory": "Memory while waiting on the model"}
    limits = LIMITS.get(report["graph"]["target"], {})
    return [
        f"{names[what]} is {took[what]:.1f} MiB, over the limit of {limit} MiB. "
        f"It was {measured} MiB when the limit was set"
        for what, (limit, measured) in limits.items()
        if took[what] > limit
    ]


def mib(size):
    return f"{size / 2**20:.1f} MiB"


def render(report):
    lines = ["### Skel build report", "", "| Measure | Value |", "| --- | ---: |"]

    def row(name, value):
        lines.append(f"| {name} | {value} |")

    if g := report.get("graph"):
        row(f"Workspace packages Skel reaches, {g['target']}", g["local_packages"])
        row("Outside crates", g["external_packages"])
        row(
            "Packages that differ from the recorded list",
            len(g["drift"]) or "none",
        )
    if "cold_build_seconds" in report:
        cold = "empty" if report["cold_build_was_cold"] else "not empty"
        row(
            f"Release build, target folder {cold}",
            f"{report['cold_build_seconds']} s",
        )
    if "rebuild_seconds" in report:
        row("Release rebuild after touching skel", f"{report['rebuild_seconds']} s")
    if "binary_bytes" in report:
        row("Binary", mib(report["binary_bytes"]))
    if "archive_bytes" in report:
        row("Archive", mib(report["archive_bytes"]))
    if r := report.get("runtime"):
        row(f"`skel --version`, median of {r['runs']}", f"{r['version_ms']} ms")
        row(
            "Launch to first model request, median (slowest)",
            f"{r['startup_ms']} ms ({r['startup_ms_max']} ms)",
        )
        row(
            "Resident memory while waiting on the model, median (largest)",
            f"{r['idle_rss_mib']} MiB ({r['idle_rss_mib_max']} MiB)",
        )
    if report.get("graph", {}).get("drift"):
        lines += [
            "",
            "Graph drift against "
            "[skel-members.tsv](docs/skel/skel-members.tsv). If it is intended, "
            "rewrite the file with "
            "`python3 scripts/agent_dependency_graph.py --members skel`.",
            "",
            "```diff",
            *report["graph"]["drift"],
            "```",
        ]
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--build", action="store_true", help="time the release build as it stands"
    )
    parser.add_argument(
        "--rebuild",
        action="store_true",
        help="time a release build after touching one of Skel's source files",
    )
    parser.add_argument(
        "--binary", type=Path, help="measure this binary's size, startup and memory"
    )
    parser.add_argument("--archive", type=Path, help="report this archive's size")
    parser.add_argument(
        "--offline", action="store_true", help="pass --offline to Cargo"
    )
    parser.add_argument("--out", type=Path, help="read and update the numbers here")
    args = parser.parse_args()

    report = {}
    if args.out and args.out.exists():
        report = json.loads(args.out.read_text())
    report["graph"] = graph(args.offline)
    if args.build:
        named = os.environ.get("CARGO_BUILD_TARGET", "")
        built = WORKSPACE / "target" / named / "release/skel"
        report["cold_build_was_cold"] = not built.exists()
        report["cold_build_seconds"] = build(args.offline)
    if args.rebuild:
        # Only the time stamp changes, so Cargo rebuilds Skel and links again.
        os.utime(TOUCHED)
        report["rebuild_seconds"] = build(args.offline)
    if args.binary:
        report["binary_bytes"] = args.binary.stat().st_size
        report["runtime"] = runtime(args.binary.resolve())
    if args.archive:
        report["archive_bytes"] = args.archive.stat().st_size
    if args.out:
        args.out.write_text(json.dumps(report, indent=2) + "\n")
    print(render(report))
    if report["graph"]["drift"] and os.environ.get("GITHUB_ACTIONS"):
        count = len(report["graph"]["drift"])
        print(
            f"::warning::Skel's package list drifted by {count} lines", file=sys.stderr
        )
    if args.binary and args.archive and (over := over_limits(report)):
        print("\n" + "\n".join(over))
        mark = "::error::" if os.environ.get("GITHUB_ACTIONS") else ""
        sys.exit(f"{mark}{'. '.join(over)}. The limits are in {Path(__file__).name}")


if __name__ == "__main__":
    main()
