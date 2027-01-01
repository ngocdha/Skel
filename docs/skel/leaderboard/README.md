# Entry for the Harness Leaderboard

Part of [Skel's guide](../README.md). The [plan](../../skel-plan.md) says what is still missing.

The folder [skel](skel) is Skel's entry for the
[Harness Leaderboard](https://huggingface.co/spaces/harness-hub/harness-leaderboard): a manifest and a logo, to
be proposed there as `community/skel`. The board fills in the model, its context window, the effort and the
address of its own proxy, installs the release and runs one command for each task.

**It can't be proposed yet.** `COMMIT` in the address and `SHA256` stand for the release, which doesn't exist.
The board's checker also refuses the license.

How the entry runs Skel, and why:

- **Without Skel's sandbox and without approvals.** The task's container is the sandbox, and there is nobody to
  ask.
- **`rm -f` and `rm -rf` are allowed by a rule.** Without one, a run that can't ask refuses them. The rule covers
  only plain commands, also joined with `&&` or `;`. In a loop, with a redirection or with a variable they are
  still refused, and the model is told to find another way. A rule for all of `rm` doesn't work: Skel removes it
  from the file when it starts.
- **Servers stay** after the run, with `--background detached`, because the board looks at the result
  afterwards.
- **Prompt, tools and compaction are Skel's defaults.** Nothing is set for the board's tasks.

## Check it

```sh
python3 scripts/verify_skel_board.py --binary codex-rs/target/debug/skel
```

This follows the manifest against a stand-in for the board's proxy: a repair, a server left running and a full
context. On Linux with Docker, `--image IMAGE --archive FILE` does it in a bare container with the archive of a
release. The [release workflow](../release.md#publish-a-release) does so in three. It isn't the board's own
checker, and no real model takes part.

## Fill it in after a release

1. Put the archive's name into `install.release.url` and its SHA-256, from `SHA256SUMS`, into
   `install.release.sha256`.
2. Set `version`, and the same version in the links under `settings`.
3. Run the check again, then copy the folder into the board's repository.
