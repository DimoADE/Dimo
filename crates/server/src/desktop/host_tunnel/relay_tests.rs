use std::{collections::HashMap, sync::Arc, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::{Mutex, mpsc},
};

use super::{
    MUX_CHANNEL_CAPACITY, MUX_CHUNK_MAX_BYTES, MuxConnMap, RELAY, RELAY_REJECTION_PREFIX,
    RelayControlClientFrame, RelayControlServerFrame, RelayState, is_valid_relay_http_path,
    maintain_control_on_stream, perform_http_tunnel_upgrade, run_mux_local_bridge, start_relay,
    stop_relay,
};

#[tokio::test]
async fn http_tunnel_upgrade_consumes_exact_headers_and_rejects_308() {
    let (mut client, mut server) = tokio::io::duplex(4096);
    let server_task = tokio::spawn(async move {
        let mut req_buf = vec![0u8; 512];
        let n = server.read(&mut req_buf).await.expect("read req");
        let req_text = String::from_utf8_lossy(&req_buf[..n]);
        assert!(req_text.starts_with("GET /v1/tunnel HTTP/1.1\r\nHost: dimo-ai.com\r\n"));
        server
            .write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: upgrade\r\n\r\nOK host-1\n",
            )
            .await
            .expect("write 101");
    });

    perform_http_tunnel_upgrade(&mut client, "dimo-ai.com")
        .await
        .expect("101 upgrade succeeds");
    server_task.await.expect("server joined");

    let mut remaining = String::new();
    client
        .read_to_string(&mut remaining)
        .await
        .expect("read trailing payload");
    assert_eq!(remaining, "OK host-1\n");

    let (mut client_308, mut server_308) = tokio::io::duplex(4096);
    tokio::spawn(async move {
        let mut req_buf = vec![0u8; 512];
        let _ = server_308.read(&mut req_buf).await;
        let _ = server_308
            .write_all(
                b"HTTP/1.1 308 Permanent Redirect\r\nLocation: https://dimo-ai.com/v1/tunnel\r\n\r\n",
            )
            .await;
    });
    let err = perform_http_tunnel_upgrade(&mut client_308, "dimo-ai.com")
        .await
        .expect_err("308 must be rejected");
    assert_eq!(
        err,
        "relay upgrade rejected: HTTP/1.1 308 Permanent Redirect"
    );
}

#[test]
fn mux_control_frames_roundtrip_snake_case() {
    let open_json = r#"{"type":"mux_open","host_id":"h1","conn_id":"c1","raw_req_b64":"R0VU"}"#;
    let parsed: RelayControlServerFrame = serde_json::from_str(open_json).expect("mux_open");
    assert!(matches!(
        parsed,
        RelayControlServerFrame::MuxOpen {
            ref host_id,
            ref conn_id,
            ref raw_req_b64
        } if host_id == "h1" && conn_id == "c1" && raw_req_b64 == "R0VU"
    ));

    let data_frame = RelayControlClientFrame::MuxData {
        host_id: "h1".to_string(),
        conn_id: "c1".to_string(),
        data_b64: "aGVsbG8=".to_string(),
    };
    let encoded = serde_json::to_string(&data_frame).expect("serialize mux_data");
    assert_eq!(
        encoded,
        r#"{"type":"mux_data","host_id":"h1","conn_id":"c1","data_b64":"aGVsbG8="}"#
    );

    let close_frame = RelayControlClientFrame::MuxClose {
        host_id: "h1".to_string(),
        conn_id: "c1".to_string(),
    };
    let encoded_close = serde_json::to_string(&close_frame).expect("serialize mux_close");
    assert_eq!(
        encoded_close,
        r#"{"type":"mux_close","host_id":"h1","conn_id":"c1"}"#
    );
}

