# Where Skel stands

Part of [Skel Documentation](README.md) · Next: [Architecture and Model Harness](architecture.md)

Skel is a development preview. This page says what has been tested with real models, on
which systems, and what hasn't. The [plan](../skel-plan.md) says what comes next: an entry for the Harness
Leaderboard.

## Tested with real models

| Model | System | What was done |
| --- | --- | --- |
| [Qwen3.5-4B](device-qwen.md) on llama.cpp | macOS | Reading, a repair and a resume over both APIs, in 20 of 20 trials on 15 December 2026 and again in nine the next day |
| [Nanbeige4.3-3B](device-nanbeige.md) on llama.cpp | macOS | The same trial with a short prompt. It failed with the longer default prompt of that time |
| Qwen3-4B on llama.cpp | Linux | A one-line repair on 31 December 2026: three of three tries over Chat Completions, with its thinking sent back, and two of three over Responses. No resume, and no record of the runs was kept |
| Nanbeige4.3-3B on [Unsloth Studio](studio.md) | macOS | A [repair and a resume](baseline/nanbeige.md) |
| Qwen4-35B-A3B on [Unsloth Studio](studio.md#read-test-on-linux) | Linux | Reading only, once |
| [DeepSeek V4.1 Flash](deepseek-verification.md), over its Responses API | macOS, Linux | Repairs and resumes on macOS. On Linux, a larger task with three bugs, twice, and 36 runs with a long context |
| DeepSeek V4.1 Flash through OpenRouter, over [Chat Completions](routes.md#chat-completions) | Linux | One small repair, then a resume that read a picture, on 1 January 2027 |
| Claude Haiku 5.5 through [Claude Code](claude-code.md) | macOS | Two repairs, before that connection was rebuilt on 25 December 2026 |
| Claude Sonnet 5.6 through Claude Code | Linux | One repair and resume since then |
| Gemini Hydrogen through [Antigravity](antigravity.md) | Linux | One repair and resume, on 2 January 2027 |
| `gpt-5.6-luna` with a [ChatGPT plan](chatgpt.md) | macOS | [One suite](phase-4.md#phase-4-qualification) with two repairs, a resume, a denial and an interruption. That subscription has ended |

These were small tasks, mostly a one-line fix, and many ran before Skel had its present prompt and tools. No
run wrote anywhere its permissions didn't allow. Nanbeige sometimes edited files when it was asked only to
read them, in 3 of 15 control runs. Use [`--read-only`](exec.md#read-only) when nothing should change.

The Claude, ChatGPT and Antigravity connections are experiments. Skel is tuned and measured on one hosted model, DeepSeek
V4.1 Flash, and doesn't claim the same results for others.

## Not tested

- Ollama, LM Studio and vLLM, and any hosted model but DeepSeek V4.1 Flash over Chat Completions.
- Windows, and ARM Linux with a real model. The offline suite passed there once, in a container.
- The desktop window on X11 or with a screen reader.
- [Skills](skills.md) with a real model. Nobody has [measured](testing.md#do-skills-help) whether they help.
- How Skel compares with other agents. No benchmark has been run, so nothing here says that it is faster or
  cheaper.

## Tested without a model

An [offline suite](testing.md) runs Skel against scripted stand-ins for each provider, on Linux and macOS, for
changes to its code. It covers approvals and the sandbox, damaged and interrupted answers, crashes, resuming,
background sessions and SSH.

On macOS, [network checks](device-nanbeige.md#device-network-checks) with a local model found no connection to
anywhere else, also through an outage and a resume. In the strict check, a forbidden connection would have
stopped Skel. During real repairs its connections were only sampled every 250 milliseconds, which can miss a
short one. Nobody has done this on Linux.
