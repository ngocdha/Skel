# Live Studio comparison, 13 December 2026

This is a record. It is not kept up to date: see [Unsloth Studio](../studio.md) for how it is now.

This run used Unsloth Studio Desktop 0.1.934-beta with the 2026.12.8
Unsloth package on an Apple M4 with 16 GiB unified memory. The comparison
uses the [frozen source build](README.md) of stock Codex and the thin host
with Studio authentication. The installed Codex application and its home
were outside the experiment.

## Model and transport

- [Nanbeige4.3-3B-Q8_0.gguf](https://huggingface.co/Nanbeige/Nanbeige4.3-3B-GGUF/blob/fe50591c889c2beeb957f0bc39a9bec23783846f/Nanbeige4.3-3B-Q8_0.gguf)
  occupied 4,434,786,912 bytes. The SHA-256 matched the cached download ID.
- Studio reported Q8_0 and a 16,384-token context. Its listing also reported
  `max_context_length = 8192`. Runtime initialization confirmed one slot
  with `n_ctx_slot = 16384`. These short tasks do not measure the maximum
  usable context. Studio warned at load time that its estimate exceeded the
  available memory budget.
- Both clients used Studio's `http://127.0.0.1:8888/v1/responses` with HTTP
  streaming, a local bearer key in `UNSLOTH_STUDIO_AUTH_TOKEN` and the
  direct tools `exec_command` and `write_stdin`. No hosted provider was selected.

| Artifact | SHA-256 |
| --- | --- |
| GGUF | `ce7e36fe9782fbe45d960d3dcca0fce46026b7cffdc7c209ddb8b10b75aad097` |
| Thin CLI | `c080920f5dabef1e7a3ca8fbb9a692744fbbce7ea4fe8bf41436143c8cbfb61a` |
| Stock Codex | `8b254270fd5d2afb04209c5b6079c973841bc8f0ab7d9aeefc77e366be05bdba` |

## Checks

Each client ran in a fresh temporary home with its own copy of the
[verification repository](../../../scripts/verify_skel.py). The two
clients received matching profiles and prompts. The [Studio profile](../studio.config.toml),
which named Nanbeige at the time, used unattended approvals (`never`), disabled analytics and web search,
excluded the Studio token from shell environments and applied the same
[headless tool settings](../../../scripts/probe_agent_profile.py) to each
client. The client instruction prompts were left at their defaults.

1. Read a temporary file in a read-only session. Require a successful shell
   command and an answer containing the random 24-character hex value.
2. In a separate workspace-write session, fix the failing increment test
   and remember a random label. Require the exact change from `n - 1` to
   `n + 1`, preserving the dirty notes file and all other worktree bytes.
   The independent verifier checks the initial assertion failure and runs
   `python3 -B test_counter.py` again after checking the final files.
3. Start a fresh process on the same thread. Require the remembered label,
   zero additional commands or patches, identical files and a passing test.

## Results

| Check | Thin CLI | Frozen stock Codex |
| --- | --- | --- |
| Random file read | Passed in 122.16 s | Passed in 45.17 s |
| Repair and independent test | Passed in 247.73 s | Timed out at 300 s, then passed in 145.47 s |
| Fresh-process resume | Passed in 27.77 s | Passed in 17.22 s after the successful retry |

The [sanitized event record](nanbeige.jsonl) includes the first timeout and
the matching profile hashes. Each time covers one CLI invocation, excluding
model download, load and external verification. The first stock repair was
still generating when the harness stopped it. The retry used a fresh checkout,
a new random label and a 900-second per-turn limit. Other settings stayed
the same. Both successful resumes recalled the label and left the repair intact.

The thin repair emitted six successful shell command completions and one
completed patch. The stock retry emitted two successful shell command
completions and no separate file-change event. The verifier established
the same final bytes and test outcome for both. It did not establish the
same editing mechanism. These are single sequential trials with different
tool counts, cache reuse and a retry. They support functional compatibility
on this fixture only. They cannot establish a speed ranking or reliability.
