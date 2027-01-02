# Context and checkpoints

Part of [Skel Documentation](README.md) · Next: [Extensions](extensions.md)

Every language model has a finite **context window**—the total amount of conversation, file contents, and command output it can see at once. When a session approaches that limit, Skel compacts older turns into a structured summary so work can continue seamlessly. By default:

- Skel compacts when the session reaches 90% of the window. With a local server, or one on your network, and a
  window under 40,960 tokens it does so [earlier](#change-when-skel-compacts).
- The model sees how full the context is, and from 85% of that point on it is asked to write [its own
  summary](#model-chosen-checkpoints).
- `/compact` compacts at once.

Nothing is lost from the session file, but the model no longer sees the original messages and results. You can
change these settings in a profile:

| Setting | What it changes |
| --- | --- |
| `model_context_window` | The size of the window, in tokens. Set it to what your server really has |
| `model_auto_compact_token_limit` | Compact earlier, at this number of tokens |
| `compact_prompt` | The instructions for the summary |
| `skel_checkpoint` under `[features]` | `false` turns off the reading and the model's own summaries |
| `skel_from_step` under `[features]` | `true` lets the model [keep earlier steps](#replace-from-a-named-step) |
| `stream_usage` for a provider | `false` if a Chat server [refuses to report token usage](#token-counts-on-chat-servers) |

## Change when Skel compacts

```mermaid
flowchart LR
    Work["Normal turn"] --> Meter["Context meter updated after each step"]
    Meter -->|"Below 85%"| Work
    Meter -->|"85% of threshold"| Cue["Model asked to call checkpoint(summary)"]
    Cue -->|"Model calls checkpoint"| Compacted["Summary replaces older history"]
    Cue -->|"Keeps working to 100% of threshold"| Auto["Automatic compaction"]
    Auto --> S1["1. Model writes summary"]
    S1 -->|"Still too large or invalid"| S2["2. Older tool results masked"]
    S2 -->|"Still too large"| S3["3. Longest recent results middle-cut"]
    S3 -->|"Still over 90%"| S4["4. Summary shortened (min 1 KiB)"]
    S1 -->|"Fits"| Compacted
    S2 -->|"Fits"| Compacted
    S3 -->|"Fits"| Compacted
    S4 -->|"Fits"| Compacted
    Compacted --> Work
```

The **compaction threshold** is the number of tokens at which Skel compacts. It is 90% of the window. On a
local server or one on your network whose window the profile states, it is also at least 4,096 tokens below
the window, or a quarter of the window if that is less, so that an answer still fits. A window of 8,192 tokens
gives 6,144, and one of 32,768 gives 28,672.

To compact earlier, set `model_auto_compact_token_limit`. A number above 90% of the window is lowered to that
without a message. Don't use `model_context_window` for this: it tells Skel that the model is smaller than it
is.

The threshold is this high because the model didn't forget more in a long context. In one test, DeepSeek V4.1
Flash gave back 84 of 84 planted facts at each of 60,000, 250,000 and 900,000 tokens. The repository doesn't
hold the results of that test.

## When the context fills

With OpenAI and an API key, OpenAI's own service compacts the conversation. If that request is too large, or
OpenAI says that a normal one is, the turn ends and Skel keeps the results. With every other provider, the
session's model writes the summary, and the rest of this section is about them: local servers, servers on your
network, hosted Chat and Responses services such as DeepSeek, and ChatGPT and Claude plans.

The new context holds the summary, your first message, your recent ones up to 20,000 tokens, and the last
complete group of tool calls with its results. If there is room, [some
more](#what-a-view-keeps-when-there-is-room) stays. Results in it can be shortened, so the model may have to
read a file again.

### If compacting is not enough

An automatic compaction aims for half of the threshold, so that it isn't needed again a few steps later. It
goes on to the next step only as far as it has to:

1. The model writes a summary.
2. If that fails or the summary isn't valid, Skel replaces older tool results with a one-line note, oldest
   first. The note says that the call already ran. The session file still has the original, and an accepted
   `checkpoint` keeps its result.
3. If the context is still too large, Skel cuts the middle out of the results of the newest group, the longest
   first. A short failing test next to a long log stays whole, and the group keeps at least an eighth of the
   threshold, unless that would end the turn.
4. If the context is still over 90% of the threshold, Skel shortens the new summary, but to no less than 1,024
   bytes.

If that isn't enough either, or there is nothing left to shorten, the turn ends, and Skel keeps the
conversation as it was. Start a new session then. The terminal and the window say that the context window is
full. `exec`, `--json` and `--plain` show Codex's message instead, which tells you to clear earlier history.
Skel has no way to do that.

If the server counts more tokens than Skel estimates, these limits shrink in proportion. A summary that failed
because of the connection or a busy server is requested again as usual, but one that was too long or not valid
is not. If you stop the turn, or your quota, plan or spending limit is used up, the turn ends without the
other steps.

### If the server says the request is too long

Skel then compacts once and sends the step again, provided that the model has already done some work and no
part of its answer has arrived. If the second request is too long as well, the turn ends. Skel recognizes the
error codes of OpenAI (`context_length_exceeded`), llama.cpp (`exceed_context_size_error`) and OpenRouter
(`context_length_exceeded` as the error type). It also looks for these texts, in any case, when the status is
400, 413 or 422 or the error opens a stream:

| Text in the message | Sent by |
| --- | --- |
| `maximum context length` | DeepSeek's Chat API, vLLM, OpenRouter, Mistral, LiteLLM and OpenAI's older models |
| `exceeds the context window` | OpenAI's message, copied without the code |
| `exceeds the available context size` | llama.cpp behind a proxy that drops the type |
| `longer than the model's context length` | Together |
| `greater than the context length`, `context length of only` | LM Studio |
| `exceeded max context length` | Ollama, by report. It usually cuts the prompt and says nothing |
| `prompt is too long` with a count of tokens | Anthropic behind a compatible proxy |
| `maximum prompt length` | xAI |
| `exceeds the maximum number of tokens allowed` | Gemini |

Unit tests cover each text, and a [fixture](../../scripts/verify_skel_recovery.py) sends the first one, but no
live server has been tried. Nobody has seen what DeepSeek's Responses API sends.

Messages over 2,000 bytes aren't searched, because some servers repeat the whole request in them. Rate and
quota limits don't count, and neither does Groq's 413 for tokens per minute. Any other 400 ends the turn with
the server's text. If a text matches by mistake, that costs one summary and one more request, and the turn
then ends with the message that the context is full instead of the server's text.

With a Chat server, Skel also checks the size itself. A first message that is too large isn't sent at all.

### Token counts on Chat servers

Skel asks Chat servers to report token usage (`stream_options.include_usage`), so that the reading and the
threshold follow the server's count. llama.cpp reports it only when asked. Without a report, Skel estimates
four bytes per token. For the Nanbeige model that was too low by about half, and a session filled the window
before Skel compacted.

If a server refuses the option, the turn fails and the error says so. Turn it off for that provider, under the
name it has in your profile:

```toml
[model_providers.hosted_chat.capabilities]
stream_usage = false
```

Unless the server reports usage anyway, also set a low `model_auto_compact_token_limit`, because only the
estimate is left. No hosted service has been tried with this setting.

### What the summary request contains

The prompt asks for the task, your rules, decisions, files, the state of the work and the next step. It tells
the model to carry over what still holds from an earlier summary, to mark what nothing later confirms, and to
call no tool. If the server said that a request was too long, Skel uses a shorter prompt, which leaves more
room. `compact_prompt` replaces both.

An automatic summary request declares the same tools as other requests, although a call in the reply is
refused. The start of the request then matches the provider's cache. In trials with DeepSeek on 21 December
2026, 96–98% of its input was cached with the tools and 21–80% without them (lines 33 to 47 of the [live
results](deepseek-live.jsonl)). The tools are left out if the server said that a request was too long.

Before Skel uses the shortened context, it checks it against the [record of tool
calls](sessions.md#what-is-saved-and-when), and again when you resume. If the last group of calls is
incomplete or was changed, Skel doesn't compact, or refuses to resume. This finds damage. It doesn't prove
that nobody edited the file.

<a id="what-a-view-keeps-when-there-is-room"></a>
### What else stays if there is room

After an automatic compaction or a checkpoint, Skel adds three things if the context with all of them is no
more than half the threshold. Otherwise it adds none of them. A checkpoint also counts what the server
reported beyond Skel's estimate.

- **Earlier summaries**, newest first, up to 16,000 tokens or a sixteenth of the threshold, whichever is less.
- **Short older messages of yours.** Of those beyond the 20,000 tokens, messages of up to 1,000 tokens stay,
  newest first, up to 5,000 tokens or a sixteenth of the threshold. Skel stops at the first one that doesn't
  fit, so none of these is older than one it dropped.
- **The last step that did something**, if the latest one ran nothing, as when a `checkpoint` call was
  rejected.

Older summaries are marked, so that the model doesn't take them for the current state. The first line is added
to a summary, and the second replaces the result of a `checkpoint` call:

```text
[Older record, kept as written. Later records and later user messages override it; its open items, running commands and next step may be out of date.]
checkpoint accepted: an older record, kept as written. Later records and later user messages override it; its open items, running commands and next step may be out of date.
```

Nothing extra stays after `/compact`, after the server said that a request was too long, with
`skel_from_step`, or when an old session without a stored context is rebuilt.

In live runs with four to five compactions at a threshold of 12,000 tokens, an outdated request for a
checkpoint was gone from every context that Skel had compacted by itself. A changed file was still in the
context at the end of 4 of 5 checkpoint runs, against 3 of 5 before. Five runs show only large effects, and
what the model's own summary carries over varies. The [plan of that
time](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#stage-b-model-managed-context) has the
other figures.

## Model-chosen checkpoints

With `skel_checkpoint`, which is on by default, the model can summarize the conversation itself before Skel
has to. It has passed [twenty-three of twenty-three live
runs](deepseek-verification.md#check-the-checkpoint-and-the-meter) on DeepSeek Flash, nineteen with a small
window and four with the default one. With other providers it has passed local fixtures, and no live run in
which a model used it. To turn it off:

```toml
[features]
skel_checkpoint = false
```

A session resumes only with the setting it started with. The default changed on 25 December 2026, so an older
session needs it off, or [`--codex-defaults`](tools.md#use-codexs-prompt-and-tools). The exception is a
session with the provider `hosted_responses` (DeepSeek) from after 23 December, which had it on.
`--confirm-legacy-route` doesn't override that.

**The reading.** The last tool result of every step ends with a line such as
`context: 41,200 of 244,800 tokens (17%)`. The first number is what the provider last reported plus an
estimate of what was added since. The second is the compaction threshold. From 85% on, the line also asks for
a checkpoint:

```text
context: 208,100 of 244,800 tokens (85%). Past 85%: call checkpoint.
```

The request is left out after a `checkpoint` call and in a session that can't take one. An automatic
compaction removes outdated readings from the results it keeps, except those before the first result it
changed, so that the provider's cache still matches. A result that is shortened when it is saved can make the
reading too high for one step. If the compaction limit of a session counts only the tokens after the
instructions, it has neither the reading nor checkpoints.

**The `checkpoint(summary)` tool.** The model calls it alone in a step, and its summary replaces the
conversation before that. The new context keeps your first message, your recent ones up to 20,000 tokens, the
project instructions, the last step that did something, the call itself and, [if there is
room](#what-a-view-keeps-when-there-is-room), some more. Steps in which nothing ran, such as a rejected
checkpoint, don't count as the last one. Kept steps also keep the model's reasoning. The summary stays part of
the call, and never looks like a message from you. The tool's description asks for decisions with their
reasons and for what was tried and failed. It tells the model to consider a checkpoint from about 80%, but in
live runs the request at 85% is what it acted on.

The result tells the model how large the new context is:

```text
checkpoint accepted: your summary in this call replaces the earlier conversation; continue from its next step. context: 9,800 of 244,800 tokens (4%)
```

Skel uses the new context only if nothing except this result was added in the meantime. Otherwise, or if Skel
crashes or you stop the turn first, the session continues with its full history.

Skel rejects a call, says why in its result and changes nothing if:

- another call is in the same step, in which case none of them runs;
- the summary is empty;
- there is nothing older than the last two steps to replace;
- the new context would still be over half of the threshold;
- the new context couldn't be resumed;
- the session can't compact or isn't saved, as with `--ephemeral`.

If the model can't fix the cause, as when your messages and the instructions alone are too large, the result
tells it not to try again.

### Replace from a named step

`skel_from_step` is off by default. It has passed the unit tests, the
[fixture](testing.md#verify-without-a-model) and the model check, but no live run. It needs `skel_checkpoint`,
and Skel refuses to start without that:

```toml
[features]
skel_from_step = true
```

Every step then has a number, which the reading shows:

```text
context: 208,100 of 244,800 tokens (85%), step 31. Past 85%: call checkpoint.
```

The tool becomes `checkpoint(summary, from_step)`. If the call names a step, only that step and later ones are
replaced. All earlier ones stay exactly as they were, so the provider's cache still covers them. From the
named step on, the usual rules decide what is kept. Context that Skel recorded after that step, such as a
change of settings, stays too, and so does the summary of an earlier automatic compaction. A call without
`from_step` works as before.

```text
checkpoint accepted: your summary in this call replaces the conversation from step 12 on, and earlier steps stay; continue from its next step. context: 61,400 of 244,800 tokens (25%), step 31
```

A step keeps its number as long as it is in the context, and no number is used twice. Skel also rejects a call
if:

- no step in the context has that number;
- the step is one of the last two, which always stay;
- the new context would be over half of the threshold with the earlier steps. The result then says to name an
  earlier step or to leave `from_step` out.

A session resumes only with the setting it started with.
