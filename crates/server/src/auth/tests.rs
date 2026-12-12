use std::str::FromStr;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use remote_protocol::{CreatePairingRequest, DevicePermissionPreset, RedeemPairingRequest};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::{
    AuthStoreError, AuthenticatedCredential, BASE64, CredentialKind, DeviceId, ServerAuth,
    SqliteServerAuth, TrustWebRtcDeviceRequest,
};

async fn auth() -> SqliteServerAuth {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::from_str("sqlite::memory:")
                .expect("sqlite options")
                .foreign_keys(false),
        )
        .await
        .expect("memory database");
    sqlx::migrate!("../db/migrations")
        .run(&pool)
        .await
        .expect("migrations");
    SqliteServerAuth::new(pool)
}

#[tokio::test]
async fn host_console_owner_can_issue_companion_and_workstation_pairings() {
    let auth = auth().await;
    let owner = AuthenticatedCredential::host_console_owner();
    for preset in [
        DevicePermissionPreset::Companion,
        DevicePermissionPreset::Workstation,
    ] {
        let challenge = auth
            .create_pairing(
                &owner,
                CreatePairingRequest {
                    preset: Some(preset),
                    requested_scopes: Vec::new(),
                    ttl_seconds: None,
                },
            )
            .await
            .expect("host console owner can issue pairing");
        assert_eq!(challenge.requested_scopes.len(), preset.scopes().len());
    }
}

#[tokio::test]
async fn a_device_pair_only_identity_cannot_issue_a_workstation_preset() {
    let auth = auth().await;
    let limited = AuthenticatedCredential {
        credential_id: "local-host-owner".to_owned(),
        kind: CredentialKind::Server,
        subject: "server-owner".to_owned(),
        device_id: None,
        scopes: ["device.pair".to_owned()].into_iter().collect(),
    };
    let result = auth
        .create_pairing(
            &limited,
            CreatePairingRequest {
                preset: Some(DevicePermissionPreset::Workstation),
                requested_scopes: Vec::new(),
                ttl_seconds: None,
            },
        )
        .await;
    assert!(matches!(result, Err(AuthStoreError::InvalidScope)));
}

#[tokio::test]
async fn host_console_lists_and_revokes_paired_devices() {
    let auth = auth().await;
    let owner = AuthenticatedCredential::host_console_owner();
    assert!(
        auth.list_devices(&owner)
            .await
            .expect("list empty")
            .is_empty()
    );

    let challenge = auth
        .create_pairing(
            &owner,
            CreatePairingRequest {
                preset: Some(DevicePermissionPreset::Companion),
                requested_scopes: Vec::new(),
                ttl_seconds: None,
            },
        )
        .await
        .expect("issue pairing");
    let credential = auth
        .redeem_pairing(RedeemPairingRequest {
            pairing_token: challenge.pairing_token,
            device_name: "Pixel 9".to_owned(),
            public_key_ed25519: None,
            client_kind: None,
            replace_existing_mobile: false,
        })
        .await
        .expect("redeem pairing");

    let devices = auth.list_devices(&owner).await.expect("list paired");
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].device_id, credential.device_id);
    assert_eq!(devices[0].device_name, "Pixel 9");
    assert_eq!(devices[0].preset, Some(DevicePermissionPreset::Companion));
    assert_eq!(devices[0].client_kind.as_deref(), Some("mobile"));
    assert!(devices[0].last_connected_at.is_some());

    auth.record_device_connection(credential.device_id, Some("web"), Some("127.0.0.1"))
        .await
        .expect("record connection");
    let updated = auth.list_devices(&owner).await.expect("list updated");
    assert_eq!(updated[0].client_kind.as_deref(), Some("web"));
    assert_eq!(updated[0].ip_address.as_deref(), Some("127.0.0.1"));

    auth.revoke_device(&owner, credential.device_id)
        .await
        .expect("revoke");
    assert!(
        auth.list_devices(&owner)
            .await
            .expect("list after revoke")
            .is_empty()
    );
}

#[tokio::test]
async fn pairing_ttl_honors_an_allowed_choice() {
    let auth = auth().await;
    let owner = AuthenticatedCredential::host_console_owner();
    let before = Utc::now().timestamp();
    let challenge = auth
        .create_pairing(
            &owner,
            CreatePairingRequest {
                preset: Some(DevicePermissionPreset::Companion),
                requested_scopes: Vec::new(),
                ttl_seconds: Some(900),
            },
        )
        .await
        .expect("issue pairing");
    let expires = DateTime::parse_from_rfc3339(&challenge.expires_at)
        .expect("expires_at")
        .timestamp();
    let elapsed = expires - before;
    assert!(
        (890..=910).contains(&elapsed),
        "expected ~900s ttl, got {elapsed}"
    );
}

