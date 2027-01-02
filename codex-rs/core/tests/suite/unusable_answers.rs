//! What a turn on one of Skel's routes makes of an answer that it cannot use as it is, on both wires.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::Result;
use codex_config::config_toml::ResponseProcessMode;
use codex_config::types::WebSearchMode;
use codex_core::config::Config;
use codex_model_provider_info::ModelProviderCapabilities;
use codex_model_provider_info::ModelProviderInfo;
use codex_model_provider_info::ValidatedRoute;
use codex_model_provider_info::WireApi;
use codex_protocol::protocol::EventMsg;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed_with_tokens;
use core_test_support::responses::ev_function_call;
use core_test_support::responses::ev_reasoning_item;
use core_test_support::responses::ev_response_created;
use core_test_support::responses::sse;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event_match;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use wiremock::Mock;
use wiremock::MockServer;
use wiremock::Respond;
use wiremock::ResponseTemplate;
use wiremock::matchers::method;

const CHAT: [ValidatedRoute; 2] = [ValidatedRoute::Device, ValidatedRoute::HostedChat];
const RESPONSES: [ValidatedRoute; 3] = [
    ValidatedRoute::Network,
    ValidatedRoute::CustomResponses,
    ValidatedRoute::HostedResponses,
];
/// What one answer used, in tokens.
const USED: i64 = 10;
const WARNING: &str = "the model gave no answer, so it was asked once more";

/// A body that the server takes longer to begin than anyone waits for it here.
const NOTHING: &str = "nothing";

/// Answers each request with the next body.
struct Script(Mutex<VecDeque<String>>);

impl Respond for Script {
    fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
        let mut bodies = self.0.lock().expect("bodies");
        let body = bodies.pop_front().expect("no more requests");
        let reads = Duration::from_secs(if body == NOTHING { 600 } else { 0 });
        ResponseTemplate::new(200)
            .set_body_raw(body, "text/event-stream")
            .set_delay(reads)
    }
}

/// What one turn came to.
struct Turn {
    requests: Vec<Value>,
    events: Vec<EventMsg>,
}

impl Turn {
    fn answer(&self) -> Option<&str> {
        self.events.iter().find_map(|event| match event {
            EventMsg::TurnComplete(end) => end.last_agent_message.as_deref(),
            _ => None,
        })
    }

    fn warnings(&self) -> usize {
        let own =
            |event: &&EventMsg| matches!(event, EventMsg::Warning(own) if own.message == WARNING);
        self.events.iter().filter(own).count()
    }

    fn error(&self) -> Option<&str> {
        self.events.iter().find_map(|event| match event {
            EventMsg::Error(error) => Some(error.message.as_str()),
            _ => None,
        })
    }

    /// Each time that the request was sent again, as which retry of how many.
    fn retries(&self) -> Vec<(u64, u64)> {
        let retries = self.events.iter().filter_map(|event| match event {
            EventMsg::StreamError(own) => own.retry_attempt.zip(own.retry_limit),
            _ => None,
        });
        retries.collect()
    }

    /// The tokens of the whole session. Skel's record of a turn adds up what each answer reported, and
    /// has to come to the same.
    fn used(&self) -> i64 {
        let answers = self.events.iter().filter_map(|event| match event {
            EventMsg::RawResponseCompleted(own) => Some(own.token_usage.as_ref()?.total_tokens),
            _ => None,
        });
        let answers: i64 = answers.sum();
        let mut counts = self.events.iter().filter_map(|event| match event {
            EventMsg::TokenCount(count) => {
                Some(count.info.as_ref()?.total_token_usage.total_tokens)
            }
            _ => None,
        });
        let session = counts.next_back().unwrap_or_default();
        assert_eq!(answers, session);
        session
    }
}

