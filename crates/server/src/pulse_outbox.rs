//! Transactional `pulse_outbox` delivery worker (`EmitEvent`, `WebhookPost`, `ReplyChannel`,
//! and user-interaction channel mirrors) with exponential retry backoff and hop-count guards.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    str::FromStr,
    time::Duration,
};

use api_types::{
    bot_v2::{ConnectorBindingKind, ConnectorOwnerKind},
    pulse::{
        EventActor, EventEnvelope, EventSourceKind, EventSourceMeta, EventTrace, EventTrustLevel,
    },
};
use chrono::Utc;
use conversations::collaboration;
use db::models::{
    bot_v2::{BotConnectorBindingDb, ensure_bot_v2_schema},
    pulse::{PulseOutboxRecord, ensure_pulse_schema},
};
use serde_json::{Value, json};
use services::vault::CredentialVault;
use sqlx::SqlitePool;
use url::Url;
use utils::secret_scanner::SecretScanner;
use uuid::Uuid;

use crate::{
    COLLABORATION_SPACE_CHANGED_EVENT,
    chat_notify::{
        self, HttpImReactionAdapter, ImAckHandle, ImAckRequest, ImPlatform, ImReactionAdapter,
        ImReplyPayload, ImReplyTarget, NeedsYouImNotification,
    },
    domains::ServerApplicationDomains,
    pulse_runtime::ensure_sdk_source_exists,
};

/// Maximum cascade hop count permitted for derived `OutboxActionKind::EmitEvent` deliveries.
const MAX_OUTBOX_DERIVED_HOP_COUNT: u32 = 4;

/// Maximum delivery attempts before an outbox row is permanently marked failed.
const MAX_OUTBOX_DELIVERY_ATTEMPTS: u32 = 8;

fn is_forbidden_ipv4(ip: Ipv4Addr, allow_loopback: bool) -> bool {
    let octets = ip.octets();
    if ip.is_loopback() || octets[0] == 127 {
        return !allow_loopback;
    }
    octets[0] == 0
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        // CGNAT 100.64.0.0/10
        || (octets[0] == 100 && (octets[1] & 0xc0) == 64)
        // IETF protocol assignments 192.0.0.0/24
        || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
        // Benchmarking 198.18.0.0/15
        || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19))
        // Reserved 240.0.0.0/4
        || octets[0] >= 240
}

pub(crate) fn is_forbidden_ip(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4, allow_loopback),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_forbidden_ipv4(mapped, allow_loopback);
            }
            if v6.is_loopback() {
                return !allow_loopback;
            }
            let seg = v6.segments();
            // Deprecated IPv4-compatible `::/96` embeds raw IPv4 in low 32 bits
            if seg[0] == 0
                && seg[1] == 0
                && seg[2] == 0
                && seg[3] == 0
                && seg[4] == 0
                && seg[5] == 0
            {
                if let Some(compat) = v6.to_ipv4() {
                    return is_forbidden_ipv4(compat, allow_loopback);
                }
                return true;
            }
            v6.is_unspecified()
                || v6.is_multicast()
                // ULA fc00::/7
                || (seg[0] & 0xfe00) == 0xfc00
                // Link-local fe80::/10
                || (seg[0] & 0xffc0) == 0xfe80
                // Deprecated site-local fec0::/10
                || (seg[0] & 0xffc0) == 0xfec0
                // Documentation 2001:db8::/32
                || (seg[0] == 0x2001 && seg[1] == 0x0db8)
        }
    }
}

fn validate_outbound_url_syntax(
    raw_url: &str,
    allow_loopback: bool,
) -> Result<(Url, String, u16), String> {
    let parsed = Url::parse(raw_url.trim())
        .map_err(|err| format!("invalid outbound URL `{raw_url}`: {err}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "outbound URL `{raw_url}` uses unsupported scheme `{other}`"
            ));
        }
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(format!(
            "outbound URL `{raw_url}` must not embed credentials"
        ));
    }
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| format!("outbound URL `{raw_url}` has no valid port"))?;
    let host_str = parsed
        .host_str()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .ok_or_else(|| format!("outbound URL `{raw_url}` has no valid host"))?;
    let clean_host = host_str.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = clean_host.parse::<IpAddr>()
        && is_forbidden_ip(ip, allow_loopback)
    {
        return Err(format!(
            "outbound URL `{raw_url}` targets forbidden internal IP `{ip}`"
        ));
    }
    if !allow_loopback {
        let lower = clean_host.to_ascii_lowercase();
        if lower == "localhost" || lower.ends_with(".localhost") || lower.ends_with(".local") {
            return Err(format!(
                "outbound URL `{raw_url}` targets forbidden local host `{clean_host}`"
            ));
        }
    }
    let host = clean_host.to_string();
    Ok((parsed, host, port))
}

pub(crate) async fn build_safe_outbound_client(
    raw_url: &str,
    allow_loopback: bool,
    timeout: Duration,
    user_agent: Option<&str>,
) -> Result<reqwest::Client, String> {
    let (_url, host, port) = validate_outbound_url_syntax(raw_url, allow_loopback)?;
    let addrs: Vec<SocketAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|err| format!("DNS resolution failed for outbound host `{host}`: {err}"))?
            .collect()
    };
    if addrs.is_empty() {
        return Err(format!(
            "DNS resolution returned no addresses for outbound host `{host}`"
        ));
    }
    for addr in &addrs {
        if is_forbidden_ip(addr.ip(), allow_loopback) {
            return Err(format!(
                "outbound host `{host}` resolved to forbidden internal IP `{}`",
                addr.ip()
            ));
        }
    }
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let mut builder = reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&host, &addrs);
    if let Some(ua) = user_agent {
        builder = builder.user_agent(ua);
    }
    builder
        .build()
        .map_err(|err| format!("failed to build safe outbound HTTP client: {err}"))
}

impl ServerApplicationDomains {
    /// Claims and delivers all due `pulse_outbox` rows (`status IN ('pending', 'failed')`).
    pub(crate) async fn drain_pulse_outbox(&self) {
        if ensure_pulse_schema(&self.pool).await.is_err() {
            return;
        }
        let store = self.pulse_engine.store();

        for _round in 0..8 {
            let now = Utc::now();
            let now_iso = now.to_rfc3339();
            let claimed = match store.claim_due_outbox(&now_iso, 32).await {
                Ok(rows) if !rows.is_empty() => rows,
                _ => break,
            };

            for record in claimed {
                self.deliver_outbox_record(&record, now).await;
            }
        }
    }

    async fn deliver_outbox_record(&self, record: &PulseOutboxRecord, now: chrono::DateTime<Utc>) {
        let store = self.pulse_engine.store();
        let now_iso = now.to_rfc3339();

        let result = match record.target_kind.as_str() {
            "emit_event" => self.deliver_outbox_emit_event(record, now).await,
            "feishu_webhook" => self.deliver_outbox_feishu_webhook(record).await,
            "github_comment" => self.deliver_outbox_github_comment(record).await,
            "webhook_post" => self.deliver_outbox_webhook_post(record).await,
            "reply_channel" | "user_interaction_mirror" | "im_reaction_ack" => {
                self.deliver_outbox_reply_channel(record).await
            }
            other => Err(format!("unsupported pulse_outbox target_kind `{other}`")),
        };

        let rule_id = record
            .payload
            .get("ruleId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        match result {
            Ok(()) => {
                let _ = store.mark_outbox_delivered(&record.id, &now_iso).await;
                if let Some(rid) = rule_id {
                    let dest = extract_outbox_destination(&record.payload);
                    let summary = format!("Delivered {} to {}", record.target_kind, dest);
                    let _ = store
                        .record_rule_task_run(rid, "succeeded", &summary, &now_iso)
                        .await;
                }
            }
            Err(err_msg) => {
                let redacted_err = SecretScanner::redact_text(&err_msg, &[]);
                let retry_at = if record.attempts < MAX_OUTBOX_DELIVERY_ATTEMPTS {
                    let backoff_exponent = record.attempts.saturating_sub(1).min(10);
                    let delay_secs = 30_i64.saturating_mul(2_i64.saturating_pow(backoff_exponent));
                    Some((now + chrono::Duration::seconds(delay_secs)).to_rfc3339())
                } else {
                    None
                };
                let _ = store
                    .mark_outbox_failed(&record.id, &redacted_err, retry_at.as_deref(), &now_iso)
                    .await;
                if let Some(rid) = rule_id {
                    let _ = store
                        .record_rule_task_run(rid, "failed", &redacted_err, &now_iso)
                        .await;
                }
            }
        }
        self.emit_pulse_deck_changed();
    }

