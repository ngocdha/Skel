# Context and checkpoints

Part of [Skel's guide](README.md).

## When the context fills

Device Responses, custom hosted Responses, Claude Code and both Chat routes
use the selected model to summarize history. On the stateless routes a
summary started by the compaction trigger declares the same tools as a model
step, so its prefix matches the provider's cache, but a tool call in the
reply is refused. A summary that recovers from an overflow leaves the tools
out, since the request that overflowed carried them.
The prompt has sections for the task, user rules, decisions, files, state and
next step. It says to carry over what still holds from an earlier summary, to
mark what nothing later confirms as unconfirmed and to call no tool. After an
overflow a shorter prompt leaves more room. `compact_prompt` in a profile
replaces both.
In live DeepSeek compaction trials on 21 December 2026, 21–80% of the
summary request's input was cached without the tools and 96–98% with
them. The last rows of the [live results](deepseek-live.jsonl) hold the
records, with each request's token counts in `usage_sequence`.
Built-in OpenAI Responses uses native remote compaction.
In a persistent thread with journaled calls, both paths keep the original
task and the last complete group of calls and results alongside recent user
messages. Chat also keeps the assistant text associated with that group.
A view that Skel builds itself [can hold more](#what-a-view-keeps-when-there-is-room).
Earlier groups can be summarized. Tool output limits still apply, so recheck
older evidence before relying on it.
If the latest journal group is incomplete or invalid, compaction stops
without installing a checkpoint. On restart, Skel checks each checkpoint
against the original journal up to that point. Resume stops before inference
if the latest group or its journal metadata is missing, or if retained call
IDs or argument digests differ. This does not authenticate a modified rollout.

On device Responses, custom hosted Responses and both Chat routes, Skel can
compact and retry a model step once if the provider reports context overflow
before accepted output and there is previous model work. It recognizes
OpenAI's `context_length_exceeded` code, llama.cpp's
`exceed_context_size_error` type and OpenRouter's `context_length_exceeded`
error type. Since 27 December 2026 it also reads the message, when the status
is 400, 413 or 422 or the error opens a stream:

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

Capitals do not matter. A message over 2,000 bytes is not read, because some
servers repeat the whole request in it, and neither is a rate or quota limit.
Any other 400 is an invalid request as before and ends the turn with the
server's text. So does Groq's 413 for tokens per minute. A match that is
wrong costs one summary request and one retry, because the passes below are
bounded. The turn then ends with Skel's context-full message, not the
server's text. No live server
has been tried: unit tests cover each message, and a
[fixture](../../scripts/verify_skel_recovery.py) sends the first one. What
DeepSeek's Responses API sends has not been observed.
Its Chat API sends the first. Built-in OpenAI
Responses can compact at the usage
threshold, but a context error ends the turn. If the remote compaction request
is too large, Skel leaves the journaled results intact and stops the turn.
Chat can also detect an oversized request locally, including its tool
catalog. A fresh prompt that exceeds the estimate fails before dispatch.
Both Chat routes request token usage with `stream_options.include_usage`, so
the meter and compaction go by the server's count. llama.cpp reports usage only
on request. Without it, the estimate of four bytes per token trailed the
Nanbeige tokenizer by about half and a looping turn filled the window first.
If a server refuses the option, the turn fails and the error says so. Skel does
not ask again by itself. To leave the option out for that server, set

```toml
[model_providers.hosted_chat.capabilities]
stream_usage = false
```

Some servers report usage all the same. For the others the estimate stands, so set
`model_auto_compact_token_limit` low. No hosted provider has been tried with it.

On those routes every automatic pass makes the request smaller or ends the
turn. A pass aims for half of the compaction trigger, the low-water mark, so
the fallback does not fire again a few steps later.

1. Skel asks the model for a summary, as above.
2. If the summary request fails, overflows or returns no valid summary, Skel
   masks older tool results instead, oldest first, until the request is
   under the mark. A masked result keeps its call and becomes a one-line
   note, which says that the call already ran. The rollout still holds the
   original. A note from an earlier pass is not rewritten, and the result of
   an accepted `checkpoint` call is not masked. When the server counted more
   tokens than the estimate of four bytes each, the mark and the limits below
   shrink by the same ratio. If there is nothing left to mask or cut, the
   turn ends.
3. If the view is still over the mark, the results of the newest group are
   cut, head and tail, as shell output is. The largest results shrink
   first, so a short failing test beside a long log stays whole. The group
   keeps at least an eighth of the trigger, so a small diff is not erased to
   chase a mark that the instructions alone may exceed on a small window.
   The floor gives way only when keeping it would end the turn at step 4.
4. If it is still over 90% of the trigger, Skel cuts the new summary, head and
   tail, when that alone brings the view under and leaves at least 1,024 bytes
   of it. Otherwise the turn ends with a context-full error and the earlier
   history stays.

No summary request is retried. A view that misses the mark but ends under
90% of the trigger is still installed. A step that overflows again after a
pass ends the turn. Skel does not retry by dropping one call at a time.

Skel checks every checkpoint against the resume rules before installing it.
If one would not survive a restart, the turn fails and the earlier history
stays in place.

The trigger is 90% of the model's window. To compact earlier, set
`model_auto_compact_token_limit` in the profile to a number of tokens. A
number above 90% of the window is lowered to that without a message.
`model_context_window` moves the trigger too, but it also tells Skel that the
model is smaller than it is, so use it only when the server's window differs.
It stays at 90% because recall did not fall with length: DeepSeek V4.1 Flash
gave back 84 of 84 planted facts at each of 60,000, 250,000 and 900,000 tokens.

### What a view keeps when there is room

On an automatic pass Skel adds three extras to the fallback's summary view, its
masked view or a checkpoint's view. They are added all together, and only if
the view with them is at or under half of the trigger. A checkpoint also counts
what the server reported beyond Skel's estimate. So an extra never ends a pass,
rejects a checkpoint or cuts a result, and a view with extras is never over the
low-water mark.

- **Earlier summaries.** Fallback summaries and accepted `checkpoint` calls
  stay in place, newest first, within 16,000 tokens or a sixteenth of the
  trigger, whichever is less. Skel adds the first line below to a summary, and
  the second replaces the result of a `checkpoint` call.
- **Short older user messages.** Of the messages that the 20,000-token budget
  drops, those of at most 1,000 tokens stay whole, newest first, within 5,000
  tokens or a sixteenth of the trigger, whichever is less. Skel stops at the
  first one that does not stay, so none is older than a dropped one.
- **The work before a step that ran nothing.** When the latest step ran
  nothing, as with a rejected `checkpoint` call or a refused group, the
  fallback also keeps the newest step in which something ran.

```text
[Older record, kept as written. Later records and later user messages override it; its open items, running commands and next step may be out of date.]
checkpoint accepted: an older record, kept as written. Later records and later user messages override it; its open items, running commands and next step may be out of date.
```

There are no extras on a manual `/compact`, on a pass that recovers from an
overflow, under `skel_from_step`, or when a saved session without a stored
view is rebuilt.

In live runs of four to five compactions on a 12,000-token trigger, the stale
cue went from every fallback view to none, and a changed file was still in the
request at the end in 4 of 5 checkpoint runs, against 3 of 5 before. What the
model's own summary carries still varies from run to run. The
[plan](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#stage-b-model-managed-context) has the other figures.

## Model-chosen checkpoints

`skel_checkpoint` is on by default since 25 December 2026, and before that it was for
`hosted_responses` (DeepSeek) only. On builds with the meter's cue it passed
[twenty-three of twenty-three live runs](deepseek-verification.md#check-the-checkpoint-and-the-meter) on
DeepSeek Flash, nineteen on a small window and four on the default one. On the
other routes it has passed local fixtures and no live run in which a model called
it. It adds two things. To turn it off, or to resume a thread started with it off, use

```toml
[features]
skel_checkpoint = false
```

**A context meter.** The last tool result of every model step ends with one
line, `context: 41,200 of 244,800 tokens (17%)`. The first number is Skel's
count of the request: the provider's last reported usage plus an estimate, at
four bytes a token, of what was added since. The second is the fallback's
trigger above, which does not move. The line states tokens in use and never
tokens left. From 85% on it also asks for the tool, as
`context: 208,100 of 244,800 tokens (85%). Past 85%: call checkpoint.` The
cue is left off the result of a `checkpoint` call and on a thread that
cannot take one. The fallback removes the outdated line from the results it
keeps, except before the first masked result, where the request is unchanged
for the provider's cache. A result that is not plain text gets the line as a trailing text
part. A result that history cuts when it is recorded can read high for one
step. A thread whose compaction limit counts only the tokens after the prefix
has no meter and no checkpoint.

**A `checkpoint(summary)` tool.** The model calls it, alone in its step, to
replace the conversation before the call with its own summary. The new view
keeps the user's messages within the usual 20,000-token budget, the
[extras](#what-a-view-keeps-when-there-is-room) when there is room, the project
instructions rendered again, the last step before the call in which
something ran, and the call with its result, each with the reasoning the
model sent with it. A rejected `checkpoint` call is not such a step, so a second
attempt keeps the same work as the first. Nor is a call or a group that was
refused, or calls that a message kept from starting. The summary stays in the call's arguments and is never
a user message. The tool's description also asks for decisions with their
reasons and for what was tried and failed. It tells the model to consider it only
once the reading passes about 80%, and the meter's cue starts at 85%. In live
runs the cue is what the model acted on.

An accepted call answers with the size of the view it built:

```text
checkpoint accepted: your summary in this call replaces the earlier conversation; continue from its next step. context: 9,800 of 244,800 tokens (4%)
```

Skel builds and checks the view while the call runs, and installs that same
view once the result is written, before the next request and ahead of the
fallback. It installs only if the history grew by exactly that result since
the view was built. Otherwise the view is dropped and the thread goes on
with its full history. A crash or an interrupt before the install loses only
the checkpoint: the thread resumes with everything, and the next reading
shows the real size.

A call is rejected, with the reason in its result and the view unchanged, when:

- it shares its step with another call, in which case no call of the step runs;
- the summary is empty;
- nothing older than the last two steps exists to replace;
- the new view would still be over half of the trigger, the same low-water
  mark the fallback aims for;
- the view would not pass the resume rules;
- the thread cannot compact or keeps no tool journal, as an `--ephemeral`
  thread does.

When the cause is one the model cannot fix, such as user messages and
instructions that alone pass the mark, the result says not to call again.

The setting is part of the thread's route. A thread started with it on
resumes only with it on, and the rollout still holds everything a
checkpoint replaced. A thread recorded before the default changed has it off,
and [an option](tools.md#use-codexs-prompt-and-tools) resumes it. `--confirm-legacy-route` does not override that.

### Replace from a named step

`skel_from_step` is a separate setting, off on every route. It has passed
the unit tests, the [fixture](testing.md#verify-without-a-model) and the model check,
and no live run. It needs `skel_checkpoint`, and Skel refuses it alone.

```toml
[features]
skel_from_step = true
```

With it on, every model step has a number. The meter shows it after the
reading, ahead of the cue:

```text
context: 208,100 of 244,800 tokens (85%), step 31. Past 85%: call checkpoint.
```

The tool becomes `checkpoint(summary, from_step)`. A call that names a step
replaces only the steps from that one on. Everything before it stays exactly
as recorded, the instructions included, so the next request starts with the
same items as the last one and the provider's cache still covers them. From
the named step on, the usual rules choose what stays: the user's messages
within the budget, the last step before the call in which something ran, and
the call with its result. Context that Skel recorded after the named step,
such as a settings change, stays too, because nothing renders the
instructions again. The summary of an earlier fallback stays too, since it stands
for steps before the named one. A call without `from_step` works as before.

```text
checkpoint accepted: your summary in this call replaces the conversation from step 12 on, and earlier steps stay; continue from its next step. context: 61,400 of 244,800 tokens (25%), step 31
```

A step keeps its number for as long as it is in the context. A later
checkpoint names it by the same number, however many steps a view has
dropped in between, and a number is never given to a second step. Three more
rejections apply:

- no step in the context has the number, as after a view replaced it;
- the step is one of the last two, which stay whole, so nothing from it on
  can be replaced;
- the view would be over half of the trigger with the earlier steps kept.
  The result says to name an earlier step or to leave `from_step` out.

The setting is part of the thread's route, like the others. The number is
stored with each step's records in the rollout and is never part of the
journal's digest, so a thread recorded with the setting off resumes with it
off as before. Steps recorded before the setting was on have no number and
cannot be named.
