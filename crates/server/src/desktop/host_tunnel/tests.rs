use std::sync::Arc;

use super::{
    AccountRelayLease, ERR_NEED_COMMAND, HOST_EVENT_BUS, HostTunnelStore, PendingSetup,
    RelayState, RelaySyncMode, SavedTunnel, account_lease_changed, attach_event_bus,
    build_lease_rejected_payload, build_pairing_beacon_payload, clear_rejected_account_lease,
    decide_relay_sync_mode, emit_lease_rejected_event, merge_host_reachability,
    migrate_legacy_relay_domain, pending_setup_ready, relay::terminal_lease_rejection,
    relay_token_for, remember_relay, status_from,
};

#[test]
fn published_plaintext_public_origins_stay_in_reachability() {
    let merged = merge_host_reachability(
        &["http://192.168.1.20:17891".to_string()],
        vec![
            remote_protocol::ReachabilityOrigin::published("http://203.0.113.10:13630"),
            remote_protocol::ReachabilityOrigin::published("https://gate.example.ts.net"),
        ],
    );
    assert_eq!(
        merged
            .iter()
            .map(|item| (item.origin.as_str(), item.kind.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("http://203.0.113.10:13630", "published"),
            ("https://gate.example.ts.net", "published"),
            ("http://192.168.1.20:17891", "lan"),
        ]
    );
}

#[test]
fn published_origins_join_lan_and_drop_loopback() {
    let merged = merge_host_reachability(
        &[
            "http://127.0.0.1:17891".to_string(),
            "http://192.168.1.20:17891".to_string(),
        ],
        vec![remote_protocol::ReachabilityOrigin::published(
            "https://gate.example.ts.net",
        )],
    );
    assert_eq!(
        merged
            .iter()
            .map(|item| (item.origin.as_str(), item.kind.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("https://gate.example.ts.net", "published"),
            ("http://192.168.1.20:17891", "lan"),
        ]
    );
}

#[test]
fn only_unrecoverable_relay_rejections_drop_the_lease() {
    assert_eq!(
        terminal_lease_rejection("relay rejected control session: host_revoked"),
        Some("host_revoked")
    );
    assert_eq!(
        terminal_lease_rejection("relay rejected control session: lease_expired"),
        Some("lease_expired")
    );
    assert_eq!(
        terminal_lease_rejection("relay rejected control session: invalid_lease_signature"),
        Some("invalid_lease_signature")
    );
    assert_eq!(
        terminal_lease_rejection("relay rejected control session: lease_host_mismatch"),
        Some("lease_host_mismatch")
    );
    assert_eq!(
        terminal_lease_rejection("relay rejected control session: relay_lease_unconfigured"),
        None
    );
    assert_eq!(terminal_lease_rejection("connection reset"), None);
}

#[test]
fn lease_rejected_payload_includes_reason_and_timestamp() {
    let revoked = build_lease_rejected_payload("host_revoked", 1_700_000_000);
    assert_eq!(
        revoked,
        serde_json::json!({
            "ts": 1_700_000_000,
            "reason": "host_revoked",
        })
    );

    let expired = build_lease_rejected_payload("lease_expired", 1_700_000_001);
    assert_eq!(
        expired,
        serde_json::json!({
            "ts": 1_700_000_001,
            "reason": "lease_expired",
        })
    );
}

#[test]
fn clear_rejected_account_lease_drops_matching_lease_and_preserves_newer_lease() {
    let lease = AccountRelayLease {
        lease_token: "vbx_rly_v1.current.sig".to_string(),
        expires_at: chrono::Utc::now().timestamp() + 3600,
        relay_host: "dimo-ai.com".to_string(),
        relay_port: 443,
        tenant_origin: "https://dimo-ai.com/t/my-host".to_string(),
        host_id: "my-host".to_string(),
        lease_version: 2,
        server_id: None,
        server_name: None,
    };
    let custom_saved = SavedTunnel {
        id: "custom-1".to_string(),
        origin: "http://203.0.113.10:17891".to_string(),
        host: "203.0.113.10".to_string(),
        port: 17891,
        kind: "relay".to_string(),
        token: Some("vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()),
        created_at: None,
    };
    let mut store = HostTunnelStore {
        enabled: true,
        active_id: Some("auto-quick-tunnel".to_string()),
        saved: vec![custom_saved],
        pending: None,
        relays: Vec::new(),
        account_lease: Some(lease),
    };

    assert!(!clear_rejected_account_lease(
        &mut store,
        "vbx_rly_v1.older.sig"
    ));
    assert!(store.account_lease.is_some());
    assert_eq!(store.active_id.as_deref(), Some("auto-quick-tunnel"));

    assert!(clear_rejected_account_lease(
        &mut store,
        "vbx_rly_v1.current.sig"
    ));
    assert!(store.account_lease.is_none());
    assert_eq!(store.active_id.as_deref(), Some("custom-1"));
}

#[tokio::test]
async fn lease_rejected_event_emits_reason_on_host_event_bus() {
    let bus = Arc::new(crate::HostEventBus::new());
    let mut rx = bus.subscribe();
    attach_event_bus(bus);

    emit_lease_rejected_event("host_revoked");

    let event = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let received = rx.recv().await.expect("host event bus open");
            if received.channel == "host-tunnel-lease-rejected" {
                return received;
            }
        }
    })
    .await
    .expect("host-tunnel-lease-rejected event delivered");

    if let Ok(mut guard) = HOST_EVENT_BUS.write() {
        *guard = None;
    }

    assert_eq!(event.payload["reason"], "host_revoked");
    assert!(
        event.payload["ts"].as_i64().is_some(),
        "expected numeric ts in payload: {}",
        event.payload
    );
}

