use super::*;

pub(super) fn spawn_receiver(
    pool: SqlitePool,
    conversations: ConversationContext,
    target: &InboundTarget,
    shutdown: Arc<AtomicBool>,
    cancel: CancellationToken,
) -> Option<JoinHandle<()>> {
    match target.kind.as_str() {
        "telegram" => Some(spawn_telegram_loop(
            pool,
            conversations,
            target.channel_id.clone(),
            target.token.clone(),
            target.config.clone(),
            shutdown,
            cancel,
        )),
        "qq" => Some(spawn_qq_loop(
            pool,
            conversations,
            target.channel_id.clone(),
            target.config.clone(),
            target.token.clone(),
            shutdown,
            cancel,
        )),
        "weixin" => {
            let base_url = {
                let configured = config_str(&target.config, "base_url");
                if configured.is_empty() {
                    DEFAULT_WEIXIN_ILINK_BASE_URL.to_string()
                } else {
                    configured
                }
            };
            crate::weixin_ilink::spawn_weixin_ilink_loop(
                pool,
                conversations,
                target.channel_id.clone(),
                target.token.clone(),
                base_url,
                target.config.clone(),
                shutdown,
            );
            None
        }
        "feishu" => Some(spawn_feishu_loop(
            pool,
            conversations,
            target.channel_id.clone(),
            target.config.clone(),
            target.token.clone(),
            shutdown,
            cancel,
        )),
        _ => None,
    }
}

pub(super) fn spawn_telegram_loop(
    pool: SqlitePool,
    conversations: ConversationContext,
    channel_id: String,
    bot_token: String,
    config: Value,
    shutdown: Arc<AtomicBool>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let client = http_client();
        let mut offset: i64 = 0;
        let mut error_backoff = TELEGRAM_ERROR_BACKOFF_INITIAL;
        set_connection_state(&channel_id, "connecting");
        while !cancel.is_cancelled() && !shutdown.load(Ordering::Relaxed) {
            let url = format!(
                "https://api.telegram.org/bot{bot_token}/getUpdates?timeout=25&offset={offset}"
            );
            let response = tokio::select! {
                _ = cancel.cancelled() => break,
                res = client.get(&url).send() => res,
            };
            let (status_ok, body) = match response {
                Ok(response) => {
                    let status_ok = response.status().is_success();
                    let payload = tokio::select! {
                        _ = cancel.cancelled() => break,
                        res = response.json::<Value>() => res.unwrap_or(Value::Null),
                    };
                    (status_ok, payload)
                }
                Err(_) => (false, Value::Null),
            };
            let Some(updates) = parse_telegram_updates(status_ok, &body) else {
                set_connection_state(&channel_id, "error");
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(error_backoff) => {}
                }
                error_backoff = next_telegram_error_backoff(error_backoff);
                continue;
            };
            error_backoff = TELEGRAM_ERROR_BACKOFF_INITIAL;
            set_connection_state(&channel_id, "connected");
            for update in updates {
                if let Some(update_id) = update.get("update_id").and_then(Value::as_i64) {
                    offset = update_id + 1;
                }
                if let Some(callback) = update.get("callback_query") {
                    let is_needs_you_cb = callback
                        .get("data")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .is_some_and(|data| {
                            data.starts_with("cb:ny:approve:") || data.starts_with("cb:ny:deny:")
                        });
                    handle_telegram_callback(
                        &pool,
                        &conversations,
                        &client,
                        &bot_token,
                        &channel_id,
                        &config,
                        callback,
                    )
                    .await;
                    if is_needs_you_cb {
                        pulse_outbox_wake().notify_one();
                    }
                    continue;
                }
                let Some(text) = update.pointer("/message/text").and_then(Value::as_str) else {
                    continue;
                };
                let Some(chat_id) = update.pointer("/message/chat/id").and_then(value_to_id) else {
                    continue;
                };
                let sender_id = update
                    .pointer("/message/from/id")
                    .and_then(value_to_id)
                    .unwrap_or_default();
                let message_id = update.pointer("/message/message_id").and_then(value_to_id);
                let sender_display_name = update
                    .pointer("/message/from/username")
                    .or_else(|| update.pointer("/message/from/first_name"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                let thread_id = update
                    .pointer("/message/message_thread_id")
                    .and_then(value_to_id);
                let topic_mode = config
                    .get("topic_mode")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if topic_mode && thread_id.is_none() && !text.trim().starts_with('/') {
                    continue;
                }
                let scoped_sender = match thread_id.as_deref() {
                    Some(thread) if topic_mode => format!("{sender_id}:topic:{thread}"),
                    _ => sender_id,
                };
                let inbound = InboundImMessage {
                    platform: ImPlatform::Telegram,
                    channel_id: channel_id.clone(),
                    chat_id: chat_id.clone(),
                    sender_id: scoped_sender,
                    sender_display_name,
                    text: text.trim().to_string(),
                    message_id,
                    thread_id: thread_id.clone(),
                    message_type: update
                        .pointer("/message/chat/type")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    channel_config: config.clone(),
                };
                let reply = dispatch_inbound_im_reply(&pool, &conversations, &inbound).await;
                if reply.is_empty() {
                    continue;
                }
                telegram_send_reply(&client, &bot_token, &chat_id, thread_id.as_deref(), &reply)
                    .await;
            }
        }
        set_connection_state(&channel_id, "disconnected");
    })
}

