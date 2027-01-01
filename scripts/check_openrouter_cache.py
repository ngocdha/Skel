"""See whether OpenRouter caches Claude's prompts as Skel asks for it. This costs a little money.

OpenRouter caches a prompt for Claude only if the request says so, which Skel does with `cache_control`
at its top. This sends the same small request twice and tells whether the second one read the prompt from
the cache. It takes your key from HOSTED_RESPONSES_API_KEY, and shows token counts and prices, nothing else.

    python3 scripts/check_openrouter_cache.py --dry-run          # sends nothing
    python3 scripts/check_openrouter_cache.py                    # over Chat Completions
    python3 scripts/check_openrouter_cache.py --api responses
"""

import argparse
import http.client
import json
import os
import re
import secrets
import sys

KEY = "HOSTED_RESPONSES_API_KEY"
HOST = "openrouter.ai"
PATHS = {"chat": "/api/v1/chat/completions", "responses": "/api/v1/responses"}
# From https://openrouter.ai/api/v1/models on 1 January 2027: $0.10 in and $0.50 out.
MODEL = "anthropic/claude-haiku-5.5"

# In US dollars. Nothing is sent if both requests together could cost more.
LIMIT = 0.10
# In US dollars per million tokens. OpenRouter refuses a request that nobody serves at these prices.
MOST = {"prompt": 1, "completion": 5}
# Claude's price for input that is written to the cache for five minutes, in times of the input price.
WRITTEN = 1.25
# The most tokens of an answer, and what the service may add to a prompt.
ANSWER, ADDED = 16, 1000
# Claude does not cache a short prompt. The least is 512 to 4,096 tokens, by model. These are about 9,000.
LINES = 620


def request(api, model):
    """One request as bytes. Its first line is new each time, so that no earlier run has it cached."""
    lines = [
        f"{n}. Box {n} holds {n * 7 % 90} red and {n * 11 % 90} blue balls."
        for n in range(LINES)
    ]
    prompt = "\n".join([secrets.token_hex(8), *lines, "Say OK."])
    said = [{"role": "user", "content": prompt}]
    body = {
        "model": model,
        "cache_control": {"type": "ephemeral"},
        # A cache belongs to one host. If the two went to different ones, this would show nothing.
        "provider": {"only": ["anthropic"], "max_price": MOST},
    }
    if api == "chat":
        body |= {"messages": said, "max_tokens": ANSWER}
    else:
        body |= {"input": said, "max_output_tokens": ANSWER, "store": False}
    return json.dumps(body).encode()


def most(body):
    """What two such requests can cost. A token has at least one byte."""
    tokens = len(body) + ADDED
    each = tokens * WRITTEN * MOST["prompt"] + ANSWER * MOST["completion"]
    return 2 * each / 1_000_000


def ask(connect, api, key, body):
    """Sends the request and returns what it used. It follows no redirect, which could take the key along."""
    headers = {"Authorization": f"Bearer {key}", "Content-Type": "application/json"}
    connection = connect()
    try:
        connection.request("POST", PATHS[api], body, headers)
        response = connection.getresponse()
        answer = response.read()
    except (OSError, http.client.HTTPException) as err:
        sys.exit(f"{HOST} did not answer: {type(err).__name__}")
    finally:
        connection.close()
    try:
        answer = json.loads(answer)
        if response.status == 200:
            return used(answer["usage"])
        why = str(answer["error"]["message"])
    except (ValueError, KeyError, TypeError):
        why = (
            "it did not say what was used"
            if response.status == 200
            else "no reason given"
        )
    sys.exit(f"{HOST} answered {response.status}: {why.replace(key, '[key]')[:300]}")


def used(usage):
    """The input, the parts of it that were read from the cache and written to it, the output and the price."""
    chat = "prompt_tokens" in usage
    details = (
        usage.get("prompt_tokens_details" if chat else "input_tokens_details") or {}
    )
    return (
        int(usage["prompt_tokens" if chat else "input_tokens"]),
        int(details.get("cached_tokens") or 0),
        int(details.get("cache_write_tokens") or 0),
        int(usage["completion_tokens" if chat else "output_tokens"]),
        usage.get("cost"),
    )


def main(argv=None, connect=lambda: http.client.HTTPSConnection(HOST, timeout=120)):
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--api", choices=PATHS, default="chat")
    parser.add_argument(
        "--model", default=MODEL, help="another Claude model (default: %(default)s)"
    )
    parser.add_argument(
        "--dry-run", action="store_true", help="say what it would do and send nothing"
    )
    args = parser.parse_args(argv)
    if not args.model.startswith("anthropic/"):
        parser.error(
            "Skel asks for the cache only if the model's ID begins with anthropic/"
        )
    key = os.environ.get(KEY, "").strip()
    # The variable can hold the key of another service, which is none of OpenRouter's business.
    if not args.dry_run and not re.fullmatch(r"sk-or-[A-Za-z0-9_-]+", key):
        parser.error(f"put your OpenRouter key into the variable {KEY}")

    body = request(args.api, args.model)
    cost = most(body)
    print(
        f"2 requests to {args.model}, {len(body):,} bytes each: ${cost:.4f} at the very most"
    )
    if cost > LIMIT:
        sys.exit(f"That is over the limit of ${LIMIT:.2f}. Nothing was sent.")
    if args.dry_run:
        print("Nothing was sent.")
        return 0

    read = written = 0
    for number in (1, 2):
        tokens, read, wrote, answer, price = ask(connect, args.api, key, body)
        written += wrote
        price = (
            f"${price:.6f}" if isinstance(price, int | float) else "price not reported"
        )
        print(
            f"request {number}: {tokens:,} tokens in, {read:,} of them from the cache and {wrote:,} "
            f"written to it, {answer:,} out, {price}"
        )
    if read:
        print(f"The cache works: the second request read {read:,} tokens from it.")
        return 0
    why = (
        "The first one wrote to it." if written else "Nothing was written to it either."
    )
    print(f"NOT CACHED: the second request read nothing from the cache. {why}")
    return 1


if __name__ == "__main__":
    sys.exit(main())
