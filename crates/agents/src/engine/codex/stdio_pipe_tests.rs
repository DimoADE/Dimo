use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::*;

#[tokio::test]
async fn read_bounded_line_discards_oversized_frame_and_continues() {
    use workspace_utils::jsonrpc_stdio::{BoundedLineRead, read_bounded_line_discarding};

    let mut payload = Vec::new();
    payload.extend_from_slice(b"{\"ok\":1}\n");
    payload.extend(std::iter::repeat_n(b'x', 128));
    payload.push(b'\n');
    payload.extend_from_slice(b"{\"ok\":2}\n");

    let mut reader = BufReader::new(std::io::Cursor::new(payload));
    assert_eq!(
        read_bounded_line_discarding(&mut reader, 32).await.unwrap(),
        BoundedLineRead::Line("{\"ok\":1}".to_string())
    );
    assert_eq!(
        read_bounded_line_discarding(&mut reader, 32).await.unwrap(),
        BoundedLineRead::LineTooLong { limit_bytes: 32 }
    );
    assert_eq!(
        read_bounded_line_discarding(&mut reader, 32).await.unwrap(),
        BoundedLineRead::Line("{\"ok\":2}".to_string())
    );
    assert_eq!(
        read_bounded_line_discarding(&mut reader, 32).await.unwrap(),
        BoundedLineRead::Eof
    );
}

#[tokio::test]
async fn reader_loop_does_not_deadlock_when_stdin_pipe_is_full() {
    // Tiny duplex buffers force backpressure immediately when stdin isn't drained yet.
    let (server_stdout_tx, client_stdout_rx) = tokio::io::duplex(64);
    let (client_stdin_tx, server_stdin_rx) = tokio::io::duplex(64);
    let server = CodexAppServer::connect_over_io(
        Uuid::new_v4(),
        client_stdout_rx,
        client_stdin_tx,
        None,
    );

    let peer = tokio::spawn(async move {
        let mut tx = server_stdout_tx;
        let mut rx = BufReader::new(server_stdin_rx);

        // First, read the outgoing RPC request from the client.
        let mut req_line = String::new();
        rx.read_line(&mut req_line).await.unwrap();
        let req: Value = serde_json::from_str(req_line.trim()).unwrap();
        let rpc_id = req["id"].clone();

        // Now flood unsupported server-initiated requests WITHOUT reading stdin.
        // Previously, inline stdin writes in run_reader_loop deadlocked once the 64-byte pipe filled.
        for idx in 1..=24 {
            let frame = json!({
                "jsonrpc": "2.0",
                "id": format!("srv-{idx}"),
                "method": "unknown/method",
                "params": {}
            });
            let line = format!("{}\n", serde_json::to_string(&frame).unwrap());
            tx.write_all(line.as_bytes()).await.unwrap();
        }

        // Deliver the RPC response before draining the error replies from stdin.
        let resp = json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": { "ok": true }
        });
        let resp_line = format!("{}\n", serde_json::to_string(&resp).unwrap());
        tx.write_all(resp_line.as_bytes()).await.unwrap();
        tx.flush().await.unwrap();

        // Drain all 24 queued error replies written by the dedicated writer task.
        for _ in 0..24 {
            let mut reply = String::new();
            let n = rx.read_line(&mut reply).await.unwrap();
            assert!(n > 0, "expected error reply from writer task");
            let parsed: Value = serde_json::from_str(reply.trim()).unwrap();
            assert!(parsed.get("error").is_some());
        }
    });

    let result = timeout(
        Duration::from_secs(5),
        server.request("test/ping", json!({})),
    )
    .await
    .expect("RPC must not deadlock when stdin pipe fills")
    .expect("RPC result");
    assert_eq!(result["ok"], json!(true));

    timeout(Duration::from_secs(5), peer)
        .await
        .expect("peer task should complete")
        .unwrap();
    let _ = server.shutdown().await;
}

#[tokio::test]
async fn request_times_out_when_stdin_write_blocks_and_shutdown_aborts_writer() {
    // Tiny 32-byte stdin buffer that nobody ever reads forces `writer.write_all` to block.
    let (_server_stdout_tx, client_stdout_rx) = tokio::io::duplex(64);
    let (client_stdin_tx, _server_stdin_rx) = tokio::io::duplex(32);
    let server = CodexAppServer::connect_over_io(
        Uuid::new_v4(),
        client_stdout_rx,
        client_stdin_tx,
        None,
    );

    let large_payload = json!({ "blob": "x".repeat(512) });
    let err = timeout(
        Duration::from_secs(2),
        server.request_with_timeout("test/wedged", large_payload, 100),
    )
    .await
    .expect("wedged stdin write must be bounded by RPC timeout")
    .expect_err("expected RPC timeout error");
    assert!(
        matches!(err, EngineError::Timeout { ref method, timeout_ms: 100 } if method == "test/wedged"),
        "unexpected error: {err:?}"
    );
    assert_eq!(
        server.transport.inflight_count(),
        0,
        "timed-out RPC must clean up pending map entry"
    );

    // Start a second caller whose write is blocked behind the full pipe, then trigger shutdown.
    let server_clone = Arc::clone(&server);
    let blocked_notify = tokio::spawn(async move {
        server_clone
            .notify("test/blocked", json!({ "blob": "y".repeat(512) }))
            .await
    });
    tokio::time::sleep(Duration::from_millis(30)).await;

    server.shutdown().await.expect("shutdown succeeds");
    let notify_res = timeout(Duration::from_secs(2), blocked_notify)
        .await
        .expect("shutdown must immediately cancel blocked write_all and unblock callers")
        .expect("notify task join");
    assert!(
        notify_res.is_err(),
        "blocked notify must fail promptly once writer shuts down"
    );
}
