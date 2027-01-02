"""Build Skel for release and pack it with its licenses into one archive.

The archive holds the `skel` binary exactly as Cargo linked it, the licenses,
the notice, the README, a list of every third-party crate in the build
with its license, and the texts of those licenses. Beside it goes a `.sha256`
file. It is built for the host, or for CARGO_BUILD_TARGET. The binary is not stripped or signed.

With `--desktop` the archive holds the desktop window as well. For Linux its
folders are those of an installation, so it unpacks into `~/.local`. The window
has a `skel` of its own there, apart from one in `~/.local/bin`. For macOS
it is a disk image, with Skel.app to drag to the Applications beside it. The
app has an ad hoc signature, which macOS wants before an app may notify, and
which names nobody.
"""

import argparse
import gzip
import hashlib
import io
import json
import os
import plistlib
import re
import struct
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WORKSPACE = ROOT / "codex-rs"
DOCUMENTS = ["LICENSE", "LICENSE-MIT", "NOTICE", "README.md"]
THIRD_PARTY = "THIRD-PARTY.tsv"
LICENSE_TEXTS = "THIRD-PARTY-LICENSES.txt"
DESKTOP_THIRD_PARTY = "THIRD-PARTY-DESKTOP.tsv"
DESKTOP_LICENSE_TEXTS = "THIRD-PARTY-LICENSES-DESKTOP.txt"
# What a crate calls the file with its license, also where it holds the code of others.
LICENSE_FILE = re.compile(r"(licen[cs]es?|copying|copyright|notice|unlicense|ofl)([-._ ].*)?", re.I)
# The texts of crates that come without one, each from the crate's repository.
MISSING_TEXTS = {
    "Inflector": "Inflector.txt",
    "base64-simd": "simd.txt",
    "block2": "objc2.txt",
    "cookie-factory": "cookie-factory.txt",
    "debugserver-types": "debugserver-types.txt",
    "include_dir": "include_dir.txt",
    "include_dir_macros": "include_dir.txt",
    "mxc-sdk": "mxc.txt",
    "objc2": "objc2.txt",
    "objc2-encode": "objc2.txt",
    "objc2-foundation": "objc2.txt",
    "ts-rs": "ts-rs.txt",
    "ts-rs-macros": "ts-rs.txt",
    "vsimd": "simd.txt",
}
DESKTOP = ROOT / "desktop"
# The oldest macOS that OpenCode builds its own window for, on the same toolkit.
MACOS = "13.0"


def output(command, cwd=ROOT):
    return subprocess.run(
        command, cwd=cwd, stdout=subprocess.PIPE, text=True, check=True
    ).stdout


def build(cargo, name="skel", workspace=WORKSPACE):
    """Build a release binary and return the path Cargo reports for it."""
    proc = subprocess.run(
        ["cargo", "build", *cargo, "--release", "-p", name]
        + ["--message-format", "json-render-diagnostics"],
        cwd=workspace,
        stdout=subprocess.PIPE,
        text=True,
        check=False,
    )
    if proc.returncode:
        sys.exit(proc.returncode)
    built = [
        message["executable"]
        for message in map(json.loads, proc.stdout.splitlines())
        if message.get("executable") and message["target"]["name"] == name
    ]
    return Path(built[-1])


def window_target(target, host):
    """The window loads the system's graphics driver, so it cannot be static as Skel may be."""
    return host if target.replace("-musl", "-gnu") == host else target


