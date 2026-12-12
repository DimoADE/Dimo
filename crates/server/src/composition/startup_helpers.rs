use super::*;

/// Background startup hydration of capability catalogs for enabled, ready,
/// authenticated native engines (`CatalogRefreshPolicy::BackgroundNativeProbe`).
/// Explicitly skips `PassiveOnly` engines (e.g. Antigravity) so heavy ACP
/// servers are never auto-spawned on startup.
pub(super) async fn warm_native_capability_catalogs(pool: &SqlitePool, agent_runtime: &Arc<AgentRuntime>) {
    let Ok(views) =
        services::services::agent_management::AgentManagementApplicationService::new(pool.clone())
            .list()
            .await
    else {
        return;
    };
    for view in views {
        if !view.enabled || view.retired {
            continue;
        }
        if view.lifecycle != api_types::AgentLifecycleState::Ready {
            continue;
        }
        if !matches!(
            view.authentication,
            api_types::AgentAuthenticationStatus::Account
                | api_types::AgentAuthenticationStatus::ApiKey
                | api_types::AgentAuthenticationStatus::NotRequired
        ) {
            continue;
        }
        if agents::catalog_refresh_policy_for_agent(view.agent_id.as_str())
            != agents::CatalogRefreshPolicy::BackgroundNativeProbe
        {
            continue;
        }
        let Ok(resolved) = conversations::resolve_instant_capability_catalog_for_provider_instance(
            pool,
            &view.agent_id,
            None,
        )
        .await
        else {
            continue;
        };
        if !resolved.needs_background_refresh {
            continue;
        }
        if let Err(error) = conversations::refresh_open_capability_catalog_for_provider_instance(
            pool,
            agent_runtime,
            &view.agent_id,
            None,
        )
        .await
        {
            tracing::debug!(
                agent_id = %view.agent_id,
                %error,
                "startup background capability catalog hydration skipped"
            );
        }
    }
}

pub(super) struct PluginStartupContext {
    pub(super) plugin_control_plane: Arc<PluginControlPlane>,
    pub(super) worker_runtime: Arc<plugins::PluginWorkerRuntimeProvider>,
    pub(super) capability_broker: Arc<plugins::HostCapabilityBroker>,
    pub(super) host_call: Arc<plugins::PluginHostCall>,
    pub(super) delegation_broker: Arc<delegation::DelegationBroker>,
    pub(super) deployment: Arc<LocalDeployment>,
    pub(super) data_dir: PathBuf,
    pub(super) developer_link_slot: Arc<Mutex<Option<JoinHandle<()>>>>,
}

