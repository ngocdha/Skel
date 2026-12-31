# Build, test, package and install

Cargo is Skel's release path. Each command below runs from a fresh checkout
with the prerequisites listed here and nothing else. Stock Codex's Bazel
files, npm workspace, SDKs and release scripts were removed on 24 December
2026. The last commit with them is
[`bdd6510c89`](https://github.com/ngocdha/Skel/tree/bdd6510c89).

| Task | Command, from the repository root | `just` |
| --- | --- | --- |
| Build for development | `(cd codex-rs && cargo build --locked -p skel)` | `just build` |
| Build for release | `(cd codex-rs && cargo build --locked --release -p skel)` | `just release` |
| Regenerate schemas | `python3 scripts/write_skel_schemas.py` | `just schema` |
| Run the suite | `python3 scripts/test_skel.py` | `just test-skel` |
| Lint Skel's own code | `python3 scripts/clippy_skel.py` | `just clippy-skel` |
| Package | `python3 scripts/package_skel.py` | `just package` |
| Install | `(cd skel && cargo install --locked --path cli)` | `just install` |

Run Cargo from inside `codex-rs`, which has the workspace, or from `skel`, as the subshells do.
That is where rustup finds the pinned toolchain and Cargo finds the
[workspace settings](../../codex-rs/.cargo/config.toml), to which `skel` has links. The scripts
do this themselves. Add `--offline` to any command once the crates are downloaded.
`just` is optional: every recipe runs the command beside it.

## Prerequisites

- **rustup.** The [toolchain file](../../codex-rs/rust-toolchain.toml) pins
  Rust 1.101.0, and rustup installs it on first use.
- **A C toolchain.** On macOS, the Xcode command line tools. On Debian or
  Ubuntu, the packages the [CI setup](../../.github/actions/setup-skel-linux/action.yml)
  installs: `build-essential clang cmake libssl-dev pkg-config`.
- **Git.**
- **For the suite and the scripts:** Python 3.11 or later, a POSIX shell and
  the OpenSSL command line tool.
  [Verify without a model](testing.md#verify-without-a-model) lists what each
  fixture uses.
- **To run Skel on Linux:** bubblewrap with unprivileged user namespaces
  allowed. CI also installs `ripgrep` and `zsh` for the suite.

## Supported targets

| Target | Status |
| --- | --- |
| `aarch64-apple-darwin` | Built and tested on an M4 Mac, including live repairs. |
| `x86_64-unknown-linux-gnu` | Built and tested by [CI](testing.md#linux-ci) on Ubuntu 24.04 with glibc, dynamically linked. |
| `aarch64-unknown-linux-gnu` | The suite [passed once](phase-4.md#phase-4-qualification) in an Ubuntu 24.04 container. No CI and no live trial. |
| `x86_64-unknown-linux-musl` | What a release has: static, built by the [release workflow](#publish-a-release) alone. |
| Windows | Not built or tested. |

Each command builds for the host, unless `CARGO_BUILD_TARGET` names another target. The release workflow
uses that for its static Linux binary, with an OpenSSL that a
[script](../../.github/scripts/install-musl-openssl.sh) of upstream's builds. No library
can be loaded into a static program, so the fixtures that watch connections or break a write that way are
skipped there. CI runs them on the ordinary build.

## Schemas

Skel keeps three generated schema sets, and stock Codex's own generators
write them:

- [config.schema.json](../../codex-rs/core/config.schema.json) for `config.toml`;
- the [hook schemas](../../codex-rs/hooks/schema);
- the [protocol schemas](../../codex-rs/app-server-protocol/schema), including
  the two compressed exports under `precomputed`.

`write_skel_schemas.py` runs all three and lists what changed. With `--check`
it exits 1 if anything did, which is what CI runs. It writes over the
checked-in files either way, so use `git diff` to review and `git checkout`
to discard. The TypeScript files are written without Prettier. The upstream
recipes `just write-config-schema` and `write-hooks-schema` still exist.
`write-app-server-schema` went with the Python SDK it regenerated.

## Lints

`clippy_skel.py` runs Clippy on the crates Skel changes and exits 1 for a
finding on a line that Skel wrote, by `git blame`. Stock Codex code has
findings of its own, which are only counted: it stays close to upstream so that
fixes are easy to port. `--all` prints them too. `just clippy` stops at the
first crate with such a finding and never reaches Skel's.

The script needs the history back to the fork, and checks the code for the
system it runs on. CI does not run it.

## Package

`package_skel.py` builds the release binary and writes two files to `dist/`:

```text
skel-VERSION-COMMIT-TARGET.tar.gz
skel-VERSION-COMMIT-TARGET.tar.gz.sha256
```

The archive holds `skel`, [LICENSE](../../LICENSE),
[LICENSE-MITNC](../../LICENSE-MITNC), [NOTICE](../../NOTICE), the README,
`THIRD-PARTY.tsv` and `THIRD-PARTY-LICENSES.txt`. The table names every crate from
outside this repository that the build uses, with its version, license and repository, as
Cargo reports them. The other file has the license texts that come with those crates.
A crate that comes without one is used under the Apache License if it may be, and otherwise needs
its text in [license_texts](../../scripts/license_texts), or nothing is packed. A package of the
window lacks the texts of some of its crates.

- The binary is packed as Cargo linked it, neither stripped nor signed, so
  its SHA-256 is the one the qualification records cite.
- The same commit and binary always give the same archive bytes.
- `COMMIT` ends in `-dirty` when tracked files have uncommitted changes.
- `--binary PATH` packs an existing build of the same commit and skips the
  build. CI uses it to pack the binary it has just tested.
- `--desktop` packs the [desktop window](desktop.md#install) too, on macOS as an app. A release does
  not hold it.

## Record the README's pictures

When a change shows in the [README's pictures](images), record them again:

```sh
(cd codex-rs && cargo build --locked --profile dev-small -p skel)
(cd desktop && cargo build --locked)
uv run --no-project --with pillow --with matplotlib scripts/record_readme.py \
    --binary codex-rs/target/dev-small/skel --window desktop/target/debug/skel-desktop
```

[The script](../../scripts/record_readme.py) does one short task in the terminal interface and in the
desktop window, dark and light, against a stand-in for the model. It replaces the four pictures only
once all are made. Matplotlib is there for its font alone. Look at the pictures before you commit them.

## Publish a release

The [release workflow](../../.github/workflows/release.yml) starts when a tag `v*` is pushed. It
builds the binary on Linux x86-64 and macOS arm64, packs both and runs the fixtures against them.
If all of it passes, it publishes the two archives, one `SHA256SUMS` for them, the
[build reports](#build-report) and a signed record that this workflow published the archives. A
version with a hyphen, such as `0.2.0-alpha.1`, becomes a prerelease.

1. Set the version under `[workspace.package]` in [Cargo.toml](../../codex-rs/Cargo.toml) and under
   `[package]` in [the window's](../../desktop/Cargo.toml). It is what `skel --version` prints. Then
   write it to both lock files, and commit:

   ```sh
   (cd codex-rs && cargo update --workspace)
   (cd desktop && cargo update --workspace)
   ```

2. Rehearse it. This builds and tests the same files, attaches them to the run as `release` and
   publishes nothing:

   ```sh
   gh workflow run release.yml --repo ngocdha/Skel --ref my-branch
   ```

3. Tag the commit on `main` with `v` and the version, and push the tag. If the tag and the version
   differ, the workflow stops before it builds.

## Install a release

Download the archive for your system and `SHA256SUMS` from the
[releases](https://github.com/ngocdha/Skel/releases) into an empty folder. Then check it, unpack it and
copy the binary to a folder on your path:

```sh
sha256sum -c --ignore-missing SHA256SUMS        # Linux
shasum -a 256 -c --ignore-missing SHA256SUMS    # macOS
tar -xzf skel-*.tar.gz
mkdir -p ~/.local/bin
install -m 755 skel-*/skel ~/.local/bin/skel
```

- **macOS** refuses a binary that a browser downloaded and no known developer signed. Allow this one
  with `xattr -d com.apple.quarantine ~/.local/bin/skel`. A download with `curl` or `gh` has no
  such mark.
- **Linux** needs bubblewrap at run time, with unprivileged user namespaces allowed.
  The binary is static and needs no library of the system.
- `gh attestation verify skel-*.tar.gz --repo ngocdha/Skel` shows that the archive came from this
  repository's release workflow.

## Install

`cargo install` builds with the release profile and copies `skel` to
`~/.cargo/bin`. Pass `--root DIR` to install under `DIR/bin` instead. To
install from an archive that you [packed](#package), check it and copy the binary anywhere on your
path:

```sh
shasum -a 256 -c skel-*.tar.gz.sha256
tar -xzf skel-*.tar.gz
install -m 755 skel-*/skel ~/.local/bin/skel
```

Skel is one executable with no companion files. It stores profiles and
sessions in `~/.skel`, or in `SKEL_HOME`. Installing does not touch a stock
`codex` or its sessions. To remove Skel, delete the binary, and `~/.skel` if
you also want the sessions gone.

The release link is heavy, because it optimizes the whole program at once for
size. On Linux x86-64 it needs about 9 GB of memory and gives a binary of about
103 MB, which keeps its function names. On a 16 GB machine, close
other builds first, or set `CARGO_PROFILE_RELEASE_LTO=false` for a trial
build that is not the qualified one.

## Build report

`report_skel_build.py` measures what a build costs and prints a Markdown
table. It fails on no number. Run it with any of:

```sh
python3 scripts/report_skel_build.py
python3 scripts/report_skel_build.py --build
python3 scripts/report_skel_build.py --rebuild --binary codex-rs/target/release/skel
```

- With no option it reports **graph drift**: the workspace packages and
  outside crates Skel reaches on this machine's target, and each line that
  differs from [skel-members.tsv](skel-members.tsv). After an intended
  change, rewrite that file with
  `python3 scripts/agent_dependency_graph.py --members skel > docs/skel/skel-members.tsv`.
- `--build` times the release build as the target folder stands, and says
  whether it was empty. `--rebuild` times it again after touching
  `skel/cli/src/main.rs`, which recompiles Skel and links.
- `--binary` adds the binary's size, the time `skel --version` takes, the
  time from launch to the first model request, and the resident memory two
  seconds into waiting on the model. The times and the memory are medians
  of five runs against a local stand-in on the device route. `--archive`
  adds an archive's size.
- `--out FILE` keeps the numbers as JSON and adds to a file that exists.

The [Linux workflow](testing.md#linux-ci) puts the report in each run's
summary. Runs on pull requests measure the suite's unoptimized build. The
release workflow measures both release binaries and attaches the numbers as
`skel-TARGET-build-report`. On macOS it leaves out the rebuild.

## Audit dependencies and security fixes

Nothing below needs this repository's CI or its maintainer.

- **What is in the build.** `THIRD-PARTY.tsv` in an archive, or from a
  checkout:

  ```sh
  (cd codex-rs && cargo tree --locked -p skel -e normal,build)
  (cd codex-rs && cargo tree --locked -p skel -i CRATE)
  ```

  The second form shows why a crate is there.
  [Cargo.lock](../../codex-rs/Cargo.lock) pins every version and checksum,
  and every command here passes `--locked`.
- **What must stay out.** `python3 scripts/check_skel_graph.py` fails if the build reaches the desktop
  window's crates, WezTerm's or any package outside `codex-rs` and `skel` that the lock file lacks.
- **Graph drift.** `python3 scripts/report_skel_build.py` compares the
  packages Skel reaches with the [recorded list](skel-members.tsv) and
  prints any difference. `python3 scripts/agent_dependency_graph.py skel`
  recounts them against the [recorded graph](dependency-graph.txt).
- **Licenses.** `python3 scripts/check_licenses.py` fails if a crate of Skel or of the desktop
  window has a license that [deny.toml](../../codex-rs/deny.toml) does not allow, or none. It
  needs [cargo-deny](https://github.com/EmbarkStudios/cargo-deny), and CI runs it. Before a license
  joins the list, look at which crate brings it: prefer an exception for that crate, and add no
  copyleft. It sees crates only.
- **Known advisories.** CI looks at these [once a week](../../.github/workflows/advisories.yml) and blocks
  nothing with it, as a new one would stop changes that have nothing to do with it. With cargo-deny installed, `(cd codex-rs && cargo deny check advisories)` checks the lock
  file against the RustSec database. [deny.toml](../../codex-rs/deny.toml)
  lists each accepted advisory with its reason. That list came from stock
  Codex and still names crates Skel has deleted.
- **Upstream fixes.** Skel takes only security fixes from OpenAI Codex, picked by hand.
  [Upstream Codex](upstream.md) says how to find one and bring it over.