def third_party(cargo, target, name="skel", workspace=WORKSPACE):
    """List the crates from outside this repository that the build uses."""
    lines = output(
        ["cargo", "tree", *cargo, "-p", name, "--target", target]
        + ["-e", "normal,build", "--prefix", "none", "--format", "{p}\t{l}\t{r}"],
        cwd=workspace,
    ).splitlines()
    rows = set()
    for line in lines:
        # Cargo marks a crate it has already printed.
        package, license, repository = line.removesuffix(" (*)").split("\t")
        name, version, *rest = package.split(" ")
        # Workspace crates show their path. They are covered by LICENSE and NOTICE.
        if any(part.startswith("(/") for part in rest):
            continue
        rows.add((name, version.removeprefix("v"), license, repository))
    missing = sorted(
        f"{name} {version}" for name, version, license, _ in rows if not license
    )
    if missing:
        sys.exit(f"no license recorded for: {', '.join(missing)}")
    table = ["crate\tversion\tlicense\trepository"]
    table += ["\t".join(row) for row in sorted(rows)]
    return "\n".join(table) + "\n"


def license_files(folder):
    """The license files of one crate, and of what others wrote in it."""
    found = []
    for path in sorted(folder.rglob("*")):
        inside = path.relative_to(folder).parts[:-1]
        named = LICENSE_FILE.fullmatch(path.name) or any(map(LICENSE_FILE.fullmatch, inside))
        code = path.suffix in {".rs", ".py", ".c", ".h", ".star", ".toml"}
        if named and not code and path.is_file():
            found.append(path)
    return found


def repository_texts(package):
    """The license files of the repository that Cargo fetched a crate from: those nearest above it."""
    if not (package["source"] or "").startswith("git+"):
        return []
    for folder in list(Path(package["manifest_path"]).parents)[1:]:
        found = [path for path in folder.iterdir() if LICENSE_FILE.fullmatch(path.name)]
        found = sorted(path for path in found if path.is_file())
        # Cargo leaves this file at the top of what it fetched.
        if found or (folder / ".cargo-ok").exists():
            return found
    return []


def license_texts(cargo, target, name="skel", workspace=WORKSPACE, table_name=THIRD_PARTY):
    """The license texts of the crates that `third_party` lists, each text once. Most licenses want
    theirs to go with a binary. A crate for which there is none stops the packing."""
    command = ["cargo", "metadata", *cargo, "--format-version", "1", "--filter-platform", target]
    packages = json.loads(output(command, cwd=workspace))["packages"]
    crates = {(package["name"], package["version"]): package for package in packages}
    table = third_party(cargo, target, name, workspace).splitlines()[1:]
    rows = [line.split("\t")[:3] for line in table]
    of_repository = {}
    found = {}
    for crate, version, _ in rows:
        package = crates[crate, version]
        paths = license_files(Path(package["manifest_path"]).parent)
        # A crate may have only the license of a font in it, and its own above.
        paths += [path for path in repository_texts(package) if path not in paths]
        texts = [path.read_text("utf-8", "replace").strip() for path in paths]
        found[crate, version] = texts
        if texts and package["repository"]:
            of_repository.setdefault(package["repository"], texts)
    users, apache, missing = {}, [], []
    for crate, version, license in rows:
        kept = MISSING_TEXTS.get(crate)
        if crate.startswith("protoc-bin-vendored"):
            kept = "protoc-bin-vendored.txt"
        elif crate.startswith("oxc_"):
            kept = "oxc.txt"
        texts = found[crate, version]
        if not texts and kept:
            texts = [(ROOT / "scripts/license_texts" / kept).read_text("utf-8").strip()]
        # Crates of one repository often leave the file to one of them.
        texts = texts or of_repository.get(crates[crate, version]["repository"], [])
        if not texts and "Apache-2.0" in license and " AND " not in license:
            apache.append(f"{crate} {version}")
        elif not texts:
            missing.append(f"{crate} {version} ({license})")
        for text in texts:
            users.setdefault(text, {})[f"{crate} {version}"] = None
    if missing:
        sys.exit(f"no license text for: {', '.join(missing)}")
    line = "=" * 80
    parts = [f"The licenses of the crates in {name}. {table_name} names each crate's license."]
    if apache:
        parts.append(
            "These come without a text of their own. They are used under the Apache License 2.0,\n"
            "which is in LICENSE:\n\n" + "\n".join(apache)
        )
    parts += ["\n".join(names) + "\n\n" + text for text, names in users.items()]
    return f"\n\n{line}\n".join(parts) + "\n"


