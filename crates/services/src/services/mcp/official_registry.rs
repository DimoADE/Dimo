//! Official MCP Registry (`registry.modelcontextprotocol.io`) client,
//! wire schemas, parameter extraction, and install spec resolution.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{
    catalog,
    error::{McpError, bad, internal, not_found},
    marketplace::{marketplace_http_client, parse_json_response, send_request},
    spec::canonicalize_spec,
    types::{
        MARKETPLACE_OFFICIAL, McpMarketplaceInstallOption, McpMarketplaceInstallParameter,
        McpMarketplaceItem, append_query_param, contains_unresolved_placeholder,
        encode_query_component, key_looks_secret, normalize_mcp_type, normalize_protocol_value,
        select_install_option, value_as_text,
    },
};

#[derive(Debug, Deserialize)]
pub(super) struct OfficialServerResponse {
    pub(super) server: OfficialServer,
    #[serde(default, rename = "_meta")]
    meta: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OfficialServer {
    name: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "websiteUrl")]
    website_url: Option<String>,
    #[serde(default)]
    repository: Option<OfficialRepository>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    icons: Option<Vec<OfficialIcon>>,
    #[serde(default)]
    remotes: Option<Vec<OfficialTransport>>,
    #[serde(default)]
    packages: Option<Vec<OfficialPackage>>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OfficialRepository {
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OfficialIcon {
    #[serde(default)]
    src: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OfficialTransport {
    #[serde(default)]
    r#type: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default, deserialize_with = "deserialize_official_inputs")]
    headers: Option<Vec<OfficialInput>>,
    #[serde(default, deserialize_with = "deserialize_official_inputs")]
    variables: Option<Vec<OfficialInput>>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OfficialPackage {
    #[serde(default, rename = "registryType")]
    registry_type: String,
    identifier: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default, rename = "runtimeHint")]
    runtime_hint: Option<String>,
    #[serde(default, rename = "runtimeArguments")]
    runtime_arguments: Vec<OfficialArgument>,
    #[serde(default, rename = "packageArguments")]
    package_arguments: Vec<OfficialArgument>,
    #[serde(default, rename = "environmentVariables")]
    environment_variables: Vec<OfficialInput>,
    transport: OfficialTransport,
}

#[derive(Debug, Deserialize)]
pub(super) struct OfficialArgument {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    r#type: Option<String>,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    default: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default, rename = "isRequired")]
    is_required: Option<bool>,
    #[serde(default, rename = "valueHint")]
    value_hint: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct OfficialInput {
    name: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    default: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default, rename = "isRequired")]
    is_required: Option<bool>,
    #[serde(default, rename = "isSecret")]
    is_secret: Option<bool>,
    #[serde(default, rename = "valueHint")]
    value_hint: Option<String>,
}

pub(super) fn deserialize_official_inputs<'de, D>(
    deserializer: D,
) -> Result<Option<Vec<OfficialInput>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let Some(value) = Option::<Value>::deserialize(deserializer)? else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    if let Some(items) = value.as_array() {
        let parsed = items
            .iter()
            .filter_map(|item| serde_json::from_value(item.clone()).ok())
            .collect::<Vec<_>>();
        return Ok((!parsed.is_empty()).then_some(parsed));
    }
    let Some(map) = value.as_object() else {
        return Ok(None);
    };
    let mut parsed = Vec::new();
    for (name, raw) in map {
        if name.trim().is_empty() {
            continue;
        }
        let mut input = OfficialInput {
            name: name.trim().to_string(),
            value: raw.as_str().map(str::to_string),
            default: None,
            description: None,
            format: None,
            is_required: None,
            is_secret: None,
            value_hint: None,
        };
        if let Some(obj) = raw.as_object() {
            input.value = obj.get("value").and_then(Value::as_str).map(str::to_string);
            input.default = obj
                .get("default")
                .and_then(Value::as_str)
                .map(str::to_string);
            input.description = obj
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string);
            input.format = obj
                .get("format")
                .and_then(Value::as_str)
                .map(str::to_string);
            input.is_required = obj.get("isRequired").and_then(Value::as_bool);
            input.is_secret = obj.get("isSecret").and_then(Value::as_bool);
            input.value_hint = obj
                .get("valueHint")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        parsed.push(input);
    }
    Ok((!parsed.is_empty()).then_some(parsed))
}

pub(super) fn official_input_default(item: &OfficialInput) -> Option<String> {
    item.value
        .as_deref()
        .or(item.default.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty() && !contains_unresolved_placeholder(value))
        .map(str::to_string)
}