pub(super) fn qq_ws_url(config: &Value) -> String {
    let explicit = config_str(config, "ws_url");
    if !explicit.is_empty() {
        return explicit;
    }
    let base = config_str(config, "base_url");
    if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        String::new()
    }
}

pub(super) fn spawn_qq_loop(
    pool: SqlitePool,
    conversations: ConversationContext,
    channel_id: String,
    config: Value,
    token: String,
    shutdown: Arc<AtomicBool>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let ws_base = qq_ws_url(&config);
        let base_url = config_str(&config, "base_url");
        let dispatch_permits = Arc::new(tokio::sync::Semaphore::new(IM_EVENT_DISPATCH_CONCURRENCY));
        let mut reconnect_attempt: u32 = 0;
        set_connection_state(&channel_id, "connecting");
        while !cancel.is_cancelled() && !shutdown.load(Ordering::Relaxed) {
            let url = if token.trim().is_empty() {
                ws_base.clone()
            } else {
                let sep = if ws_base.contains('?') { '&' } else { '?' };
                format!("{ws_base}{sep}access_token={token}")
            };
            let connected = tokio::select! {
                _ = cancel.cancelled() => break,
                res = tokio::time::timeout(IM_WS_PING_INTERVAL, tokio_tungstenite::connect_async(&url)) => res,
            };
            match connected {
                Ok(Ok((stream, _))) => {
                    reconnect_attempt = 0;
                    set_connection_state(&channel_id, "connected");
                    let (mut write, mut read) = stream.split();
                    let mut liveness_tick = tokio::time::interval(IM_WS_PING_INTERVAL);
                    liveness_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    liveness_tick.tick().await;
                    let mut last_rx = Instant::now();
                    let mut ping_sent_at: Option<Instant> = None;
                    while !cancel.is_cancelled() && !shutdown.load(Ordering::Relaxed) {
                        tokio::select! {
                            _ = cancel.cancelled() => {
                                let _ = write.close().await;
                                break;
                            }
                            _ = liveness_tick.tick() => {
                                let now = Instant::now();
                                if im_ws_liveness_expired(
                                    last_rx,
                                    ping_sent_at,
                                    now,
                                    IM_WS_IDLE_TIMEOUT,
                                    IM_WS_PONG_TIMEOUT,
                                ) {
                                    tracing::warn!(channel_id = %channel_id, "QQ ws liveness timeout; reconnecting");
                                    let _ = write.close().await;
                                    break;
                                }
                                if write.send(tungstenite::Message::Ping(Vec::new().into())).await.is_err() {
                                    break;
                                }
                                if ping_sent_at.is_none() {
                                    ping_sent_at = Some(now);
                                }
                            }
                            next_msg = read.next() => {
                                match next_msg {
                                    Some(Ok(tungstenite::Message::Text(text))) => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                        if let Ok(event) = serde_json::from_str::<Value>(text.as_str()) {
                                            let permits = Arc::clone(&dispatch_permits);
                                            let pool = pool.clone();
                                            let conversations = conversations.clone();
                                            let channel_id = channel_id.clone();
                                            let config = config.clone();
                                            let base_url = base_url.clone();
                                            let token = token.clone();
                                            tokio::spawn(async move {
                                                let Ok(_permit) = permits.acquire_owned().await else {
                                                    return;
                                                };
                                                handle_qq_event(
                                                    &pool,
                                                    &conversations,
                                                    &channel_id,
                                                    &config,
                                                    &base_url,
                                                    &token,
                                                    &event,
                                                )
                                                .await;
                                            });
                                        }
                                    }
                                    Some(Ok(tungstenite::Message::Ping(data))) => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                        if write.send(tungstenite::Message::Pong(data)).await.is_err() {
                                            break;
                                        }
                                    }
                                    Some(Ok(tungstenite::Message::Pong(_))) => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                    }
                                    Some(Ok(tungstenite::Message::Close(_))) | None => break,
                                    Some(Err(_)) => break,
                                    _ => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(Err(error)) => {
                    tracing::warn!(channel_id = %channel_id, %error, "QQ ws connect failed");
                    set_connection_state(&channel_id, "error");
                }
                Err(_) => {
                    tracing::warn!(channel_id = %channel_id, "QQ ws connect timed out");
                    set_connection_state(&channel_id, "error");
                }
            }
            if cancel.is_cancelled() || shutdown.load(Ordering::Relaxed) {
                break;
            }
            let delay = im_ws_reconnect_backoff(
                reconnect_attempt,
                im_ws_jitter_seed(&channel_id, reconnect_attempt),
            );
            reconnect_attempt = reconnect_attempt.saturating_add(1);
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(delay) => {}
            }
        }
        set_connection_state(&channel_id, "disconnected");
    })
}

