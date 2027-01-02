# Build, test, package and install

Part of [Skel Documentation](README.md) · Next: [Setup (`skel init` & `skel doctor`)](setup.md)

Run these commands from the repository root. They change into `codex-rs` or `skel` themselves, because that is
where rustup finds the pinned toolchain and Cargo finds the [workspace
settings](../../codex-rs/.cargo/config.toml). Once the crates are downloaded, you can add `--offline` to any
of them. `just` is optional: each recipe runs the command beside it.

| Task | Command | `just` |
| --- | --- | --- |
| Build for development | `(cd codex-rs && cargo build --locked -p skel)` | `just build` |
| Build for release | `(cd codex-rs && cargo build --locked --release -p skel)` | `just release` |
| Install | `(cd skel && cargo install --locked --path cli)` | `just install` |
| Run the suite | `python3 scripts/test_skel.py` | `just test-skel` |
| Lint Skel's own code | `python3 scripts/clippy_skel.py` | `just clippy-skel` |
| Regenerate schemas | `python3 scripts/write_skel_schemas.py` | `just schema` |
| Package | `python3 scripts/package_skel.py` | `just package` |

## Prerequisites

To build and run Skel you need:

- **rustup.** The [toolchain file](../../codex-rs/rust-toolchain.toml) pins Rust 1.101.0, which rustup
  installs on first use.
- **A C toolchain.** On macOS, install the Xcode command line tools. On Debian or Ubuntu, install the packages
  that [CI uses](../../.github/actions/setup-skel-linux/action.yml):
  `build-essential clang cmake libssl-dev pkg-config`.
- **Git**, version 2.36 or later if you want to use `--worktree`.
- **bubblewrap on Linux**, with unprivileged user namespaces allowed. Ubuntu 24.04 blocks them through
  AppArmor. `skel doctor` tells you if that is so, and on the systems it knows it names the command that fixes
  it.

