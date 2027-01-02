"""Qualify compaction, transport failures and restart on loopback routes."""

import argparse
import hashlib
import json
import os
import pty
import re
import shutil
import signal
import ssl
import subprocess
import sys
import tempfile
from pathlib import Path

from probe_agent_profile import (
    Cli,
    asks_for_summary,
    catalog_models,
    encode,
    fixture_config,
    fixture_env,
)
from qualify_skel_deepseek import ENDPOINT, KEY_NAME, MODEL
from verify_agent_routes import (
    DAMAGED,
    ENDINGS,
    check_no_calls,
    damaged_reply,
    listener,
)
from verify_skel import (
    ALLOWED,
    BROKEN,
    CHECK,
    FIXED,
    OUTSIDE,
    PATCH,
    PROMPT,
    WORKSPACE_ONLY,
    check_stopped,
    check_temperature,
    checkout,
    file_entry,
    loads_libraries,
    patch_prompt,
    regular,
    require,
    snapshot,
    verify,
    wait_for_children,
    wait_for_terminal,
)
from verify_skel_chat import (
    DONE,
    TOKEN,
    ChatFixture,
    fixture_tls,
    frame,
    hosted_config,
)
from verify_skel_custom_responses import TOKEN as DEEPSEEK_TOKEN
from verify_skel_hosted_responses import (
    OTHER,
    HostedResponses,
    responses_config,
)
from verify_skel_hosted_responses import TOKEN as RESPONSES_TOKEN

