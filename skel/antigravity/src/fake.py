"""Stands in for `agy acp` and `agy usage`. It asks no model and sends nothing anywhere."""

import json
import os
import subprocess
import sys

ARGS = sys.argv[1:]
CASE = open(os.path.join(os.path.dirname(os.path.realpath(__file__)), "case")).read()


def out(line):
    print(json.dumps({"jsonrpc": "2.0", **line}), flush=True)


if "usage" in ARGS:
    if CASE == "signed_out":
        sys.exit(1)
    buckets = [
        {"id": "gemini-weekly", "remaining_fraction": 0.75, "reset_time": "2027-01-05T16:10:49Z"},
        {"id": "gemini-5h", "remaining_fraction": 1},
    ]
    print(json.dumps({"command": {"data": {"groups": [{"buckets": buckets}]}}}))
    sys.exit(0)

HOME = ARGS[ARGS.index("--gemini-dir") + 1]
settings = json.load(open(HOME + "/antigravity-cli/settings.json"))
server = json.load(open(HOME + "/config/mcp_config.json"))["mcpServers"]["skel"]
agent = open(".agents/agents/skel.md").read()
extra = {"SECRET_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"} & set(os.environ)
if settings != {"useG1Credits": False} or server["timeoutSeconds"] != -1 or extra:
    sys.exit(3)
HEAD = "excludeDefaultComponents: true\ntools: []\n---\n"
if HEAD + "Be Skel\n" not in agent and HEAD + "You are Skel" not in agent:
    sys.exit(4)

tools = subprocess.Popen(
    [server["command"], *server["args"]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
)
asked = 0


def tool(method, params):
    global asked
    asked += 1
    line = {"jsonrpc": "2.0", "id": asked, "method": method, "params": params}
    tools.stdin.write(json.dumps(line) + "\n")
    tools.stdin.flush()
    return json.loads(tools.stdout.readline())


def update(**own):
    out({"method": "session/update", "params": {"sessionId": "s", "update": own}})


def say(text):
    update(sessionUpdate="agent_message_chunk", content={"type": "text", "text": text})


def options(model, effort):
    def option(name, kind, now, values):
        values = [{"value": value} for value in values]
        return {"id": name, "category": kind, "currentValue": now, "options": values}

    models = ["gemini-4-neon", "gemini-4-hydrogen"]
    return [
        option("model", "model", model, models),
        option("thought", "thought_level", effort, ["low", "medium", "high"]),
    ]


def use(name, **arguments):
    called = tool("tools/call", {"name": name, "arguments": arguments})["result"]
    return called["content"][0]["text"], called["isError"]


def whole(prompt):
    """A turn against the whole of Skel. What went wrong is in the answer."""
    if "Without tools" in prompt:
        # A new process has the conversation from Skel.
        return say("REPLAY-35" if "FIXED-35" in prompt else "nothing came before")
    _, wrong = use("read", file="counter.py")
    text, _ = use("read", path="counter.py", toolSummary="Read counter.py")
    if not wrong or "return n - 1" not in text:
        return say("read failed: " + text)
    patch = """*** Begin Patch
*** Update File: counter.py
@@
-    return n - 1
+    return n + 1
*** End Patch
"""
    text, _ = use("apply_patch", patch=patch)
    say("FIXED-35" if CASE == "whole_repair" else "REFUSED-35")


tool("initialize", {"protocolVersion": "2025-11-25"})
names = [own["name"] for own in tool("tools/list", {})["result"]["tools"]]
now = ["gemini-4-hydrogen", "high"]
for line in sys.stdin:
    line = json.loads(line)
    method, params, result = line.get("method"), line.get("params", {}), {}
    if method == "initialize":
        result = {"agentInfo": {"version": "1.5.0" if CASE == "old" else "1.6.7"}}
    elif method == "session/new":
        tier = "standard-tier" if CASE == "team" else "g1-pro-tier"
        meta = {"antigravity": {"tier": {"id": tier}}}
        result = {"sessionId": "s", "_meta": meta, "configOptions": options(*now)}
    elif method == "session/set_config_option":
        now[params["configId"] == "thought"] = params["value"]
        result = {"configOptions": options(*now)}
    elif method == "session/prompt":
        if CASE == "stuck":
            continue
        if CASE == "gone":
            sys.exit(0)
        if CASE == "signed_out":
            out({"id": line["id"], "error": {"code": -32000, "message": "Authentication required"}})
            continue
        if CASE == "foreign":
            update(sessionUpdate="tool_call", toolCallId="1", name="run_command")
            continue
        if CASE == "limit":
            say("\n\u26a0 Individual quota reached. Resets in 2h.\n")
        elif CASE.startswith("whole_"):
            whole(params["prompt"][0]["text"])
        else:
            prompt = params["prompt"][0]["text"]
            say("Reading. ")
            called = tool("tools/call", {"name": names[0], "arguments": {"path": "calc.py"}})
            say(called["result"]["content"][0]["text"] + "|" + prompt)
        result = {"stopReason": "end_turn"}
    if "id" in line and method:
        out({"id": line["id"], "result": result})
