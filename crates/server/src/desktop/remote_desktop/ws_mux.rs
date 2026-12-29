use super::*;

pub(super) enum WsConnectError {
    Unauthorized(String),
    Retryable(String),
}

pub(super) async fn acquire_ws_auth_protocol(
    client: &reqwest::Client,
    profile: &RemoteProfile,
    force_e2ee_refresh: bool,
) -> Result<(String, String, Option<E2eeClientSession>), WsConnectError> {
    if force_e2ee_refresh {
        profile.state.write().await.e2ee = None;
    }

    for attempt in 0..2 {
        let (base_url, session) = ensure_profile_e2ee(client, profile, attempt > 0)
            .await
            .map_err(|e| WsConnectError::Retryable(e.to_string()))?;
        let ticket_body = match &session {
            Some(s) => serde_json::json!({ "e2ee_session_id": s.session_id }),
            None => serde_json::json!({}),
        };
        let plain_body = serde_json::to_vec(&ticket_body)
            .map_err(|e| WsConnectError::Retryable(e.to_string()))?;
        let url = format!("{base_url}/api/v1/auth/ws-ticket");
        let mut req = client
            .post(&url)
            .header("x-dimo-protocol-version", remote_protocol::PROTOCOL_VERSION);

        if let Some(ref s) = session {
            let enc_headers = crate::host::connectivity::e2ee_client::build_encrypted_headers(
                s,
                Some(&profile.token.0),
            )
            .map_err(WsConnectError::Retryable)?;
            let encrypted =
                crate::host::connectivity::e2ee_client::encrypt_request_body(s, &plain_body)
                    .map_err(WsConnectError::Retryable)?;
            req = req.headers(enc_headers).body(encrypted);
        } else {
            req = req
                .bearer_auth(&profile.token.0)
                .header("content-type", "application/json")
                .body(plain_body);
        }

        let response = req
            .send()
            .await
            .map_err(|e| WsConnectError::Retryable(format!("ws-ticket request failed: {e}")))?;
        let status = response.status();
        if status == reqwest::StatusCode::PRECONDITION_FAILED && attempt == 0 && session.is_some() {
            profile.state.write().await.e2ee = None;
            continue;
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(WsConnectError::Unauthorized(format!(
                "ws-ticket authentication rejected with HTTP {}",
                status.as_u16()
            )));
        }
        if status == reqwest::StatusCode::NOT_FOUND
            || status == reqwest::StatusCode::METHOD_NOT_ALLOWED
        {
            return Ok((base_url, token_protocol(&profile.token.0), session));
        }
        if !status.is_success() {
            return Err(WsConnectError::Retryable(format!(
                "ws-ticket endpoint returned HTTP {}",
                status.as_u16()
            )));
        }
        let resp_headers = response.headers().clone();
        let raw = response
            .bytes()
            .await
            .map_err(|e| WsConnectError::Retryable(e.to_string()))?;
        let decoded = if let Some(ref s) = session {
            crate::host::connectivity::e2ee_client::decrypt_response_bytes(s, &resp_headers, &raw)
                .map_err(WsConnectError::Retryable)?
        } else {
            raw.to_vec()
        };
        let issued = serde_json::from_slice::<crate::ws_ticket::IssuedWsTicket>(&decoded)
            .map_err(|e| WsConnectError::Retryable(format!("invalid ws-ticket response: {e}")))?;
        if issued.ticket.trim().is_empty() {
            return Err(WsConnectError::Retryable(
                "ws-ticket response returned empty ticket".to_string(),
            ));
        }
        return Ok((
            base_url,
            format!("dimo.ticket.{}", issued.ticket.trim()),
            session,
        ));
    }

    Err(WsConnectError::Retryable(
        "ws-ticket E2EE re-key exhausted".to_string(),
    ))
}

pub(super) async fn connect_remote_socket(
    client: &reqwest::Client,
    profile: &RemoteProfile,
) -> Result<
    (
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        Option<E2eeClientSession>,
    ),
    WsConnectError,