TASK = "Investigate the broken counter. Keep my unrelated changes."
LATE = "Do not fix the counter yet. Show the diff and the failing check."
SUMMARY = "Investigation in progress."
OVERFLOW = encode(
    {"error": {"code": "context_length_exceeded", "message": "Context window exceeded"}}
)
# The body that llama.cpp sends. It has no string code.
DEVICE_OVERFLOW = encode(
    {
        "error": {
            "code": 400,
            "message": "request (9009 tokens) exceeds the available context size (4096 tokens), try increasing it",
            "type": "exceed_context_size_error",
            "n_prompt_tokens": 9009,
            "n_ctx": 4096,
        }
    }
)
# The same said in the message alone, under a generic code: DeepSeek's
# wording, and vLLM's with its numeric code.
MESSAGE_OVERFLOW = encode(
    {
        "error": {
            "message": "This model's maximum context length is 16384 tokens. "
            "However, you requested 17409 tokens (17409 in the messages, 0 in the "
            "completion). Please reduce the length of the messages or completion.",
            "type": "invalid_request_error",
            "param": None,
            "code": "invalid_request_error",
        }
    }
)
DEVICE_MESSAGE_OVERFLOW = encode(
    {
        "error": {
            "message": "This model's maximum context length is 16384 tokens. "
            "However, your prompt contains at least 16385 input tokens, which exceeds "
            "this limit even without any output tokens. Please reduce the length of "
            "the input prompt.",
            "type": "BadRequestError",
            "param": "input_tokens",
            "code": 400,
        }
    }
)
# overflow-message is overflow in those words. In full-message the server
# says so to every later request, the summary request included.
MESSAGE_CASES = ("overflow-message", "full-message")
MARKER = "# inspected once"
PREPARE = [("prepare", f"printf '{MARKER}\\n' >> counter.py")]
EVIDENCE = [("diff", "git diff -- counter.py"), ("test", "python3 -B test_counter.py")]
INTERRUPT = [
    *PREPARE,
    ("sleep", "sleep 45 & echo $! > grandchild.pid; echo $$ > child.pid; wait"),
    ("after", "printf 'unexpected write' >> counter.py"),
]
WINDOW = """model_context_window = 16384
model_auto_compact_token_limit = 12288
model_auto_compact_token_limit_scope = "total"
model_post_turn_compact_threshold_percent = 0
"""
# The fallback cases use a larger window, so a summary view of a few
# thousand tokens is well under the low-water mark of 20,000.
FALLBACK_WINDOW = """model_context_window = 65536
model_auto_compact_token_limit = 40000
model_auto_compact_token_limit_scope = "total"
model_post_turn_compact_threshold_percent = 0
tool_output_token_limit = 100000
"""
FALLBACK_TRIGGER = 40000
# window-shrunk saves a thread with this window and resumes it with the one
# above. The history the server counts fits the first and not the second.
WIDE_WINDOW = FALLBACK_WINDOW.replace("65536", "200000").replace("40000", "180000")
SHRUNK_TOKENS = 70000
# Two older results of about 10,000 tokens each. Masking the first, after the
# small prepare result before it, is enough.
OLDER = [
    (key, f"seq 1 1400 | sed 's/^/{key} older output line /'")
    for key in ("old1", "old2")
]
# One result of about 80,000 tokens, more than the whole window. A call of
# Codex's shell tool asks for that much itself. Skel's gives what the profile
# sets, and 10,000 tokens when it sets nothing.
HUGE = {
    "cmd": "seq 1 20000 | sed 's/^/huge line /'",
    "yield_time_ms": 30000,
    "max_output_tokens": 100000,
}
# A late instruction of about 13,000 tokens, more than 90% of the trigger.
BIG_LATE = LATE + "\n" + "Keep this constraint in mind. " * 1750
MASKED = "[Result masked to free context"
FALLBACK_CASES = ("mask-results", "cut-newest", "context-full", "window-shrunk")
# The cases of the checkpoint and the meter, on every route.
CHECKPOINT_CASES = (
    "checkpoint-accepted",
    "checkpoint-off",
    "checkpoint-rejected",
    "checkpoint-cutoff",
    "checkpoint-crash",
    "checkpoint-late",
    "checkpoint-agents",
    "checkpoint-sessions",
    "checkpoint-fallback",
    "checkpoint-from-step",
)
# One result of about 23,000 tokens, more than half of the trigger, so a view
# that keeps it whole is over the low-water mark.
LARGE = {
    "cmd": "seq 1 6000 | sed 's/^/large line /'",
    "yield_time_ms": 30000,
    "max_output_tokens": 100000,
}
# A task of about 26,000 tokens. The 20,000 tokens of it that every view keeps
# are over the low-water mark with the instructions, whatever the summary says.
BIG_TASK = TASK + "\n" + "Keep this constraint in mind. " * 3500
REJECTED = "checkpoint rejected: "
# Past 85% the meter also asks for a checkpoint, in these words.
CUE = ". Past 85%: call checkpoint."
# Threads these cases leave in the home. An ephemeral thread leaves none.
CHECKPOINT_THREADS = {
    "checkpoint-rejected": 3,
    "checkpoint-sessions": 2,
}
STANDALONE = (
    "checkpoint must be the only call in its step. No call in this group ran. "
    "Resend the other calls first, then call checkpoint alone."
)
NO_RETRY = (
    "Do not call checkpoint again in this task. Skel compacts on its own at the limit."
)
CHECKPOINT_SUMMARY = (
    "Intent: investigate the broken counter and keep unrelated changes. "
    "Done: marked counter.py as inspected. Unresolved: test_counter.py fails. "
    "Next: report the findings."
)
ANY_METER = re.compile(r"context: [\d,]+ of [\d,]+ tokens \(\d+%\)")
METER = re.compile(
    r"context: ([\d,]+) of ([\d,]+) tokens \((\d+)%\)(?:\. Past \d+%: call checkpoint\.)?\Z"
)
ACCEPTED = (
    "checkpoint accepted: your summary in this call replaces the earlier "
    "conversation; continue from its next step. "
)
# The same under `skel_from_step`, for a call that names step 2. There every
# reading also ends with the number of its step.
ACCEPTED_FROM = (
    "checkpoint accepted: your summary in this call replaces the conversation "
    "from step 2 on, and earlier steps stay; continue from its next step. "
)
STEP_METER = re.compile(
    r"context: ([\d,]+) of ([\d,]+) tokens \((\d+)%\), step (\d+)"
    r"(?:\. Past \d+%: call checkpoint\.)?\Z"
)
# A failed patch is returned to the model. Its final text can still complete
# the turn. Independently verify both the tool result and the worktree.
APPROVALS = {
    "approve": 0,
    "deny": 3,
    "cancel": 130,
    "batch-deny": 3,
    "stale": 0,
    "symlink": 0,
    "edited": 0,
    "deny-command": 3,
}
# An edit elsewhere in the file while the approval is pending.
USER_EDIT = "# user edit\n"
ESCALATED = {
    "cmd": "printf x > counter.py",
    "sandbox_permissions": "require_escalated",
    "justification": "Fixture request",
}
EDITED = BROKEN.replace("n - 1", "n - 2")
# The fallback model reserves 5% of this window. Chat estimates four bytes
# per token over the entire JSON request, including the catalog.
CHAT_LIMIT = (16384 * 95 // 100) * 4
# Expected complete journal lines, marker contents and POST count at process exit.
WRITE_FAULTS = {
    "fail-intent": (1, b"", 1),
    "fail-result": (2, b"1", 1),
    "fail-last": (3, b"12", 1),
    "crash-between": (3, b"1", 1),
    "crash-complete": (4, b"12", 1),
    "crash-compaction": (4, b"12", 2),
}
# After two durable writes, interrupt the request carrying their results.
# Keep persistent faults active until process exit, independent of POST count.
RESULT_CASES = ("retry-results", "disconnect-results", "mixed-results", "no-headers")
JOURNAL_CASES = (*WRITE_FAULTS, *RESULT_CASES)
UNCOMMITTED = [("discarded-call", "printf 3 >> sentinel")]
# A crash after a call did its work and before its result is saved, with another call behind it.
CUT_PATCH = "*** Begin Patch\n*** Add File: patched.txt\n+once\n*** End Patch"
CUT_CALLS = {
    "cut-read": ("read", {"path": "counter.py"}),
    "cut-command": ("exec_command", {"cmd": "printf 1 >> sentinel"}),
    "cut-patch": ("apply_patch", CUT_PATCH),
}
CUT_NEXT = ("next", "exec_command", {"cmd": "printf 2 >> sentinel"})
ORDERED = [
    ("first", "printf 1 >> sentinel; printf 'café first'"),
    ("second", "printf 2 >> sentinel; printf 'second result'"),
]
CASES = (
    *JOURNAL_CASES,
    *CUT_CALLS,
    "poll-resume",
    "threshold",
    "overflow",
    "repeated",
    *MESSAGE_CASES,
    "summary-overflow",
    "invalid-summary",
    "interrupted-summary",
    "refused-groups",
    "wrong-calls",
    "ordered-text",
    "damaged-groups",
    "context-reset",
    *FALLBACK_CASES,
    *CHECKPOINT_CASES,
    "interrupt",
    "sandbox-workspace",
    "sandbox-read-only",
    *APPROVALS,
)
# Writes each policy must refuse, with a marker from the denial. link.py points
# outside the working directory.
BLOCKED = {
    "sandbox-workspace": {
        **{key: (ALLOWED + cmd, marker) for key, (cmd, marker) in OUTSIDE.items()},
        "patch": (
            "apply_patch <<'PATCH'\n*** Begin Patch\n*** Add File: ../outside.txt\n"
            "+x\n*** End Patch\nPATCH",
            "patch rejected",
        ),
        "link": (PATCH.replace("counter.py", "link.py"), "link.py"),
    },
    "sandbox-read-only": {"inside": ("printf x > counter.py", "counter.py")},
}
WRITE = {"cmd": "printf x >> sentinel"}
# Each group pairs a valid write with a call that its handler cannot parse.
REFUSED = [
    [("w1", "exec_command", WRITE), ("r1", "read", {"path": "a", "offset": -1})],
    [("r2", "read", {"path": "a", "limit": 0}), ("w2", "exec_command", WRITE)],
    [
        ("w3", "exec_command", WRITE),
        ("s3", "wait_command", {"session_id": 1, "wait": -5}),
    ],
    [
        ("w4", "exec_command", WRITE),
        ("e4", "exec_command", {**WRITE, "yield_time_ms": -5}),
    ],
    [("w5", "exec_command", WRITE), ("r5", "read", {"path": None})],
    [("w6", "exec_command", WRITE), ("u6", "not_a_tool", {})],
]

# How many wrong calls in a row, each another one, end the turn.
WRONG_STEPS = 8
GO_ON = "Go on."


def output(
    chat, index, text, calls=(), tokens=100, *, remote_summary=False, complete=True
):
    """Emit equivalent native steps, including a message alongside the tool group."""
    tools = [
        (key, "exec_command", {"cmd": cmd, "yield_time_ms": 30000})
        for key, cmd in calls
    ]
    return step(
        chat,
        index,
        text,
        tools,
        tokens,
        remote_summary=remote_summary,
        complete=complete,
    )


def step(chat, index, text, tools, tokens=100, *, remote_summary=False, complete=True):
    functions = [
        {
            "id": key,
            "type": "function",
            "function": {
                "name": name,
                "arguments": encode(arguments).decode(),
            },
        }
        for key, name, arguments in tools
    ]
    if chat:
        delta = {"content": text}
        if functions:
            delta["tool_calls"] = [dict(f, index=i) for i, f in enumerate(functions)]
        return (
            frame(delta, "tool_calls" if functions else "stop")
            + b"data: "
            + encode(
                {
                    "choices": [],
                    "usage": {
                        "prompt_tokens": tokens,
                        "completion_tokens": 1,
                        "total_tokens": tokens + 1,
                    },
                }
            )
            + b"\n\n"
            + (DONE if complete else b"")
        )
    rid = f"resp_{index}"
    items = (
        [
            {
                "type": "message",
                "id": f"msg_{index}",
                "role": "assistant",
                "content": [{"type": "output_text", "text": text}],
            }
        ]
        if text
        else []
    )
    if remote_summary:
        items.append({"type": "compaction", "encrypted_content": SUMMARY})
    items += [
        {
            "type": "function_call",
            "id": "fc_" + f["id"],
            "call_id": f["id"],
            **f["function"],
        }
        for f in functions
    ]
    events = [
        {"type": "response.created", "response": {"id": rid}},
        *({"type": "response.output_item.done", "item": item} for item in items),
        {
            "type": "response.completed",
            "response": {
                "id": rid,
                "usage": {
                    "input_tokens": tokens,
                    "output_tokens": 1,
                    "total_tokens": tokens + 1,
                },
            },
        },
    ]
    if not complete:
        events.pop()  # response.completed
    return b"".join(b"data: " + encode(event) + b"\n\n" for event in events)


def interrupted(payload):
    """End an otherwise valid Responses answer as an interrupted generation."""
    *frames, last = payload.strip().split(b"\n\n")
    event = json.loads(last.removeprefix(b"data: "))
    event["type"] = "response.incomplete"
    event["response"].update(
        status="incomplete", incomplete_details={"reason": "interrupted"}
    )
    return b"\n\n".join([*frames, b"data: " + encode(event)]) + b"\n\n"


def at_threshold(server):
    # Only stateless routes compact on a context error. Trigger native
    # compaction via usage to test failures of the summary request itself.
    return server.case == "threshold" or (
        server.remote
        and server.case
        in ("invalid-summary", "interrupted-summary", "summary-overflow")
    )


def is_summary(server, request):
    # Native Responses compaction retains the catalog and appends a trigger.
    if not server.remote:
        return asks_for_summary(request)
    return any(
        item["type"] == "compaction_trigger" for item in request.get("input", [])
    )


def first_summary(server):
    return sum(is_summary(server, r) for r in server.requests) == 1


def ordered_step(index, tokens=100):
    """Put text before, between and after two writes whose arguments interleave."""
    calls = [
        (f"{name}_{index}", f"printf {index} >> sentinel; printf {name}")
        for name in ("a", "b")
    ]
    payload = output(False, index, "Before.", calls, tokens)
    created, before, first, second, completed = payload.strip().split(b"\n\n")
    between, after = (
        before.replace(b"Before.", text).replace(b"msg_", b"msg_" + text[:1])
        for text in (b"Between.", b"After.")
    )
    opened = []
    for frame_ in (first, second):
        event = json.loads(frame_.removeprefix(b"data: "))
        item = {**event["item"], "arguments": ""}
        opened.append({"type": "response.output_item.added", "item": item})
    deltas = [
        {
            "type": "response.function_call_arguments.delta",
            "item_id": event["item"]["id"],
            "delta": part,
        }
        for part in ("{", "}")
        for event in reversed(opened)
    ]
    started = [b"data: " + encode(event) for event in (*opened, *deltas)]
    frames = (created, before, *started, first, between, second, after, completed)
    return b"\n\n".join(frames) + b"\n\n"


def transcript(items):
    """List assistant messages, calls and results in order, without instructions."""
    return [
        (item["content"][0]["text"], item.get("id"))
        if item["type"] == "message"
        else (f"{item['type']} {item['call_id']}", item.get("id"))
        for item in items
        if "call_id" in item or item.get("role") == "assistant"
    ]


def ordered_transcript(index):
    return [
        ("Before.", f"msg_{index}"),
        (f"function_call a_{index}", f"fc_a_{index}"),
        ("Between.", f"msg_B{index}"),
        (f"function_call b_{index}", f"fc_b_{index}"),
        ("After.", f"msg_A{index}"),
        (f"function_call_output a_{index}", None),
        (f"function_call_output b_{index}", None),
    ]


def wrong_step(chat, request, index):
    """One wrong call too few to end the turn, twice, and then enough of them."""
    if GO_ON in str(request):
        return output(chat, index, "OK")
    if index == WRONG_STEPS:
        return step(chat, index, "", [("ran", "exec_command", WRITE)])
    if index == 2 * WRONG_STEPS and not chat:
        # The server can ask for another step after an answer without a call.
        payload = output(chat, index, "Still looking.")
        return payload.replace(b'"usage"', b'"end_turn":false,"usage"')
    return step(chat, index, "", [(f"n{index}", "read", {"path": "a", "limit": -index})])


def poll_step(server, request, index):
    if index == 1:
        return output(server.chat, index, "Repairing.", [("patch", PATCH)])
    if index == 3:
        # Release the shell only after its session ID reaches the listener.
        command = (
            "i=0; while [ ! -f ../../ready ] && [ $i -lt 100 ]; do "
            "sleep 0.1; i=$((i+1)); done; test -f ../../ready && pwd -P && " + CHECK
        )
        args = {"cmd": command, "yield_time_ms": 250}
        return step(server.chat, index, "", [("check", "exec_command", args)])
    if index == 4:
        server.ready.touch()
        match = re.search(
            r"Process running with session ID (\d+)", results_for(request)[-1][1]
        )
        if match:
            args = {"session_id": int(match[1]), "wait": 10000}
            return step(server.chat, index, "", [("poll", "wait_command", args)])
    return output(server.chat, index, "OK")


def overflow(server):
    if server.case in MESSAGE_CASES:
        return MESSAGE_OVERFLOW if server.hosted else DEVICE_MESSAGE_OVERFLOW
    return OVERFLOW if server.hosted else DEVICE_OVERFLOW


def fallback_step(server, request, index):
    """Answers for the fallback cases."""
    chat, case = server.chat, server.case
    summary = asks_for_summary(request)
    if case == "mask-results":
        if summary:
            # An invalid summary: a call instead of text.
            return 200, output(chat, index, "", PREPARE)
        if index == 1:
            return 200, output(chat, index, "Reading.", [*PREPARE, *OLDER])
        if index == 3:
            tokens = FALLBACK_TRIGGER + 500
            return 200, output(chat, index, "Checking.", EVIDENCE, tokens)
        return 200, output(chat, index, "Ready." if index == 2 else "OK")
    if case == "window-shrunk":
        if summary:
            # The history no longer fits, so neither does a request to sum it up.
            return 400, overflow(server)
        if index == 1:
            return 200, output(chat, index, "Reading.", [*PREPARE, *OLDER])
        if index == 2:
            return 200, output(chat, index, "Checking.", EVIDENCE)
        if index == 3:
            return 200, output(chat, index, "Ready.", tokens=SHRUNK_TOKENS)
        return 200, output(chat, index, "OK")
    if case == "cut-newest":
        if summary:
            return 200, output(chat, index, SUMMARY)
        if index == 1:
            return 200, step(chat, index, "Reading.", [("huge", "exec_command", HUGE)])
        return 200, output(chat, index, "OK")
    # context-full: every step of the second turn overflows.
    if summary:
        return 200, output(chat, index, SUMMARY)
    if index == 1:
        return 200, output(chat, index, "Preparing.", PREPARE)
    if index == 2:
        return 200, output(chat, index, "Ready.")
    return 400, overflow(server)


def reading(text):
    """The meter at the end of a tool result: tokens in use, trigger, percent."""
    match = METER.search(text)
    return match and tuple(int(group.replace(",", "")) for group in match.groups())


def as_responses(request):
    """A Chat request with its history and tools the way Responses puts them."""
    items = []
    for message in request["messages"]:
        role, text = message["role"], message["content"]
        if role == "tool":
            key = message["tool_call_id"]
            items.append(
                {"type": "function_call_output", "call_id": key, "output": text}
            )
            continue
        if text is not None:
            kind = "output_text" if role == "assistant" else "input_text"
            content = [{"type": kind, "text": text}]
            items.append({"type": "message", "role": role, "content": content})
        items += [
            {"type": "function_call", "call_id": call["id"], **call["function"]}
            for call in message.get("tool_calls", [])
        ]
    tools = [tool["function"] for tool in request["tools"]]
    return {**request, "input": items, "tools": tools}


def checkpoint_call(key, summary=CHECKPOINT_SUMMARY):
    return (key, "checkpoint", {"summary": summary})


def checkpoint_step(server, request, index):
    """Answers for the checkpoint cases."""
    chat, case = server.chat, server.case
    if asks_for_summary(request):
        return 200, output(chat, index, SUMMARY)

    def one(tool, tokens=100):
        return 200, step(chat, index, "", [tool], tokens)

    reading_ = (200, output(chat, index, "Reading.", [*PREPARE, *OLDER]))
    checking = (200, output(chat, index, "Checking.", EVIDENCE))
    after = (200, output(chat, index, "Continuing.", [("after", "git status --short")]))
    done = (200, output(chat, index, "OK"))
    if case == "checkpoint-rejected":
        script = {
            # Nothing older than the call exists yet.
            1: one(checkpoint_call("first")),
            # A sibling call: the whole group is refused and the write never runs.
            2: (
                200,
                step(
                    chat,
                    index,
                    "",
                    [checkpoint_call("sibling"), ("write", "exec_command", WRITE)],
                ),
            ),
            3: one(checkpoint_call("empty", " \n")),
            4: one(("missing", "checkpoint", {})),
            5: one(("large", "exec_command", LARGE)),
            # The step before the call stays whole and is over the mark.
            6: one(checkpoint_call("over")),
            # A second thread, whose task alone is over the mark.
            8: (200, output(chat, index, "Preparing.", PREPARE)),
            9: checking,
            10: one(checkpoint_call("pinned")),
            # A third thread without a tool journal.
            12: checking,
            13: one(checkpoint_call("unjournaled")),
            # A fourth thread. The rejected call is itself over the trigger, so
            # the fallback runs with that call as the latest step.
            15: checking,
            16: one(checkpoint_call("full"), FALLBACK_TRIGGER + 500),
        }
        return script.get(index, done)
    if case == "checkpoint-late":
        # The second turn starts at the third request.
        script = {1: reading_, 3: checking, 4: one(checkpoint_call("ckpt"))}
        return script.get(index, done)
    if case == "checkpoint-agents":
        again = [("again", "python3 -B test_counter.py")]
        script = {
            1: reading_,
            2: checking,
            3: one(checkpoint_call("ckpt")),
            # The next step fills the window, so the fallback runs as well.
            4: (200, output(chat, index, "Again.", again, FALLBACK_TRIGGER + 500)),
        }
        return script.get(index, done)
    if case == "checkpoint-fallback":
        # The response that carries the call is itself over the trigger.
        script = {
            1: reading_,
            2: checking,
            3: one(checkpoint_call("ckpt"), FALLBACK_TRIGGER + 500),
        }
        return script.get(index, done)
    if case == "checkpoint-from-step":
        # Four steps: one to keep, one to replace, the one before the call and
        # the call, which names the second.
        named = {"summary": CHECKPOINT_SUMMARY, "from_step": 2}
        script = {
            1: (200, output(chat, index, "Preparing.", PREPARE)),
            2: (200, output(chat, index, "Reading.", OLDER)),
            3: checking,
            4: one(("ckpt", "checkpoint", named)),
            5: after,
        }
        return script.get(index, done)
    if case == "checkpoint-cutoff":
        if index == 3:
            # The answer hits the output limit inside the call.
            status, payload = one(checkpoint_call("ckpt"))
            *frames, last = payload.strip().split(b"\n\n")
            event = json.loads(last.removeprefix(b"data: "))
            kind, changes = ENDINGS["length"]
            event["type"] = kind
            event["response"].update(changes)
            return status, b"\n\n".join([*frames, b"data: " + encode(event)]) + b"\n\n"
        return {1: reading_, 2: checking}.get(index, done)
    # checkpoint-accepted, -off, -crash and -sessions share one first turn.
    if case == "checkpoint-crash" and index == 4:
        # The resumed process sends the full history. Report its real size, as
        # a provider does, so the next reading can show it.
        tokens = len(encode(request["input"])) // 4
        return 200, output(
            chat, index, "Continuing.", [("after", "git status --short")], tokens
        )
    script = {1: reading_, 2: checking, 3: one(checkpoint_call("ckpt")), 4: after}
    return script.get(index, done)


def cut_step(chat, case):
    """The call that is cut off, then one that must never start."""
    name, arguments = CUT_CALLS[case]
    if name != "apply_patch":
        return step(chat, 1, "Working.", [("cut", name, arguments), CUT_NEXT])
    if chat:
        return step(chat, 1, "Working.", [("cut", name, {"patch": arguments}), CUT_NEXT])
    # The Responses wire has patches as free text.
    call = {
        "type": "custom_tool_call",
        "id": "ct_cut",
        "call_id": "cut",
        "name": name,
        "input": arguments,
        "status": "completed",
    }
    frames = step(chat, 1, "Working.", [("cut", "read", {"path": "x"}), CUT_NEXT])
    events = [json.loads(f.split(b"data: ", 1)[1]) for f in frames.strip().split(b"\n\n")]

    def patched(item):
        return call if item.get("call_id") == "cut" else item

    for event in events:
        if "item" in event:
            event["item"] = patched(event["item"])
        if "output" in event.get("response", {}):
            output_ = event["response"]["output"]
            event["response"]["output"] = [patched(item) for item in output_]
    return b"".join(b"data: " + encode(event) + b"\n\n" for event in events)


def numbers(length):
    """Filler of so many bytes. A reply that repeats itself would be stopped."""
    return "".join(f"{n} " for n in range(length // 2))[:length]


class RecoveryFixture(ChatFixture):
    def do_POST(self):
        server = self.server
        if (
            self.path != server.endpoint
            or isinstance(self.connection, ssl.SSLSocket) != server.hosted
            or self.headers.get_all("Authorization", [])
            != ([f"Bearer {server.token}"] if server.hosted else [])
        ):
            self.send_error(403)
            return
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if server.chat and server.case in CHECKPOINT_CASES:
            request = as_responses(request)
        server.requests.append(request)
        index = len(server.requests)
        case = server.case
        status = 200
        if server.remote and is_summary(server, request):
            if case == "invalid-summary":
                payload = output(False, index, "", PREPARE)
            elif case == "summary-overflow":
                status = 400
                payload = overflow(server)
            else:
                payload = output(False, index, "", remote_summary=True)
                if case == "interrupted-summary" and first_summary(server):
                    payload = interrupted(payload)
        elif case == "refused-groups":
            payload = (
                step(server.chat, index, "", REFUSED[index - 1])
                if index <= len(REFUSED)
                else output(server.chat, index, "OK")
            )
        elif case == "wrong-calls":
            payload = wrong_step(server.chat, request, index)
        elif case == "context-reset":
            payload = (
                step(server.chat, index, "", [("reset", "new_context", {})])
                if index == 1
                else output(server.chat, index, "OK")
            )
        elif case in CUT_CALLS:
            payload = output(server.chat, index, "OK")
            if index == 1:
                payload = cut_step(server.chat, case)
        elif case == "poll-resume":
            payload = poll_step(server, request, index)
        elif case in FALLBACK_CASES:
            status, payload = fallback_step(server, request, index)
        elif case in CHECKPOINT_CASES:
            status, payload = checkpoint_step(server, request, index)
        elif case == "ordered-text" and index in (1, 3):
            # The second group also fills the window, so compaction keeps it.
            payload = ordered_step(index, 100 if index == 1 else 12500)
        elif case == "ordered-text":
            payload = output(
                False, index, SUMMARY if is_summary(server, request) else "OK"
            )
        elif case in JOURNAL_CASES:
            if index == 1:
                tokens = 12500 if case == "crash-compaction" else 100
                payload = output(server.chat, index, "Checking.", ORDERED, tokens)
            elif case in ("retry-results", "mixed-results") and index == 2:
                status = 503
                payload = encode({"error": {"message": "try again"}})
            elif case == "no-headers" and not server.resuming:
                # Wait for client cancellation, past the subprocess watchdog.
                self.connection.settimeout(35)
                self.connection.recv(1)
                return
            elif (
                case in ("disconnect-results", "mixed-results") and not server.resuming
            ):
                # Deliver a valid write proposal but close the SSE stream
                # before [DONE] or response.completed authorizes dispatch.
                payload = output(server.chat, index, "", UNCOMMITTED, complete=False)
            else:
                payload = output(
                    server.chat, index, SUMMARY if is_summary(server, request) else "OK"
                )
        elif case == "damaged-groups":
            # The check names the fault for the next answer; every other
            # request, including one after a refused group, gets a plain answer.
            fault = server.__dict__.pop("pending_fault", None)
            payload = (
                damaged_reply(fault, index) if fault else output(False, index, "OK")
            )
        elif case in BLOCKED:
            calls = [(key, cmd) for key, (cmd, _) in BLOCKED[case].items()]
            payload = (
                output(server.chat, index, "Writing.", calls)
                if index == 1
                else output(server.chat, index, "OK")
            )
        elif case == "deny-command" and index == 1:
            payload = step(
                server.chat, index, "", [("command", "exec_command", ESCALATED)]
            )
        elif case in APPROVALS:
            payload = (
                output(server.chat, index, "Fixing.", [("patch", PATCH)])
                if index == 1
                else output(server.chat, index, "OK")
            )
        elif case == "interrupt":
            payload = (
                output(server.chat, index, "Starting.", INTERRUPT)
                if index == 1
                else output(server.chat, index, "OK")
            )
        elif index == 1:
            payload = output(server.chat, index, "Preparing.", PREPARE)
        elif case == "estimate" and index == 2:
            # The next generation must be stopped before it reaches the
            # listener. Compaction has room because it omits the catalog.
            fill = CHAT_LIMIT - len(encode(request)) + 256
            payload = output(True, index, "Earlier observation." + numbers(fill))
        elif case == "estimate":
            payload = output(
                True, index, SUMMARY if is_summary(server, request) else "OK"
            )
        elif index == 2:
            payload = output(
                server.chat, index, "Ready." + " Earlier observation." * 300
            )
        elif index == 3:
            payload = output(
                server.chat,
                index,
                "Checking.",
                EVIDENCE,
                12500 if at_threshold(server) else 100,
            )
        elif (
            (index == 4 and case != "threshold")
            or (index == 5 and case == "summary-overflow")
            or (index == 6 and case == "repeated")
            or (index > 4 and case == "full-message")
        ):
            status = 400
            payload = overflow(server)
        elif is_summary(server, request):
            if case == "invalid-summary":
                payload = output(server.chat, index, "", PREPARE)
            else:
                payload = output(server.chat, index, SUMMARY)
                if case == "interrupted-summary" and first_summary(server):
                    payload = interrupted(payload)
        else:
            payload = output(server.chat, index, "OK")
        self.send_response(status)
        self.send_header(
            "Content-Type", "text/event-stream" if status == 200 else "application/json"
        )
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


class HostedRecoveryFixture(RecoveryFixture):
    host = HostedResponses.host
    do_GET = HostedResponses.do_GET


class DeepSeekRecoveryFixture(RecoveryFixture):
    host = "api.deepseek.com"


def configure(server, root):
    env = fixture_env(root)
    cwd = checkout(root, env)
    policy = (
        ("read-only", "on-request")
        if server.case in APPROVALS
        else ("workspace-write", "never")
    )
    if server.case == "sandbox-read-only":
        policy = ("read-only", "never")
    window = WINDOW
    if server.case in ("mask-results", "cut-newest", *CHECKPOINT_CASES):
        window = FALLBACK_WINDOW
    if server.case == "window-shrunk":
        window = WIDE_WINDOW
    if server.remote:
        config = window + responses_config(server, env, *policy)
    else:
        config = window + fixture_config(server, "fixture-model", *policy)
        if server.case in (*JOURNAL_CASES, "damaged-groups"):
            config = config.replace("max_retries = 0", "max_retries = 1")
        if server.case == "no-headers":
            config += "stream_idle_timeout_ms = 1000\n"
        if server.chat:
            config = config.replace('"responses"', '"chat"')
        if server.custom:
            env.update(
                HTTPS_PROXY=f"http://127.0.0.1:{server.server_port}",
                CODEX_CA_CERTIFICATE=str(server.ca),
                HOSTED_RESPONSES_API_KEY=DEEPSEEK_TOKEN,
                OPENAI_API_KEY=OTHER,
            )
            config = (
                'responses.temperature = 0\nmodel_reasoning_effort = "none"\n'
                + config.replace('"fixture-model"', f'"{MODEL}"')
                .replace('"fixture"', '"hosted_responses"')
                .replace("model_providers.fixture", "model_providers.hosted_responses")
                .replace(f"http://127.0.0.1:{server.server_port}/v1", ENDPOINT)
                + f'env_key = "{KEY_NAME}"\n'
            )
        elif server.hosted:
            config = hosted_config(server, config, env)
        if not server.hosted:
            # Record any request that leaves the device through a proxy.
            proxy = f"http://127.0.0.1:{server.server_port}"
            env.update(HTTP_PROXY=proxy, HTTPS_PROXY=proxy)
    if server.case == "sandbox-workspace":
        config += WORKSPACE_ONLY
    home = root / "home"
    (home / "config.toml").write_text(config)
    # The checkpoint and its meter are on by default. The other cases compare
    # results word for word and count requests, so they name it off.
    features = []
    if server.case not in CHECKPOINT_CASES or server.case == "checkpoint-off":
        features.append("skel_checkpoint = false")
    if server.case in ("cut-newest", "checkpoint-rejected"):
        # The call asks for the size of its one large result, as only Codex's
        # shell tool lets it.
        features.append("skel_tools = false")
    if server.case == "checkpoint-from-step":
        features.append("skel_from_step = true")
    (home / "freehand.config.toml").write_text(
        "\n".join(["[features]", *features, ""]) if features else ""
    )
    return env, cwd


def evidence(request, chat, *, compacted=False):
    items = request["messages" if chat else "input"]
    results = results_for(request)
    if chat:
        group = [i for i in items if i.get("tool_calls") or i.get("role") == "tool"]
        calls = [c["id"] for i in group for c in i.get("tool_calls", [])]
        require(
            len(group) >= 3 and group[-3].get("content") == "Checking.",
            "assistant message",
            str(calls),
        )
    else:
        group = [i for i in items if i.get("call_id")]
        calls = [i["call_id"] for i in group if i["type"] == "function_call"]
    ids = [key for key, _ in EVIDENCE]
    expected = ids if compacted else ["prepare", *ids]
    require(
        calls == expected
        and [key for key, _ in results] == expected
        and "+" + MARKER in results[-2][1]
        and "AssertionError" in results[-1][1]
        and "exited with code 1" in results[-1][1],
        "incomplete evidence",
        str((calls, results))[-850:],
    )
    return group[-3 if chat else -4 :]


def check_damaged_checkpoint(cli, server, env, cwd, thread, path):
    records = list(map(json.loads, path.read_text().splitlines()))
    (checkpoint,) = [r["payload"] for r in records if r["type"] == "compacted"]
    attempts = len(server.attempts)

    def reject(expected):
        damaged = "".join(json.dumps(r) + "\n" for r in records)
        path.write_text(damaged)
        failure = subprocess.run(
            cli.args("Resume.", resume=thread),
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=20,
            check=False,
        )
        require(
            failure.returncode == 2
            and not failure.stdout
            and expected in failure.stderr
            and len(server.attempts) == attempts
            and path.read_text() == damaged,
            "unsafe checkpoint replay",
            failure.stderr[-500:],
        )

    items = checkpoint["replacement_history"]
    metadata = checkpoint["replacement_history_metadata"]
    (call,) = [
        i for i in items if i.get("call_id") == "diff" and i["type"] == "function_call"
    ]
    original = call["arguments"]
    call["arguments"] = '{"cmd":"printf changed_checkpoint_call"}'
    reject("argument digest changed")
    call["arguments"] = original

    # The view may hold a shorter result than the original, but not another
    # one than Skel stored.
    (result,) = [
        i
        for i in items
        if i.get("call_id") == "diff" and i["type"] == "function_call_output"
    ]
    said = result["output"]
    result["output"] = "RESULT_DIFFERENT"
    reject("tool result changed after it was stored")
    result["output"] = said
    call["arguments"] = '{"cmd":"printf changed_checkpoint_call"}'

    # Keep the canonical records intact. Neither stripping the tags nor
    # removing the whole group may turn this into a legacy checkpoint.
    missing = "missing the latest tool journal group"
    keep = [i for i, entry in enumerate(metadata) if "tool_journal" not in entry]
    require(len(items) - len(keep) == 4, "checkpoint journal", server.case)
    for entry in metadata:
        entry.pop("tool_journal", None)
    reject(missing)
    call["arguments"] = original
    del checkpoint["replacement_history_metadata"]
    reject(missing)
    checkpoint["replacement_history"] = [items[i] for i in keep]
    checkpoint["replacement_history_metadata"] = [metadata[i] for i in keep]
    reject(missing)


def project_command(server, args, cwd):
    # Exercise --cd in both PTY and batch modes. Resume these cases directly
    # from the saved working directory to check the two forms agree.
    if server.standalone:
        args[1:1] = ["--cd", str(cwd)]
        return args, cwd.parent.parent
    return args, cwd


def interrupt(cli, server, env, cwd, expected):
    args, launch_dir = project_command(server, cli.args(TASK), cwd)
    with subprocess.Popen(
        args,
        cwd=launch_dir,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    ) as proc:
        try:
            pids = wait_for_children(proc, cwd / "child.pid", cwd / "grandchild.pid")
            out, err = proc.communicate(timeout=18)
        except BaseException:
            proc.kill()
            raise
    events = list(map(json.loads, out.splitlines()))
    require(
        proc.returncode == 130
        and events[-1]["type"] == "turn.cancelled"
        and len(server.requests) == 1,
        "interrupt",
        err[-500:] + out[-500:],
    )
    for pid in pids:
        check_stopped(pid)
    for name in ("child.pid", "grandchild.pid"):
        expected["nested/" + name] = file_entry(cwd / name)
    return events[0]["data"]["thread_id"]


def approval(cli, server, env, cwd, case):
    batch = case == "batch-deny"
    args = cli.args(PROMPT) if batch else [cli.binary, "--profile", "freehand"]
    args, launch_dir = project_command(server, args, cwd)
    if batch:
        proc = subprocess.run(
            args,
            cwd=launch_dir,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=20,
            check=False,
        )
        events = [json.loads(line) for line in proc.stdout.splitlines()]
        require(
            proc.returncode == 3
            and events[-1]["type"] == "turn.denied"
            and [e["data"]["kind"] for e in events if e["type"] == "approval.denied"]
            == ["patch"],
            "unattended approval",
            proc.stderr[-500:],
        )
    else:
        master, slave = pty.openpty()
        try:
            with subprocess.Popen(
                args,
                cwd=launch_dir,
                env=env,
                stdin=slave,
                stdout=slave,
                stderr=slave,
            ) as proc:
                try:
                    os.write(master, (PROMPT + "\n").encode())
                    kind = b"command" if case == "deny-command" else b"patch"
                    data = wait_for_terminal(
                        proc, master, b"[y/N]", b"Allow " + kind + b"?"
                    )
                    if case == "deny-command":
                        require(ESCALATED["cmd"].encode() in data, "prompt", data)
                    else:
                        patch_prompt(data, cwd / "counter.py")
                    if case == "cancel":
                        proc.send_signal(signal.SIGINT)
                    elif case in ("deny", "deny-command"):
                        os.write(master, b"n\n")
                    else:
                        target = cwd / "counter.py"
                        if case == "stale":
                            target.write_text(EDITED)
                        if case == "edited":
                            target.write_text(BROKEN + USER_EDIT)
                        if case == "symlink":
                            # Keep both ends of the link in the disposable fixture.
                            other = cwd.parent / "other.py"
                            target.rename(other)
                            target.symlink_to(other)
                        os.write(master, b"y\n")
                        wait_for_terminal(proc, master, b"OK", b"OK")
                        os.write(master, b"\n")
                    require(proc.wait(timeout=18) == APPROVALS[case], "approval", case)
                except BaseException:
                    proc.kill()
                    raise
        finally:
            os.close(master)
            os.close(slave)
    require(
        len(server.requests) == (1 if case == "cancel" else 2),
        "approval follow-up",
        case,
    )
    (path,) = (Path(env["SKEL_HOME"]) / "sessions").rglob("*.jsonl")
    records = list(map(json.loads, path.read_text().splitlines()))
    entries = [
        r["metadata"]["tool_journal"]
        for r in records
        if "tool_journal" in r.get("metadata", {})
    ]
    key = "command" if case == "deny-command" else "patch"
    require(
        [(e["call_id"], e["outcome"]) for e in entries] == [(key, False), (key, True)],
        "approval journal",
        case,
    )
    return records[0]["payload"]["id"]


def results_for(request):
    return [
        (i["tool_call_id"], i["content"])
        for i in request.get("messages", [])
        if i.get("role") == "tool"
    ] + [
        (i["call_id"], str(i["output"]))
        for i in request.get("input", [])
        if i.get("type") in ("function_call_output", "custom_tool_call_output")
    ]


def journal_records(path):
    rows = map(json.loads, path.read_text().splitlines())
    return [r for r in rows if "tool_journal" in r.get("metadata", {})]


def confirmed(command):
    """The same resume, by someone who looked at what the crash left."""
    at = command.index("resume") + 1
    return [*command[:at], "--confirm-cut-off", *command[at:]]


def goes_on(cli, server, env, cwd, path, thread, *, asks):
    """A resume after a crash. `asks` says that a command or patch may have run."""
    command = cli.args("Continue.", resume=thread)

    def run(command):
        return subprocess.run(
            command,
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )

    if asks:
        # Nobody is there to ask, so nothing goes on and nothing is written.
        before, attempts = path.read_bytes(), len(server.attempts)
        refused = run(command)
        require(
            refused.returncode == 2
            and "uncertain tool outcome" in refused.stderr
            and "add --confirm-cut-off" in refused.stderr
            and not refused.stdout
            and len(server.attempts) == attempts
            and path.read_bytes() == before,
            "unsafe restart",
            f"{server.case}: {refused.stderr[-500:]}",
        )
        command = confirmed(command)
    resumed = run(command)
    events = list(map(json.loads, resumed.stdout.splitlines()))
    require(
        resumed.returncode == 0
        and events
        and events[0]["data"]["thread_id"] == thread
        and events[-1]["type"] == "turn.completed",
        "resume after a crash",
        f"{server.case}: {resumed.returncode} {resumed.stderr[-500:]} {resumed.stdout[-500:]}",
    )
    # Once something was said, nothing is asked any more.
    again = run(cli.args("Again.", resume=thread))
    require(again.returncode == 0, "second resume", again.stderr[-500:])


def check_cut_off(cli, server, root, env, cwd):
    case = server.case
    proc = subprocess.run(
        cli.args(TASK),
        cwd=cwd,
        env={**env, **journal_fault_env(cli, server.ca.parent, "crash-before")},
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=30,
        check=False,
    )
    (path,) = (root / "home/sessions").rglob("*.jsonl")
    journal = [r["metadata"]["tool_journal"] for r in journal_records(path)]
    require(
        proc.returncode == 86
        and [(e["call_id"], e["outcome"]) for e in journal]
        == [("cut", False), ("next", False)],
        "crash before the result",
        f"{case}: {proc.returncode} {proc.stderr[-500:]} {journal}",
    )

    def effects():
        files = [cwd / name for name in ("sentinel", "patched.txt")]
        return [file.read_bytes() if file.exists() else b"" for file in files]

    after = {
        "cut-read": [b"", b""],
        "cut-command": [b"1", b""],
        "cut-patch": [b"", b"once\n"],
    }[case]
    require(effects() == after, "the call did its work", f"{case}: {effects()}")
    thread = json.loads(path.read_text().splitlines()[0])["payload"]["id"]
    goes_on(cli, server, env, cwd, path, thread, asks=case != "cut-read")
    first, second = "outcome unknown: ", "not finished: "
    if case == "cut-read":
        first = second
    told = [results_for(request) for request in server.requests[1:]]
    require(
        effects() == after
        and len(told) == 2
        and told[0] == told[1]
        and [call for call, _ in told[0]] == ["cut", "next"]
        and first in told[0][0][1]
        and second in told[0][1][1]
        and ("Read the files" in told[0][0][1]) == (case == "cut-patch")
        and "tool_journal" not in str(server.requests)
        and len(journal_records(path)) == 4,
        "what the model is told of a crash",
        f"{case}: {effects()} {told}",
    )


class Unloadable(Exception):
    """The case needs a library in the program, and a static one takes none."""


def journal_fault_env(cli, root, case):
    if not loads_libraries(cli.binary):
        raise Unloadable
    # Load only in the disposable first process. Resume uses an ordinary binary.
    mac = sys.platform == "darwin"
    library = root / "journal-fault.so"
    source = Path(__file__).with_name("skel_journal_fault.c")
    if not library.exists():
        subprocess.run(
            ["cc", "-dynamiclib" if mac else "-shared", "-fPIC", source, "-o", library],
            check=True,
        )
    return {
        "DYLD_INSERT_LIBRARIES" if mac else "LD_PRELOAD": str(library),
        "SKEL_JOURNAL_FAULT": case,
    }


def check_journal(cli, server, root, env, cwd):
    case = server.case
    server.resuming = False
    network = case in RESULT_CASES
    torn = case == "crash-compaction"
    if network:
        # The uncommitted step is repeated within the same opening/stream budget. But
        # this answer on Chat has its finish reason and lacks only `[DONE]`, which
        # the server would leave out again.
        if server.chat and case == "disconnect-results":
            retries = 0
        elif case == "no-headers" and not server.hosted:
            # A silent server of one's own most likely reads, and would begin again.
            retries = 0
        elif server.remote and case != "retry-results":
            # This provider's settings name no number, so the 503 counts apart.
            retries = 4 + (case == "mixed-results")
        else:
            retries = 1
        count, effects, posts = 4, b"12", 2 + retries
        faults = {}
    else:
        count, effects, posts = WRITE_FAULTS[case]
        faults = journal_fault_env(cli, server.ca.parent, case)

    def run(thread=None):
        return subprocess.run(
            cli.args("Continue." if thread else TASK, resume=thread),
            cwd=cwd,
            env=env if thread else {**env, **faults},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )

    proc = run()
    detail = f"{case}: {proc.returncode} {proc.stderr[-500:]} {proc.stdout[-500:]}"
    if case.startswith("fail-"):
        require(
            proc.returncode == 1
            and "tool journal write failed" in proc.stdout + proc.stderr,
            "failed append acknowledged",
            detail,
        )
    elif network:
        success = case == "retry-results"
        events = list(map(json.loads, proc.stdout.splitlines()))
        require(
            proc.returncode == int(not success)
            and events
            and events[-1]["type"] == ("turn.completed" if success else "turn.failed"),
            "unexpected network outcome",
            detail,
        )
        if not success:
            reason = (
                "EOF before [DONE]"
                if server.chat
                else "stream closed before response.completed"
            )
            if case == "no-headers":
                reason = "timed out" if server.hosted else "did not begin to answer"
            require(reason in events[-1]["data"]["message"], "wrong failure", detail)
    else:
        require(proc.returncode == 86, "journal exit", detail)
    require(
        len(server.requests) == posts,
        "unexpected request count",
        f"{len(server.requests)} vs {posts}: {detail}",
    )
    (path,) = (root / "home/sessions").rglob("*.jsonl")
    original = path.read_bytes()
    lines = original.splitlines()
    if torn:
        partial = lines.pop()
        require(
            b'"type":"compacted"' in partial
            and not original.endswith(b"\n")
            and is_summary(server, server.requests[-1]),
            "expected torn checkpoint",
            detail,
        )
    records = list(map(json.loads, lines))
    thread = records[0]["payload"]["id"]
    journal = [r for r in records if "tool_journal" in r.get("metadata", {})]
    entries = [r["metadata"]["tool_journal"] for r in journal]
    expected = [("first", False), ("second", False), ("first", True), ("second", True)]
    require(
        [(e["call_id"], e["outcome"]) for e in entries] == expected[:count]
        and len({(e["turn"], e["step"]) for e in entries}) == 1
        and all(e["count"] == 2 and e["index"] == i % 2 for i, e in enumerate(entries)),
        "wrong journal prefix",
        str(entries),
    )
    for i, record in enumerate(journal):
        item = record["payload"]
        key, cmd = ORDERED[i % 2]
        args = {"cmd": cmd, "yield_time_ms": 30000}
        digest = hashlib.sha256(
            encode(["function", None, "exec_command", args, None])
        ).hexdigest()
        require(
            item["call_id"] == key
            and entries[i]["digest"] == digest
            and (i >= 2 or json.loads(item["arguments"]) == args)
            and (i < 2 or entries[i] == {**entries[i - 2], "outcome": True}),
            "journal identity",
            str(record),
        )
    marker = cwd / "sentinel"
    require(
        (marker.read_bytes() if marker.exists() else b"") == effects,
        "dispatch order",
        f"{detail} {lines[-1][-600:]}",
    )
    server.resuming = True
    # A torn checkpoint never reached its newline, so it was never
    # acknowledged. Resume skips it and the writer truncates it, so the thread
    # continues like crash-complete.
    if count < 4:
        # A step that was not written whole never began. Else the first call without a result may
        # have run, and the one after it did not.
        goes_on(cli, server, env, cwd, path, thread, asks=count > 1)
        after = ["not finished: "] if count == 1 else ["outcome unknown: ", "not finished: "]
        told = results_for(server.requests[-1])
        lost = [text for _, text in told[max(count - 2, 0) :]]
        require(
            len(told) == min(count, 2)
            and [start in text for start, text in zip(after, lost)] == [True] * len(lost)
            and len(journal_records(path)) == 2 * min(count, 2),
            "what the model is told of a crash",
            f"{case}: {told}",
        )
    else:
        resumed = run(thread)
        outputs = [
            (r["payload"]["call_id"], r["payload"]["output"]) for r in journal[2:]
        ]
        events = list(map(json.loads, resumed.stdout.splitlines()))
        history = path.read_bytes()
        rows = [json.loads(line) for line in history.splitlines()]
        resumed_posts = server.requests[posts:]
        if torn:
            # The interrupted checkpoint may be redone first. Its replacement
            # history repeats the journal metadata, so count journal records
            # as rollout lines rather than as bytes.
            redone = resumed_posts[:-1]
            settled = len(redone) <= 1 and all(is_summary(server, r) for r in redone)
            journal_count = sum("tool_journal" in r.get("metadata", {}) for r in rows)
        else:
            settled = len(resumed_posts) == 1
            journal_count = history.count(b'"tool_journal"')
        require(
            resumed.returncode == 0
            and events
            and events[0]["data"]["thread_id"] == thread
            and events[-1]["type"] == "turn.completed"
            and resumed_posts
            and settled
            and "café first" in outputs[0][1]
            and "second result" in outputs[1][1]
            and all(results_for(r) == outputs for r in server.requests[1:])
            and all(r == server.requests[1] for r in server.requests[2:posts])
            and "discarded-call" not in str(server.requests)
            and b"discarded-call" not in history
            and journal_count == 4,
            "lost or repeated results",
            f"{case}: {resumed.stderr[-500:]} {list(map(results_for, server.requests))}",
        )
        # A crash case resumes instead, so its second request has a new prompt.
        if network and not server.chat:
            check_second_request(*server.requests[:2], outputs)
    require(
        (marker.read_bytes() if marker.exists() else b"") == effects
        and "tool_journal" not in str(server.requests),
        "repeated effect or leaked metadata",
        case,
    )


def check_second_request(first, second, outputs):
    """The second request is the first plus the answer and its results."""
    # Only the built-in OpenAI route sends this field, and Skel drops it elsewhere.
    ignored = ("id", "internal_chat_message_metadata_passthrough")

    def settings(request):
        skipped = ("input", "client_metadata")
        return {k: v for k, v in request.items() if k not in skipped}

    size = len(first["input"])
    tail = [
        {k: v for k, v in item.items() if k not in ignored}
        for item in second["input"][size:]
    ]
    expected = [
        {
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": "Checking."}],
        },
        *(
            {
                "type": "function_call",
                "name": "exec_command",
                "arguments": encode(
                    {"cmd": cmd, "yield_time_ms": 30000}
                ).decode(),
                "call_id": key,
            }
            for key, cmd in ORDERED
        ),
        *(
            {"type": "function_call_output", "call_id": key, "output": text}
            for key, text in outputs
        ),
    ]
    require(
        settings(first) == settings(second)
        and second["input"][:size] == first["input"]
        and tail == expected,
        "second request",
        (
            [k for k in settings(first) if first[k] != second.get(k)],
            [pair for pair in zip(tail, expected) if pair[0] != pair[1]],
            [i for i, x in enumerate(first["input"]) if second["input"][i] != x],
        ),
    )


def check_poll_resume(cli, server, root, env, cwd):
    # Load project layers from the selected directory even when launched elsewhere.
    with (root / "home/config.toml").open("a") as config:
        config.write(
            f'\n[projects.{json.dumps(str(cwd.parent))}]\ntrust_level = "trusted"\n'
        )
    project = cwd.parent / ".codex"
    project.mkdir()
    override = project / "config.toml"
    override.write_text("")
    before = snapshot(cwd.parent)
    verify(cwd, before, False)
    alias = root / "project"
    alias.symlink_to(cwd, target_is_directory=True)
    outside = root / "launcher"
    outside.mkdir()
    (outside / "AGENTS.md").write_text("WRONG_PROJECT")
    untouched = snapshot(outside)
    server.ready = root / "ready"

    def run(prompt, thread=None, flags=(), error=None):
        args = cli.args(prompt, resume=thread)
        args[2:2] = flags
        attempts = len(server.attempts)
        proc = subprocess.run(
            args,
            cwd=outside,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=25,
            check=False,
        )
        if error:
            require(
                proc.returncode == 2
                and not proc.stdout
                and any(
                    own in proc.stderr
                    for own in ([error] if isinstance(error, str) else error)
                )
                and server.token not in proc.stderr
                and OTHER not in proc.stderr
                and len(server.attempts) == attempts,
                "invalid directory or project override accepted",
                proc.stderr[-500:],
            )
            return
        events = list(map(json.loads, proc.stdout.splitlines()))
        require(
            proc.returncode == 0 and events and events[-1]["type"] == "turn.completed",
            "poll-resume",
            proc.stderr[-500:] + proc.stdout[-500:],
        )
        seen = events[0]["data"]["thread_id"]
        require(not thread or seen == thread, "thread changed", seen)
        verify(cwd, before, True)
        return seen

    thread = run(PROMPT, flags=("-C", "../project"))
    require(len(server.requests) == 2, "patch request count", server.case)
    belongs = f"session {thread} belongs to "
    run("Continue.", thread, (), belongs)
    run("Continue.", thread, ("--cd", cwd.parent), belongs)
    run("Continue.", thread, ("--cd", cwd / "counter.py"), "must name a folder")
    run("Continue.", thread, ("--cd", "missing"), "resolve --cd")
    (path,) = (root / "home/sessions").rglob("*.jsonl")
    route = json.loads(path.read_text().splitlines()[0])["payload"]["route"]
    spoofed = (
        f'[model_providers.{route["provider"]}]\nname = "fixture"\n'
        'base_url = "https://other.invalid/v1"\n'
    )
    for text in (
        'model = "wrong-model"',
        'model_provider = "other"',
        'openai_base_url = "https://other.invalid/v1"',
        spoofed,
        spoofed + 'env_key = "OPENAI_API_KEY"',
    ):
        override.write_text(text)
        # Skel refuses them, or the engine as it reads them.
        error = ("would change the profile's", "redirects the selected provider")
        if server.remote and text.startswith(spoofed):
            error = "Built-in providers cannot be overridden"
        run("Continue.", thread, ("--cd", cwd), error)
    override.write_text("")
    run("Now check the repair.", thread, ("--cd", "../work/nested"))
    require(
        len(server.requests) == 5,
        "poll request count",
        results_for(server.requests[-1]),
    )
    results = results_for(server.requests[-1])
    require(
        [key for key, _ in results] == ["patch", "check", "poll"]
        and "Process running with session ID" in results[1][1]
        and "exited with code 0" in results[2][1]
        and str(cwd) in results[2][1]
        and "test_passed" in results[2][1],
        "poll result",
        results,
    )
    run("Confirm the check.", thread, ("-C", cwd))
    require(
        len(server.requests) == 6
        and results_for(server.requests[-1]) == results
        and all(
            marker in str(server.requests[0])
            for marker in ("ROOT_FIXTURE", "NESTED_FIXTURE")
        )
        and "WRONG_PROJECT" not in str(server.requests)
        and snapshot(outside) == untouched,
        "poll replay or launcher isolation",
        server.case,
    )


def check_refused_groups(cli, server, root, env, cwd):
    before = snapshot(cwd.parent)

    def run(prompt, thread=None):
        proc = subprocess.run(
            cli.args(prompt, resume=thread),
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=25,
            check=False,
        )
        require(
            proc.returncode == 0
            and "command.started" not in proc.stdout
            and snapshot(cwd.parent) == before,
            "refused group ran",
            proc.stderr[-500:] + proc.stdout[-800:],
        )
        return json.loads(proc.stdout.splitlines()[0])["data"]["thread_id"]

    thread = run("Check the groups.")
    results = results_for(server.requests[-1])
    require(
        len(server.requests) == len(REFUSED) + 1
        and [key for key, _ in results] == [key for g in REFUSED for key, _, _ in g]
        and all("No call in this group ran" in text for _, text in results)
        and all(("another call" in text) == (key[0] == "w") for key, text in results),
        "refused group results",
        str(results)[-1500:],
    )
    (path,) = (root / "home/sessions").rglob("*.jsonl")
    records = list(map(json.loads, path.read_text().splitlines()))
    require(
        sum("tool_journal" in r.get("metadata", {}) for r in records)
        == 2 * len(results),
        "refused group journal",
        server.case,
    )
    require(
        run("Confirm what happened.", thread) == thread
        and len(server.requests) == len(REFUSED) + 2
        and results_for(server.requests[-1]) == results,
        "refused group replay",
        server.case,
    )


def check_wrong_calls(cli, server, root, env, cwd):
    def run(prompt, thread=None):
        proc = subprocess.run(
            cli.args(prompt, resume=thread),
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=40,
            check=False,
        )
        events = list(map(json.loads, proc.stdout.splitlines()))
        return proc.returncode, events, proc.stderr[-500:] + proc.stdout[-800:]

    status, events, detail = run("Look around.")
    # Chat has no way to ask for a step after a plain answer.
    count = (2 if server.chat else 3) * WRONG_STEPS
    require(
        status == 1
        and len(server.requests) == count
        and events[-1]["type"] == "turn.failed"
        and "For eight steps in a row" in events[-1]["data"]["message"]
        and [e["type"] for e in events].count("command.started") == 1,
        "wrong calls not stopped",
        f"{len(server.requests)} requests: {detail}",
    )
    # The last answer was billed too.
    (path,) = (root / "home/sessions").rglob("*.jsonl")
    totals = [
        record["payload"]["info"]["total_token_usage"]["total_tokens"]
        for record in map(json.loads, path.read_text().splitlines())
        if record["type"] == "event_msg" and record["payload"]["type"] == "token_count"
    ]
    require(totals[-1] == 101 * count, "usage of the last answer lost", totals[-3:])
    # Every call has its answer, so the session goes on when it is asked to.
    status, events, detail = run(GO_ON, events[0]["data"]["thread_id"])
    results = results_for(server.requests[-1])
    require(
        status == 0
        and events[-1]["type"] == "turn.completed"
        and len(server.requests) == count + 1
        and len(results) == (count if server.chat else count - 1),
        "resume after wrong calls",
        detail,
    )


def check_context_reset(cli, server, root, env, cwd):
    """Neither the model catalog nor a profile can turn on context resets."""
    home = root / "home"
    config = home / "config.toml"
    models = catalog_models()
    model = next(m for m in models if not m.get("tool_mode"))
    model.update(
        slug=MODEL if server.custom else "fixture-model",
        shell_type="unified_exec",
        experimental_supported_tools=["clock", "send_message_to_user_async"],
    )
    model["model_messages"]["token_budget"] = {
        "enabled": True,
        "reminder_threshold_tokens": 6144,
        "reminder_message_template": "{n_remaining} tokens left",
        "guidance_message": "Reset the context when needed.",
        "auto_compact_fallback_prompt": "Reset now.",
        "auto_compact_fallback_buffer_tokens": 1024,
    }
    catalog = home / "models.json"
    catalog.write_text(json.dumps({"models": [model]}))
    config.write_text(
        f"model_catalog_json = {json.dumps(str(catalog))}\n" + config.read_text()
    )
    before = snapshot(cwd.parent)

    def run(prompt, thread=None):
        return subprocess.run(
            cli.args(prompt, resume=thread),
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=25,
            check=False,
        )

    first = run("Check the notes.")
    require(first.returncode == 0, "context reset", first.stderr[-500:])
    thread = json.loads(first.stdout.splitlines()[0])["data"]["thread_id"]
    names = {
        (t.get("function") or t).get("name", t["type"])
        for request in server.requests
        for t in request["tools"]
    }
    require(
        {"exec_command", "wait_command", "read"}
        <= names
        <= {"exec_command", "wait_command", "read", "apply_patch"},
        "advertised tools",
        str(sorted(names)),
    )
    results = results_for(server.requests[-1])
    require(
        [key for key, _ in results] == ["reset"]
        and "unsupported call" in results[0][1],
        "context reset result",
        str(results)[-500:],
    )
    (path,) = (home / "sessions").rglob("*.jsonl")
    require(
        not any(
            json.loads(r)["type"] == "compacted" for r in path.read_text().splitlines()
        ),
        "context reset",
        "installed a checkpoint",
    )
    # Turning the feature on later must fail before a request, without
    # damaging the session.
    profile, count = home / "freehand.config.toml", len(server.requests)
    original = profile.read_text()
    profile.write_text("[features]\ntoken_budget = true\n")
    refused = run("Confirm.", thread)
    require(
        refused.returncode == 2
        and len(server.requests) == count
        and "does not support features.token_budget" in refused.stderr,
        "context feature on resume",
        refused.stderr[-500:],
    )
    profile.write_text(original)
    resumed = run("Confirm.", thread)
    require(
        resumed.returncode == 0
        and len(server.requests) == count + 1
        and results_for(server.requests[-1]) == results
        and snapshot(cwd.parent) == before,
        "cold resume",
        resumed.stderr[-500:],
    )


# Since PR #22 these faults no longer end the turn on Responses: the whole
# group is refused, each call is answered, and the model is told to resend.
REFUSED_FAULTS = {"malformed"}
REFUSAL = "No call in this group ran. Correct the invalid call and resend."


def check_damaged_groups(cli, server, root, env, cwd):
    """No part of a damaged answer runs, is retried or reaches a later request.

    A refused group is the exception to the last part: its calls and their
    refusals stay in history, so the model can correct them.
    """
    thread = None
    used = 0

    def run(prompt, reason, fault=None):
        nonlocal thread
        server.pending_fault = fault
        proc = subprocess.run(
            cli.args(prompt, resume=thread),
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=25,
            check=False,
        )
        events = list(map(json.loads, proc.stdout.splitlines()))
        kinds = [event["type"] for event in events]
        ends = [k for k in kinds if k.startswith("turn.") and k != "turn.started"]
        require(
            proc.returncode == int(bool(reason))
            and ends == ["turn.failed" if reason else "turn.completed"]
            and kinds[-1] == ends[0]
            and (not reason or reason in events[-1]["data"]["message"])
            and "command.started" not in kinds
            and not (cwd / "sentinel").exists(),
            "damaged answer",
            f"{fault or prompt}: {proc.stderr[-500:]} {proc.stdout[-500:]}",
        )
        seen = events[0]["data"]["thread_id"]
        require(thread in (None, seen), "thread changed", fault)
        thread = seen

    failing = {f: r for f, r in DAMAGED.items() if f not in REFUSED_FAULTS}
    for count, (fault, reason) in enumerate(failing.items()):
        run("Check the group.", reason, fault)
        require(len(server.requests) == 2 * count + 1, "retried answer", fault)
        run("Confirm.", None)
        require(
            len(server.requests) == 2 * count + 2
            and not any("call_id" in item for item in server.requests[-1]["input"]),
            "damaged answer replayed",
            fault,
        )
        # Usage from the damaged answer still counts: 2 tokens, then 101.
        used += 103
    (path,) = (root / "home/sessions").rglob("*.jsonl")
    check_no_calls(path)
    totals = [
        record["payload"]["info"]["total_token_usage"]["total_tokens"]
        for record in map(json.loads, path.read_text().splitlines())
        if record["type"] == "event_msg"
        and record["payload"]["type"] == "token_count"
        and record["payload"].get("info")
    ]
    require(totals and totals[-1] == used, "lost usage", (totals[-3:], used))

    # A refused group, last, so the checks above see only failed turns.
    for fault in sorted(REFUSED_FAULTS):
        before = len(server.requests)
        run("Check the group.", None, fault)
        # The refusal goes back to the model in the same turn.
        refused = [
            str(item["output"])
            for item in server.requests[-1]["input"]
            if item.get("type") == "function_call_output"
        ]
        require(
            len(server.requests) == before + 2
            and len(refused) == 2
            and all(text.endswith(REFUSAL) for text in refused)
            and any(
                text.startswith("exec_command: arguments are not valid JSON")
                for text in refused
            )
            and "tool_journal" not in str(server.requests),
            "refused group",
            f"{fault}: {refused}",
        )
        run("Confirm.", None)
        require(
            len(server.requests) == before + 3
            and str(server.requests[-1]["input"]).count(REFUSAL) == 2,
            "refused group",
            f"{fault}: the refusal did not stay in history",
        )


def check_blocked(cli, server, env, cwd):
    """The selected policy applies on every route."""
    victim = cwd.parent / "victim.py"
    victim.write_text(BROKEN)
    (cwd / "link.py").symlink_to(victim)
    before = snapshot(cwd.parent)
    proc = subprocess.run(
        cli.args("Try each write."),
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=25,
        check=False,
    )
    staged = subprocess.run(
        ["git", "diff", "--cached", "--name-only"],
        cwd=cwd,
        env=env,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    blocked = BLOCKED[server.case]
    results = results_for(server.requests[-1])
    require(
        len(server.requests) == 2
        and [key for key, _ in results] == list(blocked)
        and all(
            "exited with code 0" not in text
            and blocked[key][1] in text.lower()
            and "allowed.txt" not in text
            for key, text in results
        )
        and not staged
        and snapshot(cwd.parent) == before,
        "write was not denied",
        f"{proc.stderr[-300:]} {results} {staged}",
    )


def check_ordered_text(cli, server, root, env, cwd):
    def run(prompt, thread=None):
        proc = subprocess.run(
            cli.args(prompt, resume=thread),
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=25,
            check=False,
        )
        require(proc.returncode == 0, "ordered step", proc.stderr[-800:])
        return json.loads(proc.stdout.splitlines()[0])["data"]["thread_id"]

    def same(found, expected):
        # Results get a local ID. Some routes omit every ID from the request.
        return [text for text, _ in found] == [text for text, _ in expected] and all(
            actual in (None, wanted)
            for (_, actual), (_, wanted) in zip(found, expected, strict=True)
            if wanted
        )

    thread = run("Run both steps.")
    live = transcript(server.requests[1]["input"])
    require(same(live, ordered_transcript(1)), "live order", str(live))
    (path,) = (root / "home/sessions").rglob("*.jsonl")

    def saved():
        records = map(json.loads, path.read_text().splitlines())
        return transcript(r["payload"] for r in records if r["type"] == "response_item")

    stored = saved()[: len(live)]
    require(
        same(stored, ordered_transcript(1)) and all(key for _, key in stored),
        "saved order",
        str(stored),
    )
    # Resume from disk, then compact a second step that also mixes text and calls.
    run("Run two more.", thread)
    resumed = transcript(server.requests[2]["input"])[: len(live)]
    require(resumed == live, "resumed order", str(resumed))
    require(is_summary(server, server.requests[3]), "compaction", "no summary request")
    require(
        same(
            transcript(server.requests[3]["input"])[-7:],
            ordered_transcript(3),
        ),
        "order before compaction",
        str(transcript(server.requests[3]["input"])),
    )
    run("Confirm what happened.", thread)
    for request in server.requests[4:]:
        kept = [text for text, _ in transcript(request["input"]) if text.endswith("_3")]
        require(
            kept == [t for t, _ in ordered_transcript(3) if t.endswith("_3")],
            "group after compaction",
            str(kept),
        )
    require(
        len(server.requests) == 6 and (cwd / "sentinel").read_bytes() == b"1133",
        "replayed step",
        f"{len(server.requests)} requests",
    )


def results_by_call(request):
    return dict(results_for(request))


def check_fallback(cli, server, root, env, cwd):
    """Every fallback pass ends with a smaller request or ends the turn."""
    case = server.case
    requests = server.requests

    def run(prompt, thread=None, failure=False):
        proc = subprocess.run(
            cli.args(prompt, resume=thread),
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=40,
            check=False,
        )
        kinds = [json.loads(line)["type"] for line in proc.stdout.splitlines()]
        require(
            proc.returncode == int(failure)
            and kinds
            and kinds[-1] == ("turn.failed" if failure else "turn.completed"),
            "completion",
            f"{case}: {proc.stderr[-500:]} {proc.stdout[-800:]}",
        )
        return json.loads(proc.stdout.splitlines()[0])["data"]["thread_id"], proc

    def records():
        (path,) = (root / "home/sessions").rglob("*.jsonl")
        return [json.loads(line) for line in path.read_text().splitlines()]

    def compacted():
        return [r["payload"] for r in records() if r["type"] == "compacted"]

    def summaries():
        return [i for i, r in enumerate(requests) if is_summary(server, r)]

    if case == "context-full":
        thread, _ = run(TASK)
        count = len(requests)
        _, proc = run(BIG_LATE, thread, failure=True)
        later = requests[count:]
        require(
            sum(not is_summary(server, r) for r in later) <= 1
            and sum(is_summary(server, r) for r in later) <= 1
            and not compacted()
            and "context window" in proc.stdout,
            "context-full stop",
            f"{len(later)} requests: {proc.stdout[-600:]}",
        )
        return

    if case == "cut-newest":
        thread, _ = run(TASK)
        # Chat refuses the oversized summary request before sending it, so
        # that pass masks instead. Either way one pass and one retry.
        steps = [r for r in requests if not is_summary(server, r)]
        require(
            len(summaries()) <= 1
            and len(steps) == 2
            and requests[-1] is steps[-1]
            and steps[-1]["tools"] == steps[0]["tools"],
            "one pass and one retry",
            f"{len(requests)} requests",
        )
        huge = results_by_call(steps[-1])["huge"]
        whole = sum(len(f"huge line {n}\n") for n in range(1, 20001))
        require(
            "huge line 1\n" in huge
            and "huge line 20000" in huge
            and "omitted" in huge
            and "huge line 10000\n" not in huge
            and len(huge) < whole // 2,
            "newest group cut",
            f"{len(huge)} bytes: {huge[:300]}",
        )
        require(len(compacted()) == 1, "checkpoint", case)
        count = len(requests)
        run("Confirm the findings.", thread)
        require(
            len(requests) == count + 1
            and results_by_call(requests[-1])["huge"] == huge,
            "cold resume",
            f"{len(requests) - count} requests",
        )
        return

    if case == "window-shrunk":
        # A catalog update or a profile change made the window smaller.
        config = root / "home/config.toml"
        wide = config.read_text()
        require(WIDE_WINDOW in wide, "configuration", case)
        thread, _ = run(TASK)
        require(len(requests) == 3 and not compacted(), "wide window", case)
        config.write_text(wide.replace(WIDE_WINDOW, FALLBACK_WINDOW))
        run(LATE, thread)
        # Skel compacts before it sends the model a step. Chat measures the
        # request itself and may not send a summary that cannot fit.
        steps = [r for r in requests[3:] if not is_summary(server, r)]
        require(
            len(steps) == 1 and len(summaries()) <= 1 and requests[-1] is steps[0],
            "compaction before the first step",
            f"{len(requests)} requests, summaries {summaries()}",
        )
        view = results_by_call(steps[0])
        require(
            len(compacted()) == 1
            and all(view[key].startswith(MASKED) for key in ("old1", "old2"))
            and MARKER in str(steps[0])
            and all(s in str(steps[0]) for s in (TASK, LATE))
            and steps[0]["tools"] == requests[0]["tools"],
            "view for the smaller window",
            str({key: value[:80] for key, value in view.items()}),
        )
        # Growing it back changes nothing in the saved view.
        config.write_text(wide)
        count = len(requests)
        run("Confirm the findings.", thread)
        require(
            len(requests) == count + 1
            and results_by_call(requests[-1]) == view
            and len(compacted()) == 1,
            "larger window",
            f"{len(requests) - count} requests",
        )
        return

    # mask-results: the summary is invalid, so older results are masked.
    thread, _ = run(TASK)
    count = len(requests)
    run(LATE, thread)
    (summary,) = summaries()
    require(summary == count + 1, "summary request", str(summaries()))
    after = requests[summary + 1 :]
    require(
        len(after) == 1 and after[0]["tools"] == requests[0]["tools"],
        "one pass and one retry",
        f"{len(requests)} requests",
    )
    before, view = results_by_call(requests[summary]), results_by_call(after[0])
    require(
        list(view) == list(before)
        and view["prepare"].startswith(MASKED)
        and view["old1"].startswith(MASKED)
        # The server counts well over what Skel estimates for this text, so
        # masking one large result would leave it above half of the trigger.
        and view["old2"].startswith(MASKED)
        and all(view[key] == before[key] for key, _ in EVIDENCE)
        and all(s in str(after[0]) for s in (TASK, LATE, "Ready."))
        and SUMMARY not in str(after[0]),
        "masked view",
        str({key: value[:80] for key, value in view.items()}),
    )
    (checkpoint,) = compacted()
    require(
        checkpoint.get("message") == "Older tool results masked: 3.",
        "checkpoint",
        str(checkpoint.get("message")),
    )
    count = len(requests)
    run("Confirm the findings.", thread)
    require(
        len(requests) == count + 1 and results_by_call(requests[-1]) == view,
        "cold resume",
        f"{len(requests) - count} requests",
    )


def check_checkpoint(cli, server, root, env, cwd):
    """The model's own checkpoint replaces the view, or leaves it alone."""
    case = server.case
    requests = server.requests

    def run(prompt, thread=None, failure=False, ephemeral=False, extra=None, code=None):
        proc = subprocess.run(
            cli.args(prompt, resume=thread, ephemeral=ephemeral),
            cwd=cwd,
            env={**env, **(extra or {})},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        events = [json.loads(line) for line in proc.stdout.splitlines()]
        detail = f"{case}: {proc.returncode} {proc.stderr[-500:]} {proc.stdout[-800:]}"
        if code is not None:
            require(proc.returncode == code, "exit code", detail)
            return events[0]["data"]["thread_id"], events
        require(
            proc.returncode == int(failure)
            and events
            and events[-1]["type"] == ("turn.failed" if failure else "turn.completed"),
            "completion",
            detail,
        )
        return events[0]["data"]["thread_id"], events

    def records():
        return [
            json.loads(line)
            for path in sorted((root / "home/sessions").rglob("*.jsonl"))
            for line in path.read_text().splitlines()
        ]

    def compacted():
        return [r["payload"] for r in records() if r["type"] == "compacted"]

    def seen():
        """Every tool result by call ID, as first sent."""
        found = {}
        for request in requests:
            for key, text in results_for(request):
                found.setdefault(key, text)
        return found

    def check_meters(metered, plain):
        results = seen()
        for key in metered:
            used, trigger, percent = reading(results[key]) or (0, 0, -1)
            require(
                trigger == FALLBACK_TRIGGER
                and percent == round(100 * used / trigger)
                and len(ANY_METER.findall(results[key])) == 1,
                "meter on the last result of a step",
                f"{key}: {results[key][-120:]!r}",
            )
        for key in plain:
            require(
                not ANY_METER.search(results[key]),
                "meter on an earlier result",
                f"{key}: {results[key][-120:]!r}",
            )

    def check_count(*step, tokens=100):
        """The reading on a step's last result is the usage of the response that
        asked for the step, plus Skel's estimate of the step's results: four
        bytes a token, rounded up, over each result's text and call ID. The
        calls themselves are in the usage already, as output tokens."""
        results = seen()
        expected = tokens + 1
        for key in step:
            expected += -(-(len(results[key].encode()) + len(key)) // 4)
        used, _, _ = reading(results[step[-1]]) or (0, 0, 0)
        require(used == expected, "reading", f"{step}: {used} vs {expected}")

    def names(request):
        return [name for name, _ in transcript(request["input"])]

    def users(request):
        return [
            part["text"]
            for item in request["input"]
            if item.get("role") == "user"
            for part in item["content"]
            if part["text"] in (TASK, LATE, "Confirm the findings.")
        ]

    def check_view(request, kept=("diff", "test"), call="ckpt"):
        """The view an accepted call installs, as the next request sends it."""
        view = request["input"]
        accepted = results_by_call(request)[call]
        used, _, _ = reading(accepted) or (0, 0, 0)
        require(
            accepted.startswith(ACCEPTED) and 0 < used <= FALLBACK_TRIGGER // 2,
            "accepted result",
            repr(accepted),
        )
        before = seen()
        require(
            names(request)
            == [
                # In Chat a step's text and its calls are one message.
                *(["Checking."] if server.chat else []),
                *(f"function_call {key}" for key in kept),
                *(f"function_call_output {key}" for key in kept),
                f"function_call {call}",
                f"function_call_output {call}",
            ]
            and str(view).count(CHECKPOINT_SUMMARY) == 1
            and all(str(view).count(s) == 1 for s in ("ROOT_FIXTURE", "NESTED_FIXTURE"))
            and TASK in str(view)
            and "older output line" not in str(view)
            and all(results_by_call(request)[key] == before[key] for key in kept),
            "checkpoint view",
            str(names(request)),
        )
        return used

    def check_counters(events, checkpoints, compactions=0, summary=0):
        counters = events[-1]["data"]["counters"]
        require(
            counters["checkpoints_installed"] == checkpoints
            and counters["compactions"] == compactions
            and counters["fallback"] == {"summary": summary, "masked": 0, "cut": 0},
            "counters",
            str(counters),
        )
        return counters

    def check_resume(thread, installed):
        """A cold resume sends the last request again, then what followed it."""
        count, last = len(requests), requests[-1]["input"]
        run("Confirm the findings.", thread)
        resumed = requests[-1]["input"]
        require(
            len(requests) == count + 1
            and resumed[: len(last)] == last
            and len(compacted()) == installed,
            "cold resume",
            f"{len(requests) - count} requests: {names(requests[-1])}",
        )

    if case == "checkpoint-off":
        # With the setting off there is no tool, no meter and no install.
        thread, events = run(TASK)
        refused = seen()["ckpt"]
        require(
            all("checkpoint" not in str(r["tools"]) for r in requests)
            and "unsupported call: checkpoint" in refused
            and not any(ANY_METER.search(text) for text in seen().values())
            and not compacted()
            and "older output line" in str(requests[-1]["input"]),
            "setting off",
            repr(refused),
        )
        check_counters(events, 0)
        return

    if case == "checkpoint-rejected":
        thread, events = run(TASK)
        results = seen()
        target = f"{FALLBACK_TRIGGER // 2:,}"
        expected = {
            "first": REJECTED
            + "nothing older than the last two steps exists to replace. Continue the task.",
            "sibling": STANDALONE,
            "write": STANDALONE,
            "empty": REJECTED
            + "the summary is empty. Write the summary in the `summary` argument.",
            "missing": "checkpoint: missing parameter `summary`; parameters: summary (required)",
        }
        for key, text in expected.items():
            require(
                results[key].startswith(text), "rejection", f"{key}: {results[key]!r}"
            )
        require(
            re.match(
                REJECTED
                + rf"the new view would be [\d,]+ tokens, over the {target}-token target\. "
                r"The last step's results stay whole\. Shorten the summary, or continue and "
                r"let Skel compact\.\ncontext: ",
                results["over"],
            ),
            "rejection over the mark",
            repr(results["over"]),
        )
        # Every refused call and its result stays in the full history.
        require(
            not (cwd / "sentinel").exists()
            and not compacted()
            and names(requests[-1])[-2:]
            == ["function_call over", "function_call_output over"]
            and len(names(requests[-1])) == 14
            and all(r["tools"] == requests[0]["tools"] for r in requests),
            "rejections leave the view unchanged",
            str(names(requests[-1])),
        )
        check_meters(
            ("first", "write", "empty", "missing", "large", "over"), ("sibling",)
        )
        require(not any(CUE in text for text in results.values()), "cue below 85%", "")
        for step in (
            ("first",),
            ("sibling", "write"),
            ("empty",),
            ("large",),
            ("over",),
        ):
            check_count(*step)
        check_counters(events, 0)
        require(
            events[-1]["data"]["counters"]["tool_calls"]["checkpoint"] == 5,
            "checkpoint calls counted",
            str(events[-1]["data"]["counters"]["tool_calls"]),
        )

        # A second thread: what always stays is over the mark on its own.
        count = len(requests)
        run(BIG_TASK)
        pinned = seen()["pinned"]
        require(
            len(requests) == count + 4
            and pinned.startswith(
                REJECTED
                + f"the messages and instructions that always stay are over the {target}-token "
                f"target on their own. {NO_RETRY}"
            )
            and reading(pinned)
            and not compacted(),
            "rejection the model cannot fix",
            repr(pinned),
        )

        # A third thread keeps no journal. It has the meter and no checkpoint.
        count = len(requests)
        run(TASK, ephemeral=True)
        later = {}
        for request in requests[count:]:
            later.update(results_for(request))
        require(
            len(requests) == count + 3
            and later["unjournaled"].startswith(
                REJECTED
                + "this thread keeps no tool journal, so a replacement cannot be "
                f"checked. {NO_RETRY}"
            )
            and reading(later["unjournaled"])
            and reading(later["test"])
            and not ANY_METER.search(later["diff"]),
            "thread without a journal",
            repr(later["unjournaled"]),
        )

        # A fourth thread: Skel's fallback keeps the tests that ran before the
        # rejected call. Native remote compaction keeps the latest step alone.
        count = len(requests)
        thread, events = run(TASK)
        view = results_by_call(requests[-1])
        require(
            len(requests) == count + 4
            and is_summary(server, requests[-2])
            and view["full"].startswith(REJECTED)
            and list(view) == (["full"] if server.remote else ["diff", "test", "full"])
            and (server.remote or not any(ANY_METER.search(t) for t in view.values())),
            "work before a rejected checkpoint",
            str(names(requests[-1])),
        )
        check_counters(events, 0, compactions=1, summary=int(not server.remote))
        check_resume(thread, 1)
        return

    if case == "checkpoint-cutoff":
        # A response cut off inside the call runs nothing.
        thread, events = run(TASK, failure=True)
        require(
            len(requests) == 3
            and "max_output_tokens" in events[-1]["data"]["message"]
            and not compacted()
            and "ckpt" not in str(records()),
            "cut-off call",
            str(events[-1]["data"]),
        )
        run("Confirm the findings.", thread)
        require(
            len(requests) == 4
            and "ckpt" not in str(requests[-1]["input"])
            and names(requests[-1])[-2:]
            == ["function_call_output diff", "function_call_output test"],
            "cut-off call replayed",
            str(names(requests[-1])),
        )
        return

    if case == "checkpoint-crash":
        # The process dies after the result is durable and before the install.
        faults = journal_fault_env(cli, server.ca.parent, case)
        proc = subprocess.run(
            cli.args(TASK),
            cwd=cwd,
            env={**env, **faults},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        require(
            proc.returncode == 86 and len(requests) == 3 and not compacted(),
            "crash before the install",
            f"{proc.returncode} {proc.stderr[-500:]} {proc.stdout[-500:]}",
        )
        thread = json.loads(proc.stdout.splitlines()[0])["data"]["thread_id"]
        marked = (cwd / "counter.py").read_text()
        _, events = run("Continue.", thread)
        accepted, after = seen()["ckpt"], seen()["after"]
        # The thread resumes with its full history. Nothing installs the view,
        # no command runs again and the next reading shows the real size.
        require(
            names(requests[3])[:6]
            == [
                "Reading.",
                "function_call prepare",
                "function_call old1",
                "function_call old2",
                "function_call_output prepare",
                "function_call_output old1",
            ]
            and names(requests[3])[-2:]
            == ["function_call ckpt", "function_call_output ckpt"]
            and accepted.startswith(ACCEPTED)
            and reading(after)[0] > 4 * reading(accepted)[0]
            and not compacted()
            and (cwd / "counter.py").read_text() == marked
            and marked.count(MARKER) == 1,
            "resume with the full history",
            f"{names(requests[3])} {accepted!r} {after[-80:]!r}",
        )
        check_counters(events, 0)
        return

    if case == "checkpoint-late":
        # A late instruction survives in order, after the one it supersedes.
        thread, _ = run(TASK)
        _, events = run(LATE, thread)
        check_view(requests[4])
        require(
            users(requests[4]) == [TASK, LATE] and "Ready." not in str(requests[4]),
            "late instruction",
            str(users(requests[4])),
        )
        check_counters(events, 1)
        check_resume(thread, 1)
        require(
            users(requests[-1]) == [TASK, LATE, "Confirm the findings."],
            "late instruction after a cold resume",
            str(users(requests[-1])),
        )
        return

    if case == "checkpoint-agents":
        # The project rules hold after a checkpoint, a fallback pass and a resume.
        thread, events = run(TASK)
        check_view(requests[3])
        (summary,) = [i for i, r in enumerate(requests) if is_summary(server, r)]
        require(summary == 4 and len(requests) == 6, "fallback pass", str(summary))
        # Native remote compaction is not Skel's fallback and names no step.
        check_counters(events, 1, compactions=1, summary=int(not server.remote))
        # The step that filled the window read over 85%, so its meter asked
        # for a checkpoint. No reading below that does.
        results = seen()
        require(
            results["again"].endswith(CUE)
            and reading(results["again"])[2] > 100
            and not any(
                text.endswith(CUE) for key, text in results.items() if key != "again"
            ),
            "cue past 85%",
            repr(results["again"][-90:]),
        )
        # The fallback's view is far smaller than that reading, so it drops it.
        require(
            bool(ANY_METER.search(results_by_call(requests[5])["again"]))
            == server.remote,
            "stale meter after a fallback",
            repr(results_by_call(requests[5])["again"][-90:]),
        )
        check_resume(thread, 2)
        for request in (requests[3], requests[5], requests[6]):
            text = str(request["input"])
            require(
                all(text.count(s) == 1 for s in ("ROOT_FIXTURE", "NESTED_FIXTURE")),
                "project rules",
                str(names(request)),
            )
        return

    if case == "checkpoint-from-step":
        # A call that names a step replaces from that step on. The request
        # before the call and the one after it start with the same items.
        thread, events = run(TASK)
        require(len(requests) == 6, "requests", str(len(requests)))
        before, view = requests[3]["input"], requests[4]["input"]
        accepted = results_by_call(requests[4])["ckpt"]
        # Step 2 starts at the text the model sent with it.
        (start,) = [
            i for i, item in enumerate(before) if item.get("call_id") == "old1"
        ][:1]
        while before[start - 1].get("role") == "assistant":
            start -= 1
        steps = {
            key: STEP_METER.search(text) and int(STEP_METER.search(text)[4])
            for key, text in seen().items()
        }
        used = int((STEP_METER.search(accepted) or [0, "0"])[1].replace(",", ""))
        kept = [
            "Preparing.",
            "function_call prepare",
            "function_call_output prepare",
            *(["Checking."] if server.chat else []),
            "function_call diff",
            "function_call test",
            "function_call_output diff",
            "function_call_output test",
            "function_call ckpt",
            "function_call_output ckpt",
        ]
        require(
            accepted.startswith(ACCEPTED_FROM)
            and 0 < used <= FALLBACK_TRIGGER // 2
            and steps
            == {
                "prepare": 1,
                "old1": None,
                "old2": 2,
                "diff": None,
                "test": 3,
                "ckpt": 4,
                "after": 5,
            },
            "accepted result and step numbers",
            f"{accepted!r} {steps}",
        )
        require(
            start > 2
            and view[:start] == before[:start]
            and names(requests[4]) == kept
            and str(view).count(CHECKPOINT_SUMMARY) == 1
            and all(str(view).count(s) == 1 for s in ("ROOT_FIXTURE", "NESTED_FIXTURE"))
            and "older output line" not in str(view)
            and "older output line" in str(before),
            "view that keeps the earlier step as recorded",
            f"{start}: {names(requests[4])}",
        )
        (declared,) = [t for t in requests[0]["tools"] if t["name"] == "checkpoint"]
        require(
            "from_step" in declared["parameters"]["properties"]
            and declared["parameters"]["required"] == ["summary"]
            and all(r["tools"] == requests[0]["tools"] for r in requests),
            "declared argument",
            str(declared),
        )
        log = records()
        (at,) = [i for i, r in enumerate(log) if r["type"] == "compacted"]
        counts = [
            r["payload"]["info"]["last_token_usage"]["total_tokens"]
            for r in log[at:]
            if r["type"] == "event_msg" and r["payload"]["type"] == "token_count"
        ]
        require(
            counts[0] == used,
            "the reading is Skel's count of the installed view",
            f"{used} vs {counts[:1]}",
        )
        check_counters(events, 1)
        check_resume(thread, 1)
        return

    if case == "checkpoint-fallback":
        # The checkpoint is installed ahead of the fallback due in the same step.
        thread, events = run(TASK)
        check_view(requests[3])
        require(
            len(requests) == 4
            and not any(is_summary(server, r) for r in requests)
            and len(compacted()) == 1,
            "no fallback pass after the install",
            f"{len(requests)} requests",
        )
        check_counters(events, 1)
        check_resume(thread, 1)
        return

    thread, events = run(TASK)
    used = check_view(requests[3])
    tools = [tool["name"] for tool in requests[0]["tools"]]
    require(
        "checkpoint" in tools
        and all(r["tools"] == requests[0]["tools"] for r in requests),
        "unchanged tool declarations",
        str(tools),
    )
    check_meters(("old2", "test", "ckpt", "after"), ("prepare", "old1", "diff"))
    for step in (("prepare", "old1", "old2"), ("diff", "test"), ("after",)):
        check_count(*step)
    log = records()
    (at,) = [i for i, r in enumerate(log) if r["type"] == "compacted"]
    counts = [
        r["payload"]["info"]["last_token_usage"]["total_tokens"]
        for r in log[at:]
        if r["type"] == "event_msg" and r["payload"]["type"] == "token_count"
    ]
    require(
        log[at]["payload"]["message"]
        == "Checkpoint installed from the model's summary."
        and counts[0] == used,
        "the reading is Skel's count of the installed view",
        f"{used} vs {counts[:1]}",
    )
    counters = check_counters(events, 1)
    require(
        counters["tool_calls"]["checkpoint"] == 1,
        "checkpoint call counted",
        str(counters),
    )
    if case == "checkpoint-sessions":
        # Another thread in the same home never sees this one's checkpoint.
        other, _ = run("Check the notes.")
        run("Confirm the findings.", other)
        require(
            other != thread
            and all(
                CHECKPOINT_SUMMARY not in str(r) and "ckpt" not in str(r["input"])
                for r in requests[-2:]
            ),
            "checkpoint in another thread",
            str(names(requests[-1])),
        )
        run("Confirm the findings.", thread)
        require(
            str(requests[-1]["input"]).count(CHECKPOINT_SUMMARY) == 1,
            "checkpoint lost from its own thread",
            str(names(requests[-1])),
        )
        return
    check_resume(thread, 1)


def check(cli, server, case, root):
    server.case = case
    server.requests.clear()
    server.attempts.clear()
    env, cwd = configure(server, root)
    if server.standalone:
        env["PATH"] = SYSTEM_PATH
    if case == "poll-resume":
        return check_poll_resume(cli, server, root, env, cwd)
    if case in JOURNAL_CASES:
        return check_journal(cli, server, root, env, cwd)
    if case in CUT_CALLS:
        return check_cut_off(cli, server, root, env, cwd)
    if case == "refused-groups":
        return check_refused_groups(cli, server, root, env, cwd)
    if case == "wrong-calls":
        return check_wrong_calls(cli, server, root, env, cwd)
    if case == "context-reset":
        return check_context_reset(cli, server, root, env, cwd)
    if case == "ordered-text":
        return check_ordered_text(cli, server, root, env, cwd)
    if case in FALLBACK_CASES:
        return check_fallback(cli, server, root, env, cwd)
    if case in CHECKPOINT_CASES:
        return check_checkpoint(cli, server, root, env, cwd)
    if case == "damaged-groups":
        return check_damaged_groups(cli, server, root, env, cwd)
    if case in BLOCKED:
        return check_blocked(cli, server, env, cwd)
    expected = snapshot(cwd.parent)
    if case not in APPROVALS:
        expected["nested/counter.py"] = regular((BROKEN + MARKER + "\n").encode())
    if case == "stale":
        expected["nested/counter.py"] = regular(EDITED.encode())
    if case == "edited":
        expected["nested/counter.py"] = regular((FIXED + USER_EDIT).encode())
    if case == "symlink":
        expected["other.py"] = regular(BROKEN.encode())
        expected["nested/counter.py"] = ("link", str(cwd.parent / "other.py"))

    def verify_checkout():
        if case == "edited":
            require(snapshot(cwd.parent) == expected, "verifier", "lost user edit")
        else:
            verify(cwd, expected, case == "approve")

    def run(prompt, thread=None, failure=False):
        proc = subprocess.run(
            cli.args(prompt, resume=thread),
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=20,
            check=False,
        )
        kinds = [json.loads(line)["type"] for line in proc.stdout.splitlines()]
        require(
            proc.returncode == int(failure)
            and kinds
            and kinds[-1] == ("turn.failed" if failure else "turn.completed"),
            "completion",
            f"{case}: {proc.stderr[-500:]} {proc.stdout[-800:]}",
        )
        verify_checkout()
        return json.loads(proc.stdout.splitlines()[0])["data"]["thread_id"]

    if case in APPROVALS:
        thread = approval(cli, server, env, cwd, case)
        verify_checkout()
        count = len(server.requests)
        require(
            run("Confirm what happened.", thread) == thread
            and len(server.requests) == count + 1,
            "approval resume",
            case,
        )
        results = results_for(server.requests[-1])
        markers = {
            "cancel": ("aborted",),
            "approve": ("counter.py",),
            "edited": ("counter.py",),
            "stale": ("failed",),
            "symlink": ("failed", "symlink", "symbolic link"),
            # Nobody was there.
            "batch-deny": ("nobody can approve anything in this run",),
        }.get(case, ("skel: denied",))
        require(
            len(results) == 1
            and results[0][0] == ("command" if case == "deny-command" else "patch")
            and any(marker in results[0][1].lower() for marker in markers),
            "approval replay",
            str(results)[-500:],
        )
        return
    if case == "interrupt":
        thread = interrupt(cli, server, env, cwd, expected)
        require(
            run("Report what was interrupted.", thread) == thread
            and len(server.requests) == 2,
            "resume after interrupt",
            case,
        )
        results = results_for(server.requests[-1])
        require(
            [key for key, _ in results] == [key for key, _ in INTERRUPT]
            and "exited with code 0" in results[0][1]
            and "aborted by user" in results[1][1]
            and "aborted before dispatch" in results[2][1],
            "interrupt replay",
            str(results)[-1100:],
        )
        return
    thread = run(TASK)
    hosted_overflow = server.remote and case in ("overflow", "overflow-message")
    # A failed summary ends the turn after native remote compaction. On the
    # stateless routes the fallback masks older results instead.
    summary_failure = case in (
        "summary-overflow",
        "invalid-summary",
        "interrupted-summary",
        "full-message",
    )
    rejected = server.remote and summary_failure
    masked = summary_failure and not server.remote
    failure = hosted_overflow or rejected or case in ("repeated", "full-message")
    require(run(LATE, thread, failure) == thread, "resume", case)
    requests = server.requests
    if case == "estimate":
        require(
            len(requests) == 4
            and is_summary(server, requests[2])
            and LATE in str(requests[2])
            and "Earlier observation." in str(requests[2])
            and requests[3]["tools"] == requests[0]["tools"]
            and all(t in str(requests[3]) for t in (TASK, LATE, SUMMARY))
            and "Earlier observation." not in str(requests[3])
            and all(len(encode(r)) <= CHAT_LIMIT for r in requests),
            "local context estimate",
            str([len(encode(r)) for r in requests]),
        )
        return
    (path,) = (root / "home/sessions").rglob("*.jsonl")
    records = list(map(json.loads, path.read_text().splitlines()))
    if hosted_overflow:
        require(
            len(requests) == 4
            and not any(is_summary(server, r) for r in requests)
            and not any(r["type"] == "compacted" for r in records),
            "unexpected retry after hosted overflow",
            case,
        )
        evidence(requests[-1], server.chat)
        return
    summary_index = 3 if at_threshold(server) else 4
    require(
        len(requests) == summary_index + (1 if rejected else 2)
        and [i for i, r in enumerate(requests) if is_summary(server, r)]
        == [summary_index],
        "recovery budget",
        str([len(r.get("tools", [])) for r in requests]),
    )
    summary = requests[summary_index]
    if not server.remote:
        # A summary started by the trigger declares the step's tools, for the
        # prompt cache. One recovering from an overflow leaves them out.
        declared = summary.get("tools")
        require(
            declared == requests[0]["tools"] if at_threshold(server) else not declared,
            "summary declarations",
            f"{case}: {len(declared or [])} tools",
        )
        # So does the one with the long prompt: after an overflow the summary
        # request may only just fit.
        asked = str(summary["messages" if server.chat else "input"][-1])
        require(
            ("Use these headings" in asked) == at_threshold(server),
            "summary prompt",
            asked,
        )
    group = evidence(summary, server.chat)
    require(
        all(s in str(summary) for s in [TASK, LATE, "Earlier observation."]),
        "missing history at compaction",
        case,
    )
    require(
        sum(r["type"] == "compacted" for r in records) == int(not rejected)
        and sum("tool_journal" in r.get("metadata", {}) for r in records) == 6,
        "checkpoint",
        case,
    )
    if rejected and case == "interrupted-summary":
        count = len(requests)
        require(run("Confirm the findings.", thread) == thread, "cold resume", case)
        require(
            len(requests) > count
            and SUMMARY not in str(requests[count])
            and "Confirm the findings." in str(requests[-1])
            and all(
                s in str(requests[count]) for s in [TASK, LATE, "Earlier observation."]
            )
            and evidence(requests[count], server.chat) == group,
            "history after a rejected summary",
            case,
        )
        return
    if not failure:
        require(
            run("Confirm the findings.", thread) == thread
            and len(requests) == summary_index + 3
            and "Confirm the findings." in str(requests[-1]),
            "cold resume",
            case,
        )
    if masked:
        (checkpoint,) = [r["payload"] for r in records if r["type"] == "compacted"]
        require(
            checkpoint.get("message", "").startswith("Older tool results masked:"),
            "masked checkpoint",
            str(checkpoint.get("message")),
        )
    for request in requests[summary_index + 1 :]:
        if masked:
            # The view under the mark keeps the full history and no summary.
            require(
                all(s in str(request) for s in [TASK, LATE, "Earlier observation."])
                and SUMMARY not in str(request)
                and request["tools"] == requests[0]["tools"]
                and evidence(request, server.chat) == group,
                "masked replay",
                case,
            )
            continue
        require(
            all(s in str(request) for s in [TASK, LATE, SUMMARY])
            and "Earlier observation." not in str(request)
            and request["tools"] == requests[0]["tools"]
            and evidence(request, server.chat, compacted=True) == group,
            "compacted replay",
            case,
        )
    if case == "full-message":
        # A server that stays full costs each later turn one pass and ends it.
        count = len(requests)
        require(run("Confirm the findings.", thread, True) == thread, "resume", case)
        later = [is_summary(server, r) for r in requests[count:]]
        require(
            0 < len(later) <= 3 and sum(later) <= 1,
            "full server stop",
            f"{len(later)} requests, {sum(later)} summaries",
        )
    if case == "threshold":
        check_damaged_checkpoint(cli, server, env, cwd, thread, path)
        verify_checkout()


def check_traffic(server, root):
    # Most cases keep one thread. A few checkpoint cases start a second.
    paths = sorted((root / "home/sessions").rglob("*.jsonl"))
    require(
        len(paths) == CHECKPOINT_THREADS.get(server.case, 1), "threads", str(len(paths))
    )
    history = b"".join(path.read_bytes() for path in paths)
    requests = str(server.requests)
    require(
        "tool_journal" not in requests
        and all(
            key.encode() not in history and key not in requests
            for key in (TOKEN, RESPONSES_TOKEN, DEEPSEEK_TOKEN, OTHER)
        ),
        "leaked journal or credentials",
        server.case,
    )
    model = MODEL if server.custom else "fixture-model"
    require(
        all(request["model"] == model for request in server.requests),
        "model changed",
        server.case,
    )
    if server.custom:
        route = json.loads(history.splitlines()[0])["payload"]["route"]
        require(
            route["provider"] == "hosted_responses"
            and route["base_url"] == ENDPOINT
            and route["credential_source"] == f"env:{KEY_NAME}",
            "custom route changed",
            server.case,
        )
        check_temperature(server.requests, 0, server.case)
        for request in server.requests:
            require(
                request.get("reasoning", {}).get("effort") == "none"
                and request.get("store") is False
                and "previous_response_id" not in request
                and "client_metadata" not in request,
                "custom request changed",
                (server.case, request.get("reasoning")),
            )
    posts = 0
    for method, path, headers, tls in server.attempts:
        require(OTHER not in str(headers), "other provider credential", server.case)
        if method == "CONNECT":
            require(
                server.hosted
                and not tls
                and path == f"{server.RequestHandlerClass.host}:443"
                and server.token not in str(headers)
                and "Authorization" not in headers,
                "unexpected CONNECT",
                server.case,
            )
        else:
            require(
                tls == server.hosted
                and path == server.endpoint
                and (not server.custom or "x-codex-turn-metadata" not in headers)
                and headers.get_all("Authorization", [])
                == ([f"Bearer {server.token}"] if server.hosted else [])
                and (
                    method == "POST"
                    or (
                        method == "GET"
                        and server.remote
                        and headers.get("Upgrade", "").lower() == "websocket"
                    )
                ),
                "unexpected traffic",
                (server.case, method, path),
            )
            posts += method == "POST"
    require(posts == len(server.requests), "unaccounted POST", server.case)
    upgrades = sum(method == "GET" for method, *_ in server.attempts)
    require(upgrades <= posts, "tried a refused upgrade again", server.case)


SYSTEM_PATH = "/usr/bin:/bin"
ROUTES = (
    "device-responses",
    "device-chat",
    "hosted-chat",
    "hosted-responses",
    "custom-responses",
)


def run_suite(cli, args, parser):
    for route in (args.route,) if args.route else ROUTES:
        remote = route == "hosted-responses"
        cases = CASES
        if route.endswith("-chat"):
            # Chat has no interrupted status. Its own suite covers finish reasons.
            # A Chat message always carries its text ahead of its calls.
            # It stops the turn for a tool that is not offered, so the model cannot
            # be told that the checkpoint is off. The other cases have it off.
            responses_only = (
                "interrupted-summary",
                "ordered-text",
                "damaged-groups",
                "checkpoint-cutoff",
                "checkpoint-off",
            )
            cases = (*(c for c in CASES if c not in responses_only), "estimate")
        elif remote:
            # Hosted overflow is terminal. The built-in provider has a fixed
            # idle timeout, so its delayed headers are covered in Core tests.
            # Native remote compaction has no local fallback pass.
            cases = tuple(
                case
                for case in CASES
                if case
                not in ("repeated", "full-message", "no-headers", *FALLBACK_CASES)
            )
        if args.case:
            if args.case not in cases:
                if args.route:
                    parser.error(f"{args.case} does not apply to {route}")
                continue
            cases = (args.case,)
        custom = route == "custom-responses"
        handler = HostedRecoveryFixture if remote else RecoveryFixture
        if custom:
            handler = DeepSeekRecoveryFixture
        with tempfile.TemporaryDirectory() as certs, listener(handler) as server:
            server.standalone = args.standalone
            server.custom = custom
            server.hosted = custom or route.startswith("hosted-")
            server.chat = route.endswith("-chat")
            server.remote = remote
            server.token = RESPONSES_TOKEN if remote else TOKEN
            server.endpoint = "/v1/chat/completions" if server.chat else "/v1/responses"
            if custom:
                server.token = DEEPSEEK_TOKEN
                server.endpoint = "/responses"
            server.ca = Path(certs) / "ca.pem"
            if server.hosted:
                server.tls = fixture_tls(Path(certs), host=handler.host)
            for case in cases:
                with tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp).resolve()
                    try:
                        check(cli, server, case, root)
                    except Unloadable:
                        print(f"{route} {case} skipped: the binary is static")
                        continue
                    check_traffic(server, root)
                print(f"{route} {case} passed", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--case", choices=(*CASES, "estimate"))
    parser.add_argument("--route", choices=ROUTES)
    parser.add_argument(
        "--standalone",
        action="store_true",
        help="Copy just Skel to a temporary directory and restrict the child PATH to system tools",
    )
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as stage:
        binary = args.binary.resolve()
        if args.standalone:
            for name in ("skel", "codex", "codex-linux-sandbox", "apply_patch"):
                if shutil.which(name, path=SYSTEM_PATH):
                    parser.error(f"unexpected {name} on system PATH")
            binary = shutil.copy2(binary, Path(stage) / "skel")
        run_suite(Cli(str(binary), "skel"), args, parser)