def notices(cargo, target):
    """What OpenCode and Rune say about the code of others in them."""
    command = ["cargo", "metadata", *cargo, "--format-version", "1", "--filter-platform", target]
    metadata = json.loads(output(command, cwd=DESKTOP))
    crates = {package["name"]: Path(package["manifest_path"]) for package in metadata["packages"]}
    # Each repository's own files are over its crates.
    files = {
        "OPENCODE-NOTICES.md": crates["session-view"].parents[2] / "THIRD_PARTY_NOTICES.md",
        "RUNE-NOTICES.md": crates["rune-theme-opencode"].parents[2] / "THIRD_PARTY_NOTICES.md",
    }
    return [(name, path.read_bytes()) for name, path in files.items()]


def desktop_documents(cargo, target, own):
    """The licenses, the notices and the lists of crates of both programs, which may have been built
    for different targets. `own` is the window's."""
    texts = {
        THIRD_PARTY: third_party(cargo, target),
        LICENSE_TEXTS: license_texts(cargo, target),
        DESKTOP_THIRD_PARTY: third_party(cargo, own, "skel-desktop", DESKTOP),
        DESKTOP_LICENSE_TEXTS: license_texts(
            cargo, own, "skel-desktop", DESKTOP, DESKTOP_THIRD_PARTY
        ),
    }
    files = [(name, (ROOT / name).read_bytes()) for name in DOCUMENTS]
    files += [(name, text.encode()) for name, text in texts.items()]
    return files + notices(cargo, own)


def desktop_files(documents, binary, window):
    """What goes where in an installation of the window and the engine it starts, on Linux."""
    share, doc, lib = "share", "share/doc/skel-desktop", "lib/skel-desktop"
    # The window follows the link and finds the others beside itself. That way it keeps the engine it
    # was built with, whatever `skel` the person installs or updates for the terminal.
    files = [
        ("bin/skel-desktop", f"../{lib}/skel-desktop", None),
        (f"{lib}/skel", binary.read_bytes(), 0o755),
        (f"{lib}/skel-desktop", window.read_bytes(), 0o755),
        # Cargo builds it beside the window.
        (f"{lib}/skel-panel", window.with_name("skel-panel").read_bytes(), 0o755),
    ]
    for place, name in (
        ("applications", "skel-desktop.desktop"),
        ("icons/hicolor/scalable/apps", "skel-desktop.svg"),
        ("icons/hicolor/256x256/apps", "skel-desktop.png"),
    ):
        files.append((f"{share}/{place}/{name}", (DESKTOP / "assets" / name).read_bytes(), 0o644))
    # Small ones have a drawing of their own, skel-desktop-small.svg.
    for size in (16, 24, 32):
        png = (DESKTOP / f"assets/skel-desktop-{size}.png").read_bytes()
        place = f"{share}/icons/hicolor/{size}x{size}/apps"
        files.append((f"{place}/skel-desktop.png", png, 0o644))
    files += [(f"{doc}/{name}", data, 0o644) for name, data in documents]
    # A panel comes as its source. It is loaded once a person put it into their home and approved it.
    for path in sorted((DESKTOP / "panels").glob("*/*")):
        files.append((f"{doc}/{path.relative_to(DESKTOP)}", path.read_bytes(), 0o644))
    return files


def icon(png, small):
    """The pictures of 256 and 32 pixels as an .icns file, which can hold a PNG as it is: the large
    one for its own size, and each for half its size on a screen with twice the pixels."""
    kinds = ((b"ic11", small), (b"ic08", png), (b"ic13", png))
    entries = b"".join(kind + struct.pack(">I", len(png) + 8) + png for kind, png in kinds)
    return b"icns" + struct.pack(">I", len(entries) + 8) + entries


