//! Single-port 1-byte `0x16` dual-mode Ephemeral-TLS HTTP/2 (`h2`) + plaintext HTTP/1.1 acceptor.
//!
//! Loopback clients (Electron Renderer over Chromium) connect with TLS (`0x16` ClientHello)
//! and negotiate ALPN `h2` (HTTP/2 multiplexing) or `http/1.1` (`wss://` upgrades) pinned to
//! the in-memory SHA-256 certificate fingerprint. Plaintext clients (mobile iOS/Android apps,
//! headless WebUI, `dimo` CLI, reverse proxies, or enterprise SSL-MITM fallback) connect on
//! the exact same port without TLS and are routed directly to the same Axum `Router`.

use std::{
    future::Future,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{Router, body::Body};
use hyper::{Request, body::Incoming, service::service_fn};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder as AutoConnBuilder,
};
use rcgen::{
    CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, SanType,
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Notify, watch},
};
use tokio_rustls::TlsAcceptor;
use tower::Service;

/// First byte of a TLS Handshake record (ContentType::Handshake = 22 = 0x16).
pub const TLS_HANDSHAKE_RECORD_BYTE: u8 = 0x16;

const PEEK_TIMEOUT: Duration = Duration::from_secs(5);
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const GRACEFUL_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);
const HTTP2_MAX_CONCURRENT_STREAMS: u32 = 256;

/// Ephemeral in-memory self-signed ECDSA P-256 TLS identity for `127.0.0.1` / `::1` / `localhost`.
///
/// The private key and certificate exist strictly in process memory and are never written to disk.
#[derive(Clone)]
pub struct EphemeralTlsIdentity {
    cert_der: CertificateDer<'static>,
    fingerprint: String,
    acceptor: TlsAcceptor,
}

impl std::fmt::Debug for EphemeralTlsIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EphemeralTlsIdentity")
            .field("fingerprint", &self.fingerprint)
            .finish()
    }
}

impl EphemeralTlsIdentity {
    /// Generates a fresh in-memory ECDSA P-256 certificate valid for `localhost`, `127.0.0.1`, and `::1`,
    /// advertising ALPN `["h2", "http/1.1"]`.
    pub fn generate() -> std::io::Result<Self> {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

        let key_pair = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(|error| {
            std::io::Error::other(format!(
                "failed to generate ephemeral ECDSA P-256 key: {error}"
            ))
        })?;

        let mut params = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, "Dimo Loopback Ephemeral");
        params.distinguished_name = dn;
        params.is_ca = IsCa::NoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.subject_alt_names = vec![
            SanType::DnsName(
                "localhost"
                    .try_into()
                    .map_err(|error| std::io::Error::other(format!("invalid SAN dns: {error}")))?,
            ),
            SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)),
            SanType::IpAddress(IpAddr::V6(Ipv6Addr::LOCALHOST)),
        ];

        let cert = params.self_signed(&key_pair).map_err(|error| {
            std::io::Error::other(format!("failed to self-sign ephemeral TLS cert: {error}"))
        })?;

        let cert_der = cert.der().clone();
        let fingerprint = format_sha256_fingerprint(cert_der.as_ref());
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_pair.serialize_der()));

        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut server_config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| {
                std::io::Error::other(format!(
                    "failed to configure TLS protocol versions: {error}"
                ))
            })?
            .with_no_client_auth()
            .with_single_cert(vec![cert_der.clone()], key_der)
            .map_err(|error| {
                std::io::Error::other(format!("failed to build rustls ServerConfig: {error}"))
            })?;
        server_config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];

        Ok(Self {
            cert_der,
            fingerprint,
            acceptor: TlsAcceptor::from(Arc::new(server_config)),
        })
    }

    /// Canonical SHA-256 fingerprint of the DER leaf certificate (`"sha256:<64-lowercase-hex>"`).
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// DER-encoded leaf certificate bytes (in-memory only).
    pub fn cert_der(&self) -> &[u8] {
        self.cert_der.as_ref()
    }

    /// Cloneable `tokio_rustls::TlsAcceptor` configured with ALPN `["h2", "http/1.1"]`.
    pub fn acceptor(&self) -> TlsAcceptor {
        self.acceptor.clone()
    }
}

