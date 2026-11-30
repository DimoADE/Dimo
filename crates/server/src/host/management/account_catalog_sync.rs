use std::{collections::HashMap, path::Path, sync::Arc};

use agents::{
    AgentId, AgentKind, AgentRuntime, AgentSessionControlsSnapshot, CatalogRefreshPolicy,
    ProfileManagementActionKind,
};
use api_types::{AgentAuthenticationStatus, AgentManagementActionReceipt};
use application::ApplicationError;
use db::{DbPool as SqlitePool, models::provider_instance::ProviderInstanceRecord};
use services::services::agent_management::AgentManagementApplicationService;

use super::{
    account_flow,
    diagnostics_and_env::{management_program_names, spawn_antigravity_login_flow},
    instance_scope::sync_custom_instance_auth_summary,
    read_agent_environment, recorded_authentication, resolve_management_action_program,
};

pub(super) async fn start_antigravity_login(
    pool: &SqlitePool,
    agent_runtime: Option<&Arc<AgentRuntime>>,
    agent_id: AgentId,
    action: &agents::ProfileManagementAction,
) -> Result<AgentManagementActionReceipt, ApplicationError> {
    if let Some(pending) = account_flow::peek_account_flow(&agent_id) {
        let is_finished =
            if let Ok(contents) = tokio::fs::read_to_string(&pending.result_path).await {
                account_flow::parse_account_flow_exit(&contents).is_some()
            } else {
                false
            };
        if is_finished {
            account_flow::take_account_flow(&agent_id);
            let _ = tokio::fs::remove_file(&pending.result_path).await;
        } else {
            return Err(ApplicationError::conflict(
                "登录正在进行，请先在浏览器中完成",
            ));
        }
    }
    let environment = read_agent_environment(pool, &agent_id).await?;
    let program = resolve_management_action_program(pool, &agent_id, action, &environment)
        .await
        .ok_or_else(|| {
            ApplicationError::bad_request(format!(
                "未找到 {}；请重新安装或修复此 Agent。",
                management_program_names(action)
            ))
        })?;
    spawn_antigravity_login_flow(
        pool.clone(),
        agent_runtime.cloned(),
        agent_id,
        None,
        action,
        environment,
        program,
    )
    .await
}

pub(super) async fn invalidate_catalog_and_stale_sessions(
    pool: &SqlitePool,
    agent_runtime: Option<&Arc<AgentRuntime>>,
    agent_id: &AgentId,
    instance_id: Option<&str>,
    reason: &'static str,
) {
    if let Some(runtime) = agent_runtime {
        runtime
            .mark_agent_sessions_config_stale(agent_id, reason)
            .await;
    }
    let result = match instance_id {
        Some(instance_id) => {
            conversations::invalidate_open_capability_catalog_for_provider_instance(
                pool,
                agent_id,
                Some(instance_id),
            )
            .await
        }
        None => conversations::invalidate_open_capability_catalog(pool, agent_id).await,
    };
    if let Err(error) = result {
        tracing::warn!(
            agent_id = %agent_id,
            instance_id = ?instance_id,
            %error,
            "failed to invalidate capability catalog after account change"
        );
    }
}

pub(super) async fn finalize_antigravity_login_success(
    pool: &SqlitePool,
    agent_runtime: Option<&Arc<AgentRuntime>>,
    agent_id: &AgentId,
    custom_record: Option<&ProviderInstanceRecord>,
    environment: &HashMap<String, String>,
    home: &Path,
    captured_controls: Option<AgentSessionControlsSnapshot>,
) {
    // Populate `email` in `acp_token.json` before fingerprinting so the
    // recorded catalog matches subsequent reads without an extra probe.
    let account_email =
        agents::resolve_antigravity_account_label_with_env(Some(home), environment).await;

    let instance_id = custom_record.map(|record| record.instance_id.as_str());
    match custom_record {
        Some(record) => {
            let mode = agents::recorded_auth_method(environment)
                .unwrap_or("oauth-personal")
                .to_string();
            let _ = sync_custom_instance_auth_summary(
                pool,
                record,
                agent_id,
                &mode,
                None,
                account_email,
            )
            .await;
        }
        None => {
            let service = AgentManagementApplicationService::new(pool.clone());
            let recorded = recorded_authentication(pool, agent_id).await;
            if recorded != AgentAuthenticationStatus::Account
                && let Err(error) = service
                    .sync_authentication(agent_id, AgentAuthenticationStatus::Account, None)
                    .await
            {
                tracing::warn!(
                    agent_id = %agent_id,
                    %error,
                    "failed to sync Antigravity authentication before recording catalog"
                );
            }
            if let Err(error) = service.set_account_signed_out(agent_id, false).await {
                tracing::warn!(
                    agent_id = %agent_id,
                    %error,
                    "failed to clear Antigravity signed-out flag after login"
                );
            }
        }
    }

    invalidate_catalog_and_stale_sessions(
        pool,
        agent_runtime,
        agent_id,
        instance_id,
        "Agent 账号已变更",
    )
    .await;

    let Some(controls) = captured_controls else {
        return;
    };
    match conversations::resolve_agent_runtime_launch_settings_for_provider_instance(
        pool,
        agent_id,
        instance_id,
    )
    .await
    {
        Ok(launch) => {
            if let Err(error) =
                conversations::record_open_capability_catalog(pool, agent_id, &launch, &controls)
                    .await
            {
                tracing::warn!(
                    agent_id = %agent_id,
                    instance_id = ?instance_id,
                    %error,
                    "failed to persist capability catalog captured from Antigravity login"
                );
            }
        }
        Err(error) => {
            tracing::warn!(
                agent_id = %agent_id,
                instance_id = ?instance_id,
                %error,
                "failed to resolve launch settings after Antigravity login"
            );
        }
    }
}

pub(super) async fn after_account_flow_succeeded(
    pool: &SqlitePool,
    agent_runtime: Option<&Arc<AgentRuntime>>,
    agent_id: &AgentId,
    instance_id: Option<&str>,
    kind: ProfileManagementActionKind,
) {
    match kind {
        ProfileManagementActionKind::Logout => {
            invalidate_catalog_and_stale_sessions(
                pool,
                agent_runtime,
                agent_id,
                instance_id,
                "Agent 账号已退出",
            )
            .await;
        }
        ProfileManagementActionKind::Login => {
            // Antigravity already invalidated stale entries and passively
            // persisted the new account's controls during `finalize_antigravity_login_success`.
            if AgentKind::Antigravity.matches_id(agent_id.as_str()) {
                return;
            }
            invalidate_catalog_and_stale_sessions(
                pool,
                agent_runtime,
                agent_id,
                instance_id,
                "Agent 账号已变更",
            )
            .await;
            if agents::catalog_refresh_policy_for_agent(agent_id.as_str())
                == CatalogRefreshPolicy::BackgroundNativeProbe
                && let Some(runtime) = agent_runtime.cloned()
            {
                let pool = pool.clone();
                let agent_id = agent_id.clone();
                let instance_id = instance_id.map(str::to_string);
                tokio::spawn(async move {
                    if let Err(error) =
                        conversations::refresh_open_capability_catalog_for_provider_instance(
                            &pool,
                            &runtime,
                            &agent_id,
                            instance_id.as_deref(),
                        )
                        .await
                    {
                        tracing::debug!(
                            agent_id = %agent_id,
                            instance_id = ?instance_id,
                            %error,
                            "background capability catalog refresh after login did not complete"
                        );
                    }
                });
            }
        }
        _ => {}
    }
}
