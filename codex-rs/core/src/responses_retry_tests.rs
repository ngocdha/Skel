use super::BUSY_MAX_WAIT;
use super::MAX_SERVER_WAIT;
use super::ResponsesStreamRequest;
use super::ResponsesStreamRetryState;
use super::busy_delay;
use super::busy_delay_with;
use super::handle_response_stream_error;
use super::log_retry;
use super::should_report_first_websocket_retry;
use super::terminal_error_event;
use crate::client::ModelClientSession;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::session::tests::fill_event_queue;
use crate::session::tests::make_session_and_context;
use crate::session::tests::make_session_and_context_with_auth_and_config_and_rx;
use crate::session::turn_context::TurnContext;
use chrono::DateTime;
use chrono::Utc;
use codex_analytics::CompactionPhase;
use codex_config::config_toml::ResponseProcessMode;
use codex_http_client::RetryAfter;
use codex_login::CodexAuth;
use codex_model_provider_info::ValidatedRoute;
use codex_model_provider_info::WireApi;
use codex_model_provider_info::create_oss_provider_with_base_url;
use codex_protocol::error::CodexErr;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::error::CodexErrorSubreason;
use codex_protocol::error::IncompleteKind;
use codex_protocol::error::ResponseIncompleteError;
use codex_protocol::error::RetryLimitReachedError;
use codex_protocol::error::SpendLimitScope;
use codex_protocol::error::UnexpectedResponseError;
use codex_protocol::error::UsageLimitReachedError;
use codex_protocol::protocol::CodexErrorInfo;
use codex_protocol::protocol::Event;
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
    turn: Arc<TurnContext>,
}

/// Fails a sampling request with `err` after `retries` earlier retries, on a route that allows
/// `limit` of them. The clock is paused, so `waited` is exactly what the handler slept.
async fn tried(route: Option<ValidatedRoute>, limit: u64, retries: u64, err: CodexErr) -> Tried {
    let (session, turn_context, events) = session_on(route, limit).await;
    assert_eq!(
        turn_context.provider.info().has_validated_route(),
        route.is_some()
    );
    while events.try_recv().is_ok() {}
    let step_context = StepContext::for_test(Arc::clone(&turn_context));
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
        turn: turn_context,
    }
}

/// A session whose turn uses `route`, or the stock provider, with `limit` stream retries.
async fn session_on(
    route: Option<ValidatedRoute>,
    limit: u64,
) -> (
    Arc<Session>,
    Arc<TurnContext>,
    async_channel::Receiver<Event>,
) {
    make_session_and_context_with_auth_and_config_and_rx(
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
            if route.is_some() {
                config.response_process_mode = ResponseProcessMode::AfterCompleteResponse;
            }
        },
    )
    .await
}

