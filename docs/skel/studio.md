# Use Unsloth Studio

Part of [Skel Documentation](README.md) · Next: [Model Providers](routes.md)

[Unsloth Studio](https://github.com/unslothai/unsloth/discussions/5285) runs a model on your own machine and
offers it through the Responses API. You need neither another server nor Studio's launcher for Codex. Skel
itself sends your code only to Studio, on this machine, and requests cost nothing.

## Set it up

1. In Studio, load a GGUF model. [Qwen3.5-4B](https://huggingface.co/unsloth/Qwen3.5-4B-GGUF) at `Q4_K_M`,
   with one slot and a context of 16,384 tokens, is a good start. It has passed Skel's tests on llama.cpp, but
   nobody has tried it through Studio.
2. Under **Settings → API Access**, create an API key for Skel. Leave Studio running.
3. From the root of Skel's repository, copy the [example profile](studio.config.toml):

   ```sh
   mkdir -p -m 700 "${SKEL_HOME:-$HOME/.skel}"
   cp -n docs/skel/studio.config.toml "${SKEL_HOME:-$HOME/.skel}/studio.config.toml"
   ```

   In the copy, set `model`, `model_context_window` and the port in `base_url` to what Studio shows.
4. Put the key into the variable `UNSLOTH_STUDIO_AUTH_TOKEN`, in your terminal or in [`.env` in the Skel
   home](routes.md#api-keys). Keep it out of the profile and of files such as `~/.bashrc`, which a command may
   read. Skel doesn't start without the key.
5. In your project's folder, run `skel --profile studio`.

With this profile, commands can't change files unless you approve it. To let Skel edit your project, set
`sandbox_mode = "workspace-write"`. The profile also compacts early, at 12,288 tokens, and keeps tool output
short, because the context is small. Skel waits up to 20 minutes for Studio and doesn't retry a request that
failed.

If Studio answers with 401, check the key, and that the port belongs to the Studio that you mean.

## Test the setup

From the root of the repository:

```sh
python3 scripts/smoke_studio.py
```

The script asks for the key if the variable isn't set, and doesn't show it. It asks the model to read a random
value from a temporary file, and passes only if the command worked, the answer contains the value and the turn
completed. It sends nothing from your project.

It uses the debug build in `codex-rs/target/debug`. For an installed Skel, add `--binary ~/.cargo/bin/skel`.

## What has been tested

- On macOS, Nanbeige4.3-3B read a file, repaired a bug and resumed through Studio on 13 December 2026. The
  [record](baseline/nanbeige.md#results) has the times.
- On Linux, one model has read files, as described below. Repairs, resuming and compacting haven't been tried
  there.
- Skel's offline tests use this profile with a stand-in for Studio and a made-up key.

### Read test on Linux

On 16 December 2026, Qwen4-35B-A3B passed the test above on x86-64 Linux. In a separate session it used shell
commands to answer two questions about this repository, and the main points of both answers were right. No
record of the runs was kept.

| Item | Value |
| --- | --- |
| Machine | CachyOS, Linux 7.3.9, Ryzen 9 9950X3D2, 30 GiB of memory, Radeon RX 7900 XTX with 24 GB |
| Skel | `dev-small` build made after `b7675d4add`, SHA-256 `b947e1ee3676de783606063ade7a35692e54b156114415f775f97dc3ab5112c5` |
| Server | Unsloth 2026.12.9 with its ROCm build of llama.cpp, `b13171-cf15641df` |
| Model | [Qwen4-35B-A3B at UD-IQ3_XXS](https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/tree/3260a77d6f04ad2a5b227b1915b6a1d148140fad/UD-IQ3_XXS), 28.7 GB in two files, plus a 15.4 GB engram file. Checksums matched |
| Studio | 96,000 tokens of context shared by four slots, reasoning on. All 42 layers on the GPU, using about 21 of its 24 GB, with the engram file in system memory |
| Profile | The example with this model's ID, a window of 65,536 tokens and compacting at 49,152 |
