"""Check that Skel and its desktop window use only crates under a license that `deny.toml` allows.

    python3 scripts/check_licenses.py
    python3 scripts/check_licenses.py --self-check

It needs cargo-deny, at the version that .github/workflows/skel-linux.yml installs. Both workspaces
share the list in codex-rs/deny.toml. Crates for every platform, every feature, tests and build
scripts count. In codex-rs it also checks where crates come from and which are banned.

Advisories are left out, as a new one would fail a change that has nothing to do with it.
docs/skel/release.md says how to check them. Code that is not a crate, such as the C sources in
codex-rs/vendor, is not seen.
"""

import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CONFIG = "codex-rs/deny.toml"
WORKSPACES = {"codex-rs": ["licenses", "bans", "sources"], "desktop": ["licenses"]}


def deny(root, workspace, *options, **run):
    """Let cargo-deny check one workspace. The list is shared, so an unused entry is no news."""
    command = ["cargo", "deny", "--log-level", "error", "--all-features", *options]
    command += ["--config", str(root / CONFIG), "check", *WORKSPACES[workspace]]
    return subprocess.run(command, cwd=root / workspace, check=False, **run)


def plant(root, workspace, name, field, uses, text):
    """A small workspace of the same shape, whose one crate uses `name` in the way of `uses`."""
    top = root / workspace
    member = top / "member" if workspace == "codex-rs" else top
    if member != top:
        top.mkdir(parents=True, exist_ok=True)
        (top / "Cargo.toml").write_text(
            '[workspace]\nresolver = "2"\nmembers = ["member"]\n', encoding="utf-8"
        )
    planted = root / "planted"
    own = 'license = "MIT"\n' + ("" if member != top else "\n[workspace]\n")
    for folder, crate, rest in (
        (member, "user", own + uses.format(f'{name} = {{ path = "{planted}"')),
        (planted, name, field),
    ):
        (folder / "src").mkdir(parents=True)
        (folder / "src/lib.rs").touch()
        (folder / "Cargo.toml").write_text(
            f'[package]\nname = "{crate}"\nversion = "1.0.0"\nedition = "2021"\n{rest}\n',
            encoding="utf-8",
        )
    if text:
        (planted / "LICENSE").write_text(text, encoding="utf-8")


def self_check():
    """Plant one crate at a time, with the real list, and see that the check notices."""
    normal = "[dependencies]\n{} }}\n"
    gpl = 'license = "GPL-3.0-only"\n'
    rejected, unlicensed = "error[rejected]", "error[unlicensed]"
    cases = [
        (None, "planted", 'license = "MIT"\n', normal, None),
        (None, "planted", 'license = "MIT OR GPL-3.0-only"\n', normal, None),
        (rejected, "planted", gpl, normal, None),
        (rejected, "planted", 'license = "MIT AND GPL-3.0-only"\n', normal, None),
        (rejected, "planted", 'license = "LicenseRef-Unheard-Of"\n', normal, None),
        (unlicensed, "planted", "", normal, None),
        (unlicensed, "planted", "", normal, "Ask before you use this.\n"),
        # Private crates count too.
        (rejected, "planted", gpl + "publish = false\n", normal, None),
        # What one crate may have, another may not.
        (None, "rune-text-fonts", 'license = "MIT AND OFL-1.1"\n', normal, None),
        (rejected, "rune-text-fonts", gpl, normal, None),
        (rejected, "planted", 'license = "OFL-1.1"\n', normal, None),
        (None, "skel-events", 'license = "MIT AND LicenseRef-MITNC-1.0"\n', normal, None),
        (rejected, "planted", 'license = "LicenseRef-MITNC-1.0"\n', normal, None),
        # What a plain build on Linux leaves out.
        (rejected, "planted", gpl, "[target.'cfg(windows)'.dependencies]\n{} }}\n", None),
        (rejected, "planted", gpl, "[dependencies]\n{}, optional = true }}\n", None),
        (rejected, "planted", gpl, "[build-dependencies]\n{} }}\n", None),
        (rejected, "planted", gpl, "[dev-dependencies]\n{} }}\n", None),
    ]
    for workspace in WORKSPACES:
        for wanted, name, field, uses, text in cases:
            with tempfile.TemporaryDirectory() as folder:
                root = Path(folder).resolve()
                plant(root, workspace, name, field, uses, text)
                (root / CONFIG).parent.mkdir(exist_ok=True)
                (root / CONFIG).write_bytes((ROOT / CONFIG).read_bytes())
                pipe = {"stdout": subprocess.PIPE, "stderr": subprocess.STDOUT}
                run = deny(root, workspace, "--offline", **pipe, text=True, encoding="utf-8")
            case = (workspace, name, field, uses, run.returncode, run.stdout)
            if wanted is None:
                assert run.returncode == 0 and "licenses ok" in run.stdout, case
            else:
                # It has to fail for this crate, and not because it could not run.
                assert run.returncode != 0 and "licenses FAILED" in run.stdout, case
                assert run.stdout.count("error[") == run.stdout.count(wanted) == 1, case
                assert f"{name} v1.0.0" in run.stdout, case
    print("Every planted license was judged right, in both workspaces")


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument(
        "--self-check",
        action="store_true",
        help="show on planted crates that a license that is not allowed fails the check",
    )
    parser.add_argument(
        "--offline", action="store_true", help="do not let Cargo download crates"
    )
    args = parser.parse_args()
    if args.self_check:
        self_check()
        return 0
    options = ["--locked"] + ["--offline"] * args.offline
    failed = False
    for workspace in WORKSPACES:
        print(f"{workspace}:", flush=True)
        failed |= deny(ROOT, workspace, *options).returncode != 0
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
