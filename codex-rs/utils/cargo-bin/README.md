# codex-utils-cargo-bin

Helpers that tests use to find programs and files. Only tests build this crate.

- `cargo_bin`: reads the `CARGO_BIN_EXE_*` environment variables that Cargo sets
  and accepts only an absolute path to a file that exists. Without a variable it
  looks beside the test executable.
- `find_resource!`: a path relative to the calling package's directory.
- `repo_root`: the root of the repository.
- `write_executable` and `copy_executable`: create a program that a test starts.