pub(super) fn official_input_required(item: &OfficialInput) -> bool {
    item.is_required.unwrap_or(false)
        || item
            .value
            .as_deref()
            .is_some_and(contains_unresolved_placeholder)
        || item
            .default
            .as_deref()
            .is_some_and(contains_unresolved_placeholder)
}

pub(super) fn infer_parameter_kind(format: Option<&str>) -> String {
    match format.map(str::trim).unwrap_or("string") {
        "boolean" => "boolean",
        "number" => "number",
        "integer" => "integer",
        "object" | "array" => "json",
        _ => "string",
    }
    .to_string()
}

pub(super) fn official_text_to_value(kind: &str, value: &str) -> Value {
    match kind {
        "boolean" => Value::Bool(value.trim().eq_ignore_ascii_case("true")),
        "integer" => value
            .trim()
            .parse::<i64>()
            .map(|number| Value::Number(number.into()))
            .unwrap_or_else(|_| Value::String(value.trim().to_string())),
        "number" => value
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(value.trim().to_string())),
        _ => Value::String(value.trim().to_string()),
    }
}

pub(super) struct OfficialParameter<'a> {
    key: String,
    label: String,
    description: Option<&'a str>,
    required: bool,
    secret: bool,
    kind: String,
    default: Option<String>,
    placeholder: Option<&'a str>,
    location: &'a str,
}

pub(super) fn official_parameter(
    parameter: OfficialParameter<'_>,
) -> McpMarketplaceInstallParameter {
    let OfficialParameter {
        key,
        label,
        description,
        required,
        secret,
        kind,
        default,
        placeholder,
        location,
    } = parameter;
    McpMarketplaceInstallParameter {
        key,
        label,
        description: description
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        required,
        secret,
        default_value: default
            .as_deref()
            .map(|value| official_text_to_value(&kind, value)),
        placeholder: placeholder
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        kind,
        enum_values: Vec::new(),
        location: Some(location.to_string()),
    }
}

pub(super) fn official_remote_parameter_fields(
    transport: &OfficialTransport,
) -> Vec<McpMarketplaceInstallParameter> {
    let mut fields = Vec::new();
    for (location, prefix, items) in [
        ("header", "headers", transport.headers.as_deref()),
        ("query", "variables", transport.variables.as_deref()),
    ] {
        for item in items.unwrap_or_default() {
            let name = item.name.trim();
            if name.is_empty() {
                continue;
            }
            fields.push(official_parameter(OfficialParameter {
                key: format!("{prefix}.{name}"),
                label: name.to_string(),
                description: item.description.as_deref(),
                required: official_input_required(item),
                secret: item.is_secret.unwrap_or(false) || key_looks_secret(name),
                kind: infer_parameter_kind(item.format.as_deref()),
                default: official_input_default(item),
                placeholder: item.value_hint.as_deref(),
                location,
            }));
        }
    }
    fields
}

pub(super) fn read_parameter(values: &Map<String, Value>, key: &str) -> Option<String> {
    values.get(key).and_then(value_as_text)
}

