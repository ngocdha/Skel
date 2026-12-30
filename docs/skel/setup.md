# Set up and check

Part of [Skel's guide](README.md).

Neither command sends a prompt, so neither uses a token. Neither contacts a hosted service or sends
a key. Requests to your own servers pass by any proxy and follow no redirect.

## `skel init`

Start your model server with a model loaded, then:

```sh
skel init
```

It looks on this device at the ports that llama.cpp (8080), Ollama (11434), LM Studio (1234),
vLLM (8000) and Unsloth Studio (8888) use, and writes `~/.skel/local.config.toml` with the model,
the address and the context size. Only you can read the file. Before it is kept, Skel loads it as
a session would.

| Option | What it does |
| --- | --- |
| `--profile NAME` | Writes `NAME.config.toml` instead |
| `--url URL` | Asks this server alone, on this device or at an address of your [own network](routes.md#a-server-on-your-network) |
| `--model ID` | Takes this model, when the server has several |
| `--force` | Replaces a profile that is there. The old one becomes `NAME.config.toml.old`, or `.old2` and so on if that is there |

The [desktop window](desktop.md#use) does the same with a click, and calls the profile `local-2` where
`local` is there.

With several models and no option that picks one, it asks. In a script it lists the options, writes
nothing and exits with 1.

- **No context size.** Not every server says it. The profile then leaves `model_context_window` out,
  and you should set it.
- **A key.** A server that wants one does not say what it has loaded, so name it with `--url` and
  `--model`. The profile names the variable that the key goes in.
- **Only Chat Completions.** The profile says `wire_api = "chat"`, and init tells you that this
  route is [experimental](routes.md#chat-completions). To find out, init sends the server a request
  without a body, which it can only refuse.

For a hosted service, copy a profile as in [Use DeepSeek](routes.md#use-deepseek).

## `skel doctor`

```sh
skel doctor
skel doctor --profile local
```

Each check is a line marked `ok`, `warning` or `failed`. The exit code is 1 if one failed.

| Check | Fails | Warns |
| --- | --- | --- |
| Home | Others can write to it | |
| Settings | A `*.toml` file has a mistake, a session would refuse a profile, or there is no profile | A hosted service's key also goes to another host |
| Sandbox | `bubblewrap` or macOS's `sandbox-exec` is missing, or a known problem stops it. On a Linux that it knows, doctor names the command that repairs it | |
| Your own servers | One does not answer | The model is not on its list, or its context size is not the profile's |
| Hosted services | The key's variable is not set | |
| Keys | | One is written into a settings file, or others can read `.env` or a login |

With `--profile` it asks only that profile's server, and still checks every file. "No known problem"
with the sandbox is not proof that it works: a session shows `sandbox: ok` by the same check.

A key belongs in an environment variable that the profile names as `env_key`. Of a key it finds,
doctor says the file, the setting and at most the last four characters.