> {
    use tokio_tungstenite::tungstenite::{
        Error as WsError, client::IntoClientRequest, http::HeaderValue,
    };

    for attempt in 0..2 {
        let (base_url, auth_proto, e2ee) =
            acquire_ws_auth_protocol(client, profile, attempt > 0).await?;
        let mut request = websocket_url(&base_url)
            .into_client_request()
            .map_err(|e| WsConnectError::Retryable(e.to_string()))?;
        let protocol = match &e2ee {
            Some(session) => format!(
                "dimo.v1, {auth_proto}, {}",
                crate::host::connectivity::e2ee_client::ws_e2ee_subprotocol(session)
            ),
            None => format!("dimo.v1, {auth_proto}"),
        };
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&protocol)
                .map_err(|e| WsConnectError::Retryable(e.to_string()))?,
        );
        match tokio_tungstenite::connect_async(request).await {
            Ok((stream, _)) => return Ok((stream, e2ee)),
            Err(WsError::Http(resp))
                if resp.status().as_u16() == 401 || resp.status().as_u16() == 403 =>
            {
                return Err(WsConnectError::Unauthorized(format!(
                    "WebSocket upgrade rejected with HTTP {}",
                    resp.status().as_u16()
                )));
            }
            Err(WsError::Http(resp))
                if resp.status().as_u16() == 412 && attempt == 0 && e2ee.is_some() =>
            {
                profile.state.write().await.e2ee = None;
                continue;
            }
            Err(error) => {
                return Err(WsConnectError::Retryable(format!(
                    "WebSocket connect failed: {error}"
                )));
            }
        }
    }

    Err(WsConnectError::Retryable(
        "WebSocket E2EE session re-key failed".to_string(),
    ))
}

#[derive(Deserialize)]
pub(super) struct FailoverHealthBody {
    #[serde(default)]
    pub(super) status: Option<String>,
    #[serde(default)]
    pub(super) ok: Option<bool>,
    #[serde(default)]
    pub(super) host_id: Option<String>,
}

pub(super) fn failover_probe_delay(origin: &str, current_active: &str) -> Duration {
    if origin == current_active {
        return Duration::from_millis(450);
    }
    if is_relay_base_url(origin) {
        return Duration::from_millis(300);
    }
    if is_lan_base_url(origin) || is_loopback_base_url(origin) {
        return Duration::ZERO;
    }
    Duration::from_millis(150)
}

pub(super) fn filter_failover_candidates(
    candidates: &[String],
    expected_host_id: Option<&str>,
    is_ssh: bool,
) -> Vec<String> {
    let filter_loopback = !is_ssh && expected_host_id.is_some();
    candidates
        .iter()
        .filter(|origin| !(filter_loopback && is_loopback_base_url(origin)))
        .cloned()
        .collect()
}

pub(super) async fn try_failover_route(
    client: &reqwest::Client,
    profile: &RemoteProfile,
    events: &Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
) -> bool {
    if profile.state.read().await.consecutive_ws_failures < FAILOVER_TRIGGER_FAILURES {
        return false;
    }
    probe_routes(client, profile, events, None).await
}

pub(super) async fn switch_http_route(
    client: &reqwest::Client,
    profile: &RemoteProfile,
    events: &Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
    failed_origin: &str,
) -> bool {
    probe_routes(client, profile, events, Some(failed_origin)).await
}

