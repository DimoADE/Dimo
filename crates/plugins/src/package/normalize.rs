use std::{fs, path::Path};

use serde_json::{Map, Value};

use super::{
    INTEGRATION_KIND_CLI_COMMAND, INTEGRATION_KIND_CONTENT_MCP, INTEGRATION_KIND_CONTENT_SKILL,
    INTEGRATION_KIND_FILE_OPENER, INTEGRATION_KIND_WORKFLOW_BINDING,
    manifest_parse::required_string, product_contract::checked_package_path,
};
use crate::PluginError;

pub(super) fn normalize_product_manifest(
    root: &Path,
    manifest: &mut Value,
) -> Result<(), PluginError> {
    let object = manifest.as_object_mut().ok_or_else(|| {
        PluginError::invalid_manifest("portable plugin manifest must be a JSON object")
    })?;
    let api_ver = object
        .get("apiVersion")
        .and_then(Value::as_str)
        .unwrap_or("1.0")
        .to_owned();
    if api_ver == "2.0" {
        let main_entry = object
            .get("main")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                ["index.js", "index.mjs", "dist/index.js"]
                    .into_iter()
                    .find(|candidate| root.join(candidate).is_file())
                    .map(str::to_owned)
            });
        let styles_entry = object
            .get("styles")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                root.join("style.css")
                    .is_file()
                    .then(|| "style.css".to_owned())
            });
        if (main_entry.is_some() || styles_entry.is_some())
            && object
                .get("entrypoints")
                .and_then(Value::as_object)
                .and_then(|ep| ep.get("app"))
                .is_none()
        {
            let entrypoints = object
                .entry("entrypoints".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(ep_obj) = entrypoints.as_object_mut() {
                let mut app_obj = Map::new();
                if let Some(m) = main_entry {
                    app_obj.insert("entry".to_owned(), Value::String(m));
                }
                if let Some(s) = styles_entry {
                    app_obj.insert("styles".to_owned(), Value::String(s));
                }
                app_obj.insert("protocol".to_owned(), Value::String("2.0".to_owned()));
                ep_obj.insert("app".to_owned(), Value::Object(app_obj));
            }
        }
    }

    // `integrations` stays on the manifest: it is the authored source for the
    // v4-native kinds below, which have no legacy `contributes` equivalent and
    // are parsed into typed contributions by `parse_app_contributions`.
    let integrations_opt = object.get("integrations").cloned();
    if integrations_opt.is_none() && api_ver != "2.0" {
        return Ok(());
    }
    let integrations = match integrations_opt {
        Some(value) => {
            let arr = value
                .as_array()
                .ok_or_else(|| PluginError::invalid_manifest("v4 `integrations` must be an array"))?
                .clone();
            if arr.is_empty() && api_ver != "2.0" {
                return Err(PluginError::invalid_manifest(
                    "v4 product plugins require at least one integration",
                ));
            }
            arr
        }
        None => Vec::new(),
    };

    let mut contributes = Map::new();
    let mut skills = Vec::new();
    let mut invocations = Vec::new();
    let mut file_openers = Vec::new();
    let mut preview_providers = Vec::new();
    let mut surfaces = Vec::new();
    let mut mcp = Map::new();

    for integration in integrations {
        let integration = integration.as_object().ok_or_else(|| {
            PluginError::invalid_manifest("each v4 integration must be an object")
        })?;
        let id = required_string(integration, "id")?;
        let kind = required_string(integration, "kind")?;
        match kind.as_str() {
            INTEGRATION_KIND_CONTENT_SKILL => {
                let resource = required_string(integration, "resource")?;
                let mut value = serde_json::json!({
                    "id": id,
                    "kindVersion": 1,
                    "path": resource,
                });
                if let Some(targets) = integration.get("targets") {
                    value["targets"] = targets.clone();
                }
                if let Some(domain) = integration.get("domain") {
                    // A malformed domain must not degrade to "no domain", which
                    // would project the Skill unconditionally — the exact
                    // outcome the domain gate exists to prevent.
                    let domain = domain
                        .as_str()
                        .map(str::trim)
                        .filter(|domain| !domain.is_empty())
                        .ok_or_else(|| {
                            PluginError::invalid_manifest(
                                "`content.skill` `domain` must be a non-empty string",
                            )
                        })?;
                    value["domain"] = Value::String(domain.to_owned());
                }
                skills.push(value);
            }
            INTEGRATION_KIND_WORKFLOW_BINDING => {
                let resource = required_string(integration, "resource")?;
                let path = checked_package_path(root, &resource)?;
                let mut workflow: Value = serde_json::from_str(
                    &fs::read_to_string(&path)
                        .map_err(|error| PluginError::io("read workflow resource", error))?,
                )
                .map_err(|error| PluginError::invalid_manifest(error.to_string()))?;
                let workflow = workflow.as_object_mut().ok_or_else(|| {
                    PluginError::invalid_manifest("workflow resource must be a JSON object")
                })?;
                workflow.insert("id".to_owned(), Value::String(id));
                workflow.insert("kindVersion".to_owned(), Value::from(1));
                invocations.push(Value::Object(workflow.clone()));
            }
            INTEGRATION_KIND_CONTENT_MCP => {
                let resource = required_string(integration, "resource")?;
                let path = checked_package_path(root, &resource)?;
                let config: Value = serde_json::from_str(
                    &fs::read_to_string(&path)
                        .map_err(|error| PluginError::io("read MCP resource", error))?,
                )
                .map_err(|error| PluginError::invalid_manifest(error.to_string()))?;
                mcp.insert(id, config);
            }
            INTEGRATION_KIND_FILE_OPENER => {
                file_openers.push(integration_contribution(integration, &id))
            }
            "artifact.preview" => {
                preview_providers.push(integration_contribution(integration, &id))
            }
            "app.surface" => {
                let slot = integration
                    .get("slot")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if slot == "conversation.timeline.card" {
                    return Err(PluginError::coded(
                        "app_surface_slot_unsupported",
                        "app.surface slot conversation.timeline.card is not a closed Host surface",
                    ));
                }
                surfaces.push(integration_contribution(integration, &id));
            }
            // v4-native kinds: no legacy `contributes` shape to project into.
            "content.hook"
            | "app.command"
            | "app.toolbar"
            | "app.status"
            | "app.composer.slash"
            | "app.timeline.card"
            | "app.settings.section"
            | "host.service"
            | "provider.model.importSource"
            | "provider.model.catalog"
            | "app.panel"
            | "app.tab"
            | "app.kanban.view"
            | "app.settings.page"
            | "app.composer.action"
            | "app.rail.section"
            | "provider.remote.provisioner"
            | INTEGRATION_KIND_CLI_COMMAND => {}
            other => {
                return Err(PluginError::invalid_manifest(format!(
                    "unknown v4 integration kind `{other}`"
                )));
            }
        }
    }

    if !skills.is_empty() {
        contributes.insert("agent.skills".to_owned(), Value::Array(skills));
    }
    if !invocations.is_empty() {
        contributes.insert("agent.invocations".to_owned(), Value::Array(invocations));
    }
    if !mcp.is_empty() {
        contributes.insert("agent.mcp".to_owned(), Value::Object(mcp));
    }
    if !file_openers.is_empty() {
        contributes.insert("app.fileOpeners".to_owned(), Value::Array(file_openers));
    }
    if !preview_providers.is_empty() {
        contributes.insert(
            "artifact.previewProviders".to_owned(),
            Value::Array(preview_providers),
        );
    }
    if !surfaces.is_empty() {
        contributes.insert("app.surfaces".to_owned(), Value::Array(surfaces));
    }

    if let Some(dependencies) = object.remove("dependencies") {
        let dependencies = dependencies
            .as_array()
            .ok_or_else(|| PluginError::invalid_manifest("v4 `dependencies` must be an array"))?;
        let mut runtimes = Vec::new();
        let mut plugin_deps = Vec::new();
        let api_ver = object
            .get("apiVersion")
            .and_then(Value::as_str)
            .unwrap_or("1.0")
            .to_owned();
        for dependency in dependencies {
            let dependency = dependency.as_object().ok_or_else(|| {
                PluginError::invalid_manifest("each v4 dependency must be an object")
            })?;
            match dependency.get("kind").and_then(Value::as_str) {
                Some("runtime") => {
                    let descriptor = required_string(dependency, "descriptor")?;
                    let path = checked_package_path(root, &descriptor)?;
                    let mut runtime: Value = serde_json::from_str(
                        &fs::read_to_string(&path)
                            .map_err(|error| PluginError::io("read Runtime dependency", error))?,
                    )
                    .map_err(|error| PluginError::invalid_manifest(error.to_string()))?;
                    let runtime = runtime.as_object_mut().ok_or_else(|| {
                        PluginError::invalid_manifest("Runtime descriptor must be a JSON object")
                    })?;
                    runtime.remove("$schema");
                    runtime.insert("kindVersion".to_owned(), Value::from(1));
                    runtimes.push(Value::Object(runtime.clone()));
                }
                Some("plugin") if api_ver == "2.0" => {
                    let dep_id = required_string(dependency, "id")?;
                    let dep_publisher = dependency
                        .get("publisher")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let version_range = dependency
                        .get("versionRange")
                        .and_then(Value::as_str)
                        .unwrap_or("*")
                        .to_owned();
                    let required = dependency
                        .get("required")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    let mut dep_obj = serde_json::json!({
                        "id": dep_id,
                        "versionRange": version_range,
                        "required": required,
                    });
                    if let Some(pub_name) = dep_publisher {
                        dep_obj["publisher"] = Value::String(pub_name);
                    }
                    plugin_deps.push(dep_obj);
                }
                _ => {
                    return Err(PluginError::coded(
                        "dependency_kind_unsupported",
                        "dependencies.kind=plugin is not supported in apiVersion 1.0; use apiVersion 2.0",
                    ));
                }
            }
        }
        if !runtimes.is_empty() {
            contributes.insert("runtimes".to_owned(), Value::Array(runtimes));
        }
        if !plugin_deps.is_empty() {
            object.insert("_pluginDependencies".to_owned(), Value::Array(plugin_deps));
        }
    }

    object.insert("contributes".to_owned(), Value::Object(contributes));
    object.insert("_productContract".to_owned(), Value::Bool(true));
    Ok(())
}

fn integration_contribution(integration: &Map<String, Value>, id: &str) -> Value {
    let mut contribution = integration.clone();
    contribution.remove("kind");
    contribution.remove("resource");
    contribution.insert("id".to_owned(), Value::String(id.to_owned()));
    contribution.insert("kindVersion".to_owned(), Value::from(1));
    Value::Object(contribution)
}