/// Formats the canonical SHA-256 fingerprint (`"sha256:<64-lowercase-hex>"`) of a DER certificate.
pub fn format_sha256_fingerprint(cert_der: &[u8]) -> String {
    let digest = Sha256::digest(cert_der);
    let mut hex = String::with_capacity("sha256:".len() + digest.len() * 2);
    hex.push_str("sha256:");
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

struct ActiveConnGuard {
    active: Arc<AtomicUsize>,
    drained: Arc<Notify>,
}

impl ActiveConnGuard {
    fn enter(active: Arc<AtomicUsize>, drained: Arc<Notify>) -> Self {
        active.fetch_add(1, Ordering::AcqRel);
        Self { active, drained }
    }
}

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        if self.active.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.drained.notify_waiters();
        }
    }
}

/// Serves an Axum `Router` on `listener` in single-port dual mode:
/// - Connections whose first byte is `0x16` (TLS ClientHello) perform a `tokio-rustls`
///   handshake advertising ALPN `["h2", "http/1.1"]` and are served with HTTP/2 multiplexing
///   and `wss://` upgrade support.
/// - All other connections are served directly as plaintext HTTP/1.1 + `ws://` (or h2c)
///   using the exact same `Router`.
pub async fn serve_dual_mode(
    listener: TcpListener,
    router: Router,
    tls_acceptor: TlsAcceptor,
    shutdown: impl Future<Output = ()> + Send,
) -> std::io::Result<()> {
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let active_conns = Arc::new(AtomicUsize::new(0));
    let drained_notify = Arc::new(Notify::new());

    let mut shutdown_fut = pin!(shutdown);

    loop {
        tokio::select! {
            biased;
            _ = &mut shutdown_fut => {
                break;
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _peer_addr)) => {
                        let _ = stream.set_nodelay(true);
                        let router = router.clone();
                        let tls_acceptor = tls_acceptor.clone();
                        let shutdown_rx = shutdown_rx.clone();
                        let guard = ActiveConnGuard::enter(
                            Arc::clone(&active_conns),
                            Arc::clone(&drained_notify),
                        );
                        tokio::spawn(async move {
                            let _guard = guard;
                            handle_connection(stream, router, tls_acceptor, shutdown_rx).await;
                        });
                    }
                    Err(error) => {
                        if is_transient_accept_error(&error) {
                            tracing::debug!(%error, "transient accept error on dual-mode listener");
                            tokio::time::sleep(Duration::from_millis(10)).await;
                            continue;
                        }
                        tracing::warn!(%error, "dual-mode listener accept failed");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        }
    }

    let _ = shutdown_tx.send(true);

    if active_conns.load(Ordering::Acquire) > 0 {
        let _ = tokio::time::timeout(GRACEFUL_DRAIN_TIMEOUT, async {
            while active_conns.load(Ordering::Acquire) > 0 {
                let notified = drained_notify.notified();
                if active_conns.load(Ordering::Acquire) == 0 {
                    break;
                }
                notified.await;
            }
        })
        .await;
    }

    Ok(())
}

fn is_transient_accept_error(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::Interrupted
    )
}

fn build_auto_conn_builder() -> AutoConnBuilder<TokioExecutor> {
    let mut builder = AutoConnBuilder::new(TokioExecutor::new());
    builder
        .http1()
        .keep_alive(true)
        .http2()
        .max_concurrent_streams(HTTP2_MAX_CONCURRENT_STREAMS)
        .adaptive_window(true);
    builder
}

async fn handle_connection(
    stream: TcpStream,
    router: Router,
    tls_acceptor: TlsAcceptor,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut first_byte = [0u8; 1];
    let peeked = tokio::select! {
        biased;
        _ = wait_for_shutdown(&mut shutdown_rx) => return,
        res = tokio::time::timeout(PEEK_TIMEOUT, stream.peek(&mut first_byte)) => res,
    };

    let bytes_read = match peeked {
        Ok(Ok(n)) => n,
        Ok(Err(error)) => {
            tracing::trace!(%error, "dual-mode peek failed");
            return;
        }
        Err(_) => {
            tracing::trace!("dual-mode peek timed out");
            return;
        }
    };
    if bytes_read == 0 {
        return;
    }

    let hyper_service = service_fn(move |request: Request<Incoming>| {
        let mut router = router.clone();
        async move { router.call(request.map(Body::new)).await }
    });

    if first_byte[0] == TLS_HANDSHAKE_RECORD_BYTE {
        let accepted = tokio::select! {
            biased;
            _ = wait_for_shutdown(&mut shutdown_rx) => return,
            res = tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, tls_acceptor.accept(stream)) => res,
        };
        let tls_stream = match accepted {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => {
                tracing::debug!(%error, "ephemeral TLS handshake failed");
                return;
            }
            Err(_) => {
                tracing::debug!("ephemeral TLS handshake timed out");
                return;
            }
        };
        let io = TokioIo::new(tls_stream);
        let builder = build_auto_conn_builder();
        let conn = builder.serve_connection_with_upgrades(io, hyper_service);
        serve_with_graceful_shutdown(conn, shutdown_rx).await;
    } else {
        let io = TokioIo::new(stream);
        let builder = build_auto_conn_builder();
        let conn = builder.serve_connection_with_upgrades(io, hyper_service);
        serve_with_graceful_shutdown(conn, shutdown_rx).await;
    }
}

