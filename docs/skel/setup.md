# Set up and check

Part of [Skel's guide](README.md).

`skel init` writes a profile for a model server that is already running. `skel doctor` checks your settings.
Neither sends a prompt or an API key, so they use no tokens, and neither contacts a hosted service. They
connect to your own servers directly, without a proxy, and don't follow redirects.

## `skel init`

Start your model server with a model loaded, then run:

```sh
skel init
skel --profile local
```

Skel looks for a server on this machine, at the usual ports of llama.cpp (8080), Ollama (11434), LM Studio
(1234), vLLM (8000) and Unsloth Studio (8888). It writes the model, the address and the context window to
`local.config.toml` in the Skel home, checks the result, and says what to do next. Only you can read the file.

| Option | What it does |
| --- | --- |
| `--profile NAME` | Writes `NAME.config.toml` instead |
| `--url URL` | Asks only this server, on this machine or [your network](routes.md#a-server-on-your-network) |
| `--model ID` | Uses this model, by the ID that the server has for it |
| `--force` | Replaces the profile if it exists. The old one is kept as `NAME.config.toml.old`, or `.old2` and so on |

- **Several models.** If a server says that only one of its models is loaded, `skel init` takes that one. If
  there is still a choice, it asks you. In a script it lists the options for each model instead, writes
  nothing and exits with 1.
- **An API key.** `skel init` sends no key, so a server that requires one doesn't tell it which models there
  are. Name the model yourself, with `--url` and `--model`. The output says which variable to put the
  [key](routes.md#api-keys) in.
- **No context window.** Not every server reports it, and some do so only once the model is loaded. Then set
  `model_context_window` in the profile yourself. Otherwise Skel may assume a wrong size, and a long session
  can fail.
- **No server found.** A server that is still loading its model doesn't count. Wait until it is ready and try
  again.
- **Only Chat Completions.** If the server doesn't have the Responses API, the profile says
  `wire_api = "chat"`. Support for [Chat Completions](routes.md#chat-completions) is experimental. To find out
  which API there is, `skel init` sends the server requests without any content, which no model can answer.

For a hosted service, write the profile yourself: see [Hosted service](routes.md#hosted-service) and [Use
DeepSeek](routes.md#use-deepseek). In the [desktop window](desktop.md#use) you can add a profile for either
kind with a click.

## `skel doctor`

```sh
skel doctor
skel doctor --profile local
```

Every check prints a line that starts with `ok`, `warning` or `failed`. The exit code is 1 if one failed. With
`--profile`, Skel asks only that profile's server, but still checks all settings.

| Check | Fails if | Warns if |
| --- | --- | --- |
| Skel home | other users can write to it | |
| Settings | a `*.toml` file isn't valid, Skel refuses a profile's provider, address, key variable, features or a value such as a limit, a site or the temperature, `default_profile` doesn't exist, or there is no profile | a hosted service's key variable is also used for another host |
| Sandbox | `bubblewrap` (Linux) or `sandbox-exec` (macOS) is missing, or Linux doesn't let bubblewrap work. For systems that it knows, doctor prints the command that fixes it | |
| Provider of each profile | the key variable isn't set, or a server of your own can't be reached | the server doesn't list the model, its context window isn't the profile's or is under 8,192 tokens, or it requires a key that the profile doesn't name |
| Stored keys | | a key is written into a settings file, or other users can read `.env` or a login |

Doctor also lists the environment variables that commands can't see because their names [look like
secrets](sandbox.md#secrets). If it finds a key in a file, it names the file and the setting, and shows at
most the key's last four characters.

A clean result doesn't cover everything:

- Hosted services aren't contacted, so doctor can't tell whether your key works. It doesn't check the login of
  a Claude or ChatGPT plan either.
- It doesn't check whether your server has the API that the profile names. If a session fails with 404, check
  `base_url`, or try `wire_api = "chat"`.
- It looks at your own files only. What a project or your organization's managed policy sets shows when a
  session starts, and so does a Claude or ChatGPT profile that lets commands read the login.
- For the sandbox, "no known problem" means that doctor recognized none. Commands can still fail in it. On
  macOS, doctor only checks that the program exists.
