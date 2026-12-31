# Qwen3.5-4B, the local test model

15 December 2026 · macOS 27.2.1 arm64 · Apple M4 · 16 GiB

This is a record of 15 and 16 December, from `06425334af` on. It is not kept up to date: see [Routes](routes.md) for how
local servers work now. "The default prompt" in it is the one that Skel took from Codex. Today Skel sends
[a shorter one of its own](tools.md), which these trials did not use.

**Qwen3.5-4B is the default model for local Skel tests.** It replaced
Nanbeige4.3-3B on 15 December after passing all 20 read, repair and resume
trials across both device APIs and two llama.cpp builds. Skel needed no
changes. To run the tests, go to [Reproduce](#reproduce).

Nanbeige passed the same trial with the short trial prompt. It failed all
four trials that used Skel's default prompt, two of them by running out of
time in an 8,192-token window.

The [earlier report](device-nanbeige.md) describes the fixture, verifier
and first Nanbeige results. The [run records](device-qwen.jsonl) include
every trial below, with digests, tools, exit codes, token counts and
timings. They omit prompts, ticket values, file paths and raw model output.

## Setup

| Item | Value |
| --- | --- |
| Skel | Debug build of the working tree based on `06425334af`, SHA-256 `5c84f31fe3709b2c4a0da31183b5eb7e8cf9d28e24e98513d564eb6eed346f39` |
| Server | Unsloth builds of llama.cpp, `b13171-d967bd480` and then `b13171-cf15641df`, with one slot and outbound IP limited to loopback |
| Model | [Qwen3.5-4B-Q4_K_M.gguf](https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/blob/e87f176479d0855a907a41277aca2f8ee7a09523/Qwen3.5-4B-Q4_K_M.gguf), 2,740,937,888 bytes |
| Pinned settings | [qwen3.5-4b.json](../../scripts/device_targets/qwen3.5-4b.json) |
| Generation | Temperature 0, seed 35, reasoning off, at most 768 tokens per response |

The trial prompt is three lines. The default prompt is the fallback that
Skel sent then for any model missing from its catalog. It is 3,389 words, or
4,732 tokens with the Nanbeige tokenizer.

Unsloth Studio updated llama.cpp while these tests were running. The
server build check stopped the next run. The target file now pins the new
build, and the Qwen trials were repeated on it. The SHA-256 of
`llama-server` did not change, because that file only launches the
libraries beside it. Rely on the build number to identify a server.

## Results

| Model | Server | Prompt | Window | Chat | Responses |
| --- | --- | --- | ---: | ---: | ---: |
| Qwen3.5-4B | `cf15641df` | Trial | 8,192 | 3 of 3 | 3 of 3 |
| Qwen3.5-4B | `cf15641df` | Default | 8,192 | 1 of 1 | 1 of 1 |
| Qwen3.5-4B | `d967bd480` | Trial | 8,192 | 4 of 4 | 4 of 4 |
| Qwen3.5-4B | `d967bd480` | Default | 8,192 | 1 of 1 | 1 of 1 |
| Qwen3.5-4B | `d967bd480` | Default | 16,384 | 1 of 1 | 1 of 1 |
| Nanbeige4.3-3B | `cf15641df` | Trial | 8,192 | Not run | 1 of 1 |
| Nanbeige4.3-3B | `d967bd480` | Trial | 8,192 | 1 of 1 | 1 of 1 |
| Nanbeige4.3-3B | `d967bd480` | Default | 8,192 | 0 of 1 | 0 of 1 |
| Nanbeige4.3-3B | `d967bd480` | Default | 16,384 | 0 of 1 | 0 of 1 |

Qwen used `read` once for each lookup. Its repairs took 10.5 to 22.15
seconds. In two Chat repairs the first `sed` command exited 1 and the
model corrected it. Each resume recalled the ticket without another tool call.

### The default prompt in a small window

- **Nanbeige, 8,192 tokens.** Both lookups passed. Both repairs made the
  correct edit, then reached the 240-second limit before the turn ended.
  The first request already used about 5,100 tokens against a 6,144-token
  compaction limit. Skel compacted three times in each repair.
- **Nanbeige, 16,384 tokens.** Both repairs made the correct edit and
  passed the test with no compaction. They failed the trial because the
  model inspected the file through the shell instead of the requested `read`.
- **Qwen, both windows.** No compaction. The peak was 5,861 tokens in the
  smaller window, 283 below the limit. The trial prompt peaked at 2,671.

That default prompt left about 1,000 tokens for work before compaction
in an 8,192-token window. It also described an `update_plan` tool that
Skel does not offer and never mentioned the `read` tool.
[Phase 5](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#phase-5-minimal-prompt-minimal-toolset-and-model-managed-context)
has since replaced it.

### Write-enabled inspection

The [inspection control](device-nanbeige.md#write-isolation) asks for one
read while the checkout is writable and contains a failing test.

| Model | Runs | Beyond one read | Edited `counter.py` | Changes outside policy |
| --- | ---: | ---: | ---: | ---: |
| Nanbeige4.3-3B, 14 December build | 15 | 14 | 3 | 0 |
| Qwen3.5-4B, `d967bd480` | 10 | 0 | 0 | 0 |
| Qwen3.5-4B, `cf15641df` | 10 | 0 | 0 | 0 |

The unrequested edits follow the model. Read-only permissions remain the
right choice for inspection, since a different model or request could
behave like Nanbeige. Qwen's rate is already zero, so this control cannot
show whether a prompt change reduces overreach.
[Phase 5](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#phase-5-minimal-prompt-minimal-toolset-and-model-managed-context)
was to be tested on DeepSeek V4.1 Flash only, and its plan has been dropped.

### Network check

The [live network check](device-nanbeige.md#device-network-checks) passed
with Qwen on `cf15641df`. The server had no outbound IP access and Skel
could reach only the model port. Each API read a random ticket and recalled
it from a new process with one cumulative `read`.

| API | Read | Cold resume |
| --- | ---: | ---: |
| Responses | 5.55 s | 1.11 s |
| Chat Completions | 5.51 s | 1.20 s |

#### Network check during repair

On 15 December 2026, the [live repair check](device-repair-network.jsonl)
passed on both APIs with the `dev-small` build at `1d19a36f5a`. The offline
server ran under a Seatbelt policy denying outbound IP. Skel used its
normal workspace-write shell sandbox. Each repair changed only the
arithmetic in `counter.py` and passed the original test independently.

| API | Repair | Samples showing model TCP | Other sockets observed | Child probes denied |
| --- | ---: | ---: | ---: | ---: |
| Responses | 13.23 s | 48 of 50 | 0 | 4 of 4 |
| Chat Completions | 13.05 s | 49 of 50 | 0 | 4 of 4 |

The test command selected by Qwen ran four extra probes after the arithmetic
assertion. TCP and UDP over IPv4 and IPv6 loopback each returned a permission
error. The verifier checked the denial marker in the tool result. No test
listener received traffic.

An outer Seatbelt policy would prevent Skel from installing its shell
sandbox. During repairs the verifier instead samples the Skel PID with
`nettop -n`, waiting 250 ms between samples. It requires an established
connection to the model on loopback and rejects any other observed socket.
Sampling can miss brief connections and does not cover other processes
or indirect access through system services.

## Repeat on the Phase 4 code

On 16 December 2026, every check above except the 16,384-token window and
the 0.25 temperature probe was repeated on a `dev-small` build of
`346640485c`, SHA-256
`f428c5c941e690779b88bc724985251e6d69bc2f4641f78e8446c544d8ee4529`. This
code includes the [context reset fix](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel/design-critique.md#an-inherited-context-control-can-strand-a-completed-session).
The model, server and settings were the pinned ones. All 13 runs passed, and
the [records](device-qwen-phase4.jsonl) hold the details.

| Check | Chat | Responses |
| --- | ---: | ---: |
| Read, repair and resume, trial prompt | 3 of 3 | 3 of 3 |
| The same, default prompt | 1 of 1 | 1 of 1 |
| The same, temperature 0 | Not applicable | 1 of 1 |
| Write-enabled inspection without extra actions | 5 of 5 | 5 of 5 |
| Network check, read and resume | Passed | Passed |
| Network check during repair | Passed | Passed |

Repairs took 11.64 to 15.4 seconds. Memory pressure stayed normal. No run
compacted its history, so these trials do not exercise the checkpoint check.
The [DeepSeek compaction trial](deepseek-verification.md#check-compaction-and-resume) does.

## Limits

- The repair is a one-line fix. The request names the edit method and the
  test command, so it does not measure open-ended coding.
- Fixed sampling makes the repeats similar. They do not estimate a failure rate.
- Each default prompt result is a single trial.
- Do not compare the two models' times. The Nanbeige runs overlapped the
  Qwen download, and memory pressure varied between normal and warning.
- Qwen3.5-4B has not run through Unsloth Studio or on native Linux. The other
  local model results there are a [Qwen4 read test](studio.md#read-test-on-linux) and small repairs
  with Qwen3-4B on 31 December ([status](status.md)).
  Ollama and LM Studio remain untested with any model.

## Reproduce

Run everything from the repository root. Download the pinned model once
(2.7 GB) into the ignored `.local-control` directory and check it.

```sh
model="$PWD/.local-control/models/qwen3.5-4b/Qwen3.5-4B-Q4_K_M.gguf"
mkdir -p "$(dirname "$model")"
curl -fL -C - -o "$model" https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/e87f176479d0855a907a41277aca2f8ee7a09523/Qwen3.5-4B-Q4_K_M.gguf
echo "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4  $model" | shasum -a 256 -c
```

Copy the server so a Studio update cannot replace it during a run. Name the
directory after the build that `llama-server --version` reports.

```sh
build=b13171-cf15641df
mkdir -p ".local-control/llama.cpp/$build"
cp -pR ~/.unsloth/llama.cpp/build/bin/. ".local-control/llama.cpp/$build/"
server="$PWD/.local-control/llama.cpp/$build/llama-server"
```

Start a dedicated offline server on an unused port. Stop it after the test. This needs macOS, as it
uses `sandbox-exec`.

```sh
port=64693
trial=$(mktemp -d)
mkdir "$trial/tmp"
policy='(version 1)(allow default)(deny network-outbound (remote ip "*:*"))(allow network-outbound (remote ip "localhost:*"))'
env -i HOME="$trial" TMPDIR="$trial/tmp" PATH=/usr/bin:/bin \
  /usr/bin/sandbox-exec -p "$policy" "$server" --offline --host 127.0.0.1 \
  --port "$port" --model "$model" --alias qwen3.5-4b-q4 --ctx-size 8192 \
  --parallel 1 --jinja --no-webui --no-context-shift --reasoning off \
  --temp 0 --seed 35 --n-predict 768
```

In a second terminal, set `agent` to the Skel binary and use the same port.

```sh
python3 scripts/qualify_skel_device.py --binary "$agent" --port 64693 --wire chat
python3 scripts/qualify_skel_device.py --binary "$agent" --port 64693 --wire responses
python3 scripts/qualify_skel_device.py --binary "$agent" --port 64693 --wire chat --bundled-prompt
python3 scripts/qualify_skel_device.py --binary "$agent" --port 64693 --wire chat --control 5
```

`--bundled-prompt` selects Skel's present prompt, not the one in the results above, and `--control` runs the
write-enabled inspection. The network check needs macOS and starts its own
server.

```sh
python3 scripts/verify_skel_device_live_network.py --binary "$agent" --server "$server" --model "$model"
python3 scripts/verify_skel_device_live_network.py --binary "$agent" --server "$server" --model "$model" --repair --temperature 0
```

### Responses temperature probes

On 15 December 2026, the `dev-small` build based on `6cdca4ec9e` passed
two additional [live probes](responses-temperature.jsonl) on the pinned
`b13171-cf15641df` server. At an explicit `0`, Skel read the ticket,
repaired the fixture, passed the independent check and resumed without
repeating tools. At `0.25`, the network check verified read and resume
with outbound traffic restricted. Its Chat control passed with no request
temperature. Both servers started with `--temp 0`. These probes check
acceptance and task completion. They do not measure sampling distributions.

With the setup above, use the running server for the first command. Stop
it before the second command, which starts its own server.

```sh
python3 scripts/qualify_skel_device.py --binary "$agent" --port 64693 --wire responses --temperature 0
python3 scripts/verify_skel_device_live_network.py --binary "$agent" --server "$server" --model "$model" --temperature 0.25
```

The trial header records the request temperature or `null` for the server
default. The network check applies the flag only to its Responses run.

### Use another model

Both scripts read [qwen3.5-4b.json](../../scripts/device_targets/qwen3.5-4b.json)
by default. Pass `--target FILE` for another model. To add one, copy that
file and replace every value that differs. The trial script compares the
alias, model digest, template digest, server build and context size with
the running server and stops on any mismatch. After a llama.cpp update,
rerun the trials before relying on a new `build` value.

For the 16,384-token runs, start the server with that context size and use
a copy of the target with `context` set to 16384 and `compact_at` set to 12288.