/// An answer that the Chat decoder gives up, as one that another request can make good or not.
fn incomplete(kind: IncompleteKind) -> CodexErr {
    CodexErrorDetails::ResponseIncomplete(Box::new(ResponseIncompleteError {
        kind,
        partial_output: vec![],
        reason: "Chat Completions: stream disconnected".into(),
        response_id: None,
        token_usage: None,
    }))
    .into()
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
        (ValidatedRoute::Antigravity, 0, 0),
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

/// So is a 5xx whose body says it, while a limit per minute that is called a quota is waited out.
#[tokio::test]
async fn a_spent_balance_under_a_5xx_is_final_on_skel_routes() {
    let answered = |status: u16, body: &str| {
        codex_api::map_api_error(codex_api::ApiError::Transport(
            codex_api::TransportError::Http {
                status: StatusCode::from_u16(status).expect("status"),
                url: None,
                headers: None,
                body: Some(body.into()),
                retry_after: None,
            },
        ))
    };
    let spent = r#"{"code":"insufficient_balance","message":"m"}"#;
    let limited =
        r#"{"error":{"code":"quota_exceeded","message":"Quota exceeded for requests per minute"}}"#;
    for route in SKEL_ROUTES {
        for status in [429, 500, 503] {
            let err = answered(status, spent);
            let ended = tried(Some(route), /*limit*/ 4, /*retries*/ 0, err).await;
            let err = ended.result.expect_err("a spent balance is final");
            assert!(matches!(err.details(), CodexErrorDetails::QuotaExceeded));
            assert!(ended.waited.is_zero() && ended.events.is_empty());
            let err = answered(status, limited);
            let again = tried(Some(route), /*limit*/ 4, /*retries*/ 0, err).await;
            assert!(again.result.is_ok(), "{route:?} ended on {status}");
            assert!(!again.waited.is_zero());
        }
    }
    // Stock Codex tries a 5xx again as before.
    let err = answered(503, spent);
    let stock = tried(
        /*route*/ None, /*limit*/ 4, /*retries*/ 0, err,
    )
    .await;
    assert!(stock.result.is_ok());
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

/// The waits for a busy server that gave no delay: 1, 2, 4, 8, 16 and then 30 seconds.
#[test]
fn the_busy_schedule_doubles_from_one_second_and_stops_at_thirty() {
    let seconds = |retry| busy_delay_with(retry, /*jitter*/ 1.0).as_secs_f64();
    let waits: Vec<f64> = (1..=8).map(seconds).collect();
    assert_eq!(waits, [1.0, 2.0, 4.0, 8.0, 16.0, 30.0, 30.0, 30.0]);
    // Attempt zero is the first one, and a count past any real limit does not overflow.
    assert_eq!(seconds(0), 1.0);
    assert_eq!(seconds(u64::MAX), 30.0);
    // The jitter never lifts a wait over the cap.
    assert_eq!(
        busy_delay_with(/*retry_count*/ 6, /*jitter*/ 1.1),
        BUSY_MAX_WAIT
    );
    assert_eq!(
        busy_delay_with(/*retry_count*/ 3, /*jitter*/ 0.9),
        Duration::from_millis(3600)
    );
    for retry in 1..=8 {
        let base = busy_delay_with(retry, /*jitter*/ 1.0);
        for _ in 0..50 {
            let wait = busy_delay(retry);
            assert!(wait >= base.mul_f64(0.9) && wait <= base.mul_f64(1.1).min(BUSY_MAX_WAIT));
        }
    }
}

/// A 429, a 5xx and an overload wait on that schedule when the server gave no delay. With the
/// default limit of four retries a step waits about 15 seconds in all.
#[tokio::test]
async fn a_busy_server_is_waited_for_on_the_slow_schedule() {
    let busy: Vec<fn() -> CodexErr> = vec![
        too_many_requests,
        || status(503, "unavailable"),
        || status(529, "overloaded"),
        || CodexErr::ServerOverloaded,
        || CodexErr::InternalServerError,
        || CodexErrorDetails::RateLimitExceeded("slow down".into()).into(),
    ];
    for make in busy {
        let mut whole = Duration::ZERO;
        for retries in 0..4 {
            let route = Some(ValidatedRoute::HostedChat);
            let tried = tried(route, /*limit*/ 4, retries, make()).await;
            assert!(tried.result.is_ok());
            let base = Duration::from_secs(1 << retries);
            // Tokio rounds a timer up to the next millisecond, so a wait drawn just under the
            // top of the jitter range ends up to a millisecond past it.
            let most = base.mul_f64(1.1) + Duration::from_millis(1);
            assert!(
                tried.waited >= base.mul_f64(0.9) && tried.waited <= most,
                "retry {} of {} waited {:?}",
                retries + 1,
                make(),
                tried.waited
            );
            whole += tried.waited;
        }
        assert!((13.5..=16.5).contains(&whole.as_secs_f64()), "{whole:?}");
        // A higher limit reaches the cap and goes no further.
        let route = Some(ValidatedRoute::Device);
        let tried = tried(route, /*limit*/ 9, /*retries*/ 8, make()).await;
        // Tokio rounds a timer up to the next millisecond.
        let most = BUSY_MAX_WAIT + Duration::from_millis(1);
        assert!(tried.waited >= Duration::from_secs(27) && tried.waited <= most);
    }
}

/// A server can close a connection that was kept for it just as the next request goes out. Nothing
/// came of that one, so it is sent again at once, on Chat as on Responses.
#[tokio::test]
async fn a_request_that_a_closing_connection_lost_is_sent_again() {
    for route in SKEL_ROUTES {
        let err = CodexErr::Stream("connection closed before message completed".into());
        let again = tried(Some(route), /*limit*/ 4, /*retries*/ 0, err).await;
        assert!(again.result.is_ok(), "{route:?}");
        assert!(again.waited < Duration::from_millis(300), "{route:?}");
        assert!(matches!(
            again.events.as_slice(),
            [EventMsg::StreamError(_)]
        ));
    }
}

/// What came of an answer that broke off is paid for, so a step asks again three times at most, and
/// never more often than the profile allows for all of its retries together.
#[tokio::test]
async fn a_chat_answer_that_broke_off_is_asked_for_again_within_the_budget() {
    for route in [ValidatedRoute::Device, ValidatedRoute::HostedChat] {
        for (limit, before, expected) in [
            (4, 0, vec![(1, 3), (2, 3), (3, 3)]),
            (9, 0, vec![(1, 3), (2, 3), (3, 3)]),
            (2, 0, vec![(1, 2), (2, 2)]),
            (0, 0, vec![]),
            // Retries for another reason have used up a part.
            (4, 2, vec![(3, 4), (4, 4)]),
            (9, 2, vec![(3, 5), (4, 5), (5, 5)]),
        ] {
            let (session, turn_context, events) = session_on(Some(route), limit).await;
            while events.try_recv().is_ok() {}
            let step_context = StepContext::for_test(turn_context);
            let mut client_session = session.services.model_client.new_session();
            let mut retry_state = ResponsesStreamRetryState {
                retries: before,
                ..Default::default()
            };
            tokio::time::pause();
            let start = Instant::now();
            let ended = loop {
                let again = handle_response_stream_error(
                    &mut retry_state,
                    incomplete(IncompleteKind::Broken),
                    &mut client_session,
                    &session,
                    &step_context,
                    ResponsesStreamRequest::Sampling,
                );
                if let Err(err) = again.await {
                    break err;
                }
            };
            // It waits as for any connection that broke.
            assert!(start.elapsed() < Duration::from_secs(8));
            tokio::time::resume();
            let mut notices = vec![];
            while let Ok(Event { msg, .. }) = events.try_recv() {
                let EventMsg::StreamError(notice) = msg else {
                    panic!("{msg:?}");
                };
                assert_eq!(
                    notice.additional_details.as_deref(),
                    Some("the answer broke off: stream disconnected")
                );
                notices.push((
                    notice.retry_attempt.expect("attempt"),
                    notice.retry_limit.expect("limit"),
                ));
            }
            assert_eq!(notices, expected, "{route:?} {limit} {before}");
            // The turn ends with the decoder's own words, as it did at once before.
            assert_eq!(
                ended.to_string(),
                "Incomplete response returned, reason: Chat Completions: stream disconnected"
            );
        }
    }
}

#[tokio::test]
async fn an_answer_is_not_asked_for_again_if_that_cannot_help_or_some_of_it_was_used() {
    let route = Some(ValidatedRoute::HostedChat);
    for (route, kind) in [
        (route, IncompleteKind::Final),
        (route, IncompleteKind::Empty),
        // A server of the user's own would read the whole prompt again, on either wire.
        (Some(ValidatedRoute::Device), IncompleteKind::Silent),
        (Some(ValidatedRoute::Network), IncompleteKind::Silent),
    ] {
        let ended = tried(
            route,
            /*limit*/ 4,
            /*retries*/ 0,
            incomplete(kind),
        )
        .await;
        assert!(ended.result.is_err() && ended.events.is_empty(), "{kind:?}");
    }
    // Where Core gets an answer as it comes, a call of it can have run, or a part of it is saved.
    let (session, turn_context, _events) = session_on(route, /*limit*/ 4).await;
    let mut turn_context = Arc::into_inner(turn_context).expect("the only turn");
    let config = Arc::make_mut(&mut turn_context.config);
    config.response_process_mode = ResponseProcessMode::Streaming;
    let step_context = StepContext::for_test(Arc::new(turn_context));
    let mut client_session = session.services.model_client.new_session();
    for (request, again) in [
        (ResponsesStreamRequest::Sampling, false),
        // A summary is taken whole or not at all.
        (
            ResponsesStreamRequest::LocalCompaction(CompactionPhase::MidTurn),
            true,
        ),
    ] {
        let mut retry_state = ResponsesStreamRetryState::default();
        let handled = handle_response_stream_error(
            &mut retry_state,
            incomplete(IncompleteKind::Broken),
            &mut client_session,
            &session,
            &step_context,
            request,
        );
        assert_eq!(handled.await.is_ok(), again, "{request:?}");
    }
}

/// A step of a run that nobody watches, against a server that is always busy.
struct Unattended {
    session: Arc<Session>,
    step_context: Arc<StepContext>,
    events: async_channel::Receiver<Event>,
    client_session: ModelClientSession,
    retry_state: ResponsesStreamRetryState,
}

impl Unattended {
    async fn on(route: ValidatedRoute) -> Self {
        let (session, turn_context, events) = session_on(Some(route), /*limit*/ 4).await;
        let mut turn_context = Arc::into_inner(turn_context).expect("the only turn");
        Arc::make_mut(&mut turn_context.config).outlasts_busy_server = true;
        Self {
            client_session: session.services.model_client.new_session(),
            session,
            step_context: StepContext::for_test(Arc::new(turn_context)),
            events,
            retry_state: ResponsesStreamRetryState::default(),
        }
    }

    /// Fails a request. Returns how long it waited to send it again, and as which retry of how many, or
    /// `None` at the end of the turn.
    async fn fails(&mut self, err: CodexErr) -> Option<(Duration, u64, u64)> {
        while self.events.try_recv().is_ok() {}
        let start = Instant::now();
        let again = handle_response_stream_error(
            &mut self.retry_state,
            err,
            &mut self.client_session,
            &self.session,
            &self.step_context,
            ResponsesStreamRequest::Sampling,
        );
        again.await.ok()?;
        let waited = start.elapsed();
        let Ok(Event {
            msg: EventMsg::StreamError(notice),
            ..
        }) = self.events.try_recv()
        else {
            panic!("no notice");
        };
        let (attempt, limit) = (notice.retry_attempt, notice.retry_limit);
        Some((waited, attempt.expect("attempt"), limit.expect("limit")))
    }

    /// How often and how long it waits for a server that always fails so, and the last limit it named.
    async fn waits(&mut self, make: impl Fn() -> CodexErr) -> (u64, f64, u64) {
        let mut all = (0, 0.0, 0);
        while let Some((waited, attempt, limit)) = self.fails(make()).await {
            assert_eq!(attempt, all.0 + 1);
            all = (attempt, all.1 + waited.as_secs_f64(), limit);
        }
        all
    }
}

/// Nobody is there to try again later, so it asks for about two minutes, and not for 15 seconds.
#[tokio::test]
async fn a_run_that_nobody_watches_outlasts_a_busy_server() {
    let busy: Vec<fn() -> CodexErr> = vec![
        too_many_requests,
        || status(503, "unavailable"),
        || status(529, "overloaded"),
        || CodexErr::ServerOverloaded,
        || CodexErrorDetails::RateLimitExceeded("slow down".into()).into(),
    ];
    for route in SKEL_ROUTES {
        for make in &busy {
            let mut step = Unattended::on(route).await;
            tokio::time::pause();
            let (times, waited, limit) = step.waits(make).await;
            tokio::time::resume();
            assert_eq!((times, limit), (8, 8), "{route:?} {}", make());
            // 121 seconds, and a tenth more or less.
            assert!((108.0..=134.0).contains(&waited), "{route:?} {waited}");
        }
    }
    // These may fail at the request itself, or cannot be mended by waiting.
    let others: Vec<(fn() -> CodexErr, u64)> = vec![
        (|| CodexErr::InternalServerError, 4),
        (|| status(502, "bad gateway"), 4),
        (|| CodexErr::Stream("closed".into()), 4),
        (|| incomplete(IncompleteKind::Broken), 3),
        (|| CodexErr::QuotaExceeded, 0),
        (
            || too_many_requests().with_subreason(Some(CodexErrorSubreason::BalanceExhausted)),
            0,
        ),
        (|| status(401, "bad key"), 0),
    ];
    for (make, expected) in others {
        let mut step = Unattended::on(ValidatedRoute::HostedChat).await;
        tokio::time::pause();
        let (times, waited, _) = step.waits(make).await;
        tokio::time::resume();
        assert_eq!(times, expected, "{}", make());
        assert!(waited < 17.0, "{waited}");
    }
}

/// It never comes back before the time that the server gave. Nor does a server that names a second each
/// time use the retries up within seconds, or one that names a minute keep the run for longer than
/// the usual retries do.
#[tokio::test]
async fn outlasting_a_busy_server_keeps_to_its_advice() {
    for (advised, times, waited) in [
        (1, 8, 108.0..=134.0),
        // Five times as it says. Then Skel's own wait is longer.
        (20, 6, 126.0..=134.0),
        (60, 4, 239.0..=241.0),
        (301, 0, 0.0..=0.0),
    ] {
        let mut step = Unattended::on(ValidatedRoute::HostedResponses).await;
        tokio::time::pause();
        let advice = Duration::from_secs(advised);
        let mut all = (0, 0.0);
        loop {
            let after = RetryAfter::from_delay(advice).expect("deadline");
            let err = status(503, "unavailable").with_retry_after(after);
            let Some((own, ..)) = step.fails(err).await else {
                break;
            };
            assert!(
                own >= advice,
                "{own:?} is before the {advised} s it asked for"
            );
            all = (all.0 + 1, all.1 + own.as_secs_f64());
        }
        tokio::time::resume();
        assert_eq!(all.0, times, "{advised} s");
        assert!(waited.contains(&all.1), "{advised} s: {} s in all", all.1);
    }
}

/// It may be the WebSocket that is refused, so that is left after the usual retries and not after two
/// minutes. The rest of the time is for HTTP, and even the first request there waits as the server says.
#[tokio::test]
async fn outlasting_a_busy_server_leaves_the_websocket_as_soon_as_before() {
    let (session, turn_context, events) = make_session_and_context_with_auth_and_config_and_rx(
        CodexAuth::from_api_key("Test API Key"),
        Vec::new(),
        |config| {
            let provider = &mut config.model_provider;
            *provider =
                create_oss_provider_with_base_url("http://127.0.0.1:9/v1", WireApi::Responses);
            provider
                .capabilities
                .get_or_insert_default()
                .validated_route = Some(ValidatedRoute::HostedResponses);
            provider.supports_websockets = true;
            provider.stream_max_retries = Some(4);
        },
    )
    .await;
    let mut turn_context = Arc::into_inner(turn_context).expect("the only turn");
    Arc::make_mut(&mut turn_context.config).outlasts_busy_server = true;
    let mut step = Unattended {
        client_session: session.services.model_client.new_session(),
        session,
        step_context: StepContext::for_test(Arc::new(turn_context)),
        events,
        retry_state: ResponsesStreamRetryState::default(),
    };
    let websocket = |step: &Unattended| {
        let client = &step.session.services.model_client;
        client.responses_websocket_enabled()
    };
    tokio::time::pause();
    for attempt in 1..=4 {
        assert!(websocket(&step));
        let busy = step.fails(CodexErr::ServerOverloaded).await;
        assert!(
            matches!(busy, Some((_, own, 8)) if own == attempt),
            "{busy:?}"
        );
    }
    assert!(websocket(&step));
    while step.events.try_recv().is_ok() {}
    // Skel's own wait would be 16 seconds by now.
    let advice = Duration::from_secs(5);
    let after = RetryAfter::from_delay(advice).expect("deadline");
    let start = Instant::now();
    handle_response_stream_error(
        &mut step.retry_state,
        CodexErr::ServerOverloaded.with_retry_after(after),
        &mut step.client_session,
        &step.session,
        &step.step_context,
        ResponsesStreamRequest::Sampling,
    )
    .await
    .expect("another request");
    assert!(start.elapsed() >= advice, "{:?}", start.elapsed());
    assert!(!websocket(&step));
    let told = step.events.try_recv().expect("a warning").msg;
    assert!(matches!(told, EventMsg::Warning(_)), "{told:?}");
    for attempt in 5..=8 {
        let busy = step.fails(CodexErr::ServerOverloaded).await;
        assert!(
            matches!(busy, Some((_, own, 8)) if own == attempt),
            "{busy:?}"
        );
    }
    assert!(step.fails(CodexErr::ServerOverloaded).await.is_none());
    tokio::time::resume();
}

/// A server that answers again may well break off its first answer. That has the usual retries left.
#[tokio::test]
async fn outlasting_a_busy_server_uses_up_no_other_retry() {
    let mut step = Unattended::on(ValidatedRoute::Device).await;
    tokio::time::pause();
    for attempt in 1..=6 {
        let busy = step.fails(CodexErr::ServerOverloaded).await;
        assert!(
            matches!(busy, Some((_, own, 8)) if own == attempt),
            "{busy:?}"
        );
    }
    let (times, ..) = step.waits(|| incomplete(IncompleteKind::Broken)).await;
    assert_eq!(times, 3);
    let busy = step.fails(CodexErr::ServerOverloaded).await;
    assert!(matches!(busy, Some((_, 7, 8))), "{busy:?}");
    tokio::time::resume();
}

/// What the server asks for wins, a broken stream still reconnects fast, and stock Codex keeps
/// its 200 ms backoff for a 5xx.
#[tokio::test]
async fn the_slow_schedule_is_for_busy_skel_routes_without_advice_only() {
    let route = Some(ValidatedRoute::HostedResponses);
    let advice = || RetryAfter::from_delay(Duration::from_secs(7)).expect("deadline");
    let advised: Vec<fn() -> CodexErr> =
        vec![too_many_requests, || status(503, "unavailable"), || {
            CodexErr::ServerOverloaded
        }];
    for make in advised {
        tokio::time::pause();
        let err = make().with_retry_after(advice());
        tokio::time::resume();
        let tried = tried(route, /*limit*/ 4, /*retries*/ 0, err).await;
        assert!(tried.result.is_ok());
        assert!(
            tried.waited > Duration::from_secs(1) && tried.waited <= Duration::from_millis(7001),
            "{:?}",
            tried.waited
        );
    }
    for err in [CodexErr::Stream("closed early".into()), CodexErr::Timeout] {
        let tried = tried(route, /*limit*/ 4, /*retries*/ 0, err).await;
        assert!(tried.result.is_ok());
        assert!(
            tried.waited < Duration::from_millis(300),
            "{:?}",
            tried.waited
        );
    }
    let unavailable = status(503, "unavailable");
    let stock = tried(
        /*route*/ None,
        /*limit*/ 4,
        /*retries*/ 0,
        unavailable,
    )
    .await;
    assert!(stock.result.is_ok());
    assert!(
        stock.waited < Duration::from_millis(300),
        "{:?}",
        stock.waited
    );
}

/// `Retry-After: 0` or a date that has passed is no advice: without a wait of Skel's own, every
/// retry of the step would be gone within a tenth of a second. Stock Codex obeys it.
#[tokio::test]
async fn advice_that_has_run_out_does_not_use_up_the_retries_at_once() {
    let route = Some(ValidatedRoute::HostedChat);
    let over = || RetryAfter::from_delay(Duration::ZERO).expect("deadline");
    let busy: Vec<fn() -> CodexErr> =
        vec![too_many_requests, || status(503, "unavailable"), || {
            CodexErr::ServerOverloaded
        }];
    for make in busy {
        let err = make().with_retry_after(over());
        let tried = tried(route, /*limit*/ 4, /*retries*/ 2, err).await;
        assert!(tried.result.is_ok());
        let waited = tried.waited.as_millis() as u64;
        assert!((3600..=4401).contains(&waited), "{waited}");
        let [EventMsg::StreamError(notice)] = tried.events.as_slice() else {
            panic!("one notice, not {:?}", tried.events);
        };
        assert!(notice.retry_delay_ms.expect("a wait").abs_diff(waited) <= 2);
    }
    // What is not a busy server keeps the quick backoff.
    let err = status(408, "timeout").with_retry_after(over());
    let quick = tried(route, /*limit*/ 4, /*retries*/ 0, err).await;
    assert!(quick.result.is_ok());
    assert!((180..=221).contains(&quick.waited.as_millis()));
    let err = too_many_requests().with_retry_after(over());
    let stock = tried(
        /*route*/ None, /*limit*/ 4, /*retries*/ 0, err,
    )
    .await;
    assert!(stock.result.is_ok() && stock.waited < Duration::from_millis(5));
}

/// A 429 is the status it is. Nothing claims a retry limit where no retry was made.
#[tokio::test]
async fn a_final_429_says_how_often_it_was_tried_again() {
    const LATER: &str =
        ". Try again later. If this keeps happening, check your provider's rate limits.";
    for (route, limit, retries, expected) in [
        (
            ValidatedRoute::ClaudeCode,
            0,
            0,
            "the server answered 429 Too Many Requests",
        ),
        (
            ValidatedRoute::HostedChat,
            1,
            1,
            "the server answered 429 Too Many Requests after 1 retry",
        ),
        (
            ValidatedRoute::Device,
            4,
            4,
            "the server answered 429 Too Many Requests after 4 retries",
        ),
    ] {
        let tried = tried(Some(route), limit, retries, too_many_requests()).await;
        let err = tried.result.expect_err("no retry is left");
        let event = terminal_error_event(&tried.turn, &err, /*message_prefix*/ None);
        assert_eq!(event.message, format!("{expected}{LATER}"));
        let event = terminal_error_event(&tried.turn, &err, Some("Compacting".into()));
        assert_eq!(event.message, format!("Compacting: {expected}{LATER}"));
    }
    // While it is tried again, the notice has the status and no limit either.
    let route = Some(ValidatedRoute::HostedChat);
    let tried_again = tried(
        route,
        /*limit*/ 4,
        /*retries*/ 0,
        too_many_requests(),
    )
    .await;
    let [EventMsg::StreamError(notice)] = tried_again.events.as_slice() else {
        panic!("one notice, not {:?}", tried_again.events);
    };
    assert_eq!(notice.message, "Reconnecting... 1/4");
    assert_eq!(
        notice.additional_details.as_deref(),
        Some("the server answered 429 Too Many Requests")
    );
    // Stock Codex keeps its words.
    let stock = tried(
        /*route*/ None,
        /*limit*/ 4,
        /*retries*/ 0,
        too_many_requests(),
    )
    .await;
    let err = stock.result.expect_err("stock ends a 429 without advice");
    let event = terminal_error_event(&stock.turn, &err, /*message_prefix*/ None);
    assert_eq!(
        event.message,
        format!("exceeded retry limit, last status: 429 Too Many Requests{LATER}")
    );
}

/// Other errors keep their own words, and a busy server's time to come back is passed on.
#[tokio::test]
async fn a_final_error_of_a_busy_server_names_the_time_it_gave() {
    let (_session, turn, _events) = session_on(Some(ValidatedRoute::HostedChat), /*limit*/ 4).await;
    tokio::time::pause();
    let advice = RetryAfter::from_delay(Duration::from_mins(10)).expect("deadline");
    let named = |err: &CodexErr| terminal_error_event(&turn, err, /*message_prefix*/ None).message;
    let plain = status(503, "maintenance");
    assert_eq!(named(&plain), plain.to_string());
    let message = named(&status(503, "maintenance").with_retry_after(advice));
    let (words, time) = message.split_once(". Try again at ").expect("a time");
    assert_eq!(words, plain.to_string());
    assert!(
        time.ends_with(" UTC.") && time.len() == "2026-12-27 03:54:45 UTC.".len(),
        "{time}"
    );
    let message = named(&too_many_requests().with_retry_after(advice));
    assert!(message.starts_with("the server answered 429 Too Many Requests. Try again at 2"));
    // A key that is refused has nothing to wait for, whatever the header says.
    let refused = status(401, "bad key");
    assert_eq!(
        named(&status(401, "bad key").with_retry_after(advice)),
        refused.to_string()
    );
    // The same time goes along as a number, and so does the end of a plan's limit.
    let time = |err: &CodexErr| terminal_error_event(&turn, err, /*message_prefix*/ None).retry_at;
    let due = time(&too_many_requests().with_retry_after(advice)).expect("a time");
    assert!(
        (598..=602).contains(&(due - Utc::now().timestamp())),
        "{due}"
    );
    assert_eq!(time(&plain), None);
    assert_eq!(time(&refused.with_retry_after(advice)), None);
    let resets_at = DateTime::from_timestamp(1_798_300_000, 0);
    let limit = CodexErr::UsageLimitReached(UsageLimitReachedError {
        plan_type: None,
        resets_at,
        limit_window_minutes: None,
        rate_limits: None,
        promo_message: None,
        rate_limit_reached_type: None,
    });
    assert_eq!(time(&limit), Some(1_798_300_000));
}

/// A server may ask Skel to wait five minutes and no longer. Past that the turn ends at once,
/// with the time to try again, whatever is left of the retry limit.
#[tokio::test]
async fn a_wait_of_more_than_five_minutes_ends_the_turn_on_skel_routes() {
    assert_eq!(MAX_SERVER_WAIT, Duration::from_mins(5));
    let asked = |make: fn() -> CodexErr, wait: Duration| {
        tokio::time::pause();
        let advice = RetryAfter::from_delay(wait).expect("deadline");
        tokio::time::resume();
        make().with_retry_after(advice)
    };
    let busy: Vec<fn() -> CodexErr> = vec![
        too_many_requests,
        || status(503, "maintenance"),
        || CodexErr::ServerOverloaded,
        || CodexErr::Stream("closed early".into()),
        || status(408, "timeout"),
    ];
    for route in SKEL_ROUTES {
        for make in &busy {
            let err = asked(*make, MAX_SERVER_WAIT + Duration::from_secs(1));
            let name = err.to_string();
            let tried = tried(Some(route), /*limit*/ 4, /*retries*/ 0, err).await;
            let err = tried.result.expect_err("a wait this long is not slept");
            assert!(tried.waited.is_zero(), "{route:?} waited for: {name}");
            assert!(tried.events.is_empty(), "{route:?} said {:?}", tried.events);
            let event = terminal_error_event(&tried.turn, &err, /*message_prefix*/ None);
            assert!(
                event.message.contains(". Try again at 2"),
                "{}",
                event.message
            );
            let wait = event.retry_at.expect("a time") - Utc::now().timestamp();
            assert!((300..=302).contains(&wait), "{wait}");
            assert!(!event.message.contains("retry limit"), "{}", event.message);
        }
    }
    // Five minutes exactly are still waited for.
    let route = Some(ValidatedRoute::HostedChat);
    let err = asked(too_many_requests, MAX_SERVER_WAIT);
    let slept = tried(route, /*limit*/ 4, /*retries*/ 0, err).await;
    assert!(slept.result.is_ok());
    let nearly = MAX_SERVER_WAIT - Duration::from_secs(1);
    assert!(slept.waited > nearly && slept.waited <= MAX_SERVER_WAIT + Duration::from_millis(1));
    // Stock Codex still does as the server says.
    let err = asked(too_many_requests, Duration::from_hours(1));
    let stock = tried(
        /*route*/ None, /*limit*/ 4, /*retries*/ 0, err,
    )
    .await;
    assert!(stock.result.is_ok());
    assert!(stock.waited > Duration::from_mins(59));
}

/// Skel's routes say how long the wait is, which retry this is and how many there may be.
#[tokio::test]
async fn the_retry_notice_carries_the_wait_on_skel_routes() {
    let notice = |tried: &Tried| match tried.events.as_slice() {
        [EventMsg::StreamError(notice)] => notice.clone(),
        other => panic!("one notice, not {other:?}"),
    };
    let route = Some(ValidatedRoute::HostedResponses);
    let third = tried(
        route,
        /*limit*/ 4,
        /*retries*/ 2,
        status(503, "busy"),
    )
    .await;
    let said = notice(&third);
    let wait = said.retry_delay_ms.expect("a wait");
    assert!((3600..=4400).contains(&wait), "{wait}");
    // The paused clock counts whole milliseconds.
    assert!((third.waited.as_millis() as u64).abs_diff(wait) <= 2);
    assert_eq!((said.retry_attempt, said.retry_limit), (Some(3), Some(4)));
    assert_eq!(
        said.codex_error_info,
        Some(CodexErrorInfo::HttpConnectionFailed {
            http_status_code: Some(503)
        })
    );

    tokio::time::pause();
    let advice = RetryAfter::from_delay(Duration::from_secs(7)).expect("deadline");
    tokio::time::resume();
    let err = too_many_requests().with_retry_after(advice);
    let asked = tried(route, /*limit*/ 4, /*retries*/ 0, err).await;
    let said = notice(&asked);
    let wait = said.retry_delay_ms.expect("a wait");
    assert!((6000..=7000).contains(&wait), "{wait}");
    assert_eq!((said.retry_attempt, said.retry_limit), (Some(1), Some(4)));

    // Stock Codex says what it said before.
    let unavailable = status(503, "busy");
    let stock = tried(
        /*route*/ None,
        /*limit*/ 4,
        /*retries*/ 1,
        unavailable,
    )
    .await;
    let said = notice(&stock);
    assert_eq!(
        (said.retry_delay_ms, said.retry_attempt, said.retry_limit),
        (None, None, None)
    );
    assert!(matches!(
        said.codex_error_info,
        Some(CodexErrorInfo::ResponseStreamDisconnected { .. })
    ));
}