/// One turn on `route`, set up as Skel does it, against a server with these `bodies`.
async fn turn(route: Option<ValidatedRoute>, bodies: Vec<String>) -> Result<Turn> {
    let server = MockServer::start().await;
    let silent = bodies.iter().any(|body| body == NOTHING);
    Mock::given(method("POST"))
        .respond_with(Script(Mutex::new(bodies.into())))
        .mount(&server)
        .await;
    let base_url = Some(format!("{}/v1", server.uri()));
    let wire_api = match route.is_some_and(|route| CHAT.contains(&route)) {
        true => WireApi::Chat,
        false => WireApi::Responses,
    };
    let stream_idle_timeout_ms = silent.then_some(2_000);
    let test = test_codex()
        .with_model("fixture-model")
        .with_config(move |config: &mut Config| {
            config.model_provider_id = "fixture".into();
            config.model_provider = ModelProviderInfo {
                name: "Fixture".into(),
                base_url,
                wire_api,
                request_max_retries: Some(0),
                stream_max_retries: Some(4),
                stream_idle_timeout_ms,
                capabilities: Some(ModelProviderCapabilities {
                    validated_route: route,
                    ..Default::default()
                }),
                ..Default::default()
            };
            config.response_process_mode = ResponseProcessMode::AfterCompleteResponse;
            config.direct_tools = true;
            config.agents_enabled = false;
            config.update_plan_enabled = false;
            config.experimental_request_user_input_enabled = false;
            config
                .web_search_mode
                .set(WebSearchMode::Disabled)
                .expect("no web search");
        })
        .build(&server)
        .await?;
    test.start_text_turn("hello").await?;
    let mut events = vec![];
    loop {
        let event = wait_for_event_match(&test.codex, |event| Some(event.clone())).await;
        let over = matches!(event, EventMsg::TurnComplete(_));
        events.push(event);
        if over {
            break;
        }
    }
    let requests = server.received_requests().await.expect("requests");
    let requests = requests.iter().map(wiremock::Request::body_json);
    Ok(Turn {
        requests: requests.collect::<Result<_, _>>()?,
        events,
    })
}

/// A Chat answer of these deltas, which ends with `stop` or is cut off after them.
fn chat(deltas: &[Value], ends: bool) -> String {
    let chunk = |delta: &Value, finish: Value| {
        let choice = json!({"index": 0, "delta": delta, "finish_reason": finish});
        format!("data: {}\n\n", json!({ "choices": [choice] }))
    };
    let mut body: String = deltas
        .iter()
        .map(|delta| chunk(delta, Value::Null))
        .collect();
    if ends {
        let usage = json!({"prompt_tokens": USED - 1, "completion_tokens": 1});
        body += &chunk(&json!({}), json!("stop"));
        body += &format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [], "usage": usage})
        );
    }
    body
}

fn responses(items: Vec<Value>) -> String {
    let mut events = vec![ev_response_created("answer")];
    events.extend(items);
    events.push(ev_completed_with_tokens("answer", USED));
    sse(events)
}

/// The answers of each kind on a wire: two that are empty, and a whole one.
fn answers(route: ValidatedRoute) -> [String; 3] {
    match CHAT.contains(&route) {
        true => [
            chat(&[json!({"role": "assistant", "content": ""})], true),
            chat(&[json!({"reasoning_content": "Only a thought."})], true),
            chat(&[json!({"content": "Done."})], true),
        ],
        false => [
            responses(vec![ev_assistant_message("blank", " \n")]),
            responses(vec![ev_reasoning_item(
                "thought",
                &[],
                &["Only a thought."],
            )]),
            responses(vec![ev_assistant_message("words", "Done.")]),
        ],
    }
}