async fn probe_routes(
    client: &reqwest::Client,
    profile: &RemoteProfile,
    events: &Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
    failed_origin: Option<&str>,
) -> bool {
    let _probe = profile.route_probe.lock().await;
    let snapshot = profile.state.read().await.clone();
    if failed_origin.is_some_and(|origin| origin != snapshot.active_base_url) {
        return true;
    }
    if snapshot.candidate_endpoints.len() <= 1 {
        return false;
    }

    let candidates = filter_failover_candidates(
        &snapshot.candidate_endpoints,
        snapshot.expected_host_id.as_deref(),
        snapshot.is_ssh,
    );
    if candidates.is_empty() {
        return false;
    }

    let mut set = tokio::task::JoinSet::new();
    for origin in candidates {
        if failed_origin == Some(&origin) {
            continue;
        }
        let http = client.clone();
        let delay = failover_probe_delay(&origin, &snapshot.active_base_url);
        let expected_host_id = snapshot.expected_host_id.clone();
        set.spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let url = format!("{origin}/health");
            let resp = http
                .get(&url)
                .timeout(FAILOVER_PROBE_TIMEOUT)
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                crate::http_client::drain_response_body(resp).await;
                return None;
            }
            let body = resp.json::<FailoverHealthBody>().await.ok()?;
            let ok = body.status.as_deref() == Some("ok") || body.ok == Some(true);
            if !ok {
                return None;
            }
            if let Some(ref want) = expected_host_id
                && body.host_id.as_deref().map(str::trim) != Some(want.as_str())
            {
                return None;
            }
            Some(origin)
        });
    }

    while let Some(joined) = set.join_next().await {
        let Ok(Some(selected_origin)) = joined else {
            continue;
        };
        let new_e2ee = match handshake_for_origin(
            client,
            &selected_origin,
            snapshot.expected_host_id.clone(),
            snapshot.expected_host_pubkey.clone(),
            snapshot.security_floor,
        )
        .await
        {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(
                    origin = %selected_origin,
                    %error,
                    "active route failover rejected endpoint that failed E2EE verification"
                );
                continue;
            }
        };

        set.abort_all();
        let new_route_kind = classify_route_kind(&selected_origin, snapshot.is_ssh);
        let (previous_base_url, previous_route_kind, epoch) = {
            let mut state = profile.state.write().await;
            let prev_url = state.active_base_url.clone();
            let prev_kind = state.active_route_kind.clone();
            state.active_base_url = selected_origin.clone();
            state.active_route_kind = new_route_kind.clone();
            if let Some(ref session) = new_e2ee
                && session.version == E2eeHandshakeVersion::V2
                && !is_loopback_base_url(&selected_origin)
            {
                if state.expected_host_pubkey.is_none()
                    && let Some(ref pubkey) = session.host_identity_pubkey
                {
                    state.expected_host_pubkey = Some(pubkey.clone());
                }
                state.security_floor = SecurityFloor::E2eeRequired;
            }
            state.e2ee = new_e2ee;
            state.consecutive_ws_failures = 0;
            (prev_url, prev_kind, state.connection_epoch)
        };

        if previous_base_url != selected_origin || previous_route_kind != new_route_kind {
            emit_route_changed(
                events,
                &profile.window_label,
                &profile.profile_id,
                snapshot.expected_host_id.as_deref(),
                &previous_base_url,
                &selected_origin,
                &previous_route_kind,
                &new_route_kind,
                epoch,
            );
        }
        return true;
    }

    false
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_route_changed(
    events: &Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
    window_label: &str,
    profile_id: &str,
    host_id: Option<&str>,
    previous_base_url: &str,
    base_url: &str,
    previous_route_kind: &str,
    route_kind: &str,
    connection_epoch: u64,
) {
    let bus = events.read().ok().and_then(|guard| guard.clone());
    if let Some(bus) = bus {
        bus.emit(
            HOST_CLIENT_ROUTE_CHANGED,
            serde_json::json!({
                "windowLabel": window_label,
                "profileId": profile_id,
                "hostId": host_id,
                "previousBaseUrl": previous_base_url,
                "baseUrl": base_url,
                "previousRouteKind": previous_route_kind,
                "routeKind": route_kind,
                "connectionEpoch": connection_epoch,
            }),
        );
        bus.emit(
            "dimo://remote-host-event",
            serde_json::json!({
                "windowLabel": window_label,
                "targets": crate::desktop::host_windows::host_family_event_labels(window_label),
                "channel": format!("remote-desktop:{profile_id}:__route_changed__"),
                "payload": { "baseUrl": base_url },
            }),
        );
    }
}

pub(super) fn emit_subscription_closed(on_event: &RemoteEventSink) {
    on_event(serde_json::json!({
        "kind": "subscription_closed",
        "payload": null,
        "sequence": 0,
    }));
}

pub(super) async fn drain_event_stream_sinks(
    subscriptions: &Arc<RwLock<HashMap<Uuid, SubscriptionEntry>>>,
) -> Vec<RemoteEventSink> {
    let mut guard = subscriptions.write().await;
    let mut sinks = Vec::new();
    for (_, entry) in guard.drain() {
        if let SubscriptionDelivery::EventStream { on_event, .. } = entry.delivery {
            sinks.push(on_event);
        }
    }
    sinks
}

