# Use Claude Code

Part of [Skel's guide](README.md).

**Experimental since 16 December 2026**, and not supported in a release. The
route was rebuilt on 25 December 2026 to keep one Claude Code process for a whole
conversation. That version passed its offline checks on Linux, also with the real
CLI against a model server on the same machine. One live repair and cold resume
passed there on Sonnet 5.6, on a Team seat with usage credits off.

This opt-in hosted route sends instructions, transcript, tool schemas and tool
results to Claude via the official CLI. Only use it with projects approved for
hosted processing. It requires the native Claude Code 2.1.355 installation,
a Claude.ai login on any plan and a Claude model by its full name, such as
`claude-haiku-5-5`, `claude-sonnet-5-6` or `claude-opus-5-6`. **First check in Claude's
settings, under Usage, that usage credits are off**: `--verified-credits-disabled` says
that you did. A later Claude Code may be installed beside that version. Provider keys and
proxies in your environment are no obstacle, as Claude Code never gets them.
The example names Haiku. Models run at medium effort unless
`model_reasoning_effort` in the profile, or `/effort`, says `low` or `high`.
Login and refresh stay with Claude Code. The [probe report](claude-probe.md)
describes the billing and isolation checks.

Place [claude.config.toml](claude.config.toml) in the Skel home as
`claude.config.toml`. Keep the workspace read-only and on-request defaults for
interactive approval. Claude Code keeps its login in `~/.claude` and
`~/.claude.json` on Linux, so Skel rejects a filesystem policy that lets
tools read them, or `CLAUDE_CONFIG_DIR` when set. Start in a project, not in
your home directory itself. The example selects the built-in catalog. Remove any inherited
`model_catalog_json` or Responses-only settings from this profile.
Skel knows a Claude profile by `model_provider = "claude_code"`, not by its file's name.
For a second model, copy the file as, say, `opus.config.toml`, change `model` and use
`--profile opus`. Every such profile needs the flag below and gets the same checks.
A [session that can detach](sessions.md#leave-a-session-running) needs it from each terminal that joins, and checks
it itself. An older Skel does not pass it on, so it cannot join.
The `chat` setting selects the ordered text and tool projection. The
`claude-code://team` marker cannot serve HTTP requests.

**Before every launch**, look at the seat's usage page and check that usage credits
are off. The flag says that you did. Skel [checks again](#never-spend-claude-credits)
by itself. Without the flag, use the offline fixtures below.

```sh
"$agent" --profile claude --verified-credits-disabled
"$agent" exec --profile claude --verified-credits-disabled "Read counter.py and explain increment"
"$agent" resume --profile claude --verified-credits-disabled THREAD_ID
```

Skel requires the original account, organization, policy and model for resume. A session
goes on after Skel moves to another Claude Code version. Skel stores a fingerprint instead
of the email and organization ID. Legacy confirmation cannot override this check. Provider
keys, proxy variables or a changed managed plugin inventory block the run, and the message
names the variables. Resolve the cause before explicitly resuming. No automatic model or credential fallback
is available.

## Who does what

Claude Code acts as a streaming model. It logs in, sends the requests and holds the
live conversation. Skel keeps the turn loop, the tools, approvals, the sandbox,
compaction and the saved history.

- **Prompt.** Skel's own replaces Claude Code's. Claude Code still adds a billing line,
  a line that calls the model a Claude agent, and a note on the environment and date.
- **Tools.** Claude Code's own are off. Skel's go to it under their own names, over the
  process's input and output, so no port is opened. A call stays open while Skel asks
  for approval and runs it.
- **Wrong calls.** Skel checks every call of an answer against its tool before any runs:
  the arguments it takes and their types, and for `apply_patch` that the patch parses.
  If one is wrong, none runs. Each gets an error that says what is wrong, and Claude
  answers again in the same turn. The person sees both answers' text and only the second
  one's calls, and Skel's history holds only those. After two answers sent back in one
  step, a third wrong one ends the turn.
- **Thoughts.** Skel asks Claude Code for summaries of what the model thinks. They show
  as they are written and stay in the transcript, folded. Skel saves them with the
  session for the person and sends them to no model: Claude Code keeps its own copy
  while its process lives, and a new process starts without them. A thought that
  comes after an answer's text has begun is not shown.
- **Effort.** Low, medium or high, as an argument to Claude Code. A change starts another
  process, which has no prompt cache. Claude Code also takes `xhigh` and `max`, which
  only some models do, so Skel does not offer them.
- **History.** A second prompt, or a message sent while a command runs, goes to the same
  process. After a stop, a rollback, a compaction or a resume Skel starts another and
  gives it the saved conversation as data. The new process has no prompt cache.
- **Project files.** The process runs in the project folder. It loads no settings, hooks,
  servers or `CLAUDE.md` from there, and does not read a file that a message names with `@`.
- **Name.** Requests carry the name `skel` in `CLAUDE_CODE_ENTRYPOINT`. Anthropic has not
  said whether a program may set its own. `SKEL_CLAUDE_LABEL=off` leaves Claude Code's name
  for print mode, `sdk-cli`. Skel offers no other name.

Skel gives a conversation on this route 976,000 tokens with most models, and replaces its
older part from 878,400. That is what Claude Code 2.1.355 takes before it calls the next prompt
too long: the window of 1,000,000 that it has for Haiku 5.5 and Sonnet 5.6, less the 24,000 it keeps
back for the answer. If Claude Code or Anthropic still calls a conversation too long,
Skel shortens it and asks again, as on the other routes. Opus, Sonnet and Fable from 4.8 on
went on after 800,000 in the same offline check. Sonnet 4.6, Haiku 4.5 and models that Skel
does not know get 176,000. Until 26 December 2026 the
route had 65,536 tokens and a limit of 256 KiB, from when a process answered once, and
Skel set `CLAUDE_CODE_DISABLE_1M_CONTEXT`, with which Claude Code takes 176,000. A long
conversation uses up the plan's limit faster. Whether a plan is charged for the
part above 200,000 tokens [is not known](#never-spend-claude-credits).

A preflight command has ten seconds, and an
answer may be silent for two minutes. Text shows as it comes, but Skel checks the whole
answer before a call can run. Anything unexpected ends the process and the turn: another
model or login, a retry, a compaction, a hook or a cut-off answer. So does a call to a
tool that does not exist, or one whose arguments are not JSON. Claude Code answers those
itself and asks the model again before Skel has read what paid for the first answer.

The message that ends a turn says which it was and what to do: the plan's limit with the
time until it resets, an overloaded API, a conversation too long for the model, a login
that was rejected, another version of Claude Code, and so on.
The trace records `claude_code_session`. Haiku Low is reserved for
[plumbing checks](claude-probe.md#reproduce).

## Never spend Claude credits

What the plan includes is used up as with any Claude Code session. These are the ways
in which Claude Code could charge for more, and what Skel does about each.

| What could cost money | What Skel does |
| --- | --- |
| [Usage credits](https://code.claude.com/docs/en/costs#add-usage-credits-to-your-subscription) carry on when the plan's limit is reached. | Before every prompt it asks Claude Code for the seat's usage page, which starts no model. If the page says that credits are on or can pay, or something that Skel does not know, it sends nothing. Claude Code answers from its own copy of the page, so a change at the account can take minutes to show, and it often has no copy. A missing page does not hold a prompt back, unless a prompt of the session already failed over credits or billing. |
| Credits are turned on in the middle of a turn. | It reads what paid for each answer before a call can run. Any sign of credits ends the turn. One answer may have been charged by then, and so may one that is stopped before the report. |
| An API key takes [precedence over the login](https://code.claude.com/docs/en/authentication#authentication-precedence). | It starts Claude Code without your environment, so no provider key or proxy reaches it, ignores keys and helpers in settings files, and checks which login the process uses. |
| A [model](https://code.claude.com/docs/en/model-config#fable-and-usage-credits) or [fast mode](https://code.claude.com/docs/en/fast-mode) that is billed to credits. In print mode Claude Code does not ask first. | It takes the model you name, and turns off fast mode and model fallbacks. With credits off, a model that needs them is refused. |
| A long conversation. Models run with their whole window of 1,000,000 tokens since 26 December 2026, and it is not known whether a plan is charged for the part above 200,000. | Nothing of its own. The two rows on usage credits apply: with credits off nothing is sent, and credits that Claude Code reports as in use end the turn. |
| Another plan, which may have no included usage. | It takes any plan. Check yourself that credits are off. |

**The sure way is the account itself.** With usage credits off, a request over the limit
is refused, whatever a program does. On a Team plan an owner turns them off under
**Organization settings → Usage**.

Users have [measured](https://github.com/anthropics/claude-code/issues/97074) that print
mode uses up the five-hour limit faster than the terminal interface. Anthropic has not
explained it. This costs time, not money, as long as credits are off.

## Check it offline

The [Claude verifier](../../scripts/verify_skel_claude.py) defaults to a
fixture-only build. This build cannot start the installed Claude CLI.
Copy it before rebuilding the regular binary.

```sh
(cd codex-rs && cargo build --locked -p skel --features claude-fixtures)
cp codex-rs/target/debug/skel codex-rs/target/debug/skel-fixture
python3 scripts/verify_skel_claude.py --binary codex-rs/target/debug/skel-fixture
(cd codex-rs && cargo build --locked -p skel)
```

The same build can run the real CLI with a dummy key, an empty home and a
[model server on this machine](../../scripts/verify_skel_claude_cli.py). It checks what
Claude Code sends and that nothing in the project reaches it: the effort, the request
for summaries of thoughts, and Skel's error for a wrong call as that call's result. Run
it when the pinned version changes.

```sh
python3 scripts/verify_skel_claude_cli.py --binary codex-rs/target/debug/skel-fixture \
  --cli ~/.local/share/claude/versions/2.1.355
```

After verifying the seat, use the regular binary with
`python3 scripts/verify_skel_claude.py --binary "$agent" --live --verified-credits-disabled`
for two synthetic repairs. Add `--model claude-sonnet-5-6` for Sonnet, and `--case ok`
for the first repair alone. The batch case grants workspace writes in a disposable
checkout, then verifies a cold resume. The terminal case approves only the
expected one-line patch. Both cases consume included subscription usage.
