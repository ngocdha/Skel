use super::ResponsesStreamRequest;
use super::ResponsesStreamRetryState;
use super::handle_response_stream_error;
use super::log_retry;
use super::should_report_first_websocket_retry;
use crate::session::step_context::StepContext;
use crate::session::tests::fill_event_queue;
use crate::session::tests::make_session_and_context;
use crate::session::tests::make_session_and_context_with_auth_and_config_and_rx;
use codex_analytics::CompactionPhase;
use codex_http_client::RetryAfter;
use codex_login::CodexAuth;
use codex_model_provider_info::ValidatedRoute;
use codex_model_provider_info::WireApi;
use codex_model_provider_info::create_oss_provider_with_base_url;
use codex_protocol::error::CodexErr;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::error::CodexErrorSubreason;
use codex_protocol::error::RetryLimitReachedError;
use codex_protocol::error::SpendLimitScope;
use codex_protocol::error::UnexpectedResponseError;
use codex_protocol::error::UsageLimitReachedError;
use codex_protocol::protocol::EventMsg;
use http::StatusCode;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;
use tracing_test::internal::MockWriter;

/// What became of one failed request.
struct Tried {
    result: Result<(), CodexErr>,
    waited: Duration,
    events: Vec<EventMsg>,
}

/// Fails a sampling request with `err` after `retries` earlier retries, on a route that allows
/// `limit` of them. The clock is paused, so `waited` is exactly what the handler slept.
async fn tried(route: Option<ValidatedRoute>, limit: u64, retries: u64, err: CodexErr) -> Tried {
    let (session, turn_context, events) = make_session_and_context_with_auth_and_config_and_rx(
        CodexAuth::from_api_key("Test API Key"),
        Vec::new(),
        move |config| {
            if let Some(route) = route {
                let wire = match route {
                    ValidatedRoute::Device | ValidatedRoute::HostedChat => WireApi::Chat,
                    _ => WireApi::Responses,
                };
                let mut provider = create_oss_provider_with_base_url("http://127.0.0.1:9/v1", wire);
                provider
                    .capabilities
                    .get_or_insert_default()
                    .validated_route = Some(route);
                config.model_provider = provider;
            }
            config.model_provider.stream_max_retries = Some(limit);
        },
    )
    .await;
    assert_eq!(
        turn_context.provider.info().has_validated_route(),
        route.is_some()
    );
    while events.try_recv().is_ok() {}
    let step_context = StepContext::for_test(turn_context);
    let mut client_session = session.services.model_client.new_session();
    let mut retry_state = ResponsesStreamRetryState {
        retries,
        ..Default::default()
    };
    tokio::time::pause();
    let before = Instant::now();
    let result = handle_response_stream_error(
        &mut retry_state,
        err,
        &mut client_session,
        &session,
        &step_context,
        ResponsesStreamRequest::Sampling,
    )
    .await;
    let waited = before.elapsed();
    tokio::time::resume();
    let mut seen = Vec::new();
    while let Ok(event) = events.try_recv() {
        seen.push(event.msg);
    }
    Tried {
        result,
        waited,
        events: seen,
    }
}

fn status(status: u16, body: &str) -> CodexErr {
    CodexErr::UnexpectedStatus(UnexpectedResponseError {
        status: StatusCode::from_u16(status).expect("status"),
        body: body.into(),
        user_message: None,
        url: None,
        cf_ray: None,
        request_id: None,
        identity_authorization_error: None,
        identity_error_code: None,
    })
}

fn too_many_requests() -> CodexErr {
    CodexErr::RetryLimit(RetryLimitReachedError {
        status: StatusCode::TOO_MANY_REQUESTS,
        request_id: None,
    })
}

/// A 429, an overload or a capacity error that comes without advice.
fn busy_without_advice() -> Vec<CodexErr> {
    vec![
        too_many_requests(),
        CodexErr::ServerOverloaded,
        CodexErr::new(CodexErrorDetails::PolicyCapacityUnavailable),
    ]
}

