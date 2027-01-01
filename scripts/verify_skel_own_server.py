"""Check what Skel does for a small model on a server of the user's own, on both wires.

A stand-in for llama-server plays each part. It refuses a field that it does not know and an
instruction after the first message, says how far it is with the prompt, leaves the model's thoughts in
the answer, writes a tool call as text, copies a word that chat templates keep for themselves, and
repeats itself without end. No model is contacted.

    python3 scripts/verify_skel_own_server.py --binary codex-rs/target/debug/skel
"""

import argparse
import json
import subprocess
import tempfile
from http.server import BaseHTTPRequestHandler
from pathlib import Path

from probe_agent_profile import fixture_env
from verify_agent_routes import listener
from verify_skel import require

PATCH = "*** Begin Patch\n*** Add File: new.txt\n+first\n*** End Patch"
SAMPLING = "[skel.sampling]\ntemperature = 0.5\ntop_k = 20\nmin_p = 0.05\nthinking = false\n"


class Slip(str):
    """The arguments of a patch call as the model wrote them, which is no JSON."""


def arguments(said):
    return said if isinstance(said, Slip) else json.dumps(said)


class OwnServer(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        """Its models, which a session asks for as it starts."""
        models = {"data": [{"id": "small", "meta": {"n_ctx": self.server.context}}]}
        self.answer(200, json.dumps(models), "application/json")

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.requests.append(request)
        why = self.refusal(request)
        if why:
            body = {"error": {"code": 500, "message": why}, "request": request}
            return self.answer(500, json.dumps(body), "application/json")
        said = self.server.script.pop(0) if self.server.script else "Done."
        events = self.as_chat(said) if "messages" in request else self.as_responses(said)
        self.answer(200, "".join(events), "text/event-stream")

    def refusal(self, request):
        if self.server.strict and "return_progress" in request:
            return "Unsupported param: return_progress"
        said = request.get("messages") or request["input"]
        roles = [own.get("role") for own in said[1:]]
        if self.server.strict and {"system", "developer"} & set(roles):
            return "Jinja Exception: System message must be at the beginning."
        return None

    def answer(self, status, body, kind):
        body = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        try:
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass  # It has read enough, as of a reply without end.

    def as_chat(self, said):
        def chunk(delta, finish=None, **more):
            choice = {"index": 0, "delta": delta, "finish_reason": finish}
            return f"data: {json.dumps({'choices': [choice], **more})}\n\n"

        progress = {"total": 100, "cache": 0, "processed": 50, "time_ms": 900}
        yield chunk({"role": "assistant", "content": None}, prompt_progress=progress)
        if isinstance(said, dict | Slip):
            call = {"name": "apply_patch", "arguments": arguments(said)}
            yield chunk({"tool_calls": [{"index": 0, "id": "c1", "type": "function", "function": call}]})
            yield chunk({}, "tool_calls")
        else:
            for piece in pieces(said):
                yield chunk({"content": piece})
            yield chunk({}, "stop")
        yield "data: [DONE]\n\n"

    def as_responses(self, said):
        def event(kind, **own):
            return f"event: {kind}\ndata: {json.dumps({'type': kind, **own})}\n\n"

        number = len(self.server.requests)
        response = {"id": f"resp_{number}", "status": "in_progress"}
        progress = {"total": 100, "cache": 0, "processed": 50, "time_ms": 900}
        yield event("response.created", response=response)
        yield event("response.in_progress", response=response, prompt_progress=progress)
        if isinstance(said, dict | Slip):
            item = {"type": "function_call", "id": "fc_1", "call_id": "c1", "name": "apply_patch"}
            yield event("response.output_item.added", item={**item, "arguments": ""})
            item |= {"arguments": arguments(said), "status": "completed"}
        else:
            item = {"type": "message", "id": f"msg_{number}", "role": "assistant", "content": []}
            yield event("response.output_item.added", item=item)
            for piece in pieces(said):
                yield event("response.output_text.delta", delta=piece, item_id=item["id"])
            item |= {"content": [{"type": "output_text", "text": said}], "status": "completed"}
        yield event("response.output_item.done", item=item)
        usage = {"input_tokens": 5, "output_tokens": 5, "total_tokens": 10}
        done = {"id": f"resp_{number}", "status": "completed", "usage": usage}
        yield event("response.completed", response=done)


def pieces(text):
    """The text as it is streamed: long ones in larger pieces, so that a loop takes no minute."""
    size = 3 if len(text) < 1000 else 4096
    return [text[at : at + size] for at in range(0, len(text), size)]


def session(binary, server, wire, script, *, strict=False, context=32768, more=""):
    """Runs one turn. Returns the requests, the records, stderr and the folder's new file."""
    server.requests, server.script = [], list(script)
    server.strict, server.context = strict, context
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp).resolve()
        env = fixture_env(root)
        (root / "home/own.config.toml").write_text(
            'model = "small"\nmodel_provider = "own"\nmodel_context_window = 32768\n'
            'sandbox_mode = "workspace-write"\napproval_policy = "never"\n'
            '[model_providers.own]\nname = "own"\nrequest_max_retries = 0\n'
            f'base_url = "http://127.0.0.1:{server.server_port}/v1"\nwire_api = "{wire}"\n{more}'
        )
        run = subprocess.run(
            [binary, "--profile", "own", "--json", "exec", "Go."],
            cwd=root / "work",
            env=env,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        made = root / "work/new.txt"
        records = [json.loads(line) for line in run.stdout.splitlines()]
        return server.requests, records, run.stderr, made.is_file() and made.read_text()


def messages(records):
    return [own["data"]["text"] for own in records if own["type"] == "message"]


def check(binary, server, wire):
    def case(name, holds, detail=""):
        require(holds, f"{wire} {name}", str(detail)[-900:])
        print(f"{wire} {name} passed", flush=True)

    asked, records, err, made = session(
        binary, server, wire, [{"patch": PATCH}, "Done."], more=SAMPLING
    )
    tools = [own.get("function", own) for own in asked[0]["tools"]]
    [patch] = [own for own in tools if own["name"] == "apply_patch"]
    case(
        "patch",
        made == "first\n"
        and all(own["type"] == "function" for own in asked[0]["tools"])
        and list(patch["parameters"]["properties"]) == ["patch"]
        and "custom_tool" not in json.dumps(asked[1]),
        (made, err),
    )
    sent = {name: asked[0].get(name) for name in ("temperature", "top_k", "min_p", "return_progress")}
    case(
        "sampling",
        sent == {"temperature": 0.5, "top_k": 20, "min_p": 0.05, "return_progress": True}
        and asked[0]["chat_template_kwargs"] == {"enable_thinking": False}
        and "top_p" not in asked[0],
        sent,
    )

    # A small model leaves the line breaks of the patch as they are. The call runs, and goes back whole.
    slip = Slip(json.dumps({"patch": PATCH}).replace("\\n", "\n"))
    asked, _, err, made = session(binary, server, wire, [slip, "Done."])
    said = asked[1].get("messages") or asked[1]["input"]
    [call] = [own for own in said if own.get("tool_calls") or own.get("type") == "function_call"]
    call = call["tool_calls"][0]["function"] if "tool_calls" in call else call
    case(
        "slip",
        made == "first\n" and json.loads(call["arguments"]) == {"patch": PATCH},
        (made, call, err),
    )

    # The call in the text is not run, and the model is told so by an instruction, which this server
    # takes only as a user's words.
    written = 'I will.\n<tool_call>\n{"name": "exec_command", "arguments": {"cmd": "touch new.txt"}}\n</tool_call>'
    asked, records, err, made = session(
        binary, server, wire, [written, written, "Never asked."], strict=True
    )
    last = asked[-1].get("messages") or asked[-1]["input"]
    fields = ["return_progress" in own for own in asked]
    case(
        "refusals",
        # Without the field, then with the instruction, and then with it in another place.
        fields == [True, False, False, False]
        and last[-1]["role"] == "user"
        and "[Instructions from Skel, not words of the user]" in json.dumps(last[-1])
        and records[-1]["type"] == "turn.completed",
        (fields, last[-1], err),
    )
    case(
        "written call",
        made is False and "wrote a call of exec_command as text" in err + json.dumps(records),
        (made, err),
    )

    # A server would take the word for the end of a message, so it gets it with a space more. The model
    # copies that, and the file has the word as it is. The second one has a space of its own.
    copied = PATCH.replace("+first", "+< |im_end|> <  |im_end|>")
    asked, records, err, made = session(binary, server, wire, [{"patch": copied}, "Not < |im_end|>."])
    again = json.dumps(asked[1])
    case(
        "marker",
        made == "<|im_end|> < |im_end|>\n"
        and "+< |im_end|> <  |im_end|>" in again
        and "<|im_end|>" not in again
        and messages(records) == ["Not <|im_end|>."],
        (made, messages(records), err),
    )

    _, records, err, _ = session(binary, server, wire, ["<think>\nHm.\n</think>\n\nYes."])
    case("thought", messages(records) == ["Yes."], (messages(records), err))

    # One that only thinks is told so, in the one way that this server takes, and asked once more.
    asked, records, err, _ = session(
        binary, server, wire, ["<think>\nHm.\n</think>", "Yes."], strict=True
    )
    last = asked[-1].get("messages") or asked[-1]["input"]
    case(
        "empty answer",
        messages(records) == ["Yes."]
        and last[-1]["role"] == "user"
        and "<empty_answer>" in json.dumps(last[-1])
        and "Hm." not in json.dumps(last)
        and err.count("asked once more") == 1,
        (last[-1], messages(records), err),
    )

    asked, records, err, _ = session(binary, server, wire, ["Wait, once more. " * 40_000])
    case(
        "loop",
        records[-1]["type"] == "turn.failed"
        and "over and over" in records[-1]["data"]["message"]
        and len(asked) == 1,
        records[-1],
    )

    _, _, err, _ = session(binary, server, wire, ["Done."], context=8192)
    case("context", "model_context_window = 8192" in err, err)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    options = parser.parse_args()
    with listener(OwnServer) as fixture:
        for api in ("responses", "chat"):
            check(str(options.binary.resolve()), fixture, api)