#[tokio::test]
async fn mux_local_bridge_pumps_32k_chunks_and_emits_close_on_eof() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local ws server");
    let local_port = listener.local_addr().expect("local addr").port();

    let large_response = vec![b'x'; MUX_CHUNK_MAX_BYTES + 4096];
    let expected_response = large_response.clone();

    let local_server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let expected_head = b"GET /api/v1/ws HTTP/1.1\r\n\r\nping!";
        let mut head_buf = [0u8; 32];
        socket
            .read_exact(&mut head_buf)
            .await
            .expect("read upgrade and muxed client bytes");
        assert_eq!(&head_buf, expected_head);

        socket
            .write_all(&large_response)
            .await
            .expect("write large response");
        socket.shutdown().await.expect("shutdown");
    });

    let mux_conns: MuxConnMap = Arc::new(Mutex::new(HashMap::new()));
    let (tx, rx) = mpsc::channel::<Vec<u8>>(16);
    let weak_tx = tx.downgrade();
    mux_conns
        .lock()
        .await
        .insert("conn-1".to_string(), tx.clone());

    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<String>(64);
    let bridge = tokio::spawn(run_mux_local_bridge(
        local_port,
        "host-abc".to_string(),
        "conn-1".to_string(),
        b"GET /api/v1/ws HTTP/1.1\r\n\r\n".to_vec(),
        rx,
        weak_tx,
        mux_conns.clone(),
        ctrl_tx,
    ));

    tx.send(b"ping!".to_vec()).await.expect("send mux data");
    drop(tx);

    bridge.await.expect("bridge completes");
    local_server.await.expect("local server completes");

    assert!(!mux_conns.lock().await.contains_key("conn-1"));

    let mut reassembled = Vec::new();
    let mut chunk_sizes = Vec::new();
    let mut saw_close = false;
    while let Ok(raw_line) = ctrl_rx.try_recv() {
        let frame: RelayControlClientFrame =
            serde_json::from_str(raw_line.trim()).expect("valid client frame");
        match frame {
            RelayControlClientFrame::MuxData {
                host_id,
                conn_id,
                data_b64,
            } => {
                assert_eq!(host_id, "host-abc");
                assert_eq!(conn_id, "conn-1");
                let decoded = BASE64.decode(data_b64).expect("valid b64");
                assert!(decoded.len() <= MUX_CHUNK_MAX_BYTES);
                chunk_sizes.push(decoded.len());
                reassembled.extend_from_slice(&decoded);
            }
            RelayControlClientFrame::MuxClose { host_id, conn_id } => {
                assert_eq!(host_id, "host-abc");
                assert_eq!(conn_id, "conn-1");
                saw_close = true;
            }
            other => panic!("unexpected frame: {other:?}"),
        }
    }
    assert!(
        chunk_sizes.len() >= 2,
        "expected >32KiB response to split across >=2 chunks, got {chunk_sizes:?}"
    );
    assert_eq!(reassembled, expected_response);
    assert!(saw_close, "expected MuxClose after local EOF");
}

#[tokio::test]
async fn control_handshake_rejection_never_marks_connected() {
    let (client, server) = tokio::io::duplex(4096);
    let (server_read, mut server_write) = tokio::io::split(server);
    let server_task = tokio::spawn(async move {
        let mut lines = BufReader::new(server_read).lines();
        let handshake = lines.next_line().await.expect("read").expect("line");
        assert!(handshake.starts_with("DIMO-CTRL v2 host-test tok-1 "));
        server_write
            .write_all(b"ERR lease_expired\n")
            .await
            .expect("write err");
        server_write.flush().await.expect("flush");
    });

    let state = Arc::new(Mutex::new(RelayState {
        status: "connecting".to_string(),
        error: None,
        connected_key: None,
    }));
    let result = maintain_control_on_stream(
        client,
        "127.0.0.1",
        17891,
        "tok-1",
        "host-test",
        17891,
        "key-1",
        &state,
        Duration::from_secs(2),
        Duration::from_secs(5),
        false,
    )
    .await;

    server_task.await.expect("server completes");
    let err = result.expect_err("handshake rejection must return error");
    assert!(err.starts_with(RELAY_REJECTION_PREFIX), "got {err}");
    assert!(err.contains("lease_expired"), "got {err}");
    assert_eq!(state.lock().await.status, "connecting");
}

#[tokio::test]
async fn control_idle_watchdog_times_out_silent_stream() {
    let (client, server) = tokio::io::duplex(4096);
    let (server_read, mut server_write) = tokio::io::split(server);
    let server_task = tokio::spawn(async move {
        let mut lines = BufReader::new(server_read).lines();
        let _ = lines.next_line().await.expect("read").expect("line");
        server_write
            .write_all(b"OK host-test\n")
            .await
            .expect("write ok");
        server_write.flush().await.expect("flush");
        // Keep both halves alive without sending any further frames.
        tokio::time::sleep(Duration::from_secs(2)).await;
        drop(lines);
    });

    let state = Arc::new(Mutex::new(RelayState {
        status: "connecting".to_string(),
        error: None,
        connected_key: None,
    }));
    let err = tokio::time::timeout(
        Duration::from_secs(2),
        maintain_control_on_stream(
            client,
            "127.0.0.1",
            17891,
            "tok-1",
            "host-test",
            17891,
            "key-1",
            &state,
            Duration::from_secs(2),
            Duration::from_millis(120),
            false,
        ),
    )
    .await
    .expect("must not hang")
    .expect_err("idle stream must time out");

    assert_eq!(err, "tunnel control heartbeat timed out");
    assert_eq!(state.lock().await.status, "connected");
    server_task.abort();
}