const SKEL_ROUTES: [ValidatedRoute; 4] = [
    ValidatedRoute::Device,
    ValidatedRoute::HostedChat,
    ValidatedRoute::HostedResponses,
    ValidatedRoute::CustomResponses,
];

#[tokio::test]
async fn a_busy_server_without_advice_is_tried_again_on_skel_routes() {
    for route in SKEL_ROUTES {
        for err in busy_without_advice() {
            let name = err.to_string();
            let tried = tried(Some(route), /*limit*/ 4, /*retries*/ 0, err).await;
            assert!(tried.result.is_ok(), "{route:?} ended on: {name}");
            assert!(!tried.waited.is_zero(), "{route:?} did not wait: {name}");
            assert!(
                matches!(tried.events.as_slice(), [EventMsg::StreamError(_)]),
                "{route:?} said {:?}",
                tried.events
            );
        }
    }
}

/// Stock Codex ends these at once and says nothing of a retry.
#[tokio::test]
async fn a_busy_server_without_advice_still_ends_a_stock_turn() {
    for err in busy_without_advice() {
        let name = err.to_string();
        let tried = tried(
            /*route*/ None, /*limit*/ 4, /*retries*/ 0, err,
        )
        .await;
        assert!(tried.result.is_err(), "{name}");
        assert!(tried.waited.is_zero(), "{name}");
        assert!(tried.events.is_empty(), "{name}");
    }
}

/// The routes with a subscription set their limit to zero, and one that is used up ends too.
#[tokio::test]
async fn a_route_without_retries_left_ends_the_turn() {
    for (route, limit, retries) in [
        (ValidatedRoute::ClaudeCode, 0, 0),
        (ValidatedRoute::ChatGptSubscription, 0, 0),
        (ValidatedRoute::HostedChat, 4, 4),
    ] {
        for err in busy_without_advice() {
            let name = err.to_string();
            let tried = tried(Some(route), limit, retries, err).await;
            assert!(tried.result.is_err(), "{route:?} retried: {name}");
            assert!(tried.waited.is_zero(), "{route:?} waited: {name}");
            assert!(tried.events.is_empty(), "{route:?} said {:?}", tried.events);
        }
    }
}

/// Waiting mends none of these: a quota, a plan, a spend limit, a key or the request itself.
#[tokio::test]
async fn what_waiting_cannot_mend_stays_final_on_skel_routes() {
    let advice = || RetryAfter::from_delay(Duration::from_secs(1)).expect("deadline");
    let usage_limit = || {
        CodexErr::UsageLimitReached(UsageLimitReachedError {
            plan_type: None,
            resets_at: None,
            limit_window_minutes: None,
            rate_limits: None,
            promo_message: None,
            rate_limit_reached_type: None,
        })
    };
    let finals: Vec<fn() -> CodexErr> = vec![
        || CodexErr::QuotaExceeded,
        || CodexErr::UsageNotIncluded,
        || CodexErrorDetails::APISpendLimitExceeded(SpendLimitScope::ApiKey).into(),
        || CodexErr::InvalidRequest("bad".into()),
        || status(400, "bad request"),
        || status(401, "bad key"),
        || status(402, "Insufficient Balance"),
        || status(403, "forbidden"),
        || status(404, "no such model"),
        || status(422, "bad field"),
    ];
    for route in SKEL_ROUTES {
        for make in &finals {
            for err in [make(), make().with_retry_after(advice())] {
                let name = err.to_string();
                let tried = tried(Some(route), /*limit*/ 4, /*retries*/ 0, err).await;
                assert!(tried.result.is_err(), "{route:?} retried: {name}");
                assert!(tried.waited.is_zero(), "{route:?} waited: {name}");
            }
        }
        let tried = tried(
            Some(route),
            /*limit*/ 4,
            /*retries*/ 0,
            usage_limit(),
        )
        .await;
        assert!(tried.result.is_err() && tried.waited.is_zero());
    }
}

