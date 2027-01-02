//! Unit tests for zero-token model and context-window probing against llama.cpp, Ollama, and LM Studio (`servers.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use super::*;
use serde_json::json;
use wiremock::Mock;
use wiremock::MockServer;
use wiremock::ResponseTemplate;
use wiremock::matchers::method;
use wiremock::matchers::path;

/// A server that answers a GET at each path with its JSON, and anything else with 404.
async fn serving(answers: &[(&str, Value)]) -> MockServer {
    let server = MockServer::start().await;
    for (at, body) in answers {
        Mock::given(method("GET"))
            .and(path(*at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    server
}

/// A server that answers a request of this kind there with `status`.
async fn status(server: &MockServer, verb: &str, at: &str, status: u16) {
    Mock::given(method(verb))
        .and(path(at))
        .respond_with(ResponseTemplate::new(status))
        .mount(server)
        .await;
}

async fn said(server: &MockServer) -> Said {
    ask(&client().unwrap(), &format!("{}/v1", server.uri())).await
}

fn model(id: &str, loaded: Option<bool>, context: Option<i64>) -> Model {
    Model {
        id: id.into(),
        loaded,
        context,
        ..Model::default()
    }
}

#[tokio::test]
async fn llama_cpp_says_the_context_of_one_slot() {
    let server = serving(&[
        (
            "/v1/models",
            json!({"data": [{"id": "qwen", "aliases": ["q"], "meta": {"n_ctx_train": 262144}}]}),
        ),
        (
            "/props",
            json!({"default_generation_settings": {"n_ctx": 32768}}),
        ),
    ])
    .await;
    let Said::Models(models) = said(&server).await else {
        panic!("no models");
    };
    assert_eq!(models[0].context, Some(32768));
    assert!(models[0].is("qwen") && models[0].is("q") && !models[0].is("other"));
}

#[tokio::test]
async fn a_llama_cpp_that_loads_models_itself_says_which_are_loaded() {
    let server = serving(&[
        (
            "/v1/models",
            json!({"data": [
                {"id": "a", "status": {"value": "unloaded"}},
                {"id": "b", "status": {"value": "loaded"}, "context_length": 8192},
                {"id": "c", "status": {"value": "incomplete"}},
            ]}),
        ),
        // Without one model of its own it says 0.
        (
            "/props",
            json!({"default_generation_settings": {"n_ctx": 0}}),
        ),
    ])
    .await;
    let wanted = vec![
        model("a", Some(false), None),
        model("b", Some(true), Some(8192)),
    ];
    assert_eq!(said(&server).await, Said::Models(wanted));
}

#[tokio::test]
async fn ollama_says_which_of_its_models_is_in_memory() {
    let server = serving(&[
        (
            "/v1/models",
            json!({"data": [{"id": "a:latest"}, {"id": "b:7b"}]}),
        ),
        (
            "/api/ps",
            json!({"models": [{"name": "b:7b", "model": "b:7b", "context_length": 4096}]}),
        ),
    ])
    .await;
    let wanted = vec![
        model("a:latest", Some(false), None),
        model("b:7b", Some(true), Some(4096)),
    ];
    assert!(wanted[0].is("a"));
    assert_eq!(said(&server).await, Said::Models(wanted));
}

#[tokio::test]
async fn lm_studio_says_what_is_loaded_and_which_model_writes_no_text() {
    let list = json!({"data": [{"id": "a"}, {"id": "b"}, {"id": "embed"}]});
    let own = json!({"data": [
        {"id": "a", "type": "llm", "state": "not-loaded", "max_context_length": 131072},
        {"id": "b", "type": "vlm", "state": "loaded", "max_context_length": 131072,
         "loaded_context_length": 16384},
        {"id": "embed", "type": "embeddings", "state": "loaded"},
    ]});
    // It answers 200 to what it does not know.
    let unknown = json!({"error": "Unexpected endpoint or method."});
    let server = serving(&[
        ("/v1/models", list),
        ("/api/v0/models", own),
        ("/props", unknown.clone()),
        ("/api/ps", unknown),
    ])
    .await;
    let wanted = vec![
        model("a", Some(false), None),
        model("b", Some(true), Some(16384)),
    ];
    assert_eq!(said(&server).await, Said::Models(wanted));
}

#[tokio::test]
async fn a_size_that_is_not_the_loaded_one_is_not_taken() {
    let list = json!({"data": [
        {"id": "vllm", "max_model_len": 40960},
        {"id": "other", "context_length": 262144, "meta": null},
    ]});
    let server = serving(&[("/v1/models", list)]).await;
    let wanted = vec![model("vllm", None, Some(40960)), model("other", None, None)];
    assert_eq!(said(&server).await, Said::Models(wanted));
}

#[tokio::test]
async fn an_answer_without_models_is_told_from_no_answer() {
    let server = MockServer::start().await;
    assert_eq!(said(&server).await, Said::Strange("HTTP 404".into()));
    status(&server, "GET", "/v1/models", 401).await;
    assert_eq!(said(&server).await, Said::WantsKey);

    let page = serving(&[("/v1/models", json!("hello"))]).await;
    assert!(matches!(said(&page).await, Said::Strange(_)));

    // Nothing listens at a port that was just given back.
    let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", gone.local_addr().unwrap());
    drop(gone);
    let Said::Silent(why) = ask(&client().unwrap(), &base).await else {
        panic!("something answers at {base}");
    };
    assert!(!why.contains("127.0.0.1"), "{why}");
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let elsewhere = serving(&[("/v1/models", json!({"data": [{"id": "a"}]}))]).await;
    let server = MockServer::start().await;
    let away = format!("{}/v1/models", elsewhere.uri());
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(307).insert_header("Location", away))
        .mount(&server)
        .await;
    assert!(matches!(said(&server).await, Said::Strange(_)));
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn the_api_is_found_without_a_word_to_the_model() {
    for (answers, wanted) in [
        // Most servers.
        (vec![("GET", "/v1/responses", 405)], Wire::Responses),
        // llama.cpp, which says 404 to the GET.
        (vec![("POST", "/v1/responses", 400)], Wire::Responses),
        (vec![("POST", "/v1/chat/completions", 400)], Wire::Chat),
        (vec![], Wire::Neither),
        (vec![("GET", "/v1/responses", 401)], Wire::Unknown),
        // LM Studio says 200 to what it does not know.
        (
            vec![
                ("GET", "/v1/responses", 200),
                ("POST", "/v1/responses", 200),
            ],
            Wire::Unknown,
        ),
    ] {
        let server = MockServer::start().await;
        for (verb, at, code) in &answers {
            status(&server, verb, at, *code).await;
        }
        let base = format!("{}/v1", server.uri());
        let found = wire(&client().unwrap(), &base).await;
        assert_eq!(found, wanted, "{answers:?}");
        for asked in server.received_requests().await.unwrap() {
            assert!(asked.body.is_empty(), "{asked:?}");
            assert!(!asked.headers.contains_key("authorization"), "{asked:?}");
        }
    }
}
