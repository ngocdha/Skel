//! Unit tests for the Antigravity (`agy`) wire-protocol flow (`flow.rs`).
//!
//! Verifies `/word` slash-command escaping (`as_written`), 10 KiB tool output truncation,
//! 55-character tool-name filtering, `toolSummary` stripping, foreign-tool rejection, and
//! in-step argument self-correction retries.

use super::*;
use pretty_assertions::assert_eq;

fn request(messages: Value) -> Request {
    let input = json!({
        "model": "gemini-4-neon", "effort": "low",
        "messages": messages,
        "tools": [{"function": {"name": "read", "description": "Read", "parameters": {
            "type": "object", "properties": {"path": {"type": "string"}},
            "required": ["path"], "additionalProperties": false}}}],
    });
    Request::read(&serde_json::to_vec(&input).unwrap()).unwrap()
}

fn first() -> Value {
    json!([{"role": "system", "content": "Be Skel"}, {"role": "user", "content": "Go"}])
}

fn options(model: &str, effort: &str) -> Value {
    json!([
        {"id": "model", "category": "model", "currentValue": model,
            "options": [{"value": "gemini-4-neon"}, {"value": "gemini-helium"}]},
        {"id": "think", "category": "thought_level", "currentValue": effort,
            "options": [{"value": "low"}, {"value": "high"}]},
    ])
}

fn quiet() -> impl FnMut(Piece<'_>) {
    |_| {}
}

fn fine(_: &str, _: &Value) -> Result<(), String> {
    Ok(())
}

/// What is written to `agy`, without who it is for.
fn agy(flow: &mut Flow) -> Vec<Value> {
    let own = flow.take().into_iter().filter_map(|out| match out {
        Out::Agy(line) => Some(line),
        Out::Tools(..) => None,
    });
    own.collect()
}

fn results(flow: &mut Flow) -> Vec<(usize, Value)> {
    let own = flow.take().into_iter().filter_map(|out| match out {
        Out::Tools(to, line) => Some((to, line["result"].clone())),
        Out::Agy(_) => None,
    });
    own.collect()
}

fn reply(flow: &mut Flow, result: Value) -> Result<Option<Step>> {
    let line = json!({"jsonrpc": "2.0", "id": flow.sent, "result": result});
    flow.receive(&line, &mut quiet())
}

fn update(flow: &mut Flow, update: Value) -> Result<Option<Step>> {
    let params = json!({"sessionId": "s", "update": update});
    flow.receive(
        &json!({"method": "session/update", "params": params}),
        &mut quiet(),
    )
}

fn say(flow: &mut Flow, text: &str) -> Result<Option<Step>> {
    let content = json!({"type": "text", "text": text});
    let own =
        json!({"sessionUpdate": "agent_message_chunk", "messageId": "step-1", "content": content});
    update(flow, own)
}

fn call(flow: &mut Flow, id: u64, name: &str, arguments: Value) -> Result<Option<Step>> {
    let params = json!({"name": name, "arguments": arguments});
    let line = json!({"id": id, "method": "tools/call", "params": params});
    flow.serve(0, &line, &fine)
}

fn open(request: &Request) -> Flow {
    let mut flow = Flow::new(request, "/empty", "t");
    reply(&mut flow, json!({"agentInfo": {"version": "1.6.7"}})).unwrap();
    let own = json!({"sessionId": "s", "_meta": {"antigravity": {"tier": {"id": "g1-pro-tier"}}}, "configOptions": options("gemini-helium", "high")});
    reply(&mut flow, own).unwrap();
    reply(
        &mut flow,
        json!({"configOptions": options("gemini-4-neon", "high")}),
    )
    .unwrap();
    assert!(!flow.idle());
    reply(
        &mut flow,
        json!({"configOptions": options("gemini-4-neon", "low")}),
    )
    .unwrap();
    assert!(flow.idle());
    flow.take();
    flow
}

fn begun() -> Flow {
    let request = request(first());
    let mut flow = open(&request);
    flow.begin(&request).unwrap();
    flow.take();
    flow
}

