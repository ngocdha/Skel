"""Regenerate the schema files Skel keeps, or check that they are current.

The three generators are the ones stock Codex uses. Each writes over the
checked-in files, so `--check` also rewrites them and then fails if Git sees
a difference. Nothing here needs Node, Prettier, uv or the Python SDK.
"""

import argparse
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WORKSPACE = ROOT / "codex-rs"
PROFILE = "dev-small"
PROTOCOL_SCHEMAS = WORKSPACE / "app-server-protocol" / "schema"
# What each generator writes, relative to the repository root.
OUTPUTS = [
    "codex-rs/core/config.schema.json",
    "codex-rs/hooks/schema",
    "codex-rs/app-server-protocol/schema",
]


def generators(cargo):
    yield (
        "config.toml schema",
        ["cargo", "run", *cargo, "-p", "codex-config-schema"],
        {},
    )
    yield (
        "hook schemas",
        [
            "cargo",
            "run",
            *cargo,
            "-p",
            "codex-hooks",
            "--bin",
            "write_hooks_schema_fixtures",
        ],
        {},
    )
    # The protocol writes its fixtures from an ignored test, as upstream does:
    # first the stable files, then the experimental exports, which live only
    # in schema/precomputed.
    for name, experimental in (
        ("protocol schemas", "0"),
        ("experimental exports", "1"),
    ):
        yield (
            name,
            [
                "cargo",
                "test",
                *cargo,
                "-p",
                "codex-app-server-protocol",
                "--lib",
                "schema_fixtures_tests::write_schema_fixtures_from_env",
                "--",
                "--exact",
                "--ignored",
            ],
            {
                "CODEX_APP_SERVER_SCHEMA_ROOT": str(PROTOCOL_SCHEMAS),
                "CODEX_APP_SERVER_SCHEMA_EXPERIMENTAL": experimental,
            },
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="fail if regenerating changes a checked-in file",
    )
    parser.add_argument(
        "--offline", action="store_true", help="do not let Cargo download crates"
    )
    args = parser.parse_args()

    cargo = ["--locked", "--profile", PROFILE]
    if args.offline:
        cargo.append("--offline")
    for name, command, extra in generators(cargo):
        print(f"\n== {name}", flush=True)
        code = subprocess.run(
            command, cwd=WORKSPACE, env={**os.environ, **extra}, check=False
        ).returncode
        if code:
            print(f"FAILED ({code}): {name}")
            return 1

    changed = subprocess.run(
        ["git", "status", "--porcelain", "--", *OUTPUTS],
        cwd=ROOT,
        stdout=subprocess.PIPE,
        text=True,
        check=True,
    ).stdout
    print("\n== Summary")
    if not changed:
        print("The checked-in schemas are current.")
        return 0
    print(changed, end="")
    if args.check:
        print("The checked-in schemas are stale. Review and commit the files above.")
        return 1
    print("Review and commit the files above.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
