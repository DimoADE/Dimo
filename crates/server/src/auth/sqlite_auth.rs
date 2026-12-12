use super::*;

#[async_trait]
impl ServerAuth for SqliteServerAuth {
    fn sqlite_pool(&self) -> Option<&SqlitePool> {
        Some(&self.pool)
    }

    async fn authenticate(
        &self,
        candidate: &str,
    ) -> Result<Option<AuthenticatedCredential>, AuthStoreError> {
        let digest = TokenDigest::from_secret(candidate);
        let prefer_device = candidate.starts_with("vbx_device_");

        if !prefer_device
            && let Some(row) = sqlx::query(
                "SELECT lower(hex(id)) AS id_key, scopes_json
                 FROM server_access_tokens
                 WHERE token_hash = ? AND revoked_at IS NULL
                 LIMIT 1",
            )
            .bind(digest.as_bytes().as_slice())
            .fetch_optional(&self.read_pool)
            .await?
        {
            return Ok(Some(AuthenticatedCredential {
                credential_id: row.try_get("id_key")?,
                kind: CredentialKind::Server,
                subject: "server-token".to_owned(),
                device_id: None,
                scopes: parse_scopes(row.try_get("scopes_json")?)?,
            }));
        }

        if let Some(row) = sqlx::query(
            "SELECT id, device_name, scopes_json
             FROM server_device_credentials
             WHERE token_hash = ? AND revoked_at_unix IS NULL
             LIMIT 1",
        )
        .bind(digest.as_bytes().as_slice())
        .fetch_optional(&self.read_pool)
        .await?
        {
            let id: String = row.try_get("id")?;
            let device_id = id
                .parse()
                .map_err(|error| sqlx::Error::Protocol(format!("invalid device id: {error}")))?;
            return Ok(Some(AuthenticatedCredential {
                credential_id: id,
                kind: CredentialKind::Device,
                subject: format!("device:{}", row.try_get::<String, _>("device_name")?),
                device_id: Some(device_id),
                scopes: parse_scopes(row.try_get("scopes_json")?)?,
            }));
        }

        if prefer_device
            && let Some(row) = sqlx::query(
                "SELECT lower(hex(id)) AS id_key, scopes_json
                 FROM server_access_tokens
                 WHERE token_hash = ? AND revoked_at IS NULL
                 LIMIT 1",
            )
            .bind(digest.as_bytes().as_slice())
            .fetch_optional(&self.read_pool)
            .await?
        {
            return Ok(Some(AuthenticatedCredential {
                credential_id: row.try_get("id_key")?,
                kind: CredentialKind::Server,
                subject: "server-token".to_owned(),
                device_id: None,
                scopes: parse_scopes(row.try_get("scopes_json")?)?,
            }));
        }

        Ok(None)
    }

