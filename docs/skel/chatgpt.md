# Check a ChatGPT subscription

Part of [Skel's guide](README.md).

**This route is experimental.** It passed its live suite on macOS on
15 December 2026. The subscription used for testing has since ended, so
the route is covered by offline fixtures only and has never run on Linux.

The `chatgpt` provider uses OpenAI’s [open-source Sign in with ChatGPT
flow](https://developers.openai.com/siwc/token-sharing-open-source/sign-in).
Skel registers under its own name. If you used the preview device-code
login, sign in once in your browser. Skel leaves the old
`chatgpt-auth/auth.json`, other profiles and stock Codex alone. It cannot
reuse the old grant.

Use a private Skel home outside the checkout. Unset `OPENAI_API_KEY`,
`CODEX_API_KEY`, `CODEX_ACCESS_TOKEN`, workload identity settings and
endpoint overrides, including any in the Skel home’s `.env`. No model
configuration is needed for login. Local login and network restrictions apply.
A policy requiring a specific workspace ID blocks this flow because the
open-source grant does not expose a comparable workspace ID.

```sh
"$agent" --profile chatgpt login
"$agent" --profile chatgpt login status
"$agent" --profile chatgpt login verify
```

Choose the account and workspace in your system browser. Review Skel’s
request for ChatGPT plan access. The browser returns to a temporary
listener on `127.0.0.1`. Keep browser links and callback URLs private.
Skel validates the signed ID token and checks the plan permission granted
by the token endpoint. Signing in can succeed with plan usage disabled.

- `login status` lists local account labels and marks the selected one
  with `*`. It checks saved authorization and expiry offline.
- `login --account work` registers a separate account or workspace under
  the label `work`, or reauthorizes the saved registration. A successful
  sign-in selects that label. Use `login --account work --consent` to
  request plan permission again after declining it.
- `login verify` renews a token near expiry and checks access to
  [the public model catalog](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference).
  It uses the selected grant for `GET https://api.openai.com/v1/models`.
  It sends no prompts and never falls back to a key.
- `"$agent" --profile chatgpt logout` attempts remote revocation and clears
  the selected account’s local tokens. Add `--account work` to target a
  label. If revocation cannot be confirmed, or the login has no refresh token
  to revoke, Skel says so. Then disconnect Skel in ChatGPT Settings.

Skel stores a stable host ID, registrations and tokens in
`$SKEL_HOME/chatgpt-auth/siwc.json` (default `~/.skel/chatgpt-auth/siwc.json`).
It locks the store during updates and replaces the file atomically with
owner-only permissions. [Sign-out retains the registration and host ID](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions)
for future sign-ins. Do not copy this file to another machine.

**`login verify` exits 1 even after a successful browser billing check.**
The catalog confirms plan access. It does not report the saved spending
controls. Skel requires separate confirmation before accepting a prompt.

## Check spending controls on a personal plan

For the account used to sign in to Skel, open
[ChatGPT Settings → Usage](https://chatgpt.com/settings/usage). Under
**Connected App Limits**, confirm that Skel can use plan limits and
read its saved weekly limit.
Check the separate preference for allowing apps to use credits after
included usage runs out.

- A weekly limit below 100% prevents Skel from using credits.
- At 100%, verify that app credit use is explicitly off. If the preference
  is on or unavailable, leave billing unverified.
- A zero credit balance or disabled automatic purchases alone cannot
  establish that credit spending is disabled.

These [OpenAI spending controls](https://help.openai.com/en/articles/20001542-using-your-chatgpt-plan-in-other-apps-and-sites)
apply to personal plans. Business workspaces have separate permissions.
Recheck the selected account and saved settings before a live run.
Skel does not store a browser check as authorization for future requests.

## Run with ChatGPT

Use this route only for projects approved for hosted processing. Skel
sends the conversation, instructions, tool schemas and results to OpenAI.
Install [chatgpt.config.toml](chatgpt.config.toml) in your Skel home and
start in the repository root so the sandbox can read project instructions.
The example uses `gpt-5.6-luna` at low effort, reads the workspace and
asks before editing. Choose a visible model from `login verify` if needed.
Skel knows a ChatGPT profile by `model_provider = "chatgpt"`, not by its file's name, so
you can have several, each with its own model. One login serves them all.
An older Skel cannot join a running session of such a profile: it does not pass on the flag below.
A policy that exposes the ChatGPT credentials to tools is rejected.

After [checking spending controls](#check-spending-controls-on-a-personal-plan),
pass the active label from `login status` on each launch. This flag confirms
you verified included-only usage for that account. It cannot change or
monitor the settings. Stop and recheck if the account or controls change.

```sh
cp -n docs/skel/chatgpt.config.toml "${SKEL_HOME:-$HOME/.skel}/chatgpt.config.toml"
"$agent" --profile chatgpt --verified-chatgpt-account default
"$agent" --profile chatgpt --verified-chatgpt-account default exec "Read counter.py and explain increment"
"$agent" --profile chatgpt --verified-chatgpt-account default resume THREAD_ID
```

Skel checks the model against the selected grant on each launch. It
streams `POST https://api.openai.com/v1/responses` with `store=false`
and local history. It disables redirects, automatic retries and key
fallback. If the plan or app reaches a limit, check Usage before resuming.
Launch refreshes a token with less than 15 minutes left. During the
session Skel gets its bearer by rerunning itself as the hidden
`skel --profile chatgpt session-token --account LABEL` command, which
prints the saved token, refreshing it first under the credential lock when
less than 15 minutes are left. The session reruns it every 5 minutes and
once after a 401, then retries that request once. A second 401 ends the
turn. Concurrent requests and processes wait for the lock and reuse one
refresh, so the single-use refresh token is spent once. A 401 for a token
the server revoked early is not repaired until it nears expiry; sign in
again. Resume requires the same
registration, subject, account label, model, working directory and tool
policy. A legacy thread without a route cannot be resumed here.

Run [the TLS fixtures](../../scripts/verify_skel_chatgpt.py) offline with
`python3 scripts/verify_skel_chatgpt.py --binary "$agent"`. For the live
suite, use a signed-in test home with no existing `chatgpt.config.toml`
and append `--live --verified-chatgpt-account default` after verifying the
account. The suite creates and removes a temporary profile, keeps local
sessions and consumes included usage. It never overwrites an existing profile.
