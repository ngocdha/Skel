# Routes

Part of [Skel's guide](README.md).

The [table](README.md#choose-a-route) lists the routes. This page has what they share and where they differ.

## Keys, charges and time limits

Give each hosted service a key variable of its own. Skel refuses a variable
that belongs to another service, such as `OPENAI_API_KEY`. If another profile
names the same variable for another host, the service starts with a warning, since
one company's key may go to another. Whichever profile runs,
no command, alert command or `ssh` sees a variable that a profile in the Skel home
names as `env_key`, so name none that your commands need. Until 27 December 2026
every service on a wire read the same variable, so a profile started with another
service's key still exported sent that key to the wrong company.

Check the subscription profile’s spending controls before inference.
Other hosted profiles can incur charges.
The [loopback tests](testing.md#verify-without-a-model) need no account.

On both HTTP APIs, `stream_idle_timeout_ms` bounds each attempt to open
the stream, including the wait for response headers. After the stream
opens, the idle timer applies to the incoming bytes. The default is
five minutes. A retry starts a new timer. This setting does not limit
the total duration of a turn.

Any bytes count, so the keep-alive comments a server sends while a request
waits in its queue keep the stream open. DeepSeek
[sends them](https://api-docs.deepseek.com/quick_start/rate_limit) for up
to ten minutes. A stream that sends bytes but no whole event for six times
the limit, thirty minutes by default, ends the turn with `no event for
1800s, only keep-alive bytes` and is not requested again. A connection that
sends nothing still ends after one limit.

Skel holds a response until it is whole, on every route. The pieces of an
answer, a thought or a patch are joined as they come, so a long answer is
held like a short one. A response with more than 64 MiB of such text, or
more than 65,535 other events, ends the turn with `Incomplete response returned`
and is not requested again. On Chat the limit is 64 MiB of the stream itself,
with the JSON around each piece: about 240,000 tokens.

## Chat Completions

**Both Chat routes are experimental.** Choose Responses when a server
offers both. On Chat, Skel sends the full text history and function
catalog to `/chat/completions` under the base URL. The server must stream one indexed choice
as `text/event-stream`, finish with `stop` or `tool_calls` and send `[DONE]`.
Tool calls need unique IDs and indexed arguments. Skel checks the complete
batch before it runs a call.
A model with native patch support receives a function taking one string
called `patch`. Unsupported tools and non-text history fail before dispatch.

Skel accepts batches of up to 64 calls with at most 2 MiB of arguments
in total. It runs them in index order. When one names an unknown tool, has a
wrong argument or holds a patch that cannot be read, none of the batch runs. The
model is told why and can send it again, by the
[group check](#check-a-response-before-acting-on-it) that both APIs share. On
Chat no argument may be outside the schema, even one that the tool would ignore.
An unknown name goes back to the server cut to 64 characters, with `_` for each
one that Chat servers do not take. An `--ephemeral` session has no group check.
There an unknown tool, an argument outside the schema or an unreadable patch ends
the turn before any call runs. What only the tool itself finds wrong, such as a
fraction for a whole number, it answers itself while the other calls run. Skel
omits `parallel_tool_calls`.

Servers add fields of their own to a stream, and Skel ignores those it does not
act on. Thinking sent as `delta.reasoning_content` or `delta.reasoning` shows as
it is written and is saved with the session, as one thought before the answer's
text or calls. A thought that comes after the text has begun is not shown.
Each later request returns the thought with its answer, in the field that the server
sent it in, also after a resume. DeepSeek
[refuses a request](https://api-docs.deepseek.com/guides/thinking_mode) with tools that
leaves it out. This was tried with stand-in servers only. A session saved by a Skel from
before 31 December 2026 does not say the field, so its older thoughts are not returned.
Skel has no setting to turn thinking off on Chat. Token usage may come on any chunk,
and the latest report counts. When its counts disagree, Skel keeps the larger
total, so compaction starts earlier.

A Chat stream still fails the turn, and the error says why, when

- it ends without `[DONE]`, or a chunk is not JSON,
- a chunk has more than one choice, a choice index other than 0, a `message`,
  a refusal, a legacy `function_call` or a role other than `assistant`,
- `stop` comes with a tool call pending or with no text, `tool_calls` comes
  with no call, or the finish reason is one Skel does not know,
- a call lacks an `index`, an ID, a name or arguments, or two calls share an ID,
- the arguments of a call are not a JSON object, which a server may refuse to take back,
- text, thinking or a call follows the finish reason,
- the server reports an error in the stream, with the exception below, or the
  response ID changes,
- a field Skel acts on has the wrong type or comes twice, or
- an event passes 1 MiB, the stream 64 MiB, or the idle time runs out.

`length`, `model_length` and `content_filter` end the turn as a cut-off answer.

An error in the stream ends the turn with the server's own message and code. If
it is a rate limit or an overload, and no text, thinking or call came before it,
Skel sends the request again after a wait, as it does for HTTP 429. After any
output an error is final.

Hosted Chat requires its own environment key and rejects redirects. It can
use a configured HTTPS proxy. A real hosted endpoint may incur API charges.
The local verifier supplies a synthetic key and needs no account.
Neither Chat route falls back to Responses. The smaller of
`request_max_retries` and `stream_max_retries` bounds retries before the answer
begins, as [When a server is busy](#when-a-server-is-busy) describes. Skel waits
for completion before releasing a tool batch.
Remote thread configuration remains Responses-only. The retired
`ollama-chat` alias stays invalid. Use a fresh thread for each route.
Both Chat routes passed [crash recovery fixtures](phase-4.md#phase-4-qualification). Hosted
Chat has not run against a live provider.

## Models that Skel knows

Model metadata comes from the bundled or explicitly selected file catalog.
The bundled catalog holds limits and capabilities only. Besides the GPT models,
it lists every model on the [Harness Leaderboard](https://huggingface.co/spaces/harness-hub/harness-leaderboard)
by Hub ID, as of 23 December 2026.

A second file, [popular-models.json](../../codex-rs/models-manager/popular-models.json),
brings the total to 100 models. Each was added for its use: `reason` gives its
rank and weekly tokens on [OpenRouter](https://openrouter.ai/rankings). Skel
matches these by exact name: the OpenRouter ID, the Hub ID or the lab's own API
name. The window is the one most hosts publish on [models.dev](https://models.dev),
and `model_context_window` can change it. A model that Skel does not know is
assumed to have 272,000 tokens until the profile says otherwise, up to any size. A
host that serves a smaller window needs that setting too. An entry says what a
model can take, not that Skel has been tested with it. To update the file, run
the script and review the diff:

```bash
python3 scripts/update_model_catalog.py
```

A listed model that accepts images can open them with `read` on a hosted
Responses route. On a device route only a catalog you select turns that on,
because a local build may lack vision.

With `skel_prompt` off, models in either file get the same general prompt as a
model with no entry. A catalog file
you select with `model_catalog_json` must still give each model a prompt.

Skel runs every model with direct tools. It ignores catalog entries that select
Code Mode, Responses Lite or extra model-specific tools, and replaces prompt
lines that name `functions.exec`. Enabling a Code Mode feature in the
configuration is still an error. `gpt-5.6-luna`, one of these models, passed
[live repairs](phase-4.md#phase-4-qualification) this way through the ChatGPT route on
macOS. The others have passed local fixtures only, and their quality with direct
tools still needs a live run.

## Servers on this machine

Device inference requires `localhost` or a loopback address with an explicit
port, over HTTP. The base path is the server's own, and `env_key` names a key if
the server wants one, which commands never see. Requests bypass inherited proxies and reject redirects.

Set the window to match the loaded model. Project configuration cannot change
the provider, wire, model, catalog or window. [Project permissions](README.md#project-permissions)
are limited on every route. Device routes reject WebSockets,
remote compaction, incremental tools and hosted search. On both device APIs Skel joins only leading
plain developer messages to the base instructions for templates that accept
one opening system message. Later instructions stay in order, until a server refuses them: from then
on they go into the user's message beside them, marked as Skel's. The host waits
for a complete device response before processing tool calls. Leave `responses.process_mode`
unset for Chat. Device Responses also accepts `"after_complete_response"`.
The same rules hold for a server on your network.
The [macOS network checks](device-nanbeige.md#device-network-checks) cover
the host and local server during live reads and resume. The
[live repair check](device-qwen.md#network-check-during-repair) samples
Skel connections and probes the native shell sandbox while the model
runs the test. Separate fixtures check both tool sandboxes. This build
makes no air-gap guarantee.

[Qwen3.5-4B](device-qwen.md) is the default local test model. Its page has
the setup steps and the results on both protocols. The
[earlier Nanbeige record](device-nanbeige.md) covers repeats under build
pressure, the failed write-enabled inspection and its cause. Use a read-only
profile for inspection. The macOS network fixture runs without a model.
The optional live check starts and stops a dedicated offline server using
the [pinned local files](device-qwen.md#reproduce).
Skel's default prompt leaves little room in an 8,192-token window.

```sh
python3 scripts/verify_skel_device_network.py --binary "$agent"
python3 scripts/verify_skel_device_live_network.py --binary "$agent" --server "$server" --model "$model"
python3 scripts/verify_skel_device_live_network.py --binary "$agent" --server "$server" --model "$model" --repair --temperature 0
```

## A server on your network

A model server on another machine of yours, such as a GPU box, needs its IP
address written out, with a port:

```toml
[model_providers.gpu]
name = "GPU box"
base_url = "http://192.168.1.20:8080/v1"
wire_api = "responses"
# env_key = "GPU_BOX_KEY"   # only if the server wants a key
```

**Over plain HTTP anyone on that network can read the conversation, your code in
it and the key.** Skel says so at each start. Use it only on a network you trust.
Skel accepts `https://` too, if this machine trusts the server's certificate.

The address must be in 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16,
169.254.0.0/16, 100.64.0.0/10 or fc00::/7. A public address is refused, and so is
a host name over plain HTTP, since a name can resolve anywhere. A link-local IPv6
address (`fe80::`) is refused because a URL cannot carry its zone, and so are port
80 over HTTP and port 443 over HTTPS, which are dropped from an address. For a
server on this machine use `localhost`, not the machine's own network address.

Skel connects as it does to a device server: past inherited proxies, with no
redirects and with no other service's key. A server on your network or on this
device does not start with an `env_key` that a profile in the Skel home names for
another host, or that a profile Skel cannot read may name. Ports do not count: the
servers of one machine may share a variable. The model can open images only with a
catalog that you select. Skel never calls such a server a device.
`/status` says that it is another machine, and with `--json`
`thread.started.data.server` says it. A session begun on this device, on your
network or on a hosted service does not resume on another of them.

## When a server is busy

A request that fails is sent again unchanged: on Responses until its answer is
whole, on Chat only until its answer has begun. One model step is sent again at
most as often as the smaller of `request_max_retries` and `stream_max_retries`
says, which is four times by default. Only Core retries, so the two limits do
not multiply. The ChatGPT and Claude Code routes set the limit to zero.

- **The server says how long.** Skel waits as long as `Retry-After` or
  `retry-after-ms` asks, up to five minutes. If it asks for more, the turn ends
  at once and the error says when to try again.
- **It does not say,** or names a time that has passed. After a 429, a 5xx or
  an overload Skel waits about 1, 2, 4, 8, 16 and then 30 seconds, each up to a
  tenth shorter or longer. Four retries wait about 15 seconds in all. With both
  limits at 6 it is about a minute.
  Until 27 December 2026 a 429 without `Retry-After` ended the turn at once, and
  four retries of a 503 took 3 seconds.
- **A broken connection or a timeout** is tried again sooner, after 0.2 seconds
  and then twice as long each time.
- **Never sent again:** a rejected key, a bad request, a missing model, and a
  quota, plan, spend limit or balance that is used up. That includes a 402, and
  a 429, a 5xx or an error in a stream that says so in words that cannot mean a
  rate limit, such as `insufficient_balance`. A bare "quota" can mean a limit
  per minute, so it is tried again. OpenAI's code `insufficient_quota` in a 429
  or a stream is final, though Alibaba Cloud uses it for such a limit.

While Skel waits, the terminal interface and the window count down, as in
`api.example.com is busy · trying again in 28s (1/4)`. Esc ends the wait at
once. So do Ctrl-C, SIGTERM and SIGHUP in `skel exec`. The session is saved
either way. The model is not told that you interrupted a turn whose request failed.

The stock application keeps its own policy.

## Run commands on another machine

Commands, reads and edits run on this machine unless `environments.toml` in the Skel
home names another. That one needs a Skel too, and the project at the same path.

```toml
default = "devbox"

[[environments]]
id = "devbox"
program = "ssh"
args = ["devbox", "skel", "exec-server"]
```

The model connection, its key, approvals and the saved session stay here. The sandbox
runs there. A session uses only the default environment, so with `devbox` no command or
edit reaches this machine, and it resumes only with the same one. The interface says where
commands run. Its Git line and `@` file list still read this machine's folder.
`url` with a `ws://` or `wss://` address works in place of `program`, and so does the
variable `CODEX_EXEC_SERVER_URL`. To run the whole of Skel elsewhere, use
[`--ssh`](sessions.md#work-on-another-machine).

`scripts/verify_skel_remote.py` checks this with a part of the same machine as the other one: on
Linux a second mount namespace, on macOS a process that Skel reaches by a socket alone, while a
sandbox keeps the project's files from Skel. It has not run between two real machines.

## Check a response before acting on it

Skel runs no tool call and installs no summary from a damaged Responses
answer, over SSE or WebSocket. The turn fails with `Incomplete response
returned` and a reason, without a retry, when

- the response ends as interrupted or with a status other than `completed`,
- its ID changes between creation and completion, or a second creation event
  arrives,
- an output item has a status other than `completed`, or an announced tool
  call never finishes, finishes twice or changes type,
- an event or output item cannot be read, such as a call without a `call_id`,
- a completion event has no response, or its final output lists different
  tool calls from the ones streamed, or
- a tool call is of a type Skel does not run, such as `shell_call`.

Reported token usage still counts. Servers may omit statuses, the creation
event's ID, the announcement of a call and the final output. Skel ignores
unknown events and other unknown output item types. A stream that closes early is retried as before
and discards everything from the abandoned attempt.

A Chat answer is checked as a whole in the same way. It may carry thinking and
fields Skel does not know, and [what fails it](#chat-completions) is listed with
the route.

On both APIs, Skel then resolves every call in the group against the offered
tools and parses it with the handler's own parser. If one is invalid, none
run. Each call gets a recorded result, the invalid one with its error, so the
model can send a corrected group. The
[eighth such step in a row](sessions.md#when-a-model-repeats-itself) ends the turn.
Missing files, permissions and command failures are still reported by the call
itself.

Skel saves the whole step in the order the model sent it before the first
call starts. Text between two calls stays between them in later requests, on
disk and after resume. Compaction keeps the latest group's calls and results
without the text between them.

## What a server of your own is sent

- **The patch tool goes out as a function**, with two short examples. llama.cpp drops every other kind of tool
  and says so only in its log. The session's record has the calls as before, so older sessions go on.
- **It is asked how far it is with the prompt**, by `return_progress`. llama.cpp answers, and both interfaces
  say "Reading 45% · about 12s left". If a server refuses the field, it is left out for the session.
- **Chat markers are broken up.** A server reads a word such as `<|im_end|>` as the end of a message wherever it
  stands, so a file or a page could pose as you or as Skel. The server gets `< |im_end|>` instead, in results,
  messages, arguments and tool descriptions. In answers, commands and patches Skel takes the space out again, so
  files keep what they had. It knows the markers of common model families, not every one. Hosted services get the
  text as it is.
- **How words are picked** is up to the server, unless a profile or your `config.toml` says otherwise:

```toml
[skel.sampling]      # leave out what you do not need
temperature = 0.6    # 0 to 2
top_p = 0.95
top_k = 20
min_p = 0.0
presence_penalty = 0.0
frequency_penalty = 0.0
repeat_penalty = 1.0
thinking = false     # for a chat template that knows enable_thinking
```

Each session start asks the server for its models, without a key, and warns if it runs yours with less context
than the profile says. Skel makes room at 90% of the window, and keeps at least 4,096 tokens, or a quarter of a
smaller window, for the answer.

What a small model gets wrong:

- **A reply that goes round in a circle is stopped**: after 32 KB of thought or 256 KB of answer in one exact
  cycle, or the same character 1,024 times in a thought and 32,768 times in an answer. This holds on every route.
- **A tool call written as text is never run.** The first time in a turn the model is told so and asked again, and
  you see a warning. The server may not know how that model calls tools.
- **Thoughts between `<think>` tags** at the start of an answer are shown as thoughts, where the server left
  them in. Hosted services at an address of your choice too.

## Set the Responses temperature

To hold the requested temperature fixed across prompt trials, add this to
the selected profile in `SKEL_HOME`. If the file already has a `[responses]`
table, add just the `temperature` line there.

```toml
[responses]
temperature = 0.0
```

Skel accepts finite numbers from 0 through 2, including both endpoints.
Omit the setting to use the server default. Explicit zero is sent on every
Responses generation request, including tool follow-ups. Transient retries
keep the same value. If the server rejects it, Skel reports the error and
never retries without the field. Chat and Claude Code reject this setting
before inference.

Project files cannot override the value. Resume reads the current profile,
so keep it unchanged during a trial. When set, `thread.started.data.temperature`
records the requested value in JSONL. An accepted request alone cannot tell
you whether a server used the value when sampling.

To probe a server, use a read-only profile and an empty directory. Run once
with the setting omitted and again with the trial value. Replace
`device-responses` with the profile for each server. Hosted runs may incur
charges. For ChatGPT, follow the [account checks](chatgpt.md#run-with-chatgpt) and
supply the required account flag on each run.

```sh
"$agent" --profile device-responses --cd "$(mktemp -d)" exec --ephemeral "Reply OK without tools."
```

The [Qwen probes](device-qwen.md#responses-temperature-probes) also verify
file reads and fresh-process resume.

## Use DeepSeek

**Live repair and resume passed on 15 December 2026.** This route sends
your prompts and code to DeepSeek and incurs API charges.

1. Copy [`deepseek.config.toml`](deepseek.config.toml) to `~/.skel/`.
2. In zsh, enter the key without showing it or saving it to history:

   ```bash
   read -s "DEEPSEEK_API_KEY?DeepSeek API key: " && export DEEPSEEK_API_KEY
   ```

3. From the project directory, run `skel --profile deepseek`.

Skel sends every request to `https://api.deepseek.com/responses`, refuses to
follow redirects and hides the key from shell commands. DeepSeek stores no
history, so Skel resends the conversation and its thinking each time. It leaves
out the installation ID and git details that Codex attaches for OpenAI. The
prompt still includes the working directory and project instructions.

The [catalog](../../codex-rs/models-manager/models.json) lists this model with the
1,048,576 tokens that DeepSeek documents, so Skel compacts at 943,718. Until
27 December 2026 the window was taken as 272,000 and the trigger was 244,800. A long
session sends more tokens with each request now. At the off-peak prices of
21 December 2026, $0.003 per million cached input tokens and $0.15 uncached, a
step at 900,000 tokens costs about $0.0027 when the cache holds, against
$0.0006 at 200,000. A request that misses the cache costs about $0.135
against $0.03. To compact where it did before,
uncomment `model_auto_compact_token_limit = 244800` in the
[profile](deepseek.config.toml). Input and output share the window, so the
higher trigger also leaves less room for a long answer. If DeepSeek refuses a
request as too long, Skel [summarizes and tries once more](context.md#when-the-context-fills).
The entry also says the model accepts images, so `read` opens them.
DeepSeek [documents](https://api-docs.deepseek.com/guides/responses_api/) images
in tool results, but no live run has sent one. Skel declares `apply_patch` as a tool, which DeepSeek
accepted in a live repair on 18 December 2026. `model_reasoning_effort` accepts
`none`, `low`, `high` or `max` on [DeepSeek](https://api-docs.deepseek.com/guides/thinking_mode/).

A profile copied before 27 December 2026 names the provider `hosted_responses`
and the key `HOSTED_RESPONSES_API_KEY`. It works as before, and its sessions
resume only with those names: a session keeps its provider and its key variable.

Another company's Responses or Chat API takes a profile like this one. Give the
provider a name, its `base_url`, its `wire_api` and a key variable of its own,
and change `model`. Only DeepSeek's rules have a
[fixture](../../scripts/verify_skel_custom_responses.py):

```bash
python3 scripts/verify_skel_custom_responses.py --binary codex-rs/target/debug/skel
```
