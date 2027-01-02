# Model providers

Part of [Skel Documentation](README.md) · Next: [Sandbox and Secrets](sandbox.md)

A **provider** is the local server, LAN machine, hosted API, or subscription plan that runs your model. Your [profile](README.md#profiles) selects one. With every request, Skel sends the conversation, your instructions, the folder path, the date/time zone, and any files or command output the model read—so your choice of provider determines both **privacy** and **cost**.

## Choose a provider

| Provider | Your code goes to | Cost | Start with |
| --- | --- | --- | --- |
| [Local server](#local-server), such as llama.cpp, Ollama, LM Studio, vLLM or [Unsloth Studio](studio.md) | This machine | None | `skel init` |
| [Server on your network](#a-server-on-your-network) | That machine. **Over plain HTTP, others on the network can read it all** | None | `skel init --url URL` |
| [DeepSeek](#use-deepseek) | DeepSeek | **API charges** | The example profile |
| [Another hosted service](#hosted-service) with a Responses or Chat Completions API | That company | **Usually API charges** | A profile that you write |
| [ChatGPT plan](chatgpt.md) or [Claude plan](claude-code.md), both experimental | OpenAI or Anthropic | Part of your plan. On every run you confirm that nothing extra can be charged | Their own pages |
| [Google AI plan](antigravity.md), experimental | Google | Part of your personal plan. Skel turns off the setting that spends AI credits | Its own page |
| `openai`, built in and experimental | OpenAI | **API charges** | A login in `auth.json` in the Skel home |

Local servers with the Responses API and DeepSeek have been tested the most. The built-in `openai` provider
has been tested only against stand-ins since 16 December 2026. [Where Skel stands](status.md) lists what was
tried and what never was.

Skel itself sends your code only to the provider. Commands that you allow to use the network, MCP servers and
[another machine for commands](#run-commands-on-another-machine) can still take it elsewhere.

Skel tells your own servers and hosted services apart by their address:

- **Local server:** `http://localhost`, `http://127.0.0.1` or `http://[::1]`, with a port.
- **Server on your network:** `http://` or `https://` with a private IP address and a port.
- **Hosted service**, such as DeepSeek: `https://` with a host name that has a dot in it, and a variable for
  the API key.

Any other address is refused. You can choose the provider's name, except for `openai`, `chatgpt`,
`claude_code`, `antigravity`, `ollama` and `lmstudio`, which are reserved. For Ollama, use a name such as `local`. A
[project's settings](sandbox.md#project-settings) can't change the provider, its address, the model or the
context window.

`wire_api` says which API the server has: `"responses"`, which is the default, or `"chat"` for Chat
Completions. If the server has both, use Responses, because support for [Chat Completions](#chat-completions)
is experimental.

<a id="servers-on-this-machine"></a>

## Local server

Start your server with a model loaded, then:

```sh
skel init
skel --profile local
```

`skel init` finds the server and writes the profile. [Setup](setup.md#skel-init) says what it does if there
are several models or the server requires a key. You can also write the profile by hand, starting from
[`local.config.toml`](local.config.toml).

- **Context window.** Set `model_context_window` to the size that the server was started with. Even 8,192
  tokens leave little room for work, so 32,768 is better. When a session starts, Skel asks the server for its
  size, and warns you if the profile has a larger one or none. It can't do that if the server requires a key.
- **Address.** It needs `http://` and a port other than 80. Use `localhost`, not the address that this machine
  has on your network.
- **Connection.** Skel connects directly. It ignores proxy settings and refuses redirects.
- **Key.** If the server requires one, name a variable for it, as described under [API keys](#api-keys).
- **Cloud models.** Some local servers can pass a request on to a hosted service. Skel refuses model names
  that say so: those that end in `:cloud` or `-cloud`, or start with `cloud/`. It can't notice a server that
  does it under another name.

Skel doesn't guarantee an air gap, and none of this keeps the rest of your machine offline. On macOS, [network
checks](device-nanbeige.md#device-network-checks) found no connection from Skel to anywhere but the model
server, in a few short runs.

In tests, one small model sometimes edited files when it was only asked to look. Add
[`--read-only`](exec.md#read-only) if nothing should change. Skel's own tests with a local model use
[Qwen3.5-4B](device-qwen.md).

## A server on your network

> [!WARNING]
> **Over plain HTTP, anyone on that network can read the conversation, the code in it, and your API key.** Skel warns you each time a session starts, but `skel init` and `skel doctor` do not mention it. Use plain HTTP only on a network you trust.

For a model on another machine of yours, such as a GPU box, give its IP address and port:

```sh
skel init --profile gpu --url http://192.168.1.20:8080
skel --profile gpu
```

This is the part of the profile that names the server:

```toml
[model_providers.gpu]
name = "GPU box"
base_url = "http://192.168.1.20:8080/v1"
wire_api = "responses"
# env_key = "GPU_BOX_KEY"   # only if the server requires a key
```

- The address must be in 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 169.254.0.0/16, 100.64.0.0/10 or fc00::/7.
  Skel refuses public addresses. It also refuses `fe80::` addresses, because a URL can't hold their zone, and
  port 80 for HTTP or 443 for HTTPS, because a URL drops them.
- Write the IP address, not a host name. Over HTTP Skel refuses names, since a name can lead anywhere. Over
  HTTPS, a name with a dot in it, such as `https://gpubox.lan:8443/v1`, counts as a [hosted
  service](#hosted-service).
- `https://` with an IP address works if this machine trusts the server's certificate.

Everything else is as for a local server: Skel connects directly and checks the context window at each start.
`/status` says that the model is on another machine, and so does `thread.started` in the [JSON
output](exec.md#unattended-runs).

## Hosted service

**Your code goes to that company, and requests can cost money.** So Skel never picks a hosted service just
because it is your only profile: name it with `--profile`, or make it the [default](README.md#profiles). Set a
[limit](exec.md#limits) before you leave a session unattended.

```toml
# ~/.skel/example.config.toml
model = "the-model-id"
model_provider = "example"
model_context_window = 131072    # leave this out if Skel knows the model
sandbox_mode = "workspace-write"
approval_policy = "on-request"

[model_providers.example]
name = "Example"
base_url = "https://api.example.com/v1"
env_key = "EXAMPLE_API_KEY"
wire_api = "responses"           # or "chat"
```

1. Write the profile. `base_url` is the address from the service's documentation, without `/responses` or
   `/chat/completions` at the end. Some models are [known to Skel](#models-that-skel-knows), with their
   context window.
2. Set the variable that `env_key` names to your [API key](#api-keys).
3. Run `skel doctor --profile example`. It checks the provider's settings and that the key is set, but doesn't
   contact the service.
4. In your project's folder, run `skel --profile example`.

If you start from the DeepSeek example, check `model_reasoning_effort` for a Chat Completions service: a server
that doesn't know the field may refuse every request. Skel itself refuses `model_reasoning_summary`,
`model_verbosity`, `service_tier` and `[responses]` there.

Requests go through `HTTPS_PROXY` if it is set. Skel refuses redirects. Only DeepSeek has been tested with a
real key. Nobody has tried another company's API, or any hosted service over Chat Completions.

**Claude through OpenRouter.** OpenRouter [caches Claude's
prompts](https://openrouter.ai/docs/guides/best-practices/prompt-caching) only if a request asks for it. So Skel
sends `cache_control` to `openrouter.ai` if the model's ID starts with `anthropic/`, with either API. No other
service or model gets this field. Reading from the cache costs a tenth of the input price, and writing to it a
quarter more than input. A [spending limit](exec.md#limits) counts both. So far this has only been tested with a
stand-in. To see whether it works, run
[`scripts/check_openrouter_cache.py`](../../scripts/check_openrouter_cache.py) with your key in
`HOSTED_RESPONSES_API_KEY`. It sends two small requests, which can cost at most $0.10 together. With `--dry-run`
it sends nothing.

<a id="choose-hosts-on-openrouter"></a>

**Choose who runs the model on OpenRouter.** OpenRouter passes each request on to one of the companies that run
the model. They can differ in speed, in what they keep of your data, and in how well they cache. In your profile
you can say which ones it may use, by the names that it gives them:

```toml
[skel.openrouter]
only = ["moonshotai", "fireworks"]   # no others
# ignore = ["modal"]                 # or: any but these
```

If none of them is available, the request fails. This works only with a `base_url` at `openrouter.ai`, and a
project can't set it.

Over Chat Completions, Skel also sends OpenRouter the session's ID, so that it can keep the session with one
company, which then has the conversation in its cache. Over the Responses API, `prompt_cache_key` does that. In 30
runs with Kimi K3.2 Flash, before Skel sent the ID, 57% of the requests that moved to another company found less in
the cache than the one before. Of those that stayed, it was none at Moonshot AI, 6% at Fireworks and 34% at Modal.
What the ID changes has not been measured.

Profiles from before 27 December 2026 may call the provider `hosted_responses` or `hosted_chat`, with the
variable `HOSTED_RESPONSES_API_KEY` or `HOSTED_CHAT_API_KEY`. They still work. Don't rename the provider or
the variable in them, because their saved sessions can only be resumed under the same names.

## Use DeepSeek

**This sends your code to DeepSeek and costs money.**

1. From the root of Skel's repository, copy the [example profile](deepseek.config.toml) into the Skel home,
   which is `~/.skel` unless you set `SKEL_HOME`:

   ```sh
   mkdir -p -m 700 ~/.skel
   cp -n docs/skel/deepseek.config.toml ~/.skel/
   ```

2. Enter your API key. These commands don't show it or save it in your shell's history:

   ```sh
   # zsh
   read -s "DEEPSEEK_API_KEY?DeepSeek API key: " && export DEEPSEEK_API_KEY
   # bash
   read -rsp "DeepSeek API key: " DEEPSEEK_API_KEY && export DEEPSEEK_API_KEY
   # fish
   read -s -x -g -P "DeepSeek API key: " DEEPSEEK_API_KEY
   ```

3. In your project's folder, run `skel --profile deepseek`.

[Repairs and resumes](deepseek-verification.md) with this profile have passed on macOS and Linux. DeepSeek
keeps no conversation between requests, so Skel sends all of it each time, including the model's thinking. It
leaves out the installation ID and Git details that Codex sends to OpenAI.

**Long sessions cost more per request.** Skel knows that the model can hold 1,048,576 tokens, and
[compacts](context.md#when-the-context-fills) at 943,718. These are the input costs of one request at the
off-peak prices of 21 December 2026, $0.003 per million cached tokens and $0.15 per million others:

| Tokens in the request | From DeepSeek's cache | Not cached |
| ---: | ---: | ---: |
| 200,000 | $0.0006 | $0.03 |
| 900,000 | $0.0027 | $0.135 |

To compact earlier, uncomment `model_auto_compact_token_limit = 244800` in the profile. That also leaves more
room for a long answer, because input and output share the window.

- `model_reasoning_effort` can be `none`, `low`, `high` or `max`. DeepSeek [explains
  them](https://api-docs.deepseek.com/guides/thinking_mode/).
- DeepSeek ignores the temperature unless you turn thinking off with `none`.
- The model can look at images with `read`. DeepSeek [documents
  this](https://api-docs.deepseek.com/guides/responses_api/), but nobody has tried it with Skel.

<a id="keys-charges-and-time-limits"></a>

## API keys

A profile names the environment variable that holds the key, as `env_key`. Skel refuses a key that is written
into the profile itself.

You can export the variable in your terminal, or put a line such as `DEEPSEEK_API_KEY=…` into `.env` in the
Skel home. **If `.env` has the variable, that value wins** over the one in your terminal, so change it there.
Skel reads keys only when it starts. Keep the file private with `chmod 600 ~/.skel/.env`. [Sandboxed commands
can't read it](sandbox.md#secrets).

- **Use a separate variable for each service.** Skel refuses names that it knows to belong to another service,
  such as `OPENAI_API_KEY` or `ANTHROPIC_API_KEY`. If another of your profiles uses the same variable for a
  different host, Skel warns you when the session starts, because one company's key may be going to the other.
- **Local servers and servers on your network** are stricter: Skel doesn't start if another profile uses the
  variable for a different host, or if a profile that it can't read may do so. Servers on the same machine can
  share a variable, whatever their ports.
- **Commands never see these keys.** A variable that any of your profiles names as `env_key` is removed for
  every command, also outside the sandbox, and for your `alert_command` and `ssh`. So don't choose a variable
  that your commands need. If a profile isn't valid TOML, Skel can't tell which variable it names.

## When a server is busy

If a request fails for a reason that may pass, Skel waits and tries again, by default up to four times. The
interface counts down, as in `api.example.com is busy · retrying in 28s (1/4)`. Esc stops the wait. In
`skel exec`, so do Ctrl-C, SIGTERM and SIGHUP. The session is saved either way, and the model isn't told that
you stopped.

| What happened | What Skel does |
| --- | --- |
| The server says how long to wait, with `Retry-After` or `retry-after-ms` | Waits that long, up to five minutes. If it asks for more, the turn ends and the error says when to try again |
| A 429, a 5xx or an overload, without a time or with one that has passed | Waits about 1, 2, 4, 8, 16 and then 30 seconds. Four retries take about 15 seconds in all |
| The connection fails, breaks or times out | Tries again after 0.2 seconds, then waits twice as long each time |
| Your own server is [silent for too long](#silence) before it answers | Ends the turn |
| The request is refused with 400, 401, 402, 403, 404 or 422 | Ends the turn |
| Your quota, plan, spending limit or balance is used up | Ends the turn, whatever the status |

A message that only says "quota" can mean a limit per minute, so Skel retries it. OpenAI's code
`insufficient_quota` ends the turn, even though Alibaba Cloud also uses it for a limit per minute.

To allow more retries, raise both `request_max_retries` and `stream_max_retries` in the provider's table. The
smaller one counts, up to 100. With 6 for both, Skel waits about a minute in all. Skel itself sets both retry
counts to `0` on ChatGPT, Claude, and Google AI (Antigravity) subscription plans so it never silently burns
your plan quota (with Antigravity, `agy` still manages its own internal retries).

**An unattended run is more patient,** because nobody is there to try again later. After a 429, a 503, a 529 or
an overload, [`skel exec`](exec.md#unattended-runs) retries up to eight times, which takes about two minutes. It
never comes back sooner than the server asks. If the server asks for less than the times in the table, Skel
waits as long as they say. If you set either number of retries, that holds instead.

**If an answer breaks off,** Skel asks for it again. It uses an answer only once all of it has arrived, so
nothing has run and nothing is saved. What you saw of it goes, and the model writes it anew. You may pay for the
lost part too. With Chat Completions, Skel does this at most three times for one answer, and it doesn't retry if
the server reports an error after its first output.

<a id="silence"></a>**If the server goes silent**, Skel waits five minutes for a response to start, or 30 if the
server is your own, and five between any two pieces of it. `stream_idle_timeout_ms` in the provider's table
changes both times. A long answer is never cut off for being long. Keep-alive messages count as a sign of life:
DeepSeek [sends them](https://api-docs.deepseek.com/quick_start/rate_limit) for up to ten minutes while a request
waits in its queue. But if nothing else arrives for six times the limit, 30 minutes by default, the turn ends with
`no event for 1800s, only keep-alive bytes`, and Skel doesn't retry.

**Your own server** has more time to start because many say nothing while they read a long conversation. The
interface shows how long nothing has come. After 30 minutes the turn ends, and Skel doesn't send the conversation
again by itself: the server would start over. If yours needs longer, set `stream_idle_timeout_ms` to a higher
number, such as `3600000` for an hour, and resume the session. If the connection closes, the wait ends at once. A
server that [reports its progress](#what-your-own-server-is-sent) has five minutes from one report to the next.

## Run commands on another machine

Commands, reads and edits normally happen on this machine. To have them happen on another one, such as a
remote development machine, name it in `environments.toml` in the Skel home:

```toml
default = "devbox"

[[environments]]
id = "devbox"
program = "ssh"
args = ["devbox", "skel", "exec-server"]
```

That machine needs Skel too, and the project at the same path. The connection to the model, its key, your
approvals and the saved session stay here. The sandbox runs there.

- A session uses only the machine named as `default`, so no command or edit touches this one. Without that
  line, everything stays on this machine. You can only resume the session with the same machine.
- The interface says where commands run. Its Git line and the `@` file list still show the folder on this
  machine.
- Instead of `program` you can give a `url` with a `ws://` or `wss://` address. The variable
  `CODEX_EXEC_SERVER_URL` does the same if there is no `environments.toml`.

To run all of Skel on the other machine, use [`--ssh`](sessions.md#work-on-another-machine).

This has never been tried between two real machines. The [test](../../scripts/verify_skel_remote.py) uses one
machine for both parts, and keeps the project's files from the Skel that runs the session.

## Chat Completions

Support for Chat Completions is experimental. Repairs with local models have passed, and [one small
session](status.md#tested-with-real-models) with DeepSeek V4.1 Flash through OpenRouter. To change
between the two APIs, start a new session. Skel doesn't switch by itself.

**What Skel sends.** Each request goes to `/chat/completions` under the base URL, with the whole conversation
as text and the tools as functions. `apply_patch` is a function that takes one string, `patch`. Skel doesn't
send `parallel_tool_calls`. It asks for token counts. If your server refuses
that, [turn it off](context.md#token-counts-on-chat-servers).

**Images.** `read` can open a picture if the [model accepts them](#models-that-skel-knows). Many servers take
only text as a tool's result, so the picture follows in a message with the role `user`, marked as put there by
Skel. A request carries at most 16 MiB of pictures. Beyond that Skel leaves out the oldest, with a note in
their place. One picture has been read this way by a hosted model.

**Reasoning effort.** If the profile sets `model_reasoning_effort`, Skel sends it as `reasoning_effort` with
every request, summaries included. Without the setting it sends none, and `/effort` offers nothing to choose.

**What the server has to do.** It streams a single answer as `text/event-stream`, finishes it with `stop` or
`tool_calls`, and sends `[DONE]`. Every tool call has its own ID, an index, a name, and arguments that form a
JSON object. If they don't and Skel can't [mend them](#slips-in-arguments), the turn ends. Fields that Skel
doesn't know are ignored. Token counts can come at any point, and the last report counts. If its numbers don't
add up, Skel uses the larger total and compacts a little earlier. It finds the cached tokens under
`prompt_tokens_details.cached_tokens`, or else `prompt_cache_hit_tokens`, `cached_tokens` or
`cache_read_input_tokens`.

**Thinking.** Skel shows and saves thoughts that arrive as `reasoning_content` or `reasoning`. It sends each
one back with its answer, under the same name, also after you resume. DeepSeek [refuses requests with
tools](https://api-docs.deepseek.com/guides/thinking_mode) that leave them out. This has been tested with
stand-ins, with Qwen3-4B on a local llama.cpp, and once through OpenRouter. Thoughts that arrive after
the answer's text has started are dropped. Sessions from before 31 December 2026 don't record the name, so
their older thoughts aren't sent back. You can turn thinking off only on your own server, with
[`thinking = false`](#sampling).

**When a response is damaged,** the turn ends with `Incomplete response returned` and the reason, and none of
its calls run. This happens if:

- the stream ends after its finish reason but without `[DONE]`, or a part of it can't be read. If it breaks
  off earlier, Skel [retries](#when-a-server-is-busy)
- it holds more than one choice, a whole `message`, a refusal, an old-style `function_call`, or a role other
  than `assistant`
- the finish reason doesn't fit, such as `stop` with a call still open, `tool_calls` without a call, or one
  that Skel doesn't know
- the answer is [empty](#empty-answers) for the second time in a row
- a call has no index, ID, name or arguments, two calls share an ID, or the calls aren't numbered from 0
  without gaps
- anything follows the finish reason, or the response's ID changes
- a field that Skel needs has the wrong type or appears twice
- it exceeds one of the [limits](#limits), or the model repeats itself endlessly

`length`, `model_length` and `content_filter` mean that the answer was cut off, and also end the turn. If the
server reports an error in the stream, the turn ends with the server's message and code. Before any output,
though, Skel [retries](#when-a-server-is-busy) a rate limit or an overload, and compacts if the context window
is full.

<a id="check-a-response-before-acting-on-it"></a>

## How Skel checks a response

Skel waits until a response is complete before it runs a tool call from it or uses it as a summary. You see
the text earlier, but nothing happens before that. A damaged response from the Responses API ends the turn
with `Incomplete response returned` and a reason, without a retry. This happens if:

- it ends as interrupted, or with a status other than `completed`
- its ID changes, or it starts twice
- an item isn't `completed`, or an announced tool call never finishes, finishes twice or changes its type
- an event or item that matters can't be read, such as a call without a `call_id`
- the final event has no response, or lists other tool calls than the ones that were streamed
- it calls a type of tool that Skel doesn't have, such as `shell_call`

The tokens it used still count. Servers may leave out the statuses, the ID in the first event, the
announcement of a call and the final list. Skel ignores events and other items that it doesn't know. If the
stream just breaks off, Skel discards what came and [retries](#when-a-server-is-busy).

**Wrong tool calls.** Skel checks all calls of a response before it runs the first one, with either API. If
one names an unknown tool, has invalid arguments or holds a patch that can't be read, none of them run. The
model is told why and can send them again. After [eight such responses in a
row](sessions.md#when-a-model-repeats-itself) the turn ends. Over Chat Completions, an argument that the tool
would otherwise ignore counts as invalid too. Missing files, denied permissions and failed commands don't stop
the other calls.

**Failed patches.** If a patch doesn't fit or is refused, Skel doesn't run the calls after it in the same
response, because a check would then test the old files. The model is told so and can send them again.

With `--ephemeral` there are no such checks, and the calls after a failed patch run too. Over the Responses API
the valid calls run even if another one is wrong. Over Chat Completions a wrong call ends the turn before any
call runs.

**Order.** Skel saves the calls before it starts the first one. It runs them one after another, except that
in read-only profiles, calls that can't change anything—such as `read`—can run in parallel (up to eight at a
time). In writable profiles, `read` waits for preceding commands so it always sees their edits. Results are kept in
the order of the calls. Text between two calls keeps its place, also after you resume. Compacting keeps the
latest calls and their results, but not the text between them.

<a id="what-a-server-of-your-own-is-sent"></a>

## What your own server is sent

Local servers and servers on your network often run small models on llama.cpp, so Skel adapts its requests to
them. Hosted services get none of this.

- **The patch tool** goes out as a function with two short examples, because llama.cpp drops other kinds of
  tools and says so only in its log.
- **Progress.** Skel asks how far the server is with reading the prompt. llama.cpp answers, and you see
  `Reading 45% · about 12s left`. If a server refuses the field (`return_progress`), Skel leaves it out for
  the rest of the session.
- **Instructions.** Some models accept only one system message, so Skel puts its first instructions into one.
  If the server refuses later ones, Skel sends them inside a user message instead, marked as its own.
- **Chat markers.** A server treats a word such as `<|im_end|>` as the end of a message, wherever it stands. A
  file or web page could use that to pose as you or as Skel. So Skel sends `< |im_end|>`, and takes the space
  out again in answers, commands and patches. Your files don't change. It knows the markers of common models,
  not all of them.
- **An ID of your Skel installation.** Over the Responses API, a server on *this* machine also receives one.
  Servers on your network and hosted services don't. Keep it in mind if your local server passes requests on.
  Your project's Git remote addresses and current commit go only to OpenAI, with the provider `openai` and with
  a ChatGPT plan.

Skel also handles some common mistakes of small models:

- **Endless repetition.** If a reply keeps repeating itself, Skel [stops it](#limits) and ends the turn. This
  also works with hosted services and ChatGPT plans, but not with Claude plans, or with `openai` over a
  WebSocket.
- **Tool calls written as text.** Skel never runs them. The first time in a turn it warns you, tells the model
  and asks it again. If this keeps happening, the server may not know how the model calls tools. This applies
  to every provider.
- <a id="empty-answers"></a>**Empty answers.** If the model stops without a word or a tool call, or only
  thinks, Skel warns you, tells the model and asks it once more. If the next answer is empty too, the turn ends.
  The tokens of both count. This applies to every provider except the ChatGPT and Claude plans.
- **`<think>` tags.** If an answer starts with thoughts between these tags, Skel shows them as thoughts. This
  also applies to hosted services.
- <a id="slips-in-arguments"></a>**Slips in a call's arguments.** Skel mends arguments that are no JSON object
  if they can mean only one thing: a line break or a tab stands in a string as it is, the backslash of an
  expression such as `\d`, `\.` or `\1` isn't doubled, or the whole object was sent as a string. You are asked
  about the mended call, and that is what runs, is saved and goes back to the model. Anything in doubt stays as
  it came. `C:\Work\temp` is a folder to the model but has a tab for JSON, and `\x03` can be four characters or
  Ctrl+C, so Skel doesn't guess. This also applies to hosted services, but not to `openai` or the plans.

### Sampling

How the model picks its words is up to the server, unless you say otherwise in a profile or your
`config.toml`. This works only with a server of your own, on this machine or your network. If the profile uses
a hosted service, Skel refuses to start.

```toml
[skel.sampling]            # keep only the lines you need
temperature = 0.6          # 0 to 2
top_p = 0.95               # 0 to 1
top_k = 20
min_p = 0.0                # 0 to 1
presence_penalty = 0.0     # -2 to 2
frequency_penalty = 0.0    # -2 to 2
repeat_penalty = 1.0       # 0 to 2
thinking = false           # only for a chat template that knows enable_thinking
```

<a id="set-the-responses-temperature"></a>

## Set the temperature

With the Responses API you can set the temperature for any provider, for example to compare prompts at the
same value. Chat Completions and Claude plans refuse this setting. Add it to the profile. If that already has
a `[responses]` table, add only the second line there:

```toml
[responses]
temperature = 0.0
```

It takes a number from 0 to 2. Skel sends it with every request to the model, including retries, and also if
it is 0. If the server refuses it, you see the error, and Skel doesn't try again without it. Without the
setting, the server uses its default. A project can't change it. For your own server you can use
[`[skel.sampling]`](#sampling) instead, also over Chat Completions, but not both at once.

A resumed session uses the profile's current value. The [JSON output](exec.md#unattended-runs) records the
value in `thread.started`. A server can accept a temperature and still ignore it, as DeepSeek does while the
model is thinking. The [Qwen record](device-qwen.md#responses-temperature-probes) shows how to test a server.

## Models that Skel knows

Skel has a built-in list of 101 models: their context windows, whether they accept images, and for some their
reasoning efforts. It covers OpenAI's GPT models, every model on the [Harness
Leaderboard](https://huggingface.co/spaces/harness-hub/harness-leaderboard) as of 23 December 2026, and the
most used models on [OpenRouter](https://openrouter.ai/rankings). An entry says what a model can take, not
that anyone has tried it with Skel.

- **A model that isn't listed** counts as one with 272,000 tokens until you set `model_context_window`. For a
  local model that is usually far too much.
- **For a listed model**, `model_context_window` can lower the window, for a host that offers less, or raise
  it up to the largest that any host publishes. Skel doesn't start with a higher number.
- **Names have to match.** Skel knows a popular model by its OpenRouter ID, its Hugging Face ID or its maker's
  name for it. The windows are those that most hosts publish on [models.dev](https://models.dev).
- **Images.** If a listed model accepts them, `read` can open them for hosted services. For your own server, or
  a model that isn't listed, set `images = true` under `[skel]` in the profile, because Skel can't tell whether
  that build supports them. `images = false` turns them off, for example if a host refuses them. Claude and
  Google AI (Antigravity) plans get no images.

To use your own catalog, name its file as `model_catalog_json`. It has to contain a prompt for every model in
it. If you turn off [Skel's prompt](tools.md#skels-prompt), the models in the built-in list get the same
general prompt as a model that isn't listed.

Skel ignores catalog entries that ask for Codex's Code Mode, Responses Lite or other special tools, and gives
every model its own tools directly. Turning on a Code Mode feature in your settings is an error. Of the OpenAI
models that normally work that way, only `gpt-5.6-luna` has been tried with a real account.

To update the list of popular models, run `python3 scripts/update_model_catalog.py` in Skel's repository and
review the diff.

## Limits

| What | Limit | Beyond it |
| --- | --- | --- |
| Connecting to the server | 15 seconds | [Retried](#when-a-server-is-busy) |
| Silence | 5 minutes, or `stream_idle_timeout_ms` | [Retried, or the turn ends](#silence) |
| Silence of your own server before it answers | 30 minutes, or `stream_idle_timeout_ms` | [The turn ends](#silence) |
| Text of one response | 64 MiB, and 65,535 other events | The turn ends |
| Chat Completions: the stream of one response | 64 MiB including its JSON, about 240,000 tokens. One event: 1 MiB | The turn ends |
| Chat Completions: tool calls in one response | 64 calls, 2 MiB of arguments in total | The turn ends |
| Chat Completions: one request | 8 MiB | The turn ends |
| Repetition in a thought | 32 KB in one exact cycle, or one character 1,024 times | The turn ends |
| Repetition in an answer or a tool call | 256 KB in one exact cycle, or one character 32,768 times | The turn ends |

Skel doesn't retry a response that went over one of the others. Spaces and line breaks don't count as a
repeated character.
