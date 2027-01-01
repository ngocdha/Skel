//! When a command has ended, a refusal that is on its way is waited for, and nothing else is.

use crate::BlockedRequest;
use crate::NetworkDecision;
use crate::NetworkPolicyRequest;
use crate::NetworkProxy;
use crate::NetworkProxyConfig;
use crate::NetworkProxyHandle;
use crate::state::network_proxy_state_for_policy;
use anyhow::Result;
use pretty_assertions::assert_eq;
use std::collections::HashMap;
use std::future::Future;
use std::future::poll_fn;
use std::io::Write;
use std::net::TcpStream;
use std::pin::Pin;
use std::pin::pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::task::Poll;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::sync::Semaphore;
use tokio::time::timeout;

const PATIENCE: Duration = Duration::from_secs(5);

/// Who was refused which host, in this order.
type Refused = Arc<Mutex<Vec<(Option<String>, String)>>>;

struct Proxy {
    proxy: NetworkProxy,
    refused: Refused,
    /// Each permit lets one decision be made.
    decisions: Arc<Semaphore>,
    _handle: NetworkProxyHandle,
}

impl Proxy {
    /// A proxy that refuses every host once it may decide.
    async fn start() -> Result<Self> {
        let refused = Refused::default();
        let decisions = Arc::new(Semaphore::new(0));
        let (noted, permits) = (Arc::clone(&refused), Arc::clone(&decisions));
        let proxy = NetworkProxy::builder()
            .state(Arc::new(network_proxy_state_for_policy(
                NetworkProxyConfig::default(),
            )))
            .policy_decider(move |_: NetworkPolicyRequest| {
                let permits = Arc::clone(&permits);
                async move {
                    permits.acquire().await.unwrap().forget();
                    NetworkDecision::deny("not_allowed")
                }
            })
            .blocked_request_observer(move |blocked: BlockedRequest| {
                let noted = Arc::clone(&noted);
                async move {
                    let own = (blocked.execution_id, blocked.host);
                    noted.lock().unwrap().push(own);
                }
            })
            .build()
            .await?;
        let _handle = proxy.run().await?;
        Ok(Self {
            proxy,
            refused,
            decisions,
            _handle,
        })
    }

    /// The proxy as the command `name` has it, and the address that the command is given.
    fn command(&self, name: &str) -> Result<(NetworkProxy, String)> {
        let own = self
            .proxy
            .for_execution("local", name, format!("token-{name}"), None, None)?;
        let env = own
            .prepare_for_optional_environment(HashMap::new(), Some("local"))?
            .env;
        let address = env["HTTP_PROXY"].trim_start_matches("http://").to_owned();
        Ok((own, address))
    }

    fn refused(&self) -> Vec<(Option<String>, String)> {
        std::mem::take(&mut self.refused.lock().unwrap())
    }
}

/// Asks for `host` as the sandbox does for the command `name`, or as a program that says no name. Nothing
/// of this lets another task run.
fn ask(address: &str, name: Option<&str>, host: &str) -> TcpStream {
    let mut stream = TcpStream::connect(address).unwrap();
    if let Some(name) = name {
        crate::write_attribution_frame(&mut stream, &format!("token-{name}")).unwrap();
    }
    write!(
        stream,
        "CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n"
    )
    .unwrap();
    stream
}

/// Keeps the connection until the proxy answers, as a program does that waits for it.
async fn close_when_answered(stream: TcpStream) -> Result<()> {
    stream.set_nonblocking(true)?;
    tokio::net::TcpStream::from_std(stream)?.read_u8().await?;
    Ok(())
}

async fn is_ready(mut future: Pin<&mut impl Future>) -> bool {
    poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx).is_ready())).await
}

