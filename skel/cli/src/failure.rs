//! A request to the model that failed: what kind of failure it is and what the server said, for
//! the terminal interface, the window, the plain prompt and the JSON records alike.

use codex_protocol::protocol::CodexErrorInfo;
use codex_protocol::protocol::StreamErrorEvent;
use serde_json::Value;
use skel_tui::Cause;
use skel_tui::Retry;

/// A request that is sent again, as Core tells it.
pub fn retry(e: StreamErrorEvent) -> Retry {
    let why = match (e.additional_details, e.retry_attempt) {
        // The count has fields of its own, and Core's words for it say it once more.
        (Some(details), Some(_)) => server_words(&details),
        (Some(details), None) => format!("{}: {details}", e.message),
        (None, _) => e.message,
    };
    Retry {
        cause: cause(e.codex_error_info.as_ref()),
        why,
        wait_ms: e.retry_delay_ms,
        attempt: e.retry_attempt,
        limit: e.retry_limit,
    }
}

/// What a server said, out of the JSON it said it in: Core passes the body of a refusal on whole.
pub fn server_words(message: &str) -> String {
    let body: Option<Value> = serde_json::from_str(message).ok();
    let said = body
        .as_ref()
        .and_then(|body| body.pointer("/error/message")?.as_str());
    match said.unwrap_or(message).trim() {
        "" | "{}" => "the server refused the request without giving a reason".into(),
        said => match explained(said) {
            Some(more) => format!("{said}. {more}"),
            None => said.to_string(),
        },
    }
}

/// What to do about words of llama.cpp that say it only to whoever knows its insides.
fn explained(said: &str) -> Option<&'static str> {
    const CUT: &str = "The answer was cut off because the context window is full or the server \
         limits the length of an answer. Use /compact, or raise the server's limits";
    const WORDS: [(&str, &str); 8] = [
        ("reason: chat completions: length", CUT),
        ("reason: max_output_tokens", CUT),
        (
            "failed to find a memory slot",
            "The server has no space left for this request. Start it with a larger --ctx-size, or \
             with --parallel 1, so that one request can use all of it",
        ),
        (
            "context size has been exceeded",
            "The answer did not fit into the server's context. Start the server with a larger \
             --ctx-size, or use /compact",
        ),
        (
            "failed to parse tool call arguments",
            "The model wrote a tool call that is not valid JSON. Try again. If this happens often, \
             use a larger or less quantized model",
        ),
        (
            "failed to parse input at pos",
            "The server could not read the format of the model's answer or tool call. Try again, or \
             start the server with the chat template made for this model",
        ),
        (
            "does not match the expected",
            "The server could not read the format of the model's answer or tool call. Try again, or \
             start the server with the chat template made for this model",
        ),
        (
            "failed to parse grammar",
            "The server could not work out which arguments a tool takes. An MCP server with an \
             unusual schema can cause this",
        ),
    ];
    let said = said.to_lowercase();
    let found = WORDS.iter().find(|(words, _)| said.contains(words));
    found.map(|(_, more)| *more)
}

/// What can be done about a failure, by how Core sorts it. A 403 can mean a region, a policy or the
/// key, and a wrong hint would be worse than none.
pub fn cause(info: Option<&CodexErrorInfo>) -> Cause {
    use CodexErrorInfo as Info;
    match info {
        Some(info) if info.is_usage_limit() => Cause::Spent,
        Some(Info::ContextWindowExceeded) => Cause::Full,
        Some(Info::SessionBudgetExceeded) => Cause::Ceiling,
        Some(Info::ModelNotFound) => Cause::Model,
        Some(Info::Unauthorized) => Cause::Key,
        Some(
            Info::RateLimitExceeded
            | Info::ServerOverloaded
            | Info::FlexUnavailable
            | Info::PolicyCapacityUnavailable,
        ) => Cause::Busy,
        Some(Info::InternalServerError) => Cause::Broke,
        Some(Info::HttpConnectionFailed {
            http_status_code: None,
        }) => Cause::NoAnswer,
        Some(
            Info::HttpConnectionFailed {
                http_status_code: Some(status),
            }
            | Info::ResponseStreamConnectionFailed {
                http_status_code: Some(status),
            }
            | Info::ResponseTooManyFailedAttempts {
                http_status_code: Some(status),
            },
        ) => match status {
            401 => Cause::Key,
            402 => Cause::Spent,
            404 => Cause::Model,
            500 => Cause::Broke,
            408 | 429 | 501..=599 => Cause::Busy,
            _ => Cause::Other,
        },
        _ => Cause::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_retry_carries_what_core_says_of_the_wait() {
        let event = |value| serde_json::from_value::<StreamErrorEvent>(value).unwrap();
        let said = retry(event(json!({
            "message": "Reconnecting... 2/4",
            "codex_error_info": {"http_connection_failed": {"http_status_code": 503}},
            "additional_details": "unexpected status 503 Service Unavailable: loading",
            "retry_delay_ms": 2_000, "retry_attempt": 2, "retry_limit": 4,
        })));
        assert_eq!(
            said,
            Retry {
                cause: Cause::Busy,
                why: "unexpected status 503 Service Unavailable: loading".into(),
                wait_ms: Some(2_000),
                attempt: Some(2),
                limit: Some(4),
            }
        );
        // Without a count of its own the one in the words stays.
        let said = retry(event(json!({
            "message": "Reconnecting... 1/5", "additional_details": "reset",
        })));
        assert_eq!(said.why, "Reconnecting... 1/5: reset");
        assert_eq!((said.cause, said.wait_ms), (Cause::Other, None));
    }

    #[test]
    fn a_failure_is_sorted_by_what_can_be_done_about_it() {
        let http = |status| CodexErrorInfo::HttpConnectionFailed {
            http_status_code: status,
        };
        for (info, expected) in [
            (http(None), Cause::NoAnswer),
            (http(Some(401)), Cause::Key),
            (CodexErrorInfo::Unauthorized, Cause::Key),
            (http(Some(402)), Cause::Spent),
            (CodexErrorInfo::UsageLimitExceeded, Cause::Spent),
            (http(Some(404)), Cause::Model),
            (http(Some(500)), Cause::Broke),
            (CodexErrorInfo::InternalServerError, Cause::Broke),
            (http(Some(503)), Cause::Busy),
            (CodexErrorInfo::ServerOverloaded, Cause::Busy),
            (CodexErrorInfo::ContextWindowExceeded, Cause::Full),
            // The person's own ceiling, which is no balance at the server.
            (CodexErrorInfo::SessionBudgetExceeded, Cause::Ceiling),
            // It can mean a region, a policy or the key.
            (http(Some(403)), Cause::Other),
            (CodexErrorInfo::Other, Cause::Other),
        ] {
            assert_eq!(cause(Some(&info)), expected, "{info:?}");
        }
        assert_eq!(cause(None), Cause::Other);
        let body = r#"{"error":{"message":"No such luck."}}"#;
        assert_eq!(server_words(body), "No such luck.");
        assert_eq!(server_words("plain"), "plain");
        let slot = r#"{"error":{"message":"failed to find a memory slot for batch of size 512"}}"#;
        let cut = "Incomplete response returned, reason: Chat Completions: length";
        assert!(server_words(cut).contains("/compact"));
        assert!(server_words(slot).starts_with(
            "failed to find a memory slot for batch of size 512. The server has no space"
        ));
        assert!(server_words("{}").contains("without giving a reason"));
    }
}