async fn wait_for_shutdown(shutdown_rx: &mut watch::Receiver<bool>) {
    if *shutdown_rx.borrow() {
        return;
    }
    while shutdown_rx.changed().await.is_ok() {
        if *shutdown_rx.borrow() {
            return;
        }
    }
}

async fn serve_with_graceful_shutdown<I, S>(
    conn: hyper_util::server::conn::auto::UpgradeableConnection<'_, I, S, TokioExecutor>,
    mut shutdown_rx: watch::Receiver<bool>,
) where
    I: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
    S: hyper::service::Service<
            Request<Incoming>,
            Response = axum::response::Response,
            Error = std::convert::Infallible,
        > + Clone
        + Send
        + 'static,
    S::Future: Send + 'static,
{
    let mut conn = pin!(conn);
    tokio::select! {
        result = conn.as_mut() => {
            if let Err(error) = result {
                tracing::trace!(%error, "dual-mode connection closed");
            }
        }
        _ = wait_for_shutdown(&mut shutdown_rx) => {
            conn.as_mut().graceful_shutdown();
            let _ = tokio::time::timeout(GRACEFUL_DRAIN_TIMEOUT, conn).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{
        Router,
        body::{Body, Bytes},
        extract::ws::{Message, WebSocketUpgrade},
        routing::get,
    };
    use futures::{SinkExt, StreamExt};
    use http_body_util::{BodyExt, Empty};
    use hyper::Request;
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use rustls::{
        ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    };
    use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
    use tokio::{
        net::{TcpListener, TcpStream},
        sync::oneshot,
    };
    use tokio_rustls::TlsConnector;

    use super::{EphemeralTlsIdentity, format_sha256_fingerprint, serve_dual_mode};

    #[derive(Debug)]
    struct PinnedFingerprintVerifier {
        expected_fingerprint: String,
    }

    impl ServerCertVerifier for PinnedFingerprintVerifier {
        fn verify_server_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _server_name: &ServerName<'_>,
            _ocsp_response: &[u8],
            _now: UnixTime,
        ) -> Result<ServerCertVerified, TlsError> {
            let actual = format_sha256_fingerprint(end_entity.as_ref());
            if actual == self.expected_fingerprint {
                Ok(ServerCertVerified::assertion())
            } else {
                Err(TlsError::General(format!(
                    "certificate pin mismatch: expected {}, got {actual}",
                    self.expected_fingerprint
                )))
            }
        }

        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, TlsError> {
            rustls::crypto::verify_tls12_signature(
                message,
                cert,
                dss,
                &rustls::crypto::aws_lc_rs::default_provider().signature_verification_algorithms,
            )
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, TlsError> {
            rustls::crypto::verify_tls13_signature(
                message,
                cert,
                dss,
                &rustls::crypto::aws_lc_rs::default_provider().signature_verification_algorithms,
            )
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            rustls::crypto::aws_lc_rs::default_provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    fn build_pinned_tls_connector(expected_fingerprint: &str, alpn: Vec<Vec<u8>>) -> TlsConnector {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedFingerprintVerifier {
                expected_fingerprint: expected_fingerprint.to_string(),
            }))
            .with_no_client_auth();
        config.alpn_protocols = alpn;
        TlsConnector::from(Arc::new(config))
    }

    #[test]
    fn ephemeral_identity_generates_distinct_in_memory_certs_with_sha256_fingerprints() {
        let first = EphemeralTlsIdentity::generate().expect("generate first");
        let second = EphemeralTlsIdentity::generate().expect("generate second");

        assert!(first.fingerprint().starts_with("sha256:"));
        assert_eq!(first.fingerprint().len(), "sha256:".len() + 64);
        assert_eq!(
            first.fingerprint(),
            format_sha256_fingerprint(first.cert_der())
        );
        assert_ne!(
            first.fingerprint(),
            second.fingerprint(),
            "each process/incarnation must generate a fresh ephemeral certificate"
        );
    }

    #[tokio::test]
    async fn single_port_dual_mode_serves_32_concurrent_h2_streams_streaming_body_http1_and_ws() {
        let identity = EphemeralTlsIdentity::generate().expect("ephemeral tls");
        let fingerprint = identity.fingerprint().to_string();

        let app = Router::new()
            .route(
                "/echo/{id}",
                get(
                    |axum::extract::Path(id): axum::extract::Path<usize>| async move {
                        format!("h2-ok-{id}")
                    },
                ),
            )
            .route(
                "/stream",
                get(|| async {
                    let chunks = (0..16).map(|idx| {
                        Ok::<_, std::convert::Infallible>(Bytes::from(vec![
                            b'A' + (idx % 26) as u8;
                            16 * 1024
                        ]))
                    });
                    Body::from_stream(futures::stream::iter(chunks))
                }),
            )
            .route(
                "/health",
                get(|| async { axum::Json(serde_json::json!({ "status": "ok" })) }),
            )
            .route(
                "/ws",
                get(|ws: WebSocketUpgrade| async move {
                    ws.on_upgrade(|mut socket| async move {
                        if let Some(Ok(Message::Text(text))) = socket.recv().await {
                            let _ = socket
                                .send(Message::Text(format!("echo:{text}").into()))
                                .await;
                        }
                    })
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let server_task = tokio::spawn(async move {
            serve_dual_mode(listener, app, identity.acceptor(), async move {
                let _ = shutdown_rx.await;
            })
            .await
        });

        // 1. Open ONE TLS connection advertising ALPN "h2" and verify negotiated protocol is h2.
        let h2_connector = build_pinned_tls_connector(&fingerprint, vec![b"h2".to_vec()]);
        let tcp = TcpStream::connect(addr).await.expect("connect tls");
        let server_name = ServerName::try_from("127.0.0.1").expect("ip server name");
        let tls_stream = h2_connector
            .connect(server_name, tcp)
            .await
            .expect("tls handshake");
        assert_eq!(
            tls_stream.get_ref().1.alpn_protocol(),
            Some(b"h2".as_slice()),
            "dual-mode TLS acceptor must negotiate HTTP/2 (h2)"
        );

        let (h2_sender, h2_conn) =
            hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls_stream))
                .await
                .expect("h2 handshake");
        let h2_driver = tokio::spawn(async move {
            let _ = h2_conn.await;
        });

        // 2. Concurrently execute 32 HTTP/2 requests + 1 large 256 KiB streaming body +
        //    1 plain HTTP/1.1 request + 1 ws:// upgrade + 1 wss:// upgrade on the SAME port!
        let h2_batch = async {
            let mut futs = Vec::with_capacity(32);
            for idx in 0..32 {
                let mut sender = h2_sender.clone();
                futs.push(async move {
                    let req = Request::builder()
                        .method("GET")
                        .uri(format!("https://127.0.0.1:{}/echo/{idx}", addr.port()))
                        .body(Empty::<Bytes>::new())
                        .expect("build h2 req");
                    let resp = sender.send_request(req).await.expect("send h2 req");
                    assert_eq!(resp.status(), hyper::StatusCode::OK);
                    assert_eq!(resp.version(), hyper::Version::HTTP_2);
                    let body = resp
                        .into_body()
                        .collect()
                        .await
                        .expect("collect")
                        .to_bytes();
                    assert_eq!(body.as_ref(), format!("h2-ok-{idx}").as_bytes());
                });
            }
            futures::future::join_all(futs).await;
        };

        let large_stream_fut = async {
            let mut sender = h2_sender.clone();
            let req = Request::builder()
                .method("GET")
                .uri(format!("https://127.0.0.1:{}/stream", addr.port()))
                .body(Empty::<Bytes>::new())
                .expect("build stream req");
            let resp = sender.send_request(req).await.expect("send stream req");
            assert_eq!(resp.status(), hyper::StatusCode::OK);
            assert_eq!(resp.version(), hyper::Version::HTTP_2);
            let collected = resp
                .into_body()
                .collect()
                .await
                .expect("stream body")
                .to_bytes();
            assert_eq!(collected.len(), 16 * 16 * 1024);
        };

        let plain_http1_fut = async {
            let tcp = TcpStream::connect(addr).await.expect("connect plain http1");
            let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
                .await
                .expect("http1 handshake");
            let driver = tokio::spawn(async move {
                let _ = conn.await;
            });
            let req = Request::builder()
                .method("GET")
                .uri("/health")
                .header("host", format!("127.0.0.1:{}", addr.port()))
                .body(Empty::<Bytes>::new())
                .expect("build http1 req");
            let resp = sender.send_request(req).await.expect("send http1 req");
            assert_eq!(resp.status(), hyper::StatusCode::OK);
            assert_eq!(resp.version(), hyper::Version::HTTP_11);
            let bytes = resp.into_body().collect().await.expect("body").to_bytes();
            let parsed: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
            assert_eq!(parsed["status"], "ok");
            driver.abort();
        };

        let plain_ws_fut = async {
            let (mut ws_stream, _) =
                tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/ws", addr.port()))
                    .await
                    .expect("connect ws://");
            ws_stream
                .send(tokio_tungstenite::tungstenite::Message::Text(
                    "plain-ws".into(),
                ))
                .await
                .expect("send ws");
            let reply = ws_stream.next().await.expect("ws msg").expect("ws ok");
            assert_eq!(reply.into_text().expect("text"), "echo:plain-ws");
        };

        let tls_ws_fut = async {
            let ws_tls = build_pinned_tls_connector(&fingerprint, vec![b"http/1.1".to_vec()]);
            let tcp = TcpStream::connect(addr).await.expect("connect wss tcp");
            let server_name = ServerName::try_from("localhost").expect("dns server name");
            let tls_stream = ws_tls
                .connect(server_name, tcp)
                .await
                .expect("wss tls handshake");
            assert_eq!(
                tls_stream.get_ref().1.alpn_protocol(),
                Some(b"http/1.1".as_slice())
            );
            let (mut ws_stream, _) = tokio_tungstenite::client_async(
                format!("wss://localhost:{}/ws", addr.port()),
                tls_stream,
            )
            .await
            .expect("wss upgrade");
            ws_stream
                .send(tokio_tungstenite::tungstenite::Message::Text(
                    "tls-wss".into(),
                ))
                .await
                .expect("send wss");
            let reply = ws_stream.next().await.expect("wss msg").expect("wss ok");
            assert_eq!(reply.into_text().expect("text"), "echo:tls-wss");
        };

        tokio::join!(
            h2_batch,
            large_stream_fut,
            plain_http1_fut,
            plain_ws_fut,
            tls_ws_fut
        );

        h2_driver.abort();
        let _ = shutdown_tx.send(());
        let serve_res = tokio::time::timeout(std::time::Duration::from_secs(5), server_task)
            .await
            .expect("shutdown timeout")
            .expect("join");
        assert!(serve_res.is_ok());
    }

    #[tokio::test]
    async fn pin_mismatch_rejects_tls_while_plaintext_http1_succeeds_on_same_port() {
        let identity = EphemeralTlsIdentity::generate().expect("ephemeral tls");
        let wrong_fingerprint = format!("sha256:{}", "0".repeat(64));
        assert_ne!(identity.fingerprint(), wrong_fingerprint);

        let app = Router::new().route(
            "/api/v1/health",
            get(|| async { axum::Json(serde_json::json!({ "status": "ok" })) }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let server_task = tokio::spawn(async move {
            serve_dual_mode(listener, app, identity.acceptor(), async move {
                let _ = shutdown_rx.await;
            })
            .await
        });

        // 1. Wrong pin (simulating WFP SSL-MITM cert substitution) fails TLS verification cleanly.
        let mismatched_connector =
            build_pinned_tls_connector(&wrong_fingerprint, vec![b"h2".to_vec()]);
        let tcp = TcpStream::connect(addr).await.expect("connect");
        let server_name = ServerName::try_from("127.0.0.1").expect("ip");
        let tls_result = mismatched_connector.connect(server_name, tcp).await;
        assert!(
            tls_result.is_err(),
            "mismatched TLS certificate pin must be rejected"
        );

        // 2. Fallback to plain HTTP/1.1 on the EXACT SAME port succeeds immediately with 0 errors.
        let plain_tcp = TcpStream::connect(addr).await.expect("connect fallback");
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(plain_tcp))
            .await
            .expect("http1 handshake");
        let driver = tokio::spawn(async move {
            let _ = conn.await;
        });
        let req = Request::builder()
            .method("GET")
            .uri("/api/v1/health")
            .header("host", format!("127.0.0.1:{}", addr.port()))
            .body(Empty::<Bytes>::new())
            .expect("req");
        let resp = sender.send_request(req).await.expect("fallback resp");
        assert_eq!(resp.status(), hyper::StatusCode::OK);
        let bytes = resp.into_body().collect().await.expect("body").to_bytes();
        let body: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(body["status"], "ok");

        driver.abort();
        let _ = shutdown_tx.send(());
        let serve_res = tokio::time::timeout(std::time::Duration::from_secs(5), server_task)
            .await
            .expect("shutdown timeout")
            .expect("join");
        assert!(serve_res.is_ok());
    }
}
