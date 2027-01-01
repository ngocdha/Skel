use super::*;
use codex_protocol::models::FunctionCallOutputPayload;
use pretty_assertions::assert_eq;

fn message(role: &str, text: &str) -> ResponseItem {
    let text = text.to_owned();
    let part = match role {
        "assistant" => ContentItem::OutputText {
            text,
            annotations: None,
            logprobs: None,
        },
        _ => ContentItem::InputText { text },
    };
    let ResponseItem::Message { content, .. } = user(vec![part]) else {
        unreachable!()
    };
    ResponseItem::Message {
        id: None,
        role: role.into(),
        content,
        encrypted_content: None,
        status: None,
        phase: None,
        internal_chat_message_metadata_passthrough: None,
    }
}

fn function(arguments: &str) -> ResponseItem {
    ResponseItem::FunctionCall {
        id: None,
        status: None,
        call_id: "c1".into(),
        name: PATCH.into(),
        arguments: arguments.into(),
        namespace: None,
        encrypted_content: None,
        encrypted_function_args: None,
        internal_chat_message_metadata_passthrough: None,
    }
}

fn custom(input: &str) -> ResponseItem {
    ResponseItem::CustomToolCall {
        id: None,
        status: None,
        call_id: "c1".into(),
        name: PATCH.into(),
        namespace: None,
        input: input.into(),
        encrypted_content: None,
        internal_chat_message_metadata_passthrough: None,
    }
}

/// What Core gets of a message that comes in these pieces, each event in a word or two.
async fn told(pieces: &[&str]) -> Vec<String> {
    let whole = pieces.concat();
    let mut events = vec![ResponseEvent::OutputItemAdded(message("assistant", ""))];
    events.extend(
        pieces
            .iter()
            .map(|own| ResponseEvent::OutputTextDelta(own.to_string())),
    );
    events.push(ResponseEvent::OutputItemDone(message("assistant", &whole)));
    let events = futures::stream::iter(events.into_iter().map(Ok));
    let mut out: Vec<String> = vec![];
    let mut thought_id = None;
    for event in answer(events, /*patches*/ true).collect::<Vec<_>>().await {
        out.push(match event.unwrap() {
            ResponseEvent::OutputItemAdded(ResponseItem::Reasoning { id, .. }) => {
                thought_id = id;
                "+thought".into()
            }
            ResponseEvent::OutputItemDone(ResponseItem::Reasoning { id, content, .. }) => {
                assert_eq!(id, thought_id, "it ends the item that began");
                match content.as_deref() {
                    Some([ReasoningItemContent::ReasoningText { text }]) => {
                        format!("thought {text}")
                    }
                    _ => "thought".into(),
                }
            }
            ResponseEvent::OutputItemAdded(_) => "+message".into(),
            ResponseEvent::OutputItemDone(item) => {
                format!("message {}", only_text(&item).unwrap())
            }
            ResponseEvent::OutputTextDelta(text) => format!("says {text}"),
            ResponseEvent::ReasoningContentDelta { delta, .. } => format!("thinks {delta}"),
            other => panic!("{other:?}"),
        });
    }
    out
}

#[tokio::test]
async fn a_thought_in_the_answer_becomes_an_item_of_its_own() {
    assert_eq!(
        told(&["<think>", "Hm.", "</think>", "\n\n", "Yes", "."]).await,
        [
            "+thought",
            "thinks Hm.",
            "thought Hm.",
            "+message",
            "says Yes",
            "says .",
            "message Yes."
        ]
    );
    // However the tags are cut, nothing of them is shown and nothing of the thought is lost.
    let text = "\n<think>a < b </thin c</think>Done <think> it";
    for width in 1..text.len() {
        let pieces: Vec<&str> = text
            .as_bytes()
            .chunks(width)
            .map(|own| std::str::from_utf8(own).unwrap())
            .collect();
        let told = told(&pieces).await;
        let of = |kind: &str| -> String {
            told.iter()
                .filter_map(|own| own.strip_prefix(kind))
                .collect()
        };
        assert_eq!(of("thinks "), "a < b </thin c", "{width}");
        assert_eq!(of("thought "), "a < b </thin c", "{width}");
        assert_eq!(of("says "), "Done <think> it", "{width}");
        assert_eq!(of("message "), "Done <think> it", "{width}");
    }
}

