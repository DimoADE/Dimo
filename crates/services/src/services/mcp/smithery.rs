//! Smithery (`api.smithery.ai`) marketplace client, wire schemas,
//! config schema parsing, and install spec resolution.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{
    catalog,
    error::{McpError, bad, internal, not_found},
    marketplace::{marketplace_http_client, parse_json_response, send_request},
    spec::canonicalize_spec,
    types::{
        MARKETPLACE_SMITHERY, McpMarketplaceInstallOption, McpMarketplaceInstallParameter,
        McpMarketplaceItem, append_query_param, key_looks_secret, normalize_mcp_type,
        select_install_option, value_as_text,
    },
};

#[derive(Debug, Deserialize)]
pub(super) struct SmitheryServerListResponse {
    #[serde(default)]
    servers: Vec<SmitheryServerSummary>,
}

#[derive(Debug, Deserialize)]
pub(super) struct SmitheryServerSummary {
    #[serde(rename = "qualifiedName")]
    pub(super) qualified_name: String,
    #[serde(rename = "displayName")]
    pub(super) display_name: String,
    #[serde(default)]
    pub(super) description: Option<String>,
    #[serde(default)]
    pub(super) homepage: Option<String>,
    #[serde(default, rename = "iconUrl")]
    pub(super) icon_url: Option<String>,
    #[serde(default)]
    pub(super) namespace: Option<String>,
    #[serde(default)]
    pub(super) owner: Option<String>,
    #[serde(default)]
    pub(super) remote: bool,
    #[serde(default)]
    pub(super) verified: bool,
    #[serde(default, rename = "useCount")]
    pub(super) use_count: Option<u64>,
    #[serde(default)]
    pub(super) score: Option<f64>,
    #[serde(default, rename = "isDeployed")]
    pub(super) is_deployed: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(super) struct SmitheryServerDetail {
    #[serde(rename = "qualifiedName")]
    pub(super) qualified_name: String,
    #[serde(rename = "displayName")]
    pub(super) display_name: String,
    #[serde(default)]
    pub(super) description: Option<String>,
    #[serde(default)]
    pub(super) homepage: Option<String>,
    #[serde(default, rename = "iconUrl")]
    pub(super) icon_url: Option<String>,
    #[serde(default)]
    pub(super) namespace: Option<String>,
    #[serde(default)]
    pub(super) owner: Option<String>,
    #[serde(default, rename = "deploymentUrl")]
    pub(super) deployment_url: Option<String>,
    #[serde(default)]
    pub(super) remote: bool,
    #[serde(default)]
    pub(super) verified: bool,
    #[serde(default, rename = "useCount")]
    pub(super) use_count: Option<u64>,
    #[serde(default)]
    pub(super) score: Option<f64>,
    #[serde(default, rename = "isDeployed")]
    pub(super) is_deployed: Option<bool>,
    #[serde(default)]
    connections: Vec<SmitheryConnection>,
}

#[derive(Debug, Deserialize)]
pub(super) struct SmitheryConnection {
    #[serde(default)]
    r#type: String,
    #[serde(default, rename = "deploymentUrl")]
    deployment_url: Option<String>,
    #[serde(default, rename = "configSchema")]
    config_schema: Option<Value>,
}

pub(super) async fn search_smithery(
    query: &str,
    limit: u32,
) -> Result<Vec<McpMarketplaceItem>, McpError> {
    let client = marketplace_http_client()?;
    let trimmed = query.trim();
    let response = send_request(
        "failed to query smithery marketplace",
        client
            .get("https://api.smithery.ai/servers")
            .query(&[("limit", limit.to_string()), ("q", trimmed.to_string())]),
    )
    .await?;

    if !response.status().is_success() {
        return Err(internal(format!(
            "smithery marketplace request failed: HTTP {}",
            response.status()
        )));
    }

    let payload = parse_json_response::<SmitheryServerListResponse>(
        response,
        "failed to parse smithery response",
    )
    .await?;

    Ok(payload
        .servers
        .into_iter()
        .map(|item| {
            let description = item
                .description
                .unwrap_or_else(|| "No description".to_string());
            let category = Some(catalog::normalize_connector_category(
                None,
                &item.display_name,
                &description,
            ));
            McpMarketplaceItem {
                provider_id: MARKETPLACE_SMITHERY.to_string(),
                server_id: item.qualified_name,
                name: item.display_name,
                description,
                homepage: clean_opt(item.homepage),
                remote: item.remote,
                verified: item.verified,
                icon_url: clean_opt(item.icon_url),
                latest_version: None,
                protocols: if item.remote {
                    vec!["http".to_string()]
                } else {
                    Vec::new()
                },
                owner: clean_opt(item.owner),
                namespace: clean_opt(item.namespace),
                downloads: item.use_count,
                score: item.score,
                is_deployed: item.is_deployed,
                category,
                kind: Some("mcp".to_string()),
                status: None,
                default_spec: None,
            }
        })
        .collect())
}

pub(super) async fn fetch_smithery_server_summary(
    server_id: &str,
) -> Option<SmitheryServerSummary> {
    // A missing summary (no match / non-2xx) is a legitimate `None`; network and
    // parse failures are not — log those so a silently-empty marketplace detail
    // is diagnosable instead of indistinguishable from "no summary".
    let client = match marketplace_http_client() {
        Ok(client) => client,
        Err(e) => {
            tracing::warn!(error = ?e, "smithery summary: failed to build HTTP client");
            return None;
        }
    };
    let response = match send_request(
        "failed to fetch smithery server summary",
        client
            .get("https://api.smithery.ai/servers")
            .query(&[("limit", "30"), ("q", server_id)]),
    )
    .await
    {
        Ok(response) => response,
        Err(e) => {
            tracing::warn!(server_id, error = ?e, "smithery summary: request failed");
            return None;
        }
    };
    if !response.status().is_success() {
        return None;
    }
    let payload = match parse_json_response::<SmitheryServerListResponse>(response, "summary").await
    {
        Ok(payload) => payload,
        Err(e) => {
            tracing::warn!(server_id, error = ?e, "smithery summary: failed to parse response");
            return None;
        }
    };
    payload
        .servers
        .into_iter()
        .find(|item| item.qualified_name == server_id)
}

pub(super) async fn fetch_smithery_server_detail(
    server_id: &str,
) -> Result<SmitheryServerDetail, McpError> {
    let url = format!("https://api.smithery.ai/servers/{server_id}");
    let client = marketplace_http_client()?;
    let response = send_request("failed to fetch smithery server detail", client.get(url)).await?;
    if !response.status().is_success() {
        return Err(internal(format!(
            "smithery server detail request failed: HTTP {}",
            response.status()
        )));
    }
    parse_json_response::<SmitheryServerDetail>(response, "failed to parse smithery server detail")
        .await
}

pub(super) fn clean_opt(value: Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(super) fn smithery_option_id(index: usize, protocol: &str) -> String {
    format!("smithery:connection:{index}:{protocol}")
}

pub(super) fn parse_smithery_option_id(option_id: &str) -> Option<usize> {
    let mut parts = option_id.split(':');
    let provider = parts.next()?;
    let source = parts.next()?;
    let idx = parts.next()?.parse::<usize>().ok()?;
    if provider != "smithery" || source != "connection" {
        return None;
    }
    Some(idx)
}

pub(super) fn smithery_connection_protocol(connection: &SmitheryConnection) -> String {
    match normalize_mcp_type(&connection.r#type) {
        Some("sse") => "sse".to_string(),
        _ => "http".to_string(),
    }
}

pub(super) fn smithery_connection_url(
    connection: &SmitheryConnection,
    fallback: Option<&str>,
) -> Option<String> {
    clean_opt(connection.deployment_url.clone()).or_else(|| clean_opt(fallback.map(str::to_string)))
}

pub(super) fn smithery_property_kind(prop: &Map<String, Value>) -> String {
    if let Some(raw) = prop.get("type") {
        if let Some(typ) = raw.as_str() {
            return match typ.trim() {
                "boolean" => "boolean".to_string(),
                "number" => "number".to_string(),
                "integer" => "integer".to_string(),
                "object" | "array" => "json".to_string(),
                _ => "string".to_string(),
            };
        }
        if let Some(types) = raw.as_array() {
            for item in types {
                let Some(typ) = item.as_str() else { continue };
                if typ == "null" {
                    continue;
                }
                return match typ {
                    "boolean" => "boolean".to_string(),
                    "number" => "number".to_string(),
                    "integer" => "integer".to_string(),
                    "object" | "array" => "json".to_string(),
                    _ => "string".to_string(),
                };
            }
        }
    }
    "string".to_string()
}

pub(super) fn smithery_field_location(prop: &Map<String, Value>, secret: bool) -> String {
    let explicit = prop
        .get("x-from")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if explicit.eq_ignore_ascii_case("header") {
        return "header".to_string();
    }
    if explicit.eq_ignore_ascii_case("query") {
        return "query".to_string();
    }
    if secret {
        return "header".to_string();
    }
    "query".to_string()
}

pub(super) struct SmitheryConfigField {
    key: String,
    description: Option<String>,
    required: bool,
    secret: bool,
    kind: String,
    default_value: Option<Value>,
    enum_values: Vec<String>,
    location: String,
}

pub(super) fn parse_smithery_config_fields(schema: Option<&Value>) -> Vec<SmitheryConfigField> {
    let Some(root) = schema.and_then(Value::as_object) else {
        return Vec::new();
    };
    let required = root
        .get("required")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    let Some(properties) = root.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };

    let mut fields = Vec::new();
    for (key, raw_prop) in properties {
        let Some(prop) = raw_prop.as_object() else {
            continue;
        };
        let kind = smithery_property_kind(prop);
        let secret = prop
            .get("writeOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || key_looks_secret(key);
        let location = smithery_field_location(prop, secret);
        let enum_values = prop
            .get("enum")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        fields.push(SmitheryConfigField {
            key: key.to_string(),
            description: clean_opt(
                prop.get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            ),
            required: required.contains(key),
            secret,
            kind,
            default_value: prop.get("default").cloned(),
            enum_values,
            location,
        });
    }

    fields
}

pub(super) fn smithery_parameter_fields(
    connection: &SmitheryConnection,
) -> Vec<McpMarketplaceInstallParameter> {
    parse_smithery_config_fields(connection.config_schema.as_ref())
        .into_iter()
        .map(|field| McpMarketplaceInstallParameter {
            key: field.key.clone(),
            label: field.key,
            description: field.description,
            required: field.required,
            secret: field.secret,
            kind: field.kind,
            default_value: field.default_value,
            placeholder: None,
            enum_values: field.enum_values,
            location: Some(field.location),
        })
        .collect()
}

pub(super) fn smithery_query_value_to_text(value: &Value) -> Option<String> {
    match value {
        Value::Array(_) | Value::Object(_) => serde_json::to_string(value).ok(),
        _ => value_as_text(value),
    }
}

pub(super) fn resolve_smithery_connection_spec_with_values(
    connection: &SmitheryConnection,
    fallback_url: Option<&str>,
    values: &Map<String, Value>,
    enforce_required: bool,
) -> Result<Value, McpError> {
    let protocol = smithery_connection_protocol(connection);
    let url = smithery_connection_url(connection, fallback_url)
        .ok_or_else(|| bad("smithery connection missing deployment URL"))?;

    let config_fields = parse_smithery_config_fields(connection.config_schema.as_ref());
    let mut next_url = url;
    let mut headers = Map::new();

    for field in config_fields {
        let value = values
            .get(&field.key)
            .cloned()
            .or_else(|| field.default_value.clone());

        let Some(value) = value else {
            if enforce_required && field.required {
                return Err(bad(format!(
                    "missing required configuration '{}'",
                    field.key
                )));
            }
            continue;
        };

        if field.location == "header" {
            if let Some(text) = value_as_text(&value) {
                headers.insert(field.key, Value::String(text));
            } else if enforce_required && field.required {
                return Err(bad(format!("invalid configuration value '{}'", field.key)));
            }
            continue;
        }

        if let Some(text) = smithery_query_value_to_text(&value) {
            next_url = append_query_param(&next_url, &field.key, &text);
        } else if enforce_required && field.required {
            return Err(bad(format!("invalid configuration value '{}'", field.key)));
        }
    }

    let mut spec = Map::new();
    spec.insert("type".to_string(), Value::String(protocol));
    spec.insert("url".to_string(), Value::String(next_url));
    if !headers.is_empty() {
        spec.insert("headers".to_string(), Value::Object(headers));
    }
    canonicalize_spec(&Value::Object(spec), "smithery install")
}

pub(super) fn build_smithery_install_options(
    server: &SmitheryServerDetail,
) -> Result<Vec<McpMarketplaceInstallOption>, McpError> {
    let mut options = Vec::new();
    for (index, connection) in server.connections.iter().enumerate() {
        let protocol = smithery_connection_protocol(connection);
        if let Ok(spec) = resolve_smithery_connection_spec_with_values(
            connection,
            server.deployment_url.as_deref(),
            &Map::new(),
            false,
        ) {
            options.push(McpMarketplaceInstallOption {
                id: smithery_option_id(index, &protocol),
                protocol: protocol.clone(),
                label: format!("{protocol} (connection {})", index + 1),
                description: clean_opt(connection.deployment_url.clone()),
                spec,
                parameters: smithery_parameter_fields(connection),
            });
        }
    }

    if options.is_empty()
        && let Some(fallback) = clean_opt(server.deployment_url.clone())
    {
        let spec = canonicalize_spec(
            &json!({ "type": "http", "url": fallback }),
            "smithery fallback",
        )?;
        options.push(McpMarketplaceInstallOption {
            id: "smithery:fallback:http".to_string(),
            protocol: "http".to_string(),
            label: "http".to_string(),
            description: Some(fallback),
            spec,
            parameters: Vec::new(),
        });
    }

    if options.is_empty() {
        return Err(not_found(format!(
            "smithery server '{}' does not provide installable connection info",
            server.qualified_name
        )));
    }

    Ok(options)
}

pub(super) fn resolve_smithery_install_spec(
    server: &SmitheryServerDetail,
    option_id: &Option<String>,
    values: &Map<String, Value>,
) -> Result<Value, McpError> {
    let options = build_smithery_install_options(server)?;
    let selected = select_install_option(&options, option_id)
        .ok_or_else(|| not_found("no smithery install option available"))?;

    if let Some(index) = parse_smithery_option_id(&selected.id) {
        let connection = server.connections.get(index).ok_or_else(|| {
            not_found(format!(
                "selected smithery connection is out of range: {index}"
            ))
        })?;
        return resolve_smithery_connection_spec_with_values(
            connection,
            server.deployment_url.as_deref(),
            values,
            true,
        );
    }

    canonicalize_spec(&selected.spec, "smithery selected option")
}
