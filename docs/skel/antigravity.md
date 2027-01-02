# Use your Google AI plan

Part of [Skel Documentation](README.md) · Next: [Unsloth Studio](studio.md)

With a Google AI plan, Skel can use Gemini's models without an API key on Unix systems (Linux and macOS). It does this through `agy`, the
command-line program of Google's Antigravity, which signs in and talks to Google. The prompt, the tools, the
sandbox, approvals and saved sessions stay Skel's.

**This is an experiment, and not supported in a release.** [What was tried](#what-was-tried) is little.

## Before you use it

- **Google's terms don't say whether this is allowed.** [They](https://antigravity.google/terms) permit running
  the unmodified program from another interface, with agents and MCP servers of your own. They forbid changing
  it, and using it as a mere model for another agent. Skel leaves out its whole prompt and its built-in tools,
  which the terms don't mention. Breaking them can get your access to Antigravity suspended.
- **Your code goes to Google:** your messages, the project's instructions, the descriptions of Skel's tools, and
  the files and command output that the model reads. Google may use it to improve its products, and people may
  read it, unless you turn that off in Antigravity's settings. Skel starts `agy` with telemetry off, which may
  not cover this.
- **Only a personal plan works**, free or paid. Other plans can bill for use, so Skel refuses them. With a personal
  one, `agy` can go on with AI credits once the quota is used up. Skel starts it with that setting off. Nobody has
  tried what happens at the end of the quota.

## Set it up

1. **Install `agy`** 1.6.7 or a later 1.6 version. The Antigravity desktop app alone doesn't have it:

   ```sh
   curl -fsSL https://antigravity.google/cli/install.sh | bash
   ```

2. **Sign in** with `agy login`. Skel uses the login that `agy` keeps, without reading it.

3. **Add the profile.** In the folder with Skel's source, copy the [example](antigravity.config.toml) into the
   Skel home, which is `~/.skel` unless you set `SKEL_HOME`:

   ```sh
   mkdir -p -m 700 ~/.skel
   cp -n docs/skel/antigravity.config.toml ~/.skel/
   ```

4. **Start Skel** in your project:

   ```sh
   skel --profile antigravity
   ```

The [desktop window](desktop.md#providers) does step 3 for you and shows the commands for the others.

Commands must never be able to read Antigravity's settings and login in `~/.gemini`, so Skel refuses a profile
that lets them. That is also why you can't start it in your home folder.

### Choose a model

Set `model` in the profile to `gemini-4-neon`, `gemini-4-carbon`, `gemini-helium` or `gemini-4-hydrogen`. Another
Gemini model works if `agy models` lists it, without the effort at the end of its name. Skel doesn't take the
Claude models and the orchestrators that Antigravity also has. The effort is medium. Change it with
`model_reasoning_effort` or `/effort`, to `low` or `high`.

Skel shows how much of the five-hour and the weekly quota is used. It asks `agy` for that about once a minute
while you work, which uses no model.

## What to expect

- **Long output comes in small parts.** `agy` cuts a tool result at 10,000 bytes, so Skel keeps to about 8,000.
  The model has to read a long file in more steps than elsewhere.
- **A tool whose name has over 55 characters is left out**, which can only be one of an MCP server.
- **Calls run one after the other**, also if the model sends several at once.
- **You can resume with another Google account**, and Skel doesn't notice, because `agy` doesn't say which one it
  uses.
- **Pictures don't work**, and neither does a network that needs a proxy.

## How it works

Skel starts `agy acp` in an empty folder in the Skel home, with a home of its own there that holds only what Skel writes: its prompt as an
agent without built-in tools, its tools as an MCP server, and credits off. So `agy` finds none of your rules,
hooks, plugins, skills and servers, nor the project's. When the session ends, the folder goes, and with it `agy`'s
copy of the conversation. If Skel is killed, the next session removes it. Only the question about the quota runs with your own settings.

Each call waits in `agy` until Skel has checked it, asked you if it has to, and run it in the sandbox. If a
call has invalid arguments or a patch that can't be parsed, Skel tells the model why and lets it retry in-step
(stopping the turn after three wrong answers in a row). If `agy` begins to use a tool that isn't Skel's, Skel
ends the turn and the process. Three harmless ones are left, for tasks and resources, of which there are none.
If Google asks you to verify your account, run `agy` directly once to complete verification.

Unlike with [Claude Code](claude-code.md#how-it-works), the loop is Antigravity's own: `agy` decides when to ask the
model again and handles its own retries (Skel itself sets its own automatic retries to `0` so it never silently burns quota).

| Model | Context window | Skel compacts at |
| --- | --- | --- |
| Known models (`gemini-4-neon`, `gemini-4-carbon`, `gemini-helium`, `gemini-4-hydrogen`) | 400,000 tokens | 360,000 |
| Any other `gemini-*` model that Skel doesn't know | 160,000 tokens | 144,000 |

Skel compacts before `agy`'s own ~512k auto-compaction kicks in, so Skel keeps control of the summary and session history.

A `/word` in your message stays text. `agy` would run it as a command, so Skel puts an invisible mark after the
slash, which the model doesn't get.

Skel starts a new process after a stop, a rewind, a compaction, a resume or a failed turn, and when the effort or
the tools change. It gets the saved conversation as text.

## What was tried

On 2 January 2027, with `agy` 1.6.7 on Linux, a personal login and Gemini Hydrogen at low effort:

- One repair in a small project: reading, a patch and a test run, all through Skel's tools. A hook of the project's
  didn't run.
- The same with rules and hooks planted beside the private folder, which were ignored, and with the project's
  instructions, which were followed.
- One resume, and a hard kill of Skel, after which `agy` was gone too.

Nobody has tried it on macOS, on larger work, with another model, without a keyring or at the end of the quota. In
the window, only the list of services was compiled and tested, and no session was opened.

The rest is tested against a stand-in for `agy`, which asks no model. Because `--features claude-fixtures`
builds a binary that cannot launch the real `agy` CLI, copy it aside or rebuild without the feature afterwards:

```sh
(cd codex-rs && cargo build --locked -p skel --features claude-fixtures)
cp codex-rs/target/debug/skel codex-rs/target/debug/skel-fixture
python3 scripts/verify_skel_antigravity.py --binary codex-rs/target/debug/skel-fixture
(cd codex-rs && cargo build --locked -p skel)
```