def app_files(documents, binary, window, version):
    """Skel.app, with the window and beside it the engine it starts."""
    plist = {
        "CFBundleDevelopmentRegion": "en",
        "CFBundleDisplayName": "Skel",
        "CFBundleExecutable": "skel-desktop",
        "CFBundleIconFile": "skel-desktop",
        "CFBundleIdentifier": "io.github.ngocdha.skel-desktop",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleName": "Skel",
        "CFBundlePackageType": "APPL",
        # Apple takes numbers alone here, without a word such as `alpha`.
        "CFBundleShortVersionString": version.split("-")[0],
        "CFBundleVersion": version.split("-")[0],
        "LSApplicationCategoryType": "public.app-category.developer-tools",
        "LSMinimumSystemVersion": MACOS,
        "NSHighResolutionCapable": True,
        # The engine saves the session as the window goes, so macOS may not just end them.
        "NSSupportsAutomaticTermination": False,
        "NSSupportsSuddenTermination": False,
    }
    png = (DESKTOP / "assets/skel-desktop.png").read_bytes()
    small = (DESKTOP / "assets/skel-desktop-32.png").read_bytes()
    files = [
        ("Info.plist", plistlib.dumps(plist), 0o644),
        ("MacOS/skel", binary.read_bytes(), 0o755),
        ("MacOS/skel-desktop", window.read_bytes(), 0o755),
        # Cargo builds it beside the window, which looks for it there too.
        ("MacOS/skel-panel", window.with_name("skel-panel").read_bytes(), 0o755),
        ("Resources/skel-desktop.icns", icon(png, small), 0o644),
    ]
    files += [(f"Resources/licenses/{name}", data, 0o644) for name, data in documents]
    # A panel comes as its source. It is loaded once a person put it into their home and approved it.
    for path in sorted((DESKTOP / "panels").glob("*/*")):
        files.append((f"Resources/{path.relative_to(DESKTOP)}", path.read_bytes(), 0o644))
    with tempfile.TemporaryDirectory() as folder:
        app = Path(folder) / "Skel.app"
        for name, data, mode in files:
            path = app / "Contents" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            path.chmod(mode)
        # It signs the window's program and lists the rest. The others keep the linker's own.
        subprocess.run(["codesign", "--force", "--sign", "-", app], check=True)
        subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
        modes = {f"Contents/{name}": mode for name, _, mode in files}
        paths = [path for path in sorted(app.rglob("*")) if path.is_file()]
        names = [path.relative_to(app).as_posix() for path in paths]
        return [
            (f"Skel.app/{name}", path.read_bytes(), modes.get(name, 0o644))
            for name, path in zip(names, paths)
        ]


def tarball(files, packed, name, when):
    """Write an archive. The same commit and binary always give the same bytes."""
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.PAX_FORMAT) as archive:
        for path, data, mode in sorted(files):
            info = tarfile.TarInfo(f"{name}/{path}")
            info.mtime = when
            if mode is None:
                info.type, info.linkname, info.mode = tarfile.SYMTYPE, data, 0o777
                archive.addfile(info)
                continue
            info.size, info.mode = len(data), mode
            archive.addfile(info, io.BytesIO(data))
    with packed.open("wb") as handle:
        with gzip.GzipFile(fileobj=handle, mode="wb", mtime=0, filename="") as zipped:
            zipped.write(raw.getvalue())