pub(super) async fn handle_qq_event(
    pool: &SqlitePool,
    conversations: &ConversationContext,
    channel_id: &str,
    config: &Value,
    base_url: &str,
    token: &str,
    event: &Value,
) {
    if event.get("post_type").and_then(Value::as_str) != Some("message") {
        return;
    }
    let text = event
        .get("raw_message")
        .or_else(|| event.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return;
    }
    let is_group = event.get("message_type").and_then(Value::as_str) == Some("group");
    let Some(source_id) = (if is_group {
        event.get("group_id").and_then(value_to_id)
    } else {
        event.get("user_id").and_then(value_to_id)
    }) else {
        return;
    };
    let sender_id = event
        .pointer("/sender/user_id")
        .and_then(value_to_id)
        .unwrap_or_default();
    let sender_display_name = event
        .pointer("/sender/card")
        .or_else(|| event.pointer("/sender/nickname"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let message_id = event.get("message_id").and_then(value_to_id);
    let inbound = InboundImMessage {
        platform: ImPlatform::Qq,
        channel_id: channel_id.to_string(),
        chat_id: source_id.clone(),
        sender_id,
        sender_display_name,
        text,
        message_id,
        thread_id: None,
        message_type: Some(if is_group { "group" } else { "private" }.to_string()),
        channel_config: config.clone(),
    };
    let reply = dispatch_inbound_im_reply(pool, conversations, &inbound)
        .await
        .text;
    if reply.is_empty() {
        return;
    }
    let endpoint = if is_group {
        "send_group_msg"
    } else {
        "send_private_msg"
    };
    let url = format!("{}/{endpoint}", base_url.trim_end_matches('/'));
    let payload = if is_group {
        json!({ "group_id": source_id.parse::<i64>().ok(), "message": reply })
    } else {
        json!({ "user_id": source_id.parse::<i64>().ok(), "message": reply })
    };
    let mut request = http_client().post(url).json(&payload);
    if !token.trim().is_empty() {
        request = request.bearer_auth(token);
    }
    if let Ok(resp) = request.send().await {
        crate::http_client::drain_response_body(resp).await;
    }
}

pub(super) async fn feishu_ws_url(app_id: &str, app_secret: &str) -> Result<String, String> {
    let response = http_client()
        .post("https://open.feishu.cn/callback/ws/endpoint")
        .json(&json!({ "AppID": app_id, "AppSecret": app_secret }))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let payload: Value = response.json().await.map_err(|error| error.to_string())?;
    if payload.get("code").and_then(Value::as_i64) != Some(0) {
        return Err(payload
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("feishu ws endpoint error")
            .to_string());
    }
    payload
        .pointer("/data/URL")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| "feishu ws URL missing".to_string())
}

pub(super) fn spawn_feishu_loop(
    pool: SqlitePool,
    conversations: ConversationContext,
    channel_id: String,
    config: Value,
    app_secret: String,
    shutdown: Arc<AtomicBool>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let app_id = config_str(&config, "app_id");
        let dispatch_permits = Arc::new(tokio::sync::Semaphore::new(IM_EVENT_DISPATCH_CONCURRENCY));
        let mut reconnect_attempt: u32 = 0;
        set_connection_state(&channel_id, "connecting");
        while !cancel.is_cancelled() && !shutdown.load(Ordering::Relaxed) {
            let ws_url_res = tokio::select! {
                _ = cancel.cancelled() => break,
                res = feishu_ws_url(&app_id, &app_secret) => res,
            };
            let ws_url = match ws_url_res {
                Ok(url) => url,
                Err(error) => {
                    tracing::warn!(channel_id = %channel_id, %error, "Feishu ws endpoint failed");
                    set_connection_state(&channel_id, "error");
                    let delay = im_ws_reconnect_backoff(
                        reconnect_attempt,
                        im_ws_jitter_seed(&channel_id, reconnect_attempt),
                    );
                    reconnect_attempt = reconnect_attempt.saturating_add(1);
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        _ = tokio::time::sleep(delay) => {}
                    }
                    continue;
                }
            };
            let connected = tokio::select! {
                _ = cancel.cancelled() => break,
                res = tokio::time::timeout(IM_WS_PING_INTERVAL, tokio_tungstenite::connect_async(&ws_url)) => res,
            };
            match connected {
                Ok(Ok((stream, _))) => {
                    reconnect_attempt = 0;
                    set_connection_state(&channel_id, "connected");
                    let (mut write, mut read) = stream.split();
                    let mut partials: HashMap<String, (i32, HashMap<i32, Vec<u8>>)> =
                        HashMap::new();
                    let mut liveness_tick = tokio::time::interval(IM_WS_PING_INTERVAL);
                    liveness_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    liveness_tick.tick().await;
                    let mut last_rx = Instant::now();
                    let mut ping_sent_at: Option<Instant> = None;
                    while !cancel.is_cancelled() && !shutdown.load(Ordering::Relaxed) {
                        tokio::select! {
                            _ = cancel.cancelled() => {
                                let _ = write.close().await;
                                break;
                            }
                            _ = liveness_tick.tick() => {
                                let now = Instant::now();
                                if im_ws_liveness_expired(
                                    last_rx,
                                    ping_sent_at,
                                    now,
                                    IM_WS_IDLE_TIMEOUT,
                                    IM_WS_PONG_TIMEOUT,
                                ) {
                                    tracing::warn!(channel_id = %channel_id, "Feishu ws liveness timeout; reconnecting");
                                    let _ = write.close().await;
                                    break;
                                }
                                if write.send(tungstenite::Message::Ping(Vec::new().into())).await.is_err() {
                                    break;
                                }
                                if ping_sent_at.is_none() {
                                    ping_sent_at = Some(now);
                                }
                            }
                            next_msg = read.next() => {
                                match next_msg {
                                    Some(Ok(tungstenite::Message::Binary(data))) => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                        let Ok(frame) = LarkFrame::decode(data.as_ref()) else {
                                            continue;
                                        };
                                        let frame_type = frame.header("type").unwrap_or("").to_string();
                                        if frame.method == 0 && frame_type == "ping" {
                                            let mut pong = frame.clone();
                                            pong.set_header("type", "pong");
                                            pong.payload = Vec::new();
                                            let mut buf = Vec::new();
                                            if pong.encode(&mut buf).is_ok()
                                                && write
                                                    .send(tungstenite::Message::Binary(buf.into()))
                                                    .await
                                                    .is_err()
                                            {
                                                break;
                                            }
                                        } else if frame.method == 1 && frame_type == "event" {
                                            let msg_id =
                                                frame.header("message_id").unwrap_or("").to_string();
                                            let sum = frame
                                                .header("sum")
                                                .and_then(|value| value.parse().ok())
                                                .unwrap_or(1);
                                            let seq = frame
                                                .header("seq")
                                                .and_then(|value| value.parse().ok())
                                                .unwrap_or(0);
                                            let full = if sum <= 1 {
                                                Some(frame.payload.clone())
                                            } else {
                                                if !partials.contains_key(&msg_id)
                                                    && partials.len() >= MAX_FEISHU_PARTIALS
                                                {
                                                    partials.clear();
                                                }
                                                let entry = partials
                                                    .entry(msg_id.clone())
                                                    .or_insert((sum, HashMap::new()));
                                                entry.1.insert(seq, frame.payload.clone());
                                                if entry.1.len() as i32 >= entry.0 {
                                                    let mut combined = Vec::new();
                                                    for index in 0..entry.0 {
                                                        if let Some(part) = entry.1.get(&index) {
                                                            combined.extend_from_slice(part);
                                                        }
                                                    }
                                                    partials.remove(&msg_id);
                                                    Some(combined)
                                                } else {
                                                    None
                                                }
                                            };
                                            if let Some(bytes) = full {
                                                let mut ack = frame.clone();
                                                ack.payload = br#"{"code":200}"#.to_vec();
                                                let mut buf = Vec::new();
                                                if ack.encode(&mut buf).is_ok()
                                                    && write
                                                        .send(tungstenite::Message::Binary(buf.into()))
                                                        .await
                                                        .is_err()
                                                {
                                                    break;
                                                }
                                                if let Ok(text) = std::str::from_utf8(&bytes)
                                                    && let Ok(event) = serde_json::from_str::<Value>(text)
                                                {
                                                    let permits = Arc::clone(&dispatch_permits);
                                                    let pool = pool.clone();
                                                    let conversations = conversations.clone();
                                                    let channel_id = channel_id.clone();
                                                    let config = config.clone();
                                                    let app_id = app_id.clone();
                                                    let app_secret = app_secret.clone();
                                                    tokio::spawn(async move {
                                                        let Ok(_permit) = permits.acquire_owned().await else {
                                                            return;
                                                        };
                                                        handle_feishu_event(
                                                            &pool,
                                                            &conversations,
                                                            &channel_id,
                                                            &config,
                                                            &app_id,
                                                            &app_secret,
                                                            &event,
                                                        )
                                                        .await;
                                                    });
                                                }
                                            }
                                        }
                                    }
                                    Some(Ok(tungstenite::Message::Ping(data))) => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                        if write.send(tungstenite::Message::Pong(data)).await.is_err() {
                                            break;
                                        }
                                    }
                                    Some(Ok(tungstenite::Message::Pong(_))) => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                    }
                                    Some(Ok(tungstenite::Message::Close(_))) | None => break,
                                    Some(Err(_)) => break,
                                    _ => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(Err(error)) => {
                    tracing::warn!(channel_id = %channel_id, %error, "Feishu ws connect failed");
                    set_connection_state(&channel_id, "error");
                }
                Err(_) => {
                    tracing::warn!(channel_id = %channel_id, "Feishu ws connect timed out");
                    set_connection_state(&channel_id, "error");
                }
            }
            if cancel.is_cancelled() || shutdown.load(Ordering::Relaxed) {
                break;
            }
            let delay = im_ws_reconnect_backoff(
                reconnect_attempt,
                im_ws_jitter_seed(&channel_id, reconnect_attempt),
            );
            reconnect_attempt = reconnect_attempt.saturating_add(1);
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(delay) => {}
            }
        }
        set_connection_state(&channel_id, "disconnected");
    })
}