/// A 429 whose body names a used-up balance is a quota error here, with or without advice.
#[tokio::test]
async fn a_429_that_names_a_spent_balance_is_final_on_skel_routes() {
    let spent = || too_many_requests().with_subreason(Some(CodexErrorSubreason::BalanceExhausted));
    let advice = RetryAfter::from_delay(Duration::from_secs(1)).expect("deadline");
    for route in SKEL_ROUTES {
        for err in [spent(), spent().with_retry_after(advice)] {
            let tried = tried(Some(route), /*limit*/ 4, /*retries*/ 0, err).await;
            let err = tried.result.expect_err("a spent balance is final");
            assert!(matches!(err.details(), CodexErrorDetails::QuotaExceeded));
            assert!(tried.waited.is_zero());
            assert!(tried.events.is_empty());
        }
    }
    // Stock Codex keeps the plain 429 and its own policy for it.
    let tried = tried(
        /*route*/ None,
        /*limit*/ 4,
        /*retries*/ 0,
        spent(),
    )
    .await;
    let err = tried.result.expect_err("stock ends a 429 without advice");
    assert!(matches!(err.details(), CodexErrorDetails::RetryLimit(_)));
}

// Debug builds also notify on short reconnects. Exercise the release decision directly.
#[tokio::test(start_paused = true)]
async fn first_websocket_retry_notice_requires_a_long_server_delay() {
    let limit = |status| {
        CodexErr::RetryLimit(RetryLimitReachedError {
            status,
            request_id: None,
        })
    };
    let delay = Duration::from_secs(10);
    let deadline = RetryAfter::from_delay(delay).expect("valid deadline");
    let err = limit(StatusCode::TOO_MANY_REQUESTS);
    assert!(!should_report_first_websocket_retry(&err, delay));
    let err = err.with_retry_after(deadline);
    assert!(should_report_first_websocket_retry(&err, delay));
    assert!(should_report_first_websocket_retry(
        &CodexErr::ServerOverloaded.with_retry_after(deadline),
        delay
    ));
    for other in [
        limit(StatusCode::SERVICE_UNAVAILABLE),
        CodexErr::QuotaExceeded,
    ] {
        assert!(!should_report_first_websocket_retry(
            &other.with_retry_after(deadline),
            delay
        ));
    }
    tokio::time::advance(Duration::from_millis(1)).await;
    assert!(!should_report_first_websocket_retry(
        &err,
        err.retry_delay(/*retry_count*/ 1).expect("server advice")
    ));
}

#[test_case::test_case(ResponsesStreamRequest::Sampling; "sampling")]
#[test_case::test_case(ResponsesStreamRequest::LocalCompaction(CompactionPhase::PreTurn); "local compaction")]
#[tokio::test]
async fn retry_logs_context_without_provider_details(request: ResponsesStreamRequest) {
    let (_session, turn_context) = make_session_and_context().await;
    let buffer: &'static std::sync::Mutex<Vec<u8>> =
        Box::leak(Box::new(std::sync::Mutex::new(Vec::new())));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(MockWriter::new(buffer))
        .finish();
    let _subscriber_guard = tracing::subscriber::set_default(subscriber);

    let err = CodexErr::UnexpectedStatus(UnexpectedResponseError {
        status: StatusCode::BAD_GATEWAY,
        body: "private response body".into(),
        user_message: None,
        url: Some("https://provider.test/responses?api_key=private-key".into()),
        cf_ray: None,
        request_id: None,
        identity_authorization_error: None,
        identity_error_code: None,
    });
    log_retry(
        request,
        &turn_context,
        &err,
        /*retries*/ 2,
        /*max_retries*/ 5,
        Duration::from_secs(1),
    );

    let logs = String::from_utf8(
        buffer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone(),
    )
    .expect("retry log should be valid utf-8");
    assert!(logs.contains(&format!("request={request:?}")));
    assert!(logs.contains(&format!("turn_id={}", turn_context.sub_id)));
    assert!(logs.contains("retries=2"));
    assert!(logs.contains("max_retries=5"));
    assert!(logs.contains("delay=1s"));
    assert!(logs.contains("error_kind=\"unexpected_status\""));
    assert!(logs.contains("http_status_code=502"));
    assert!(!logs.contains("private-key"));
    assert!(!logs.contains("private response body"));
}

