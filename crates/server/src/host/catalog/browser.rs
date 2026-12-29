//! Native Host commands and settings persistence for Dimo's built-in browser.

use std::{
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use application::ApplicationError;
use browser_host::{BrowserHostError, BrowserService, BrowserSettings, HostRule, HostRuleAction};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    desktop::browser_bridge::BROWSER_HOST_EVENT,
    domains::{ServerApplicationDomains, parse, serialize},
};

/// Single internal caller identity used by native Host commands and built-in
/// agent/CLI browser tools when dispatching into [`BrowserService`].
pub const BUILTIN_BROWSER_CALLER_ID: &str = "dimo.builtin.browser";

const SETTINGS_FILE_NAME: &str = "browser-settings.json";

static SETTINGS_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn settings_write_lock() -> &'static Mutex<()> {
    SETTINGS_WRITE_LOCK.get_or_init(|| Mutex::new(()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BrowserDispatchArgs {
    operation: String,
    #[serde(default)]
    input: Value,
}

pub fn browser_settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SETTINGS_FILE_NAME)
}

/// Load native `<data_dir>/browser-settings.json` into `service`, or perform a
/// one-time migration from legacy `dimo.browser` plugin config files if present.
pub fn load_or_migrate_browser_settings(
    data_dir: &Path,
    service: &BrowserService,
) -> BrowserSettings {
    let native_path = browser_settings_path(data_dir);
    if let Ok(raw) = std::fs::read_to_string(&native_path)
        && let Ok(parsed) = serde_json::from_str::<Value>(&raw)
    {
        let normalized =
            parse_settings_value(&parsed, BrowserSettings::default()).unwrap_or_else(|err| {
                tracing::warn!(
                    path = %native_path.display(),
                    %err,
                    "invalid native browser-settings.json; falling back to defaults"
                );
                BrowserSettings::default()
            });
        return service.apply_settings(normalized);
    }

    let legacy_candidates = [
        data_dir
            .join("plugins")
            .join("dimo.browser")
            .join("config.json"),
        data_dir
            .join("plugins")
            .join("runtimes")
            .join("plugins")
            .join("snapshots")
            .join("dimo.browser")
            .join("config.json"),
    ];
    for candidate in legacy_candidates {
        if let Ok(raw) = std::fs::read_to_string(&candidate)
            && let Ok(parsed) = serde_json::from_str::<Value>(&raw)
        {
            let migrated =
                parse_settings_value(&parsed, BrowserSettings::default()).unwrap_or_default();
            let applied = service.apply_settings(migrated);
            if let Err(error) = save_browser_settings(data_dir, &applied) {
                tracing::warn!(
                    path = %candidate.display(),
                    %error,
                    "failed to persist migrated browser settings"
                );
            } else {
                tracing::info!(
                    from = %candidate.display(),
                    to = %native_path.display(),
                    "migrated legacy browser plugin settings to native browser settings"
                );
            }
            return applied;
        }
    }

    service.apply_settings(BrowserSettings::default())
}

pub fn save_browser_settings(
    data_dir: &Path,
    settings: &BrowserSettings,
) -> Result<(), ApplicationError> {
    std::fs::create_dir_all(data_dir).map_err(|error| {
        ApplicationError::internal(format!("failed to create browser settings dir: {error}"))
    })?;
    let path = browser_settings_path(data_dir);
    let tmp = data_dir.join(format!("{SETTINGS_FILE_NAME}.tmp.{}", Uuid::new_v4()));
    let content = serde_json::to_string_pretty(settings).map_err(|error| {
        ApplicationError::internal(format!("failed to serialize browser settings: {error}"))
    })?;
    std::fs::write(&tmp, content).map_err(|error| {
        ApplicationError::internal(format!(
            "failed to write browser settings temp file: {error}"
        ))
    })?;
    if let Err(error) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::copy(&tmp, &path).map_err(|copy_err| {
            let _ = std::fs::remove_file(&tmp);
            ApplicationError::internal(format!(
                "failed to persist browser settings ({error}; fallback copy: {copy_err})"
            ))
        })?;
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(())
}