#[tokio::test]
async fn control_writer_failure_aborts_read_loop() {
    struct FailAfterHandshakeStream {
        inner: tokio::io::DuplexStream,
        writes_seen: usize,
    }
    impl tokio::io::AsyncRead for FailAfterHandshakeStream {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }
    impl tokio::io::AsyncWrite for FailAfterHandshakeStream {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            self.writes_seen += 1;
            if self.writes_seen > 1 {
                return std::task::Poll::Ready(Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "simulated write error",
                )));
            }
            std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
        }
        fn poll_flush(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_flush(cx)
        }
        fn poll_shutdown(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
        }
    }

    let (client, server) = tokio::io::duplex(4096);
    let (server_read, mut server_write) = tokio::io::split(server);
    let server_task = tokio::spawn(async move {
        let mut lines = BufReader::new(server_read).lines();
        let _ = lines.next_line().await.expect("read").expect("line");
        server_write
            .write_all(b"OK host-test\n{\"type\":\"ping\",\"ts\":42}\n")
            .await
            .expect("write ok and ping");
        server_write.flush().await.expect("flush");
        tokio::time::sleep(Duration::from_secs(5)).await;
        drop(lines);
    });

    let state = Arc::new(Mutex::new(RelayState {
        status: "connecting".to_string(),
        error: None,
        connected_key: None,
    }));
    let err = tokio::time::timeout(
        Duration::from_secs(2),
        maintain_control_on_stream(
            FailAfterHandshakeStream {
                inner: client,
                writes_seen: 0,
            },
            "127.0.0.1",
            17891,
            "tok-1",
            "host-test",
            17891,
            "key-1",
            &state,
            Duration::from_secs(2),
            Duration::from_secs(30),
            false,
        ),
    )
    .await
    .expect("writer error must abort loop before idle timeout")
    .expect_err("writer failure must return error");

    assert!(
        err.contains("tunnel control write failed") || err.contains("tunnel control flush failed"),
        "unexpected error: {err}"
    );
    server_task.abort();
}

#[test]
fn relay_http_path_validator_blocks_ssrf_and_control_chars() {
    assert!(is_valid_relay_http_path("/"));
    assert!(is_valid_relay_http_path("/api/v1/health?ok=1"));
    assert!(!is_valid_relay_http_path(""));
    assert!(!is_valid_relay_http_path(
        "@169.254.169.254/latest/meta-data"
    ));
    assert!(!is_valid_relay_http_path(":80@evil.example/path"));
    assert!(!is_valid_relay_http_path("//evil.example/path"));
    assert!(!is_valid_relay_http_path("/\\evil.example/path"));
    assert!(!is_valid_relay_http_path("http://evil.example/path"));
    assert!(!is_valid_relay_http_path("/api/test\r\nHost: evil.example"));
    assert!(!is_valid_relay_http_path("/api/test with space"));
}

#[tokio::test]
async fn maintain_control_rejects_ssrf_http_req_path_with_400() {
    let (client, server) = tokio::io::duplex(8192);
    let (server_read, mut server_write) = tokio::io::split(server);
    let server_task = tokio::spawn(async move {
        let mut lines = BufReader::new(server_read).lines();
        let _ = lines.next_line().await.expect("read handshake");
        let req = serde_json::to_string(&RelayControlServerFrame::HttpReq {
            host_id: "host-test".to_string(),
            id: "req-ssrf".to_string(),
            method: "GET".to_string(),
            path: "@127.0.0.1:9/secret".to_string(),
            headers: Vec::new(),
            body_b64: String::new(),
        })
        .expect("serialize http req");
        server_write
            .write_all(format!("OK host-test\n{req}\n").as_bytes())
            .await
            .expect("write ok + req");
        server_write.flush().await.expect("flush");

        let resp_line = tokio::time::timeout(Duration::from_secs(2), lines.next_line())
            .await
            .expect("expected prompt 400 HttpRes")
            .expect("read line")
            .expect("frame present");
        let frame: RelayControlClientFrame =
            serde_json::from_str(resp_line.trim()).expect("valid client frame");
        match frame {
            RelayControlClientFrame::HttpRes {
                host_id,
                id,
                status,
                ..
            } => {
                assert_eq!(host_id, "host-test");
                assert_eq!(id, "req-ssrf");
                assert_eq!(status, 400);
            }
            other => panic!("expected HttpRes 400, got {other:?}"),
        }
    });

    let state = Arc::new(Mutex::new(RelayState {
        status: "connecting".to_string(),
        error: None,
        connected_key: None,
    }));
    let _ = maintain_control_on_stream(
        client,
        "127.0.0.1",
        17891,
        "tok-1",
        "host-test",
        17891,
        "key-1",
        &state,
        Duration::from_secs(2),
        Duration::from_secs(5),
        false,
    )
    .await;
    server_task.await.expect("server verified 400 response");
}

