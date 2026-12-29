set working-directory := "codex-rs"
set positional-arguments
export CODEX_REPO_ROOT := justfile_directory()
export JUST_SHELL := justfile_directory() / "scripts/just-shell.py"
set shell := ["python3", "-c", 'import os, runpy; runpy.run_path(os.environ["JUST_SHELL"], run_name="__main__")']
set windows-shell := ["python", "-c", 'import os, runpy; runpy.run_path(os.environ["JUST_SHELL"], run_name="__main__")']

rust_min_stack := "8388608" # 8 MiB
python := if os_family() == "windows" { "python" } else { "python3" }

# Display help
help:
    just -l

# Build the development binary at codex-rs/target/debug/skel.
build *args:
    cargo build --locked -p skel {args}

# Build the release binary at codex-rs/target/release/skel.
release *args:
    cargo build --locked --release -p skel {args}

# Regenerate the config, hook and protocol schemas. Pass --check to only compare.
[no-cd]
schema *args:
    {{ python }} {{ justfile_directory() }}/scripts/write_skel_schemas.py {args}

# Build the release binary and pack it with its licenses into dist/.
[no-cd]
package *args:
    {{ python }} {{ justfile_directory() }}/scripts/package_skel.py {args}

# Build the release binary and copy it to Cargo's bin directory.
install *args:
    cargo install --locked --path ../skel/cli {args}

# Run the CLI version of the file-search crate.
file-search *args:
    cargo run --bin codex-file-search -- {args}

# Format the justfile, Rust and Python scripts.
fmt:
    @{{ python }} ../scripts/format.py

# Check formatting without modifying files.
fmt-check:
    @{{ python }} ../scripts/format.py --check

fix *args:
    cargo clippy --fix --tests --allow-dirty {args}

clippy *args:
    cargo clippy --tests {args}

# Run Clippy on the crates Skel changes and fail only on lines Skel wrote.
[no-cd]
clippy-skel *args:
    {{ python }} {{ justfile_directory() }}/scripts/clippy_skel.py {{ args }}

# Install the pinned toolchain and download the locked crates.
[unix]
fetch:
    rustup show active-toolchain
    cargo fetch --locked

[windows]
fetch:
    #!powershell.exe -File
    $pwsh = Get-Command pwsh.exe -ErrorAction SilentlyContinue
    if (-not $pwsh) {
        winget install --exact --id Microsoft.PowerShell --source winget --accept-package-agreements --accept-source-agreements
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    rustup show active-toolchain
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo fetch
    exit $LASTEXITCODE

# Run nextest with --no-fail-fast so all tests are run.
#
# Run `cargo install --locked cargo-nextest` if you don't have it installed.
# Prefer this for routine local runs. Workspace crate features are banned, so
# there should be no need to add `--all-features`.
[unix]
test *args:
    RUST_MIN_STACK={{ rust_min_stack }} NEXTEST_PROFILE=local cargo nextest run --no-fail-fast "$@"

[windows]
test *args:
    $env:RUST_MIN_STACK = "{{ rust_min_stack }}"; $env:NEXTEST_PROFILE = "local"; cargo nextest run --no-fail-fast @($args | Select-Object -Skip 1)

# Draw the states of the terminal interface on one page. Pass --watch to
# serve it and draw it again whenever a source file is saved.
[no-cd]
gallery *args:
    {{ python }} {{ justfile_directory() }}/scripts/tui_gallery.py {args}

# Run only the tests that cover Skel. Needs neither nextest nor a model.
[no-cd]
[unix]
test-skel *args:
    {{ python }} {{ justfile_directory() }}/scripts/test_skel.py "$@"

# Run explicit workspace benchmark targets.
bench *args:
    cargo bench --workspace --bench '*' {args}

# Run benchmark targets once to ensure they start successfully.
bench-smoke:
    just bench -- --test

# Regenerate the json schema for config.toml from the current config types.
write-config-schema:
    cargo run -p codex-config-schema --bin codex-write-config-schema

[no-cd]
write-hooks-schema:
    cargo run --manifest-path {{ justfile_directory() }}/codex-rs/Cargo.toml -p codex-hooks --bin write_hooks_schema_fixtures

# Run the prebuilt argument-comment Dylint checks across codex-rs. Needs dotslash.
[no-cd]
[unix]
argument-comment-lint *args:
    {{ justfile_directory() }}/tools/argument-comment-lint/run-prebuilt-linter.py "$@"

[no-cd]
argument-comment-lint-from-source *args:
    {{ python }} {{ justfile_directory() }}/tools/argument-comment-lint/run.py {args}