#[tokio::test]
async fn an_answer_without_a_thought_is_told_as_it_came() {
    assert_eq!(
        told(&["<th", "ree>"]).await,
        ["+message", "says <three>", "message <three>"]
    );
    assert_eq!(
        told(&["Say <think>"]).await,
        ["+message", "says Say <think>", "message Say <think>"]
    );
    assert_eq!(told(&["<t"]).await, ["+message", "says <t", "message <t"]);
    assert_eq!(told(&[]).await, ["+message", "message "]);
}

#[tokio::test]
async fn a_thought_that_never_ends_is_no_answer() {
    assert_eq!(
        told(&["<think>", "On and", " on</t"]).await,
        ["+thought", "thinks On and", "thinks  on", "thought On and on</t"]
    );
    assert_eq!(
        told(&["<think>a</think>\n"]).await,
        ["+thought", "thinks a", "thought a"]
    );
}

#[tokio::test]
async fn only_a_whole_patch_becomes_the_call_that_core_runs() {
    let events = |arguments: &str| {
        futures::stream::iter([
            Ok(ResponseEvent::OutputItemAdded(function(""))),
            Ok(ResponseEvent::OutputItemDone(function(arguments))),
        ])
    };
    let items = |events: Vec<Result<ResponseEvent, ApiError>>| -> Vec<ResponseItem> {
        events
            .into_iter()
            .map(|event| match event.unwrap() {
                ResponseEvent::OutputItemAdded(item) | ResponseEvent::OutputItemDone(item) => item,
                other => panic!("{other:?}"),
            })
            .collect()
    };
    let patch = r#"{"patch":"*** Begin Patch\n*** End Patch"}"#;
    let got = answer(events(patch), /*patches*/ true).collect().await;
    assert_eq!(
        items(got),
        [custom(""), custom("*** Begin Patch\n*** End Patch")]
    );
    for wrong in ["{", "{}", r#"{"patch":1}"#, r#"{"patch":"a","b":1}"#, "[]"] {
        let got = items(answer(events(wrong), /*patches*/ true).collect().await);
        assert_eq!(got[1], function(wrong));
    }
    // A server that was not told of it as a function is not read in another way.
    let got = items(answer(events(patch), /*patches*/ false).collect().await);
    assert_eq!(got, [function(""), function(patch)]);
    // Line breaks that stand in the patch as they are can mean nothing else.
    let slip = patch.replace("\\n", "\n");
    for (patches, expected) in [
        (true, custom("*** Begin Patch\n*** End Patch")),
        (false, function(patch)),
    ] {
        let got = items(answer(events(&slip), patches).collect().await);
        assert_eq!(got[1], expected);
    }
}

