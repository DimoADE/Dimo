use std::{fs, path::Path};

use serde_json::{Map, Value};

use super::{
    manifest_parse::{
        agent_contribution, canonical_contribution, parse_canonical_invocations, parse_entrypoints,
        parse_invocations, parse_or_discover_skills, parse_permissions, parse_runtimes,
        required_string,
    },
    model::{
        CapabilityRequest, InvocationKind, PackageFormat, PluginContentIndex, PluginPackage,
        PluginSource, PluginSourceKind, legacy_api_version, legacy_manifest_version,
    },
    normalize::normalize_product_manifest,
    product_contract::read_product_contract,
    ui_contributions::parse_app_contributions,
    v4_contract::{V4Contract, validate_v4_contract},
};
use crate::{
    PluginError, PluginId,
    digest::{
        activate_staged_snapshot, copy_snapshot_directory, find_existing_snapshot_config,
        prune_stale_snapshot_dirs, remove_snapshot_path, validate_storage_segment,
    },
};

impl PluginPackage {
    /// Prepare an update without replacing any installed or rollback files.
    pub fn materialize_candidate(
        source: &Path,
        storage_root: &Path,
        previous: &PluginPackage,
    ) -> Result<Self, PluginError> {
        fs::create_dir_all(storage_root).map_err(|e| PluginError::io("create candidates", e))?;
        let candidate_root = tempfile::tempdir_in(storage_root)
            .map_err(|e| PluginError::io("create candidate", e))?;
        let mut package = Self::materialize(source, candidate_root.path(), previous.source.kind)?;
        if package.id != previous.id || package.publisher != previous.publisher {
            return Err(PluginError::conflict(previous.id.as_str()));
        }
        // Read the live config, since the stored package model may predate user edits.
        let config = previous.read_config()?;
        package.write_config(config)?;
        package.config = package.read_config()?;
        let _ = candidate_root.keep();
        Ok(package)
    }

    pub fn materialize(
        source: &Path,
        storage_root: &Path,
        source_kind: PluginSourceKind,
    ) -> Result<Self, PluginError> {
        if !matches!(
            source_kind,
            PluginSourceKind::Snapshot | PluginSourceKind::Marketplace
        ) {
            return Self::inspect(source, source_kind);
        }
        let opened = crate::archive::open_plugin_source(source)?;
        let incoming = Self::inspect_tree(opened.root(), source_kind)?;
        validate_storage_segment(incoming.id.as_str())?;
        fs::create_dir_all(storage_root)
            .map_err(|error| PluginError::io("create plugin snapshot directory", error))?;
        let storage_root = storage_root
            .canonicalize()
            .map_err(|error| PluginError::io("resolve plugin snapshot directory", error))?;
        let target = storage_root.join(incoming.id.as_str());
        if opened.root().canonicalize().ok().as_ref() == Some(&target) {
            return Self::inspect_tree(&target, source_kind);
        }
        prune_stale_snapshot_dirs(&storage_root, incoming.id.as_str());
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let suffix = &suffix[..8];
        let staging = storage_root.join(format!(".{}.incoming.{suffix}", incoming.id.as_str()));
        if let Err(error) = copy_snapshot_directory(opened.root(), &staging) {
            let _ = remove_snapshot_path(&staging);
            return Err(error);
        }
        if let Some(installed_config) =
            find_existing_snapshot_config(&storage_root, &target, incoming.id.as_str())
        {
            let preserve = (|| -> Result<(), PluginError> {
                let previous = fs::read_to_string(&installed_config)
                    .map_err(|error| PluginError::io("read installed Plugin config", error))?;
                let previous: Value = serde_json::from_str(&previous).map_err(|error| {
                    PluginError::invalid_manifest(format!(
                        "installed config.json is invalid: {error}"
                    ))
                })?;
                let preserved = incoming.adopt_installed_config(&previous)?;
                fs::write(
                    staging.join("config.json"),
                    format!(
                        "{}\n",
                        serde_json::to_string_pretty(&preserved)
                            .map_err(|error| PluginError::invalid_manifest(error.to_string()))?
                    ),
                )
                .map_err(|error| PluginError::io("preserve installed Plugin config", error))
            })();
            if let Err(error) = preserve {
                let _ = remove_snapshot_path(&staging);
                return Err(error);
            }
        }
        // Validate the complete staged tree before replacing a prior snapshot.
        if let Err(error) = Self::inspect_tree(&staging, source_kind) {
            let _ = remove_snapshot_path(&staging);
            return Err(error);
        }
        let activated = activate_staged_snapshot(
            &storage_root,
            incoming.id.as_str(),
            &staging,
            &target,
            suffix,
        )?;
        Self::inspect_tree(&activated, source_kind)
    }