    async fn deliver_outbox_emit_event(
        &self,
        record: &PulseOutboxRecord,
        now: chrono::DateTime<Utc>,
    ) -> Result<(), String> {
        let now_iso = now.to_rfc3339();
        let event_type = record
            .payload
            .get("eventType")
            .or_else(|| record.payload.get("event_type"))
            .or_else(|| record.payload.get("target"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("pulse.outbox.emitted")
            .to_string();

        let inner_payload = record
            .payload
            .get("payload")
            .cloned()
            .unwrap_or_else(|| record.payload.clone());

        let thread_key = record
            .payload
            .get("threadKey")
            .or_else(|| record.payload.get("thread_key"))
            .and_then(Value::as_str)
            .or_else(|| {
                inner_payload
                    .get("threadKey")
                    .or_else(|| inner_payload.get("thread_key"))
                    .and_then(Value::as_str)
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let parent_hop_count = record
            .payload
            .get("parentHopCount")
            .or_else(|| record.payload.get("hopCount"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        let hop_count = parent_hop_count.saturating_add(1);
        if hop_count > MAX_OUTBOX_DERIVED_HOP_COUNT {
            tracing::warn!(
                outbox_id = %record.id,
                event_type = %event_type,
                hop_count,
                max_hops = MAX_OUTBOX_DERIVED_HOP_COUNT,
                "dropping derived outbox event exceeding anti-storm hop ceiling"
            );
            return Ok(());
        }

        let event_id = Uuid::new_v4().to_string();
        let root_event_id = record
            .payload
            .get("rootEventId")
            .or_else(|| record.payload.get("root_event_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| event_id.clone());

        let parent_run_id = record
            .payload
            .get("workflowRunId")
            .and_then(Value::as_str)
            .map(str::to_string);

        let derived = EventEnvelope {
            event_id,
            delivery_id: format!("outbox:{}", record.dedupe_key),
            source: EventSourceMeta {
                kind: EventSourceKind::SdkCustom,
                instance_id: "outbox:internal".to_string(),
                trust_level: EventTrustLevel::TrustedInternal,
            },
            event_type,
            occurred_at: now_iso.clone(),
            actor: EventActor {
                id: "pulse:outbox".to_string(),
                display_name: Some("Pulse Outbox".to_string()),
                roles: Vec::new(),
                is_bot: false,
                is_self: false,
            },
            thread_key,
            correlations: Vec::new(),
            reply_channels: Vec::new(),
            trace: EventTrace {
                root_event_id,
                parent_run_id,
                hop_count,
            },
            payload: inner_payload,
        };

        ensure_sdk_source_exists(&self.pulse_engine, "outbox:internal", &now_iso)
            .await
            .map_err(|err| err.to_string())?;

        let outcome = self
            .pulse_engine
            .ingest_event(derived.clone(), now)
            .await
            .map_err(|err| err.to_string())?;

        if !outcome.duplicate_delivery && outcome.rejected_reason.is_none() {
            self.resume_waiting_workflows(&derived).await;
            Box::pin(self.execute_pulse_dispatch_plan(&outcome.dispatch_plan)).await;
            self.emit_pulse_deck_changed();
        }
        Ok(())
    }

    async fn deliver_outbox_feishu_webhook(
        &self,
        record: &PulseOutboxRecord,
    ) -> Result<(), String> {
        let destination = extract_outbox_destination(&record.payload);
        if !destination.starts_with("http://") && !destination.starts_with("https://") {
            return Err(format!(
                "feishu_webhook destination `{destination}` must be an http(s) URL"
            ));
        }
        let client = build_safe_outbound_client(
            &destination,
            self.allow_loopback_outbox,
            Duration::from_secs(5),
            None,
        )
        .await?;
        let headers = extract_outbox_headers(&record.payload);
        let rendered_text = record
            .payload
            .get("renderedText")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| extract_outbox_message_content(&record.payload));

        let body = match serde_json::from_str::<Value>(&rendered_text) {
            Ok(Value::Object(map)) if map.contains_key("msg_type") => Value::Object(map),
            _ => json!({
                "msg_type": "text",
                "content": { "text": rendered_text },
            }),
        };

        let mut req = client
            .post(&destination)
            .header(reqwest::header::CONTENT_TYPE, "application/json");
        for (k, v) in &headers {
            req = req.header(k.as_str(), v.as_str());
        }

        let response = req
            .json(&body)
            .send()
            .await
            .map_err(|err| format!("feishu_webhook POST `{destination}` failed: {err}"))?;
        let status = response.status();
        let resp_text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!(
                "feishu_webhook POST `{destination}` returned HTTP {status}: {resp_text}"
            ));
        }
        if let Ok(resp_json) = serde_json::from_str::<Value>(&resp_text)
            && let Some(code) = resp_json
                .get("code")
                .or_else(|| resp_json.get("StatusCode"))
                .and_then(Value::as_i64)
            && code != 0
        {
            let msg = resp_json
                .get("msg")
                .or_else(|| resp_json.get("StatusMessage"))
                .and_then(Value::as_str)
                .unwrap_or(resp_text.as_str());
            return Err(format!(
                "feishu_webhook `{destination}` returned code {code}: {msg}"
            ));
        }
        Ok(())
    }

    async fn deliver_outbox_github_comment(
        &self,
        record: &PulseOutboxRecord,
    ) -> Result<(), String> {
        let destination = extract_outbox_destination(&record.payload);
        self.deliver_outbox_github_comment_to(record, &destination)
            .await
    }

    async fn deliver_outbox_github_comment_to(
        &self,
        record: &PulseOutboxRecord,
        destination: &str,
    ) -> Result<(), String> {
        let headers = extract_outbox_headers(&record.payload);
        let rendered_text = record
            .payload
            .get("renderedText")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| extract_outbox_message_content(&record.payload));

        let repo_hint_prelim = extract_github_repo_hint(destination);
        let api_base = self
            .resolve_outbox_github_api_base(repo_hint_prelim.as_deref())
            .await;
        let (api_url, gh_endpoint, repo_hint) =
            parse_github_comment_destination_with_base(destination, &api_base)?;
        let token = self
            .resolve_outbox_github_token(&headers, repo_hint.as_deref(), &api_url)
            .await;

        let targets_github_cloud = api_url.starts_with("https://api.github.com/");
        if token.is_none()
            && targets_github_cloud
            && let Some(endpoint) = gh_endpoint.as_deref()
            && post_github_comment_via_gh_cli(endpoint, &rendered_text)
                .await
                .is_ok()
        {
            return Ok(());
        }

        let client = build_safe_outbound_client(
            &api_url,
            self.allow_loopback_outbox,
            Duration::from_secs(5),
            None,
        )
        .await?;
        let mut req = client
            .post(&api_url)
            .header(reqwest::header::USER_AGENT, "VibeX-Pulse")
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .header(reqwest::header::CONTENT_TYPE, "application/json");
        if let Some(tok) = token.as_deref() {
            req = req.bearer_auth(tok);
        }
        for (k, v) in &headers {
            req = req.header(k.as_str(), v.as_str());
        }

        let body = json!({ "body": rendered_text });
        match req.json(&body).send().await {
            Ok(resp) if resp.status().is_success() => Ok(()),
            Ok(resp) => {
                let status = resp.status();
                let resp_text = resp.text().await.unwrap_or_default();
                if matches!(status.as_u16(), 401 | 403 | 404)
                    && targets_github_cloud
                    && let Some(endpoint) = gh_endpoint.as_deref()
                    && post_github_comment_via_gh_cli(endpoint, &rendered_text)
                        .await
                        .is_ok()
                {
                    return Ok(());
                }
                Err(format!(
                    "github_comment POST `{api_url}` returned HTTP {status}: {resp_text}"
                ))
            }
            Err(err) => {
                if targets_github_cloud
                    && let Some(endpoint) = gh_endpoint.as_deref()
                    && post_github_comment_via_gh_cli(endpoint, &rendered_text)
                        .await
                        .is_ok()
                {
                    return Ok(());
                }
                Err(format!("github_comment POST `{api_url}` failed: {err}"))
            }
        }
    }

    async fn resolve_outbox_github_api_base(&self, repo_hint: Option<&str>) -> String {
        if let Ok(sources) = self.pulse_engine.store().list_sources().await {
            for src in sources {
                if src.kind != EventSourceKind::Github {
                    continue;
                }
                if let Some(hint) = repo_hint
                    && let Some(src_repo) = src.config_json.get("repo").and_then(Value::as_str)
                    && !src_repo.trim().eq_ignore_ascii_case(hint)
                {
                    continue;
                }
                if let Some(base) = src
                    .config_json
                    .get("githubApiBase")
                    .or_else(|| src.config_json.get("apiBaseUrl"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return base.trim_end_matches('/').to_string();
                }
            }
        }
        std::env::var("DIMO_GITHUB_API_BASE")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "https://api.github.com".to_string())
    }

    async fn resolve_outbox_github_token(
        &self,
        headers: &[(String, String)],
        repo_hint: Option<&str>,
        target_url: &str,
    ) -> Option<String> {
        if headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        {
            return None;
        }
        let target_parsed = Url::parse(target_url).ok()?;
        let target_origin = target_parsed.origin();
        if let Ok(sources) = self.pulse_engine.store().list_sources().await {
            for src in sources {
                if src.kind != EventSourceKind::Github {
                    continue;
                }
                if let Some(hint) = repo_hint
                    && let Some(src_repo) = src.config_json.get("repo").and_then(Value::as_str)
                    && !src_repo.trim().eq_ignore_ascii_case(hint)
                {
                    continue;
                }
                let source_base = src
                    .config_json
                    .get("githubApiBase")
                    .or_else(|| src.config_json.get("apiBaseUrl"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("https://api.github.com");
                let Ok(source_url) = Url::parse(source_base) else {
                    continue;
                };
                if source_url.origin() != target_origin {
                    continue;
                }
                if let Some(tok) = src
                    .config_json
                    .get("githubToken")
                    .or_else(|| src.config_json.get("token"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(tok.to_string());
                }
            }
        }
        let is_official_github_api = target_parsed.scheme() == "https"
            && target_parsed.host_str() == Some("api.github.com")
            && target_parsed.port_or_known_default() == Some(443);
        if !is_official_github_api {
            return None;
        }
        std::env::var("GITHUB_TOKEN")
            .ok()
            .or_else(|| std::env::var("GH_TOKEN").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    async fn deliver_outbox_webhook_post(&self, record: &PulseOutboxRecord) -> Result<(), String> {
        let destination = extract_outbox_destination(&record.payload);
        if destination.starts_with("http://") || destination.starts_with("https://") {
            let headers = extract_outbox_headers(&record.payload);
            let body = if let Some(rt) = record.payload.get("renderedText").and_then(Value::as_str)
            {
                match serde_json::from_str::<Value>(rt) {
                    Ok(parsed) if parsed.is_object() || parsed.is_array() => parsed,
                    _ => json!({
                        "text": rt,
                        "ruleId": record.payload.get("ruleId"),
                        "ruleName": record.payload.get("ruleName"),
                        "eventId": record.payload.get("eventId"),
                        "eventType": record.payload.get("eventType"),
                        "threadKey": record.payload.get("threadKey"),
                        "payload": record.payload.get("payload"),
                    }),
                }
            } else {
                record
                    .payload
                    .get("payload")
                    .unwrap_or(&record.payload)
                    .clone()
            };
            post_json_webhook(&destination, &body, &headers, self.allow_loopback_outbox).await
        } else {
            Err(format!(
                "webhook_post destination `{destination}` must be an http(s) URL"
            ))
        }
    }

    async fn deliver_outbox_reply_channel(&self, record: &PulseOutboxRecord) -> Result<(), String> {
        let raw_dest = extract_outbox_destination(&record.payload);
        let destination = if raw_dest.is_empty()
            || raw_dest.eq_ignore_ascii_case("auto")
            || raw_dest.eq_ignore_ascii_case("reply")
        {
            extract_reply_channel_destination(&record.payload).unwrap_or(raw_dest)
        } else {
            raw_dest
        };
        let channel_hint = record
            .payload
            .get("channelHint")
            .or_else(|| record.payload.get("channel_hint"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");

        if let Some(space_id) = destination.strip_prefix("space:") {
            let trimmed_space = space_id.trim();
            if trimmed_space.is_empty() {
                return Err("reply_channel `space:` destination is empty".to_string());
            }
            let content = extract_outbox_message_content(&record.payload);
            let delivery =
                conversations::ScopedConversationControl::new(self.conversations.clone())
                    .delivery_context();
            collaboration::post_to_space_delayed_with(
                &self.pool,
                collaboration::PostToSpace {
                    caller_id: None,
                    space_id: trimmed_space.to_string(),
                    content,
                    summary: Some("Pulse Outbox".to_string()),
                    to: Vec::new(),
                    in_reply_to: None,
                    operation_id: Uuid::new_v4(),
                },
                None,
                &delivery,
            )
            .await
            .map_err(|err| err.to_string())?;
            self.events.emit(
                COLLABORATION_SPACE_CHANGED_EVENT,
                json!({ "spaceId": trimmed_space }),
            );
            Ok(())
        } else if channel_hint.eq_ignore_ascii_case("github_comment")
            || destination.starts_with("github:")
            || looks_like_github_comment_target(&destination)
        {
            let target = if destination.is_empty() {
                extract_reply_channel_destination(&record.payload).unwrap_or(destination)
            } else {
                destination
            };
            self.deliver_outbox_github_comment_to(record, &target).await
        } else if parse_im_outbox_target(record).is_some() {
            deliver_im_outbox_record_with_deps(
                &self.pool,
                None,
                None,
                record,
                self.allow_loopback_outbox,
                None,
            )
            .await
        } else if destination.starts_with("http://") || destination.starts_with("https://") {
            let headers = extract_outbox_headers(&record.payload);
            let body = if let Some(rt) = record.payload.get("renderedText").and_then(Value::as_str)
            {
                json!({
                    "text": rt,
                    "ruleId": record.payload.get("ruleId"),
                    "eventId": record.payload.get("eventId"),
                    "threadKey": record.payload.get("threadKey"),
                })
            } else {
                record
                    .payload
                    .get("payload")
                    .unwrap_or(&record.payload)
                    .clone()
            };
            post_json_webhook(&destination, &body, &headers, self.allow_loopback_outbox).await
        } else if matches!(
            record.target_kind.as_str(),
            "user_interaction_mirror" | "im_reaction_ack"
        ) {
            tracing::debug!(
                target_kind = %record.target_kind,
                destination = %destination,
                "outbox best-effort auxiliary target has no external endpoint; skipping"
            );
            Ok(())
        } else {
            Err(format!(
                "unsupported reply_channel destination `{destination}` (channelHint `{channel_hint}`)"
            ))
        }
    }
}

/// Parsed bidirectional IM destination metadata extracted from a `pulse_outbox` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedImOutboxTarget {
    pub platform: ImPlatform,
    pub chat_id: String,
    pub channel_id: Option<String>,
    pub reply_to_message_id: Option<String>,
    pub thread_id: Option<String>,
    pub message_type: Option<String>,
    pub account_id: Option<String>,
    pub binding_id: Option<String>,
    pub owner_kind: Option<ConnectorOwnerKind>,
    pub owner_id: Option<String>,
    pub ack_handle: Option<ImAckHandle>,
    pub ack_action: Option<String>,
    pub ack_emoji: Option<String>,
    pub ack_reaction_id: Option<String>,
}

fn non_empty_str_field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(s) = value.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn parse_prefixed_im_destination(dest: &str) -> Option<(ImPlatform, String)> {
    let trimmed = dest.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("space:")
        || trimmed.starts_with("github:")
    {
        return None;
    }
    let body = trimmed.strip_prefix("im:").unwrap_or(trimmed);
    let (prefix, rest) = body.split_once(':')?;
    let platform = ImPlatform::parse(prefix)?;
    let chat_id = rest.trim();
    if chat_id.is_empty() {
        return None;
    }
    Some((platform, chat_id.to_string()))
}

fn reply_channel_object(payload: &Value) -> Option<&Value> {
    payload
        .get("replyChannel")
        .or_else(|| payload.get("reply_channel"))
        .filter(|v| v.is_object())
        .or_else(|| {
            payload
                .get("replyChannels")
                .or_else(|| payload.get("reply_channels"))
                .and_then(|v| v.get(0))
                .filter(|v| v.is_object())
        })
}

/// Parses IM platform routing metadata from a `pulse_outbox` record (`reply_channel`,
/// `user_interaction_mirror`, or `im_reaction_ack`), consulting the inbound IM reply route
/// cache when `threadKey` is supplied with `destination: "auto"`.
pub(crate) fn parse_im_outbox_target(record: &PulseOutboxRecord) -> Option<ParsedImOutboxTarget> {
    let payload = &record.payload;
    let raw_dest = extract_outbox_destination(payload);
    let channel_hint = non_empty_str_field(payload, &["channelHint", "channel_hint"]);
    let rc_obj = reply_channel_object(payload);
    let thread_key = non_empty_str_field(payload, &["threadKey", "thread_key"]);
    let cached_route = thread_key.and_then(crate::chat_inbound::get_im_reply_route);

    let mut platform: Option<ImPlatform> = None;
    let mut chat_id: Option<String> = None;

    if let Some((p, cid)) = parse_prefixed_im_destination(&raw_dest) {
        platform = Some(p);
        chat_id = Some(cid);
    }

    if let Some(rc) = rc_obj {
        if platform.is_none() {
            platform = non_empty_str_field(
                rc,
                &["sourceKind", "source_kind", "platform", "provider", "kind"],
            )
            .and_then(ImPlatform::parse);
        }
        if chat_id.is_none() {
            if let Some(raw_cid) = non_empty_str_field(rc, &["chatId", "chat_id", "targetId"]) {
                if let Some((p, cid)) = parse_prefixed_im_destination(raw_cid) {
                    platform = platform.or(Some(p));
                    chat_id = Some(cid);
                } else {
                    chat_id = Some(raw_cid.to_string());
                }
            } else if let Some(raw_ch) = non_empty_str_field(rc, &["channelId", "channel_id"])
                && let Some((p, cid)) = parse_prefixed_im_destination(raw_ch)
            {
                platform = platform.or(Some(p));
                chat_id = Some(cid);
            }
        }
    }

    if platform.is_none() {
        platform = channel_hint.and_then(ImPlatform::parse).or_else(|| {
            non_empty_str_field(payload, &["platform", "provider"]).and_then(ImPlatform::parse)
        });
    }

    if chat_id.is_none() {
        if let Some(cid) = non_empty_str_field(payload, &["chatId", "chat_id", "targetId"]) {
            chat_id = Some(cid.to_string());
        } else if platform.is_some()
            && !raw_dest.is_empty()
            && !raw_dest.eq_ignore_ascii_case("auto")
            && !raw_dest.eq_ignore_ascii_case("reply")
            && !raw_dest.starts_with("http://")
            && !raw_dest.starts_with("https://")
            && !raw_dest.starts_with("space:")
            && !raw_dest.starts_with("github:")
        {
            chat_id = Some(raw_dest.clone());
        }
    }

    if (platform.is_none() || chat_id.is_none())
        && let Some(route) = cached_route.as_ref()
    {
        platform = platform.or(Some(route.platform));
        chat_id = chat_id.or_else(|| Some(route.chat_id.clone()));
    }

    let platform = platform?;
    let chat_id = chat_id?;

    let channel_id = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["channelId", "channel_id"]))
        .or_else(|| non_empty_str_field(payload, &["channelId", "channel_id"]))
        .map(ToOwned::to_owned)
        .or_else(|| cached_route.as_ref().map(|r| r.channel_id.clone()));

    let reply_to_message_id = rc_obj
        .and_then(|rc| {
            non_empty_str_field(
                rc,
                &[
                    "replyToMessageId",
                    "reply_to_message_id",
                    "messageId",
                    "message_id",
                ],
            )
        })
        .or_else(|| {
            non_empty_str_field(
                payload,
                &[
                    "replyToMessageId",
                    "reply_to_message_id",
                    "messageId",
                    "message_id",
                ],
            )
        })
        .map(ToOwned::to_owned)
        .or_else(|| {
            cached_route
                .as_ref()
                .and_then(|r| r.reply_to_message_id.clone())
        });

    let thread_id = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["threadId", "thread_id"]))
        .or_else(|| non_empty_str_field(payload, &["threadId", "thread_id"]))
        .map(ToOwned::to_owned)
        .or_else(|| cached_route.as_ref().and_then(|r| r.thread_id.clone()));

    let message_type = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["messageType", "message_type"]))
        .or_else(|| non_empty_str_field(payload, &["messageType", "message_type"]))
        .map(ToOwned::to_owned)
        .or_else(|| cached_route.as_ref().and_then(|r| r.message_type.clone()));

    let account_id = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["accountId", "account_id"]))
        .or_else(|| non_empty_str_field(payload, &["accountId", "account_id"]))
        .map(ToOwned::to_owned)
        .or_else(|| cached_route.as_ref().and_then(|r| r.account_id.clone()));

    let binding_id = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["bindingId", "binding_id"]))
        .or_else(|| non_empty_str_field(payload, &["bindingId", "binding_id"]))
        .map(ToOwned::to_owned)
        .or_else(|| cached_route.as_ref().and_then(|r| r.binding_id.clone()));