pub(super) fn resolve_official_remote(
    transport: &OfficialTransport,
    values: &Map<String, Value>,
    enforce_required: bool,
) -> Result<Value, McpError> {
    let typ = match normalize_mcp_type(&transport.r#type) {
        Some(typ @ ("http" | "sse")) => typ,
        _ => return Err(bad(format!("unsupported transport '{}'", transport.r#type))),
    };
    let mut url = transport
        .url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| bad("official remote transport is missing a URL"))?
        .to_string();
    for item in transport.variables.as_deref().unwrap_or_default() {
        let name = item.name.trim();
        if name.is_empty() {
            continue;
        }
        let value = read_parameter(values, &format!("variables.{name}"))
            .or_else(|| official_input_default(item));
        if let Some(value) = value {
            let encoded = encode_query_component(&value);
            let brace = format!("{{{name}}}");
            let moustache = format!("{{{{{name}}}}}");
            if url.contains(&moustache) {
                url = url.replace(&moustache, &encoded);
            } else if url.contains(&brace) {
                url = url.replace(&brace, &encoded);
            } else {
                url = append_query_param(&url, name, &value);
            }
        } else if enforce_required && official_input_required(item) {
            return Err(bad(format!("missing required variable '{name}'")));
        }
    }
    let mut headers = Map::new();
    for item in transport.headers.as_deref().unwrap_or_default() {
        let name = item.name.trim();
        if name.is_empty() {
            continue;
        }
        let value = read_parameter(values, &format!("headers.{name}"))
            .or_else(|| official_input_default(item));
        if let Some(value) = value {
            headers.insert(name.to_string(), Value::String(value));
        } else if enforce_required && official_input_required(item) {
            return Err(bad(format!("missing required header '{name}'")));
        }
    }
    canonicalize_spec(
        &json!({
            "type": typ,
            "url": url,
            "headers": headers,
        }),
        "official remote transport",
    )
}

pub(super) fn argument_default(argument: &OfficialArgument) -> Option<String> {
    argument
        .value
        .as_deref()
        .or(argument.default.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty() && !contains_unresolved_placeholder(value))
        .map(str::to_string)
}

pub(super) fn append_official_argument(
    target: &mut Vec<String>,
    argument: &OfficialArgument,
    scope: &str,
    index: usize,
    values: &Map<String, Value>,
    enforce_required: bool,
) -> Result<(), McpError> {
    let value =
        read_parameter(values, &format!("{scope}.{index}")).or_else(|| argument_default(argument));
    let named = argument.r#type.as_deref().map(str::trim) == Some("named");
    if named {
        let Some(name) = argument
            .name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return Ok(());
        };
        if let Some(value) = value {
            target.extend([name.to_string(), value]);
        } else if enforce_required && argument.is_required.unwrap_or(false) {
            return Err(bad(format!("missing required argument '{name}'")));
        }
    } else if let Some(value) = value {
        target.push(value);
    } else if enforce_required && argument.is_required.unwrap_or(false) {
        return Err(bad(format!(
            "missing required argument '{}'",
            argument.name.as_deref().unwrap_or("positional")
        )));
    }
    Ok(())
}

pub(super) fn official_stdio_parameter_fields(
    package: &OfficialPackage,
) -> Vec<McpMarketplaceInstallParameter> {
    let mut fields = Vec::new();
    for (scope, arguments) in [
        ("runtime_arguments", package.runtime_arguments.as_slice()),
        ("package_arguments", package.package_arguments.as_slice()),
    ] {
        for (index, argument) in arguments.iter().enumerate() {
            let label = argument
                .name
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("argument {}", index + 1));
            fields.push(official_parameter(OfficialParameter {
                key: format!("{scope}.{index}"),
                label,
                description: argument.description.as_deref(),
                required: argument.is_required.unwrap_or(false),
                secret: false,
                kind: infer_parameter_kind(argument.format.as_deref()),
                default: argument_default(argument),
                placeholder: argument.value_hint.as_deref(),
                location: "arg",
            }));
        }
    }
    for item in &package.environment_variables {
        let name = item.name.trim();
        if name.is_empty() {
            continue;
        }
        fields.push(official_parameter(OfficialParameter {
            key: format!("env.{name}"),
            label: name.to_string(),
            description: item.description.as_deref(),
            required: official_input_required(item),
            secret: item.is_secret.unwrap_or(false) || key_looks_secret(name),
            kind: infer_parameter_kind(item.format.as_deref()),
            default: official_input_default(item),
            placeholder: item.value_hint.as_deref(),
            location: "env",
        }));
    }
    fields
}

fn infer_package_runtime(package: &OfficialPackage) -> Option<String> {
    package
        .runtime_hint
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| match package.registry_type.trim() {
            "npm" => Some("npx".to_string()),
            "pypi" => Some("uvx".to_string()),
            _ => None,
        })
}

