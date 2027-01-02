<a id="use-claude-code"></a>

# Use your Claude plan

Part of [Skel Documentation](README.md) · Next: [Google AI Plan (Antigravity)](antigravity.md)

With a Claude plan, Skel can use Claude's models without an API key. It does this through Claude Code,
Anthropic's own program, which signs in and talks to Anthropic. The prompt, the tools, the sandbox, approvals
and saved sessions stay Skel's.

**This is an experiment, and not supported in a release.** Only this has been tried with a real account:

- The current connection, from 25 December 2026, made one repair and then resumed the session. That was with
  Sonnet 5.6 on Linux, on a Team plan with usage credits off. Nobody has tried it with a real account on
  macOS.
- The connection before it made two repairs with Haiku 5.5 on macOS.

Everything else was tested [offline](#check-it-offline), with stand-ins for Claude Code or for Anthropic's
API. Nobody has compared any of it with a bill.

## What goes to Anthropic

Skel sends your messages, the project's instructions, the descriptions of its tools, and the files and command
output that the model reads. Use a Claude plan only for projects that you may send to a hosted service.

<a id="never-spend-claude-credits"></a>

## Usage credits

A plan includes a certain amount of use. When it is used up, Claude stops until the limit resets, unless
[usage credits](https://code.claude.com/docs/en/costs#add-usage-credits-to-your-subscription) are on. Then you
pay for everything beyond the plan.

**Before every start, check that usage credits are off.** Only that protects you for certain, because
Anthropic then refuses whatever your plan doesn't cover. On claude.ai, the setting is under **Settings →
Usage** on Pro, Max and Ultra. On Team and Enterprise it is under **Organization settings → Usage**, and only
members with billing access can change it.

With the option `--verified-credits-disabled` you tell Skel that you have checked. Without it, a Claude
profile doesn't start.

### What Skel checks

Skel looks for credits too, but it knows only what Claude Code reports.

| When | What Skel does |
| --- | --- |
| At the start | Checks that Claude Code is signed in to a Claude plan and uses no API key. If Claude Code already reports credits here, which it may not do, Skel doesn't start |
| Before each turn | Asks Claude Code for your account's usage page, which uses no model. If the page says that credits are on, or has a value that Skel doesn't know, nothing is sent |
| After each answer, before any of its commands run | Reads Claude Code's report of what paid. Any sign of credits ends the turn, even if the plan still paid for this answer |

So if credits are on, **an answer can be charged before Skel notices**:

- Claude Code often has no usage page, and **then Skel sends the message anyway**. A page can also be out of
  date, because Claude Code may use one that it saved up to an hour ago. After a charge, Skel sends nothing
  more until a page says that credits are off. But it forgets this when it exits, so a resumed session or
  another `skel exec` can be charged again. Look at your account first.
- Skel asks for the page once per turn. If credits are turned on after that, only the report after the next
  answer shows it. A message that you send while Skel works gets no page check of its own.
- If you stop an answer, its report may never come.
- If Claude calls a tool that doesn't exist, or sends arguments that aren't JSON, Claude Code answers by
  itself and sends another request before Skel can check the first. Skel then ends the turn.

### Other costs

- Claude Code [prefers an API key to your
  login](https://code.claude.com/docs/en/authentication#authentication-precedence). Skel starts it without
  your environment, so keys and proxies that you have set there neither reach it nor get in the way. Skel also
  has it ignore keys in settings files, and stops if it still reports one.
- On some plans, [Fable is billed to usage
  credits](https://code.claude.com/docs/en/model-config#fable-and-usage-credits) from the start, and Claude
  Code doesn't ask first when a program runs it. Skel uses the model that you name, and doesn't warn you.
- [Fast mode](https://code.claude.com/docs/en/fast-mode) is always billed to credits, so Skel turns it off. It
  also keeps Claude Code from switching to another model.
- A long conversation uses up your limit faster. [Anthropic's
  page](https://code.claude.com/docs/en/model-config#extended-context) mentions no extra charge for it on a
  plan, except under model names that Skel doesn't accept. To keep conversations shorter, let Skel [compact
  earlier](context.md#change-when-skel-compacts).
- Skel accepts every Claude plan, even an Enterprise plan that is billed by use.

Claude Code may also use up the five-hour limit faster when a program runs it than in its own interface. Users
have [measured this](https://github.com/anthropics/claude-code/issues/97074), and Anthropic hasn't explained
it. As long as credits are off, that costs you time, but no money.

## Set it up

1. **Install Claude Code 2.1.355.** Skel works only with this version, and starts it from
   `~/.local/share/claude/versions/2.1.355`. If you already have Claude Code, run:

   ```sh
   claude install 2.1.355
   ```

   If not, run [Anthropic's installer](https://code.claude.com/docs/en/setup#install-a-specific-version):

   ```sh
   curl -fsSL https://claude.ai/install.sh | bash -s 2.1.355
   ```

   `claude` itself then stays at 2.1.355 until its next update. A newer version can stay beside it, but Claude
   Code may delete old versions when it updates. If Skel says that it could not find 2.1.355, run the command
   again.

2. **Sign in** with `claude auth login`. Every Claude plan works, but an API key or a Console account doesn't.
   Skel uses the login that Claude Code keeps, without reading it.

3. **Add the profile.** In the folder with Skel's source, copy the [example](claude.config.toml) into the Skel
   home, which is `~/.skel` unless you set `SKEL_HOME`:

   ```sh
   mkdir -p -m 700 ~/.skel
   cp -n docs/skel/claude.config.toml ~/.skel/
   ```

4. **Check that [usage credits](#usage-credits) are off**, then start Skel in your project:

   ```sh
   skel --profile claude --verified-credits-disabled
   ```

The [desktop window](desktop.md#providers) can do steps 2 and 3 for you, and asks about usage credits before
each session. `skel doctor` doesn't check Claude Code. To see how you are signed in, run `claude auth status`.

With the example profile, commands can read the project, but they can't change anything or use the network,
and Skel asks before each edit. Commands must never be able to read Claude Code's login, which on Linux is in
`~/.claude` and `~/.claude.json`, so Skel refuses a profile that lets them. That is also why you can't start
it in your home folder. Start at the top of your project, because with this profile Skel doesn't read the
[project instructions](sandbox.md#project-instructions) in folders above.

A Claude profile also doesn't start in these cases:

- `CLAUDE_CONFIG_DIR` is set, because Skel uses only the login in the usual place.
- `config.toml` in the Skel home has `model_catalog_json`, or settings for the Responses API such as
  `[responses]` or `model_verbosity`.
- Claude Code has an active plugin, other than the built-in security plugin that an organization can require.

It probably doesn't work on a network that needs a proxy either, since Claude Code doesn't get your proxy
settings.

### Run a task or resume

`skel exec` and `skel resume` need the option as well:

```sh
skel exec --profile claude --verified-credits-disabled "Read counter.py and explain increment"
skel resume --profile claude --verified-credits-disabled THREAD_ID
```

You can resume a session only with the same Claude account, organization, managed plugins and model, and with
the [other settings](README.md#resume-a-session) that it started with. Skel saves a fingerprint of the
account, without your email address or organization ID. `--confirm-legacy-route` doesn't work with a Claude
plan. If Skel has moved to another version of Claude Code since, it says so and continues.

Every terminal that opens a [background session](sessions.md#leave-a-session-running) needs the option too. An
older Skel can't open one, because it doesn't pass the option on.

### Choose a model

The example uses Haiku 5.5. You can set `model` to any Claude model, by its full name: `claude-sonnet-5-6`
works, `sonnet` doesn't. To use several, copy the profile, for example to `opus.config.toml`, change its
`model` and start it with `--profile opus`. Skel recognizes a Claude profile by
`model_provider = "claude_code"`, so each copy needs the option and gets the same checks. Leave the part under
`[model_providers.claude_code]` as it is.

The reasoning effort is medium. To change it, set `model_reasoning_effort` in the profile, or use `/effort`,
to `low` or `high`. Skel doesn't offer Claude's higher efforts, and never switches to another model or login
by itself.

| Model | Context window | Skel compacts at |
| --- | --- | --- |
| Haiku 5.5, Sonnet 5 to 5.6, Opus 4.8 to 5.6, Fable 5.2 | 976,000 tokens | 878,400 |
| Haiku 4.5, any `claude-sonnet-4*` model, and every model that Skel doesn't know | 176,000 tokens | 158,400 |

That is what Claude Code 2.1.355 accepts: the model's window, less 24,000 tokens for the answer. It was
measured with Haiku 5.5 and Sonnet 5.6, against a stand-in for the API. The other large ones were tried only
up to 800,000 tokens. If Claude still finds a conversation too long, Skel compacts it and tries again.

## How it works

Claude Code acts only as the model. Its own tools are off, and it loads no settings, hooks, MCP servers or
`CLAUDE.md` from the project. An `@file` in your message is just text to it. Claude gets Skel's tools through
the program's standard input and output, so no port is opened. A call waits while Skel asks for your approval
and runs it.

Skel's prompt replaces Claude Code's. Claude Code still adds a line for billing, a line that calls the model a
Claude agent, and a note on the environment and the date. The requests carry the name `skel`. Anthropic hasn't
said whether a program may set its own. `SKEL_CLAUDE_LABEL=off` leaves the one that Claude Code uses when a
program runs it, `sdk-cli`. You can't set any other name.

**Wrong calls.** Skel checks every call in an answer before it runs any: whether the arguments exist and have
the right type, and whether a patch can be read. If one is wrong, none runs. Claude is told why and answers
again in the same turn. You see the text of both answers but only the calls of the second, and the session
keeps the same. After a third wrong answer in a row, the turn ends.

**Thoughts.** You see summaries of what the model thinks. Skel saves them with the session, but never sends
them to a model. Claude Code keeps its own copy while it runs, and a new process starts without them. Thoughts
that come after an answer's text has started aren't shown.

**Processes.** One Claude Code process serves the whole conversation, including messages that you send while a
command runs. Skel starts another after you stop an answer, rewind, compact or resume, after a failed turn,
and when the effort or the tools change, for example when you turn off read-only in a session that started with
it. The new process gets the saved conversation as text and has no prompt cache, so its first answer probably
takes longer and uses more of your plan. Skel tells Claude Code not to save the conversation itself.

**Limits.** Each check before a start may take 10 seconds. During an answer, Claude Code may be silent for two
minutes, and otherwise for 30 seconds. One answer may have up to 64 calls and 1 MiB of text, and tool results
are capped at 500,000 characters (`tool_output_token_limit <= 100,000`) so Claude Code doesn't offload them to a
file Skel's tools can't serve.

**What ends a turn.** You see text as it is written, but Skel checks the whole answer before it runs a call.
Skel sets its own automatic retries to `0` on Claude plans so it never silently burns your five-hour or weekly quota.
It ends the turn, and the process, if an answer is cut off or comes from another model, or if Claude Code
retries a request, compacts the conversation or runs a hook by itself. The message says why, and what you can
do. If you sign in to another account meanwhile, Skel notices when it starts the next process.

## Check it offline

These tests cost nothing and never use your login. Run them in the folder with Skel's source:

```sh
(cd codex-rs && cargo build --locked -p skel --features claude-fixtures)
cp codex-rs/target/debug/skel codex-rs/target/debug/skel-fixture
python3 scripts/verify_skel_claude.py --binary codex-rs/target/debug/skel-fixture
(cd codex-rs && cargo build --locked -p skel)
```

They need a special build, which runs a stand-in for Claude Code. The copy keeps it, because the last command
puts the regular `skel` in its place.

The same build can run the real Claude Code, with a dummy key, a home folder without a login and a stand-in
for Anthropic's API on this machine:

```sh
python3 scripts/verify_skel_claude_cli.py --binary codex-rs/target/debug/skel-fixture \
  --cli ~/.local/share/claude/versions/2.1.355
```

This checks what Claude Code sends: the effort, the request for summaries of thoughts, Skel's error as the
result of a wrong call, and that the project's own Claude settings change nothing. Run it when Skel moves to
another version of Claude Code.

To test with your own account, **which uses up some of your plan**, check your usage credits and then use the
regular build:

```sh
python3 scripts/verify_skel_claude.py --binary codex-rs/target/debug/skel --live --verified-credits-disabled
```

It makes two small repairs in throwaway checkouts. In the first, Skel may edit the files without asking, and a
new process then resumes the session. In the second, the script approves only the one-line patch that it
expects. `--case ok` runs just the first, and `--model claude-sonnet-5-6` uses Sonnet instead of Haiku.

The [probe report](claude-probe.md) records the first experiments of 14 December 2026, and how billing was
checked then.
