#![cfg(test)]

//! A lent login on its way from a command, through the proxy's own listener, to a server over TLS.

use super::*;
use crate::Login;
use crate::NetworkProxy;
use pretty_assertions::assert_eq;
use rama_core::ServiceInput;
use rama_tls_rustls::dep::pki_types::CertificateDer;
use rama_tls_rustls::dep::pki_types::ServerName;
use rama_tls_rustls::dep::tokio_rustls::TlsConnector;
use tokio::net::TcpStream;

const REAL: &str = "gho_abcdefghijklmnopqrstuvwxyz0123456789";

/// A server that answers each request with the authorization that it came with.
async fn echoes(listener: TcpListener, acceptor: TlsAcceptor) {
    while let Ok((socket, _)) = listener.accept().await {
        let acceptor = acceptor.clone();
        tokio::spawn(async move {
            let service = service_fn(|request: Request| {
                let own = request.headers().get("authorization");
                let own = own.map_or("none", |own| own.to_str().unwrap()).to_owned();
                let response = Response::builder()
                    .header("content-length", own.len())
                    .header("connection", "close")
                    .body(Body::from(own))
                    .unwrap();
                std::future::ready(Ok::<_, std::convert::Infallible>(response))
            });
            let Ok(stream) = acceptor.accept(socket).await else {
                return;
            };
            let _ = HttpServer::http1()
                .service(service)
                .serve(ServiceInput::new(stream))
                .await;
        });
    }
}

#[tokio::test]
async fn the_proxy_sends_the_real_token_to_its_own_server_and_to_no_other() -> Result<()> {
    let dir = tempdir()?;
    let (its_own, its_acceptor, mut origin_roots) = tls_listener(b"http/1.1").await;
    let (other, other_acceptor, other_roots) = tls_listener(b"http/1.1").await;
    origin_roots.extend(other_roots.roots);
    let its_port = its_own.local_addr()?.port();
    let other_port = other.local_addr()?.port();
    tokio::spawn(echoes(its_own, its_acceptor));
    tokio::spawn(echoes(other, other_acceptor));

    let ca = ManagedMitmCa::for_test(dir.path())?;
    let mut config = NetworkProxyConfig {
        enabled: true,
        allow_local_binding: Some(true),
        allow_upstream_proxy: false,
        ..Default::default()
    };
    config.set_allowed_domains(vec!["localhost".to_owned()]);
    let login = Login::at(REAL, vec![("localhost".to_owned(), its_port)])?;
    config.set_login(Some(login));
    let upstream_roots = origin_roots.clone();
    let proxy = crate::certs::TEST_MITM_CA
        .scope(Arc::clone(&ca), async move {
            let mut compiled =
                crate::ConfigState::new(config, Default::default(), crate::Platform::native())?;
            Arc::get_mut(compiled.mitm.as_mut().expect("a login needs it"))
                .expect("new")
                .upstream_tls_root_store = Arc::new(upstream_roots);
            let state = Arc::new(network_proxy_state_for_policy(NetworkProxyConfig::default()));
            state.replace_config_state(compiled).await?;
            NetworkProxy::builder()
                .state(state)
                .managed_proxy_routing(crate::ManagedProxyRouting::DedicatedListeners)
                .build()
                .await
        })
        .await?;
    let mut env = HashMap::new();
    proxy.apply_to_env(&mut env)?;
    let lent = crate::lent_token(&env).expect("lent").to_owned();
    assert!(!env.values().any(|own| own.contains(REAL)));
    let addr = proxy.local_runtime().unwrap().http_addr();
    let handle = proxy.run().await?;

    origin_roots.add(CertificateDer::from_pem_file(ca.certificate_path())?)?;
    let client = TlsConnector::from(Arc::new(
        rustls::ClientConfig::builder()
            .with_root_certificates(origin_roots)
            .with_no_client_auth(),
    ));
    let sent = async |port: u16, authorization: String| -> Result<String> {
        let mut stream = TcpStream::connect(addr).await?;
        let connect =
            format!("CONNECT localhost:{port} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n");
        stream.write_all(connect.as_bytes()).await?;
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await?);
        }
        assert!(head.starts_with(b"HTTP/1.1 200"));
        let mut stream = client
            .connect(ServerName::try_from("localhost")?, stream)
            .await?;
        let request = format!(
            "GET / HTTP/1.1\r\nHost: localhost:{port}\r\n{authorization}Connection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await?;
        let mut said = Vec::new();
        // The other end can close without saying so.
        let _ = stream.read_to_end(&mut said).await;
        let said = String::from_utf8(said)?;
        Ok(said.split_once("\r\n\r\n").expect("an answer").1.to_owned())
    };
    let header = |own: &str| format!("Authorization: token {own}\r\n");
    timeout(FORWARD_TIMEOUT, async {
        assert_eq!(
            sent(its_port, header(&lent)).await?,
            format!("token {REAL}")
        );
        assert_eq!(
            sent(its_port, header("gho_another")).await?,
            "token gho_another"
        );
        assert_eq!(sent(its_port, String::new()).await?, "none");
        assert_eq!(
            sent(other_port, header(&lent)).await?,
            format!("token {lent}")
        );
        anyhow::Ok(())
    })
    .await??;
    handle.shutdown().await
}
