use super::*;

// Remote windows display the Host owner, while account authorization and
// automatic pairing settings belong to the Host's own desktop.
fn filter_remote_preferences(value: &mut serde_json::Value, writing: bool) {
    let Some(prefs) = value.as_object_mut() else {
        return;
    };
    prefs.remove("__account_token_v1");
    if writing {
        prefs.remove("__account_owner_v1");
        prefs.remove("__same_account_auto_connect_v1");
    } else if let Some(owner) = prefs.get_mut("__account_owner_v1") {
        if let Some(fields) = owner.as_object_mut() {
            fields
                .retain(|key, _| matches!(key.as_str(), "username" | "displayName" | "avatarUrl"));
        } else {
            *owner = serde_json::Value::Null;
        }
    }
}

#[test]
fn remote_preferences_keep_display_fields_and_protect_local_account() {
    let mut prefs = json!({
        "__account_token_v1": "test",
        "__account_owner_v1": {"username":"a","displayName":"A","userId":"private"},
        "__same_account_auto_connect_v1": true,
        "theme":"dark"
    });
    let mut update = prefs.clone();
    filter_remote_preferences(&mut prefs, false);
    assert!(prefs.get("__account_token_v1").is_none());
    assert_eq!(
        prefs["__account_owner_v1"],
        json!({"username":"a","displayName":"A"})
    );
    filter_remote_preferences(&mut update, true);
    assert_eq!(update, json!({"theme":"dark"}));
}

/// Unified command dispatch handling principal authorization and write-command idempotency
/// across all authenticated callers with zero drift.
pub(crate) async fn execute_authenticated_command<R>(
    state: &ServerState<R>,
    credential: &AuthenticatedCredential,
    command: &str,
    operation_id: OperationId,
    args: serde_json::Value,
) -> Result<remote_protocol::CommandResponse<serde_json::Value>, ErrorEnvelope>
where
    R: ConversationRepository + Send + Sync + 'static,
{
    if crate::SqliteIdempotencyLedger::is_write_command(command)
        && let Some(ledger) = state.idempotency_ledger.as_ref()
        && let Ok(Some(cached)) = ledger
            .lookup(&credential.credential_id, operation_id, command)
            .await
    {
        return Ok(cached);
    }

    let remote_preferences = !credential.is_host_console_owner()
        && matches!(
            command,
            "get_frontend_preferences" | "update_frontend_preferences"
        );
    let mut args = args;
    if remote_preferences && let Some(prefs) = args.get_mut("preferences") {
        filter_remote_preferences(prefs, true);
    }
    let principal = credential.principal();
    let mut response = state
        .commands
        .execute_name(&principal, command, operation_id, args)
        .await?;
    if remote_preferences {
        filter_remote_preferences(&mut response.data, false);
    }

    if crate::SqliteIdempotencyLedger::is_write_command(command)
        && let Some(ledger) = state.idempotency_ledger.as_ref()
    {
        let _ = ledger
            .record(&credential.credential_id, operation_id, command, &response)
            .await;
    }

    Ok(response)
}