pub(super) fn resolve_official_package(
    package: &OfficialPackage,
    values: &Map<String, Value>,
    enforce_required: bool,
) -> Result<Value, McpError> {
    let runtime = infer_package_runtime(package)
        .ok_or_else(|| bad(format!("package '{}' has no runtime", package.identifier)))?;
    let mut args = Vec::new();
    if runtime == "npx" {
        args.push("-y".to_string());
    }
    for (index, argument) in package.runtime_arguments.iter().enumerate() {
        append_official_argument(
            &mut args,
            argument,
            "runtime_arguments",
            index,
            values,
            enforce_required,
        )?;
    }
    let identifier = package.identifier.trim();
    if identifier.is_empty() {
        return Err(bad("official package identifier is empty"));
    }
    let version = package
        .version
        .as_deref()
        .map(str::trim)
        .filter(|version| !version.is_empty() && *version != "latest");
    let has_explicit_version = identifier
        .strip_prefix('@')
        .unwrap_or(identifier)
        .contains('@');
    let package_spec = match (runtime.as_str(), package.registry_type.trim(), version) {
        ("uvx", "pypi", Some(version)) => format!("{identifier}=={version}"),
        ("npx", _, Some(version)) if !has_explicit_version && !identifier.starts_with("http") => {
            format!("{identifier}@{version}")
        }
        _ => identifier.to_string(),
    };
    args.push(package_spec);
    for (index, argument) in package.package_arguments.iter().enumerate() {
        append_official_argument(
            &mut args,
            argument,
            "package_arguments",
            index,
            values,
            enforce_required,
        )?;
    }
    let mut env = Map::new();
    for item in &package.environment_variables {
        let name = item.name.trim();
        if name.is_empty() {
            continue;
        }
        let value =
            read_parameter(values, &format!("env.{name}")).or_else(|| official_input_default(item));
        if let Some(value) = value {
            env.insert(name.to_string(), Value::String(value));
        } else if enforce_required && official_input_required(item) {
            return Err(bad(format!(
                "missing required environment variable '{name}'"
            )));
        }
    }
    canonicalize_spec(
        &json!({
            "type": "stdio",
            "command": runtime,
            "args": args,
            "env": env,
        }),
        "official package",
    )
}

pub(super) fn official_protocols(server: &OfficialServer) -> Vec<String> {
    let mut protocols = BTreeSet::new();
    for transport in server.remotes.as_deref().unwrap_or_default() {
        if let Some(typ @ ("http" | "sse")) = normalize_mcp_type(&transport.r#type) {
            protocols.insert(typ.to_string());
        }
    }
    for package in server.packages.as_deref().unwrap_or_default() {
        if let Some(typ @ ("stdio" | "http" | "sse")) =
            normalize_mcp_type(&package.transport.r#type)
        {
            protocols.insert(typ.to_string());
        }
    }
    protocols.into_iter().collect()
}

pub(super) fn official_entry_to_item(entry: &OfficialServerResponse) -> McpMarketplaceItem {
    let server = &entry.server;
    let name = server
        .title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&server.name)
        .to_string();
    let homepage = server
        .website_url
        .as_deref()
        .or_else(|| {
            server
                .repository
                .as_ref()
                .and_then(|repository| repository.url.as_deref())
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let verified = entry
        .meta
        .as_ref()
        .and_then(|meta| meta.get("io.modelcontextprotocol.registry/official"))
        .and_then(Value::as_object)
        .and_then(|official| official.get("status"))
        .and_then(Value::as_str)
        == Some("active");
    let description = server
        .description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("No description")
        .to_string();
    let category = Some(catalog::normalize_connector_category(
        None,
        &name,
        &description,
    ));
    let namespace = server
        .name
        .split_once('/')
        .map(|(ns, _)| ns.trim().to_string())
        .filter(|ns| !ns.is_empty());
    let default_spec = build_official_install_options(server)
        .ok()
        .and_then(|opts| {
            super::types::select_default_install_option(&opts).map(|opt| opt.spec.clone())
        });
    McpMarketplaceItem {
        provider_id: MARKETPLACE_OFFICIAL.to_string(),
        server_id: server.name.clone(),
        name,
        description,
        homepage,
        remote: server
            .remotes
            .as_ref()
            .is_some_and(|remotes| !remotes.is_empty()),
        verified,
        icon_url: server
            .icons
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter_map(|icon| icon.src.as_deref())
            .map(str::trim)
            .find(|value| !value.is_empty())
            .map(str::to_string),
        latest_version: server
            .version
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        protocols: official_protocols(server),
        owner: None,
        namespace,
        downloads: None,
        score: None,
        is_deployed: None,
        category,
        kind: Some("mcp".to_string()),
        status: None,
        default_spec,
    }
}

pub(super) async fn search_official_registry(
    query: &str,
    limit: u32,
) -> Result<Vec<McpMarketplaceItem>, McpError> {
    let client = marketplace_http_client()?;
    let response = send_request(
        "failed to query official MCP registry",
        client
            .get("https://registry.modelcontextprotocol.io/v0.1/servers")
            .query(&[
                ("limit", limit.to_string()),
                ("version", "latest".to_string()),
                ("search", query.trim().to_string()),
            ]),
    )
    .await?;
    if !response.status().is_success() {
        return Err(internal(format!(
            "official MCP registry request failed: HTTP {}",
            response.status()
        )));
    }
    let payload = parse_json_response::<Value>(response, "official registry").await?;
    let entries = payload
        .get("servers")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("official MCP registry response is missing the servers array"))?;
    Ok(entries
        .iter()
        .filter_map(|entry| {
            serde_json::from_value::<OfficialServerResponse>(entry.clone())
                .ok()
                .map(|entry| official_entry_to_item(&entry))
        })
        .collect())
}

pub(super) async fn fetch_official_server_detail(
    server_id: &str,
) -> Result<OfficialServerResponse, McpError> {
    let trimmed = server_id.trim();
    let encoded = encode_query_component(trimmed);
    let url =
        format!("https://registry.modelcontextprotocol.io/v0.1/servers/{encoded}/versions/latest");
    let client = marketplace_http_client()?;
    let response = send_request("failed to fetch official MCP server", client.get(url)).await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(not_found(format!(
            "official MCP server '{trimmed}' not found"
        )));
    }
    if !response.status().is_success() {
        return Err(internal(format!(
            "official MCP server detail request failed: HTTP {}",
            response.status()
        )));
    }
    parse_json_response(response, "official MCP server detail").await
}