#[tokio::test]
async fn a_command_that_asked_for_nothing_is_not_waited_for() -> Result<()> {
    let proxy = Proxy::start().await?;
    // Right after the start, and once the listeners run.
    for name in ["first", "second"] {
        let (own, _) = proxy.command(name)?;
        assert!(is_ready(pin!(own.wait_for_open_connections())).await);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

/// The test runs on one thread, so the proxy can take nothing before the test waits.
#[tokio::test]
async fn a_request_that_only_the_kernel_has_is_waited_for() -> Result<()> {
    let proxy = Proxy::start().await?;
    proxy.decisions.add_permits(100);
    for (round, name) in [Some("own"), None].into_iter().cycle().take(20).enumerate() {
        let (own, address) = proxy.command("own")?;
        let host = format!("host-{round}.example");
        // In the first round the listeners do not run yet.
        let stream = ask(&address, name, &host);
        let mut waits = pin!(own.wait_for_open_connections());
        assert!(!is_ready(waits.as_mut()).await, "round {round}");
        assert_eq!(proxy.refused(), []);
        let (waited, closed) = tokio::join!(timeout(PATIENCE, waits), close_when_answered(stream));
        waited?;
        closed?;
        let owner = name.map(str::to_owned);
        assert_eq!(proxy.refused(), [(owner, host)], "round {round}");
    }
    Ok(())
}

/// Here the proxy takes them while the test looks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_refusal_comes_after_the_wait() -> Result<()> {
    let proxy = Proxy::start().await?;
    proxy.decisions.add_permits(1_000);
    for round in 0..500 {
        let (own, address) = proxy.command("own")?;
        let host = format!("host-{round}.example");
        let refusal = (Some("own".to_owned()), host.clone());
        let stream = ask(&address, Some("own"), &host);
        if round % 2 == 0 {
            let closed = tokio::spawn(close_when_answered(stream));
            timeout(PATIENCE, own.wait_for_open_connections()).await?;
            assert_eq!(proxy.refused(), [refusal]);
            closed.await??;
        } else {
            // The proxy may drop a request whose sender is gone. Then nobody is refused anything. One
            // that it refuses later would be found in the next round.
            drop(stream);
            timeout(PATIENCE, own.wait_for_open_connections()).await?;
            assert!(proxy.refused().iter().all(|own| *own == refusal));
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_request_is_waited_for_until_it_is_decided() -> Result<()> {
    let proxy = Proxy::start().await?;
    for name in [Some("own"), None] {
        let (own, address) = proxy.command("own")?;
        let stream = ask(&address, name, "slow.example");
        let mut waits = pin!(own.wait_for_open_connections());
        assert!(
            timeout(Duration::from_millis(50), waits.as_mut())
                .await
                .is_err()
        );
        assert_eq!(proxy.refused(), []);
        proxy.decisions.add_permits(1);
        // It can ask for more until it closes the connection.
        while proxy.refused.lock().unwrap().is_empty() {
            assert!(!is_ready(waits.as_mut()).await);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        drop(stream);
        timeout(PATIENCE, waits).await?;
        assert_eq!(
            proxy.refused(),
            [(name.map(str::to_owned), "slow.example".to_owned())]
        );
    }
    Ok(())
}

/// A server that runs in the background can keep a connection for hours.
#[tokio::test]
async fn what_another_command_has_open_is_not_waited_for() -> Result<()> {
    let proxy = Proxy::start().await?;
    let (own, _) = proxy.command("own")?;
    let (other, address) = proxy.command("other")?;
    let stream = ask(&address, Some("other"), "slow.example");
    // Only until it is known whose it is.
    timeout(PATIENCE, own.wait_for_open_connections()).await?;
    assert!(!is_ready(pin!(other.wait_for_open_connections())).await);
    drop(stream);
    timeout(PATIENCE, other.wait_for_open_connections()).await?;

    // One that names no command can be of any.
    let stream = ask(&address, None, "slow.example");
    for own in [&own, &other] {
        let waited = timeout(Duration::from_millis(50), own.wait_for_open_connections());
        assert!(waited.await.is_err());
    }
    drop(stream);
    timeout(PATIENCE, own.wait_for_open_connections()).await?;
    Ok(())
}