pub(super) async fn run_multiplexed_ws_loop(
    http_client: reqwest::Client,
    profile: RemoteProfile,
    subscriptions: Arc<RwLock<HashMap<Uuid, SubscriptionEntry>>>,
    mut control_rx: mpsc::UnboundedReceiver<MuxCommand>,
    events: Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
) {
    let mut backoff_ms: u64 = WS_INITIAL_BACKOFF_MS;

    loop {
        if subscriptions.read().await.is_empty() {
            match control_rx.recv().await {
                Some(MuxCommand::Attach(_)) | Some(MuxCommand::Detach(_)) => continue,
                Some(MuxCommand::Shutdown) | None => return,
            }
        }

        let (mut stream, e2ee, connection_epoch) =
            match connect_remote_socket(&http_client, &profile).await {
                Ok((stream, e2ee)) => {
                    let epoch = {
                        let mut state = profile.state.write().await;
                        state.connection_epoch = state.connection_epoch.saturating_add(1);
                        state.consecutive_ws_failures = 0;
                        state.connection_epoch
                    };
                    backoff_ms = WS_INITIAL_BACKOFF_MS;
                    (stream, e2ee, epoch)
                }
                Err(WsConnectError::Unauthorized(reason)) => {
                    tracing::warn!(%reason, "remote desktop multiplexed WS unauthorized");
                    let sinks = drain_event_stream_sinks(&subscriptions).await;
                    for sink in sinks {
                        sink(serde_json::json!({
                            "kind": "subscription_error",
                            "payload": { "code": "unauthorized", "message": reason },
                            "sequence": 0,
                        }));
                        emit_subscription_closed(&sink);
                    }
                    return;
                }
                Err(WsConnectError::Retryable(reason)) => {
                    tracing::debug!(%reason, "remote desktop multiplexed WS connect failed");
                    {
                        let mut state = profile.state.write().await;
                        state.e2ee = None;
                        state.consecutive_ws_failures =
                            state.consecutive_ws_failures.saturating_add(1);
                    }
                    if try_failover_route(&http_client, &profile, &events).await {
                        backoff_ms = WS_INITIAL_BACKOFF_MS;
                        continue;
                    }
                    if sleep_or_shutdown(&mut control_rx, backoff_ms).await {
                        return;
                    }
                    backoff_ms = (backoff_ms * 2).min(WS_MAX_BACKOFF_MS);
                    continue;
                }
            };

        let mut attached_ids = HashSet::new();
        let initial_attaches: Vec<(Uuid, Value)> = {
            let mut guard = subscriptions.write().await;
            if connection_epoch > 1 {
                for entry in guard.values_mut() {
                    entry.prepare_reconnect();
                }
            }
            guard
                .values()
                .map(|entry| (entry.subscription_id, entry.build_attach_frame()))
                .collect()
        };

        let mut send_failed = false;
        for (id, attach_frame) in initial_attaches {
            let Ok(wire) = encode_ws_frame(e2ee.as_ref(), &attach_frame.to_string()) else {
                send_failed = true;
                break;
            };
            if stream.send(Message::Text(wire.into())).await.is_err() {
                send_failed = true;
                break;
            }
            attached_ids.insert(id);
        }

        if send_failed {
            {
                let mut state = profile.state.write().await;
                state.e2ee = None;
                state.consecutive_ws_failures = state.consecutive_ws_failures.saturating_add(1);
            }
            if try_failover_route(&http_client, &profile, &events).await {
                backoff_ms = WS_INITIAL_BACKOFF_MS;
                continue;
            }
            if sleep_or_shutdown(&mut control_rx, backoff_ms).await {
                return;
            }
            backoff_ms = (backoff_ms * 2).min(WS_MAX_BACKOFF_MS);
            continue;
        }

        if connection_epoch > 1 {
            emit_remote_reconnected(&events, &profile, connection_epoch);
        }

        let mut keepalive = websocket_keepalive_ticker();
        let mut last_pong = tokio::time::Instant::now();
        let mut auth_revoked = false;

        loop {
            tokio::select! {
                cmd = control_rx.recv() => {
                    match cmd {
                        Some(MuxCommand::Attach(id)) => {
                            if attached_ids.contains(&id) {
                                continue;
                            }
                            let maybe_frame = {
                                let guard = subscriptions.read().await;
                                guard.get(&id).map(SubscriptionEntry::build_attach_frame)
                            };
                            if let Some(frame) = maybe_frame {
                                let Ok(wire) = encode_ws_frame(e2ee.as_ref(), &frame.to_string()) else {
                                    break;
                                };
                                if stream.send(Message::Text(wire.into())).await.is_err() {
                                    break;
                                }
                                attached_ids.insert(id);
                            }
                        }
                        Some(MuxCommand::Detach(id)) => {
                            if attached_ids.remove(&id) {
                                let detach = serde_json::json!({
                                    "type": "detach",
                                    "subscription_id": id,
                                });
                                if let Ok(wire) = encode_ws_frame(e2ee.as_ref(), &detach.to_string()) {
                                    let _ = stream.send(Message::Text(wire.into())).await;
                                }
                            }
                        }
                        Some(MuxCommand::Shutdown) | None => {
                            for id in attached_ids.drain() {
                                let detach = serde_json::json!({
                                    "type": "detach",
                                    "subscription_id": id,
                                });
                                if let Ok(wire) = encode_ws_frame(e2ee.as_ref(), &detach.to_string()) {
                                    let _ = stream.send(Message::Text(wire.into())).await;
                                }
                            }
                            let _ = stream.close(None).await;
                            let sinks = drain_event_stream_sinks(&subscriptions).await;
                            for sink in sinks {
                                emit_subscription_closed(&sink);
                            }
                            return;
                        }
                    }
                }
                _ = keepalive.tick() => {
                    if pong_deadline_exceeded(last_pong, tokio::time::Instant::now()) {
                        tracing::warn!("remote desktop multiplexed WS pong deadline exceeded; reconnecting");
                        let _ = stream.close(None).await;
                        break;
                    }
                    if stream.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                }
                frame = stream.next() => {
                    let Some(frame) = frame else { break };
                    let Ok(frame) = frame else { break };
                    match frame {
                        Message::Close(_) => break,
                        Message::Ping(payload) => {
                            last_pong = tokio::time::Instant::now();
                            if stream.send(Message::Pong(payload)).await.is_err() {
                                break;
                            }
                        }
                        Message::Pong(_) => {
                            last_pong = tokio::time::Instant::now();
                        }
                        Message::Text(text) => {
                            last_pong = tokio::time::Instant::now();
                            let Some(plain) = decode_ws_frame(e2ee.as_ref(), &text) else {
                                continue;
                            };
                            let Ok(value) = serde_json::from_str::<Value>(&plain) else {
                                continue;
                            };
                            let action = dispatch_incoming_frame(&subscriptions, &value).await;
                            match action {
                                IncomingFrameAction::Continue => {}
                                IncomingFrameAction::ReattachHostEvent(id, frame) => {
                                    if let Ok(wire) = encode_ws_frame(e2ee.as_ref(), &frame.to_string())
                                        && stream.send(Message::Text(wire.into())).await.is_err()
                                    {
                                        break;
                                    }
                                    attached_ids.insert(id);
                                }
                                IncomingFrameAction::RemovedSubscription(id) => {
                                    attached_ids.remove(&id);
                                }
                                IncomingFrameAction::AuthRevoked => {
                                    auth_revoked = true;
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if auth_revoked {
            let sinks = drain_event_stream_sinks(&subscriptions).await;
            for sink in sinks {
                emit_subscription_closed(&sink);
            }
            return;
        }

        if subscriptions.read().await.is_empty() {
            continue;
        }

        {
            let mut state = profile.state.write().await;
            state.e2ee = None;
            state.consecutive_ws_failures = state.consecutive_ws_failures.saturating_add(1);
        }
        if try_failover_route(&http_client, &profile, &events).await {
            backoff_ms = WS_INITIAL_BACKOFF_MS;
            continue;
        }
        if sleep_or_shutdown(&mut control_rx, backoff_ms).await {
            return;
        }
        backoff_ms = (backoff_ms * 2).min(WS_MAX_BACKOFF_MS);
    }
}

fn emit_remote_reconnected(
    events: &Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
    profile: &RemoteProfile,
    epoch: u64,
) {
    let bus = events.read().ok().and_then(|guard| guard.clone());
    if let Some(bus) = bus {
        bus.emit(
            "dimo://remote-host-event",
            serde_json::json!({
                "windowLabel": profile.window_label,
                "targets": crate::desktop::host_windows::host_family_event_labels(&profile.window_label),
                "channel": format!("remote-desktop:{}:__reconnected__", profile.profile_id),
                "payload": { "epoch": epoch },
            }),
        );
    }
}

pub(super) async fn sleep_or_shutdown(
    control_rx: &mut mpsc::UnboundedReceiver<MuxCommand>,
    delay_ms: u64,
) -> bool {
    let sleep = tokio::time::sleep(Duration::from_millis(delay_ms));
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => return false,
            cmd = control_rx.recv() => {
                match cmd {
                    Some(MuxCommand::Shutdown) | None => return true,
                    Some(MuxCommand::Attach(_)) | Some(MuxCommand::Detach(_)) => {}
                }
            }
        }
    }
}

pub(super) enum IncomingFrameAction {
    Continue,
    ReattachHostEvent(Uuid, Value),
    RemovedSubscription(Uuid),
    AuthRevoked,
}

pub(super) async fn dispatch_incoming_frame(
    subscriptions: &Arc<RwLock<HashMap<Uuid, SubscriptionEntry>>>,
    value: &Value,
) -> IncomingFrameAction {
    let msg_type = value.get("type").and_then(Value::as_str).unwrap_or("");
    let subscription_id = value
        .get("subscription_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok());

    if matches!(msg_type, "ready" | "live")
        && let Some(id) = subscription_id
        && let Some(entry) = subscriptions.write().await.get_mut(&id)
        && let Some(ready) = entry.ready.take()
    {
        let _ = ready.send(Ok(()));
    }
    match msg_type {
        "event" | "snapshot" => {
            let Some(id) = subscription_id else {
                return IncomingFrameAction::Continue;
            };
            let is_snapshot = msg_type == "snapshot";
            let seq = if is_snapshot {
                value.pointer("/snapshot/through_sequence")
            } else {
                value.pointer("/event/sequence")
            }
            .and_then(Value::as_i64);
            let delivery = {
                let mut guard = subscriptions.write().await;
                let Some(entry) = guard.get_mut(&id) else {
                    return IncomingFrameAction::Continue;
                };
                if let Some(ready) = entry.ready.take() {
                    let _ = ready.send(Ok(()));
                }
                if let Some(seq) = seq {
                    entry.after_sequence = entry.after_sequence.max(seq);
                }
                entry.delivery.clone()
            };
            let message = &value[msg_type];
            match delivery {
                SubscriptionDelivery::HostEvent {
                    emitter,
                    window_label,
                    channel,
                    ..
                } => {
                    if let Some(payload) = message.get("payload") {
                        emitter(&window_label, &channel, payload);
                    }
                }
                SubscriptionDelivery::EventStream { on_event, .. } if is_snapshot => {
                    on_event(serde_json::json!({
                        "kind": "subscription_snapshot",
                        "payload": message.get("payload"),
                        "sequence": message.get("through_sequence"),
                    }));
                }
                SubscriptionDelivery::EventStream { on_event, .. } => on_event(message.clone()),
            }
            IncomingFrameAction::Continue
        }
        "error" => {
            let code = value
                .pointer("/error/code")
                .and_then(Value::as_str)
                .unwrap_or("");
            let Some(id) = subscription_id else {
                if code == "unauthorized" {
                    return IncomingFrameAction::AuthRevoked;
                }
                return IncomingFrameAction::Continue;
            };
            if let Some(entry) = subscriptions.write().await.remove(&id) {
                if let SubscriptionDelivery::EventStream { on_event, .. } = entry.delivery {
                    on_event(serde_json::json!({
                        "kind": "subscription_error",
                        "payload": value.get("error"),
                        "sequence": 0,
                    }));
                } else {
                    tracing::warn!(%id, %code, "remote host event subscription failed");
                    if let Some(ready) = entry.ready {
                        let message = value
                            .pointer("/error/message")
                            .and_then(Value::as_str)
                            .unwrap_or("remote event subscription rejected");
                        let _ = ready.send(Err(format!("{code}: {message}")));
                    }
                }
            }
            IncomingFrameAction::RemovedSubscription(id)
        }
        "detached" => {
            let Some(id) = subscription_id else {
                return IncomingFrameAction::Continue;
            };
            let mut guard = subscriptions.write().await;
            let is_host_event = matches!(
                guard.get(&id).map(|e| &e.delivery),
                Some(SubscriptionDelivery::HostEvent { .. })
            );
            if is_host_event {
                if let Some(entry) = guard.get(&id) {
                    let frame = entry.build_attach_frame();
                    return IncomingFrameAction::ReattachHostEvent(id, frame);
                }
                return IncomingFrameAction::Continue;
            }
            let removed = guard.remove(&id);
            drop(guard);
            if let Some(SubscriptionEntry {
                delivery: SubscriptionDelivery::EventStream { on_event, .. },
                ..
            }) = removed
            {
                on_event(serde_json::json!({
                    "kind": "subscription_error",
                    "payload": {
                        "message": "Remote subscription detached",
                        "code": "subscription_detached",
                        "retryable": true,
                    },
                    "sequence": 0,
                }));
            }
            IncomingFrameAction::RemovedSubscription(id)
        }
        _ => IncomingFrameAction::Continue,
    }
}

pub(super) fn decode_command_bytes(
    status: reqwest::StatusCode,
    body: &[u8],
) -> Result<Value, DesktopError> {
    if status.is_success() {
        return serde_json::from_slice::<CommandResponse<Value>>(body)
            .map(|response| response.data)
            .map_err(internal);
    }
    Err(remote_error_from_bytes(status, body))
}

pub(super) fn remote_error_from_bytes(status: reqwest::StatusCode, body: &[u8]) -> DesktopError {
    match serde_json::from_slice::<ErrorEnvelope>(body) {
        Ok(envelope) => DesktopError::BadRequest(format!(
            "remote Server rejected the request ({status}): {}",
            envelope.message
        )),
        Err(_) => DesktopError::Internal(format!("remote Server returned HTTP {status}")),
    }
}

pub(crate) fn validate_base_url(value: &str) -> Result<String, DesktopError> {
    crate::host::connectivity::validate_remote_base_url(value).map_err(DesktopError::BadRequest)
}

pub(super) fn internal(error: impl std::fmt::Display) -> DesktopError {
    DesktopError::Internal(error.to_string())
}

pub(super) fn websocket_url(base_url: &str) -> String {
    format!("{}/api/v1/ws", base_url.replacen("http", "ws", 1))
}

pub(super) fn token_protocol(token: &str) -> String {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    format!("dimo.token.{}", URL_SAFE_NO_PAD.encode(token.as_bytes()))
}

pub(super) fn encode_ws_frame(
    e2ee: Option<&E2eeClientSession>,
    plain: &str,
) -> Result<String, DesktopError> {
    match e2ee {
        Some(session) => crate::host::connectivity::e2ee_client::encrypt_ws_text(session, plain)
            .map_err(internal),
        None => Ok(plain.to_string()),
    }
}

pub(super) fn decode_ws_frame(e2ee: Option<&E2eeClientSession>, wire: &str) -> Option<String> {
    match e2ee {
        Some(session) => {
            crate::host::connectivity::e2ee_client::decrypt_ws_text(session, wire).ok()
        }
        None => Some(wire.to_string()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDesktopProfileInput {
    pub profile_id: String,
    pub base_url: String,
    pub token: String,
    #[serde(default)]
    pub endpoints: Vec<String>,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub host_identity_pubkey: Option<String>,
    #[serde(default)]
    pub security_floor: Option<SecurityFloor>,
}