#[tokio::test]
async fn mux_data_backpressure_fast_closes_slow_stream_without_blocking_ping() {
    // Accept a local connection and never read from it so writes back up.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind");
    let local_port = listener.local_addr().expect("addr").port();
    let _stalled_peer = tokio::spawn(async move {
        let (_socket, _) = listener.accept().await.expect("accept");
        tokio::time::sleep(Duration::from_secs(10)).await;
    });

    let (client, server) = tokio::io::duplex(256 * 1024);
    let (server_read, mut server_write) = tokio::io::split(server);

    let server_task = tokio::spawn(async move {
        let mut lines = BufReader::new(server_read).lines();
        let _ = lines.next_line().await.expect("handshake");
        server_write
            .write_all(b"OK host-test\n")
            .await
            .expect("write ok");

        let open = serde_json::to_string(&RelayControlServerFrame::MuxOpen {
            host_id: "host-test".to_string(),
            conn_id: "slow-conn".to_string(),
            raw_req_b64: BASE64.encode(b"GET / HTTP/1.1\r\n\r\n"),
        })
        .expect("serialize MuxOpen");
        server_write
            .write_all(format!("{open}\n").as_bytes())
            .await
            .expect("write MuxOpen");

        // Flood enough large chunks to overflow both the TCP send buffer and MUX_CHANNEL_CAPACITY.
        let chunk = BASE64.encode(vec![b'x'; 16 * 1024]);
        let data = serde_json::to_string(&RelayControlServerFrame::MuxData {
            conn_id: "slow-conn".to_string(),
            data_b64: chunk,
        })
        .expect("serialize MuxData");
        let data_line = format!("{data}\n");
        for _ in 0..(MUX_CHANNEL_CAPACITY + 256) {
            server_write
                .write_all(data_line.as_bytes())
                .await
                .expect("write MuxData");
        }

        let ping = serde_json::to_string(&RelayControlServerFrame::Ping { ts: 777 })
            .expect("serialize Ping");
        server_write
            .write_all(format!("{ping}\n").as_bytes())
            .await
            .expect("write Ping");
        server_write.flush().await.expect("flush");

        // Both MuxClose (for the stalled stream) and Pong must arrive promptly (< 2s, not 10s).
        let mut saw_close = false;
        let mut saw_pong = false;
        let deadline = tokio::time::timeout(Duration::from_secs(2), async {
            while let Ok(Some(line)) = lines.next_line().await {
                let frame: RelayControlClientFrame =
                    serde_json::from_str(line.trim()).expect("valid client frame");
                match frame {
                    RelayControlClientFrame::MuxClose { conn_id, .. } if conn_id == "slow-conn" => {
                        saw_close = true;
                    }
                    RelayControlClientFrame::Pong { ts: 777 } => {
                        saw_pong = true;
                    }
                    _ => {}
                }
                if saw_close && saw_pong {
                    break;
                }
            }
        })
        .await;
        assert!(
            deadline.is_ok() && saw_close && saw_pong,
            "expected prompt MuxClose ({saw_close}) and Pong ({saw_pong}) without 10s HOL block"
        );
    });

    let state = Arc::new(Mutex::new(RelayState {
        status: "connecting".to_string(),
        error: None,
        connected_key: None,
    }));
    let _ = maintain_control_on_stream(
        client,
        "127.0.0.1",
        17891,
        "tok-1",
        "host-test",
        local_port,
        "key-1",
        &state,
        Duration::from_secs(2),
        Duration::from_secs(5),
        false,
    )
    .await;
    server_task.await.expect("server assertions passed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_start_relay_leaves_single_runtime_and_stops_cleanly() {
    let port = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("ephemeral port")
        .local_addr()
        .expect("addr")
        .port();
    tokio::join!(
        start_relay("127.0.0.1".to_string(), port, "tok-a".to_string(), 17891),
        start_relay("127.0.0.1".to_string(), port, "tok-a".to_string(), 17891),
        start_relay("127.0.0.1".to_string(), port, "tok-b".to_string(), 17891),
    );
    {
        let guard = RELAY.lock().await;
        assert!(guard.is_some());
    }
    stop_relay().await;
    assert!(RELAY.lock().await.is_none());
}
