//! For a host that gives a server nothing but calls of its tools, as Skel does.
//!
//! It answers no question of a server. In 2026-07-28 that is an `input_required` result, for which
//! the client would send the call again, and before it a request that the server sends by itself.
//! A call is approved once and recorded once, so it is sent once.

use std::future::Future;

use rmcp::ErrorData;
use rmcp::RoleClient;
use rmcp::model::CallToolResult;
use rmcp::model::ClientRequest;
use rmcp::model::ContentBlock;
use rmcp::model::ElicitRequestParams;
use rmcp::model::ErrorCode;
use rmcp::model::InputRequest;
use rmcp::model::InputRequests;
use rmcp::model::JsonRpcMessage;
use rmcp::model::ServerRequest;
use rmcp::model::ServerResult;
use rmcp::service::RxJsonRpcMessage;
use rmcp::service::ServiceError;
use rmcp::service::TxJsonRpcMessage;
use rmcp::transport::Transport;
use serde_json::Value;

/// So many of a server's questions are quoted, each up to so many characters.
const MOST_QUOTED: usize = 3;
const LONGEST_QUOTE: usize = 200;
const UNKNOWN: &str = "input of an unknown kind";

/// Drops what a server asks unless it was sent `initialize`. In 2026-07-28 a server sends no
/// requests, and over stdio a client writes no response, not even an error.
pub(crate) struct WithoutServerRequests<T> {
    inner: T,
    pass: bool,
}

impl<T> WithoutServerRequests<T> {
    /// With `tools_only` off all of it passes.
    pub(crate) fn new(inner: T, tools_only: bool) -> Self {
        Self {
            inner,
            pass: !tools_only,
        }
    }
}

impl<T: Transport<RoleClient>> Transport<RoleClient> for WithoutServerRequests<T> {
    type Error = T::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleClient>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        if let JsonRpcMessage::Request(request) = &item
            && matches!(request.request, ClientRequest::InitializeRequest(_))
        {
            // An older protocol, in which each request has an answer. `refused` is it.
            self.pass = true;
        }
        self.inner.send(item)
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleClient>> {
        loop {
            let message = self.inner.receive().await?;
            if !self.pass && matches!(message, JsonRpcMessage::Request(_)) {
                tracing::warn!("ignored a request that an MCP server must not send");
                continue;
            }
            return Some(message);
        }
    }

    fn close(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send {
        self.inner.close()
    }
}

/// The answer to a request of an older server, which was told that this client has no such thing.
/// A ping is no question.
pub(crate) fn refused(request: &ServerRequest) -> Option<ErrorData> {
    if matches!(request, ServerRequest::PingRequest(_)) {
        return None;
    }
    let method = request.method().to_string();
    Some(ErrorData::new(
        ErrorCode::METHOD_NOT_FOUND,
        method,
        /*data*/ None,
    ))
}

/// The result of a call, whether the server finished it or wants something first.
pub(crate) fn call_result(result: ServerResult) -> Result<CallToolResult, ServiceError> {
    let wants = match &result {
        ServerResult::InputRequiredResult(result) => wants(result.input_requests.as_ref()),
        // It asks for what the library does not know.
        ServerResult::CustomResult(result)
            if result.0.get("resultType").and_then(Value::as_str) == Some("input_required") =>
        {
            UNKNOWN.to_string()
        }
        _ => return crate::request_input::complete_tool_result(result),
    };
    Ok(CallToolResult::error(vec![ContentBlock::text(format!(
        "The server did not finish this call. It wants {wants}. Skel gives a server no input and \
         does not send a call again. What this one did so far is not known."
    ))]))
}

fn wants(requests: Option<&InputRequests>) -> String {
    let mut wants = Vec::new();
    for request in requests.into_iter().flat_map(InputRequests::values) {
        let one = match request {
            InputRequest::Elicitation(request) => match &request.params {
                ElicitRequestParams::FormElicitationParams { message, .. }
                | ElicitRequestParams::UrlElicitationParams { message, .. } => {
                    let quote: String = message.chars().take(LONGEST_QUOTE).collect();
                    // The server's own words, with nothing in them that a terminal acts on.
                    format!("an answer from the user to {quote:?}")
                }
                _ => UNKNOWN.to_string(),
            },
            InputRequest::CreateMessage(_) => "an answer from a model".to_string(),
            InputRequest::ListRoots(_) => "the folders of the workspace".to_string(),
            _ => UNKNOWN.to_string(),
        };
        if wants.contains(&one) {
            continue;
        }
        if wants.len() == MOST_QUOTED {
            // One reply has room for a hundred thousand of them.
            wants.push("more".to_string());
            break;
        }
        wants.push(one);
    }
    if wants.is_empty() {
        return "the call to be sent again".to_string();
    }
    wants.join(" and ")
}

#[cfg(test)]
#[path = "tools_only_tests.rs"]
mod tests;