fn why(result: Result<Option<Step>>) -> String {
    result.unwrap_err().to_string()
}

#[test]
fn a_session_opens_with_the_model_and_the_effort_that_were_asked_for() {
    let request = request(first());
    let mut flow = Flow::new(&request, "/empty", "t");
    let asked = agy(&mut flow);
    assert_eq!(asked[0]["method"], "initialize");
    reply(&mut flow, json!({"agentInfo": {"version": "1.6.7"}})).unwrap();
    let asked = agy(&mut flow);
    assert_eq!(asked[0]["params"]["cwd"], "/empty");
    reply(
        &mut flow,
        json!({"sessionId": "s", "_meta": {"antigravity": {"tier": {"id": "g1-pro-tier"}}}, "configOptions": options("gemini-helium", "high")}),
    )
    .unwrap();
    let asked = &agy(&mut flow)[0]["params"];
    assert_eq!(
        *asked,
        json!({"sessionId": "s", "configId": "model", "value": "gemini-4-neon"})
    );
    reply(
        &mut flow,
        json!({"configOptions": options("gemini-4-neon", "high")}),
    )
    .unwrap();
    assert_eq!(agy(&mut flow)[0]["params"]["configId"], "think");
    // It says that it chose another one.
    let other = reply(
        &mut flow,
        json!({"configOptions": options("gemini-4-neon", "high")}),
    );
    assert_eq!(why(other), NO_EFFORT);
}

#[test]
fn another_version_or_a_missing_model_ends_the_start() {
    let request = request(first());
    let mut flow = Flow::new(&request, "/empty", "t");
    let old = reply(&mut flow, json!({"agentInfo": {"version": "1.5.9"}}));
    assert_eq!(why(old), VERSION);
    let mut flow = Flow::new(&request, "/empty", "t");
    reply(&mut flow, json!({"agentInfo": {"version": "1.6.8"}})).unwrap();
    let none = reply(
        &mut flow,
        json!({"sessionId": "s", "_meta": {"antigravity": {"tier": {"id": "g1-pro-tier"}}}, "configOptions": []}),
    );
    assert_eq!(why(none), NO_MODEL);
}

#[test]
fn a_call_is_a_step_and_its_result_goes_to_who_asked() {
    let request = request(first());
    let mut flow = begun();
    let usage = |input, output| {
        json!({"sessionUpdate": "usage_update", "_meta": {"antigravity": {"turnUsage":
            {"inputTokens": input, "outputTokens": output, "cachedReadTokens": 1, "thoughtTokens": 2}}}})
    };
    say(&mut flow, "Looking").unwrap();
    update(&mut flow, usage(100, 10)).unwrap();
    let own = json!({"path": "a", "toolSummary": "Read a"});
    let step = call(&mut flow, 7, "read", own).unwrap().unwrap();
    assert_eq!(step.text, "Looking");
    assert_eq!(step.calls[0].arguments, json!({"path": "a"}));
    let first_usage = step.usage.unwrap();
    assert_eq!((first_usage.input, first_usage.output), (101, 10));
    assert!(flow.idle());

    let id = &step.calls[0].id;
    let mut all = first();
    let asked = json!({"role": "assistant", "content": "Looking", "tool_calls": [
        {"id": id, "function": {"name": "read", "arguments": "{\"path\":\"a\"}"}}]});
    let told = json!({"role": "tool", "tool_call_id": id, "content": "text"});
    all.as_array_mut().unwrap().extend([asked, told]);
    let next = self::request(all.clone());
    assert!(flow.continues(&next) && !flow.continues(&request));
    flow.begin(&next).unwrap();
    let sent = results(&mut flow);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, 0);
    assert_eq!(sent[0].1["content"][0]["text"], "text");

    // The model is asked again, and its counts go on from the first.
    update(&mut flow, usage(250, 15)).unwrap();
    say(&mut flow, "Done").unwrap();
    let step = reply(&mut flow, json!({"stopReason": "end_turn"}))
        .unwrap()
        .unwrap();
    assert_eq!((step.text.as_str(), step.calls.len()), ("Done", 0));
    assert_eq!(step.usage.unwrap().input, 150);

    // What was said before can't change under it, and there has to be something new.
    let done = json!({"role": "assistant", "content": "Done"});
    all.as_array_mut().unwrap().push(done);
    assert!(!flow.continues(&self::request(all.clone())));
    all.as_array_mut()
        .unwrap()
        .push(json!({"role": "user", "content": "More"}));
    assert!(flow.continues(&self::request(all.clone())));
    all[1]["content"] = "Other".into();
    assert!(!flow.continues(&self::request(all)));
}