    let owner_kind = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["ownerKind", "owner_kind"]))
        .or_else(|| non_empty_str_field(payload, &["ownerKind", "owner_kind"]))
        .and_then(|s| ConnectorOwnerKind::from_str(s).ok())
        .or_else(|| cached_route.as_ref().map(|r| r.owner_kind));

    let owner_id = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["ownerId", "owner_id"]))
        .or_else(|| non_empty_str_field(payload, &["ownerId", "owner_id"]))
        .map(ToOwned::to_owned)
        .or_else(|| cached_route.as_ref().map(|r| r.owner_id.clone()));

    let ack_handle = payload
        .get("ackHandle")
        .or_else(|| payload.get("ack_handle"))
        .or_else(|| rc_obj.and_then(|rc| rc.get("ackHandle").or_else(|| rc.get("ack_handle"))))
        .and_then(|v| serde_json::from_value::<ImAckHandle>(v.clone()).ok())
        .or_else(|| cached_route.as_ref().and_then(|r| r.ack_handle.clone()));

    let ack_action =
        non_empty_str_field(payload, &["action", "ackAction", "ack_action"]).map(ToOwned::to_owned);
    let ack_emoji = non_empty_str_field(payload, &["emoji", "ackEmoji"]).map(ToOwned::to_owned);
    let ack_reaction_id =
        non_empty_str_field(payload, &["reactionId", "reaction_id"]).map(ToOwned::to_owned);

    Some(ParsedImOutboxTarget {
        platform,
        chat_id,
        channel_id,
        reply_to_message_id,
        thread_id,
        message_type,
        account_id,
        binding_id,
        owner_kind,
        owner_id,
        ack_handle,
        ack_action,
        ack_emoji,
        ack_reaction_id,
    })
}

