use super::*;

#[test]
fn load_or_create_host_id_migrates_legacy_e2ee_keypair_without_losing_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let legacy_path = host_identity_path(dir.path());
    let e2ee_path = host_e2ee_identity_path(dir.path());
    assert_ne!(legacy_path, e2ee_path);

    let legacy_e2ee_json = serde_json::json!({
        "pkcs8B64": "legacy-pkcs8-payload",
        "publicKeyEd25519": "legacy-pubkey-payload"
    })
    .to_string();
    std::fs::write(&legacy_path, &legacy_e2ee_json).expect("write legacy e2ee file");

    let host_id = load_or_create_host_id(dir.path()).expect("create host_id");
    assert!(!host_id.is_empty());

    // `host-identity.json` now holds `host_id` cleanly.
    assert_eq!(
        read_host_id_file(&legacy_path).as_deref(),
        Some(host_id.as_str())
    );

    // Legacy E2EE keypair was atomically preserved to `host-e2ee-identity.json`.
    let migrated_raw =
        std::fs::read_to_string(&e2ee_path).expect("migrated host-e2ee-identity.json");
    let migrated_val: serde_json::Value =
        serde_json::from_str(&migrated_raw).expect("valid migrated JSON");
    assert_eq!(migrated_val["pkcs8B64"], "legacy-pkcs8-payload");
    assert_eq!(migrated_val["publicKeyEd25519"], "legacy-pubkey-payload");
}

#[test]
fn write_host_id_file_atomic_preserves_legacy_e2ee_when_migration_fails() {
    let dir = tempfile::tempdir().expect("temp dir");
    let legacy_path = host_identity_path(dir.path());
    let e2ee_path = host_e2ee_identity_path(dir.path());

    let legacy_e2ee_json = serde_json::json!({
        "pkcs8B64": "legacy-pkcs8-must-survive",
        "publicKeyEd25519": "legacy-pubkey-must-survive"
    })
    .to_string();
    std::fs::write(&legacy_path, &legacy_e2ee_json).expect("write legacy e2ee file");

    // Occupy `host-e2ee-identity.json` with a directory so migration cannot write the file.
    std::fs::create_dir(&e2ee_path).expect("create blocking directory at e2ee path");

    let err = write_host_id_file_atomic(&legacy_path, "new-host-id-should-not-overwrite")
        .expect_err("must fail instead of overwriting legacy keypair");
    assert!(
        e2ee_path.is_dir(),
        "blocking directory remains untouched (err={err})"
    );

    // Original legacy Ed25519 JSON in `host-identity.json` must remain untouched.
    let preserved =
        std::fs::read_to_string(&legacy_path).expect("legacy host-identity.json still readable");
    assert_eq!(preserved, legacy_e2ee_json);
}

#[test]
fn write_host_id_file_atomic_never_clobbers_existing_valid_e2ee_identity() {
    let dir = tempfile::tempdir().expect("temp dir");
    let legacy_path = host_identity_path(dir.path());
    let e2ee_path = host_e2ee_identity_path(dir.path());

    let existing_e2ee_json = serde_json::json!({
        "pkcs8B64": "existing-e2ee-pkcs8",
        "publicKeyEd25519": "existing-e2ee-pubkey"
    })
    .to_string();
    let legacy_e2ee_json = serde_json::json!({
        "pkcs8B64": "legacy-e2ee-pkcs8",
        "publicKeyEd25519": "legacy-e2ee-pubkey"
    })
    .to_string();
    std::fs::write(&e2ee_path, &existing_e2ee_json).expect("write existing e2ee file");
    std::fs::write(&legacy_path, &legacy_e2ee_json).expect("write legacy e2ee file");

    let host_id =
        write_host_id_file_atomic(&legacy_path, "host-id-after-existing-e2ee").expect("ok");
    assert_eq!(host_id, "host-id-after-existing-e2ee");
    assert_eq!(
        std::fs::read_to_string(&e2ee_path).expect("read e2ee"),
        existing_e2ee_json,
        "existing valid host-e2ee-identity.json must not be clobbered"
    );
    assert_eq!(
        read_host_id_file(&legacy_path).as_deref(),
        Some("host-id-after-existing-e2ee")
    );
}