pub(crate) async fn dispatch(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let args: BrowserDispatchArgs = parse(args)?;
    let operation = args.operation.trim();
    if operation.is_empty() {
        return Err(ApplicationError::bad_request(
            "browser.dispatch requires a non-empty operation",
        ));
    }
    let input = if args.input.is_null() {
        json!({})
    } else {
        args.input
    };
    let profile_mutation = matches!(operation, "browser_profile" | "profile")
        && input
            .get("action")
            .and_then(Value::as_str)
            .is_some_and(|a| {
                matches!(
                    a.trim().to_ascii_lowercase().as_str(),
                    "create" | "set" | "delete"
                )
            });
    let result = browser_host::dispatch(
        &domains.browser_service,
        BUILTIN_BROWSER_CALLER_ID,
        operation,
        input,
    )
    .await
    .map_err(map_browser_error)?;

    if profile_mutation
        || matches!(
            operation,
            "settings.set" | "policy.setRules" | "profile.create" | "profile.remove" | "grant.set"
        )
    {
        let current = {
            let _guard = settings_write_lock()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let current = domains.browser_service.settings();
            if let Err(error) = save_browser_settings(&domains.data_dir, &current) {
                tracing::warn!(
                    operation,
                    %error,
                    "failed to persist browser settings after dispatch"
                );
            }
            current
        };
        emit_settings_updated(domains, &current);
    }
    Ok(result)
}

pub(crate) async fn settings_get(
    domains: &ServerApplicationDomains,
) -> Result<Value, ApplicationError> {
    serialize(domains.browser_service.settings())
}

pub(crate) async fn settings_update(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let patch_root = args
        .get("settings")
        .filter(|value| value.is_object())
        .unwrap_or(&args);
    let saved = {
        let _guard = settings_write_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let current = domains.browser_service.settings();
        let next = parse_settings_value(patch_root, current)?;
        let saved = domains.browser_service.apply_settings(next);
        save_browser_settings(&domains.data_dir, &saved)?;
        saved
    };
    emit_settings_updated(domains, &saved);
    serialize(saved)
}

pub(crate) async fn capabilities(
    domains: &ServerApplicationDomains,
) -> Result<Value, ApplicationError> {
    serialize(domains.browser_service.capabilities())
}

fn emit_settings_updated(domains: &ServerApplicationDomains, settings: &BrowserSettings) {
    if let Ok(settings_json) = serde_json::to_value(settings) {
        domains.events.emit(
            BROWSER_HOST_EVENT,
            json!({
                "kind": "settings.updated",
                "settings": settings_json,
            }),
        );
    }
}

fn map_browser_error(error: BrowserHostError) -> ApplicationError {
    let message = format!("{}: {}", error.code(), error.message());
    match error.code() {
        "browser_url_mismatch" => ApplicationError::conflict(message),
        "browser_invalid" | "browser_bad_address" | "browser_no_such_tab" => {
            ApplicationError::bad_request(message)
        }
        "browser_grant_required"
        | "browser_control_required"
        | "browser_tools_disabled"
        | "browser_eval_disabled"
        | "browser_blocked_by_policy" => ApplicationError::forbidden(message),
        "browser_unavailable" | "browser_disabled_by_policy" => {
            ApplicationError::capability_unavailable(message)
        }
        _ => ApplicationError::internal(message),
    }
}

fn parse_settings_value(
    raw: &Value,
    base: BrowserSettings,
) -> Result<BrowserSettings, ApplicationError> {
    let obj = raw
        .get("settings")
        .filter(|value| value.is_object())
        .unwrap_or(raw);
    let mut merged = serde_json::to_value(&base).unwrap_or_else(|_| json!({}));
    if let (Some(base_map), Some(patch_map)) = (merged.as_object_mut(), obj.as_object()) {
        for (key, value) in patch_map {
            if key == "rules" && !patch_map.contains_key("hostRules") {
                if let Some(rules) = normalize_legacy_rules(value)
                    && let Ok(val) = serde_json::to_value(rules)
                {
                    base_map.insert("hostRules".to_owned(), val);
                }
                continue;
            }
            if key == "hostRules" {
                if let Some(rules) = normalize_legacy_rules(value)
                    && let Ok(val) = serde_json::to_value(rules)
                {
                    base_map.insert("hostRules".to_owned(), val);
                }
                continue;
            }
            if key == "defaultTarget"
                && let (Some(existing), Some(patch_targets)) = (
                    base_map
                        .get_mut("defaultTarget")
                        .and_then(Value::as_object_mut),
                    value.as_object(),
                )
            {
                for (tk, tv) in patch_targets {
                    existing.insert(tk.clone(), tv.clone());
                }
                continue;
            }
            base_map.insert(key.clone(), value.clone());
        }
    }
    serde_json::from_value(merged).map_err(|err| {
        ApplicationError::bad_request(format!("invalid browser settings patch: {err}"))
    })
}