The suite and the scripts also need Python 3.11 or later, a POSIX shell and the OpenSSL command line tool. CI
installs `ripgrep` and `zsh` for them on Linux. [Testing](testing.md#verify-without-a-model) lists what each
check uses. Some of the tasks below need `gh`, `uv` or `cargo-deny` as well.

## Install

`cargo install` builds with the release profile and copies `skel` to `~/.cargo/bin`:

```sh
(cd skel && cargo install --locked --path cli)
```

Add `--root DIR` to install it under `DIR/bin` instead. The last step optimizes the whole program at once and
needs about 9 GB of memory on Linux x86-64. On a 16 GB machine, close other builds first, or set
`CARGO_PROFILE_RELEASE_LTO=false` for a trial build, which then isn't built the way a release is. The result
is a single executable of about 103 MB with no companion files.

Skel keeps its profiles, logins and sessions in `~/.skel`, or in `SKEL_HOME`, and doesn't touch a stock
`codex` or its sessions. To remove Skel, delete the executable, and `~/.skel` too if you want all of that
gone.

To install from an archive that you [packed](#package) yourself, check it and copy the executable to a folder
on your `PATH`. These commands expect only one archive in `dist`:

```sh
cd dist
shasum -a 256 -c skel-*.tar.gz.sha256
tar -xzf skel-*.tar.gz
mkdir -p ~/.local/bin
install -m 755 skel-*/skel ~/.local/bin/skel
```

## Install a release

This installs `skel` for the terminal. The [desktop app](desktop.md#install) is a download of its own.

Download the archive for your system and `SHA256SUMS` from the
[releases](https://github.com/ngocdha/Skel/releases) into an empty folder, then run:

```sh
sha256sum -c --ignore-missing SHA256SUMS        # Linux
shasum -a 256 -c --ignore-missing SHA256SUMS    # macOS
tar -xzf skel-*.tar.gz
mkdir -p ~/.local/bin
install -m 755 skel-*/skel ~/.local/bin/skel
```

- **macOS** blocks a program that a browser downloaded if no known developer signed it. Allow this one with
  `xattr -d com.apple.quarantine ~/.local/bin/skel`. Downloads made with `curl` or `gh` aren't blocked.
- **Linux** needs bubblewrap, with unprivileged user namespaces allowed. The binary is static and
  needs no library of the system.
- `gh attestation verify skel-*.tar.gz --repo ngocdha/Skel` shows that this repository's release workflow made
  the archive.

## Supported targets

| Target | Status |
| --- | --- |
| `aarch64-apple-darwin` | Built and tested on an M4 Mac, including live repairs, and by [CI](testing.md#macos-ci) |
| `x86_64-unknown-linux-gnu` | Built and tested by [CI](testing.md#linux-ci) on Ubuntu 24.04 with glibc, dynamically linked |
| `x86_64-unknown-linux-musl` | The static binary for releases. Only the [release workflow](#publish-a-release) builds it. It passed the fixtures and Skel's release tests on 31 December 2026, and started in bare Debian, Ubuntu 18.04 and Alpine |
| `aarch64-unknown-linux-gnu` | The suite [passed once](phase-4.md#phase-4-qualification) in an Ubuntu 24.04 container. No CI and no run with a real model |
| Windows | Not built or tested |

The commands build for the machine they run on. `CARGO_BUILD_TARGET` selects another target, but that alone
doesn't produce the static Linux binary, which also needs the musl tools and an OpenSSL built by [this
script](../../.github/scripts/install-musl-openssl.sh). The [release
workflow](../../.github/workflows/release.yml) shows the steps. Some fixtures load a small library into `skel`
to watch its connections or to make a write fail. That doesn't work with a static program, so they skip those
cases there. CI runs them on the ordinary build.

## Schemas

`write_skel_schemas.py` runs stock Codex's generators for three sets of schemas and lists what changed:

- [config.schema.json](../../codex-rs/core/config.schema.json), for `config.toml`
- the [hook schemas](../../codex-rs/hooks/schema)
- the [protocol schemas](../../codex-rs/app-server-protocol/schema), including the two compressed exports
  under `precomputed`

With `--check` it exits with 1 if anything changed, which is what CI runs. It overwrites the files either way,
so review them with `git diff` and discard them with `git checkout`. The TypeScript files aren't formatted
with Prettier.

## Lints

`clippy_skel.py` runs Clippy on the crates that Skel changes. It exits with 1 for a finding on a line that
Skel wrote, according to `git blame`. Findings in stock Codex code are only counted, because that code stays
close to upstream so that fixes are easy to port. `--all` prints them too. `just clippy` stops at the first
crate with such a finding, so it never reaches Skel's.

The script needs the full Git history and checks only the code for the system it runs on. CI doesn't run it.

## Package

`package_skel.py` builds the release binary and writes two files to `dist/`:

```text
skel-VERSION-COMMIT-TARGET.tar.gz
skel-VERSION-COMMIT-TARGET.tar.gz.sha256
```

The archive holds `skel`, [LICENSE](../../LICENSE), [LICENSE-MIT](../../LICENSE-MIT),
[NOTICE](../../NOTICE), the README and two files about third-party crates. `THIRD-PARTY.tsv` lists every crate
from outside this repository that the build uses, with its version, license and repository, as Cargo reports
them. `THIRD-PARTY-LICENSES.txt` has the license texts that come with them. A crate that comes without a text
is used under the Apache License if it allows that. Otherwise its text has to be in
[license_texts](../../scripts/license_texts), or the script packs nothing.

- `COMMIT` ends in `-dirty` if tracked files have uncommitted changes.
- The same commit and binary always give the same archive, byte for byte, except for a `.dmg`. The binary
  isn't signed.
- `--binary PATH` packs an existing build instead of making one. It has to be a build of the same commit, but
  the script checks only the version. CI uses this to pack the binary it has just tested.
- `--desktop` packs the [desktop window](desktop.md#install) with Skel, as
  `skel-desktop-VERSION-COMMIT-TARGET.tar.gz`, or for macOS as a `.dmg` with the app. The window's own crates
  are in `THIRD-PARTY-DESKTOP.tsv` and `THIRD-PARTY-LICENSES-DESKTOP.txt`.

## Record the README's pictures

When a change shows in the [README's pictures](images), record them again:

```sh
(cd codex-rs && cargo build --locked --profile dev-small -p skel)
(cd desktop && cargo build --locked)
uv run --no-project --with pillow --with matplotlib scripts/record_readme.py \
    --binary codex-rs/target/dev-small/skel --window desktop/target/debug/skel-desktop
```

[The script](../../scripts/record_readme.py) does one short task in the terminal interface and in the desktop
window, dark and light, with a stand-in for the model. It replaces the four pictures only once all of them are
made. Look at them before you commit. On Linux it needs `kwin_wayland` and `dbus-run-session`.

## Publish a release

The [release workflow](../../.github/workflows/release.yml) starts when a tag `v*` is pushed. It builds the
binary for Linux x86-64 and macOS arm64, packs both and runs the fixtures against them. On Linux it also runs
Skel's release tests and starts the binary in three bare containers, where it also follows the [leaderboard's
manifest](leaderboard/README.md). Then it packs that `skel` with the desktop window for both systems, and
tests the window. If everything passes, it publishes the four downloads, their `SHA256SUMS`, the [build
reports](#build-report) and a signed record that this workflow published them. A version with a hyphen, such
as `0.2.0-alpha.1`, becomes a prerelease.

1. Set the version under `[workspace.package]` in [Cargo.toml](../../codex-rs/Cargo.toml) and under
   `[package]` in [the window's](../../desktop/Cargo.toml). `skel --version` prints the first. Then update
   both lock files and commit:

   ```sh
   (cd codex-rs && cargo update --workspace)
   (cd desktop && cargo update --workspace)
   ```

2. Rehearse the release. This builds and tests the same files and publishes nothing. If every job passes, the
   files are attached to the run as `release`:

   ```sh
   gh workflow run release.yml --repo ngocdha/Skel --ref my-branch
   ```

3. Tag the commit on `main` with `v` and the version, and push the tag. If the tag and the two versions
   differ, the workflow stops before it builds. It doesn't check that the commit is on `main`.

## Build report

`report_skel_build.py` measures what a build costs and prints a Markdown table. Use any of:

```sh
python3 scripts/report_skel_build.py
python3 scripts/report_skel_build.py --build
python3 scripts/report_skel_build.py --rebuild --binary codex-rs/target/release/skel
```

- Without options it compares the packages that Skel uses on this system with
  [skel-members.tsv](skel-members.tsv) and lists every difference. After an intended change, update that file
  with `python3 scripts/agent_dependency_graph.py --members skel > docs/skel/skel-members.tsv`.
- `--build` times the release build, and says whether a release binary was there already. `--rebuild` times it
  again after touching `skel/cli/src/main.rs`.
- `--binary` adds the size of the binary, how long `skel --version` takes, the time from launch to the first
  model request, and the resident memory two seconds into waiting for the model. Times and memory are medians
  of five runs against a local stand-in. `--archive` adds the size of an archive.
- With both `--binary` and `--archive`, as in the release workflow, the build is one to release: the script
  fails if its binary or its memory is over the limit in `LIMITS`, at the top of the script. Times have no
  limit.
- `--out FILE` saves the numbers as JSON, adding to the file if it exists.

The [Linux workflow](testing.md#linux-ci) puts the report in each run's summary. On pull requests it measures
the suite's unoptimized build. The release workflow measures both release binaries and attaches the numbers as
`skel-TARGET-build-report`, without the rebuild on macOS.

## Audit dependencies and security fixes

You can run all of this yourself, without this repository's CI.

- **What is in the build.** Read `THIRD-PARTY.tsv` in an archive, or run these in a checkout. The second shows
  why a crate is there:

  ```sh
  (cd codex-rs && cargo tree --locked -p skel -e normal,build)
  (cd codex-rs && cargo tree --locked -p skel -i CRATE)
  ```

  [Cargo.lock](../../codex-rs/Cargo.lock) pins every version and checksum, and every command here passes
  `--locked`.
- **What must stay out.** `python3 scripts/check_skel_graph.py` fails if the build reaches the desktop
  window's crates, WezTerm's, or any package outside `codex-rs` and `skel` that isn't in the lock file.
- **What has changed.** `python3 scripts/report_skel_build.py` compares the packages with the recorded list,
  as described [above](#build-report).
- **Licenses.** `python3 scripts/check_licenses.py` fails if a crate of Skel or of the desktop window has no
  license, or one that [deny.toml](../../codex-rs/deny.toml) doesn't allow. It needs
  [cargo-deny](https://github.com/EmbarkStudios/cargo-deny), and CI runs it. Before you add a license to the
  list, check which crate brings it. Prefer an exception for that crate, and add no copyleft license. The
  check sees only crates.
- **Known vulnerabilities.** With cargo-deny installed, `(cd codex-rs && cargo deny check advisories)` checks
  the lock file against the RustSec database. [deny.toml](../../codex-rs/deny.toml) lists each accepted
  advisory with its reason. The list came from stock Codex and still names crates that Skel has deleted. CI
  runs the check [once a week](../../.github/workflows/advisories.yml) and blocks nothing with it, since a new
  advisory would stop unrelated changes.
- **Fixes from upstream.** Skel takes security fixes from OpenAI Codex one at a time. [Upstream
  Codex](upstream.md) explains how to find one and bring it over.