fn extract_outbox_buttons(payload: &Value) -> Vec<(String, String)> {
    let Some(items) = payload.get("buttons").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            if let Some(obj) = item.as_object() {
                let label = obj
                    .get("label")
                    .or_else(|| obj.get("text"))
                    .and_then(Value::as_str)?
                    .trim();
                let value = obj
                    .get("value")
                    .or_else(|| obj.get("callbackData"))
                    .or_else(|| obj.get("callback_data"))
                    .and_then(Value::as_str)?
                    .trim();
                if label.is_empty() || value.is_empty() {
                    None
                } else {
                    Some((label.to_string(), value.to_string()))
                }
            } else if let Some(pair) = item.as_array()
                && pair.len() >= 2
            {
                let label = pair[0].as_str()?.trim();
                let value = pair[1].as_str()?.trim();
                if label.is_empty() || value.is_empty() {
                    None
                } else {
                    Some((label.to_string(), value.to_string()))
                }
            } else {
                None
            }
        })
        .collect()
}

fn build_outbox_im_reply_payload(record: &PulseOutboxRecord) -> ImReplyPayload {
    if let Some(ny_val) = record
        .payload
        .get("needsYou")
        .or_else(|| record.payload.get("needs_you"))
        && let Ok(notification) = serde_json::from_value::<NeedsYouImNotification>(ny_val.clone())
    {
        return chat_notify::format_needs_you_reply_payload(&notification);
    }

    let text = extract_outbox_message_content(&record.payload);
    let title = non_empty_str_field(&record.payload, &["title"]).map(ToOwned::to_owned);
    let buttons = extract_outbox_buttons(&record.payload);
    let is_needs_you = record.target_kind == "user_interaction_mirror"
        || non_empty_str_field(&record.payload, &["kind"])
            .is_some_and(|k| k.eq_ignore_ascii_case("needs_you"));

    ImReplyPayload {
        text,
        title,
        buttons,
        is_needs_you,
    }
}

