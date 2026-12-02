//! Short-lived, single-use WebSocket authentication tickets.
//!
//! Replaces passing long-lived `device_token`s inside browser
//! `Sec-WebSocket-Protocol: dimo.token.<b64>` headers with an ephemeral ticket
//! obtained over an authenticated (and E2EE-encrypted) `POST /api/v1/auth/ws-ticket`
//! request and optionally bound to an active E2EE session ID.

use std::{
    collections::HashMap,
    sync::RwLock,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::http::HeaderMap;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::AuthenticatedCredential;

pub const DEFAULT_WS_TICKET_TTL_MS: u64 = 30_000;
pub const DEFAULT_MAX_WS_TICKETS: usize = 1024;
const TICKET_PROTOCOL_PREFIX: &str = "dimo.ticket.";
const E2EE_PROTOCOL_PREFIX: &str = "dimo.e2ee.";

#[derive(Debug, Clone, Default, Deserialize)]
pub struct WsTicketRequest {
    #[serde(default)]
    pub e2ee_session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuedWsTicket {
    pub ticket: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WsTicketError {
    #[error("WebSocket ticket not found or already used")]
    NotFound,
    #[error("WebSocket ticket has expired")]
    Expired,
    #[error("WebSocket ticket E2EE session binding mismatch")]
    E2eeSessionMismatch,
}

#[derive(Clone)]
struct WsTicketEntry {
    e2ee_session_id: Option<String>,
    credential: Option<AuthenticatedCredential>,
    expires_at_ms: u64,
}

pub struct WsTicketStore {
    entries: RwLock<HashMap<String, WsTicketEntry>>,
    ttl_ms: u64,
    max_capacity: usize,
}

impl Default for WsTicketStore {
    fn default() -> Self {
        Self::new()
    }
}

impl WsTicketStore {
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_WS_TICKET_TTL_MS, DEFAULT_MAX_WS_TICKETS)
    }

    pub fn with_limits(ttl_ms: u64, max_capacity: usize) -> Self {
        Self {
            entries: RwLock::new(HashMap::new()),
            ttl_ms,
            max_capacity: max_capacity.max(1),
        }
    }

    /// Issues a single-use ticket optionally bound to an `e2ee_session_id`.
    pub fn issue(&self, e2ee_session_id: Option<String>, now_ms: u64) -> IssuedWsTicket {
        self.issue_entry(None, e2ee_session_id, now_ms)
    }

    /// Issues a single-use ticket bound to an authenticated credential and optional `e2ee_session_id`.
    pub fn issue_with_credential(
        &self,
        credential: AuthenticatedCredential,
        e2ee_session_id: Option<String>,
        now_ms: u64,
    ) -> IssuedWsTicket {
        self.issue_entry(Some(credential), e2ee_session_id, now_ms)
    }

    fn issue_entry(
        &self,
        credential: Option<AuthenticatedCredential>,
        e2ee_session_id: Option<String>,
        now_ms: u64,
    ) -> IssuedWsTicket {
        let normalized_session = e2ee_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let rng = SystemRandom::new();
        let mut raw = [0u8; 32];
        rng.fill(&mut raw)
            .expect("CSPRNG must generate WebSocket ticket bytes");
        let ticket = BASE64_URL.encode(raw);
        let expires_at_ms = now_ms.saturating_add(self.ttl_ms);

        if let Ok(mut guard) = self.entries.write() {
            guard.retain(|_, entry| now_ms <= entry.expires_at_ms);
            while guard.len() >= self.max_capacity {
                if let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, entry)| entry.expires_at_ms)
                    .map(|(key, _)| key.clone())
                {
                    guard.remove(&oldest_key);
                } else {
                    break;
                }
            }
            guard.insert(
                ticket.clone(),
                WsTicketEntry {
                    e2ee_session_id: normalized_session,
                    credential,
                    expires_at_ms,
                },
            );
        }

        IssuedWsTicket {
            ticket,
            expires_at_ms,
        }
    }

    /// Atomically validates and consumes a single-use ticket.
    pub fn consume(
        &self,
        ticket: &str,
        presented_e2ee_session_id: Option<&str>,
        now_ms: u64,
    ) -> Result<(), WsTicketError> {
        self.consume_entry(ticket, presented_e2ee_session_id, now_ms)
            .map(|_| ())
    }

    /// Atomically validates and consumes a single-use ticket, returning its bound credential.
    pub fn consume_credential(
        &self,
        ticket: &str,
        presented_e2ee_session_id: Option<&str>,
        now_ms: u64,
    ) -> Result<AuthenticatedCredential, WsTicketError> {
        let entry = self.consume_entry(ticket, presented_e2ee_session_id, now_ms)?;
        entry.credential.ok_or(WsTicketError::NotFound)
    }

    fn consume_entry(
        &self,
        ticket: &str,
        presented_e2ee_session_id: Option<&str>,
        now_ms: u64,
    ) -> Result<WsTicketEntry, WsTicketError> {
        let trimmed = ticket.trim();
        if trimmed.is_empty() {
            return Err(WsTicketError::NotFound);
        }

        let entry = {
            let mut guard = self.entries.write().map_err(|_| WsTicketError::NotFound)?;
            let removed = guard.remove(trimmed);
            guard.retain(|_, item| now_ms <= item.expires_at_ms);
            removed
        }
        .ok_or(WsTicketError::NotFound)?;

        if now_ms > entry.expires_at_ms {
            return Err(WsTicketError::Expired);
        }

        if let Some(expected_session) = entry.e2ee_session_id.as_deref() {
            let presented = presented_e2ee_session_id
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if presented != Some(expected_session) {
                return Err(WsTicketError::E2eeSessionMismatch);
            }
        }

        Ok(entry)
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn parse_ws_ticket_request(body: &[u8]) -> Result<WsTicketRequest, String> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(WsTicketRequest::default());
    }
    serde_json::from_slice::<WsTicketRequest>(body)
        .map_err(|error| format!("invalid ws-ticket request JSON: {error}"))
}

