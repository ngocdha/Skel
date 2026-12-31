# Verify DeepSeek Responses

Record of 15 to 23 December 2026, with the commit of each build beside its results. It is not kept up to date: see
[Use DeepSeek](routes.md#use-deepseek) and [Context](context.md) for how it is now. Part of [Skel's guide](README.md).

The [live verifier](../../scripts/qualify_skel_deepseek.py) uses a temporary
Skel home and synthetic Git checkout for each case. The suite uses billable
API calls. Set `HOSTED_RESPONSES_API_KEY` or enter the key at the hidden
Terminal prompt. With Python 3.11 or later, run from the repository root.

```sh
python3 scripts/qualify_skel_deepseek.py --binary "$agent" --live --suite
```

Omit `--suite` for one read-only probe. Use `--temperature 0` to send an
explicit zero or `--repair --temperature 0` for just the repair and resume.
The suite stops on the first failure. It sets both retry limits to zero.
Here and in the two runners below, `--base-url`, `--model` and `--key-env`
choose another hosted Responses API. Each run lists its response ids, for
looking up what served them: Skel does not record the model a reply names.

The [live results](deepseek-live.jsonl) used `deepseek-flash` at high
reasoning effort on macOS 27.2.1 arm64, with a locked `dev-small` build
based on `6cdca4ec9e`. The server accepted both temperature cases. Each
read-only probe returned its random ticket without tools. At zero, the
model used two shell calls to repair `counter.py` and run the test. The
verifier checked the exact change, preserved the existing user edit and
independently reran the test. A new Skel process recalled the ticket
without another tool call.

| Stage | Requested temperature | Seconds | Peak reported input tokens |
| --- | --- | ---: | ---: |
| Read-only probe | Server default | 0.80 | 5,038 |
| Read-only probe | 0 | 0.66 | 5,029 |
| Repair | 0 | 4.85 | 6,192 |
| Cold resume | 0 | 0.87 | 6,697 |

No compaction occurred in these first trials. DeepSeek's
[Responses reference](https://api-docs.deepseek.com/guides/responses_api/)
says the server ignores temperature while thinking. The default high-effort
profile tests acceptance only. For temperature comparisons, set
`model_reasoning_effort = "none"` at the top level of the profile or pass
`--reasoning-effort none` to the verifier to [disable thinking](https://api-docs.deepseek.com/guides/thinking_mode/).

## Check compaction and resume

This additional live trial incurs charges for the repair, summaries and
resume. Run it separately from `--suite`.

```sh
python3 scripts/qualify_skel_deepseek.py --binary "$agent" --live --repair --compact --temperature 0 --reasoning-effort none
```

On the same build, this [trial](deepseek-live.jsonl) passed with thinking
off and temperature zero. A 16,384-token window gave Skel 15,564 usable
tokens. The verifier set the post-turn threshold to 20% to exercise
summarization without filling the provider's window. Peak reported input
was 6,042 tokens.

| Stage | Seconds | Cumulative shell calls | Cumulative checkpoints |
| --- | ---: | ---: | ---: |
| Repair and independent test | 4.66 | 3 | 1 |
| Fresh-process resume | 1.81 | 3 | 2 |

The checkpoint kept the ticket and latest tool journal group. The new
process returned the ticket without another tool call. The test did not
force a live provider overflow or crash. The exact model revision behind
the alias, sampling distribution and amount billed remain unverified.

## Repeat on the Phase 4 code

On 16 December 2026, the suite and the compaction trial passed again on a
`dev-small` build of `346640485c`, macOS arm64, SHA-256
`f428c5c941e690779b88bc724985251e6d69bc2f4641f78e8446c544d8ee4529`. The last
rows of the [live results](deepseek-live.jsonl) hold the records. This code
checks every checkpoint against the resume rules before installing it.

| Stage | Reasoning | Requested temperature | Seconds | Cumulative checkpoints |
| --- | --- | --- | ---: | ---: |
| Read-only probe | High | Server default | 0.67 | 0 |
| Read-only probe | High | 0 | 0.74 | 0 |
| Repair | High | 0 | 3.77 | 0 |
| Cold resume | High | 0 | 0.63 | 0 |
| Repair with compaction | None | 0 | 5.15 | 1 |
| Cold resume with compaction | None | 0 | 2.16 | 2 |

## Run the multi-step task

The [task runner](../../scripts/qualify_skel_deepseek_task.py) checks Skel's
prompt and tools on work that takes more than one step. It copies a small
[ledger package](../../scripts/skel_ledger_fixture/) written for this check,
so only code from this repository reaches DeepSeek. The package has three
planted bugs, one of them far down a 405-line file. Its suite runs for
about 35 seconds and prints about 85 KB. That is past the 10-second yield, so
the model needs `wait_command`. A result is cut only when one wait covers more than
40,000 bytes, about 17 seconds of the suite. The repair stage must make the suite pass. A cold
resume in a new process then adds a `--since` option and must recall a
ticket from the first stage. After each stage a
[hidden check](../../scripts/skel_ledger_check.py) tests values the suite
does not, reruns the suite, and confirms that only the package sources
changed and the user's uncommitted edits survived. A third stage resumes
again and asks for two errors on purpose: a `read` call with `start_line`,
which `read` does not take, and a patch made against an older copy whose
context no longer matches. It passes when each error reached the model,
the `read` error named every parameter, the counters recorded both, and
the model then read correctly and made the patch's intended change. Only
whether the error text named the right things is kept, never the text.
Both `skel_tools` and `skel_prompt` are on, as they are by default now, at high effort.

```sh
python3 scripts/qualify_skel_deepseek_task.py --self-check
python3 scripts/qualify_skel_deepseek_task.py --binary "$agent" --live
```

The self-check is offline. It confirms that the broken package fails, that
a partial fix fails the hidden check and that reference fixes pass. With
`--binary` it also runs the stale patch through Skel's own `apply_patch`,
which must refuse it, and a corrected one, which must apply.

A stage that runs out of time is interrupted, not killed, here and in the
checkpoint runner, and the script prints the counters of its
`turn.cancelled` record. The [benchmark runner](benchmark.md) builds on
this task: it adds a spend ceiling, one label per attempt and three more
tasks.

On 19 December 2026 the live task passed on a debug build of `ee74fe4655`,
Linux x86-64, SHA-256
`8badbec9df69063cb891d5bfd239290d3563a69a1791b1a11b3465d5db46e7e2`.
The model read files only with `read`, waited on the suite with
`wait_command`, and fixed all three bugs with one `apply_patch`. Two cut
outputs reached it. No patch failed and no argument was rejected. The
last rows of the [live results](deepseek-live.jsonl) hold the records.

| Stage | Seconds | Requests | `read` | `wait_command` | `exec_command` | `apply_patch` | Cut outputs | Peak reported input tokens |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Repair | 59.83 | 8 | 3 | 2 | 9 | 1 | 2 | 23,900 |
| Cold resume and `--since` | 44.54 | 6 | 1 | 1 | 5 | 1 | 0 | 26,560 |

A second run the same day, on the same build, added the error stage and
passed all three stages. The `read` error reached the model naming
`start_line` and the three real parameters, and the model then read with
`offset`. The stale patch failed on context, the counter recorded it, and
the model added the intended function with a second patch. This time the
repair stage read files with the shell four times and with `read` once, so
the prompt's advice to use `read` is followed only some of the time.

| Stage | Seconds | Requests | `read` | Shell reads | `wait_command` | `exec_command` | `apply_patch` | Cut outputs | Rejected arguments | Failed patches | Peak reported input tokens |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Repair | 79.53 | 10 | 1 | 4 | 1 | 13 | 1 | 2 | 0 | 0 | 18,465 |
| Cold resume and `--since` | 39.29 | 5 | 0 | 0 | 1 | 4 | 1 | 0 | 0 | 0 | 20,324 |
| Cold resume and two errors | 42.03 | 7 | 2 | 0 | 1 | 1 | 2 | 0 | 1 | 1 (context) | 22,535 |

## Check the checkpoint and the meter

The [checkpoint runner](../../scripts/qualify_skel_deepseek_checkpoint.py)
is the live check for [`skel_checkpoint`](context.md#model-chosen-checkpoints). Its
task is a synthetic
[survey](../../scripts/skel_survey_fixture/survey.py) written for this
check: forty reports of about 2,000 bytes that must be read in order, each
holding the key to the next, in a window set small enough that they do not
fit. The fallback's trigger is 24,000 tokens, so the 15% between an 85%
reading and the fallback holds about five reports. A ticket is printed
once at the start and asked for at the end, along with the first key. The
tool deletes the ticket once shown, and the prompt forbids notes in files,
so both have to survive in the conversation. The prompt never mentions
`checkpoint`. The tool's description and the meter must do that.

The survey stage passes when:

- the model calls `checkpoint` and the view is installed before the
  fallback runs;
- the survey is accepted with the right ticket and first key;
- the turn does not end before that, whatever the reading;
- the meter is on the last result of every step, once;
- no file was written besides the survey's own state.

A cold resume in a new process then asks for the ticket, which only the
summary still holds, and must send about what the last request sent.
Last comes the short [repair](#verify-deepseek-responses) with the setting
on, which never fills the window and must be unharmed by the meter and the
extra declaration. Each stage prints its facts before its verdict: the
reading before each `checkpoint` call and after it, the sections done by
then, the size of each summary and whether it held the ticket and the
first key. Text the model wrote is never printed.

```sh
python3 scripts/qualify_skel_deepseek_checkpoint.py --self-check --binary "$agent"
python3 scripts/qualify_skel_deepseek_checkpoint.py --binary "$agent" --live
```

The self-check is offline. It checks the survey tool, then runs both
stages against the local stand-in for DeepSeek with three scripted models.
One checkpoints at 85% and must pass. One never does, and the run must be
reported as the fallback running first. One stops at 85%, and the run must
be reported as a turn that ended early. A fourth pass runs the survey with
the setting off, where the fallback compacts and the run must pass. The
stand-in sends reasoning with every call, and the view a cold resume sends
must hold it before each call it keeps. `--trigger` changes the window and
`--skip-repair` leaves the repair out.

On 22 December 2026 the survey ran five times on DeepSeek Flash, on a debug
build of `328cadcc9b`, Linux x86-64, SHA-256
`3480b6b4d829f048b0ec8b85ed01454a55c084d1b4c211dfb160cd51a043307e`. Four
runs passed and one did not: the model never called `checkpoint` and the
fallback ran. The short repair ran once, with the first survey, and passed.
The last rows of the [live results](deepseek-live.jsonl) hold the records.

| Run | `checkpoint` calls | Reading before each call | Reports done by then | Summary bytes | Fallback passes | Survey accepted | Cached of input on cold resume |
| ---: | ---: | --- | --- | --- | ---: | --- | --- |
| 1 | 1 | 98% | 23 | 1,789 | 0 | yes | 2,816 of 19,939 |
| 2 | 1 | 95% | 23 | 643 | 0 | yes | 2,816 of 19,005 |
| 3 | 2 | 86%, 83% | 20, 38 | 660, 652 | 0 | yes | 2,816 of 6,146 |
| 4 | 0 | | | | 1 | yes | not run |
| 5 | 1 | 98% | 23 | 1,005 | 0 | yes | 2,816 of 19,940 |

Each survey took 36 to 41 seconds and 44 or 45 requests, with about 93% of
its input tokens cached. The first run's stages:

| Stage | Seconds | Requests | Input tokens | Cached | Peak reported input tokens |
| --- | ---: | ---: | ---: | ---: | ---: |
| Survey | 41.29 | 44 | 564,649 | 525,952 | 23,693 |
| Cold resume | 1.11 | 1 | 19,939 | 2,816 | 19,939 |
| Repair, setting on | 4.01 | 5 | 16,703 | 15,360 | 3,733 |
| Its cold resume | 0.89 | 1 | 4,005 | 3,712 | 4,005 |

- **The model usually calls `checkpoint`, and usually late.** It called
  before the fallback in four runs of five. In three of those it waited
  for a reading of 95% or 98%, one report short of the fallback. In run 4
  it read 94%, 98% and then 102% without calling, and the fallback ran.
  Only run 3 called near the 85% the description then asked for. Five runs are
  too few for a rate.
- **Every summary carried the facts.** All five held the ticket and the
  first key, in 643 to 1,789 bytes. Every survey was accepted with both,
  including run 4, where the fallback's summary carried them. The model
  wrote no files and no turn ended early.
- **The accepted reading is low by the tool declarations.** The result
  reads 7% to 9%, which is Skel's estimate of the new view. The next
  response reports about 20%. The estimate leaves out the declarations,
  about 2,600 tokens here. Against 244,800, the default trigger then, that is
  one point.
- **A cold resume after a checkpoint missed the provider's cache.** In all
  four it returned the right ticket, and only the first 2,816 tokens were
  cached, which is the prompt, the declarations and the task. Skel's own
  traces of runs 2, 3 and 5 show that the resumed request repeats the last
  request item for item and adds three, with every other field equal. So
  the provider decides the miss. A resume of a thread with no checkpoint
  hits the cache: the repair's did here, and the ledger task's did on 19
  December. The cost is one uncached request for each cold resume. The
  cause was found later from the traces and fixed, as written up
  [below](#why-a-cold-resume-after-a-checkpoint-misses-the-cache).
- **The short repair was unharmed.** The meter was on all four steps, at
  1% and 2%, and the model did not call `checkpoint`.

The same day five more surveys ran on a build whose description said
"about 70%" in place of "about 85%", SHA-256 beginning `562e8105de740f25`.
That wording was not kept.

| Run | `checkpoint` calls | Reading before each call | Fallback passes | Highest reading | Survey accepted |
| ---: | ---: | --- | ---: | ---: | --- |
| 1 | 0 | | 1 | 101% | yes |
| 2 | 0 | | 1 | 102% | yes |
| 3 | 2 | 69%, 68% | 0 | 69% | yes |
| 4 | 0 | | 1 | 103% | yes |
| 5 | 0 | | 1 | 102% | yes |

One run in five called, against four in five at 85%. Ten runs do not
separate those two rates, but the lower number did not bring the calls
forward. Across both wordings the model did one of two things. In two runs
it called within two points of the number it was given: 86% and 83%, then
69% and 68%. In the other eight it took no notice of the number: it called
on the last step before the fallback in three and never in five. The
description is read once, at the start of the task. The meter is the only
thing in front of the model at each step, and it said nothing about
`checkpoint` then.

Last, ten surveys ran with a cue in the meter line: from 85% on it ends
with `Past 85%: call checkpoint.` Five used a description that said "about
70%", SHA-256 beginning `93fc74b40c2904e6`, and five the description as it
then was, "about 85%", beginning `fe8e1e4ac41a09f6`. All ten passed.

| Description says | Cue | Runs | Called before the fallback | Reading before each call | Never called |
| --- | --- | ---: | ---: | --- | ---: |
| about 85% | none | 5 | 4 | 98%, 95%, 98%, and 86% then 83% | 1 |
| about 70% | none | 5 | 1 | 69% then 68% | 4 |
| about 70% | past 85% | 5 | 5 | 84% to 88%, and once 68% | 0 |
| about 85% | past 85% | 5 | 5 | 85% to 88% | 0 |

- **The cue is what the model acts on.** No reading that carried it was
  passed over. Eighteen of the twenty calls came on the first such
  reading, at 85% to 88%. The other two were one run on the 70% wording,
  which called at 84% and at 68% and so never saw the cue. The fallback
  never ran, and all twenty calls were accepted.
- **The number in the description hardly matters.** With the cue in
  place, the 70% wording changed that one run and nothing else.
- **Nothing else changed for the worse.** All twenty summaries held the
  ticket and the first key, in 393 to 1,602 bytes. Every survey was
  accepted, every cold resume returned the ticket, and no turn ended
  early: the cue was never read as a reason to stop.
- **The model no longer chooses the moment.** It writes the summary, and
  the meter says when. What a checkpoint still does that the fallback does
  not is skip the separate summary request. The view it leaves is about
  the size of the fallback's: the first reading the provider's count
  stands behind is about 20% after either.
- **What these runs do not show.** A task with real work in it, or a model
  other than DeepSeek Flash. In these runs the cold resume still missed
  the provider's cache, which was fixed
  [afterwards](#why-a-cold-resume-after-a-checkpoint-misses-the-cache).

Two more surveys then ran on the default window, one with each
description, where the fallback's trigger was 244,800 tokens and the cue
started near 208,000. Since 27 December 2026 the default trigger is 943,718.
`--real-size` set that up: 70 reports of 120 lines, about 3,050 tokens each as DeepSeek counts them. Both passed.

| Description says | Seconds | Requests | Reading before the call | Reports done by then | Peak reported input tokens | Summary bytes | Input tokens | Cached |
| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| about 85% | 90.34 | 74 | 85% | 67 | 208,493 | 1,234 | 7,260,375 | 7,044,608 |
| about 70% | 94.34 | 74 | 85% | 67 | 209,914 | 1,266 | 7,330,452 | 7,114,112 |

- **The cue works at full size.** Each run called `checkpoint` once, on
  the first reading that carried the cue, with about twelve reports of
  room before the fallback. Neither called near 70%.
- **The summary reached back 205,000 tokens.** The ticket was shown at the
  first step. Both summaries held it and the first key, both surveys were
  accepted, and both cold resumes returned the ticket.
- **The cost stayed small.** Each survey sent about 7.3 million input
  tokens, 97% of them cached, for about 6 cents at off-peak prices.
- **The accepted reading was 1%.** At this size the tool declarations it
  leaves out are about one point, as expected.
- **The cold resume missed the cache again:** 2,816 tokens cached of about
  15,950.

After these runs the description was set to "about 80%", five points under
the cue, which stays at 85%. Six surveys then ran on that build, SHA-256
beginning `2d131a269bf9ce7f`, five on the small window and one on the
default one. All six passed.

| Window | Runs | `checkpoint` calls | Reading before each call | Fallback passes | Surveys accepted |
| --- | ---: | ---: | --- | ---: | ---: |
| Trigger of 24,000 | 5 | 10 | 85% to 88% nine times, 81% once | 0 | 5 |
| Default, trigger of 244,800 | 1 | 1 | 85% | 0 | 1 |

Ten of the eleven calls came on the first reading that carried the cue. One
came at 81%, as the description allows. On the default window the model
read 80%, 82%, 83% and 84% without calling and called at 85%. Every summary
held the ticket and the first key, and every cold resume returned the
ticket. That made eighteen runs of eighteen on builds with the cue, across
the three descriptions, and the four after the fix below make twenty-two.
Of their forty calls, thirty-six came on the first reading that carried
the cue and four came before it, at 68%, 81%, 83% and 84%.

On 23 December 2026 the check ran once on macOS 27.3 arm64, on a debug
build of `161863be21` with uncommitted formatting and test changes, SHA-256
`c3d2f8a257cf61898fbfdb4b33ac99775f18749ba7fd7dee63ec2a47c4d8e639`. Every
stage passed.

| Stage | Seconds | Requests | Input tokens | Cached | Peak reported input tokens |
| --- | ---: | ---: | ---: | ---: | ---: |
| Survey | 49.79 | 45 | 513,132 | 474,368 | 21,301 |
| Cold resume | 1.05 | 1 | 8,839 | 8,448 | 8,839 |
| Repair, setting on | 5.85 | 6 | 23,745 | 21,632 | 4,590 |
| Its cold resume | 1.02 | 1 | 5,014 | 4,608 | 5,014 |

The model called `checkpoint` twice, at 88% after 19 reports and at 84%
after 36. The first was the first reading that carried the cue, and the
second came before it. The fallback never ran. The summaries were 1,196 and
868 bytes, and both held the ticket and the first key. The meter was on all
44 steps, and the cold resume kept its cache. This is one run on the small
window. The default window has not been tried on macOS. It makes
twenty-three runs of twenty-three on builds with the cue.

## Why a cold resume after a checkpoint misses the cache

This is fixed: a kept step now keeps its reasoning, and the resumes at the
end of this section hit the cache. Before the fix, the view kept two steps
with their calls and results and without the
reasoning items the model sent with them. While the turn is open DeepSeek
still counts that reasoning, though the request does not hold it. After
the next user message it does not. So the prompt DeepSeek builds changes
at the first kept call, and its cache, which matches only from the first
token, stops there. This comes from the 22 traced resumes before the fix.

- **Where the cache stops.** In 21 resumes the model had sent reasoning
  with the first kept call, and 2,816 tokens were cached, which is the
  request up to the end of the task. In the one resume where it had sent
  none with that call, 3,584 were cached, which reaches the `checkpoint`
  call, the next call that had reasoning.
- **What goes missing.** The resumed request adds the same three items
  every time, yet DeepSeek's count grew by anything from -29 to 189
  tokens. The growth falls in step with the size of the reasoning sent
  with the two kept calls: about 211 tokens when there was none, less
  one token for each 4.6 bytes of it, with a correlation of -0.96.
- **Reasoning items that are sent are not affected.** A view that held 18
  of them from later steps lost the same amount as one that held none,
  and a thread with no checkpoint resumes with its cache.
- **What DeepSeek documents.** Its
  [Responses guide](https://api-docs.deepseek.com/guides/responses_api/)
  calls the API stateless and says nothing of reasoning that is left
  out. Its [thinking-mode guide](https://api-docs.deepseek.com/guides/thinking_mode/)
  says that with tools the reasoning of every earlier step must be sent
  back, and that Chat Completions answers 400 when it is not. Its
  [cache guide](https://api-docs.deepseek.com/guides/kv_cache/) says a
  hit needs a full match from the first token. So the view leaves out
  something the provider asks for, and the Responses endpoint tolerates
  it. How it still counts the reasoning within a turn is not documented.
- **What it cost.** One request for each cold resume paid the uncached
  price for the view: about 13,000 tokens on the default window here, a
  fifth of a cent.

The checkpoint's view and the summary fallback's view now keep each kept
step behind the reasoning the model sent with it, as an ordinary thread
sends it. Text between the reasoning and the call is not kept. Native
remote compaction is unchanged. Four surveys ran on that build, SHA-256
beginning `c244cf43fafa4343`, and all four passed.

| Window | Input tokens on cold resume | Cached | Cached before the fix |
| --- | ---: | ---: | ---: |
| Trigger of 24,000 | 5,607 | 5,376 | 2,816 |
| Trigger of 24,000 | 5,383 | 5,120 | 2,816 |
| Trigger of 24,000 | 6,734 | 6,400 | 2,816 |
| Default, trigger of 244,800 | 19,505 | 19,200 | 2,816 |

Each resume now adds 220 to 228 tokens to the last request's count, which
is the three new items and nothing lost. The surveys themselves went as
before: seven `checkpoint` calls at readings of 83% to 87%, all accepted,
no fallback pass, and every summary held the ticket and the first key.

The fallback's view was then checked on its own, with `--fallback`, which
turns the setting off so that the fallback compacts the same survey. Two
runs used the build from before the fix, beginning `2d131a269bf9ce7f`, and
two the fixed build. All four passed, each with one fallback pass.

| Build | Input tokens on cold resume | Cached |
| --- | ---: | ---: |
| Before the fix | 17,656 | 17,408 |
| Before the fix | 17,512 | 17,280 |
| Fixed | 16,542 | 16,256 |
| Fixed | 17,816 | 17,536 |

The fallback's view never had the miss, and the fix leaves it that way.
The likely reason is where its summary sits: it is a user message after
the kept step, so to DeepSeek the kept step is in an earlier turn from the
first request on, and the resume changes nothing about it. Only a
checkpoint view, whose summary is inside a call, left its kept steps in
the open turn. The fallback's view still gains the reasoning DeepSeek's
guide asks for.

`--runs N` repeats the survey with one key prompt. `--trace DIR` keeps
Skel's own trace of each run, which holds the requests it sent and the
model's text, and checks that the key is not in it. `--binary` and `--note`
can be repeated to compare builds under one key prompt. Do not use `--real-size` and
`--then-real-size`: their survey was sized for the old default window and is too small to fill the
present one, so a run would cost money and most likely fail. `--stage-timeout` allows a stage more than its
900 seconds. `--fallback` runs the survey with the setting off.
