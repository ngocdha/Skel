
# A session, in the order that Claude Code 2.1.355 was seen to write its events.
if "--input-format" in args:
    import time
    from pathlib import Path

    MODEL = args[args.index("--model") + 1]
    assert MODEL in ("claude-haiku-5-5", "claude-sonnet-5-6")
    EFFORT = args[args.index("--effort") + 1]
    assert EFFORT in ("low", "medium", "high")
    assert args == base + [
        "--print",
        "--verbose",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--include-partial-messages",
        "--model",
        MODEL,
        "--effort",
        EFFORT,
        "--no-session-persistence",
        "--tools",
        "",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--permission-mode",
        "dontAsk",
        "--allowedTools",
        "mcp__skel__*",
        "--settings",
        settings,
        "--thinking-display",
        "summarized",
    ]
    for key in (
        "CLAUDE_AGENT_SDK_MCP_NO_PREFIX",
        "CLAUDE_CODE_DISABLE_ATTACHMENTS",
        "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS",
        "CLAUDE_CODE_DISABLE_CLAUDE_MDS",
        "CLAUDE_CODE_DISABLE_FAST_MODE",
        "DISABLE_COMPACT",
    ):
        assert os.environ[key] == "1", key
    # Both models have their whole window: Skel sets nothing that would cut it.
    assert "CLAUDE_CODE_DISABLE_1M_CONTEXT" not in os.environ
    logs = Path(logs)
    with (logs / "fixture-invocations").open("a") as log:
        print(os.environ.get("CLAUDE_CODE_ENTRYPOINT", "unset"), file=log)
    context, queued, replies, wires = [], [], {}, {}
    state = {"sent": 0, "rated": False, "tools": [], "usage": 0}
    PATCH = "*** Begin Patch\n*** Update File: counter.py\n@@\n-    return n - 1\n+    return n + 1\n*** End Patch\n"

    def emit(kind, **fields):
        print(json.dumps({"type": kind, **fields}), flush=True)

    def stream(kind, **fields):
        emit("stream_event", event={"type": kind, **fields}, parent_tool_use_id=None)

    def usage_reply():
        state["usage"] += 1
        credits = {"is_enabled": False, "credits_can_pay": "no"}
        if case == "credits_on" or (case == "credits_later" and state["usage"] > 1):
            credits["is_enabled"] = True
        if case == "credits_can_pay":
            credits["credits_can_pay"] = "yes"
        if case == "credits_unknown":
            credits = None
        if case == "credits_odd":
            credits["is_enabled"] = "maybe"
        limits = {"five_hour": {"utilization": 7}, "extra_usage": credits}
        # Claude Code answers from its own copy of the page, and often has none.
        away = case == "usage_unavailable"
        return {
            "subscription_type": {"other_plan": "pro", "no_plan": None}.get(case, "team"),
            "rate_limits_available": not away,
            "rate_limits": None if away else limits,
        }

    def take():
        """Read one line and file it. Everything arrives on one pipe."""
        line = sys.stdin.readline()
        if not line:
            sys.exit()
        message = json.loads(line)
        if message["type"] == "user":
            assert message["client_composed"] is True
            queued.append(message)
        elif message["type"] == "control_response":
            reply = message["response"]
            replies[reply["request_id"]] = reply["response"]["mcp_response"]
        else:
            request = message["request"]
            if request["subtype"] == "initialize":
                state["system"] = request["systemPrompt"]
                state["servers"] = request["sdkMcpServers"]
                reply = {
                    "claude_code_version": "0.0.0" if case == "version" else "2.1.355",
                    "account": {
                        "apiProvider": "bedrock" if case == "provider" else "firstParty",
                        **({"apiKeySource": "user"} if case == "account_key" else {}),
                    },
                }
            elif request["subtype"] == "mcp_status":
                reply = {"mcpServers": []}
            else:
                assert request["subtype"] == "get_usage"
                reply = usage_reply()
            emit(
                "control_response",
                response={
                    "subtype": "error" if case == "refused" else "success",
                    "request_id": message["request_id"],
                    "response": reply,
                },
            )

    def mcp(method, params=None, notify=False):
        state["sent"] += 1
        key = f"mcp-{state['sent']}"
        body = {"jsonrpc": "2.0", "method": method, "params": params or {}}
        if not notify:
            body["id"] = state["sent"]
        emit(
            "control_request",
            request_id=key,
            request={"subtype": "mcp_message", "server_name": "skel", "message": body},
        )
        return key

    def wait(key):
        while key not in replies:
            take()
        return replies.pop(key)

    def lifecycle(message, kind):
        emit("command_lifecycle", command_uuid=message["uuid"], state=kind)

    def start(message, lost=False):
        if not lost:
            lifecycle(message, "started")
        context.append({"user": [b["text"] for b in message["message"]["content"]]})

    def init():
        names = [t["name"] for t in state["tools"]]
        servers = [{"name": "skel", "status": "connected"}] if state["servers"] else []
        if case == "disconnected":
            servers[0]["status"] = "failed"
        emit(
            "system",
            subtype="init",
            tools=names + (["Bash"] if case == "extra_tool" else []),
            plugins=[{"name": "extra"}]
            if case == "plugin"
            else [{"name": "cc-plugin-sec-default"}]
            if managed
            else [],
            skills=[],
            mcp_servers=servers,
            apiKeySource="user" if case == "init_key" else "none",
            model="other" if case == "init_model" else MODEL,
            claude_code_version="2.1.355",
        )

    def script():
        """The next model step: played from the prompt, or Skel's repair."""
        said = next(c["user"] for c in reversed(context) if "user" in c)
        # Behind what a person says, Skel notes which commands still run.
        latest = next(own for own in reversed(said) if "<command_sessions>" not in own)
        done = [c for c in context if "result" in c]
        if "SCRIPT:" in latest:
            steps = json.loads(latest.split("SCRIPT:", 1)[1].split("\n")[0])
            since = max(i for i, c in enumerate(context) if "user" in c)
            return steps[sum("step" in c for c in context[since:])]
        if not state["tools"]:
            return {"text": "SUMMARY-35"}
        known = json.dumps(context)
        if "REPLAY-35" in latest:
            assert "FIXED-35" in known and "return n - 1" in known
            return {"text": "REPLAY-35"}
        if "return n - 1" not in known.split("Repair increment", 1)[-1]:
            return {"calls": [["1", "read", {"path": "counter.py"}]], "text": "Reading."}
        told = [text for c in context for text in c.get("user", [])]
        # A patch that came back as an error is sent again, without the fault.
        tries = sum(1 for c in context if c.get("step", {}).get("patch"))
        ran = any(c.get("patch") and not c.get("error") for c in context)
        if not ran and not any('"name":"apply_patch"' in text for text in told):
            fault = {} if invocation != "1" or not done or tries else {"fault": case}
            name = "2" + "r" * tries
            call = [name, "apply_patch", {"patch": PATCH}]
            return {"calls": [call], "patch": True, **fault}
        return {"text": "FIXED-35"}

    def rate(fault):
        if fault == "no_rate" or (state["rated"] and not fault):
            return
        info = {"status": "allowed", "isUsingOverage": False, "overageStatus": "rejected"}
        info.update(
            {
                "quota": {
                    "status": "rejected",
                    "rateLimitType": "five_hour",
                    "resetsAt": 4102444800,
                },
                "quota_credits": {"status": "rejected", "overageStatus": "allowed"},
                "overage": {"isUsingOverage": True},
                "overage_in_use": {"overageInUse": True},
                "overage_allowed": {"overageStatus": "allowed"},
                "overage_enabled": {"overageEnabled": True},
                "credits_required": {"errorCode": "credits_required"},
                "warning": {"status": "allowed_warning"},
                "warning_unknown": {"status": "allowed_warning", "overageStatus": None},
            }.get(fault, {})
        )
        state["rated"] = True
        emit("rate_limit_event", rate_limit_info=info)

    def fail(error, status, **more):
        """A notice in place of the answer, then the result, as for a refused request."""
        emit(
            "assistant",
            error=error,
            api_error_status=status,
            message={"model": "<synthetic>", "content": [{"type": "text", "text": "x"}]},
            **more,
        )
        reason = more.get("api_error", "api_error")
        emit(
            "result",
            subtype="success",
            is_error=True,
            api_error_status=status,
            terminal_reason=reason,
        )
        sys.exit(1)

    def refuse(call, reason):
        """Claude Code answers such a call itself, and never asks Skel for it."""
        error = f"<tool_use_error>{reason}</tool_use_error>"
        block = {"type": "tool_result", "content": error, "is_error": True}
        block["tool_use_id"] = call[0]
        emit("user", message={"role": "user", "content": [block]})
        context.append({"result": call[0], "text": error, "error": True})

    def respond(step, fault):
        """Write one model response. Returns the calls that were asked for early,
        and the ones that Claude Code answered itself."""
        text, calls = step.get("text", ""), list(step.get("calls", []))
        own = []
        if fault == "hang":
            if os.fork() == 0:
                (logs / "fixture-child").write_text(str(os.getpid()))
                time.sleep(15)
                (logs / "orphan").touch()
                os._exit(0)
            time.sleep(15)
        if fault == "retry":
            emit("system", subtype="api_retry")
        if fault == "hook":
            emit("system", subtype="hook_started")
        if fault == "auth":
            fail("authentication_failed", 401)
        if fault in ("quota", "quota_credits"):
            rate(fault)
            fail("rate_limit", 429)
        if fault == "rate_limit":
            fail("rate_limit", 429)
        if fault == "billing":
            fail("billing_error", 400)
        if fault == "revoked":
            fail("authentication_failed", 403, api_error="token_revoked")
        if fault == "overloaded":
            fail("server_error", 529)
        if fault == "too_long":
            fail("invalid_request", 400, api_error="prompt_too_long")
        if fault == "bad_request":
            fail("unknown", 400)
        emit("system", subtype="status", status="requesting")
        emit("system", subtype="thinking_tokens", estimated_tokens=1)
        served = "other" if fault == "changed_model" else MODEL
        count = {"input_tokens": 10, "output_tokens": 1}
        count |= {"cache_read_input_tokens": 5, "cache_creation_input_tokens": 2}
        stream("message_start", message={"model": served, "usage": count})
        if fault == "garbage":
            print("{", flush=True)
        if fault == "duplicate_field":
            print('{"type":"system","type":"system"}', flush=True)
        if fault == "oversized":
            print("x" * (9 << 20), flush=True)
        if fault == "truncated":
            print('{"type":"stream', end="", flush=True)
            sys.exit()
        if fault == "child":
            emit("assistant", parent_tool_use_id="x", message={"model": MODEL})
        if fault == "permission":
            emit(
                "control_request", request_id="p", request={"subtype": "can_use_tool"}
            )
        index = -1
        # Each block is a thought of its own. One may be empty or hidden.
        for thought in step.get("thoughts", ["SHOWN-", "THOUGHT"]):
            index += 1
            kind = "redacted_thinking" if thought is None else "thinking"
            stream("content_block_start", index=index, content_block={"type": kind})
            for part in thought or "":
                delta = {"type": "thinking_delta", "thinking": part}
                stream("content_block_delta", index=index, delta=delta)
            delta = {"type": "signature_delta", "signature": "SIGNED"}
            stream("content_block_delta", index=index, delta=delta)
            stream("content_block_stop", index=index)
        if text:
            index += 1
            stream("content_block_start", index=index, content_block={"type": "text"})
            for part in (text[:3], text[3:]):
                delta = {"type": "text_delta", "text": part}
                stream("content_block_delta", index=index, delta=delta)
            content = [{"type": "text", "text": text}]
            emit("assistant", message={"model": MODEL, "content": content})
            stream("content_block_stop", index=index)
        if fault == "server_tool":
            block = {"type": "server_tool_use", "name": "web_search"}
            stream("content_block_start", index=9, content_block=block)
        for call in calls:
            index += 1
            wire = json.dumps(call[2])
            if fault == "schema":
                wire = wire[:-1] + ', "extra": 1}'
            if fault == "duplicate_key":
                wire = '{"path": "other", ' + wire[1:]
            if fault == "bad_arguments":
                wire = wire[:-1]
            if fault in ("wrong_type", "wrong_overage"):
                wire = json.dumps({key: 7 for key in call[2]})
            if fault == "second_wrong" and call is not calls[0]:
                wire = "{}"
            if fault == "second_unknown" and call is not calls[0]:
                call[1] = "not_a_tool"
            if fault == "unknown":
                call[1] = "not_a_tool"
            if fault == "native":
                call[1] = "Bash"
            if fault == "duplicate_id":
                call[0] = "1"
            block = {"type": "tool_use", "id": call[0], "name": call[1], "input": {}}
            stream("content_block_start", index=index, content_block=block)
            for part in ("", wire[:9], wire[9:]):
                delta = {"type": "input_json_delta", "partial_json": part}
                stream("content_block_delta", index=index, delta=delta)
            emit("assistant", message={"model": MODEL, "content": [block]})
            stream("content_block_stop", index=index)
            try:
                wires[call[0]] = json.loads(wire)
            except ValueError:
                own.append(call)
                refuse(call, "InputValidationError: input could not be parsed as JSON.")
                continue
            if call[1] not in [t["name"] for t in state["tools"]]:
                own.append(call)
                refuse(call, f"Error: No such tool available: {call[1]}")
        reason = "tool_use" if calls else "end_turn"
        if fault in ("max_tokens", "refusal", "pause_turn", "model_context_window_exceeded"):
            reason = fault
        searches = {"web_search_requests": int(fault == "server_usage")}
        stream(
            "message_delta",
            delta={"stop_reason": None if fault == "no_stop" else reason},
            usage={"output_tokens": 7, "server_tool_use": searches},
        )
        first = calls and calls[0] not in own and not step.get("parallel")
        early = [mcp_call(calls[0])] if first else []
        stream("message_stop")
        rate("overage" if fault == "wrong_overage" else fault if fault in RATES else "")
        if fault == "second_answer":
            stream("message_start", message={"model": MODEL, "usage": count})
        if fault == "compact":
            emit("system", subtype="compact_boundary")
        if fault == "denied":
            emit("system", subtype="permission_denied")
        return early, own

    def mcp_call(item):
        meta = {"claudecode/toolUseId": item[0]}
        # As JavaScript reads them: a repeated key keeps its last value.
        sent = wires[item[0]] if isinstance(wires[item[0]], dict) else {}
        return mcp("tools/call", {"name": item[1], "arguments": sent, "_meta": meta})

    RATES = (
        "no_rate overage overage_in_use overage_allowed overage_enabled "
        "credits_required warning warning_unknown"
    ).split()

    def turn(message):
        start(message)
        init()
        while True:
            step = script()
            fault = step.get("fault", "")
            fault = {"cancel": "hang"}.get(fault, fault)
            with (logs / "fixture-requests").open("a") as log:
                seen = {"process": invocation, "system": state["system"]}
                seen["effort"] = EFFORT
                print(json.dumps({**seen, "context": context}), file=log)
            early, own = respond(step, fault)
            context.append({"step": step})
            if not step.get("calls"):
                break
            calls = [call for call in step["calls"] if call not in own]

            if step.get("parallel"):
                keys = [(item, mcp_call(item)) for item in reversed(calls)]
            else:
                keys = (
                    (item, early.pop() if early else mcp_call(item)) for item in calls
                )
            for item, key in keys:
                reply = wait(key)["result"]
                emit("user", message={"role": "user", "content": []})
                told = {"result": item[0], "text": reply["content"][0]["text"]}
                if reply.get("isError"):
                    told["error"] = True
                if step.get("patch"):
                    told["patch"] = True
                context.append(told)
            # Whatever was queued by now joins the next request of this turn.
            while queued:
                assert queued[0]["priority"] == "next"
                start(queued.pop(0), lost=step.get("fault") == "lost_steer")
        result = step.get("text", "")
        emit(
            "result",
            subtype="success",
            is_error=fault == "result_error",
            permission_denials=[],
            result=result,
        )
        lifecycle(message, "completed")

    while "servers" not in state:
        take()
    if state["servers"]:
        version = wait(mcp("initialize", {"protocolVersion": "2025-11-25"}))
        assert version["result"]["protocolVersion"] == "2025-11-25"
        wait(mcp("notifications/initialized", notify=True))
        assert "error" in wait(mcp("server/discover"))
        state["tools"] = wait(mcp("tools/list"))["result"]["tools"]
        assert all(t["_meta"]["anthropic/alwaysLoad"] for t in state["tools"])
    while True:
        while not queued:
            take()
        turn(queued.pop(0))