pub fn resolve_requested_e2ee_session_id(
    request: &WsTicketRequest,
    headers: &HeaderMap,
) -> Option<String> {
    request
        .e2ee_session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            headers
                .get(crate::e2ee::HEADER_E2EE_SESSION)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
}

/// Extracts `<ticket>` if `Sec-WebSocket-Protocol` contains a `dimo.ticket.<ticket>` entry.
pub fn ws_ticket_from_protocols(protocols: &str) -> Option<String> {
    protocols
        .split(',')
        .map(str::trim)
        .find_map(|protocol| protocol.strip_prefix(TICKET_PROTOCOL_PREFIX))
        .map(ToOwned::to_owned)
}

/// Extracts `<session_id>` if `Sec-WebSocket-Protocol` contains a `dimo.e2ee.<session_id>` entry.
pub fn ws_e2ee_session_from_protocols(protocols: &str) -> Option<String> {
    protocols
        .split(',')
        .map(str::trim)
        .find_map(|protocol| protocol.strip_prefix(E2EE_PROTOCOL_PREFIX))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    #[test]
    fn issue_and_consume_once_blocks_replay() {
        let store = WsTicketStore::new();
        let issued = store.issue(None, 1_000_000);
        assert_eq!(issued.expires_at_ms, 1_000_000 + DEFAULT_WS_TICKET_TTL_MS);
        assert_eq!(
            BASE64_URL.decode(&issued.ticket).expect("b64url").len(),
            32
        );

        assert_eq!(store.consume(&issued.ticket, None, 1_000_500), Ok(()));
        // Second consume must fail (single-use / replay blocked).
        assert_eq!(
            store.consume(&issued.ticket, None, 1_000_501),
            Err(WsTicketError::NotFound)
        );
    }

    #[test]
    fn expired_ticket_is_rejected() {
        let store = WsTicketStore::new();
        let issued = store.issue(None, 1_000_000);

        // Exactly at expires_at_ms + 1 is expired.
        assert_eq!(
            store.consume(&issued.ticket, None, issued.expires_at_ms + 1),
            Err(WsTicketError::Expired)
        );
        // Ticket was removed on lookup.
        assert_eq!(
            store.consume(&issued.ticket, None, 1_000_001),
            Err(WsTicketError::NotFound)
        );

        // Exactly at expires_at_ms is still valid.
        let boundary = store.issue(None, 2_000_000);
        assert_eq!(
            store.consume(&boundary.ticket, None, boundary.expires_at_ms),
            Ok(())
        );
    }

    #[test]
    fn bound_e2ee_session_requires_matching_session_id() {
        let store = WsTicketStore::new();

        // Matching session succeeds.
        let ok_ticket = store.issue(Some("sess-abc".to_string()), 10_000);
        assert_eq!(
            store.consume(&ok_ticket.ticket, Some("sess-abc"), 10_100),
            Ok(())
        );

        // Wrong session fails and consumes the ticket so attacker cannot probe.
        let bad_ticket = store.issue(Some("sess-abc".to_string()), 10_000);
        assert_eq!(
            store.consume(&bad_ticket.ticket, Some("sess-other"), 10_100),
            Err(WsTicketError::E2eeSessionMismatch)
        );
        assert_eq!(
            store.consume(&bad_ticket.ticket, Some("sess-abc"), 10_101),
            Err(WsTicketError::NotFound)
        );

        // Missing session also fails for a bound ticket.
        let missing_ticket = store.issue(Some("sess-abc".to_string()), 10_000);
        assert_eq!(
            store.consume(&missing_ticket.ticket, None, 10_100),
            Err(WsTicketError::E2eeSessionMismatch)
        );

        // Unbound ticket accepts either None or Some(_).
        let unbound = store.issue(None, 10_000);
        assert_eq!(
            store.consume(&unbound.ticket, Some("sess-any"), 10_100),
            Ok(())
        );
    }

    #[test]
    fn capacity_limit_evicts_oldest_tickets() {
        let store = WsTicketStore::with_limits(30_000, 2);
        let t1 = store.issue(None, 1_000);
        let t2 = store.issue(None, 2_000);
        let t3 = store.issue(None, 3_000);

        assert_eq!(
            store.consume(&t1.ticket, None, 3_500),
            Err(WsTicketError::NotFound)
        );
        assert_eq!(store.consume(&t2.ticket, None, 3_500), Ok(()));
        assert_eq!(store.consume(&t3.ticket, None, 3_500), Ok(()));
    }

    #[test]
    fn parses_requests_headers_and_ws_protocols() {
        assert_eq!(
            parse_ws_ticket_request(b"").unwrap().e2ee_session_id,
            None
        );
        assert_eq!(
            parse_ws_ticket_request(b"  ").unwrap().e2ee_session_id,
            None
        );
        assert_eq!(
            parse_ws_ticket_request(br#"{"e2ee_session_id":"s1"}"#)
                .unwrap()
                .e2ee_session_id
                .as_deref(),
            Some("s1")
        );
        assert!(parse_ws_ticket_request(b"{invalid").is_err());

        let mut headers = HeaderMap::new();
        headers.insert(
            crate::e2ee::HEADER_E2EE_SESSION,
            HeaderValue::from_static("hdr-session"),
        );
        assert_eq!(
            resolve_requested_e2ee_session_id(&WsTicketRequest::default(), &headers).as_deref(),
            Some("hdr-session")
        );
        assert_eq!(
            resolve_requested_e2ee_session_id(
                &WsTicketRequest {
                    e2ee_session_id: Some("body-session".to_string())
                },
                &headers
            )
            .as_deref(),
            Some("body-session")
        );

        let proto = "dimo.v1, dimo.ticket.abc_123, dimo.e2ee.deadbeef";
        assert_eq!(ws_ticket_from_protocols(proto).as_deref(), Some("abc_123"));
        assert_eq!(
            ws_e2ee_session_from_protocols(proto).as_deref(),
            Some("deadbeef")
        );
    }
}
