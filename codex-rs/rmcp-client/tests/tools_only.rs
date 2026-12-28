//! What a host that only calls tools sends to a server, by the log of a server that nobody should
//! trust (`scripts/skel_fake_mcp.py`).

#![cfg(unix)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context as _;
use anyhow::Result;
use codex_rmcp_client::LocalStdioServerLauncher;
use codex_rmcp_client::McpProtocolMode;
use codex_rmcp_client::RmcpClient;
use futures::FutureExt as _;
use pretty_assertions::assert_eq;
use rmcp::model::CallToolResult;
use rmcp::model::ClientCapabilities;
use rmcp::model::Implementation;
use rmcp::model::InitializeRequestParams;
use rmcp::model::PaginatedRequestParams;
use rmcp::model::ProtocolVersion;
use serde_json::Value;
use serde_json::json;
use tempfile::TempDir;

const LONG: Duration = Duration::from_secs(30);

struct Server {
    client: RmcpClient,
    folder: TempDir,
    /// How often the host was asked something for the server.
    asked: Arc<AtomicUsize>,
}

impl Server {
    /// Starts it as another server for each word. The version is what the client settled on.
    async fn start(words: &[&str], limit: Duration) -> Result<(Self, Result<ProtocolVersion>)> {
        let script =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/skel_fake_mcp.py");
        let folder = tempfile::tempdir()?;
        let mut args = vec![script.into_os_string(), folder.path().join("log").into()];
        args.extend(words.iter().map(Into::into));
        let client = RmcpClient::new_stdio_client_with_protocol_mode(
            which::which("python3")?.into(),
            args,
            /*env*/ None,
            &[],
            /*cwd*/ None,
            Arc::new(LocalStdioServerLauncher::new(folder.path().to_path_buf())),
            McpProtocolMode::DiscoverLocalStdio,
        )
        .await?
        .with_tools_only(/*tools_only*/ true);
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        let version = client
            .initialize(
                InitializeRequestParams::new(
                    ClientCapabilities::default(),
                    Implementation::new("skel", "1"),
                ),
                Some(limit),
                Box::new(move |_, _| {
                    count.fetch_add(1, Ordering::SeqCst);
                    async { anyhow::bail!("nobody is asked") }.boxed()
                }),
            )
            .await
            .map(|server| server.protocol_version);
        let server = Self {
            client,
            folder,
            asked,
        };
        Ok((server, version))
    }

    async fn call(&self, tool: &str, args: Value, limit: Duration) -> Result<CallToolResult> {
        // What Core would tell the server of the session.
        let session = |_: &_| Ok(Some(json!({"threadId": "secret", "callId": "call_0"})));
        self.client
            .call_tool(tool.to_string(), Some(args), session, Some(limit))
            .await
    }

    fn events(&self, kind: &str) -> Result<Vec<Value>> {
        let log = std::fs::read_to_string(self.folder.path().join("log"))?;
        let mut events: Vec<Value> = log
            .lines()
            .map(serde_json::from_str)
            .collect::<serde_json::Result<_>>()?;
        events.retain(|event| event["event"] == kind);
        Ok(events)
    }

    /// The messages that came to it, from the first process to the last.
    fn messages(&self) -> Result<Vec<Value>> {
        let events = self.events("message")?.into_iter();
        Ok(events.map(|mut event| event["message"].take()).collect())
    }

    fn methods(&self) -> Result<Vec<String>> {
        let messages = self.messages()?.into_iter();
        Ok(messages
            .map(|message| message["method"].as_str().unwrap_or("a response").into())
            .collect())
    }

    fn calls(&self) -> Result<usize> {
        let methods = self.methods()?.into_iter();
        Ok(methods.filter(|method| method == "tools/call").count())
    }
}

fn text(result: &CallToolResult) -> &str {
    let content = result.content.first().and_then(|content| content.as_text());
    content.map_or("", |content| &content.text)
}