#[test]
fn a_message_that_comes_during_a_call_goes_before_the_result() {
    let mut flow = begun();
    let earlier = flow.sent;
    let step = call(&mut flow, 7, "read", json!({"path": "a"}))
        .unwrap()
        .unwrap();
    let id = &step.calls[0].id;
    let mut all = first();
    all.as_array_mut().unwrap().extend([
        json!({"role": "assistant", "content": null, "tool_calls": [
            {"id": id, "function": {"name": "read", "arguments": "{\"path\":\"a\"}"}}]}),
        json!({"role": "tool", "tool_call_id": id, "content": "text"}),
        json!({"role": "user", "content": "And b"}),
    ]);
    let next = request(all);
    assert!(flow.continues(&next));
    flow.begin(&next).unwrap();
    let out = flow.take();
    assert!(matches!(&out[0], Out::Agy(line) if line["params"]["prompt"][0]["text"] == "And b"));
    assert_eq!(out.len(), 1);
    // The first prompt ends as the second joins it. That is not the end of the turn.
    let over = json!({"id": earlier, "result": {"stopReason": "end_turn"}});
    assert_eq!(flow.receive(&over, &mut quiet()).unwrap(), None);
    // It says that the second one is there, so now the result can go.
    assert_eq!(results(&mut flow).len(), 1);
    say(&mut flow, "Both").unwrap();
    let step = reply(&mut flow, json!({"stopReason": "end_turn"})).unwrap();
    assert_eq!(step.unwrap().text, "Both");
}

#[test]
fn calls_that_come_together_run_one_after_the_other() {
    let mut flow = begun();
    let one = call(&mut flow, 1, "read", json!({"path": "a"})).unwrap();
    assert_eq!(
        call(&mut flow, 2, "read", json!({"path": "b"})).unwrap(),
        None
    );
    let id = one.unwrap().calls[0].id.clone();
    let mut all = first();
    all.as_array_mut().unwrap().extend([
        json!({"role": "assistant", "content": null, "tool_calls": [
            {"id": id, "function": {"name": "read", "arguments": "{\"path\":\"a\"}"}}]}),
        json!({"role": "tool", "tool_call_id": id, "content": "text"}),
    ]);
    flow.begin(&request(all)).unwrap();
    let two = flow.called(&fine).unwrap().unwrap();
    assert_eq!(two.calls[0].arguments, json!({"path": "b"}));
    assert!(two.calls[0].id != id && two.usage.is_none());
}

