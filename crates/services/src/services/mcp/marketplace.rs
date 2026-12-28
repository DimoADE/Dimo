//! Marketplace HTTP client and unified provider orchestration across the
//! built-in connector catalog, Official MCP Registry, and Smithery.

use std::{collections::BTreeSet, sync::LazyLock, time::Duration};

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::{
    catalog::{
        self, MARKETPLACE_BUILTIN, MARKETPLACE_CONNECTOR_CATALOG, MARKETPLACE_OPEN_CONNECTOR,
    },
    error::{McpError, bad, internal, not_found},
    local_servers::{install_targets, installed_server_ids, scan_local_servers_with_tools},
    official_registry::{
        build_official_install_options, fetch_official_server_detail, official_entry_to_item,
        resolve_official_install_spec, search_official_registry,
    },
    smithery::{
        build_smithery_install_options, clean_opt, fetch_smithery_server_detail,
        fetch_smithery_server_summary, resolve_smithery_install_spec, search_smithery,
    },
    spec::canonicalize_spec,
    types::{
        LocalMcpServer, MARKETPLACE_OFFICIAL, MARKETPLACE_SMITHERY, McpAppType, McpMarketplaceItem,
        McpMarketplaceProvider, McpMarketplaceServerDetail, collect_protocols_from_options,
        select_default_install_option,
    },
};

static MARKETPLACE_HTTP_CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(20))
        .user_agent("dimo-mcp-market/1.0")
        .build()
        .map_err(|e| format!("failed to initialize marketplace HTTP client: {e}"))
});

// ---------------------------------------------------------------------------
// HTTP helpers
// ---------------------------------------------------------------------------

pub(super) fn marketplace_http_client() -> Result<reqwest::Client, McpError> {
    match &*MARKETPLACE_HTTP_CLIENT {
        Ok(client) => Ok(client.clone()),
        Err(err) => Err(internal(err.clone())),
    }
}

pub(super) async fn send_request(
    context: &str,
    request: reqwest::RequestBuilder,
) -> Result<reqwest::Response, McpError> {
    request
        .send()
        .await
        .map_err(|err| internal(format!("{context}: {err}")))
}

pub(super) async fn parse_json_response<T: DeserializeOwned>(
    response: reqwest::Response,
    context: &str,
) -> Result<T, McpError> {
    let raw = response
        .text()
        .await
        .map_err(|e| internal(format!("{context}: failed to read response body: {e}")))?;
    serde_json::from_str::<T>(&raw)
        .map_err(|e| internal(format!("{context}: invalid JSON response: {e}")))
}

pub(super) fn annotate_item_status(
    item: &mut McpMarketplaceItem,
    installed_ids: &BTreeSet<String>,
) {
    if installed_ids.contains(&item.server_id.to_ascii_lowercase()) {
        item.status = Some("connected".to_string());
    } else if item.status.is_none() {
        item.status = Some("available".to_string());
    }
}

pub async fn list_marketplaces() -> Result<Vec<McpMarketplaceProvider>, McpError> {
    Ok(vec![
        McpMarketplaceProvider {
            id: MARKETPLACE_OFFICIAL.to_string(),
            name: "Official MCP Registry".to_string(),
            description: "registry.modelcontextprotocol.io official MCP server registry"
                .to_string(),
        },
        McpMarketplaceProvider {
            id: MARKETPLACE_SMITHERY.to_string(),
            name: "Smithery".to_string(),
            description: "smithery.ai MCP server marketplace".to_string(),
        },
        McpMarketplaceProvider {
            id: MARKETPLACE_CONNECTOR_CATALOG.to_string(),
            name: "Connector Marketplace".to_string(),
            description:
                "1,700+ built-in connectors and MCP servers across Developer Tools, Analytics, MCP, Marketing Automation, Social, Productivity, Communication, and Design"
                    .to_string(),
        },
        McpMarketplaceProvider {
            id: MARKETPLACE_OPEN_CONNECTOR.to_string(),
            name: "Open Connector".to_string(),
            description: "Oomol / Composio 1,500+ SaaS application connectors".to_string(),
        },
    ])
}

pub(super) fn snapshot_matches_official_server_id(
    snapshot_server_id: &str,
    requested_id: &str,
) -> bool {
    let req = requested_id.trim();
    if req.contains('/') {
        snapshot_server_id.eq_ignore_ascii_case(req)
    } else {
        true
    }
}

pub(super) fn merge_official_search_results(
    online: Vec<McpMarketplaceItem>,
    snapshot: Vec<McpMarketplaceItem>,
    category: Option<&str>,
    max_items: usize,
    installed_ids: &BTreeSet<String>,
) -> Vec<McpMarketplaceItem> {
    let want_category = category
        .map(str::trim)
        .filter(|cat| !cat.is_empty() && !cat.eq_ignore_ascii_case("all"))
        .map(|cat| catalog::normalize_connector_category(Some(cat), "", ""));

    let mut merged = Vec::new();
    let mut seen = BTreeSet::new();

    for mut item in online {
        annotate_item_status(&mut item, installed_ids);
        if let Some(ref want) = want_category
            && item.category.as_deref() != Some(want.as_str())
        {
            continue;
        }
        if seen.insert(item.server_id.to_ascii_lowercase()) {
            merged.push(item);
            if merged.len() >= max_items {
                return merged;
            }
        }
    }

    for item in snapshot {
        if seen.insert(item.server_id.to_ascii_lowercase()) {
            merged.push(item);
            if merged.len() >= max_items {
                break;
            }
        }
    }

    merged
}