    pub fn inspect(root: &Path, source_kind: PluginSourceKind) -> Result<Self, PluginError> {
        let opened = crate::archive::open_plugin_source(root)?;
        let mut package = Self::inspect_tree(opened.root(), source_kind)?;
        if root.is_file() {
            package.source.path = root.canonicalize().map_err(|error| {
                PluginError::io(
                    &format!("resolve plugin source `{}`", root.display()),
                    error,
                )
            })?;
        }
        Ok(package)
    }

    fn inspect_tree(root: &Path, source_kind: PluginSourceKind) -> Result<Self, PluginError> {
        let source_path = root.canonicalize().map_err(|error| {
            PluginError::io(
                &format!("resolve plugin source `{}`", root.display()),
                error,
            )
        })?;
        let dimo_path = {
            let flat = root.join("plugin.json");
            match crate::manifest::existing_manifest_path(root) {
                Some(nested) => nested,
                None if flat.is_file() => flat,
                None => {
                    return Err(PluginError::invalid_manifest(format!(
                        "missing `{}`",
                        crate::manifest::manifest_path(root).display()
                    )));
                }
            }
        };

        let manifest_text = fs::read_to_string(&dimo_path)
            .map_err(|error| PluginError::io("read portable plugin manifest", error))?;
        let mut manifest: Value = serde_json::from_str(&manifest_text)
            .map_err(|error| PluginError::invalid_manifest(error.to_string()))?;
        normalize_product_manifest(root, &mut manifest)?;
        let object = manifest.as_object().ok_or_else(|| {
            PluginError::invalid_manifest("portable plugin manifest must be a JSON object")
        })?;
        let id = required_string(object, "id")?;
        let name = required_string(object, "name")?;
        let version = required_string(object, "version")?;
        if let Some(themes) = object.get("themes") {
            let issues = crate::theme::validate_theme_contributions(themes);
            if !issues.is_empty() {
                return Err(PluginError::invalid_manifest(
                    crate::theme::theme_issues_message(&issues),
                ));
            }
        }
        let api_version = object
            .get("apiVersion")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(legacy_api_version);
        if matches!(source_kind, PluginSourceKind::Marketplace) && api_version != "2.0" {
            return Err(PluginError::invalid_manifest(format!(
                "unsupported plugin apiVersion `{api_version}`; Dimo v2 plugin architecture requires apiVersion \"2.0\""
            )));
        }
        let manifest_version = object
            .get("manifestVersion")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or_else(|| {
                if api_version == "2.0" {
                    4
                } else {
                    legacy_manifest_version()
                }
            });
        let publisher = object
            .get("publisher")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| (api_version == "2.0").then(|| "local".to_owned()));
        let readme_path = "README.md".to_owned();
        let uses_product_contract = object
            .get("_productContract")
            .and_then(Value::as_bool)
            .unwrap_or(api_version == "2.0");
        let (summary, content_index, config, config_schema) = if uses_product_contract {
            read_product_contract(root, object, &readme_path)?
        } else {
            (
                object
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                PluginContentIndex::default(),
                Value::Object(Map::new()),
                None,
            )
        };
        let minimum_host_version = object
            .get("minimumHostVersion")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let description = if uses_product_contract {
            Some(summary.clone())
        } else {
            object
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_owned)
        };

        let mut formats = vec![PackageFormat::Dimo];
        if root.join(".codex-plugin/plugin.json").is_file() {
            formats.push(PackageFormat::Codex);
        }
        if root.join(".claude-plugin/plugin.json").is_file() {
            formats.push(PackageFormat::ClaudeCode);
        }

        let mut warnings = Vec::new();
        let skills = parse_or_discover_skills(root, object, &mut warnings)?;
        let runtimes = parse_runtimes(object, &mut warnings);
        let mut invocations = parse_canonical_invocations(object, &mut warnings);
        if invocations.is_empty() {
            invocations = parse_invocations(
                agent_contribution(object, "actions"),
                InvocationKind::Action,
                &mut warnings,
            );
            invocations.extend(parse_invocations(
                agent_contribution(object, "commands"),
                InvocationKind::Command,
                &mut warnings,
            ));
        }
        let entrypoints = parse_entrypoints(root, object, &mut warnings);
        let mut permissions = parse_permissions(object, &mut warnings);
        let mut app = parse_app_contributions(root, object, &mut warnings);
        let mcp = canonical_contribution(object, "agent.mcp")
            .or_else(|| agent_contribution(object, "mcp"))
            .cloned()
            .unwrap_or(Value::Null);
        app.cli_commands = crate::cli_extensions::parse_cli_command_contributions(
            root,
            object,
            &entrypoints,
            &mcp,
        )?;
        if manifest_version >= 4 {
            validate_v4_contract(V4Contract {
                object,
                api_version: &api_version,
                publisher: publisher.as_deref(),
                entrypoints: &entrypoints,
                app: &app,
                permissions: &permissions,
                runtimes: &runtimes,
                warnings: &warnings,
            })?;
        }
        let grants_file = root.join(".grants");
        if grants_file.is_file() {
            let grants_text = fs::read_to_string(&grants_file)
                .map_err(|error| PluginError::io("read plugin .grants file", error))?;
            let parsed_grants =
                crate::PermissionManifest::parse_grants_str(&grants_text).map_err(|error| {
                    PluginError::invalid_manifest(format!("invalid .grants: {error}"))
                })?;
            for grant in parsed_grants.to_capability_grants() {
                if !permissions.iter().any(|p| p.capability == grant.capability) {
                    permissions.push(CapabilityRequest {
                        id: grant.capability.replace('.', "-"),
                        capability: grant.capability,
                        scope: grant.scope,
                        reason: String::new(),
                        optional: false,
                        trust_tier: grant.trust_tier,
                    });
                }
            }
        }
        let has_mcp = mcp.as_object().is_some_and(|mcp| !mcp.is_empty());
        let has_v2_app_entry = api_version == "2.0"
            && (entrypoints.app.is_some()
                || entrypoints.app_styles.is_some()
                || object.get("themes").is_some()
                || object.get("settingsSchema").is_some()
                || object.get("slashCommands").is_some()
                || object.get("commands").is_some()
                || object.get("toolbarItems").is_some()
                || object.get("statusItems").is_some()
                || object.get("composerActions").is_some()
                || object
                    .get("config")
                    .and_then(Value::as_object)
                    .and_then(|cfg| cfg.get("schema"))
                    .is_some());
        if skills.is_empty()
            && runtimes.is_empty()
            && invocations.is_empty()
            && app.is_empty()
            && !has_mcp
            && !has_v2_app_entry
        {
            return Err(PluginError::contribution_required(&id));
        }
        let known = [
            "$schema",
            "manifestVersion",
            "apiVersion",
            "id",
            "publisher",
            "name",
            "version",
            "minimumHostVersion",
            "description",
            "readme",
            "content",
            "config",
            "settingsSchema",
            "themes",
            "main",
            "styles",
            "slashCommands",
            "commands",
            "toolbarItems",
            "statusItems",
            "composerActions",
            "_productContract",
            "author",
            "icon",
            "entrypoints",
            "permissions",
            "contributes",
            "skills",
            "runtimes",
            "mcp",
            "actions",
            "interface",
        ];
        let extensions = object
            .iter()
            .filter(|(key, _)| !known.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();

        Ok(Self {
            manifest_version,
            api_version,
            id: PluginId::from_string(id),
            publisher,
            name,
            version,
            summary,
            readme_path,
            content_index,
            config,
            config_schema,
            minimum_host_version,
            description,
            entrypoints,
            package_class: object
                .get("packageClass")
                .and_then(Value::as_str)
                .unwrap_or("full-trust")
                .to_owned(),
            permissions,
            app,
            mcp,
            source: PluginSource::new(source_kind, source_path),
            execution_root: None,
            formats,
            skills,
            runtimes,
            invocations,
            warnings,
            extensions,
            manifest,
        })
    }
}
