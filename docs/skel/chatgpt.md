<a id="check-a-chatgpt-subscription"></a>

# Use your ChatGPT plan

Part of [Skel Documentation](README.md) · Next: [Claude Plan (Claude Code)](claude-code.md)

With a ChatGPT plan, Skel can use OpenAI's models without an API key. You sign in with your browser, through
OpenAI's [sign-in for open-source apps](https://developers.openai.com/siwc/token-sharing-open-source/sign-in),
and Skel sends its requests to OpenAI directly.

**This is an experiment.** It was tested with a real account only once, on macOS on 15 December 2026, with
`gpt-5.6-luna`. That subscription has ended, so since then there have been only [offline
tests](#check-it-offline). Nobody has used it with a real account on Linux.

## What goes to OpenAI

Skel sends the conversation, the project's instructions, the descriptions of its tools, and the files and
command output that the model reads. It asks OpenAI not to store the answers, and keeps the history on your
machine. Use a ChatGPT plan only for projects that you may send to a hosted service.

<a id="check-spending-controls-on-a-personal-plan"></a>

## Spending controls

When the use that your plan includes runs out, ChatGPT can go on and spend credits. **Skel can't check whether
it may, and doesn't notice if it does.** Only the settings in ChatGPT protect you, so check them before every
start:

1. In ChatGPT, open [Settings → Usage](https://chatgpt.com/settings/usage) with the account that you use in
   Skel.
2. Under **App limits**, find Skel, check that it may use your plan, and look at its weekly limit. Below 100%,
   Skel can't spend credits.
3. If the limit is 100%, check that the setting that lets apps use credits is off. If it is on, or you can't
   find it, set a limit below 100%.

A credit balance of zero is no protection by itself, and neither is switching off automatic purchases.

These are [OpenAI's
rules](https://help.openai.com/en/articles/20001542-using-your-chatgpt-plan-in-other-apps-and-sites) for
personal plans. In a Business workspace the admins decide which apps may use the plan, and members who are
billed by use pay credits for every request.

With the option `--verified-chatgpt-account LABEL` you tell Skel that you have checked this account. It counts
for one run, and without it a ChatGPT profile doesn't start. If you change the account or its settings while
Skel runs, stop and check again.

## Set it up

1. **Sign in:**

   ```sh
   skel --profile chatgpt login
   ```

   Choose the account and the workspace in your browser, and allow Skel to use your ChatGPT plan. You have ten
   minutes. `login` must be run in an interactive terminal (not from a script), and the browser has to run on
   the same machine, because it returns to a temporary address there. Don't share the links of this sign-in.

2. **Check that the plan can be used:**

   ```sh
   skel --profile chatgpt login verify
   ```

   This asks OpenAI which models your account has, and sends no prompt. **It always exits with 1, even if
   everything is fine**, because Skel can't check the spending controls.

3. **Add the profile.** In the folder with Skel's source, copy the [example](chatgpt.config.toml) into the
   Skel home, which is `~/.skel` unless you set `SKEL_HOME`:

   ```sh
   cp -n docs/skel/chatgpt.config.toml ~/.skel/
   ```

   It uses `gpt-5.6-luna` at low effort. If your account doesn't have that model, set `model` to one that
   `login verify` lists.

4. **Check the [spending controls](#spending-controls)**, then start Skel in your project:

   ```sh
   skel --profile chatgpt --verified-chatgpt-account default
   ```

   `default` is the label of your account, unless you [chose another](#accounts).

The [desktop window](desktop.md#providers) can do steps 1 and 3 for you, and asks about the spending controls
before each session.

With the example profile, commands can read the project, but they can't change anything or use the network,
and Skel asks before each edit. Commands must never be able to read your saved login, so Skel refuses a
profile that lets them. That is also why you can't start it in your home folder, or in another one that
contains the Skel home. Start at the top of your project, because with this profile Skel doesn't read the
[project instructions](sandbox.md#project-instructions) in folders above.

<a id="run-with-chatgpt"></a>

### Run a task or resume

```sh
skel exec --profile chatgpt --verified-chatgpt-account default "Read counter.py and explain increment"
skel resume --profile chatgpt --verified-chatgpt-account default THREAD_ID
```

Skel recognizes a ChatGPT profile by `model_provider = "chatgpt"`. Leave `[model_providers.chatgpt]` untouched
(Skel rejects modified URLs, keys, or auth settings there). You can have several profiles, each with its own
model, and one login serves them all. Each of them needs the option on every start. So does every terminal
that opens a [background session](sessions.md#leave-a-session-running), and an older Skel can't open one,
because it doesn't pass the option on.

You can resume a session only with the same ChatGPT account, label and model, and with the [other
settings](README.md#resume-a-session) that it started with. `--confirm-legacy-route` doesn't work with a
ChatGPT plan.

### If Skel refuses to start

Skel uses your plan only if no other key, address or login could take its place. It names what is in the way:

- One of the variables `OPENAI_API_KEY`, `OPENAI_BASE_URL`, `OPENAI_API_BASE`, `CODEX_API_KEY` and
  `CODEX_ACCESS_TOKEN`, one that changes how Codex signs in, or one for a workload identity. Those that start
  with `OPENAI_` also count if they are in `.env` in the Skel home.
- `openai_base_url` or `chatgpt_base_url` in `config.toml` in the Skel home, or another
  `cli_auth_credentials_store` than `"file"`.
- A setting or a managed policy that forbids signing in with ChatGPT, or that requires a certain workspace,
  because Skel can't tell which one a login belongs to. Managed network rules apply to the sign-in too.

## Accounts

These commands all start with `skel --profile chatgpt`:

| Command | What it does |
| --- | --- |
| `login --account work` | Signs in to another account or workspace, which you call `work`, or signs in to it again. It is then the one in use |
| `login --account work --consent` | Asks once more for permission to use the plan, for example after you declined it |
| `login status` | Lists your accounts, with a `*` at the one in use, and shows whether its login has expired. It doesn't contact OpenAI, and exits with 1 if you are signed out |
| `login verify` | Asks OpenAI for the account's models, as above |
| `logout` | Removes the login from this machine, and asks OpenAI to end it |

`login status`, `login verify` and `logout` take `--account LABEL` too (1–48 ASCII letters, digits, `-`, or `_`).
Without it, they apply to the account in use. `--consent` can only be used with `login` for an existing account
label (it is rejected with `status`, `verify`, or a brand-new label).

- You can be signed in without having allowed Skel to use the plan. Then no session starts.
- To switch accounts, sign in again with the other label. Sessions that are running with the first one then
  fail at their next check of the login.
- If OpenAI doesn't confirm that a login has ended, `logout` says so. Then disconnect Skel in ChatGPT, under
  **Settings → Security and login → Sign in with ChatGPT**.
- Skel neither uses nor changes Codex's own login. Skel's first logins, with a device code, no longer work, so
  sign in again.

Your logins are in `chatgpt-auth/siwc.json` in the Skel home, with a random ID for this Skel home and the
labels of your accounts. A login contains your name and email address. Only you can read the file—Skel refuses
to run if `chatgpt-auth/` is a symlink or wider than `0700`, or if `siwc.json` / `siwc.lock` is a symlink,
hard-linked, or wider than `0600`. Don't copy it to another machine. After `logout`, the ID and the label [stay
for the next sign-in](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions).

Only one Skel at a time can use this file. While a sign-in waits for your browser, other commands and new
sessions fail at once, and a running session that needs the login waits up to 40 seconds before it fails.

## How it works

At each start, Skel asks OpenAI for the [models of your
account](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference) and stops if the
profile's model isn't among them. Requests go to `https://api.openai.com/v1/responses`. Skel follows no
redirect and never switches to a key or another account. It doesn't repeat a failed request, unless OpenAI
rejected the login.

When your plan or Skel's weekly limit is used up, the message may only say that OpenAI is busy or limits your
requests. Look at **Settings → Usage** in ChatGPT before you continue.

A login holds a token that runs out, and Skel renews it when less than 15 minutes are left. It checks this at
the start, and then before a request if the last check was more than five minutes ago. For this, a session
runs `skel --profile chatgpt session-token`, a hidden command that prints the token (with a 90-second timeout). If OpenAI rejects the
token, Skel runs the command once more and repeats the request once. If that fails too, the turn ends. If
OpenAI cancelled the token early, Skel can't replace it, and you have to sign in again.

## Check it offline

This test runs against a stand-in for OpenAI on this machine. It costs nothing and never uses your login. Run
it in the folder with Skel's source:

```sh
python3 scripts/verify_skel_chatgpt.py --binary codex-rs/target/debug/skel
```

To test with your own account, **which uses up some of your plan**, check the spending controls and then run:

```sh
python3 scripts/verify_skel_chatgpt.py --binary codex-rs/target/debug/skel \
  --live --verified-chatgpt-account default
```

The script adds a `chatgpt.config.toml` of its own to the Skel home and removes it at the end. It stops if
there is one already. So if you followed the setup above, use a second Skel home: set `SKEL_HOME` to an empty
folder outside your projects, and sign in there first. The sessions stay in that Skel home.
