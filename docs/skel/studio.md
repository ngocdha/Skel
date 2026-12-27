# Use Unsloth Studio

Part of [Skel's guide](README.md).

Open Studio and load a local GGUF model. Start with
[Qwen3.5-4B](https://huggingface.co/unsloth/Qwen3.5-4B-GGUF)
at `Q4_K_M` with one slot and a 16,384-token context. In **Settings → API Access**,
create a dedicated Studio inference key. Studio manages the model and
[serves the Responses API](https://github.com/unslothai/unsloth/discussions/5285).
Leave Studio running. A separate server and the stock Codex launcher are
unnecessary.

Copy the [example profile](studio.config.toml) once from the repository root.
Match the model ID and port to the values Studio displays. Keep the key out of TOML and shell startup files.
Skel unsets every provider key it knows, and each one that a profile names, once a
command's shell has started, but a command that may read a startup file can still
print the key from it.

```sh
mkdir -p -m 700 "${SKEL_HOME:-$HOME/.skel}"
cp -n docs/skel/studio.config.toml "${SKEL_HOME:-$HOME/.skel}/studio.config.toml"
```

Run the read-only test from the repository root. It prompts for the Studio
key without echoing it, or reads `UNSLOTH_STUDIO_AUTH_TOKEN` if already set.

```sh
python3 scripts/smoke_studio.py
```

Use `--binary PATH` to select another thin build. The test creates a random
value in a temporary file and asks the model to read it with `exec_command`.
It requires a successful command, the value in the answer and a completed
turn. It does not submit project files or switch to stock Codex.

The host keeps the key that `env_key` names out of shell tool environments. A missing key stops startup.
If Studio returns HTTP 401, check the key and the selected Studio instance.
The verifier tests this profile with a simulated endpoint and synthetic key.
Qwen3.5-4B has passed on llama.cpp but has not yet run through Studio. The
[live Studio results](baseline/nanbeige.md#results) used Nanbeige and cover
the read, repair and restart checks, including a stock timeout and retry.

## Read test on Linux

On 16 December 2026, Qwen4-35B-A3B passed the read-only test above through
Studio on native x86-64 Linux. In a separate interactive session, it used
shell commands to answer two questions about this repository. The main points
of both answers matched the files.

| Item | Value |
| --- | --- |
| Machine | CachyOS, Linux 7.3.9-1-cachyos, Ryzen 9 9950X3D2, 30 GiB of memory, Radeon RX 7900 XTX with 24 GB |
| Skel | `dev-small` build made after `b7675d4add`, the last Rust change, SHA-256 `b947e1ee3676de783606063ade7a35692e54b156114415f775f97dc3ab5112c5` |
| Server | Unsloth 2026.12.9 with its ROCm build of llama.cpp, `b13171-cf15641df` |
| Model | [Qwen4-35B-A3B at UD-IQ3_XXS](https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/tree/3260a77d6f04ad2a5b227b1915b6a1d148140fad/UD-IQ3_XXS), 28,735,222,048 bytes in two files, plus a 15,360,344,256-byte engram file |
| Studio settings | 96,000-token context shared by four slots, reasoning on |
| Profile | The [example](studio.config.toml) with this model's ID, a 65,536-token window and compaction at 49,152 |

The SHA-256 of each model file matched its download ID. All 42 layers ran on
the GPU, using about 21 of its 24 GB, and the engram file stayed in system
memory. Skel warned that it had no metadata for the model and used its
fallback settings.

This covers reading only. Repair, resume, compaction and the
[pinned device trial](device-qwen.md#reproduce) have not run with this model
or through Studio on Linux. No JSONL record was saved.