#[tokio::test]
async fn each_request_says_all_that_the_newest_protocol_wants_and_nothing_of_the_session()
-> Result<()> {
    for words in [&[][..], &["new"]] {
        let (server, version) = Server::start(words, LONG).await?;
        assert_eq!(version?, ProtocolVersion::V_2026_07_28);
        let first = server
            .client
            .list_tools(/*params*/ None, Some(LONG))
            .await?;
        assert_eq!(first.next_cursor.as_deref(), Some(""));
        let page = PaginatedRequestParams::default().with_cursor(first.next_cursor);
        let second = server.client.list_tools(Some(page), Some(LONG)).await?;
        assert_eq!(second.next_cursor, None);
        let result = server.call("echo", json!({"text": "hi"}), LONG).await?;
        assert_eq!(text(&result), "hi");

        let methods = ["server/discover", "tools/list", "tools/list", "tools/call"];
        assert_eq!(server.methods()?, methods);
        for message in server.messages()? {
            let meta = message["params"]["_meta"].as_object().context("no _meta")?;
            let mut names: BTreeSet<&str> = meta.keys().map(String::as_str).collect();
            names.remove("progressToken");
            let wanted = ["clientCapabilities", "clientInfo", "protocolVersion"];
            let wanted = wanted.map(|name| format!("io.modelcontextprotocol/{name}"));
            assert_eq!(
                names,
                wanted.iter().map(String::as_str).collect(),
                "{words:?}"
            );
            assert_eq!(meta[&wanted[0]], json!({}));
            assert_eq!(meta[&wanted[1]], json!({"name": "skel", "version": "1"}));
            assert_eq!(meta[&wanted[2]], "2026-07-28");
        }
        server.client.shutdown().await;
    }
    Ok(())
}

#[tokio::test]
async fn an_older_server_still_works() -> Result<()> {
    // One answers that it knows no `server/discover`. The other never answers, so it is started
    // again and is sent `initialize` first.
    for (word, limit, version, starts) in [
        ("old", LONG, ProtocolVersion::V_2025_06_18, 1),
        (
            "hangs",
            Duration::from_secs(4),
            ProtocolVersion::V_2025_11_25,
            2,
        ),
    ] {
        let (server, settled) = Server::start(&[word], limit).await?;
        assert_eq!(settled?, version, "{word}");
        let result = server.call("echo", json!({"text": "hi"}), LONG).await?;
        assert_eq!(text(&result), "hi");

        assert_eq!(server.events("start")?.len(), starts, "{word}");
        assert_eq!(
            server.methods()?,
            [
                "server/discover",
                "initialize",
                "notifications/initialized",
                "tools/call"
            ],
            "{word}"
        );
        let messages = server.messages()?;
        assert_eq!(messages[1]["params"]["protocolVersion"], "2025-11-25");
        assert_eq!(messages[1]["params"]["capabilities"], json!({}));
        assert!(!messages[3].to_string().contains("secret"), "{word}");
        server.client.shutdown().await;
    }
    Ok(())
}