pub(super) async fn initialize_plugins_and_runtime(
    ctx: &PluginStartupContext,
) -> Result<(), ServerBootstrapError> {
    let bundled_roots = ctx
        .plugin_control_plane
        .install_bundled_official_plugins(&ctx.data_dir, None)
        .await
        .map_err(|error| ServerBootstrapError::Plugin(error.to_string()))?;
    if let Err(error) = ctx
        .plugin_control_plane
        .import_queued_developer_links()
        .await
    {
        tracing::warn!(%error, "queued linked Plugin inbox import failed");
    }
    let catalog = ctx
        .plugin_control_plane
        .catalog()
        .await
        .map_err(|error| ServerBootstrapError::Plugin(error.to_string()))?;
    let enabled_worker_exists = catalog.iter().any(|plugin| {
        plugin.activation == plugins::PluginActivation::Enabled
            && plugin.entrypoints.worker.is_some()
    });
    let has_developer_links = catalog
        .iter()
        .any(|plugin| plugin.source.kind == plugins::PluginSourceKind::DeveloperLink);
    let recovery_failures = if enabled_worker_exists || has_developer_links {
        match ctx.worker_runtime.resolve().await {
            Ok(node) => {
                let activation = plugins::BundledPluginActivation {
                    node_executable: node.clone(),
                    broker: ctx.capability_broker.clone(),
                };
                if let Err(error) = ctx
                    .plugin_control_plane
                    .refresh_installed_bundled_plugins(&bundled_roots, Some(&activation))
                    .await
                {
                    tracing::warn!(%error, "official plugin packages could not be refreshed");
                }
                let dev_link_task = plugins::PluginControlPlane::spawn_developer_link_refresh(
                    ctx.plugin_control_plane.clone(),
                    node.clone(),
                    ctx.data_dir.join("plugins").join("dev-candidates"),
                    ctx.capability_broker.clone(),
                );
                if let Some(previous) = ctx.developer_link_slot.lock().await.replace(dev_link_task)
                {
                    previous.abort();
                }
                if enabled_worker_exists {
                    ctx.plugin_control_plane
                        .recover_enabled_workers(
                            &node,
                            &ctx.data_dir.join("plugins").join("dev-candidates"),
                            ctx.capability_broker.clone(),
                        )
                        .await
                        .map_err(|error| ServerBootstrapError::Plugin(error.to_string()))?
                } else {
                    Vec::new()
                }
            }
            Err(error) => {
                tracing::warn!(%error, "Plugin Worker Runtime could not be provisioned");
                Vec::new()
            }
        }
    } else {
        if let Err(error) = ctx
            .plugin_control_plane
            .refresh_installed_bundled_plugins(&bundled_roots, None)
            .await
        {
            tracing::warn!(%error, "official plugin packages could not be refreshed");
        }
        Vec::new()
    };
    for failure in recovery_failures {
        tracing::warn!(
            plugin_id = %failure.plugin_id,
            code = %failure.code,
            error = %failure.message,
            "enabled plugin Worker could not be restored"
        );
    }
    ctx.plugin_control_plane
        .sync_official_product_mcp_gate()
        .await
        .map_err(|error| ServerBootstrapError::Plugin(error.to_string()))?;
    if let Err(error) = services::services::mcp::patch_grok_product_mcp_startup_timeout() {
        tracing::warn!(%error, "Grok product MCP startup timeout patch failed");
    }
    let host_config = ctx.deployment.config().read().await.clone();
    if let Err(error) = crate::host::plugin_projections::refresh_official_product_runtime_with(
        &ctx.plugin_control_plane,
        &ctx.delegation_broker,
        &host_config,
    )
    .await
    {
        tracing::warn!(%error, "official product runtime sync failed");
    }
    crate::host::plugin_projections::refresh_enabled_plugin_mcp_projections(
        ctx.deployment.db(),
        &ctx.plugin_control_plane,
        &ctx.worker_runtime,
        &ctx.host_call,
    )
    .await;
    Ok(())
}

pub(super) async fn shutdown_plugin_control_plane(
    plugin_control_plane: &PluginControlPlane,
    capability_broker: &plugins::HostCapabilityBroker,
) {
    let catalog =
        match tokio::time::timeout(Duration::from_secs(1), plugin_control_plane.catalog()).await {
            Ok(Ok(catalog)) => catalog,
            Ok(Err(error)) => {
                tracing::warn!(%error, "could not read plugin catalog during shutdown");
                return;
            }
            Err(_) => {
                tracing::warn!("timed out reading plugin catalog during shutdown");
                return;
            }
        };

    let plugin_ids: Vec<String> = catalog
        .into_iter()
        .map(|plugin| plugin.id().to_string())
        .collect();
    if plugin_ids.is_empty() {
        return;
    }

    let shutdown_futures = plugin_ids.into_iter().map(|plugin_id| async move {
        capability_broker.kill_plugin_processes(&plugin_id).await;
        let _ = plugin_control_plane.deactivate_worker(&plugin_id).await;
    });
    if tokio::time::timeout(
        Duration::from_millis(1500),
        futures::future::join_all(shutdown_futures),
    )
    .await
    .is_err()
    {
        tracing::warn!("timed out shutting down plugin workers during shutdown");
    }
}