pub(super) async fn application_call<R>(
    State(state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    Path(command): Path<String>,
    Json(request): Json<CommandRequest<serde_json::Value>>,
) -> Response
where
    R: ConversationRepository + Send + Sync + 'static,
{
    match execute_authenticated_command(
        &state,
        &credential,
        &command,
        request.operation_id,
        request.args,
    )
    .await
    {
        Ok(response) => {
            let mut http_response = Json(response).into_response();
            if let Ok(value) = HeaderValue::from_str(&state.incarnation) {
                http_response
                    .headers_mut()
                    .insert("x-dimo-incarnation", value);
            }
            http_response
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn health<R>(State(state): State<Arc<ServerState<R>>>) -> Json<serde_json::Value>
where
    R: Send + Sync + 'static,
{
    let mut body = json!({
        "status": "ok",
        "version": state.config.server_version,
        "release": !cfg!(debug_assertions),
        "e2ee": true,
        "dual_mode": true,
        "incarnation": state.incarnation.as_ref(),
        "host_identity_pubkey": crate::host::connectivity::host_identity::global_host_identity().public_key_b64url(),
    });
    if !state.config.host_id.is_empty() {
        body["host_id"] = json!(state.config.host_id);
    }
    if let Some(name) = utils::net::local_hostname() {
        body["name"] = json!(name);
    }
    let fallback_host_id =
        (!state.config.host_id.is_empty()).then_some(state.config.host_id.as_str());
    body["fingerprint"] = json!(utils::assets::machine_fingerprint(fallback_host_id));
    Json(body)
}

pub(super) async fn capabilities<R>(
    State(state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    headers: HeaderMap,
) -> Response {
    if let Some(requested) = headers
        .get("x-dimo-protocol-version")
        .and_then(|value| value.to_str().ok())
    {
        let requested_major = requested
            .split_once('.')
            .map_or(requested, |(major, _)| major);
        let supported = remote_protocol::PROTOCOL_VERSION;
        let supported_major = supported
            .split_once('.')
            .map_or(supported, |(major, _)| major);
        if requested_major != supported_major {
            return (
                StatusCode::CONFLICT,
                Json(
                    ErrorEnvelope::new(
                        ErrorCode::Conflict,
                        format!(
                            "protocol major {requested_major} is incompatible with {supported}"
                        ),
                        false,
                        OperationId::new(),
                    )
                    .with_details(json!({ "supported_protocol": supported })),
                ),
            )
                .into_response();
        }
    }
    let mut capabilities = state.capabilities.clone();
    capabilities.reachability = live_reachability(&capabilities.reachability).await;
    capabilities
        .capabilities
        .retain(|capability| credential.grants_capability(capability.as_str()));
    Json(capabilities).into_response()
}

pub(super) fn extract_client_ip(
    headers: &HeaderMap,
    listen_addr: std::net::SocketAddr,
) -> Option<String> {
    if let Some(forwarded) = headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
    {
        for candidate in forwarded.split(',') {
            let trimmed = candidate.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    if let Some(real_ip) = headers
        .get("x-real-ip")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Some(real_ip.to_owned());
    }
    if let Some(host_header) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    {
        let (host, _) = split_host_header(host_header.trim(), listen_addr.port());
        if is_loopback_host(&host) {
            return Some("127.0.0.1".to_owned());
        }
    }
    if listen_addr.ip().is_loopback() {
        return Some("127.0.0.1".to_owned());
    }
    None
}

pub(super) type DeviceConnRecordMap =
    std::collections::HashMap<(DeviceId, Option<String>), std::time::Instant>;

pub(super) static RECENT_DEVICE_CONN_RECORD: OnceLock<RwLock<DeviceConnRecordMap>> =
    OnceLock::new();

pub(super) fn should_record_device_connection(device_id: DeviceId, ip: Option<&str>) -> bool {
    let map_lock =
        RECENT_DEVICE_CONN_RECORD.get_or_init(|| RwLock::new(std::collections::HashMap::new()));
    let key = (device_id, ip.map(ToOwned::to_owned));
    let now = std::time::Instant::now();
    if let Ok(guard) = map_lock.read()
        && let Some(last) = guard.get(&key)
        && now.duration_since(*last) < std::time::Duration::from_secs(60)
    {
        return false;
    }
    if let Ok(mut guard) = map_lock.write() {
        guard.insert(key, now);
    }
    true
}

pub(super) fn unauthorized_response(message: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(ErrorEnvelope::new(
            ErrorCode::Unauthorized,
            message,
            false,
            OperationId::new(),
        )),
    )
        .into_response()
}

pub(super) async fn record_authenticated_device<R>(
    state: &ServerState<R>,
    credential: &AuthenticatedCredential,
    headers: &HeaderMap,
) {
    if let Some(device_id) = credential.device_id {
        let ip_address = extract_client_ip(headers, state.config.listen_addr);
        if should_record_device_connection(device_id, ip_address.as_deref()) {
            let _ = state
                .auth
                .record_device_connection(device_id, None, ip_address.as_deref())
                .await;
        }
    }
}

pub(crate) async fn require_token<R>(
    State(state): State<Arc<ServerState<R>>>,
    mut request: Request,
    next: Next,
) -> Response {
    let ws_protocols = request
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned);

    if request.uri().path() == "/ws"
        && let Some(ticket) = ws_protocols
            .as_deref()
            .and_then(crate::ws_ticket::ws_ticket_from_protocols)
    {
        let presented_e2ee_session = ws_protocols
            .as_deref()
            .and_then(crate::ws_ticket::ws_e2ee_session_from_protocols);
        let Ok(credential) = state.ws_tickets.consume_credential(
            &ticket,
            presented_e2ee_session.as_deref(),
            crate::ws_ticket::now_ms(),
        ) else {
            return unauthorized_response("invalid, expired, or mismatched WebSocket ticket");
        };
        match state.is_credential_active(&credential).await {
            Ok(true) => {
                record_authenticated_device(&state, &credential, request.headers()).await;
                request.extensions_mut().insert(credential);
                return next.run(request).await;
            }
            Ok(false) => return unauthorized_response("credential is no longer active"),
            Err(error) => return auth_error_response(error),
        }
    }

    let candidate = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(bearer_token)
        .or_else(|| ws_protocols.as_deref().and_then(ws_token_from_protocols));
    if let Some(candidate) = candidate {
        match state
            .authenticate_bearer_token(&candidate, request.headers())
            .await
        {
            Ok(Some(credential)) => {
                record_authenticated_device(&state, &credential, request.headers()).await;
                request.extensions_mut().insert(credential);
                return next.run(request).await;
            }
            Ok(None) => {}
            Err(error) => return auth_error_response(error),
        }
    }

    unauthorized_response("invalid or missing bearer token")
}

pub(super) async fn issue_ws_ticket<R>(
    State(state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let request = match crate::ws_ticket::parse_ws_ticket_request(&body) {
        Ok(request) => request,
        Err(message) => return bad_request(&message),
    };
    let e2ee_session_id = crate::ws_ticket::resolve_requested_e2ee_session_id(&request, &headers);
    let issued = state.ws_tickets.issue_with_credential(
        credential,
        e2ee_session_id,
        crate::ws_ticket::now_ms(),
    );
    Json(issued).into_response()
}

pub(super) async fn create_pairing<R>(
    State(state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    Json(request): Json<CreatePairingRequest>,
) -> Response {
    let preset = request
        .preset
        .unwrap_or(DevicePermissionPreset::Workstation);
    match state.auth.create_pairing(&credential, request).await {
        Ok(challenge) => {
            let expires_at_unix = chrono::DateTime::parse_from_rfc3339(&challenge.expires_at)
                .ok()
                .map(|dt| dt.timestamp());
            let payload = PairingInvitationPayload::from_challenge(
                state.config.host_id.clone(),
                preset,
                &challenge,
                live_reachability(&state.config.reachability).await,
            )
            .with_host_identity_pubkey(
                crate::host::connectivity::host_identity::global_host_identity()
                    .public_key_b64url(),
            );
            let issued = IssuedPairingInvitation::from_payload(challenge, payload);
            if !cfg!(test) {
                let (code, host_id) = (issued.connection_code.clone(), issued.host_id.clone());
                tokio::spawn(async move {
                    crate::desktop::host_tunnel::publish_pairing_code_beacon(
                        &code,
                        &host_id,
                        expires_at_unix,
                    )
                    .await;
                });
            }
            (StatusCode::CREATED, Json(issued)).into_response()
        }
        Err(error) => auth_error_response(error),
    }
}

pub(super) async fn redeem_pairing<R>(
    State(state): State<Arc<ServerState<R>>>,
    headers: HeaderMap,
    Json(request): Json<RedeemPairingRequest>,
) -> Response {
    let device_name = request.device_name.clone();
    match state.auth.redeem_pairing(request).await {
        Ok(credential) => {
            let preset = crate::auth::infer_preset(&credential.scopes);
            let user_agent = headers
                .get(header::USER_AGENT)
                .and_then(|value| value.to_str().ok());
            let has_origin = headers.contains_key(header::ORIGIN);
            let client_kind =
                crate::auth::infer_client_kind(&device_name, preset, user_agent, has_origin);
            let ip_address = extract_client_ip(&headers, state.config.listen_addr);
            let _ = state
                .auth
                .record_device_connection(
                    credential.device_id,
                    Some(&client_kind),
                    ip_address.as_deref(),
                )
                .await;
            (StatusCode::CREATED, Json(credential)).into_response()
        }
        Err(error) => auth_error_response(error),
    }
}

pub(super) async fn revoke_device<R>(
    State(state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    Path(device_id): Path<String>,
) -> Response {
    let device_id = match device_id.parse::<DeviceId>() {
        Ok(device_id) => device_id,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(ErrorEnvelope::new(
                    ErrorCode::BadRequest,
                    "device id is invalid",
                    false,
                    OperationId::new(),
                )),
            )
                .into_response();
        }
    };
    match state.auth.revoke_device(&credential, device_id).await {
        Ok(response) => {
            state.events.notify_credential_revoked();
            Json(response).into_response()
        }
        Err(error) => auth_error_response(error),
    }
}

pub(super) async fn create_connect_request<R>(
    State(state): State<Arc<ServerState<R>>>,
    headers: HeaderMap,
    Json(request): Json<CreateDeviceConnectRequest>,
) -> Response {
    let ip_address = extract_client_ip(&headers, state.config.listen_addr);
    let (account_display_name, auto_approve) = match request
        .account_token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        Some(token) => match crate::account_link::verify_same_account(
            &utils::assets::settings_path(),
            crate::account_link::site_resolver(),
            token,
        )
        .await
        {
            Ok(verified) => (Some(verified.identity.display_name), verified.auto_approve),
            Err(error) => return account_link_error_response(&error),
        },
        None => (None, false),
    };
    match state
        .auth
        .create_connect_request(
            &state.config.host_id,
            request,
            ip_address.as_deref(),
            account_display_name.as_deref(),
            auto_approve,
        )
        .await
    {
        Ok(response) => (StatusCode::CREATED, Json(response)).into_response(),
        Err(error) => auth_error_response(error),
    }
}

pub(super) async fn poll_connect_request<R>(
    State(state): State<Arc<ServerState<R>>>,
    Path(request_id): Path<String>,
) -> Response {
    let Ok(request_id) = request_id.parse::<PairingId>() else {
        return bad_request("connect request id is invalid");
    };
    match state
        .auth
        .poll_connect_request(&state.config.host_id, request_id)
        .await
    {
        Ok(response) => Json(response).into_response(),
        Err(error) => auth_error_response(error),
    }
}

pub(super) async fn list_connect_requests<R>(
    State(state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
) -> Response {
    match state.auth.list_connect_requests(&credential).await {
        Ok(items) => Json(items).into_response(),
        Err(error) => auth_error_response(error),
    }
}

pub(super) async fn approve_connect_request<R>(
    State(state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    Path(request_id): Path<String>,
) -> Response {
    respond_connect_request_inner(&state, &credential, &request_id, true).await
}

pub(super) async fn reject_connect_request<R>(
    State(state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    Path(request_id): Path<String>,
) -> Response {
    respond_connect_request_inner(&state, &credential, &request_id, false).await
}

pub(super) async fn respond_connect_request_inner<R>(
    state: &ServerState<R>,
    credential: &AuthenticatedCredential,
    raw_request_id: &str,
    approve: bool,
) -> Response {
    let Ok(request_id) = raw_request_id.parse::<PairingId>() else {
        return bad_request("connect request id is invalid");
    };
    match state
        .auth
        .respond_connect_request(credential, request_id, approve)
        .await
    {
        Ok(()) => Json(json!({
            "request_id": request_id,
            "approved": approve,
        }))
        .into_response(),
        Err(error) => auth_error_response(error),
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub(super) struct OfflineQuery {
    #[serde(default)]
    pub(super) after_sequence: i64,
}

pub(super) async fn offline_conversation<R>(
    State(state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    Path(conversation_id): Path<String>,
    Query(query): Query<OfflineQuery>,
) -> Response
where
    R: ConversationRepository + Send + Sync + 'static,
{
    let conversation_id = match ConversationId::parse(&conversation_id) {
        Ok(conversation_id) => conversation_id,
        Err(_) => return bad_request("conversation id is invalid"),
    };
    if query.after_sequence < 0 {
        return bad_request("after_sequence must be non-negative");
    }
    match state
        .core
        .offline_conversation_cache(
            &credential.principal(),
            conversation_id,
            query.after_sequence,
        )
        .await
    {
        Ok(cache) => Json(cache).into_response(),
        Err(error) => application_error_response(error.into_envelope()),
    }
}

pub(super) async fn notification_summary<R>(
    State(state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    Path(conversation_id): Path<String>,
) -> Response
where
    R: ConversationRepository + Send + Sync + 'static,
{
    let conversation_id = match ConversationId::parse(&conversation_id) {
        Ok(conversation_id) => conversation_id,
        Err(_) => return bad_request("conversation id is invalid"),
    };
    match state
        .core
        .terminal_notification_summary(&credential.principal(), conversation_id)
        .await
    {
        Ok(summary) => Json(summary).into_response(),
        Err(error) => application_error_response(error.into_envelope()),
    }
}

pub(super) async fn terminal_output<R>(
    State(state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    Path(session_id): Path<uuid::Uuid>,
) -> Response
where
    R: ConversationRepository + Send + Sync + 'static,
{
    if !credential.grants_capability("workspace.terminal") {
        return (
            StatusCode::FORBIDDEN,
            Json(ErrorEnvelope::new(
                ErrorCode::Forbidden,
                "credential does not grant workspace.terminal",
                false,
                OperationId::new(),
            )),
        )
            .into_response();
    }
    if !state.pty.session_exists(&session_id) {
        return (
            StatusCode::NOT_FOUND,
            Json(ErrorEnvelope::new(
                ErrorCode::NotFound,
                format!("terminal {session_id} was not found"),
                false,
                OperationId::new(),
            )),
        )
            .into_response();
    }
    let Ok(receiver) = state.pty.subscribe_output(session_id).await else {
        return (
            StatusCode::NOT_FOUND,
            Json(ErrorEnvelope::new(
                ErrorCode::NotFound,
                format!("terminal {session_id} was not found"),
                false,
                OperationId::new(),
            )),
        )
            .into_response();
    };
    let stream = futures::stream::unfold(receiver, |mut receiver| async move {
        let chunk = receiver.recv().await?;
        let encoded =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &chunk.data);
        Some((
            Ok::<_, std::convert::Infallible>(axum::response::sse::Event::default().data(encoded)),
            receiver,
        ))
    });
    axum::response::Sse::new(stream).into_response()
}

pub(super) fn bad_request(message: &str) -> Response {
    application_error_response(ErrorEnvelope::new(
        ErrorCode::BadRequest,
        message,
        false,
        OperationId::new(),
    ))
}

pub(crate) fn application_error_response(error: ErrorEnvelope) -> Response {
    (status_for_error_code(error.code), Json(error)).into_response()
}

pub(super) fn status_for_error_code(code: ErrorCode) -> StatusCode {
    match code {
        ErrorCode::BadRequest => StatusCode::BAD_REQUEST,
        ErrorCode::Unauthorized => StatusCode::UNAUTHORIZED,
        ErrorCode::Forbidden => StatusCode::FORBIDDEN,
        ErrorCode::NotFound => StatusCode::NOT_FOUND,
        ErrorCode::Conflict => StatusCode::CONFLICT,
        ErrorCode::CapabilityUnavailable => StatusCode::NOT_IMPLEMENTED,
        ErrorCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

pub(super) fn account_link_error_response(
    error: &crate::account_link::AccountLinkError,
) -> Response {
    use crate::account_link::AccountLinkError;
    let (status, code) = match error {
        AccountLinkError::Mismatch => (StatusCode::FORBIDDEN, ErrorCode::Forbidden),
        AccountLinkError::InvalidToken => (StatusCode::UNAUTHORIZED, ErrorCode::Unauthorized),
        AccountLinkError::HostSignedOut => (StatusCode::CONFLICT, ErrorCode::Conflict),
        AccountLinkError::Unavailable => (
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::CapabilityUnavailable,
        ),
    };
    let envelope = ErrorEnvelope::new(
        code,
        error.to_string(),
        matches!(error, AccountLinkError::Unavailable),
        OperationId::new(),
    )
    .with_details(json!({ "reason": error.reason() }));
    (status, Json(envelope)).into_response()
}

pub(super) fn auth_error_response(error: AuthStoreError) -> Response {
    let mut existing_mobile_device: Option<(String, String)> = None;
    let reason = match &error {
        AuthStoreError::InvalidScope => Some("invalid_device_scope"),
        AuthStoreError::InvalidPairing => Some("invalid_pairing"),
        AuthStoreError::PairingExpired => Some("pairing_expired"),
        AuthStoreError::PairingRedeemed => Some("pairing_redeemed"),
        AuthStoreError::InvalidDeviceName => Some("invalid_device_name"),
        AuthStoreError::InvalidPublicKey => Some("invalid_public_key"),
        AuthStoreError::InvalidChannelBindingSignature => Some("invalid_channel_binding_signature"),
        AuthStoreError::ChannelBindingRecipientMismatch => {
            Some("channel_binding_recipient_mismatch")
        }
        AuthStoreError::ChannelBindingTimestampSkew => Some("channel_binding_timestamp_skew"),
        AuthStoreError::ChannelBindingReplay => Some("channel_binding_replay"),
        AuthStoreError::DeviceNotFound => Some("device_not_found"),
        AuthStoreError::Forbidden => Some("credential_scope_forbidden"),
        AuthStoreError::PairingUnavailable => Some("pairing_unavailable"),
        AuthStoreError::MobileDeviceConflict {
            existing_device_id,
            existing_device_name,
        } => {
            existing_mobile_device =
                Some((existing_device_id.to_string(), existing_device_name.clone()));
            Some("mobile_device_conflict")
        }
        AuthStoreError::Database(_) => None,
    };
    let (status, code, message) = match error {
        AuthStoreError::InvalidScope
        | AuthStoreError::InvalidDeviceName
        | AuthStoreError::InvalidPublicKey => (
            StatusCode::BAD_REQUEST,
            ErrorCode::BadRequest,
            error.to_string(),
        ),
        AuthStoreError::InvalidPairing
        | AuthStoreError::InvalidChannelBindingSignature
        | AuthStoreError::ChannelBindingRecipientMismatch
        | AuthStoreError::ChannelBindingTimestampSkew => (
            StatusCode::UNAUTHORIZED,
            ErrorCode::Unauthorized,
            error.to_string(),
        ),
        AuthStoreError::PairingExpired
        | AuthStoreError::PairingRedeemed
        | AuthStoreError::ChannelBindingReplay
        | AuthStoreError::MobileDeviceConflict { .. } => {
            (StatusCode::CONFLICT, ErrorCode::Conflict, error.to_string())
        }
        AuthStoreError::DeviceNotFound => (
            StatusCode::NOT_FOUND,
            ErrorCode::NotFound,
            error.to_string(),
        ),
        AuthStoreError::Forbidden => (
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            error.to_string(),
        ),
        AuthStoreError::PairingUnavailable => (
            StatusCode::NOT_IMPLEMENTED,
            ErrorCode::CapabilityUnavailable,
            error.to_string(),
        ),
        AuthStoreError::Database(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            "authentication store failed".to_owned(),
        ),
    };
    let mut envelope = ErrorEnvelope::new(code, message, false, OperationId::new());
    if let Some((existing_id, existing_name)) = existing_mobile_device {
        envelope = envelope.with_details(json!({
            "reason": "mobile_device_conflict",
            "existing_device_id": existing_id,
            "existing_device_name": existing_name,
        }));
    } else if let Some(reason) = reason {
        envelope = envelope.with_details(json!({ "reason": reason }));
    }
    (status, Json(envelope)).into_response()
}

pub(super) fn ws_token_from_protocols(protocols: &str) -> Option<String> {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

    protocols
        .split(',')
        .map(str::trim)
        .find_map(|protocol| protocol.strip_prefix("dimo.token."))
        .and_then(|encoded| URL_SAFE_NO_PAD.decode(encoded).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
}