def disk_image(files, packed, when):
    """Write the app into a disk image that opens as a folder, with a link to where apps belong."""
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        # It becomes the top of the volume, and a temporary folder is its owner's alone.
        root.chmod(0o755)
        for name, data, mode in files:
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            path.chmod(mode)
            os.utime(path, (when, when))
        subprocess.run(["codesign", "--verify", "--deep", "--strict", root / "Skel.app"], check=True)
        (root / "Applications").symlink_to("/Applications")
        command = ["hdiutil", "create", "-ov", "-volname", "Skel", "-srcfolder", root]
        command += ["-fs", "HFS+", "-format", "UDZO", packed]
        # It can find its own new volume busy, as when Spotlight looks into it.
        for wait in (5, 15, None):
            done = subprocess.run(command, stdout=sys.stderr, check=wait is None)
            if done.returncode == 0:
                return
            time.sleep(wait)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--binary",
        type=Path,
        help="pack this Skel build instead of building one. It must come from this commit",
    )
    parser.add_argument(
        "--desktop", action="store_true", help="pack the desktop window with it"
    )
    parser.add_argument(
        "--window",
        type=Path,
        help="with --desktop, pack this build of the window, and the skel-panel beside it, instead of "
        "building one",
    )
    parser.add_argument(
        "--out", type=Path, default=ROOT / "dist", help="where to write the archive"
    )
    parser.add_argument(
        "--offline", action="store_true", help="do not let Cargo download crates"
    )
    args = parser.parse_args()
    if args.binary and not args.binary.is_file():
        parser.error(f"no such file: {args.binary}")

    cargo = ["--locked"] + (["--offline"] if args.offline else [])
    # Cargo builds for this one too, if it is set.
    host = next(
        line.removeprefix("host: ")
        for line in output(["rustc", "-vV"], cwd=WORKSPACE).splitlines()
        if line.startswith("host: ")
    )
    target = os.environ.get("CARGO_BUILD_TARGET") or host
    with (WORKSPACE / "Cargo.toml").open("rb") as handle:
        version = tomllib.load(handle)["workspace"]["package"]["version"]
    commit = output(["git", "rev-parse", "--short=10", "HEAD"]).strip()
    if output(["git", "status", "--porcelain", "--untracked-files=no"]):
        commit += "-dirty"
    when = int(output(["git", "log", "-1", "--format=%ct"]))

    binary = (args.binary or build(cargo)).resolve()
    reported = output([binary, "--version"]).strip()
    if reported != f"skel {version}":
        sys.exit(f"{binary} reports {reported!r}, expected 'skel {version}'")

    if args.desktop:
        own = window_target(target, host)
        window = args.window or build([*cargo, "--target", own], "skel-desktop", DESKTOP)
        reported = output([window, "--version"]).strip()
        if reported != f"skel-desktop {version}":
            sys.exit(f"{window} reports {reported!r}, expected 'skel-desktop {version}'")
        name = f"skel-desktop-{version}-{commit}-{own}"
        documents = desktop_documents(cargo, target, own)
        if sys.platform == "darwin":
            files = app_files(documents, binary, window, version)
        else:
            files = desktop_files(documents, binary, window)
    else:
        name = f"skel-{version}-{commit}-{target}"
        files = [("skel", binary.read_bytes(), 0o755)]
        files += [(doc, (ROOT / doc).read_bytes(), 0o644) for doc in DOCUMENTS]
        files.append((THIRD_PARTY, third_party(cargo, target).encode(), 0o644))
        files.append((LICENSE_TEXTS, license_texts(cargo, target).encode(), 0o644))

    args.out.mkdir(parents=True, exist_ok=True)
    if args.desktop and sys.platform == "darwin":
        packed = args.out / f"{name}.dmg"
        disk_image(files, packed, when)
    else:
        packed = args.out / f"{name}.tar.gz"
        tarball(files, packed, name, when)
    digest = hashlib.sha256(packed.read_bytes()).hexdigest()
    packed.with_name(packed.name + ".sha256").write_text(f"{digest}  {packed.name}\n")

    for path, data, mode in files:
        if mode == 0o755:
            digest_of = hashlib.sha256(data).hexdigest()
            print(f"{path:16} {digest_of}  {len(data):,} bytes")
    print(f"{'archive':16} {digest}  {packed.stat().st_size:,} bytes")
    print(packed)
    return 0


if __name__ == "__main__":
    sys.exit(main())