#[tokio::test]
async fn pairing_ttl_defaults_to_thirty_minutes_and_honors_a_week() {
    let auth = auth().await;
    let owner = AuthenticatedCredential::host_console_owner();
    let before = Utc::now().timestamp();
    let default_challenge = auth
        .create_pairing(
            &owner,
            CreatePairingRequest {
                preset: Some(DevicePermissionPreset::Companion),
                requested_scopes: Vec::new(),
                ttl_seconds: None,
            },
        )
        .await
        .expect("issue default pairing");
    let default_expires = DateTime::parse_from_rfc3339(&default_challenge.expires_at)
        .expect("expires_at")
        .timestamp();
    let default_elapsed = default_expires - before;
    assert!(
        (1790..=1810).contains(&default_elapsed),
        "expected ~1800s default ttl, got {default_elapsed}"
    );

    let week = 7 * 24 * 60 * 60;
    let long_lived = auth
        .create_pairing(
            &owner,
            CreatePairingRequest {
                preset: Some(DevicePermissionPreset::Companion),
                requested_scopes: Vec::new(),
                ttl_seconds: Some(week),
            },
        )
        .await
        .expect("issue long-lived pairing");
    let long_expires = DateTime::parse_from_rfc3339(&long_lived.expires_at)
        .expect("expires_at")
        .timestamp();
    let long_elapsed = long_expires - before;
    assert!(
        (week - 10..=week + 10).contains(&long_elapsed),
        "expected ~7d ttl, got {long_elapsed}"
    );
}

#[tokio::test]
async fn connect_requests_carry_the_verified_account_to_the_host_console() {
    let auth = auth().await;
    let owner = AuthenticatedCredential::host_console_owner();
    let request = |name: &str| remote_protocol::CreateDeviceConnectRequest {
        device_name: name.to_owned(),
        client_kind: Some("mobile".to_owned()),
        ..Default::default()
    };
    auth.create_connect_request(
        "host-1",
        request("Alice iPhone"),
        None,
        Some("Alice"),
        false,
    )
    .await
    .expect("account request");
    auth.create_connect_request("host-1", request("Bob iPhone"), None, None, false)
        .await
        .expect("plain request");

    let pending = auth.list_connect_requests(&owner).await.expect("list");
    let account_of = |name: &str| {
        pending
            .iter()
            .find(|item| item.device_name == name)
            .map(|item| item.account_display_name.clone())
    };
    assert_eq!(account_of("Alice iPhone"), Some(Some("Alice".to_owned())));
    assert_eq!(account_of("Bob iPhone"), Some(None));
}

#[tokio::test]
async fn same_account_auto_approve_issues_credential_immediately_and_replaces_mobile() {
    use remote_protocol::DeviceConnectRequestStatus;
    let auth = auth().await;
    let owner = AuthenticatedCredential::host_console_owner();
    let request = |name: &str| remote_protocol::CreateDeviceConnectRequest {
        device_name: name.to_owned(),
        client_kind: Some("mobile".to_owned()),
        ..Default::default()
    };

    let first = auth
        .create_connect_request(
            "host-1",
            request("Alice iPhone 15"),
            None,
            Some("Alice"),
            true,
        )
        .await
        .expect("first same-account connect");
    assert_eq!(first.status, DeviceConnectRequestStatus::Approved);
    assert_eq!(first.sas_code.len(), 4);
    let first_cred = first.credential.expect("immediate credential");
    assert!(
        auth.authenticate(&first_cred.access_token)
            .await
            .unwrap()
            .is_some()
    );

    // A second same-account phone smoothly replaces the first without MobileDeviceConflict
    let second = auth
        .create_connect_request(
            "host-1",
            request("Alice iPhone 16"),
            None,
            Some("Alice"),
            true,
        )
        .await
        .expect("second same-account connect");
    assert_eq!(second.status, DeviceConnectRequestStatus::Approved);
    let second_cred = second.credential.expect("second credential");
    assert!(
        auth.authenticate(&first_cred.access_token)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        auth.authenticate(&second_cred.access_token)
            .await
            .unwrap()
            .is_some()
    );

    // Host console sees the active auto-approved entry with SAS code and device ID
    let listed = auth.list_connect_requests(&owner).await.expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].device_name, "Alice iPhone 16");
    assert_eq!(listed[0].status, Some(DeviceConnectRequestStatus::Approved));
    assert_eq!(listed[0].issued_device_id, Some(second_cred.device_id));
    assert_eq!(listed[0].sas_code, second.sas_code);

    // One-click disconnect from the desktop banner revokes the credential and hides the notice
    auth.revoke_device(&owner, second_cred.device_id)
        .await
        .expect("revoke");
    assert!(
        auth.authenticate(&second_cred.access_token)
            .await
            .unwrap()
            .is_none()
    );
    let after_revoke = auth
        .list_connect_requests(&owner)
        .await
        .expect("list after revoke");
    assert!(after_revoke.is_empty());
}

