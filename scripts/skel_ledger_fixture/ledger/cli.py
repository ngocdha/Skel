"""Command line entry point: `python3 -B -m ledger.cli summary FILE...`."""

import argparse
import sys

from .parse import parse_file
from .report import summary


def main(argv=None):
    parser = argparse.ArgumentParser(prog="ledger")
    commands = parser.add_subparsers(dest="command", required=True)
    summarize = commands.add_parser("summary", help="print monthly and account totals")
    summarize.add_argument("files", nargs="+", help="ledger files to read")
    args = parser.parse_args(argv)

    entries = []
    for path in args.files:
        entries.extend(parse_file(path))
    print(summary(entries))
    return 0


if __name__ == "__main__":
    sys.exit(main())
