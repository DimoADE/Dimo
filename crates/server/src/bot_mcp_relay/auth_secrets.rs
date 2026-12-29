use super::*;

pub(super) enum UpstreamOutcome {
    Result(Value),
    RpcError { code: i64, message: String },
}

pub(super) enum ForwardError {
    AccountUnavailable(String),
    SsrfBlocked(String),
    RedirectBlocked { status: StatusCode },
    ResponseTooLarge { limit: usize },
    UpstreamHttp { status: StatusCode, body: String },
    Transport(String),
}

pub(super) struct PreparedOutboundAuth {
    pub(super) headers: Vec<(HeaderName, HeaderValue)>,
    pub(super) known_secrets: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StdioServerSpec {
    pub(super) command: String,
    pub(super) args: Vec<String>,
    pub(super) cwd: Option<String>,
    pub(super) static_env: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BindingTransport {
    Http { endpoint: String },
    Stdio(StdioServerSpec),
    BuiltinProvider(BuiltinConnectorProvider),
}

#[derive(Default)]
pub(super) struct StdioMcpPool {
    pub(super) sessions: StdMutex<HashMap<String, PooledStdioSession>>,
    pub(super) spawn_locks: StdMutex<HashMap<String, Arc<AsyncMutex<()>>>>,
}

impl StdioMcpPool {
    pub(super) fn spawn_lock_for(&self, pool_key: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self
            .spawn_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks
            .entry(pool_key.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    pub(super) fn prune_unused_spawn_locks(&self) {
        let mut locks = self
            .spawn_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
    }

    pub(super) fn take_matching<F>(&self, mut predicate: F) -> Vec<PooledStdioSession>
    where
        F: FnMut(&str, &PooledStdioSession) -> bool,
    {
        let removed = {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let keys: Vec<String> = sessions
                .iter()
                .filter(|(k, v)| predicate(k, v))
                .map(|(k, _)| k.clone())
                .collect();
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(entry) = sessions.remove(&key) {
                    out.push(entry);
                }
            }
            out
        };
        if !removed.is_empty() {
            self.prune_unused_spawn_locks();
        }
        removed
    }
}

impl Drop for StdioMcpPool {
    fn drop(&mut self) {
        let entries: Vec<PooledStdioSession> = match self.sessions.get_mut() {
            Ok(map) => map.drain().map(|(_, entry)| entry).collect(),
            Err(poisoned) => poisoned
                .into_inner()
                .drain()
                .map(|(_, entry)| entry)
                .collect(),
        };
        for entry in entries {
            terminate_pooled_stdio_session(&entry);
        }
    }
}

pub(super) struct PooledStdioSession {
    pub(super) fingerprint: String,
    pub(super) bot_id: String,
    pub(super) associated_bot_ids: HashSet<String>,
    pub(super) owner_kind: ConnectorOwnerKind,
    pub(super) owner_id: String,
    pub(super) binding_id: String,
    pub(super) binding_row_id: String,
    pub(super) pid: Option<u32>,
    pub(super) last_used: Instant,
    pub(super) session: Arc<AsyncMutex<StdioMcpSession>>,
}

pub(super) struct StdioMcpSession {
    pub(super) pid: Option<u32>,
    pub(super) terminated: bool,
    pub(super) child: Child,
    pub(super) process_job: Option<utils::process::ProcessTreeJob>,
    pub(super) stdin: ChildStdin,
    pub(super) stdout: BufReader<ChildStdout>,
    pub(super) stderr_tail: Arc<StdMutex<String>>,
    pub(super) next_request_id: u64,
}

pub(super) struct ResolvedVaultSecrets {
    pub(super) auth_kind: ConnectorAuthKind,
    pub(super) raw_secret: Option<String>,
    pub(super) secret_obj: Option<Map<String, Value>>,
    pub(super) params: HashMap<String, String>,
    pub(super) extra_headers: Vec<(String, String)>,
    pub(super) extra_env: BTreeMap<String, String>,
    pub(super) known_secrets: Vec<String>,
}

impl ResolvedVaultSecrets {
    pub(super) fn primary_secret(&self) -> Option<&str> {
        if let Some(obj) = &self.secret_obj {
            return primary_secret_from_object(obj);
        }
        self.raw_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub(super) fn lookup_template_var(&self, raw_key: &str) -> Option<&str> {
        let key = raw_key.trim();
        if key.is_empty() {
            return None;
        }
        if let Some(val) = self.params.get(key) {
            return Some(val.as_str());
        }
        if let Some(stripped) = key
            .strip_prefix("vault.")
            .or_else(|| key.strip_prefix("secret."))
            && let Some(val) = self.params.get(stripped)
        {
            return Some(val.as_str());
        }
        if let Some(stripped) = key.strip_prefix("env.")
            && let Some(val) = self.params.get(stripped)
        {
            return Some(val.as_str());
        }
        if matches!(
            key,
            "token"
                | "accessToken"
                | "access_token"
                | "apiKey"
                | "api_key"
                | "botToken"
                | "bot_token"
                | "secret"
                | "value"
        ) {
            return self.primary_secret();
        }
        None
    }
}

pub(super) fn primary_secret_from_object(secret_obj: &Map<String, Value>) -> Option<&str> {
    secret_obj
        .get("token")
        .or_else(|| secret_obj.get("accessToken"))
        .or_else(|| secret_obj.get("access_token"))
        .or_else(|| secret_obj.get("apiKey"))
        .or_else(|| secret_obj.get("api_key"))
        .or_else(|| secret_obj.get("botToken"))
        .or_else(|| secret_obj.get("bot_token"))
        .or_else(|| secret_obj.get("secret"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

pub(super) fn is_upper_snake_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_uppercase() || first == '_') {
        return false;
    }
    chars.all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
}

pub(super) fn ingest_secret_object_into_params(
    secret_obj: &Map<String, Value>,
    params: &mut HashMap<String, String>,
) {
    if let Some(env_obj) = secret_obj.get("env").and_then(Value::as_object) {
        for (k, v) in env_obj {
            if let Some(val_str) = v.as_str() {
                params.insert(format!("env.{k}"), val_str.to_string());
                params
                    .entry(k.clone())
                    .or_insert_with(|| val_str.to_string());
            }
        }
    }
    if let Some(headers_obj) = secret_obj.get("headers").and_then(Value::as_object) {
        for (k, v) in headers_obj {
            if let Some(val_str) = v.as_str() {
                params.insert(format!("headers.{k}"), val_str.to_string());
            }
        }
    }
    for (k, v) in secret_obj {
        let Some(val_str) = v.as_str() else {
            continue;
        };
        params.insert(k.clone(), val_str.to_string());
        if let Some(env_key) = k
            .strip_prefix("env.")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            params
                .entry(env_key.to_string())
                .or_insert_with(|| val_str.to_string());
        }
    }
}

pub(super) async fn read_vault_key_checked(
    state: &BotMcpRelayState,
    vault_key: &str,
) -> Result<Option<String>, ForwardError> {
    if validate_vault_key(vault_key).is_err() {
        return Ok(None);
    }
    if let Some(account) = ConnectorAccountDb::get_by_vault_key(&state.pool, vault_key)
        .await
        .map_err(|err| {
            ForwardError::Transport(format!("failed to read connector account: {err}"))
        })?
        && account.status != ConnectorAccountStatus::Active
    {
        return Err(ForwardError::AccountUnavailable(format!(
            "connector account `{}` is `{}` and cannot be used",
            account.id,
            account.status.as_str()
        )));
    }
    state.vault.get_secret(vault_key).await.map_err(|err| {
        ForwardError::Transport(format!("failed to read Host Vault credential: {err}"))
    })
}

pub(super) fn route_parameterized_secret(
    target_key: &str,
    value: String,
    params: &mut HashMap<String, String>,
    extra_headers: &mut Vec<(String, String)>,
    extra_env: &mut BTreeMap<String, String>,
) {
    params.insert(target_key.to_string(), value.clone());
    if let Some(header_name) = target_key
        .strip_prefix("headers.")
        .or_else(|| target_key.strip_prefix("header."))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        extra_headers.push((header_name.to_string(), value));
    } else if let Some(env_name) = target_key
        .strip_prefix("env.")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        params
            .entry(env_name.to_string())
            .or_insert_with(|| value.clone());
        extra_env.insert(env_name.to_string(), value);
    } else if !target_key.trim().is_empty() {
        extra_env.insert(target_key.trim().to_string(), value);
    }
}

pub(super) async fn resolve_binding_secrets(
    state: &BotMcpRelayState,
    binding: &BotConnectorBindingRecord,
) -> Result<ResolvedVaultSecrets, ForwardError> {
    let mut auth_kind = ConnectorAuthKind::None;
    let mut raw_secret = None;
    let mut secret_obj = None;
    let mut params = HashMap::new();
    let mut extra_headers = Vec::new();
    let mut extra_env = BTreeMap::new();
    let mut known_secrets = Vec::new();

    if let Some(account_id) = binding
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let account = ConnectorAccountDb::get_by_id(&state.pool, account_id)
            .await
            .map_err(|err| {
                ForwardError::Transport(format!("failed to read connector account: {err}"))
            })?
            .ok_or_else(|| {
                ForwardError::AccountUnavailable(format!(
                    "connector account `{account_id}` not found"
                ))
            })?;

        if account.status != ConnectorAccountStatus::Active {
            return Err(ForwardError::AccountUnavailable(format!(
                "connector account `{account_id}` is `{}` and cannot be used",
                account.status.as_str()
            )));
        }

        auth_kind = account.auth_kind;
        if account.auth_kind == ConnectorAuthKind::Oauth {
            let _ = crate::connector_oauth::resolve_valid_provider_credentials(
                &state.pool,
                &state.vault,
                &state.http_client,
                account_id,
            )
            .await;
        }
        if account.auth_kind != ConnectorAuthKind::None {
            let secret = state
                .vault
                .get_secret(&account.vault_key)
                .await
                .map_err(|err| {
                    ForwardError::Transport(format!("failed to read Host Vault credential: {err}"))
                })?
                .ok_or_else(|| {
                    ForwardError::AccountUnavailable(format!(
                        "Host Vault credential missing for connector account `{account_id}`"
                    ))
                })?;

            collect_known_secrets_from_raw(&secret, &mut known_secrets);
            if let Ok(Value::Object(parsed_obj)) = serde_json::from_str::<Value>(&secret) {
                ingest_secret_object_into_params(&parsed_obj, &mut params);
                secret_obj = Some(parsed_obj);
            }
            raw_secret = Some(secret);
        }
    }

    // Optional `secret_ref` / `secretRef` in config_json (string vault key or map of target -> source).
    if let Some(secret_ref) = binding
        .config_json
        .get("secret_ref")
        .or_else(|| binding.config_json.get("secretRef"))
    {
        match secret_ref {
            Value::String(vault_key) => {
                if let Some(secret) = read_vault_key_checked(state, vault_key.trim()).await? {
                    collect_known_secrets_from_raw(&secret, &mut known_secrets);
                    if let Ok(Value::Object(parsed_obj)) = serde_json::from_str::<Value>(&secret) {
                        ingest_secret_object_into_params(&parsed_obj, &mut params);
                        for (k, v) in &parsed_obj {
                            if let Some(val_str) = v.as_str()
                                && (k.starts_with("headers.")
                                    || k.starts_with("header.")
                                    || k.starts_with("env."))
                            {
                                route_parameterized_secret(
                                    k,
                                    val_str.to_string(),
                                    &mut params,
                                    &mut extra_headers,
                                    &mut extra_env,
                                );
                            }
                        }
                        if let Some(env_map) = parsed_obj.get("env").and_then(Value::as_object) {
                            for (k, v) in env_map {
                                if let Some(val_str) = v.as_str() {
                                    extra_env.insert(k.clone(), val_str.to_string());
                                }
                            }
                        }
                        if let Some(hdr_map) = parsed_obj.get("headers").and_then(Value::as_object)
                        {
                            for (k, v) in hdr_map {
                                if let Some(val_str) = v.as_str() {
                                    extra_headers.push((k.clone(), val_str.to_string()));
                                }
                            }
                        }
                        if secret_obj.is_none() {
                            secret_obj = Some(parsed_obj);
                        }
                    } else if raw_secret.is_none() {
                        raw_secret = Some(secret);
                    }
                }
            }
            Value::Object(ref_map) => {
                for (target_key, source_val) in ref_map {
                    let Some(source_str) = source_val.as_str().map(str::trim) else {
                        continue;
                    };
                    if source_str.is_empty() {
                        continue;
                    }
                    let resolved = if let Some(val) = params.get(source_str).cloned() {
                        Some(val)
                    } else {
                        read_vault_key_checked(state, source_str).await?
                    };
                    if let Some(secret_val) = resolved {
                        collect_known_secrets_from_raw(&secret_val, &mut known_secrets);
                        route_parameterized_secret(
                            target_key,
                            secret_val,
                            &mut params,
                            &mut extra_headers,
                            &mut extra_env,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    // Optional `secret_keys` / `secretKeys` in config_json (array of keys or object map).
    if let Some(secret_keys) = binding
        .config_json
        .get("secret_keys")
        .or_else(|| binding.config_json.get("secretKeys"))
    {
        match secret_keys {
            Value::Array(items) => {
                let single_item = items.len() == 1;
                for item in items {
                    let Some(key) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let stripped = key
                        .strip_prefix("env.")
                        .or_else(|| key.strip_prefix("headers."))
                        .or_else(|| key.strip_prefix("header."));
                    let resolved = params
                        .get(key)
                        .cloned()
                        .or_else(|| stripped.and_then(|s| params.get(s).cloned()))
                        .or_else(|| {
                            if single_item && secret_obj.is_none() {
                                raw_secret.clone()
                            } else {
                                None
                            }
                        });
                    let resolved = match resolved {
                        Some(val) => Some(val),
                        None => read_vault_key_checked(state, key).await?,
                    };
                    if let Some(secret_val) = resolved {
                        collect_known_secrets_from_raw(&secret_val, &mut known_secrets);
                        route_parameterized_secret(
                            key,
                            secret_val,
                            &mut params,
                            &mut extra_headers,
                            &mut extra_env,
                        );
                    }
                }
            }
            Value::Object(key_map) => {
                for (target_key, source_val) in key_map {
                    let Some(source_str) = source_val.as_str().map(str::trim) else {
                        continue;
                    };
                    if source_str.is_empty() {
                        continue;
                    }
                    let resolved = if let Some(val) = params.get(source_str).cloned() {
                        Some(val)
                    } else {
                        read_vault_key_checked(state, source_str).await?
                    };
                    if let Some(secret_val) = resolved {
                        collect_known_secrets_from_raw(&secret_val, &mut known_secrets);
                        route_parameterized_secret(
                            target_key,
                            secret_val,
                            &mut params,
                            &mut extra_headers,
                            &mut extra_env,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    Ok(ResolvedVaultSecrets {
        auth_kind,
        raw_secret,
        secret_obj,
        params,
        extra_headers,
        extra_env,
        known_secrets,
    })
}

pub(super) fn expand_secret_templates(input: &str, secrets: &ResolvedVaultSecrets) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        let dollar_pos = rest.find("${");
        let brace_pos = rest.find("{{");
        let next = match (dollar_pos, brace_pos) {
            (Some(a), Some(b)) => {
                if a <= b {
                    Some((a, "${", "}"))
                } else {
                    Some((b, "{{", "}}"))
                }
            }
            (Some(a), None) => Some((a, "${", "}")),
            (None, Some(b)) => Some((b, "{{", "}}")),
            (None, None) => None,
        };
        let Some((start, open, close)) = next else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..start]);
        let after_open = &rest[start + open.len()..];
        let Some(end) = after_open.find(close) else {
            out.push_str(&rest[start..]);
            break;
        };
        let var_name = &after_open[..end];
        if let Some(resolved) = secrets.lookup_template_var(var_name) {
            out.push_str(resolved);
        } else {
            out.push_str(&rest[start..start + open.len() + end + close.len()]);
        }
        rest = &after_open[end + close.len()..];
    }
    out
}

pub(super) fn upsert_header(
    headers: &mut Vec<(HeaderName, HeaderValue)>,
    name: HeaderName,
    value: HeaderValue,
) {
    headers.retain(|(existing_name, _)| existing_name != name);
    headers.push((name, value));
}

pub(super) async fn prepare_outbound_auth(
    state: &BotMcpRelayState,
    binding: &BotConnectorBindingRecord,
) -> Result<PreparedOutboundAuth, ForwardError> {
    let mut headers = Vec::new();
    let secrets = resolve_binding_secrets(state, binding).await?;

    // Static headers from config_json.headers (supporting ${key} / {{key}} Vault template expansion).
    if let Some(static_headers) = binding
        .config_json
        .get("headers")
        .and_then(Value::as_object)
    {
        for (name, val) in static_headers {
            let Some(val_str) = val.as_str() else {
                continue;
            };
            let expanded = expand_secret_templates(val_str, &secrets);
            if let (Ok(header_name), Ok(header_value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(&expanded),
            ) {
                upsert_header(&mut headers, header_name, header_value);
            }
        }
    }

    // Extra parameterized headers resolved from secret_ref / secret_keys.
    for (name, val_str) in &secrets.extra_headers {
        let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|err| {
            ForwardError::Transport(format!("invalid secret header name `{name}`: {err}"))
        })?;
        let header_value = HeaderValue::from_str(val_str).map_err(|err| {
            ForwardError::Transport(format!("invalid secret header value: {err}"))
        })?;
        upsert_header(&mut headers, header_name, header_value);
    }

    let configured_header_name = binding
        .config_json
        .get("authHeader")
        .or_else(|| binding.config_json.get("auth_header"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let configured_prefix = binding
        .config_json
        .get("authPrefix")
        .or_else(|| binding.config_json.get("auth_prefix"))
        .and_then(Value::as_str);

    if let Some(secret_obj) = &secrets.secret_obj {
        inject_structured_secret_headers(
            secret_obj,
            secrets.auth_kind,
            configured_header_name,
            configured_prefix,
            &mut headers,
        )?;
    } else if let Some(raw_secret) = &secrets.raw_secret {
        inject_single_secret_header(
            raw_secret,
            secrets.auth_kind,
            configured_header_name,
            configured_prefix,
            &mut headers,
        )?;
    }

    Ok(PreparedOutboundAuth {
        headers,
        known_secrets: secrets.known_secrets,
    })
}

pub(super) fn inject_structured_secret_headers(
    secret_obj: &Map<String, Value>,
    auth_kind: ConnectorAuthKind,
    configured_header_name: Option<&str>,
    configured_prefix: Option<&str>,
    headers: &mut Vec<(HeaderName, HeaderValue)>,
) -> Result<(), ForwardError> {
    if let Some(extra_headers) = secret_obj.get("headers").and_then(Value::as_object) {
        for (name, val) in extra_headers {
            if let Some(val_str) = val.as_str() {
                let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|err| {
                    ForwardError::Transport(format!("invalid secret header name: {err}"))
                })?;
                let header_value = HeaderValue::from_str(val_str).map_err(|err| {
                    ForwardError::Transport(format!("invalid secret header value: {err}"))
                })?;
                upsert_header(headers, header_name, header_value);
            }
        }
    }

    for (raw_key, val) in secret_obj {
        if let Some(header_key) = raw_key
            .strip_prefix("headers.")
            .or_else(|| raw_key.strip_prefix("header."))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            && let Some(val_str) = val.as_str()
        {
            let header_name = HeaderName::from_bytes(header_key.as_bytes()).map_err(|err| {
                ForwardError::Transport(format!("invalid secret header name `{header_key}`: {err}"))
            })?;
            let header_value = HeaderValue::from_str(val_str).map_err(|err| {
                ForwardError::Transport(format!("invalid secret header value: {err}"))
            })?;
            upsert_header(headers, header_name, header_value);
        }
    }

    if let Some(secret) = primary_secret_from_object(secret_obj) {
        let header_name = secret_obj
            .get("headerName")
            .or_else(|| secret_obj.get("header_name"))
            .and_then(Value::as_str)
            .or(configured_header_name);
        let header_prefix = secret_obj
            .get("headerPrefix")
            .or_else(|| secret_obj.get("header_prefix"))
            .and_then(Value::as_str)
            .or(configured_prefix);
        inject_single_secret_header(secret, auth_kind, header_name, header_prefix, headers)?;
    }

    Ok(())
}

pub(super) fn inject_single_secret_header(
    secret: &str,
    auth_kind: ConnectorAuthKind,
    configured_header_name: Option<&str>,
    configured_prefix: Option<&str>,
    headers: &mut Vec<(HeaderName, HeaderValue)>,
) -> Result<(), ForwardError> {
    let header_name = match configured_header_name {
        Some(name) => HeaderName::from_bytes(name.as_bytes()).map_err(|err| {
            ForwardError::Transport(format!("invalid auth header name `{name}`: {err}"))
        })?,
        None => AUTHORIZATION,
    };

    let prefix = match configured_prefix {
        Some(prefix) => prefix,
        None if header_name == AUTHORIZATION => match auth_kind {
            ConnectorAuthKind::Oauth
            | ConnectorAuthKind::ApiKey
            | ConnectorAuthKind::BotToken
            | ConnectorAuthKind::AppSecret => "Bearer ",
            ConnectorAuthKind::None => "",
        },
        None => "",
    };

    let value_str = if prefix.is_empty() || secret.starts_with(prefix) {
        secret.to_string()
    } else {
        format!("{prefix}{secret}")
    };
    let header_value = HeaderValue::from_str(&value_str)
        .map_err(|err| ForwardError::Transport(format!("invalid auth header value: {err}")))?;
    upsert_header(headers, header_name, header_value);
    Ok(())
}

pub(super) fn prepare_stdio_env_and_args(
    binding: &BotConnectorBindingRecord,
    spec: &StdioServerSpec,
    secrets: &ResolvedVaultSecrets,
) -> (Vec<String>, BTreeMap<String, String>) {
    let args: Vec<String> = spec
        .args
        .iter()
        .map(|arg| expand_secret_templates(arg, secrets))
        .collect();

    let mut env = BTreeMap::new();
    for (k, v) in &spec.static_env {
        env.insert(k.clone(), expand_secret_templates(v, secrets));
    }

    if let Some(secret_obj) = &secrets.secret_obj {
        if let Some(nested_env) = secret_obj.get("env").and_then(Value::as_object) {
            for (k, v) in nested_env {
                if let Some(val_str) = v.as_str() {
                    env.insert(k.clone(), val_str.to_string());
                }
            }
        }
        for (raw_key, v) in secret_obj {
            if let Some(env_key) = raw_key
                .strip_prefix("env.")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && let Some(val_str) = v.as_str()
            {
                env.insert(env_key.to_string(), val_str.to_string());
            }
        }
        for (raw_key, v) in secret_obj {
            if is_upper_snake_env_key(raw_key)
                && let Some(val_str) = v.as_str()
            {
                env.entry(raw_key.clone())
                    .or_insert_with(|| val_str.to_string());
            }
        }
    }

    for (k, v) in &secrets.extra_env {
        env.insert(k.clone(), v.clone());
    }

    let configured_env_var = binding
        .config_json
        .get("authEnv")
        .or_else(|| binding.config_json.get("auth_env"))
        .or_else(|| binding.config_json.get("envVar"))
        .or_else(|| binding.config_json.get("env_var"))
        .or_else(|| binding.config_json.get("secretEnv"))
        .or_else(|| binding.config_json.get("secret_env"))
        .and_then(Value::as_str)
        .or_else(|| {
            secrets.secret_obj.as_ref().and_then(|obj| {
                obj.get("envVar")
                    .or_else(|| obj.get("env_var"))
                    .and_then(Value::as_str)
            })
        })
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let (Some(env_var), Some(primary)) = (configured_env_var, secrets.primary_secret()) {
        env.insert(env_var.to_string(), primary.to_string());
    }

    (args, env)
}

pub(super) fn is_disallowed_ipv4(ip: Ipv4Addr, allow_loopback: bool) -> bool {
    if ip.is_loopback() {
        return !allow_loopback;
    }
    let [a, b, _, _] = ip.octets();
    let is_cgnat = a == 100 && (b & 0b1100_0000) == 64; // 100.64.0.0/10 (includes 100.100.100.200)
    ip.is_link_local() // 169.254.0.0/16 (AWS/GCP/Azure metadata 169.254.169.254)
        || ip.is_private() // 10/8, 172.16/12, 192.168/16
        || ip.is_unspecified() // 0.0.0.0
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || is_cgnat
}

pub(super) fn is_disallowed_ipv6(ip: Ipv6Addr, allow_loopback: bool) -> bool {
    if let Some(mapped_v4) = ip.to_ipv4_mapped() {
        return is_disallowed_ipv4(mapped_v4, allow_loopback);
    }
    if ip.is_loopback() {
        return !allow_loopback;
    }
    let segments = ip.segments();
    let is_unique_local = (segments[0] & 0xfe00) == 0xfc00; // fc00::/7 (includes fd00:ec2::254)
    let is_unicast_link_local = (segments[0] & 0xffc0) == 0xfe80; // fe80::/10
    ip.is_unspecified() || ip.is_multicast() || is_unique_local || is_unicast_link_local
}

pub(super) fn is_disallowed_ip(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => is_disallowed_ipv4(v4, allow_loopback),
        IpAddr::V6(v6) => is_disallowed_ipv6(v6, allow_loopback),
    }
}

pub(super) fn is_blocked_metadata_hostname(host: &str) -> bool {
    let normalized = host.trim().trim_end_matches('.').to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "metadata"
            | "metadata.google.internal"
            | "metadata.goog"
            | "metadata.azure.internal"
            | "instance-data"
            | "instance-data.ec2.internal"
    )
}

pub(super) async fn validate_upstream_url(
    endpoint: &str,
    allow_loopback: bool,
) -> Result<reqwest::Url, ForwardError> {
    let url = reqwest::Url::parse(endpoint).map_err(|err| {
        ForwardError::SsrfBlocked(format!("invalid upstream MCP endpoint URL: {err}"))
    })?;
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(ForwardError::SsrfBlocked(format!(
            "upstream MCP URL scheme `{scheme}` is not permitted (only http/https allowed)"
        )));
    }
    let Some(host) = url.host() else {
        return Err(ForwardError::SsrfBlocked(
            "upstream MCP URL must include a valid host".to_string(),
        ));
    };

    match host {
        url::Host::Ipv4(v4) => {
            if is_disallowed_ipv4(v4, allow_loopback) {
                return Err(ForwardError::SsrfBlocked(format!(
                    "upstream MCP IP `{v4}` is blocked by SSRF policy"
                )));
            }
        }
        url::Host::Ipv6(v6) => {
            if is_disallowed_ipv6(v6, allow_loopback) {
                return Err(ForwardError::SsrfBlocked(format!(
                    "upstream MCP IP `{v6}` is blocked by SSRF policy"
                )));
            }
        }
        url::Host::Domain(domain) => {
            let lower = domain.trim().trim_end_matches('.').to_ascii_lowercase();
            if is_blocked_metadata_hostname(&lower) {
                return Err(ForwardError::SsrfBlocked(format!(
                    "upstream MCP host `{domain}` is blocked by cloud metadata SSRF policy"
                )));
            }
            if (lower == "localhost" || lower.ends_with(".localhost")) && !allow_loopback {
                return Err(ForwardError::SsrfBlocked(format!(
                    "upstream MCP loopback host `{domain}` is blocked by SSRF policy"
                )));
            }
            let port = url.port_or_known_default().unwrap_or(443);
            let addrs = tokio::net::lookup_host((domain, port))
                .await
                .map_err(|err| {
                    ForwardError::Transport(format!(
                        "failed to resolve upstream MCP host `{domain}`: {err}"
                    ))
                })?;
            let mut resolved_any = false;
            for addr in addrs {
                resolved_any = true;
                if is_disallowed_ip(addr.ip(), allow_loopback) {
                    return Err(ForwardError::SsrfBlocked(format!(
                        "upstream MCP host `{domain}` resolved to blocked IP `{}`",
                        addr.ip()
                    )));
                }
            }
            if !resolved_any {
                return Err(ForwardError::Transport(format!(
                    "upstream MCP host `{domain}` did not resolve to any IP address"
                )));
            }
        }
    }

    Ok(url)
}

pub(super) async fn read_bounded_response_text(
    mut response: reqwest::Response,
    max_bytes: usize,
    secret_refs: &[&str],
) -> Result<String, ForwardError> {
    if let Some(content_len) = response.content_length()
        && content_len > max_bytes as u64
    {
        return Err(ForwardError::ResponseTooLarge { limit: max_bytes });
    }
    let mut buf = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|err| {
        let redacted_err = SecretScanner::redact_text(&err.to_string(), secret_refs);
        ForwardError::Transport(format!(
            "failed to read upstream MCP response: {redacted_err}"
        ))
    })? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(ForwardError::ResponseTooLarge { limit: max_bytes });
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub(super) fn parse_redacted_jsonrpc_outcome(
    redacted_body: &str,
    secret_refs: &[&str],
) -> UpstreamOutcome {
    match serde_json::from_str::<Value>(redacted_body) {
        Ok(Value::Object(mut obj)) => {
            if let Some(error) = obj.remove("error") {
                let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32000);
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .map(|msg| SecretScanner::redact_text(msg, secret_refs))
                    .unwrap_or_else(|| "upstream MCP error".to_string());
                UpstreamOutcome::RpcError { code, message }
            } else if let Some(result) = obj.remove("result") {
                UpstreamOutcome::Result(result)
            } else {
                UpstreamOutcome::Result(Value::Object(obj))
            }
        }
        Ok(other) => UpstreamOutcome::Result(other),
        Err(_) => UpstreamOutcome::Result(json!({
            "content": [{ "type": "text", "text": redacted_body }],
            "isError": false,
        })),
    }
}

pub(super) async fn forward_upstream_jsonrpc(
    state: &BotMcpRelayState,
    bot_id: &str,
    binding: &BotConnectorBindingRecord,
    transport: &BindingTransport,
    rpc_payload: &Value,
) -> Result<UpstreamOutcome, ForwardError> {
    match transport {
        BindingTransport::Http { endpoint } => {
            forward_http_jsonrpc(state, binding, endpoint, rpc_payload).await
        }
        BindingTransport::Stdio(spec) => {
            forward_stdio_jsonrpc(state, bot_id, binding, spec, rpc_payload).await
        }
        BindingTransport::BuiltinProvider(provider) => {
            let method = rpc_payload
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match method {
                "tools/list" => {
                    let selected =
                        connector_providers::binding_selected_services(*provider, binding);
                    let tools = connector_providers::list_tools(*provider, &selected);
                    Ok(UpstreamOutcome::Result(json!({ "tools": tools })))
                }
                "tools/call" => {
                    let params = rpc_payload
                        .get("params")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let tool_name = params
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or_default();
                    let arguments = params
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    match connector_providers::call_tool(
                        &state.pool,
                        &state.vault,
                        &state.http_client,
                        *provider,
                        binding,
                        tool_name,
                        &arguments,
                    )
                    .await
                    {
                        Ok(result) => Ok(UpstreamOutcome::Result(result)),
                        Err(err) => Ok(UpstreamOutcome::Result(json!({
                            "content": [{ "type": "text", "text": err }],
                            "isError": true,
                        }))),
                    }
                }
                other => Ok(UpstreamOutcome::RpcError {
                    code: -32601,
                    message: format!("builtin provider does not implement method `{other}`"),
                }),
            }
        }
    }
}

pub(super) async fn forward_http_jsonrpc(
    state: &BotMcpRelayState,
    binding: &BotConnectorBindingRecord,
    endpoint: &str,
    rpc_payload: &Value,
) -> Result<UpstreamOutcome, ForwardError> {
    let validated_url = validate_upstream_url(endpoint, state.allow_loopback_upstreams).await?;
    let auth = prepare_outbound_auth(state, binding).await?;
    let secret_refs: Vec<&str> = auth.known_secrets.iter().map(String::as_str).collect();

    let mut request = state
        .http_client
        .post(validated_url)
        .header(CONTENT_TYPE, "application/json")
        .json(rpc_payload);
    for (name, value) in auth.headers {
        request = request.header(name, value);
    }

    let response = request.send().await.map_err(|err| {
        let redacted_err = SecretScanner::redact_text(&err.to_string(), &secret_refs);
        ForwardError::Transport(format!("upstream MCP request failed: {redacted_err}"))
    })?;

    let status = response.status();
    if status.is_redirection() {
        return Err(ForwardError::RedirectBlocked { status });
    }

    let raw_body =
        read_bounded_response_text(response, state.max_response_bytes, &secret_refs).await?;

    // Always redact both known Host Vault secrets and static secret patterns before returning.
    let redacted_body = SecretScanner::redact_text(&raw_body, &secret_refs);

    if !status.is_success() {
        return Err(ForwardError::UpstreamHttp {
            status,
            body: redacted_body,
        });
    }

    Ok(parse_redacted_jsonrpc_outcome(&redacted_body, &secret_refs))
}
