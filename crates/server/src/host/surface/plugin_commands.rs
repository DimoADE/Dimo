use std::path::{Path, PathBuf};

use application::ApplicationError;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PluginPathArgs {
    pub(super) path: String,
    pub(super) developer_link: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PluginContributionsArgs {
    #[serde(alias = "plugin_id")]
    pub(super) plugin_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PluginRollbackArgs {
    #[serde(alias = "plugin_id")]
    pub(super) plugin_id: String,
    #[serde(default, alias = "permission_ids")]
    pub(super) permission_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PluginMarketplaceInstallSource {
    #[serde(alias = "owner")]
    pub(super) publisher: String,
    #[serde(
        alias = "pluginId",
        alias = "plugin_id",
        alias = "pluginName",
        alias = "plugin_name"
    )]
    pub(super) id: String,
    #[serde(default)]
    pub(super) version: Option<String>,
    #[serde(default)]
    pub(super) digest: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PluginInstallSource {
    #[serde(default, alias = "artifact_id")]
    pub(super) artifact_id: Option<String>,
    #[serde(default)]
    pub(super) marketplace: Option<PluginMarketplaceInstallSource>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PluginInstallArgs {
    #[serde(default)]
    pub(super) path: Option<String>,
    #[serde(default)]
    pub(super) source: Option<PluginInstallSource>,
    #[serde(default)]
    pub(super) conflict: Option<String>,
}

impl ServerApplicationDomains {
    pub(super) async fn plugin_workflow_catalog(&self) -> Result<Value, ApplicationError> {
        let catalog = self.plugin_catalog().await?;
        let actions = catalog.get("actions").cloned().unwrap_or(json!([]));
        Ok(json!({ "workflows": actions }))
    }

    pub(super) async fn plugin_marketplace_index(&self) -> Result<Value, ApplicationError> {
        let index_path = plugins::default_index_path(&self.runtime_root);
        let mut listings = plugins::load_index(&index_path)
            .unwrap_or_default()
            .listings;
        let mut seen: std::collections::HashSet<(String, String)> = listings
            .iter()
            .map(|item| (item.publisher.clone(), item.plugin_id.clone()))
            .collect();
        let page_value = self.plugin_marketplace_catalog(json!({})).await?;
        let page: plugins::CatalogPage =
            serde_json::from_value(page_value).map_err(internal_error)?;
        for listing in page.official.into_iter().chain(page.community) {
            let mapped = catalog_listing_to_marketplace_listing(listing);
            if seen.insert((mapped.publisher.clone(), mapped.plugin_id.clone())) {
                listings.push(mapped);
            }
        }
        serialize(plugins::MarketplaceIndex { listings })
    }

    pub(super) async fn plugin_install(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: PluginInstallArgs = parse(args)?;
        let conflict = args.conflict.unwrap_or_else(|| "reject".to_string());
        if let Some(path) = args
            .source
            .as_ref()
            .and_then(|source| source.artifact_id.as_deref())
            .filter(|path| !path.trim().is_empty())
            .map(str::to_string)
            .or_else(|| args.path.filter(|path| !path.trim().is_empty()))
        {
            return self
                .plugin_control_import(json!({
                    "path": path,
                    "conflictDecision": conflict,
                }))
                .await;
        }
        if let Some(marketplace) = args.source.and_then(|source| source.marketplace) {
            return self
                .install_marketplace_plugin_source(marketplace, &conflict)
                .await;
        }
        Err(ApplicationError::bad_request(
            "plugin install source is invalid",
        ))
    }

    async fn install_marketplace_plugin_source(
        &self,
        marketplace: PluginMarketplaceInstallSource,
        conflict_decision: &str,
    ) -> Result<Value, ApplicationError> {
        let publisher = marketplace.publisher.trim();
        let plugin_id = marketplace.id.trim();
        if publisher.is_empty() || plugin_id.is_empty() {
            return Err(ApplicationError::bad_request(
                "marketplace source requires publisher and id",
            ));
        }
        let qualified_id = if plugin_id.contains('.') {
            plugin_id.to_owned()
        } else {
            format!("{publisher}.{plugin_id}")
        };
        let short_name = plugin_id
            .strip_prefix(&format!("{publisher}."))
            .unwrap_or(plugin_id);
        if plugins::is_authoring_sample_plugin_id(plugin_id)
            || plugins::is_authoring_sample_plugin_id(&qualified_id)
        {
            return Err(ApplicationError::not_found(format!(
                "{publisher}/{short_name}"
            )));
        }

        let requested_version = marketplace
            .version
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let requested_digest = marketplace
            .digest
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let origin_url = plugins::marketplace_listing_url(publisher, short_name);

        // 1. Local marketplace index entry (e.g., offline / signed local archive)
        let index_path = plugins::default_index_path(&self.runtime_root);
        if let Ok(index) = plugins::load_index(&index_path)
            && let Some(entry) = index.listings.into_iter().find(|item| {
                item.publisher == publisher
                    && (item.plugin_id == plugin_id
                        || item.plugin_id == qualified_id
                        || item.plugin_id == short_name)
                    && requested_version.is_none_or(|ver| {
                        item.version.strip_prefix('v').unwrap_or(&item.version)
                            == ver.strip_prefix('v').unwrap_or(ver)
                    })
            })
        {
            if let Some(expected_digest) = requested_digest
                && !entry.package_digest.is_empty()
                && entry.package_digest != expected_digest
            {
                return Err(ApplicationError::conflict(format!(
                    "marketplace listing digest {} does not match requested digest {expected_digest}",
                    entry.package_digest
                )));
            }
            let local_archive = PathBuf::from(&entry.archive);
            let resolved_archive = if local_archive.is_absolute() {
                local_archive
            } else {
                index_path
                    .parent()
                    .map(|parent| parent.join(&local_archive))
                    .unwrap_or(local_archive)
            };
            if resolved_archive.exists() {
                verify_optional_archive_digest(&resolved_archive, requested_digest)?;
                return self
                    .plugin_control_import(json!({
                        "path": resolved_archive.to_string_lossy(),
                        "developerLink": false,
                        "conflictDecision": conflict_decision,
                        "origin": origin_url,
                        "gitRef": entry.version,
                        "locked": true,
                    }))
                    .await;
            }
            if entry.archive.starts_with("http://") || entry.archive.starts_with("https://") {
                let archive = download_surface_marketplace_archive(&entry.archive).await?;
                let result = match verify_optional_archive_digest(&archive, requested_digest) {
                    Ok(()) => {
                        self.plugin_control_import(json!({
                            "path": archive.to_string_lossy(),
                            "developerLink": false,
                            "conflictDecision": conflict_decision,
                            "origin": origin_url,
                            "gitRef": entry.version,
                            "locked": true,
                        }))
                        .await
                    }
                    Err(error) => Err(error),
                };
                let _ = std::fs::remove_file(&archive);
                return result;
            }
        }

        let mut last_error = ApplicationError::not_found(format!("{publisher}/{short_name}"));
        let mut import_error: Option<ApplicationError> = None;
        let github_origin = plugins::official_github_repository_url(publisher, short_name);
        let monorepo_root = plugins::monorepo_official_plugin_root(short_name)
            .or_else(|| plugins::monorepo_official_plugin_root(&qualified_id));

        // 2. Monorepo official plugin checkout when available and matching requested version
        if let Some(monorepo_root) = monorepo_root.as_deref()
            && requested_version.is_none()
            && requested_digest.is_none()
        {
            match self
                .plugin_control_import(json!({
                    "path": monorepo_root.to_string_lossy(),
                    "developerLink": false,
                    "conflictDecision": conflict_decision,
                    "origin": origin_url,
                    "gitRef": "2.0.0",
                    "locked": true,
                }))
                .await
            {
                Ok(result) => return Ok(result),
                Err(error) => import_error = Some(error),
            }
        }

        // 3. Official GitHub archive mirrors
        for url in plugins::official_github_archive_urls(publisher, short_name) {
            match download_surface_marketplace_archive(&url).await {
                Ok(archive) => {
                    let result = match verify_optional_archive_digest(&archive, requested_digest) {
                        Ok(()) => {
                            self.plugin_control_import(json!({
                                "path": archive.to_string_lossy(),
                                "developerLink": false,
                                "conflictDecision": conflict_decision,
                                "origin": github_origin.as_deref().unwrap_or(&origin_url),
                                "gitRef": requested_version.unwrap_or("main"),
                                "locked": true,
                            }))
                            .await
                        }
                        Err(error) => Err(error),
                    };
                    let _ = std::fs::remove_file(&archive);
                    match result {
                        Ok(result) => return Ok(result),
                        Err(error) => {
                            let is_legacy_api_error =
                                crate::domains::is_legacy_plugin_api_error(&error);
                            if import_error.is_none() {
                                import_error = Some(error);
                            }
                            if !is_legacy_api_error {
                                break;
                            }
                        }
                    }
                }
                Err(error) => {
                    if import_error.is_none() {
                        last_error = error;
                    }
                }
            }
        }

        // 4. Remote marketplace artifact registry
        if let Ok(listing) = plugins::fetch_artifact(publisher, short_name, requested_version).await
            && let Some(url) = listing.download_url.clone()
            && !url.starts_with("builtin://")
            && !url.starts_with("offline://")
        {
            match download_surface_marketplace_archive(&url).await {
                Ok(archive) => {
                    let result = match verify_optional_archive_digest(&archive, requested_digest) {
                        Ok(()) => {
                            self.plugin_control_import(json!({
                                "path": archive.to_string_lossy(),
                                "developerLink": false,
                                "conflictDecision": conflict_decision,
                                "origin": origin_url,
                                "gitRef": listing.tag,
                                "locked": true,
                                "showTree": listing.show_tree,
                            }))
                            .await
                        }
                        Err(error) => Err(error),
                    };
                    let _ = std::fs::remove_file(&archive);
                    match result {
                        Ok(result) => return Ok(result),
                        Err(error) => {
                            if import_error.is_none() {
                                import_error = Some(error);
                            }
                        }
                    }
                }
                Err(error) => {
                    if import_error.is_none() {
                        last_error = error;
                    }
                }
            }
        }

        Err(import_error.unwrap_or(last_error))
    }

    pub(super) async fn plugin_preview_import(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: PluginPathArgs = parse(args)?;
        let source = PathBuf::from(&args.path);
        if !source.exists() {
            return Err(ApplicationError::not_found(format!(
                "plugin path {}",
                args.path
            )));
        }
        let source_kind = if args.developer_link.unwrap_or(false) {
            plugins::PluginSourceKind::DeveloperLink
        } else {
            plugins::PluginSourceKind::Snapshot
        };
        let package = plugins::PluginPackage::inspect(&source, source_kind)
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        let conflict = self
            .plugin_control_plane
            .preview_import(&package)
            .await
            .map_err(|error| ApplicationError::internal(error.to_string()))?;
        serialize(json!({
            "plugin": {
                "id": package.id.as_str(),
                "sourcePath": args.path,
            },
            "conflict": conflict.map(|item| json!({
                "pluginId": item.plugin_id,
                "installedSource": item.installed_source,
                "incomingSource": item.incoming_source,
            })),
        }))
    }

    pub(super) async fn plugin_rollback(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: PluginRollbackArgs = parse(args)?;
        let node = self
            .worker_runtime
            .resolve()
            .await
            .map_err(internal_error)?;
        let plugin = self
            .plugin_control_plane
            .rollback_and_activate(
                &node,
                &args.plugin_id,
                &args.permission_ids,
                self.capability_broker.clone(),
            )
            .await
            .map_err(|error| ApplicationError::internal(format!("{}: {error}", error.code())))?;
        Ok(crate::domains::plugin_control_item(&plugin))
    }

    pub(super) async fn plugin_contributions(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: PluginContributionsArgs = parse(args)?;
        if let Some(plugin) = self
            .plugin_control_plane
            .plugin(&args.plugin_id)
            .await
            .map_err(|error| ApplicationError::internal(error.to_string()))?
        {
            return serialize(json!({
                "skills": plugin.skills,
                "mcp": plugin.mcp,
            }));
        }
        self.native_plugin_contributions(&args.plugin_id)
            .await?
            .ok_or_else(|| ApplicationError::not_found(args.plugin_id))
    }
}

pub(super) fn catalog_listing_to_marketplace_listing(
    listing: plugins::CatalogListing,
) -> plugins::MarketplaceListing {
    let plugin_id = plugins::canonical_listing_id(&listing);
    let archive = listing
        .download_url
        .unwrap_or_else(|| plugins::marketplace_listing_url(&listing.owner, &listing.plugin_name));
    plugins::MarketplaceListing {
        publisher: listing.owner,
        plugin_id,
        version: listing.version,
        summary: listing.summary,
        package_digest: listing.package_digest.unwrap_or_default(),
        archive,
        icon: listing.icon,
    }
}

fn verify_optional_archive_digest(
    archive_path: &Path,
    requested_digest: Option<&str>,
) -> Result<(), ApplicationError> {
    let Some(expected) = requested_digest else {
        return Ok(());
    };
    let actual = plugins::archive_digest(archive_path)
        .map_err(|error| ApplicationError::internal(error.to_string()))?;
    if actual != expected {
        return Err(ApplicationError::conflict(format!(
            "downloaded plugin archive digest {actual} does not match requested digest {expected}"
        )));
    }
    Ok(())
}

async fn download_surface_marketplace_archive(url: &str) -> Result<PathBuf, ApplicationError> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .user_agent("Dimo")
        .build()
        .map_err(internal_error)?;
    let response = client.get(url).send().await.map_err(internal_error)?;
    if !response.status().is_success() {
        return Err(ApplicationError::not_found(url.to_owned()));
    }
    let bytes = response.bytes().await.map_err(internal_error)?;
    let suffix = plugins::marketplace_archive_suffix(url);
    let temp_dir = utils::path::get_dimo_temp_dir();
    tokio::fs::create_dir_all(&temp_dir)
        .await
        .map_err(internal_error)?;
    let path = temp_dir.join(format!("market-{}.{suffix}", Uuid::new_v4()));
    tokio::fs::write(&path, bytes)
        .await
        .map_err(internal_error)?;
    Ok(path)
}