async fn enrich_im_binding_metadata(pool: &SqlitePool, parsed: &mut ParsedImOutboxTarget) -> Value {
    if ensure_bot_v2_schema(pool).await.is_err() {
        return Value::Object(Default::default());
    }

    if let (Some(owner_kind), Some(owner_id)) = (parsed.owner_kind, parsed.owner_id.as_deref()) {
        if let Some(binding_id) = parsed.binding_id.as_deref()
            && let Ok(Some(row)) = BotConnectorBindingDb::get_by_owner_and_binding_id(
                pool, owner_kind, owner_id, binding_id,
            )
            .await
        {
            if parsed.account_id.is_none() {
                parsed.account_id = row.account_id;
            }
            return row.config_json;
        }
        if let Ok(rows) = BotConnectorBindingDb::list_by_owner(pool, owner_kind, owner_id).await {
            for row in rows {
                if !row.enabled || row.connector_kind != ConnectorBindingKind::ImChannel {
                    continue;
                }
                let row_platform = non_empty_str_field(
                    &row.config_json,
                    &["platform", "provider", "kind", "channelKind"],
                )
                .and_then(ImPlatform::parse);
                if row_platform == Some(parsed.platform) {
                    if parsed.account_id.is_none() {
                        parsed.account_id = row.account_id;
                    }
                    return row.config_json;
                }
            }
        }
    }

    if let Ok(rows) =
        BotConnectorBindingDb::list_enabled_by_kind(pool, ConnectorBindingKind::ImChannel).await
    {
        for row in rows {
            let row_channel = non_empty_str_field(&row.config_json, &["channelId", "channel_id"]);
            let row_chat = non_empty_str_field(
                &row.config_json,
                &["chatId", "chat_id", "ownerChatId", "owner_chat_id"],
            );
            let channel_matches = parsed
                .channel_id
                .as_deref()
                .is_some_and(|cid| row_channel == Some(cid) || row.binding_id == cid);
            let chat_matches = row_chat == Some(parsed.chat_id.as_str());
            if channel_matches || chat_matches {
                if parsed.account_id.is_none() {
                    parsed.account_id = row.account_id;
                }
                return row.config_json;
            }
        }
    }

    Value::Object(Default::default())
}