fn normalize_legacy_rules(value: &Value) -> Option<Vec<HostRule>> {
    let arr = value.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(rec) = item.as_object() else {
            continue;
        };
        let pattern = rec
            .get("pattern")
            .or_else(|| rec.get("hostPattern"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let raw_action = rec
            .get("action")
            .or_else(|| rec.get("mode"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        let action = match raw_action {
            "block" | "deny" => Some(HostRuleAction::Block),
            "system" | "confirm_writes" => Some(HostRuleAction::System),
            "builtin" | "allow" => Some(HostRuleAction::Builtin),
            _ => None,
        };
        if let (Some(pattern), Some(action)) = (pattern, action) {
            out.push(HostRule {
                pattern: pattern.to_owned(),
                action,
            });
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use browser_host::{BrowserService, EvalApprovalMode, GrantLevel, UnavailableNative};
    use serde_json::json;

    use super::*;

    #[test]
    fn settings_persistence_roundtrip_and_legacy_migration() {
        let dir = tempfile::tempdir().expect("tempdir");
        let legacy_dir = dir.path().join("plugins").join("dimo.browser");
        std::fs::create_dir_all(&legacy_dir).expect("mkdir");
        std::fs::write(
            legacy_dir.join("config.json"),
            serde_json::to_string(&json!({
                "toolsEnabled": false,
                "defaultGrant": "read",
                "evalEnabled": false,
                "evalApproval": "silent",
                "hostRules": [
                    { "pattern": "example.com", "action": "system" },
                    { "hostPattern": "blocked.test", "mode": "deny" }
                ]
            }))
            .expect("json"),
        )
        .expect("write legacy");

        let service = Arc::new(BrowserService::with_data_dir(
            Arc::new(UnavailableNative),
            false,
            Some(dir.path().to_path_buf()),
        ));
        let migrated = load_or_migrate_browser_settings(dir.path(), &service);
        assert!(!migrated.tools_enabled);
        assert_eq!(migrated.default_grant, GrantLevel::Read);
        assert!(!migrated.eval_enabled);
        assert_eq!(migrated.eval_approval, EvalApprovalMode::Silent);
        assert_eq!(migrated.host_rules.len(), 2);
        assert!(browser_settings_path(dir.path()).is_file());

        // Subsequent load reads native browser-settings.json directly.
        let mut updated = migrated.clone();
        updated.tools_enabled = true;
        save_browser_settings(dir.path(), &updated).expect("save");
        let service2 = BrowserService::with_data_dir(
            Arc::new(UnavailableNative),
            false,
            Some(dir.path().to_path_buf()),
        );
        let reloaded = load_or_migrate_browser_settings(dir.path(), &service2);
        assert!(reloaded.tools_enabled);
        assert_eq!(reloaded.default_grant, GrantLevel::Read);
    }

    #[tokio::test]
    async fn browser_dispatch_operates_with_builtin_caller_id() {
        let service = BrowserService::new(Arc::new(UnavailableNative), false);
        let caps = browser_host::dispatch(
            &service,
            BUILTIN_BROWSER_CALLER_ID,
            "capabilities",
            json!({}),
        )
        .await
        .expect("capabilities");
        assert_eq!(caps["available"], false);

        let listed =
            browser_host::dispatch(&service, BUILTIN_BROWSER_CALLER_ID, "tab.list", json!({}))
                .await
                .expect("tab.list");
        assert_eq!(listed["tabs"], json!([]));
    }

    #[test]
    fn browser_url_mismatch_maps_to_conflict_application_error() {
        let app_err = map_browser_error(BrowserHostError::new(
            "browser_url_mismatch",
            "expected https://example.test/ but got https://other.test/",
        ));
        assert_eq!(
            app_err.envelope().code,
            remote_protocol::ErrorCode::Conflict
        );
        assert!(app_err.envelope().message.contains("browser_url_mismatch"));
    }
}