pub async fn search_marketplace_with_category(
    provider_id: String,
    query: Option<String>,
    category: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<McpMarketplaceItem>, McpError> {
    let q = query.unwrap_or_default();
    let max_catalog = match limit {
        Some(100) if q.trim().is_empty() => catalog::catalog_total_count(),
        Some(n) => (n as usize).clamp(1, 2500),
        None => catalog::catalog_total_count(),
    };
    let installed_ids = installed_server_ids();

    match provider_id.as_str() {
        ""
        | "all"
        | MARKETPLACE_CONNECTOR_CATALOG
        | MARKETPLACE_OPEN_CONNECTOR
        | MARKETPLACE_BUILTIN => Ok(catalog::search_builtin_catalog(
            &q,
            category.as_deref(),
            max_catalog,
            &installed_ids,
        )),
        MARKETPLACE_OFFICIAL => {
            let snapshot_items = catalog::search_builtin_catalog(
                &q,
                category.as_deref(),
                max_catalog,
                &installed_ids,
            );
            if q.trim().is_empty() {
                return Ok(snapshot_items);
            }
            let online =
                search_official_registry(&q, limit.unwrap_or(50).clamp(1, 100))
                    .await
                    .unwrap_or_default();
            Ok(merge_official_search_results(
                online,
                snapshot_items,
                category.as_deref(),
                max_catalog,
                &installed_ids,
            ))
        }
        MARKETPLACE_SMITHERY => {
            let max = limit.unwrap_or(30).clamp(1, 100);
            match search_smithery(&q, max).await {
                Ok(mut items) => {
                    for item in &mut items {
                        annotate_item_status(item, &installed_ids);
                    }
                    let mut seen: BTreeSet<String> = items
                        .iter()
                        .map(|item| item.server_id.to_ascii_lowercase())
                        .collect();
                    for item in catalog::search_builtin_catalog(
                        &q,
                        category.as_deref(),
                        max_catalog,
                        &installed_ids,
                    ) {
                        if seen.insert(item.server_id.to_ascii_lowercase()) {
                            items.push(item);
                        }
                        if items.len() >= max_catalog {
                            break;
                        }
                    }
                    Ok(items)
                }
                Err(_) => Ok(catalog::search_builtin_catalog(
                    &q,
                    category.as_deref(),
                    max_catalog,
                    &installed_ids,
                )),
            }
        }
        _ => Err(bad(format!(
            "unsupported marketplace provider: {provider_id}"
        ))),
    }
}

pub async fn get_marketplace_server_detail(
    provider_id: String,
    server_id: String,
) -> Result<McpMarketplaceServerDetail, McpError> {
    let installed_ids = installed_server_ids();
    match provider_id.as_str() {
        MARKETPLACE_CONNECTOR_CATALOG | MARKETPLACE_OPEN_CONNECTOR | MARKETPLACE_BUILTIN => {
            catalog::get_snapshot_server_detail(&server_id, &installed_ids).ok_or_else(|| {
                not_found(format!(
                    "connector '{}' not found in built-in catalog",
                    server_id
                ))
            })
        }
        MARKETPLACE_OFFICIAL => {
            if let Some(detail) = catalog::get_snapshot_server_detail(&server_id, &installed_ids)
                && snapshot_matches_official_server_id(&detail.server_id, &server_id)
            {
                return Ok(detail);
            }
            let detail = fetch_official_server_detail(&server_id).await?;
            let mut item = official_entry_to_item(&detail);
            annotate_item_status(&mut item, &installed_ids);
            let install_options = build_official_install_options(&detail.server)?;
            let default_option = select_default_install_option(&install_options);
            let spec = default_option
                .map(|option| option.spec.clone())
                .ok_or_else(|| not_found("official server has no installable option"))?;
            Ok(McpMarketplaceServerDetail {
                provider_id: MARKETPLACE_OFFICIAL.to_string(),
                server_id: item.server_id,
                name: item.name,
                description: item.description,
                homepage: item.homepage,
                remote: item.remote,
                verified: item.verified,
                icon_url: item.icon_url,
                latest_version: item.latest_version,
                protocols: item.protocols,
                owner: item.owner,
                namespace: item.namespace,
                downloads: item.downloads,
                score: item.score,
                is_deployed: item.is_deployed,
                category: item.category,
                kind: item.kind,
                status: item.status,
                default_option_id: default_option.map(|option| option.id.clone()),
                install_options,
                spec,
            })
        }
        MARKETPLACE_SMITHERY => {
            let detail = match fetch_smithery_server_detail(&server_id).await {
                Ok(detail) => detail,
                Err(err) => {
                    if let Some(fallback) =
                        catalog::get_snapshot_server_detail(&server_id, &installed_ids)
                    {
                        return Ok(fallback);
                    }
                    return Err(err);
                }
            };
            let summary = fetch_smithery_server_summary(&server_id).await;
            let install_options = build_smithery_install_options(&detail)?;
            let default_option = select_default_install_option(&install_options);
            let spec = default_option
                .map(|item| item.spec.clone())
                .ok_or_else(|| {
                    not_found(format!(
                        "smithery server '{}' does not provide installable connection info",
                        detail.qualified_name
                    ))
                })?;
            let description = clean_opt(detail.description.clone())
                .or_else(|| {
                    summary
                        .as_ref()
                        .and_then(|s| clean_opt(s.description.clone()))
                })
                .unwrap_or_else(|| "No description".to_string());
            let category = Some(catalog::normalize_connector_category(
                None,
                &detail.display_name,
                &description,
            ));
            let status = if installed_ids.contains(&detail.qualified_name.to_ascii_lowercase()) {
                Some("connected".to_string())
            } else {
                Some("available".to_string())
            };
            Ok(McpMarketplaceServerDetail {
                provider_id: MARKETPLACE_SMITHERY.to_string(),
                server_id: detail.qualified_name.clone(),
                name: detail.display_name.clone(),
                description,
                homepage: clean_opt(detail.homepage.clone())
                    .or_else(|| summary.as_ref().and_then(|s| clean_opt(s.homepage.clone()))),
                remote: detail.remote,
                verified: detail.verified || summary.as_ref().map(|s| s.verified).unwrap_or(false),
                icon_url: clean_opt(detail.icon_url.clone())
                    .or_else(|| summary.as_ref().and_then(|s| clean_opt(s.icon_url.clone()))),
                latest_version: None,
                protocols: collect_protocols_from_options(&install_options),
                owner: clean_opt(detail.owner.clone())
                    .or_else(|| summary.as_ref().and_then(|s| clean_opt(s.owner.clone()))),
                namespace: clean_opt(detail.namespace.clone()).or_else(|| {
                    summary
                        .as_ref()
                        .and_then(|s| clean_opt(s.namespace.clone()))
                }),
                downloads: detail
                    .use_count
                    .or_else(|| summary.as_ref().and_then(|s| s.use_count)),
                score: detail
                    .score
                    .or_else(|| summary.as_ref().and_then(|s| s.score)),
                is_deployed: detail
                    .is_deployed
                    .or_else(|| summary.as_ref().and_then(|s| s.is_deployed)),
                category,
                kind: Some("mcp".to_string()),
                status,
                default_option_id: default_option.map(|item| item.id.clone()),
                install_options,
                spec,
            })
        }
        _ => Err(bad(format!(
            "unsupported marketplace provider: {provider_id}"
        ))),
    }
}

pub async fn install_marketplace_server(
    provider_id: String,
    server_id: String,
    global: bool,
    apps: Vec<McpAppType>,
    option_id: Option<String>,
    parameter_values: Option<Value>,
    spec_override: Option<Value>,
) -> Result<Vec<LocalMcpServer>, McpError> {
    let values: Map<String, Value> = parameter_values
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let spec = if let Some(raw_spec) = spec_override.as_ref() {
        canonicalize_spec(raw_spec, "marketplace install override")?
    } else {
        match provider_id.as_str() {
            MARKETPLACE_CONNECTOR_CATALOG | MARKETPLACE_OPEN_CONNECTOR | MARKETPLACE_BUILTIN => {
                catalog::resolve_snapshot_install_spec(&server_id, &option_id, &values)?
            }
            MARKETPLACE_OFFICIAL => {
                let use_snapshot =
                    catalog::get_snapshot_server_detail(&server_id, &BTreeSet::new()).is_some_and(
                        |detail| snapshot_matches_official_server_id(&detail.server_id, &server_id),
                    );
                if use_snapshot
                    && let Ok(resolved) =
                        catalog::resolve_snapshot_install_spec(&server_id, &option_id, &values)
                {
                    resolved
                } else {
                    let detail = fetch_official_server_detail(&server_id).await?;
                    resolve_official_install_spec(&detail.server, &option_id, &values)?
                }
            }
            MARKETPLACE_SMITHERY => match fetch_smithery_server_detail(&server_id).await {
                Ok(detail) => resolve_smithery_install_spec(&detail, &option_id, &values)?,
                Err(err) => {
                    if let Ok(resolved) =
                        catalog::resolve_snapshot_install_spec(&server_id, &option_id, &values)
                    {
                        resolved
                    } else {
                        return Err(err);
                    }
                }
            },
            _ => {
                return Err(bad(format!(
                    "unsupported marketplace provider: {provider_id}"
                )));
            }
        }
    };

    install_targets(&server_id, &spec, global, &apps)?;
    scan_local_servers_with_tools().await
}