    async fn is_active(
        &self,
        credential: &AuthenticatedCredential,
    ) -> Result<bool, AuthStoreError> {
        let active: i64 = match credential.kind {
            CredentialKind::Server => {
                if let Some(id_bytes) = decode_hex_blob(&credential.credential_id) {
                    if let Ok(id_text) = std::str::from_utf8(&id_bytes) {
                        sqlx::query(
                            "SELECT EXISTS(
                                SELECT 1 FROM server_access_tokens
                                WHERE id IN (?1, ?2) AND revoked_at IS NULL
                            ) AS active",
                        )
                        .bind(&id_bytes)
                        .bind(id_text)
                        .fetch_one(&self.read_pool)
                        .await?
                        .try_get("active")?
                    } else {
                        sqlx::query(
                            "SELECT EXISTS(
                                SELECT 1 FROM server_access_tokens
                                WHERE id = ? AND revoked_at IS NULL
                            ) AS active",
                        )
                        .bind(&id_bytes)
                        .fetch_one(&self.read_pool)
                        .await?
                        .try_get("active")?
                    }
                } else {
                    sqlx::query(
                        "SELECT EXISTS(
                            SELECT 1 FROM server_access_tokens
                            WHERE lower(hex(id)) = ? AND revoked_at IS NULL
                        ) AS active",
                    )
                    .bind(&credential.credential_id)
                    .fetch_one(&self.read_pool)
                    .await?
                    .try_get("active")?
                }
            }
            CredentialKind::Device => sqlx::query(
                "SELECT EXISTS(
                    SELECT 1 FROM server_device_credentials
                    WHERE id = ? AND revoked_at_unix IS NULL
                ) AS active",
            )
            .bind(&credential.credential_id)
            .fetch_one(&self.read_pool)
            .await?
            .try_get("active")?,
        };
        Ok(active == 1)
    }

    async fn create_pairing(
        &self,
        creator: &AuthenticatedCredential,
        request: CreatePairingRequest,
    ) -> Result<PairingChallenge, AuthStoreError> {
        if !creator.allows("device.pair") {
            return Err(AuthStoreError::Forbidden);
        }
        let ttl_seconds = match request.ttl_seconds {
            Some(seconds) if seconds == resolve_pairing_ttl_seconds(Some(seconds)) => seconds,
            _ => self.pairing_ttl_seconds,
        };
        let scopes = resolve_pairing_scopes(&creator.scopes, request)?;
        let pairing_id = PairingId::new();
        let pairing_token = remote_protocol::issue_connection_code();
        let digest = TokenDigest::from_secret(&pairing_token);
        let created_at = self.now();
        let expires_at = created_at.saturating_add(ttl_seconds);
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO server_pairing_challenges
             (id, token_hash, scopes_json, created_by_token_id, created_at_unix, expires_at_unix)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(pairing_id.to_string())
        .bind(digest.as_bytes().as_slice())
        .bind(serde_json::to_string(&scopes).expect("scopes serialize"))
        .bind(&creator.credential_id)
        .bind(created_at)
        .bind(expires_at)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "INSERT INTO server_auth_audit_events
             (id, event_kind, actor_credential_id, actor_device_id, target_id, outcome,
              occurred_at_unix)
             VALUES (?, 'pairing_created', ?, ?, ?, 'succeeded', ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(&creator.credential_id)
        .bind(creator.device_id.map(|device_id| device_id.to_string()))
        .bind(pairing_id.to_string())
        .bind(created_at)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(PairingChallenge {
            pairing_id,
            pairing_token,
            expires_at: unix_timestamp(expires_at),
            requested_scopes: scopes,
        })
    }

    async fn redeem_pairing(
        &self,
        request: RedeemPairingRequest,
    ) -> Result<DeviceCredential, AuthStoreError> {
        let device_name = request.device_name.trim();
        if device_name.is_empty() || device_name.len() > 128 {
            return Err(AuthStoreError::InvalidDeviceName);
        }
        let digest = TokenDigest::from_secret(&remote_protocol::canonical_pairing_token(
            &request.pairing_token,
        ));
        let now = self.now();
        let mut tx = db::begin_immediate_tx(&self.pool).await?;
        let Some(row) = sqlx::query(
            "SELECT id, scopes_json, expires_at_unix, redeemed_at_unix
             FROM server_pairing_challenges
             WHERE token_hash = ?
             LIMIT 1",
        )
        .bind(digest.as_bytes().as_slice())
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Err(AuthStoreError::InvalidPairing);
        };
        if row.try_get::<Option<i64>, _>("redeemed_at_unix")?.is_some() {
            return Err(AuthStoreError::PairingRedeemed);
        }
        if row.try_get::<i64, _>("expires_at_unix")? <= now {
            return Err(AuthStoreError::PairingExpired);
        }
        let pairing_id: String = row.try_get("id")?;
        let scopes: Vec<String> =
            serde_json::from_str(row.try_get("scopes_json")?).map_err(|error| {
                sqlx::Error::Protocol(format!("invalid pairing scopes: {error}"))
            })?;
        let preset = infer_preset(&scopes);
        let client_kind = request
            .client_kind
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| infer_client_kind(device_name, preset, None, false));
        let canonical_pubkey = match request.public_key_ed25519.as_deref() {
            Some(raw) => Some(parse_ed25519_public_key(raw)?.1),
            None => None,
        };

        if client_kind == "mobile"
            && !request.replace_existing_mobile
            && let Some((existing_device_id, existing_device_name)) =
                find_conflicting_mobile_device(&mut tx, device_name, canonical_pubkey.as_deref())
                    .await?
        {
            return Err(AuthStoreError::MobileDeviceConflict {
                existing_device_id,
                existing_device_name,
            });
        }

        let claimed = sqlx::query(
            "UPDATE server_pairing_challenges
             SET redeemed_at_unix = ?
             WHERE id = ? AND redeemed_at_unix IS NULL AND expires_at_unix > ?",
        )
        .bind(now)
        .bind(&pairing_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        if claimed.rows_affected() != 1 {
            return Err(AuthStoreError::PairingRedeemed);
        }

        let device_id = DeviceId::new();
        let access_token = format!(
            "vbx_device_{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        let device_digest = TokenDigest::from_secret(&access_token);
        if client_kind == "mobile" {
            revoke_all_active_mobile_devices(&mut tx, now).await?;
        } else if let Some(ref pubkey) = canonical_pubkey {
            sqlx::query(
                "UPDATE server_device_credentials
                 SET revoked_at_unix = ?
                 WHERE public_key_ed25519 = ? AND revoked_at_unix IS NULL",
            )
            .bind(now)
            .bind(pubkey)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            "INSERT INTO server_device_credentials
             (id, token_hash, device_name, scopes_json, created_at_unix, client_kind,
              last_connected_at_unix, public_key_ed25519)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(device_id.to_string())
        .bind(device_digest.as_bytes().as_slice())
        .bind(device_name)
        .bind(serde_json::to_string(&scopes).expect("scopes serialize"))
        .bind(now)
        .bind(&client_kind)
        .bind(now)
        .bind(canonical_pubkey)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO server_auth_audit_events
             (id, event_kind, actor_credential_id, actor_device_id, target_id, outcome,
              occurred_at_unix)
             VALUES (?, 'pairing_redeemed', NULL, NULL, ?, 'succeeded', ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(device_id.to_string())
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(DeviceCredential {
            device_id,
            access_token,
            scopes,
        })
    }

    async fn revoke_device(
        &self,
        actor: &AuthenticatedCredential,
        device_id: DeviceId,
    ) -> Result<RevokeDeviceResponse, AuthStoreError> {
        if !actor.allows("device.revoke") {
            return Err(AuthStoreError::Forbidden);
        }
        let now = self.now();
        let mut transaction = self.pool.begin().await?;
        let result = sqlx::query(
            "UPDATE server_device_credentials
             SET revoked_at_unix = ?
             WHERE id = ? AND revoked_at_unix IS NULL",
        )
        .bind(now)
        .bind(device_id.to_string())
        .execute(&mut *transaction)
        .await?;
        if result.rows_affected() != 1 {
            return Err(AuthStoreError::DeviceNotFound);
        }
        sqlx::query(
            "INSERT INTO server_auth_audit_events
             (id, event_kind, actor_credential_id, actor_device_id, target_id, outcome,
              occurred_at_unix)
             VALUES (?, 'device_revoked', ?, ?, ?, 'succeeded', ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(&actor.credential_id)
        .bind(actor.device_id.map(|device_id| device_id.to_string()))
        .bind(device_id.to_string())
        .bind(now)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(RevokeDeviceResponse {
            device_id,
            revoked: true,
        })
    }

    async fn list_devices(
        &self,
        actor: &AuthenticatedCredential,
    ) -> Result<Vec<PairedDeviceRecord>, AuthStoreError> {
        if !actor.allows("device.pair") && !actor.allows("device.revoke") {
            return Err(AuthStoreError::Forbidden);
        }
        let rows = sqlx::query(
            "SELECT id, device_name, scopes_json, created_at_unix,
                    client_kind, last_ip, last_connected_at_unix, public_key_ed25519
             FROM server_device_credentials
             WHERE revoked_at_unix IS NULL
             ORDER BY COALESCE(last_connected_at_unix, created_at_unix) DESC, created_at_unix DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut devices = Vec::with_capacity(rows.len());
        for row in rows {
            let id: String = row.try_get("id")?;
            let device_id = id
                .parse()
                .map_err(|error| sqlx::Error::Protocol(format!("invalid device id: {error}")))?;
            let scopes: Vec<String> =
                serde_json::from_str(row.try_get("scopes_json")?).map_err(|error| {
                    sqlx::Error::Protocol(format!("invalid device scopes: {error}"))
                })?;
            let device_name: String = row.try_get("device_name")?;
            let created_at_unix: i64 = row.try_get("created_at_unix")?;
            let preset = infer_preset(&scopes);
            let stored_client_kind: Option<String> = row.try_get("client_kind").ok().flatten();
            let client_kind = stored_client_kind
                .filter(|value| !value.trim().is_empty())
                .or_else(|| Some(infer_client_kind(&device_name, preset, None, false)));
            let ip_address: Option<String> = row
                .try_get::<Option<String>, _>("last_ip")
                .ok()
                .flatten()
                .filter(|value| !value.trim().is_empty());
            let last_connected_at_unix: Option<i64> =
                row.try_get("last_connected_at_unix").ok().flatten();
            let public_key_ed25519: Option<String> = row
                .try_get::<Option<String>, _>("public_key_ed25519")
                .ok()
                .flatten()
                .filter(|value| !value.trim().is_empty());
            devices.push(PairedDeviceRecord {
                device_id,
                device_name,
                created_at: unix_timestamp(created_at_unix),
                preset,
                scopes,
                client_kind,
                ip_address,
                last_connected_at: Some(unix_timestamp(
                    last_connected_at_unix.unwrap_or(created_at_unix),
                )),
                public_key_ed25519,
            });
        }
        Ok(devices)
    }

    async fn record_device_connection(
        &self,
        device_id: DeviceId,
        client_kind: Option<&str>,
        ip_address: Option<&str>,
    ) -> Result<(), AuthStoreError> {
        let now = self.now();
        sqlx::query(
            "UPDATE server_device_credentials
             SET client_kind = COALESCE(?, client_kind),
                 last_ip = COALESCE(?, last_ip),
                 last_connected_at_unix = ?
             WHERE id = ? AND revoked_at_unix IS NULL",
        )
        .bind(client_kind)
        .bind(ip_address)
        .bind(now)
        .bind(device_id.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn create_connect_request(
        &self,
        host_id: &str,
        request: CreateDeviceConnectRequest,
        ip_address: Option<&str>,
        account_display_name: Option<&str>,
        auto_approve: bool,
    ) -> Result<PollDeviceConnectResponse, AuthStoreError> {
        let device_name = request.device_name.trim();
        if device_name.is_empty() || device_name.len() > 128 {
            return Err(AuthStoreError::InvalidDeviceName);
        }
        let parsed_pubkey = match request
            .public_key_ed25519
            .as_deref()
            .filter(|v| !v.trim().is_empty())
        {
            Some(raw) => Some(parse_ed25519_public_key(raw)?),
            None => None,
        };
        let client_kind = request
            .client_kind
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                infer_client_kind(
                    device_name,
                    Some(DevicePermissionPreset::Companion),
                    None,
                    false,
                )
            });

        let now = self.now();
        let expires_at = now.saturating_add(180);
        let host_name = utils::net::local_hostname();

        if auto_approve && account_display_name.is_some() {
            let request_id = PairingId::new();
            let request_id_str = request_id.to_string();
            let host_bytes: [u8; 32] = Sha256::digest(host_id.as_bytes()).into();
            let device_bytes: [u8; 32] = match parsed_pubkey {
                Some((bytes, _)) => bytes,
                None => Sha256::digest(device_name.as_bytes()).into(),
            };
            let nonce = request
                .session_nonce
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or(&request_id_str);
            let sas_code = compute_sas_code(&host_bytes, &device_bytes, nonce);
            let canonical_pubkey = parsed_pubkey.map(|(_, pk)| pk);

            let owner = AuthenticatedCredential::host_console_owner();
            let preset = request.preset.unwrap_or_else(|| {
                if client_kind == "mobile" {
                    DevicePermissionPreset::Companion
                } else {
                    DevicePermissionPreset::Workstation
                }
            });
            let scopes = resolve_pairing_scopes(
                &owner.scopes,
                CreatePairingRequest {
                    preset: Some(preset),
                    requested_scopes: Vec::new(),
                    ttl_seconds: None,
                },
            )?;
            let device_id = DeviceId::new();
            let access_token = format!(
                "vbx_device_{}{}",
                Uuid::new_v4().simple(),
                Uuid::new_v4().simple()
            );
            let device_digest = TokenDigest::from_secret(&access_token);

            let mut tx = db::begin_immediate_tx(&self.pool).await?;
            if client_kind == "mobile" {
                revoke_all_active_mobile_devices(&mut tx, now).await?;
            } else if let Some(ref pubkey) = canonical_pubkey {
                sqlx::query(
                    "UPDATE server_device_credentials
                     SET revoked_at_unix = ?
                     WHERE public_key_ed25519 = ? AND revoked_at_unix IS NULL",
                )
                .bind(now)
                .bind(pubkey)
                .execute(&mut *tx)
                .await?;
            }

            sqlx::query(
                "INSERT INTO server_device_credentials
                 (id, token_hash, device_name, scopes_json, created_at_unix, client_kind,
                  last_ip, last_connected_at_unix, public_key_ed25519)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(device_id.to_string())
            .bind(device_digest.as_bytes().as_slice())
            .bind(device_name)
            .bind(serde_json::to_string(&scopes).expect("scopes serialize"))
            .bind(now)
            .bind(&client_kind)
            .bind(ip_address)
            .bind(now)
            .bind(&canonical_pubkey)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "INSERT INTO server_device_connect_requests
                 (id, device_name, client_kind, ip_address, public_key_ed25519, sas_code,
                  status, created_at_unix, expires_at_unix, responded_at_unix,
                  account_display_name, issued_device_id)
                 VALUES (?, ?, ?, ?, ?, ?, 'approved', ?, ?, ?, ?, ?)",
            )
            .bind(&request_id_str)
            .bind(device_name)
            .bind(&client_kind)
            .bind(ip_address)
            .bind(&canonical_pubkey)
            .bind(&sas_code)
            .bind(now)
            .bind(expires_at)
            .bind(now)
            .bind(account_display_name)
            .bind(device_id.to_string())
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "INSERT INTO server_auth_audit_events
                 (id, event_kind, actor_credential_id, actor_device_id, target_id, outcome,
                  occurred_at_unix)
                 VALUES (?, 'pairing_redeemed', ?, NULL, ?, 'succeeded', ?)",
            )
            .bind(Uuid::new_v4().to_string())
            .bind(&owner.credential_id)
            .bind(device_id.to_string())
            .bind(now)
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;

            return Ok(PollDeviceConnectResponse {
                request_id,
                host_id: host_id.to_owned(),
                host_name,
                sas_code,
                status: DeviceConnectRequestStatus::Approved,
                expires_at: unix_timestamp(expires_at),
                credential: Some(DeviceCredential {
                    device_id,
                    access_token,
                    scopes,
                }),
            });
        }

        let request_id = PairingId::new();
        let request_id_str = request_id.to_string();
        let host_bytes: [u8; 32] = Sha256::digest(host_id.as_bytes()).into();
        let device_bytes: [u8; 32] = match parsed_pubkey {
            Some((bytes, _)) => bytes,
            None => Sha256::digest(device_name.as_bytes()).into(),
        };
        let nonce = request
            .session_nonce
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&request_id_str);
        let sas_code = compute_sas_code(&host_bytes, &device_bytes, nonce);
        let canonical_pubkey = parsed_pubkey.map(|(_, pk)| pk);

        sqlx::query(
            "INSERT INTO server_device_connect_requests
             (id, device_name, client_kind, ip_address, public_key_ed25519, sas_code,
              status, created_at_unix, expires_at_unix, account_display_name)
      VALUES (?, ?, ?, ?, ?, ?, 'pending', ?, ?, ?)",
        )
        .bind(&request_id_str)
        .bind(device_name)
        .bind(&client_kind)
        .bind(ip_address)
        .bind(canonical_pubkey)
        .bind(&sas_code)
        .bind(now)
        .bind(expires_at)
        .bind(account_display_name)
        .execute(&self.pool)
        .await?;

        Ok(PollDeviceConnectResponse {
            request_id,
            host_id: host_id.to_owned(),
            host_name,
            sas_code,
            status: DeviceConnectRequestStatus::Pending,
            expires_at: unix_timestamp(expires_at),
            credential: None,
        })
    }

    async fn poll_connect_request(
        &self,
        host_id: &str,
        request_id: PairingId,
    ) -> Result<PollDeviceConnectResponse, AuthStoreError> {
        let now = self.now();
        let id_str = request_id.to_string();

        let mut tx = db::begin_immediate_tx(&self.pool).await?;

        let Some(row) = sqlx::query(
            "SELECT sas_code, status, issued_credential_json, expires_at_unix
             FROM server_device_connect_requests
             WHERE id = ?
             LIMIT 1",
        )
        .bind(&id_str)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Err(AuthStoreError::InvalidPairing);
        };

        let sas_code: String = row.try_get("sas_code")?;
        let raw_status: String = row.try_get("status")?;
        let expires_at_unix: i64 = row.try_get("expires_at_unix")?;
        let issued_json: Option<String> = row.try_get("issued_credential_json")?;

        let status = match raw_status.as_str() {
            "approved" => DeviceConnectRequestStatus::Approved,
            "rejected" => DeviceConnectRequestStatus::Rejected,
            _ if expires_at_unix <= now => DeviceConnectRequestStatus::Expired,
            _ => DeviceConnectRequestStatus::Pending,
        };

        let credential = if status == DeviceConnectRequestStatus::Approved {
            if let Some(json_str) = issued_json {
                let updated = sqlx::query(
                    "UPDATE server_device_connect_requests
                     SET issued_credential_json = NULL
                     WHERE id = ? AND status = 'approved' AND issued_credential_json IS NOT NULL",
                )
                .bind(&id_str)
                .execute(&mut *tx)
                .await?;
                if updated.rows_affected() == 1 {
                    serde_json::from_str::<DeviceCredential>(&json_str).ok()
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        tx.commit().await?;

        Ok(PollDeviceConnectResponse {
            request_id,
            host_id: host_id.to_owned(),
            host_name: utils::net::local_hostname(),
            sas_code,
            status,
            expires_at: unix_timestamp(expires_at_unix),
            credential,
        })
    }

    async fn list_connect_requests(
        &self,
        actor: &AuthenticatedCredential,
    ) -> Result<Vec<PendingDeviceConnectRequest>, AuthStoreError> {
        if !actor.allows("device.pair") {
            return Err(AuthStoreError::Forbidden);
        }
        let now = self.now();
        let recent_auto_cutoff = now.saturating_sub(15);
        let rows = sqlx::query(
            "SELECT r.id, r.device_name, r.client_kind, r.ip_address, r.public_key_ed25519,
                    r.sas_code, r.status, r.created_at_unix, r.expires_at_unix,
                    r.account_display_name, r.issued_device_id
             FROM server_device_connect_requests r
             WHERE (r.status = 'pending' AND r.expires_at_unix > ?)
                OR (r.status = 'approved'
                    AND r.account_display_name IS NOT NULL
                    AND r.issued_device_id IS NOT NULL
                    AND r.responded_at_unix >= ?
                    AND EXISTS (
                        SELECT 1 FROM server_device_credentials d
                        WHERE d.id = r.issued_device_id AND d.revoked_at_unix IS NULL
                    ))
             ORDER BY CASE WHEN r.status = 'pending' THEN 0 ELSE 1 END ASC,
                      r.created_at_unix DESC",
        )
        .bind(now)
        .bind(recent_auto_cutoff)
        .fetch_all(&self.pool)
        .await?;

        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let id_str: String = row.try_get("id")?;
            let Ok(request_id) = id_str.parse::<PairingId>() else {
                continue;
            };
            let created_at_unix: i64 = row.try_get("created_at_unix")?;
            let expires_at_unix: i64 = row.try_get("expires_at_unix")?;
            let raw_status: String = row.try_get("status")?;
            let status = if raw_status == "approved" {
                Some(DeviceConnectRequestStatus::Approved)
            } else {
                Some(DeviceConnectRequestStatus::Pending)
            };
            let issued_device_id = row
                .try_get::<Option<String>, _>("issued_device_id")
                .ok()
                .flatten()
                .and_then(|raw| raw.parse::<DeviceId>().ok());
            items.push(PendingDeviceConnectRequest {
                request_id,
                device_name: row.try_get("device_name")?,
                client_kind: row.try_get("client_kind")?,
                ip_address: row
                    .try_get::<Option<String>, _>("ip_address")
                    .ok()
                    .flatten()
                    .filter(|v| !v.trim().is_empty()),
                public_key_ed25519: row
                    .try_get::<Option<String>, _>("public_key_ed25519")
                    .ok()
                    .flatten()
                    .filter(|v| !v.trim().is_empty()),
                sas_code: row.try_get("sas_code")?,
                created_at: unix_timestamp(created_at_unix),
                expires_at: unix_timestamp(expires_at_unix),
                account_display_name: row.try_get("account_display_name")?,
                status,
                issued_device_id,
            });
        }
        Ok(items)
    }

    async fn respond_connect_request(
        &self,
        actor: &AuthenticatedCredential,
        request_id: PairingId,
        approve: bool,
    ) -> Result<(), AuthStoreError> {
        if !actor.allows("device.pair") {
            return Err(AuthStoreError::Forbidden);
        }
        let now = self.now();
        let id_str = request_id.to_string();

        if !approve {
            let updated = sqlx::query(
                "UPDATE server_device_connect_requests
                 SET status = 'rejected', responded_at_unix = ?
                 WHERE id = ? AND status = 'pending'",
            )
            .bind(now)
            .bind(&id_str)
            .execute(&self.pool)
            .await?;
            if updated.rows_affected() == 0 {
                return Err(AuthStoreError::InvalidPairing);
            }
            return Ok(());
        }

        let mut tx = db::begin_immediate_tx(&self.pool).await?;
        let Some(row) = sqlx::query(
            "SELECT device_name, client_kind, ip_address, public_key_ed25519, status, expires_at_unix
             FROM server_device_connect_requests
             WHERE id = ?
             LIMIT 1",
        )
        .bind(&id_str)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Err(AuthStoreError::InvalidPairing);
        };

        let status: String = row.try_get("status")?;
        let expires_at_unix: i64 = row.try_get("expires_at_unix")?;
        if status != "pending" {
            return Err(AuthStoreError::PairingRedeemed);
        }
        if expires_at_unix <= now {
            return Err(AuthStoreError::PairingExpired);
        }

        let device_name: String = row.try_get("device_name")?;
        let client_kind: String = row.try_get("client_kind")?;
        let ip_address: Option<String> = row.try_get("ip_address")?;
        let public_key_ed25519: Option<String> = row.try_get("public_key_ed25519")?;

        let preset = if client_kind == "mobile" {
            DevicePermissionPreset::Companion
        } else {
            DevicePermissionPreset::Workstation
        };
        let scopes = resolve_pairing_scopes(
            &actor.scopes,
            CreatePairingRequest {
                preset: Some(preset),
                requested_scopes: Vec::new(),
                ttl_seconds: None,
            },
        )?;
        let device_id = DeviceId::new();
        let access_token = format!(
            "vbx_device_{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        let device_digest = TokenDigest::from_secret(&access_token);

        if client_kind == "mobile" {
            revoke_all_active_mobile_devices(&mut tx, now).await?;
        } else if let Some(ref pubkey) = public_key_ed25519 {
            sqlx::query(
                "UPDATE server_device_credentials
                 SET revoked_at_unix = ?
                 WHERE public_key_ed25519 = ? AND revoked_at_unix IS NULL",
            )
            .bind(now)
            .bind(pubkey)
            .execute(&mut *tx)
            .await?;
        }

        sqlx::query(
            "INSERT INTO server_device_credentials
             (id, token_hash, device_name, scopes_json, created_at_unix, client_kind,
              last_ip, last_connected_at_unix, public_key_ed25519)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(device_id.to_string())
        .bind(device_digest.as_bytes().as_slice())
        .bind(&device_name)
        .bind(serde_json::to_string(&scopes).expect("scopes serialize"))
        .bind(now)
        .bind(&client_kind)
        .bind(ip_address)
        .bind(now)
        .bind(&public_key_ed25519)
        .execute(&mut *tx)
        .await?;

        let credential = DeviceCredential {
            device_id,
            access_token,
            scopes,
        };
        let credential_json =
            serde_json::to_string(&credential).expect("credential serializes");

        let claimed = sqlx::query(
            "UPDATE server_device_connect_requests
             SET status = 'approved', issued_credential_json = ?, responded_at_unix = ?,
                 issued_device_id = ?
             WHERE id = ? AND status = 'pending'",
        )
        .bind(credential_json)
        .bind(now)
        .bind(device_id.to_string())
        .bind(&id_str)
        .execute(&mut *tx)
        .await?;
        if claimed.rows_affected() != 1 {
            return Err(AuthStoreError::PairingRedeemed);
        }

        sqlx::query(
            "INSERT INTO server_auth_audit_events
             (id, event_kind, actor_credential_id, actor_device_id, target_id, outcome,
              occurred_at_unix)
             VALUES (?, 'pairing_redeemed', ?, ?, ?, 'succeeded', ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(&actor.credential_id)
        .bind(actor.device_id.map(|id| id.to_string()))
        .bind(device_id.to_string())
        .bind(now)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(())
    }
}

impl SqliteServerAuth {
    /// Revokes every device admitted because it shares the Dimo account signed in on this
    /// Host. Called when the Host signs out, since that account no longer vouches for them.
    /// Live WebSockets of the revoked devices close on their next revocation check.
    pub async fn revoke_account_linked_devices(
        &self,
        actor: &AuthenticatedCredential,
    ) -> Result<u64, AuthStoreError> {
        if !actor.allows("device.revoke") {
            return Err(AuthStoreError::Forbidden);
        }
        let now = self.now();
        let mut transaction = self.pool.begin().await?;
        let device_ids: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT d.id
             FROM server_device_credentials d
             JOIN server_device_connect_requests r ON r.issued_device_id = d.id
             WHERE d.revoked_at_unix IS NULL AND r.account_display_name IS NOT NULL",
        )
        .fetch_all(&mut *transaction)
        .await?;
        for device_id in &device_ids {
            sqlx::query(
                "UPDATE server_device_credentials
                 SET revoked_at_unix = ?
                 WHERE id = ? AND revoked_at_unix IS NULL",
            )
            .bind(now)
            .bind(device_id)
            .execute(&mut *transaction)
            .await?;
            sqlx::query(
                "INSERT INTO server_auth_audit_events
                 (id, event_kind, actor_credential_id, actor_device_id, target_id, outcome,
                  occurred_at_unix)
                 VALUES (?, 'device_revoked', ?, ?, ?, 'succeeded', ?)",
            )
            .bind(Uuid::new_v4().to_string())
            .bind(&actor.credential_id)
            .bind(actor.device_id.map(|id| id.to_string()))
            .bind(device_id)
            .bind(now)
            .execute(&mut *transaction)
            .await?;
        }
        transaction.commit().await?;
        Ok(device_ids.len() as u64)
    }

    /// Persists a WebRTC device after the user approves the SAS prompt on the Host.
    pub async fn trust_webrtc_device(
        &self,
        actor: &AuthenticatedCredential,
        request: TrustWebRtcDeviceRequest,
    ) -> Result<PairedDeviceRecord, AuthStoreError> {
        if !actor.allows("device.pair") {
            return Err(AuthStoreError::Forbidden);
        }
        let device_name = request.device_name.trim();
        if device_name.is_empty() || device_name.len() > 128 {
            return Err(AuthStoreError::InvalidDeviceName);
        }
        let (_, canonical_pubkey) = parse_ed25519_public_key(&request.public_key_ed25519)?;
        let scopes = resolve_pairing_scopes(
            &actor.scopes,
            CreatePairingRequest {
                preset: Some(request.preset),
                requested_scopes: Vec::new(),
                ttl_seconds: None,
            },
        )?;
        let now = self.now();
        let synthetic_token = format!(
            "vbx_device_{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        let token_digest = TokenDigest::from_secret(&synthetic_token);
        let client_kind = infer_client_kind(device_name, Some(request.preset), None, false);
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO server_device_credentials
             (id, token_hash, device_name, scopes_json, created_at_unix, client_kind,
              last_connected_at_unix, public_key_ed25519)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
                 device_name = excluded.device_name,
                 scopes_json = excluded.scopes_json,
                 client_kind = excluded.client_kind,
                 last_connected_at_unix = excluded.last_connected_at_unix,
                 public_key_ed25519 = excluded.public_key_ed25519,
                 revoked_at_unix = NULL",
        )
        .bind(request.device_id.to_string())
        .bind(token_digest.as_bytes().as_slice())
        .bind(device_name)
        .bind(serde_json::to_string(&scopes).expect("scopes serialize"))
        .bind(now)
        .bind(&client_kind)
        .bind(now)
        .bind(&canonical_pubkey)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO server_auth_audit_events
             (id, event_kind, actor_credential_id, actor_device_id, target_id, outcome,
              occurred_at_unix)
             VALUES (?, 'pairing_redeemed', ?, ?, ?, 'succeeded', ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(&actor.credential_id)
        .bind(actor.device_id.map(|id| id.to_string()))
        .bind(request.device_id.to_string())
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(PairedDeviceRecord {
            device_id: request.device_id,
            device_name: device_name.to_owned(),
            scopes,
            created_at: unix_timestamp(now),
            preset: Some(request.preset),
            client_kind: Some(client_kind),
            ip_address: None,
            last_connected_at: Some(unix_timestamp(now)),
            public_key_ed25519: Some(canonical_pubkey),
        })
    }

    /// Authenticates a WebRTC signaling offer/answer using its Ed25519-signed
    /// [`ChannelBindingClaims`], enforcing recipient match, `±60s` timestamp
    /// window, and replay protection on `session_nonce`.
    pub async fn authenticate_channel_binding(
        &self,
        local_host_id: &str,
        claims: &ChannelBindingClaims,
        signature_base64: &str,
    ) -> Result<AuthenticatedCredential, AuthStoreError> {
        if claims.recipient_device_id != local_host_id {
            return Err(AuthStoreError::ChannelBindingRecipientMismatch);
        }
        let now = self.now();
        if (now - claims.unix_timestamp).abs() > CHANNEL_BINDING_MAX_SKEW_SECONDS {
            return Err(AuthStoreError::ChannelBindingTimestampSkew);
        }
        let signature_bytes = BASE64
            .decode(signature_base64.trim())
            .or_else(|_| {
                base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(signature_base64.trim())
            })
            .map_err(|_| AuthStoreError::InvalidChannelBindingSignature)?;

        let Some(row) = sqlx::query(
            "SELECT id, device_name, scopes_json, public_key_ed25519
             FROM server_device_credentials
             WHERE id = ? AND revoked_at_unix IS NULL AND public_key_ed25519 IS NOT NULL
             LIMIT 1",
        )
        .bind(&claims.sender_device_id)
        .fetch_optional(&self.pool)
        .await?
        else {
            return Err(AuthStoreError::DeviceNotFound);
        };

        let stored_pubkey: String = row.try_get("public_key_ed25519")?;
        let (pubkey_bytes, _) = parse_ed25519_public_key(&stored_pubkey)?;
        let verifier = UnparsedPublicKey::new(&ED25519, pubkey_bytes);
        verifier
            .verify(claims.signing_input().as_bytes(), &signature_bytes)
            .map_err(|_| AuthStoreError::InvalidChannelBindingSignature)?;

        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM webrtc_signaling_nonces WHERE expires_at_unix <= ?")
            .bind(now)
            .execute(&mut *tx)
            .await?;
        let inserted = sqlx::query(
            "INSERT OR IGNORE INTO webrtc_signaling_nonces
             (session_nonce, sender_device_id, expires_at_unix)
             VALUES (?, ?, ?)",
        )
        .bind(&claims.session_nonce)
        .bind(&claims.sender_device_id)
        .bind(now.saturating_add(CHANNEL_BINDING_MAX_SKEW_SECONDS * 2))
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() != 1 {
            return Err(AuthStoreError::ChannelBindingReplay);
        }
        tx.commit().await?;

        let id: String = row.try_get("id")?;
        let device_id: DeviceId = id
            .parse()
            .map_err(|error| sqlx::Error::Protocol(format!("invalid device id: {error}")))?;
        let device_name: String = row.try_get("device_name")?;
        let scopes = parse_scopes(row.try_get("scopes_json")?)?;
        let _ = self
            .record_device_connection(device_id, None, Some("webrtc"))
            .await;

        Ok(AuthenticatedCredential {
            credential_id: id,
            kind: CredentialKind::Device,
            subject: format!("device:{device_name}"),
            device_id: Some(device_id),
            scopes,
        })
    }

    /// Synchronizes a list of revoked device IDs pulled from the Cloud directory
    /// upon Host startup before accepting inbound connections (Section 5.4 Step 3).
    pub async fn sync_revoked_devices(
        &self,
        actor: &AuthenticatedCredential,
        revoked_device_ids: &[DeviceId],
    ) -> Result<usize, AuthStoreError> {
        if !actor.allows("device.revoke") {
            return Err(AuthStoreError::Forbidden);
        }
        if revoked_device_ids.is_empty() {
            return Ok(0);
        }
        let now = self.now();
        let mut tx = self.pool.begin().await?;
        let mut count = 0_usize;
        for device_id in revoked_device_ids {
            let updated = sqlx::query(
                "UPDATE server_device_credentials
                 SET revoked_at_unix = ?
                 WHERE id = ? AND revoked_at_unix IS NULL",
            )
            .bind(now)
            .bind(device_id.to_string())
            .execute(&mut *tx)
            .await?;
            if updated.rows_affected() == 1 {
                count += 1;
                sqlx::query(
                    "INSERT INTO server_auth_audit_events
                     (id, event_kind, actor_credential_id, actor_device_id, target_id, outcome,
                      occurred_at_unix)
                     VALUES (?, 'device_revoked', ?, ?, ?, 'succeeded', ?)",
                )
                .bind(Uuid::new_v4().to_string())
                .bind(&actor.credential_id)
                .bind(actor.device_id.map(|id| id.to_string()))
                .bind(device_id.to_string())
                .bind(now)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(count)
    }
}

pub(crate) fn infer_client_kind(
    device_name: &str,
    preset: Option<DevicePermissionPreset>,
    user_agent: Option<&str>,
    has_origin: bool,
) -> String {
    let lower_name = device_name.to_ascii_lowercase();
    let lower_ua = user_agent.unwrap_or_default().to_ascii_lowercase();
    if lower_name.contains("web")
        || lower_name.contains("browser")
        || lower_name.contains("chrome")
        || lower_name.contains("safari")
        || lower_name.contains("edge")
        || lower_name.contains("firefox")
    {
        return "web".to_owned();
    }
    if lower_name.contains("iphone")
        || lower_name.contains("ipad")
        || lower_name.contains("android")
        || lower_name.contains("pixel")
        || lower_name.contains("mobile")
        || lower_name.contains("honor")
        || lower_name.contains("huawei")
        || lower_name.contains("xiaomi")
        || lower_name.contains("redmi")
        || lower_name.contains("oppo")
        || lower_name.contains("vivo")
        || lower_name.contains("oneplus")
        || lower_name.contains("samsung")
        || lower_name.contains("galaxy")
        || lower_name.contains("an00")
        || lower_name.contains("al00")
        || lower_name.starts_with("dio-")
        || preset == Some(DevicePermissionPreset::Companion)
    {
        return "mobile".to_owned();
    }
    if lower_name.contains("dimo (")
        || lower_name.contains("workstation")
        || lower_name.contains("desktop")
        || lower_name.contains("windows")
        || lower_name.contains("mac")
        || lower_name.contains("linux")
    {
        return "desktop".to_owned();
    }
    if has_origin
        && (lower_ua.contains("mozilla/")
            || lower_ua.contains("applewebkit")
            || lower_ua.contains("chrome/")
            || lower_ua.contains("safari/")
            || lower_ua.contains("firefox/"))
    {
        return "web".to_owned();
    }
    if lower_ua.contains("android") || lower_ua.contains("iphone") || lower_ua.contains("ipad") {
        return "mobile".to_owned();
    }
    "desktop".to_owned()
}

pub(super) fn is_mobile_device_record(
    device_name: &str,
    stored_client_kind: Option<&str>,
    scopes_json: &str,
) -> bool {
    if let Some(kind) = stored_client_kind.map(str::trim).filter(|v| !v.is_empty()) {
        if kind.eq_ignore_ascii_case("mobile") {
            return true;
        }
        if kind.eq_ignore_ascii_case("web") {
            return false;
        }
    }
    let scopes: Vec<String> = serde_json::from_str(scopes_json).unwrap_or_default();
    let preset = infer_preset(&scopes);
    infer_client_kind(device_name, preset, None, false) == "mobile"
}

pub(super) async fn find_conflicting_mobile_device(
    connection: &mut sqlx::SqliteConnection,
    incoming_device_name: &str,
    incoming_pubkey: Option<&str>,
) -> Result<Option<(DeviceId, String)>, AuthStoreError> {
    let rows = sqlx::query(
        "SELECT id, device_name, scopes_json, client_kind, public_key_ed25519
         FROM server_device_credentials
         WHERE revoked_at_unix IS NULL
         ORDER BY COALESCE(last_connected_at_unix, created_at_unix) DESC, created_at_unix DESC",
    )
    .fetch_all(&mut *connection)
    .await?;

    let incoming_name_trimmed = incoming_device_name.trim();
    for row in rows {
        let id_str: String = row.try_get("id")?;
        let existing_name: String = row.try_get("device_name")?;
        let scopes_json: String = row.try_get("scopes_json")?;
        let stored_kind: Option<String> = row.try_get("client_kind").ok().flatten();
        let existing_pk: Option<String> = row
            .try_get::<Option<String>, _>("public_key_ed25519")
            .ok()
            .flatten()
            .filter(|v| !v.trim().is_empty());

        if !is_mobile_device_record(&existing_name, stored_kind.as_deref(), &scopes_json) {
            continue;
        }
        let same_pubkey = match (incoming_pubkey, existing_pk.as_deref()) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
        let same_name = existing_name
            .trim()
            .eq_ignore_ascii_case(incoming_name_trimmed);
        if same_pubkey || same_name {
            continue;
        }
        if let Ok(device_id) = id_str.parse::<DeviceId>() {
            return Ok(Some((device_id, existing_name)));
        }
    }
    Ok(None)
}

pub(super) async fn revoke_all_active_mobile_devices(
    connection: &mut sqlx::SqliteConnection,
    now: i64,
) -> Result<(), AuthStoreError> {
    let rows = sqlx::query(
        "SELECT id, device_name, scopes_json, client_kind
         FROM server_device_credentials
         WHERE revoked_at_unix IS NULL",
    )
    .fetch_all(&mut *connection)
    .await?;

    for row in rows {
        let id_str: String = row.try_get("id")?;
        let existing_name: String = row.try_get("device_name")?;
        let scopes_json: String = row.try_get("scopes_json")?;
        let stored_kind: Option<String> = row.try_get("client_kind").ok().flatten();
        if is_mobile_device_record(&existing_name, stored_kind.as_deref(), &scopes_json) {
            sqlx::query(
                "UPDATE server_device_credentials
                 SET revoked_at_unix = ?
                 WHERE id = ? AND revoked_at_unix IS NULL",
            )
            .bind(now)
            .bind(&id_str)
            .execute(&mut *connection)
            .await?;
        }
    }
    Ok(())
}

pub(super) fn resolve_pairing_scopes(
    creator_scopes: &BTreeSet<String>,
    request: CreatePairingRequest,
) -> Result<Vec<String>, AuthStoreError> {
    let requested = match request.preset {
        Some(preset) if request.requested_scopes.is_empty() => preset
            .scopes()
            .iter()
            .map(|scope| (*scope).to_owned())
            .collect(),
        Some(preset) => {
            let allowed = preset.scopes().iter().copied().collect::<BTreeSet<_>>();
            if request
                .requested_scopes
                .iter()
                .any(|scope| !allowed.contains(scope.as_str()))
            {
                return Err(AuthStoreError::InvalidScope);
            }
            request.requested_scopes
        }
        None => request.requested_scopes,
    };
    normalize_device_scopes(creator_scopes, requested)
}

pub(super) fn normalize_device_scopes(
    creator_scopes: &BTreeSet<String>,
    requested: Vec<String>,
) -> Result<Vec<String>, AuthStoreError> {
    if requested.is_empty() {
        return Err(AuthStoreError::InvalidScope);
    }
    let allowed = DEVICE_SCOPES.iter().copied().collect::<BTreeSet<_>>();
    let normalized = requested.into_iter().collect::<BTreeSet<_>>();
    if normalized
        .iter()
        .any(|scope| !allowed.contains(scope.as_str()) || !creator_scopes.contains(scope))
    {
        return Err(AuthStoreError::InvalidScope);
    }
    Ok(normalized.into_iter().collect())
}

pub(super) fn parse_scopes(scopes_json: String) -> Result<BTreeSet<String>, sqlx::Error> {
    serde_json::from_str::<Vec<String>>(&scopes_json)
        .map(|scopes| scopes.into_iter().collect())
        .map_err(|error| sqlx::Error::Protocol(format!("invalid credential scopes: {error}")))
}

pub(super) fn unix_timestamp(seconds: i64) -> String {
    DateTime::<Utc>::from_timestamp(seconds, 0)
        .unwrap_or(DateTime::<Utc>::UNIX_EPOCH)
        .to_rfc3339()
}

pub(crate) fn infer_preset(scopes: &[String]) -> Option<DevicePermissionPreset> {
    let set = scopes.iter().map(String::as_str).collect::<BTreeSet<_>>();
    for preset in [
        DevicePermissionPreset::Companion,
        DevicePermissionPreset::Workstation,
    ] {
        let expected = preset.scopes().iter().copied().collect::<BTreeSet<_>>();
        if set == expected {
            return Some(preset);
        }
    }
    None
}