#[test]
fn a_patch_goes_out_as_the_function_that_it_came_back_as() {
    let mut items = [
        custom("*** Begin \"Patch\"\n"),
        ResponseItem::CustomToolCallOutput {
            id: None,
            call_id: "c1".into(),
            name: None,
            output: FunctionCallOutputPayload::from_text("Done".into()),
            internal_chat_message_metadata_passthrough: None,
        },
    ];
    history(&mut items);
    assert_eq!(items[0], function(r#"{"patch":"*** Begin \"Patch\"\n"}"#));
    let ResponseItem::FunctionCallOutput {
        call_id, output, ..
    } = &items[1]
    else {
        panic!("{items:?}");
    };
    assert_eq!(call_id.as_deref(), Some("c1"));
    assert_eq!(output.body.to_text().as_deref(), Some("Done"));
    // And back again it is what Core saved.
    patch_call(&mut items[0], /*whole*/ true);
    assert_eq!(items[0], custom("*** Begin \"Patch\"\n"));
}

#[test]
fn later_instructions_go_into_the_message_beside_them() {
    let note = "[Instructions from Skel, not words of the user]\nbe brief";
    let texts = |items: Vec<ResponseItem>| -> Vec<(String, Vec<String>)> {
        items
            .into_iter()
            .map(|item| {
                let ResponseItem::Message { role, content, .. } = item else {
                    panic!("{item:?}");
                };
                let content = content.into_iter().map(|part| match part {
                    ContentItem::InputText { text } | ContentItem::OutputText { text, .. } => text,
                    other => panic!("{other:?}"),
                });
                (role, content.collect())
            })
            .collect()
    };
    let said = |role: &str, parts: &[&str]| {
        let parts = parts.iter().map(ToString::to_string).collect();
        (role.to_string(), parts)
    };
    let own = || message("developer", "be brief");
    let ask = || message("user", "hi");
    let reply = || message("assistant", "ok");
    assert_eq!(
        texts(fold_instructions(vec![ask(), own(), reply(), own(), ask()])),
        [
            said("user", &["hi", note]),
            said("assistant", &["ok"]),
            said("user", &[note, "hi"]),
        ]
    );
    assert_eq!(
        texts(fold_instructions(vec![reply(), own(), own()])),
        [said("assistant", &["ok"]), said("user", &[note, note])]
    );
}

#[test]
fn a_refusal_is_learned_once_and_only_from_the_servers_own_words() {
    let http = |status: u16, body: &str| {
        ApiError::Transport(TransportError::Http {
            status: status.try_into().unwrap(),
            url: None,
            headers: None,
            body: Some(body.into()),
            retry_after: None,
        })
    };
    let strict = r#"{"error":{"code":500,"message":"Jinja Exception: System message must be at the beginning."}}"#;
    let refused = Refused::default();
    assert!(refused.learns(&http(500, strict)));
    assert!(refused.late_instructions() && !refused.progress());
    assert!(!refused.learns(&http(500, strict)), "it would go on forever");
    let unknown = r#"{"detail":[{"type":"extra_forbidden","loc":["body","return_progress"]}]}"#;
    assert!(refused.learns(&http(422, unknown)));
    assert!(refused.progress());
    let refused = Refused::default();
    // The request is repeated beside a reason that has nothing to do with it.
    let repeats = r#"{"error":{"message":"no such model"},"request":{"return_progress":true}}"#;
    assert!(!refused.learns(&http(400, repeats)));
    assert!(!refused.learns(&http(503, strict)));
    assert!(!refused.learns(&ApiError::ContextWindowExceeded));
}

#[tokio::test]
async fn a_thought_is_told_once_though_a_call_begins_before_its_message_ends() {
    for (text, ends) in [
        ("<think>Hm.</think>", vec!["Hm."]),
        ("<think>Hm.", vec!["Hm."]),
        ("Hm.", vec![]),
    ] {
        let events = futures::stream::iter([
            Ok(ResponseEvent::OutputItemAdded(message("assistant", ""))),
            Ok(ResponseEvent::OutputTextDelta(text.into())),
            Ok(ResponseEvent::OutputItemAdded(function(""))),
            Ok(ResponseEvent::OutputItemDone(message("assistant", text))),
            Ok(ResponseEvent::OutputItemDone(function(r#"{"patch":"p"}"#))),
        ]);
        let told: Vec<_> = answer(events, /*patches*/ true).collect().await;
        let mut thoughts = vec![];
        let mut calls = 0;
        for event in told {
            match event.unwrap() {
                ResponseEvent::OutputItemDone(ResponseItem::Reasoning { content, .. }) => {
                    let Some([ReasoningItemContent::ReasoningText { text }]) = content.as_deref()
                    else {
                        panic!("{content:?}");
                    };
                    thoughts.push(text.clone());
                }
                ResponseEvent::OutputItemDone(ResponseItem::CustomToolCall { .. }) => calls += 1,
                _ => {}
            }
        }
        assert_eq!((thoughts, calls), (ends.iter().map(ToString::to_string).collect(), 1));
    }
}