#[tokio::test]
async fn websocket_recovery_waits_for_server_deadline_and_next_request() {
    let (session, turn) = make_session_and_context().await;
    let client = &session.services.model_client;
    let mut stream = client.new_session();
    tokio::time::pause();
    let advice = RetryAfter::from_delay(Duration::from_mins(10)).expect("retry deadline");
    let error = CodexErr::ServerOverloaded.with_retry_after(advice);
    assert!(stream.try_switch_fallback_transport(&turn.session_telemetry, &error));

    tokio::time::advance(Duration::from_mins(5)).await;
    client.retry_websocket_at_request_start();
    assert!(!client.responses_websocket_enabled());

    tokio::time::advance(Duration::from_mins(5)).await;
    // A 426 on the HTTP POST is not a WebSocket handshake rejection.
    let http_error = CodexErr::UnexpectedStatus(UnexpectedResponseError {
        status: StatusCode::UPGRADE_REQUIRED,
        body: String::new(),
        user_message: None,
        url: None,
        cf_ray: None,
        request_id: None,
        identity_authorization_error: None,
        identity_error_code: None,
    });
    assert!(!stream.try_switch_fallback_transport(&turn.session_telemetry, &http_error));
    assert!(!client.responses_websocket_enabled());
    client.retry_websocket_at_request_start();
    assert!(client.responses_websocket_enabled());
}

/// Time spent reporting a retry must count toward the server's original deadline.
#[tokio::test]
async fn stream_retry_preserves_deadline_across_delayed_notification() {
    let (mut session, turn_context) = make_session_and_context().await;
    let step_context = StepContext::for_test(Arc::new(turn_context));
    let events = fill_event_queue(&mut session);
    let mut client_session = session.services.model_client.new_session();
    // The second retry emits a notification even when release builds hide the first.
    let mut retry_state = ResponsesStreamRetryState {
        retries: 1,
        ..Default::default()
    };

    tokio::time::pause();
    let advice = RetryAfter::from_delay(Duration::from_secs(10)).expect("retry deadline");
    tokio::time::advance(Duration::from_secs(4)).await;

    // The event queue is full, so reporting the error consumes part of the deadline.
    let retry = handle_response_stream_error(
        &mut retry_state,
        CodexErr::InternalServerError.with_retry_after(advice),
        &mut client_session,
        &session,
        &step_context,
        ResponsesStreamRequest::Sampling,
    );
    tokio::pin!(retry);
    assert!(futures::poll!(&mut retry).is_pending());
    tokio::time::advance(Duration::from_secs(4)).await;
    assert!(matches!(
        events.try_recv().expect("queued event").msg,
        EventMsg::ShutdownComplete
    ));
    assert!(events.is_empty(), "the notice should still wait for space");

    assert!(futures::poll!(&mut retry).is_pending());
    assert!(matches!(
        events.try_recv().expect("retry notice").msg,
        EventMsg::StreamError(_)
    ));
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(futures::poll!(&mut retry).is_pending());
    retry.await.expect("retry should be allowed");
    // Tokio rounds timer deadlines up to the next millisecond.
    let resumed_at = Instant::now();
    assert!(
        (advice.deadline()..=advice.deadline() + Duration::from_millis(1)).contains(&resumed_at),
        "retry resumed at {resumed_at:?}, expected {advice:?}"
    );
}