#[test]
fn a_wrong_call_goes_back_and_the_third_ends_the_turn() {
    let mut flow = begun();
    for wrong in [json!({}), json!({"path": "a", "other": 1})] {
        assert_eq!(call(&mut flow, 1, "read", wrong).unwrap(), None);
        let sent = results(&mut flow);
        assert_eq!(sent[0].1["isError"], true);
    }
    assert_eq!(why(call(&mut flow, 1, "shell", json!({}))), WRONG);
    // What the host knows of a tool counts too.
    let mut flow = begun();
    let params = json!({"name": "read", "arguments": {"path": "a"}});
    let line = json!({"id": 1, "method": "tools/call", "params": params});
    let refused = flow.serve(0, &line, &|_, _| Err("not today".into()));
    assert_eq!(refused.unwrap(), None);
    let sent = results(&mut flow);
    assert!(
        sent[0].1["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("not today")
    );
}

#[test]
fn only_skels_own_tools_are_allowed() {
    let ask = |name: &str| {
        let mut flow = begun();
        let options = json!([{"optionId": "y", "kind": "allow_once"}, {"optionId": "n", "kind": "reject_once"}]);
        let params = json!({"sessionId": "s", "toolCall": {"name": name}, "options": options});
        let line = json!({"id": "1", "method": "session/request_permission", "params": params});
        let went = flow.receive(&line, &mut quiet());
        let said = agy(&mut flow)[0]["result"]["outcome"]["optionId"].clone();
        (went.is_ok(), said)
    };
    assert_eq!(ask("mcp_skel_read"), (true, "y".into()));
    for other in [
        "run_command",
        "mcp_skel_shell",
        "mcp_other_read",
        "read",
        "manage_task",
    ] {
        assert_eq!(ask(other), (false, "n".into()), "{other}");
    }
    let seen = |name: &str| {
        update(
            &mut begun(),
            json!({"sessionUpdate": "tool_call", "name": name}),
        )
    };
    assert!(seen("mcp_skel_read").is_ok() && seen("manage_task").is_ok());
    assert_eq!(why(seen("run_command")), FOREIGN);
    assert_eq!(
        why(update(&mut begun(), json!({"sessionUpdate": "tool_call"}))),
        FOREIGN
    );
}

#[test]
fn a_notice_is_a_failure_and_not_an_answer() {
    let after = |text: &str| {
        let mut flow = begun();
        assert_eq!(say(&mut flow, text).unwrap(), None);
        reply(&mut flow, json!({"stopReason": "end_turn"})).unwrap_err()
    };
    let limit = after("\n\u{26a0} Individual quota reached. Please upgrade. Resets in 2h30m0s.\n");
    let told = Limit {
        resets_in: Some("2h30m0s".into()),
    };
    assert_eq!(limit.downcast::<Limit>().unwrap(), told);
    for (text, expected) in [
        (
            "\u{26a0} agent executor error: blocked by content safety filters",
            FILTERED,
        ),
        (
            "\n\u{26a0} There was a network issue connecting to the server, please try again.\n",
            OVERLOADED,
        ),
        ("\n\u{26a0} Error 403, VALIDATION_REQUIRED\n", VERIFY),
        ("\n\u{26a0} Something new\n", FAILED),
        // It asked again, and nothing came.
        ("\n\u{26a0} Model produced invalid output.\n", EMPTY),
    ] {
        assert_eq!(after(text).to_string(), expected, "{text}");
    }
    // A model may write such a sign itself.
    let mut flow = begun();
    say(&mut flow, "\u{26a0} Mind the quota reached").unwrap();
    let step = reply(&mut flow, json!({"stopReason": "end_turn"})).unwrap();
    assert!(step.unwrap().text.contains("Mind"));
    // It went on after all.
    let mut flow = begun();
    say(&mut flow, "\n\u{26a0} There was a network issue\n").unwrap();
    say(&mut flow, "Here").unwrap();
    assert!(reply(&mut flow, json!({"stopReason": "end_turn"})).is_ok());
}

#[test]
fn an_answer_that_is_not_whole_is_none() {
    for (stop, text, expected) in [
        ("max_tokens", "Half", CUT_OFF),
        ("refusal", "No", CUT_OFF),
        ("end_turn", " \n", EMPTY),
    ] {
        let mut flow = begun();
        say(&mut flow, text).unwrap();
        assert_eq!(why(reply(&mut flow, json!({"stopReason": stop}))), expected);
    }
    let mut flow = begun();
    let error =
        json!({"id": flow.sent, "error": {"code": -32000, "message": "Authentication required"}});
    assert_eq!(why(flow.receive(&error, &mut quiet())), SIGNED_OUT);
}

#[test]
fn a_word_with_a_slash_is_no_command() {
    for (text, expected) in [
        ("what is /compact here", "what is /\u{200b}compact here"),
        ("/plan\n/usr/bin /", "/\u{200b}plan\n/usr/bin /"),
        ("a/b and // and http://x/y", "a/b and // and http://x/y"),
        ("  /goal", "  /\u{200b}goal"),
    ] {
        assert_eq!(as_written(text), expected);
    }
}

#[test]
fn a_long_result_loses_its_middle_and_not_half_a_character() {
    assert_eq!(shortened("short"), "short");
    let long = format!("start{}end", "\u{1f600}".repeat(5000));
    let short = shortened(&long);
    assert!(short.len() <= crate::MAX_RESULT_BYTES);
    assert!(short.starts_with("start") && short.ends_with("end") && short.contains("left out"));
}

#[test]
fn an_id_says_which_process_it_is_from() {
    let mut flow = begun();
    let step = call(&mut flow, 1, "read", json!({"path": "a"})).unwrap();
    assert_eq!(step.unwrap().calls[0].id, "agy_t_1");
}

#[test]
fn the_usage_is_the_size_of_the_last_request() {
    let usage = |input, cached, output| {
        json!({"sessionUpdate": "usage_update", "_meta": {"antigravity": {"turnUsage":
            {"inputTokens": input, "cachedReadTokens": cached, "outputTokens": output}}}})
    };
    let mut flow = begun();
    update(&mut flow, usage(200, 0, 5)).unwrap();
    // A wrong call, and the model is asked again within the step. Most of it is in the cache.
    call(&mut flow, 1, "read", json!({})).unwrap();
    update(&mut flow, usage(210, 195, 9)).unwrap();
    // The same once more, as at the end of a prompt, is no request.
    update(&mut flow, usage(210, 195, 9)).unwrap();
    let step = call(&mut flow, 2, "read", json!({"path": "a"})).unwrap();
    let told = step.unwrap().usage.unwrap();
    assert_eq!((told.input, told.cached, told.output), (205, 195, 4));
}

#[test]
fn only_a_personal_plan_is_taken() {
    let begin = |meta: Value| {
        let mut flow = Flow::new(&request(first()), "/empty", "t");
        reply(&mut flow, json!({"agentInfo": {"version": "1.6.7"}})).unwrap();
        let options = options("gemini-4-neon", "low");
        reply(
            &mut flow,
            json!({"sessionId": "s", "_meta": meta, "configOptions": options}),
        )
    };
    let tier = |id: &str| json!({"antigravity": {"tier": {"id": id}}});
    for id in ["g1-pro-tier", "g1-ultra-tier", "free-tier"] {
        assert!(begin(tier(id)).is_ok(), "{id}");
    }
    for other in [tier("standard-tier"), tier(""), Value::Null] {
        assert_eq!(why(begin(other)), TIER);
    }
}

#[test]
fn a_warning_in_an_answer_stays_in_it() {
    let warning = "\n\u{26a0} Careful, this deletes data.\n\n1. Back up.\n2. Run it.\n";
    let mut flow = begun();
    say(&mut flow, warning).unwrap();
    let step = reply(&mut flow, json!({"stopReason": "end_turn"})).unwrap();
    assert_eq!(step.unwrap().text, warning);
    // Nor is one line of a message that has begun.
    let mut flow = begun();
    say(&mut flow, "First:").unwrap();
    say(&mut flow, "\n\u{26a0} Careful\n").unwrap();
    let step = reply(&mut flow, json!({"stopReason": "end_turn"})).unwrap();
    assert_eq!(step.unwrap().text, "First:\n\u{26a0} Careful\n");
}

#[test]
fn a_tool_whose_name_agy_cannot_take_is_left_out() {
    let tool = |name: &str| json!({"name": name, "_meta": {"x": 1}});
    let all = [tool("read"), tool(&"n".repeat(MAX_NAME + 1))];
    assert_eq!(plain(&all), [json!({"name": "read"})]);
}