/// The messages and calls of a request, after the person's own, each in a word.
fn sent_after_hello(request: &Value) -> Vec<String> {
    let items = request.get("messages").or_else(|| request.get("input"));
    let items = items.and_then(Value::as_array).expect("history");
    let hello = items
        .iter()
        .rposition(|item| item["role"] == "user" && item["content"].to_string().contains("hello"));
    items[hello.expect("hello") + 1..]
        .iter()
        .map(|item| match item["content"].to_string() {
            content if content.contains("<empty_answer>") => "note".to_string(),
            _ => item["type"].as_str().unwrap_or("message").to_string(),
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_answer_is_asked_about_once_on_both_wires() -> Result<()> {
    skip_if_no_network!(Ok(()));
    for route in CHAT.into_iter().chain(RESPONSES) {
        let [blank, thought, words] = answers(route);
        for empty in [blank, thought] {
            let turn = turn(Some(route), vec![empty, words.clone()]).await?;
            assert_eq!(turn.answer(), Some("Done."), "{route:?}");
            assert_eq!((turn.warnings(), turn.error()), (1, None), "{route:?}");
            // Nothing of the empty answer goes back, which a server could refuse.
            assert_eq!(sent_after_hello(&turn.requests[1]), ["note"], "{route:?}");
            assert_eq!(turn.requests.len(), 2);
            // It was paid for.
            assert_eq!(turn.used(), 2 * USED, "{route:?}");
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_empty_answer_in_a_row_ends_the_turn_as_before() -> Result<()> {
    skip_if_no_network!(Ok(()));
    for route in CHAT.into_iter().chain(RESPONSES) {
        let [blank, thought, _] = answers(route);
        let turn = turn(Some(route), vec![blank, thought]).await?;
        assert_eq!((turn.requests.len(), turn.warnings()), (2, 1), "{route:?}");
        assert_eq!(turn.answer(), None);
        assert_eq!(turn.used(), 2 * USED, "{route:?}");
        let only_thinking =
            "Incomplete response returned, reason: Chat Completions: the answer was only thinking";
        let error = CHAT.contains(&route).then_some(only_thinking);
        assert_eq!(turn.error(), error, "{route:?}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_between_two_empty_answers_starts_the_count_again() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let route = ValidatedRoute::CustomResponses;
    let [blank, thought, words] = answers(route);
    let call = responses(vec![ev_function_call("call", "no_such_tool", "{}")]);
    let turn = turn(Some(route), vec![thought, call, blank, words]).await?;
    assert_eq!(turn.answer(), Some("Done."));
    assert_eq!(turn.warnings(), 2);
    assert_eq!(
        sent_after_hello(&turn.requests[3]),
        ["note", "function_call", "function_call_output", "note"]
    );
    Ok(())
}

/// Stock Codex ends there, and a plan is asked for nothing that nobody wanted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_routes_end_with_the_empty_answer() -> Result<()> {
    skip_if_no_network!(Ok(()));
    for route in [None, Some(ValidatedRoute::ChatGptSubscription)] {
        let [_, thought, _] = answers(ValidatedRoute::CustomResponses);
        let turn = turn(route, vec![thought]).await?;
        assert_eq!((turn.requests.len(), turn.warnings()), (1, 0), "{route:?}");
        assert_eq!((turn.answer(), turn.error()), (None, None), "{route:?}");
    }
    Ok(())
}

/// It had a thought, words and a part of a call. None of it is used, and nobody is told of it twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_answer_that_breaks_off_is_asked_for_again() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let function = json!({"name": "exec_command", "arguments": "{\"cmd\":\"touch ran"});
    let broken = chat(
        &[
            json!({"role": "assistant", "reasoning_content": "Hm."}),
            json!({"content": "Do"}),
            json!({"tool_calls": [{"index": 0, "id": "call", "function": function}]}),
        ],
        /*ends*/ false,
    );
    let usage = json!({"prompt_tokens": USED - 1, "completion_tokens": 1});
    let counted = format!(
        "{broken}data: {}\n\n",
        json!({"choices": [], "usage": usage})
    );
    for route in CHAT {
        let [_, _, words] = answers(route);
        for (broken, used) in [
            // What the two used is not known. It is not made up, and nothing else is counted less.
            (&broken, USED),
            (&counted, 3 * USED),
        ] {
            let turn = turn(
                Some(route),
                vec![broken.clone(), broken.clone(), words.clone()],
            )
            .await?;
            assert_eq!(turn.answer(), Some("Done."), "{route:?}");
            assert_eq!(turn.error(), None, "{route:?}");
            assert_eq!(turn.retries(), [(1, 3), (2, 3)], "{route:?}");
            assert_eq!(turn.requests.len(), 3);
            assert!(turn.requests.iter().all(|own| *own == turn.requests[0]));
            assert_eq!(turn.used(), used, "{route:?}");
            let told = turn.events.iter().filter_map(|event| match event {
                EventMsg::AgentMessage(own) => Some(own.message.as_str()),
                EventMsg::ExecCommandBegin(_) => Some("a command"),
                _ => None,
            });
            assert_eq!(told.collect::<Vec<_>>(), ["Done."], "{route:?}");
        }
        let turn = turn(Some(route), vec![broken.clone(); 4]).await?;
        assert_eq!((turn.requests.len(), turn.retries().len()), (4, 3));
        assert_eq!(
            turn.error(),
            Some("Incomplete response returned, reason: Chat Completions: EOF before [DONE]")
        );
    }
    Ok(())
}

/// A server of the user's own that says nothing for as long as it is waited for most likely still reads.
/// Each request would have it begin again, so the turn ends with what to set.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_of_ones_own_that_stays_silent_is_asked_once() -> Result<()> {
    skip_if_no_network!(Ok(()));
    for route in [ValidatedRoute::Device, ValidatedRoute::Network] {
        let [_, _, words] = answers(route);
        let turn = turn(Some(route), vec![NOTHING.into(), words]).await?;
        assert_eq!(turn.requests.len(), 1, "{route:?}");
        assert_eq!((turn.answer(), turn.retries()), (None, vec![]), "{route:?}");
        assert_eq!(
            turn.error(),
            Some(
                "The server did not begin to answer within 2s. If it needs longer to read the \
                 conversation, set `stream_idle_timeout_ms = 1800000` in the provider's table of \
                 your profile and resume the session."
            ),
            "{route:?}"
        );
    }
    Ok(())
}