pub(super) async fn handle_feishu_event(
    pool: &SqlitePool,
    conversations: &ConversationContext,
    channel_id: &str,
    config: &Value,
    app_id: &str,
    app_secret: &str,
    event: &Value,
) {
    if event.pointer("/header/event_type").and_then(Value::as_str) != Some("im.message.receive_v1")
    {
        return;
    }
    crate::pulse_connectors::spawn_feishu_inbound_pulse_bridge(
        pool.clone(),
        channel_id.to_string(),
        config.clone(),
        event.clone(),
    );
    if event
        .pointer("/event/message/message_type")
        .and_then(Value::as_str)
        != Some("text")
    {
        return;
    }
    let chat_type = event
        .pointer("/event/message/chat_type")
        .and_then(Value::as_str)
        .unwrap_or("p2p");
    let content = event
        .pointer("/event/message/content")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut text = serde_json::from_str::<Value>(content)
        .ok()
        .and_then(|value| {
            value
                .get("text")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        })
        .unwrap_or_default();
    if chat_type == "group" {
        let Some(mentions) = event
            .pointer("/event/message/mentions")
            .and_then(Value::as_array)
            .filter(|mentions| !mentions.is_empty())
        else {
            return;
        };
        let configured_bot_open_id = config
            .get("bot_open_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let addressed_bot = if let Some(bot_open_id) = configured_bot_open_id {
            mentions.iter().any(|mention| {
                mention
                    .pointer("/id/open_id")
                    .or_else(|| mention.get("open_id"))
                    .and_then(Value::as_str)
                    == Some(bot_open_id)
            })
        } else {
            let store = load_store().await.unwrap_or_default();
            let prefix = if store.command_prefix.trim().is_empty() {
                "/".to_string()
            } else {
                store.command_prefix
            };
            let trimmed_raw = text.trim_start();
            mentions.iter().any(|mention| {
                mention
                    .get("key")
                    .and_then(Value::as_str)
                    .is_some_and(|key| trimmed_raw.starts_with(key))
            }) || trimmed_raw.contains(&prefix)
        };
        if !addressed_bot {
            return;
        }
    }
    if let Some(mentions) = event
        .pointer("/event/message/mentions")
        .and_then(Value::as_array)
    {
        for mention in mentions {
            if let Some(key) = mention.get("key").and_then(Value::as_str) {
                text = text.replace(key, "");
            }
        }
    }
    let text = text.trim().to_string();
    if text.is_empty() {
        return;
    }
    let Some(chat_id) = event
        .pointer("/event/message/chat_id")
        .and_then(Value::as_str)
    else {
        return;
    };
    let sender_id = event
        .pointer("/event/sender/sender_id/open_id")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let message_id = event
        .pointer("/event/message/message_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let thread_id = event
        .pointer("/event/message/thread_id")
        .or_else(|| event.pointer("/event/message/root_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let inbound = InboundImMessage {
        platform: ImPlatform::Feishu,
        channel_id: channel_id.to_string(),
        chat_id: chat_id.to_string(),
        sender_id,
        sender_display_name: None,
        text,
        message_id,
        thread_id,
        message_type: Some(chat_type.to_string()),
        channel_config: config.clone(),
    };
    let reply = dispatch_inbound_im_reply(pool, conversations, &inbound)
        .await
        .text;
    if reply.is_empty() {
        return;
    }
    if let Ok(tenant) = feishu_tenant_token(app_id, app_secret).await {
        let content = json!({ "text": reply }).to_string();
        if let Ok(resp) = http_client()
            .post("https://open.feishu.cn/open-apis/im/v1/messages?receive_id_type=chat_id")
            .bearer_auth(tenant)
            .json(&json!({
                "receive_id": chat_id,
                "msg_type": "text",
                "content": content,
            }))
            .send()
            .await
        {
            crate::http_client::drain_response_body(resp).await;
        }
    }
}