pub(super) fn build_official_install_options(
    server: &OfficialServer,
) -> Result<Vec<McpMarketplaceInstallOption>, McpError> {
    let mut options = Vec::new();
    for (index, package) in server
        .packages
        .as_deref()
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let Some(protocol @ ("stdio" | "http" | "sse")) =
            normalize_mcp_type(&package.transport.r#type)
        else {
            continue;
        };
        let resolved = if protocol == "stdio" {
            resolve_official_package(package, &Map::new(), false)
        } else {
            resolve_official_remote(&package.transport, &Map::new(), false)
        };
        let Ok(spec) = resolved else { continue };
        options.push(McpMarketplaceInstallOption {
            id: format!("official:package:{index}:{protocol}"),
            protocol: protocol.to_string(),
            label: if protocol == "stdio" {
                let runtime_label =
                    infer_package_runtime(package).unwrap_or_else(|| "runtime".to_string());
                format!("stdio ({runtime_label})")
            } else {
                format!("{protocol} (package)")
            },
            description: Some(format!("Package {}", package.identifier)),
            spec,
            parameters: if protocol == "stdio" {
                official_stdio_parameter_fields(package)
            } else {
                official_remote_parameter_fields(&package.transport)
            },
        });
    }
    for (index, transport) in server
        .remotes
        .as_deref()
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let Some(protocol @ ("http" | "sse")) = normalize_mcp_type(&transport.r#type) else {
            continue;
        };
        let Ok(spec) = resolve_official_remote(transport, &Map::new(), false) else {
            continue;
        };
        options.push(McpMarketplaceInstallOption {
            id: format!("official:remote:{index}:{protocol}"),
            protocol: protocol.to_string(),
            label: format!("{protocol} (remote)"),
            description: transport.url.clone(),
            spec,
            parameters: official_remote_parameter_fields(transport),
        });
    }
    if options.is_empty() {
        return Err(not_found(format!(
            "official MCP server '{}' has no installable transport",
            server.name
        )));
    }
    Ok(options)
}

pub(super) fn resolve_official_install_spec(
    server: &OfficialServer,
    option_id: &Option<String>,
    values: &Map<String, Value>,
) -> Result<Value, McpError> {
    let options = build_official_install_options(server)?;
    let selected = select_install_option(&options, option_id)
        .ok_or_else(|| not_found("no official registry install option available"))?;
    let parts = selected.id.split(':').collect::<Vec<_>>();
    if parts.len() < 4 || parts[0] != "official" {
        return Err(bad(format!("invalid official option '{}'", selected.id)));
    }
    let index = parts[2]
        .parse::<usize>()
        .map_err(|_| bad(format!("invalid official option '{}'", selected.id)))?;
    match parts[1] {
        "package" => {
            let package = server
                .packages
                .as_deref()
                .and_then(|packages| packages.get(index))
                .ok_or_else(|| not_found("official package option is out of range"))?;
            if normalize_protocol_value(&selected.protocol) == "stdio" {
                resolve_official_package(package, values, true)
            } else {
                resolve_official_remote(&package.transport, values, true)
            }
        }
        "remote" => {
            let remote = server
                .remotes
                .as_deref()
                .and_then(|remotes| remotes.get(index))
                .ok_or_else(|| not_found("official remote option is out of range"))?;
            resolve_official_remote(remote, values, true)
        }
        _ => Err(bad(format!(
            "unsupported official option '{}'",
            selected.id
        ))),
    }
}
