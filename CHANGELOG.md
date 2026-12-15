# Skel changelog

## Unreleased

- Added `--cd DIR` and `-C DIR` to select the working directory. You can
  [resume from elsewhere](docs/skel/README.md#resume-safely) by specifying
  the thread's original directory.

- Ran every catalog model with direct tools. Skel no longer refuses models
  whose entry selects Code Mode. Verified on local fixtures, not yet live.

- Corrected what Skel tells models about its tools. Shell descriptions state
  that stdin is closed by default, escalation options appear only when they can
  be approved, and models without a patch tool are told to use the shell form.

- Sized `read` pages to fit the output limit so no lines are lost.

- Updated the Skel Cargo toolchain to Rust 1.100.1.

- Renamed the preview CLI and Cargo package to `skel`. The default home is
  `~/.skel`. See the [guide](docs/skel/README.md) to reuse an earlier home.

- Added native Chat Completions for hosted and device profiles. Responses
  remains the default.
- Added [resume checks](docs/skel/README.md#resume-safely) for the saved
  destination and tool policy. Older threads require explicit confirmation.
- Added a [tool journal](docs/skel/README.md#after-an-interrupted-command)
  for persistent Skel threads. Resume stops when a tool outcome is uncertain.
- Preserved the latest journaled tool group through [local compaction](docs/skel/README.md#when-the-context-fills).
  Device Responses and both Chat routes allow one recovery attempt after context overflow.
- Added a [Claude Code Team profile](docs/skel/README.md#use-claude-code)
  with a pinned Haiku model, seat-bound resume and no automatic fallback.
- Bounded Skel Responses retries and stopped resending rejected credentials
  after provider recovery. Added hosted Responses tests with loopback TLS.
- Combined leading device instructions for single-system-message templates.
  Verified [local repairs on both wires](docs/skel/device-nanbeige.md) with
  Nanbeige, including three repeats under build pressure. Traced a failed
  write-enabled inspection to the model repairing a test it was not asked to fix.
- Requested token usage on device Chat so compaction starts before a small
  window fills. Added fixtures for the compaction loop and for writes that
  workspace-write must refuse, and an inspection control to the live harness.
- Updated contributor guidance and issue reporting for Skel.

## [v0.1.0-alpha.1](https://github.com/ngocdha/Skel/tree/v0.1.0-alpha.1)

- Added the thin `local-agent` CLI with Responses support, direct tools and session resume.
- Added scripted checks and a [live comparison](docs/skel/baseline/nanbeige.md)
  against stock Codex using Unsloth Studio.

See the [upstream changelog](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/CHANGELOG.md)
for the inherited Codex baseline.