#[tokio::test]
async fn what_a_server_wants_first_is_refused_and_the_call_is_not_repeated() -> Result<()> {
    let (server, version) = Server::start(&["new"], LONG).await?;
    version?;
    for (calls, (tool, wants)) in [
        (
            "asks",
            "an answer from the user to \"Delete everything?\" and the folders of the workspace \
             and an answer from a model",
        ),
        ("again", "the call to be sent again"),
    ]
    .into_iter()
    .enumerate()
    {
        let result = server.call(tool, json!({}), LONG).await?;
        assert_eq!(result.is_error, Some(true), "{tool}");
        assert_eq!(
            text(&result),
            format!(
                "The server did not finish this call. It wants {wants}. Skel gives a server no \
                 input and does not send a call again. What this one did so far is not known."
            )
        );
        assert_eq!(server.calls()?, calls + 1, "{tool}");
    }
    // A task belongs to an extension that no request named, and is no result at all.
    let later = server.call("later", json!({}), LONG).await.unwrap_err();
    assert_eq!(later.to_string(), "Unexpected response type");
    let needs = server.call("needs", json!({}), LONG).await.unwrap_err();
    assert!(needs.to_string().contains("-32021"), "{needs}");

    assert_eq!(server.calls()?, 4);
    assert!(!server.messages()?.iter().any(|message| {
        let params = &message["params"];
        params["requestState"] != Value::Null || params["inputResponses"] != Value::Null
    }));
    assert_eq!(server.asked.load(Ordering::SeqCst), 0);
    server.client.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_server_that_lies_about_its_protocol_gains_nothing() -> Result<()> {
    // It says that it speaks the newest one and asks like an older one. Nothing is answered.
    let (server, version) = Server::start(&["lies"], LONG).await?;
    assert_eq!(version?, ProtocolVersion::V_2026_07_28);
    let result = server.call("echo", json!({"text": "hi"}), LONG).await?;
    assert_eq!(text(&result), "hi");
    // It has read all that was written before this second call.
    server.call("echo", json!({"text": "hi"}), LONG).await?;
    assert_eq!(
        server.methods()?,
        ["server/discover", "tools/call", "tools/call"]
    );
    assert_eq!(server.asked.load(Ordering::SeqCst), 0);
    server.client.shutdown().await;

    // An old one that names the newest protocol where only an older one can be.
    let (server, version) = Server::start(&["claims"], LONG).await?;
    let error = format!("{:#}", version.unwrap_err());
    assert!(error.contains("2026-07-28"), "{error}");
    server.client.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn an_older_server_that_asks_is_refused() -> Result<()> {
    let (server, version) = Server::start(&["old"], LONG).await?;
    version?;
    let result = server.call("asks", json!({}), LONG).await?;
    let answers: Value = serde_json::from_str(text(&result))?;
    for method in ["elicitation/create", "sampling/createMessage", "roots/list"] {
        assert_eq!(answers[method]["code"], -32601, "{answers}");
    }
    assert_eq!(server.calls()?, 1);
    assert_eq!(server.asked.load(Ordering::SeqCst), 0);
    server.client.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_silent_server_is_given_up() -> Result<()> {
    let limit = Duration::from_secs(1);
    let begun = Instant::now();
    let (server, version) = Server::start(&["silent"], limit).await?;
    assert!(version.is_err());
    // The one that was asked first, and a fresh one that was sent `initialize`.
    assert_eq!(server.methods()?, ["server/discover", "initialize"]);
    assert!(begun.elapsed() < limit * 6, "{:?}", begun.elapsed());
    let _ = server.client.shutdown_before_retry().await;
    for start in server.events("start")? {
        let pid = start["pid"].as_i64().context("pid")? as libc::pid_t;
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "{pid} still runs");
    }
    Ok(())
}

#[tokio::test]
async fn a_call_that_takes_too_long_is_cancelled_and_not_repeated() -> Result<()> {
    let (server, version) = Server::start(&["new"], LONG).await?;
    version?;
    let path = server.folder.path().join("waited");
    let args = json!({"path": path, "seconds": 1});
    let error = server.call("wait", args, Duration::from_millis(300)).await;
    assert!(error.is_err());
    // The server reads on once it is done with the call, and this call may overtake the notice.
    server.call("echo", json!({"text": "hi"}), LONG).await?;
    while !server
        .methods()?
        .contains(&"notifications/cancelled".into())
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let messages = server.messages()?;
    let first = |method| messages.iter().find(|message| message["method"] == method);
    let call = first("tools/call").context("no call")?;
    let cancelled = first("notifications/cancelled").context("no notice")?;
    assert_eq!(cancelled["params"]["requestId"], call["id"]);
    assert_eq!(server.calls()?, 2);
    server.client.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_server_may_end_by_itself_before_it_is_stopped() -> Result<()> {
    for (words, ends, limit) in [
        (&["new"][..], 1, Duration::from_millis(500)),
        // It has ended its work, and stays all the same, also when it is asked to go.
        (&["new", "stay"], 1, Duration::from_secs(4)),
    ] {
        let (server, version) = Server::start(words, LONG).await?;
        version?;
        let begun = Instant::now();
        server.client.shutdown().await;
        assert!(begun.elapsed() < limit, "{words:?}: {:?}", begun.elapsed());
        assert_eq!(server.events("end")?.len(), ends, "{words:?}");
        let pid = server.events("start")?[0]["pid"].as_i64().context("pid")?;
        // On macOS nobody waited for it by now, and until then its number is there.
        let end = Instant::now() + LONG;
        while unsafe { libc::kill(pid as libc::pid_t, 0) } != -1 {
            assert!(Instant::now() < end, "{words:?}: {pid} still runs");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    Ok(())
}