/// Delivers an IM `pulse_outbox` record (`reply_channel`, `user_interaction_mirror`, or
/// `im_reaction_ack`) using credentials resolved from [`CredentialVault`] / `connector_accounts`
/// and automatically clearing any pending `👀` ack reaction upon final reply delivery.
///
/// Exposed with injectable dependencies for deterministic unit tests and `W4-A` host composition.
pub(crate) async fn deliver_im_outbox_record_with_deps(
    pool: &SqlitePool,
    vault: Option<&dyn CredentialVault>,
    reaction_adapter: Option<&dyn ImReactionAdapter>,
    record: &PulseOutboxRecord,
    allow_loopback: bool,
    api_base_override: Option<&str>,
) -> Result<(), String> {
    let mut parsed = parse_im_outbox_target(record).ok_or_else(|| {
        format!(
            "outbox record `{}` ({}) is not an IM target",
            record.id, record.target_kind
        )
    })?;

    let mut config_json = enrich_im_binding_metadata(pool, &mut parsed).await;
    if let Some(rc_config) = record
        .payload
        .get("config")
        .or_else(|| reply_channel_object(&record.payload).and_then(|rc| rc.get("config")))
        && let (Some(dst), Some(src)) = (config_json.as_object_mut(), rc_config.as_object())
    {
        for (k, v) in src {
            dst.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }

    let creds = chat_notify::resolve_im_credentials(
        pool,
        vault,
        parsed.account_id.as_deref(),
        parsed.channel_id.as_deref(),
        Some(parsed.platform),
        &config_json,
    )
    .await;
    let known = creds.known_secrets();

    if record.target_kind == "im_reaction_ack" {
        let default_adapter = match api_base_override {
            Some(base) => HttpImReactionAdapter::with_api_base_override(allow_loopback, base),
            None => HttpImReactionAdapter::new(allow_loopback),
        };
        let adapter: &dyn ImReactionAdapter = reaction_adapter.unwrap_or(&default_adapter);
        let action = parsed.ack_action.as_deref().unwrap_or("add");
        if action.eq_ignore_ascii_case("remove") || action.eq_ignore_ascii_case("clear") {
            let handle = parsed
                .ack_handle
                .clone()
                .or_else(|| {
                    parsed.reply_to_message_id.as_deref().and_then(|mid| {
                        chat_notify::take_pending_ack(parsed.platform, &parsed.chat_id, mid)
                    })
                })
                .or_else(|| {
                    parsed.reply_to_message_id.as_ref().map(|mid| ImAckHandle {
                        platform: parsed.platform,
                        channel_id: parsed.channel_id.clone().unwrap_or_default(),
                        chat_id: parsed.chat_id.clone(),
                        message_id: mid.clone(),
                        reaction_id: parsed.ack_reaction_id.clone(),
                        emoji: parsed
                            .ack_emoji
                            .clone()
                            .unwrap_or_else(|| chat_notify::DEFAULT_ACK_EMOJI.to_string()),
                    })
                });
            if let Some(handle) = handle {
                adapter
                    .remove_ack_reaction(&handle, &creds)
                    .await
                    .map_err(|err| chat_notify::redact_im_error(&err, &known))?;
            }
            return Ok(());
        }

        let mut req = ImAckRequest::eyes(
            parsed.platform,
            parsed.channel_id.clone().unwrap_or_default(),
            parsed.chat_id.clone(),
            parsed.reply_to_message_id.clone(),
            parsed.thread_id.clone(),
        );
        if let Some(emoji) = parsed.ack_emoji.clone() {
            req.emoji = emoji;
        }
        if let Some(handle) = adapter
            .add_ack_reaction(&req, &creds)
            .await
            .map_err(|err| chat_notify::redact_im_error(&err, &known))?
        {
            chat_notify::register_pending_ack(handle);
        }
        return Ok(());
    }

    let reply_payload = build_outbox_im_reply_payload(record);
    let target = ImReplyTarget {
        platform: parsed.platform,
        channel_id: parsed.channel_id.clone(),
        chat_id: parsed.chat_id.clone(),
        reply_to_message_id: parsed.reply_to_message_id.clone(),
        thread_id: parsed.thread_id.clone(),
        message_type: parsed.message_type.clone(),
        ack_handle: parsed.ack_handle.clone(),
    };

    chat_notify::deliver_im_reply(
        &target,
        &reply_payload,
        &creds,
        reaction_adapter,
        allow_loopback,
        api_base_override,
    )
    .await
    .map_err(|err| chat_notify::redact_im_error(&err, &known))
}

fn extract_reply_channel_destination(payload: &Value) -> Option<String> {
    let from_rc = |rc: &Value| -> Option<String> {
        if let Some(s) = rc.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
        let obj = rc.as_object()?;
        let source_kind = obj
            .get("sourceKind")
            .or_else(|| obj.get("source_kind"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let thread_id = obj
            .get("threadId")
            .or_else(|| obj.get("thread_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let channel_id = obj
            .get("channelId")
            .or_else(|| obj.get("channel_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if source_kind.eq_ignore_ascii_case("github") {
            return thread_id
                .map(str::to_string)
                .or_else(|| channel_id.map(|c| c.to_string()));
        }
        thread_id.or(channel_id).map(str::to_string)
    };

    if let Some(rc) = payload
        .get("replyChannel")
        .or_else(|| payload.get("reply_channel"))
        && let Some(found) = from_rc(rc)
    {
        return Some(found);
    }
    if let Some(rc) = payload
        .get("replyChannels")
        .or_else(|| payload.get("reply_channels"))
        .and_then(|v| v.get(0))
        && let Some(found) = from_rc(rc)
    {
        return Some(found);
    }
    payload
        .get("threadKey")
        .or_else(|| payload.get("thread_key"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn looks_like_github_comment_target(destination: &str) -> bool {
    let trimmed = destination
        .trim()
        .strip_prefix("github:")
        .unwrap_or(destination.trim())
        .trim();
    if trimmed.contains("api.github.com/repos/") {
        return true;
    }
    if let Some((repo, num)) = trimmed.split_once('#') {
        let segs: Vec<&str> = repo.trim().split('/').filter(|s| !s.is_empty()).collect();
        return segs.len() == 2
            && !num.trim().is_empty()
            && num.trim().chars().all(|c| c.is_ascii_digit());
    }
    if let Some((repo, sha)) = trimmed.split_once('@') {
        let segs: Vec<&str> = repo.trim().split('/').filter(|s| !s.is_empty()).collect();
        return segs.len() == 2 && !sha.trim().is_empty() && !sha.contains('/');
    }
    false
}

fn extract_github_repo_hint(destination: &str) -> Option<String> {
    let trimmed = destination
        .trim()
        .strip_prefix("github:")
        .unwrap_or(destination.trim())
        .trim();
    if let Some((_, after_repos)) = trimmed.split_once("/repos/") {
        let segs: Vec<&str> = after_repos.split('/').filter(|s| !s.is_empty()).collect();
        if segs.len() >= 2 {
            return Some(format!("{}/{}", segs[0], segs[1]));
        }
    }
    if let Some((repo_part, _)) = trimmed.split_once('#').or_else(|| trimmed.split_once('@')) {
        let segs: Vec<&str> = repo_part
            .trim()
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        if segs.len() == 2 {
            return Some(format!("{}/{}", segs[0], segs[1]));
        }
    }
    None
}

fn extract_outbox_destination(payload: &Value) -> String {
    for key in ["destination", "channel", "target", "url"] {
        if let Some(raw) = payload.get(key).and_then(Value::as_str) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

fn extract_outbox_headers(payload: &Value) -> Vec<(String, String)> {
    let Some(obj) = payload.get("headers").and_then(Value::as_object) else {
        return Vec::new();
    };
    obj.iter()
        .filter_map(|(k, v)| {
            let key = k.trim();
            let val = v.as_str()?.trim();
            if key.is_empty() {
                None
            } else {
                Some((key.to_string(), val.to_string()))
            }
        })
        .collect()
}

fn extract_outbox_message_content(payload: &Value) -> String {
    if let Some(rt) = payload.get("renderedText").and_then(Value::as_str) {
        return rt.to_string();
    }
    if let Some(inner) = payload.get("payload") {
        if let Some(s) = inner.as_str() {
            return s.to_string();
        }
        for key in ["content", "text", "message", "body"] {
            if let Some(s) = inner.get(key).and_then(Value::as_str) {
                return s.to_string();
            }
        }
    }
    if let (Some(title), Some(body)) = (
        payload.get("title").and_then(Value::as_str),
        payload.get("body").and_then(Value::as_str),
    ) {
        return if body.trim().is_empty() {
            title.to_string()
        } else {
            format!("{title}\n\n{body}")
        };
    }
    serde_json::to_string(payload.get("payload").unwrap_or(payload))
        .unwrap_or_else(|_| "{}".to_string())
}

fn parse_github_comment_destination_with_base(
    destination: &str,
    api_base: &str,
) -> Result<(String, Option<String>, Option<String>), String> {
    let trimmed = destination
        .trim()
        .strip_prefix("github:")
        .unwrap_or(destination.trim())
        .trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let dest_url = Url::parse(trimmed)
            .map_err(|err| format!("invalid github_comment URL `{trimmed}`: {err}"))?;
        let base_url = Url::parse(api_base.trim())
            .map_err(|err| format!("invalid GitHub apiBaseUrl `{api_base}`: {err}"))?;
        if dest_url.origin() != base_url.origin() {
            return Err(format!(
                "github_comment URL `{trimmed}` origin does not match configured GitHub API origin `{api_base}`"
            ));
        }
        let gh_endpoint = trimmed
            .split("/repos/")
            .nth(1)
            .map(|p| format!("repos/{}", p.trim_start_matches('/')))
            .filter(|p| p.len() > "repos/".len());
        let repo_hint = gh_endpoint.as_deref().and_then(|ep| {
            let segs: Vec<&str> = ep.split('/').collect();
            if segs.len() >= 3 && segs[0] == "repos" {
                Some(format!("{}/{}", segs[1], segs[2]))
            } else {
                None
            }
        });
        return Ok((trimmed.to_string(), gh_endpoint, repo_hint));
    }

    let base = api_base.trim().trim_end_matches('/');
    if let Some((repo_part, num_part)) = trimmed.split_once('#') {
        let repo = repo_part.trim().trim_matches('/');
        let number = num_part.trim();
        let segs: Vec<&str> = repo.split('/').filter(|s| !s.is_empty()).collect();
        if segs.len() == 2 && !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) {
            let norm_repo = format!("{}/{}", segs[0], segs[1]);
            let endpoint = format!("repos/{norm_repo}/issues/{number}/comments");
            let url = format!("{base}/{endpoint}");
            return Ok((url, Some(endpoint), Some(norm_repo)));
        }
    }

    if let Some((repo_part, sha_part)) = trimmed.split_once('@') {
        let repo = repo_part.trim().trim_matches('/');
        let sha = sha_part.trim();
        let segs: Vec<&str> = repo.split('/').filter(|s| !s.is_empty()).collect();
        if segs.len() == 2
            && !sha.is_empty()
            && !sha.contains('/')
            && !sha.contains(char::is_whitespace)
        {
            let norm_repo = format!("{}/{}", segs[0], segs[1]);
            let endpoint = format!("repos/{norm_repo}/commits/{sha}/comments");
            let url = format!("{base}/{endpoint}");
            return Ok((url, Some(endpoint), Some(norm_repo)));
        }
    }

    Err(format!(
        "invalid github_comment destination `{trimmed}` (expected `owner/repo#number`, `owner/repo@sha`, or `http(s)://.../comments`)"
    ))
}

async fn post_github_comment_via_gh_cli(endpoint: &str, body: &str) -> Result<(), String> {
    let body_arg = format!("body={body}");
    let child = tokio::process::Command::new("gh")
        .args(["api", endpoint, "-f", &body_arg])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|err| format!("failed to spawn `gh api`: {err}"))?;
    let output = tokio::time::timeout(Duration::from_secs(8), child.wait_with_output())
        .await
        .map_err(|_| "`gh api` timed out after 8s".to_string())?
        .map_err(|err| format!("`gh api` failed: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("`gh api {endpoint}` failed: {}", stderr.trim()))
    }
}

async fn post_json_webhook(
    url: &str,
    body: &Value,
    headers: &[(String, String)],
    allow_loopback: bool,
) -> Result<(), String> {
    let client =
        build_safe_outbound_client(url, allow_loopback, Duration::from_secs(5), None).await?;
    let mut req = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json");
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let response = req
        .json(body)
        .send()
        .await
        .map_err(|err| format!("outbox webhook POST `{url}` failed: {err}"))?;

    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!(
            "outbox webhook POST `{url}` returned HTTP {}",
            response.status()
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use serde_json::json;

    use super::{
        extract_reply_channel_destination, is_forbidden_ip, looks_like_github_comment_target,
        parse_github_comment_destination_with_base, validate_outbound_url_syntax,
    };

    #[test]
    fn extract_reply_channel_destination_handles_strings_and_reply_channel_objects() {
        assert_eq!(
            extract_reply_channel_destination(&json!({
                "replyChannel": {
                    "sourceKind": "github",
                    "instanceId": "gh-1",
                    "channelId": "acme/dimo#42",
                    "threadId": "github:acme/dimo#42"
                }
            }))
            .as_deref(),
            Some("github:acme/dimo#42")
        );
        assert_eq!(
            extract_reply_channel_destination(&json!({
                "replyChannels": [{
                    "sourceKind": "github",
                    "channelId": "acme/dimo@abc1234"
                }]
            }))
            .as_deref(),
            Some("acme/dimo@abc1234")
        );
        assert_eq!(
            extract_reply_channel_destination(&json!({
                "threadKey": "github:acme/dimo#7"
            }))
            .as_deref(),
            Some("github:acme/dimo#7")
        );
    }

    #[test]
    fn parse_github_comment_destination_supports_pr_and_commit_with_custom_base() {
        assert!(looks_like_github_comment_target("github:acme/dimo#42"));
        assert!(looks_like_github_comment_target("acme/dimo@deadbeef"));
        assert!(!looks_like_github_comment_target("space:ops"));

        let (url, ep, repo) = parse_github_comment_destination_with_base(
            "github:acme/dimo#42",
            "http://127.0.0.1:8888",
        )
        .expect("pr destination");
        assert_eq!(
            url,
            "http://127.0.0.1:8888/repos/acme/dimo/issues/42/comments"
        );
        assert_eq!(ep.as_deref(), Some("repos/acme/dimo/issues/42/comments"));
        assert_eq!(repo.as_deref(), Some("acme/dimo"));

        let (commit_url, commit_ep, commit_repo) = parse_github_comment_destination_with_base(
            "github:acme/dimo@abc1234",
            "https://api.github.com",
        )
        .expect("commit destination");
        assert_eq!(
            commit_url,
            "https://api.github.com/repos/acme/dimo/commits/abc1234/comments"
        );
        assert_eq!(
            commit_ep.as_deref(),
            Some("repos/acme/dimo/commits/abc1234/comments")
        );
        assert_eq!(commit_repo.as_deref(), Some("acme/dimo"));
    }

    #[test]
    fn ssrf_validator_blocks_private_metadata_and_cross_origin_targets() {
        assert!(is_forbidden_ip(
            IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            false
        ));
        assert!(!is_forbidden_ip(
            IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            true
        ));
        assert!(is_forbidden_ip(
            IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
            true
        ));
        assert!(is_forbidden_ip(
            IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
            true
        ));
        assert!(is_forbidden_ip(
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)),
            true
        ));
        assert!(is_forbidden_ip(
            IpAddr::V6("::ffff:169.254.169.254".parse::<Ipv6Addr>().unwrap()),
            true
        ));
        assert!(is_forbidden_ip(
            IpAddr::V6("fe80::1".parse::<Ipv6Addr>().unwrap()),
            false
        ));
        assert!(is_forbidden_ip(
            IpAddr::V6("fc00::1".parse::<Ipv6Addr>().unwrap()),
            false
        ));
        assert!(!is_forbidden_ip(
            IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
            false
        ));

        assert!(validate_outbound_url_syntax("http://169.254.169.254/latest", false).is_err());
        assert!(validate_outbound_url_syntax("http://[::ffff:127.0.0.1]/admin", false).is_err());
        assert!(validate_outbound_url_syntax("http://user:pass@example.com/hook", false).is_err());
        assert!(validate_outbound_url_syntax("file:///etc/passwd", false).is_err());
        assert!(
            validate_outbound_url_syntax("https://hooks.feishu.cn/open-apis/bot/v2/hook/1", false)
                .is_ok()
        );

        assert!(
            parse_github_comment_destination_with_base(
                "https://attacker.example/repos/acme/dimo/issues/1/comments",
                "https://api.github.com",
            )
            .is_err()
        );
    }

    fn sample_outbox_record(
        target_kind: &str,
        payload: serde_json::Value,
    ) -> super::PulseOutboxRecord {
        super::PulseOutboxRecord {
            id: "obx-test-1".to_string(),
            dedupe_key: "dedupe-1".to_string(),
            target_kind: target_kind.to_string(),
            payload,
            status: "pending".to_string(),
            attempts: 0,
            next_attempt_at: "2026-01-01T00:00:00Z".to_string(),
            last_error: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn parse_im_outbox_target_handles_all_five_platforms_and_skips_non_im_targets() {
        for (dest, expected_platform, expected_chat) in [
            ("im:feishu:oc_111", super::ImPlatform::Feishu, "oc_111"),
            ("lark:oc_222", super::ImPlatform::Feishu, "oc_222"),
            (
                "im:telegram:-100999",
                super::ImPlatform::Telegram,
                "-100999",
            ),
            ("qq:group-555", super::ImPlatform::Qq, "group-555"),
            ("im:wecom:chat-777", super::ImPlatform::WeCom, "chat-777"),
            ("slack:C0123456", super::ImPlatform::Slack, "C0123456"),
        ] {
            let rec = sample_outbox_record("reply_channel", json!({ "destination": dest }));
            let parsed = super::parse_im_outbox_target(&rec).expect("should parse IM destination");
            assert_eq!(parsed.platform, expected_platform);
            assert_eq!(parsed.chat_id, expected_chat);
        }

        let structured = sample_outbox_record(
            "reply_channel",
            json!({
                "destination": "auto",
                "replyChannel": {
                    "sourceKind": "slack",
                    "channelId": "ch-slack-ops",
                    "chatId": "C9988",
                    "replyToMessageId": "1700.42",
                    "threadId": "1700.42",
                    "accountId": "acc-sl-1",
                    "ownerKind": "bot",
                    "ownerId": "bot-1"
                }
            }),
        );
        let parsed = super::parse_im_outbox_target(&structured).expect("structured IM target");
        assert_eq!(parsed.platform, super::ImPlatform::Slack);
        assert_eq!(parsed.chat_id, "C9988");
        assert_eq!(parsed.reply_to_message_id.as_deref(), Some("1700.42"));
        assert_eq!(parsed.thread_id.as_deref(), Some("1700.42"));
        assert_eq!(parsed.account_id.as_deref(), Some("acc-sl-1"));

        for non_im in [
            json!({ "destination": "space:ops" }),
            json!({ "destination": "github:acme/dimo#42" }),
            json!({ "destination": "https://example.com/webhook" }),
        ] {
            let rec = sample_outbox_record("reply_channel", non_im);
            assert!(super::parse_im_outbox_target(&rec).is_none());
        }
    }

    #[tokio::test]
    async fn outbox_im_ack_reply_and_needs_you_lifecycle_uses_vault_and_redacts_errors() {
        use std::{str::FromStr, sync::Arc};

        use api_types::bot_v2::{
            ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind, ConnectorOwnerKind,
        };
        use axum::{
            Json, Router,
            http::StatusCode,
            routing::{delete, post},
        };
        use db::models::bot_v2::{
            BotConnectorBindingDb, ConnectorAccountDb, UpsertBotConnectorBindingRow,
            UpsertConnectorAccountRow, ensure_bot_v2_schema,
        };
        use services::vault::{CredentialVault, MemoryVault};
        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
        use tokio::sync::Mutex;

        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite opts")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("pool");
        ensure_bot_v2_schema(&pool).await.expect("bot_v2 schema");

        let vault = MemoryVault::new();
        let feishu_secret = "fs_vault_secret_xyz987654321";
        let tg_token = "123456:AAGH_secret_telegram_token_999";
        vault
            .set_secret(
                "dimo:connector:feishu:acc-fs",
                &json!({ "appId": "cli_outbox", "appSecret": feishu_secret }).to_string(),
            )
            .await
            .expect("store feishu secret");
        vault
            .set_secret("dimo:connector:telegram:acc-tg", tg_token)
            .await
            .expect("store tg secret");

        ConnectorAccountDb::upsert(
            &pool,
            UpsertConnectorAccountRow {
                id: "acc-fs".into(),
                provider: "feishu".into(),
                label: "Feishu".into(),
                vault_key: "dimo:connector:feishu:acc-fs".into(),
                auth_kind: ConnectorAuthKind::AppSecret,
                status: ConnectorAccountStatus::Active,
            },
        )
        .await
        .expect("upsert fs account");
        ConnectorAccountDb::upsert(
            &pool,
            UpsertConnectorAccountRow {
                id: "acc-tg".into(),
                provider: "telegram".into(),
                label: "Telegram".into(),
                vault_key: "dimo:connector:telegram:acc-tg".into(),
                auth_kind: ConnectorAuthKind::BotToken,
                status: ConnectorAccountStatus::Active,
            },
        )
        .await
        .expect("upsert tg account");

        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: "bind-fs-1".into(),
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-ops".into(),
                binding_id: "fs-ops".into(),
                connector_kind: ConnectorBindingKind::ImChannel,
                account_id: Some("acc-fs".into()),
                config_json: json!({ "platform": "feishu", "channelId": "ch-fs-ops" }),
                allowed_tools: Vec::new(),
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("upsert fs binding");
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: "bind-tg-1".into(),
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-ops".into(),
                binding_id: "tg-ops".into(),
                connector_kind: ConnectorBindingKind::ImChannel,
                account_id: Some("acc-tg".into()),
                config_json: json!({
                    "platform": "telegram",
                    "channelId": "ch-tg-ops",
                    "ownerChatId": "777888"
                }),
                allowed_tools: Vec::new(),
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("upsert tg binding");

        let calls: Arc<Mutex<Vec<(String, serde_json::Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let app = Router::new()
            .route(
                "/open-apis/auth/v3/tenant_access_token/internal",
                post(|| async {
                    Json(json!({ "code": 0, "tenant_access_token": "tenant-obx-1" }))
                }),
            )
            .route(
                "/open-apis/im/v1/messages/om_obx_1/reactions",
                post({
                    let calls = Arc::clone(&calls);
                    move |Json(body): Json<serde_json::Value>| {
                        let calls = Arc::clone(&calls);
                        async move {
                            calls.lock().await.push(("feishu:ack:add".into(), body));
                            Json(json!({ "code": 0, "data": { "reaction_id": "rx_obx_1" } }))
                        }
                    }
                }),
            )
            .route(
                "/open-apis/im/v1/messages/om_obx_1/reply",
                post({
                    let calls = Arc::clone(&calls);
                    move |Json(body): Json<serde_json::Value>| {
                        let calls = Arc::clone(&calls);
                        async move {
                            calls.lock().await.push(("feishu:reply".into(), body));
                            Json(json!({ "code": 0, "data": { "message_id": "om_obx_2" } }))
                        }
                    }
                }),
            )
            .route(
                "/open-apis/im/v1/messages/om_obx_1/reactions/rx_obx_1",
                delete({
                    let calls = Arc::clone(&calls);
                    move || {
                        let calls = Arc::clone(&calls);
                        async move {
                            calls
                                .lock()
                                .await
                                .push(("feishu:ack:remove".into(), serde_json::Value::Null));
                            Json(json!({ "code": 0 }))
                        }
                    }
                }),
            )
            .route(
                &format!("/bot{tg_token}/sendMessage"),
                post({
                    let calls = Arc::clone(&calls);
                    move |Json(body): Json<serde_json::Value>| {
                        let calls = Arc::clone(&calls);
                        async move {
                            if body["chat_id"] == "fail-secret" {
                                return (
                                    StatusCode::BAD_GATEWAY,
                                    Json(json!({
                                        "ok": false,
                                        "description": format!("leaked {tg_token}")
                                    })),
                                );
                            }
                            calls.lock().await.push(("tg:send".into(), body));
                            (StatusCode::OK, Json(json!({ "ok": true })))
                        }
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let base_url = format!("http://{}", listener.local_addr().expect("addr"));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // 1. Outbox `im_reaction_ack` adds `👀`
        let ack_rec = sample_outbox_record(
            "im_reaction_ack",
            json!({
                "action": "add",
                "destination": "im:feishu:oc_obx",
                "replyChannel": {
                    "sourceKind": "feishu",
                    "channelId": "ch-fs-ops",
                    "chatId": "oc_obx",
                    "messageId": "om_obx_1",
                    "ownerKind": "bot",
                    "ownerId": "bot-ops",
                    "bindingId": "fs-ops"
                }
            }),
        );
        super::deliver_im_outbox_record_with_deps(
            &pool,
            Some(&vault),
            None,
            &ack_rec,
            true,
            Some(&base_url),
        )
        .await
        .expect("deliver ack");

        // 2. Outbox `reply_channel` replies in-thread & automatically clears `👀`
        let reply_rec = sample_outbox_record(
            "reply_channel",
            json!({
                "destination": "auto",
                "renderedText": "Release v2.4 deployed.",
                "replyChannel": {
                    "sourceKind": "feishu",
                    "channelId": "ch-fs-ops",
                    "chatId": "oc_obx",
                    "replyToMessageId": "om_obx_1",
                    "threadId": "omt_obx_1",
                    "ownerKind": "bot",
                    "ownerId": "bot-ops",
                    "bindingId": "fs-ops"
                }
            }),
        );
        super::deliver_im_outbox_record_with_deps(
            &pool,
            Some(&vault),
            None,
            &reply_rec,
            true,
            Some(&base_url),
        )
        .await
        .expect("deliver reply");

        // 3. Outbox `user_interaction_mirror` sends NeedsYou interactive buttons to owner Telegram
        let needs_you_rec = sample_outbox_record(
            "user_interaction_mirror",
            json!({
                "kind": "needs_you",
                "destination": "im:telegram:777888",
                "replyChannel": {
                    "sourceKind": "telegram",
                    "channelId": "ch-tg-ops",
                    "chatId": "777888",
                    "ownerKind": "bot",
                    "ownerId": "bot-ops",
                    "bindingId": "tg-ops"
                },
                "needsYou": {
                    "botId": "bot-ops",
                    "botName": "Ops Bot",
                    "itemId": "item_ny_1",
                    "title": "External IM access request",
                    "reason": "sender requires owner approval",
                    "sourceChannel": "ch-fs-ops",
                    "senderId": "u_ext_42",
                    "messagePreview": "Can you deploy staging?"
                }
            }),
        );
        super::deliver_im_outbox_record_with_deps(
            &pool,
            Some(&vault),
            None,
            &needs_you_rec,
            true,
            Some(&base_url),
        )
        .await
        .expect("deliver needs_you");

        // 4. Error redaction strips Vault bot tokens from error strings
        let fail_rec = sample_outbox_record(
            "reply_channel",
            json!({
                "destination": "im:telegram:fail-secret",
                "renderedText": "ping",
                "replyChannel": {
                    "sourceKind": "telegram",
                    "chatId": "fail-secret",
                    "accountId": "acc-tg"
                }
            }),
        );
        let err = super::deliver_im_outbox_record_with_deps(
            &pool,
            Some(&vault),
            None,
            &fail_rec,
            true,
            Some(&base_url),
        )
        .await
        .expect_err("expected telegram failure");
        assert!(
            !err.contains(tg_token),
            "error leaked telegram token: {err}"
        );
        assert!(
            err.contains("[REDACTED]"),
            "expected redaction marker: {err}"
        );

        let recorded = calls.lock().await;
        let labels: Vec<&str> = recorded.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "feishu:ack:add",
                "feishu:reply",
                "feishu:ack:remove",
                "tg:send"
            ]
        );
        assert_eq!(recorded[1].1["reply_in_thread"], true);
        assert_eq!(
            recorded[3].1["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
            "cb:ny:approve:item_ny_1"
        );
        server.abort();
    }
}