#[tokio::test]
async fn host_sign_out_revokes_only_account_linked_devices() {
    let auth = auth().await;
    let owner = AuthenticatedCredential::host_console_owner();
    let phone = auth
        .create_connect_request(
            "host-1",
            remote_protocol::CreateDeviceConnectRequest {
                device_name: "Alice Pixel".to_owned(),
                client_kind: Some("mobile".to_owned()),
                ..Default::default()
            },
            None,
            Some("Alice"),
            true,
        )
        .await
        .expect("same-account phone")
        .credential
        .expect("phone credential");
    let workstation = auth
        .trust_webrtc_device(
            &owner,
            TrustWebRtcDeviceRequest {
                device_id: DeviceId::new(),
                device_name: "Studio Mac".to_owned(),
                public_key_ed25519: BASE64.encode([7u8; 32]),
                preset: DevicePermissionPreset::Workstation,
            },
        )
        .await
        .expect("paired workstation");

    assert_eq!(
        auth.revoke_account_linked_devices(&owner)
            .await
            .expect("revoke"),
        1
    );
    assert!(
        auth.authenticate(&phone.access_token)
            .await
            .unwrap()
            .is_none()
    );
    let remaining = auth.list_devices(&owner).await.expect("list");
    assert!(
        remaining
            .iter()
            .any(|device| device.device_id == workstation.device_id)
    );
    assert!(
        remaining
            .iter()
            .all(|device| device.device_id != phone.device_id)
    );
    assert_eq!(
        auth.revoke_account_linked_devices(&owner)
            .await
            .expect("second revoke"),
        0
    );
}