#[test]
fn removed_relay_keeps_token_for_reconnect() {
    let mut store = HostTunnelStore {
        enabled: true,
        active_id: Some("t1".to_string()),
        saved: vec![SavedTunnel {
            id: "t1".to_string(),
            origin: "http://203.0.113.10:13630".to_string(),
            host: "203.0.113.10".to_string(),
            port: 13630,
            kind: "relay".to_string(),
            token: Some("vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()),
            created_at: None,
        }],
        pending: None,
        relays: Vec::new(),
        account_lease: None,
    };
    let item = store.saved[0].clone();
    remember_relay(
        &mut store,
        &item.host,
        item.port,
        item.token.as_deref().unwrap(),
    );
    store.saved.clear();
    store.active_id = None;
    assert_eq!(
        relay_token_for(&store, "203.0.113.10", 13630).as_deref(),
        Some("vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
}

#[test]
fn confirm_requires_a_generated_command_until_the_relay_is_saved() {
    let store = HostTunnelStore::default();
    let relay = RelayState::default();
    assert_eq!(
        pending_setup_ready(&store, &relay).unwrap_err(),
        ERR_NEED_COMMAND
    );
}

#[test]
fn confirm_succeeds_after_the_generated_command_is_saved() {
    let store = HostTunnelStore {
        pending: Some(PendingSetup {
            host: "203.0.113.10".to_string(),
            port: 17891,
            token: "vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            command: "curl".to_string(),
            created_at: "now".to_string(),
        }),
        ..HostTunnelStore::default()
    };
    assert!(pending_setup_ready(&store, &RelayState::default()).is_ok());
}

#[test]
fn confirm_succeeds_when_pending_was_already_promoted() {
    let store = HostTunnelStore {
        enabled: true,
        active_id: Some("t1".to_string()),
        saved: vec![SavedTunnel {
            id: "t1".to_string(),
            origin: "http://203.0.113.10:17891".to_string(),
            host: "203.0.113.10".to_string(),
            port: 17891,
            kind: "relay".to_string(),
            token: Some("vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()),
            created_at: None,
        }],
        pending: None,
        relays: Vec::new(),
        account_lease: None,
    };
    let relay = RelayState {
        status: "connected".to_string(),
        error: None,
        connected_key: Some(
            "203.0.113.10:17891:vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        ),
    };
    assert!(pending_setup_ready(&store, &relay).is_ok());
}

#[test]
fn official_quick_tunnel_requires_valid_account_lease_and_migrates_legacy_domain() {
    let signed_out_store = HostTunnelStore {
        enabled: true,
        ..HostTunnelStore::default()
    };
    let signed_out_status = status_from(&signed_out_store, &RelayState::default());
    assert!(
        !signed_out_status
            .saved
            .iter()
            .any(|item| item.id == "auto-quick-tunnel")
    );

    let mut legacy_lease = AccountRelayLease {
        lease_token: "vbx_rly_v1.payload.sig".to_string(),
        expires_at: chrono::Utc::now().timestamp() + 3600,
        relay_host: "vibex.xforever.xin".to_string(),
        relay_port: 443,
        tenant_origin: "https://vibex.xforever.xin/t/my-host".to_string(),
        host_id: "my-host".to_string(),
        lease_version: 1,
        server_id: Some("official-cn-main".to_string()),
        server_name: Some("官方主云中继节点 (华东)".to_string()),
    };
    assert!(migrate_legacy_relay_domain(&mut legacy_lease));
    assert_eq!(legacy_lease.relay_host, "dimo-ai.com");
    assert_eq!(legacy_lease.tenant_origin, "https://dimo-ai.com/t/my-host");
    assert!(!migrate_legacy_relay_domain(&mut legacy_lease));

    let signed_in_store = HostTunnelStore {
        enabled: true,
        account_lease: Some(legacy_lease),
        ..HostTunnelStore::default()
    };
    let signed_in_status = status_from(&signed_in_store, &RelayState::default());
    assert!(
        signed_in_status
            .saved
            .iter()
            .any(|item| item.id == "auto-quick-tunnel"
                && item.origin == "https://dimo-ai.com/t/my-host"
                && item.host == "dimo-ai.com"
                && item.name.as_deref() == Some("官方主云中继节点 (华东)"))
    );
    assert_eq!(
        signed_in_status.active_id.as_deref(),
        Some("auto-quick-tunnel")
    );
}

#[test]
fn relay_sync_mode_prevents_quick_tunnel_and_custom_relay_running_together() {
    let lease = AccountRelayLease {
        lease_token: "vbx_rly_v1.payload.sig".to_string(),
        expires_at: chrono::Utc::now().timestamp() + 3600,
        relay_host: "dimo-ai.com".to_string(),
        relay_port: 443,
        tenant_origin: "https://dimo-ai.com/t/my-host".to_string(),
        host_id: "my-host".to_string(),
        lease_version: 1,
        server_id: None,
        server_name: None,
    };
    let custom_saved = SavedTunnel {
        id: "custom-1".to_string(),
        origin: "http://203.0.113.10:17891".to_string(),
        host: "203.0.113.10".to_string(),
        port: 17891,
        kind: "relay".to_string(),
        token: Some("vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()),
        created_at: None,
    };

    let quick_active = HostTunnelStore {
        enabled: true,
        active_id: Some("auto-quick-tunnel".to_string()),
        saved: vec![custom_saved.clone()],
        account_lease: Some(lease.clone()),
        ..HostTunnelStore::default()
    };
    assert_eq!(
        decide_relay_sync_mode(&quick_active),
        RelaySyncMode::OfficialQuickTunnel
    );

    let default_quick = HostTunnelStore {
        enabled: true,
        active_id: None,
        saved: vec![custom_saved.clone()],
        account_lease: Some(lease.clone()),
        ..HostTunnelStore::default()
    };
    assert_eq!(
        decide_relay_sync_mode(&default_quick),
        RelaySyncMode::OfficialQuickTunnel
    );

    let custom_active = HostTunnelStore {
        enabled: true,
        active_id: Some("custom-1".to_string()),
        saved: vec![custom_saved],
        account_lease: Some(lease),
        ..HostTunnelStore::default()
    };
    assert_eq!(
        decide_relay_sync_mode(&custom_active),
        RelaySyncMode::SavedCustomRelay {
            host: "203.0.113.10".to_string(),
            port: 17891,
            token: "vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
        }
    );
}

#[test]
fn account_lease_changed_detects_token_and_expiry_renewal() {
    let base = AccountRelayLease {
        lease_token: "vbx_rly_v1.payload.sig1".to_string(),
        expires_at: 2_000_000_000,
        relay_host: "dimo-ai.com".to_string(),
        relay_port: 443,
        tenant_origin: "https://dimo-ai.com/t/my-host".to_string(),
        host_id: "my-host".to_string(),
        lease_version: 1,
        server_id: None,
        server_name: None,
    };
    assert!(!account_lease_changed(Some(&base), Some(&base)));
    let mut rotated_token = base.clone();
    rotated_token.lease_token = "vbx_rly_v1.payload.sig2".to_string();
    assert!(account_lease_changed(Some(&base), Some(&rotated_token)));
    let mut extended_expiry = base.clone();
    extended_expiry.expires_at += 86_400;
    assert!(account_lease_changed(Some(&base), Some(&extended_expiry)));
}

#[test]
fn status_from_does_not_fabricate_connected_when_idle() {
    let store = HostTunnelStore {
        enabled: true,
        account_lease: Some(AccountRelayLease {
            lease_token: "vbx_rly_v1.payload.sig".to_string(),
            expires_at: chrono::Utc::now().timestamp() + 3600,
            relay_host: "dimo-ai.com".to_string(),
            relay_port: 443,
            tenant_origin: "https://dimo-ai.com/t/my-host".to_string(),
            host_id: "my-host".to_string(),
            lease_version: 1,
            server_id: None,
            server_name: None,
        }),
        ..HostTunnelStore::default()
    };
    let status = status_from(&store, &RelayState::default());
    assert_eq!(status.relay_state, "idle");
}

#[test]
fn pairing_beacon_payload_includes_ttl_and_expires_at() {
    let payload = build_pairing_beacon_payload(
        "host-1",
        "https://dimo-ai.com/t/host-1",
        1_700_000_000,
        1_700_604_800,
    );
    assert_eq!(payload["ttl_seconds"], 604_800);
    assert_eq!(payload["expires_at"], 1_700_604_800);
    assert_eq!(payload["origin"], "https://dimo-ai.com/t/host-1");
}
