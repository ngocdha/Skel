# Skel changelog

## Unreleased

- Updated the Skel Cargo toolchain to Rust 1.100.1.

- Renamed the preview CLI and Cargo package to `skel`. The default home is
  `~/.skel`. See the [guide](docs/skel/README.md) to reuse an earlier home.

- Added native Chat Completions for hosted and device profiles. Responses
  remains the default.
- Added [resume checks](docs/skel/README.md#resume-safely) for the saved
  destination and tool policy. Older threads require explicit confirmation.
- Updated contributor guidance and issue reporting for Skel.

## [v0.1.0-alpha.1](https://github.com/ngocdha/Skel/tree/v0.1.0-alpha.1)

- Added the thin `local-agent` CLI with Responses support, direct tools and session resume.
- Added scripted checks and a [live comparison](docs/skel/baseline/nanbeige.md)
  against stock Codex using Unsloth Studio.

See the [upstream changelog](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/CHANGELOG.md)
for the inherited Codex baseline.