#[tokio::test]
async fn server_token_is_active_handles_both_text_and_blob_primary_keys() {
    let auth = auth().await;
    let text_token = "dimo_test_text_id_token_secret";
    let blob_token = "dimo_test_blob_id_token_secret";
    let text_digest = super::TokenDigest::from_secret(text_token);
    let blob_digest = super::TokenDigest::from_secret(blob_token);
    let text_id = uuid::Uuid::new_v4().to_string();
    let blob_id = uuid::Uuid::new_v4().as_bytes().to_vec();

    sqlx::query(
        "INSERT INTO server_access_tokens (id, token_hash, scopes_json, created_at)
         VALUES (?, ?, '[\"*\"]', CURRENT_TIMESTAMP)",
    )
    .bind(&text_id)
    .bind(text_digest.as_bytes().as_slice())
    .execute(&auth.pool)
    .await
    .expect("insert text-id server token");

    let text_cred = auth
        .authenticate(text_token)
        .await
        .expect("auth text")
        .expect("text cred");
    assert!(auth.is_active(&text_cred).await.expect("text active"));

    sqlx::query("UPDATE server_access_tokens SET revoked_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(&text_id)
        .execute(&auth.pool)
        .await
        .expect("revoke text");
    assert!(!auth.is_active(&text_cred).await.expect("text revoked"));

    sqlx::query(
        "INSERT INTO server_access_tokens (id, token_hash, scopes_json, created_at)
         VALUES (?, ?, '[\"*\"]', CURRENT_TIMESTAMP)",
    )
    .bind(&blob_id)
    .bind(blob_digest.as_bytes().as_slice())
    .execute(&auth.pool)
    .await
    .expect("insert blob-id server token");

    let blob_cred = auth
        .authenticate(blob_token)
        .await
        .expect("auth blob")
        .expect("blob cred");
    assert!(auth.is_active(&blob_cred).await.expect("blob active"));

    sqlx::query("UPDATE server_access_tokens SET revoked_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(&blob_id)
        .execute(&auth.pool)
        .await
        .expect("revoke blob");
    assert!(!auth.is_active(&blob_cred).await.expect("blob revoked"));
}

#[tokio::test]
async fn create_connect_request_never_reuses_pending_request_by_device_name_or_pubkey() {
    let auth = auth().await;
    let owner = AuthenticatedCredential::host_console_owner();

    let victim_name_req = auth
        .create_connect_request(
            "host-1",
            remote_protocol::CreateDeviceConnectRequest {
                device_name: "Alice iPhone".to_owned(),
                client_kind: Some("mobile".to_owned()),
                ..Default::default()
            },
            Some("10.0.0.10"),
            Some("Alice"),
            false,
        )
        .await
        .expect("victim name request");

    let attacker_name_req = auth
        .create_connect_request(
            "host-1",
            remote_protocol::CreateDeviceConnectRequest {
                device_name: "Alice iPhone".to_owned(),
                client_kind: Some("mobile".to_owned()),
                ..Default::default()
            },
            Some("10.0.0.99"),
            None,
            false,
        )
        .await
        .expect("attacker name request");

    assert_ne!(
        victim_name_req.request_id, attacker_name_req.request_id,
        "unauthenticated caller guessing device_name must never hijack existing request_id"
    );
    assert_ne!(victim_name_req.sas_code, attacker_name_req.sas_code);

    let shared_pubkey = BASE64.encode([42u8; 32]);
    let victim_pk_req = auth
        .create_connect_request(
            "host-1",
            remote_protocol::CreateDeviceConnectRequest {
                device_name: "Studio Mac".to_owned(),
                public_key_ed25519: Some(shared_pubkey.clone()),
                ..Default::default()
            },
            Some("10.0.0.11"),
            None,
            false,
        )
        .await
        .expect("victim pubkey request");

    let attacker_pk_req = auth
        .create_connect_request(
            "host-1",
            remote_protocol::CreateDeviceConnectRequest {
                device_name: "Spoofed Mac".to_owned(),
                public_key_ed25519: Some(shared_pubkey),
                ..Default::default()
            },
            Some("10.0.0.88"),
            None,
            false,
        )
        .await
        .expect("attacker pubkey request");

    assert_ne!(
        victim_pk_req.request_id, attacker_pk_req.request_id,
        "unauthenticated caller replaying public_key_ed25519 must never hijack existing request_id"
    );

    let pending = auth.list_connect_requests(&owner).await.expect("list");
    let victim_entry = pending
        .iter()
        .find(|item| item.request_id == victim_name_req.request_id)
        .expect("victim request preserved");
    assert_eq!(victim_entry.ip_address.as_deref(), Some("10.0.0.10"));
    assert_eq!(victim_entry.account_display_name.as_deref(), Some("Alice"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn poll_connect_request_delivers_approved_credential_exactly_once_under_concurrency() {
    use std::{sync::Arc, time::Duration};

    use remote_protocol::DeviceConnectRequestStatus;
    use sqlx::sqlite::SqliteJournalMode;
    use tokio::sync::Barrier;

    let dir = tempfile::TempDir::new().expect("tempdir");
    let db_path = dir.path().join("auth-poll-concurrency.sqlite");
    let options = SqliteConnectOptions::new()
        .filename(&db_path)
        .create_if_missing(true)
        .foreign_keys(false)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_secs(5));
    let migrate_pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .expect("migrate pool");
    sqlx::migrate!("../db/migrations")
        .run(&migrate_pool)
        .await
        .expect("migrations");
    migrate_pool.close().await;

    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(options)
        .await
        .expect("multi-conn pool");
    let auth = Arc::new(SqliteServerAuth::new(pool));
    let owner = AuthenticatedCredential::host_console_owner();

    let pending = auth
        .create_connect_request(
            "host-1",
            remote_protocol::CreateDeviceConnectRequest {
                device_name: "Race Phone".to_owned(),
                client_kind: Some("mobile".to_owned()),
                ..Default::default()
            },
            None,
            None,
            false,
        )
        .await
        .expect("create connect request");
    auth.respond_connect_request(&owner, pending.request_id, true)
        .await
        .expect("approve connect request");

    let workers = 12;
    let barrier = Arc::new(Barrier::new(workers));
    let mut handles = Vec::with_capacity(workers);
    for _ in 0..workers {
        let auth = Arc::clone(&auth);
        let barrier = Arc::clone(&barrier);
        let request_id = pending.request_id;
        handles.push(tokio::spawn(async move {
            barrier.wait().await;
            auth.poll_connect_request("host-1", request_id).await
        }));
    }

    let mut credentials_received = Vec::new();
    for handle in handles {
        let response = handle
            .await
            .expect("task join")
            .expect("poll should succeed");
        assert_eq!(response.status, DeviceConnectRequestStatus::Approved);
        if let Some(cred) = response.credential {
            credentials_received.push(cred);
        }
    }
    assert_eq!(
        credentials_received.len(),
        1,
        "approved credential must be delivered atomically to at most one poller"
    );
    assert!(
        auth.authenticate(&credentials_received[0].access_token)
            .await
            .expect("authenticate")
            .is_some()
    );
}
