//! Plugin CLI extension seam (`cli.command`) and `dimo x` Option A registry.
//!
//! Enforces strict namespace isolation:
//! - Top-level `dimo <domain>` slots belong exclusively to `RESERVED_OFFICIAL_DOMAINS`.
//! - Every plugin CLI command is permanently addressable by canonical `<publisher>/<plugin-id>`.
//! - Short namespaces (`dimo x <namespace>`) resolve only when unique among enabled plugins
//!   or explicitly pinned via user alias overrides; otherwise they fail closed with a structured
//!   conflict listing canonical addresses.
//! - Every command binding must reference an MCP tool declared in the same plugin's own
//!   `content.mcp` or a Worker handler when the same plugin declares `entrypoints.worker`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write as _,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    InstalledPlugin, PluginActivation, PluginEntrypoints, PluginError, PluginPackage,
    package::checked_package_path,
};

/// Schema version for `contents/cli/*.json` command resource files.
pub const CLI_EXTENSION_RESOURCE_SCHEMA_VERSION: u32 = 1;

/// Filename used by [`CliAliasStore`] inside a Dimo data directory.
pub const CLI_ALIASES_FILENAME: &str = "plugin-cli-aliases.json";

/// Official built-in `dimo` top-level domains and reserved routing prefixes.
///
/// Plugins are forbidden from claiming any of these as a `cli.command` short
/// namespace. Mirrored in `packages/plugin-sdk/src/manifest.ts`.
pub const RESERVED_OFFICIAL_DOMAINS: &[&str] = &[
    "status",
    "open",
    "serve",
    "host",
    "agent",
    "search",
    "ask",
    "agent-context",
    "skills",
    "cli",
    "item",
    "worker",
    "bot",
    "group",
    "session",
    "task",
    "worktree",
    "file",
    "terminal",
    "project",
    "env",
    "space",
    "feedback",
    "approval",
    "secret",
    "browser",
    "pulse",
    "workflow",
    "connector",
    "google",
    "slack",
    "linear",
    "github",
    "plugin",
    "x",
    "ext",
    "help",
    "version",
];

/// Returns true if `namespace` is reserved by an official Dimo CLI domain or prefix.
pub fn is_reserved_official_domain(namespace: &str) -> bool {
    RESERVED_OFFICIAL_DOMAINS.contains(&namespace)
}

/// Checks the syntax of a `cli.command` short namespace (`^[a-z][a-z0-9-]{1,31}$`, no `/`).
pub fn is_valid_cli_namespace_syntax(namespace: &str) -> bool {
    let bytes = namespace.as_bytes();
    if !(2..=32).contains(&bytes.len()) || namespace.contains('/') {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Validates a `cli.command` short namespace against syntax and reserved official domains.
pub fn validate_cli_namespace(namespace: &str) -> Result<(), PluginError> {
    if namespace.contains('/') {
        return Err(PluginError::coded(
            "cli_command_namespace_invalid",
            format!(
                "cli.command namespace `{namespace}` must match ^[a-z][a-z0-9-]{{1,31}}$ and must not contain '/'"
            ),
        ));
    }
    if is_reserved_official_domain(namespace) {
        return Err(PluginError::coded(
            "cli_command_namespace_reserved",
            format!(
                "cli.command namespace `{namespace}` is reserved for official Dimo CLI domains"
            ),
        ));
    }
    if !is_valid_cli_namespace_syntax(namespace) {
        return Err(PluginError::coded(
            "cli_command_namespace_invalid",
            format!(
                "cli.command namespace `{namespace}` must match ^[a-z][a-z0-9-]{{1,31}}$ and must not contain '/'"
            ),
        ));
    }
    Ok(())
}

/// Checks a CLI command, positional, or flag identifier (`^[a-z][a-z0-9-]{0,63}$`).
pub fn is_valid_cli_identifier(name: &str) -> bool {
    let bytes = name.as_bytes();
    if !(1..=64).contains(&bytes.len()) {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Builds the collision-free canonical key `<publisher>/<plugin-id>` for a plugin.
pub fn canonical_plugin_key(publisher: Option<&str>, plugin_id: &str) -> String {
    let pub_part = publisher
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("local");
    format!("{pub_part}/{plugin_id}")
}

/// Validates `<publisher>/<plugin-id>` canonical key syntax.
pub fn validate_canonical_plugin_key(key: &str) -> Result<(), PluginError> {
    let Some((publisher, plugin_id)) = key.split_once('/') else {
        return Err(PluginError::coded(
            "cli_alias_target_invalid",
            format!("canonical plugin key `{key}` must use `<publisher>/<plugin-id>` format"),
        ));
    };
    if publisher.trim().is_empty() || plugin_id.trim().is_empty() || plugin_id.contains('/') {
        return Err(PluginError::coded(
            "cli_alias_target_invalid",
            format!("canonical plugin key `{key}` must use `<publisher>/<plugin-id>` format"),
        ));
    }
    Ok(())
}

/// Supported flag value types for plugin CLI commands.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum CliExtensionFlagType {
    #[serde(rename = "bool")]
    Bool,
    #[serde(rename = "string")]
    String,
    #[serde(rename = "u64")]
    U64,
    #[serde(rename = "i64")]
    I64,
    #[serde(rename = "number")]
    Number,
    #[serde(rename = "payload")]
    Payload,
    #[serde(rename = "string[]")]
    StringList,
    #[serde(rename = "json")]
    Json,
}

impl CliExtensionFlagType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::String => "string",
            Self::U64 => "u64",
            Self::I64 => "i64",
            Self::Number => "number",
            Self::Payload => "payload",
            Self::StringList => "string[]",
            Self::Json => "json",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "bool" => Some(Self::Bool),
            "string" => Some(Self::String),
            "u64" => Some(Self::U64),
            "i64" => Some(Self::I64),
            "number" => Some(Self::Number),
            "payload" => Some(Self::Payload),
            "string[]" => Some(Self::StringList),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// Declarative CLI flag specification for a plugin subcommand.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliExtensionFlagSpec {
    pub name: String,
    #[serde(rename = "type")]
    pub flag_type: CliExtensionFlagType,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub repeatable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, rename = "enum", skip_serializing_if = "Vec::is_empty")]
    pub allowed_values: Vec<String>,
    /// Target MCP/Worker parameter key when distinct from `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
}

impl CliExtensionFlagSpec {
    /// Returns the target MCP/Worker argument key for this flag.
    pub fn target_param_key(&self) -> &str {
        self.param.as_deref().unwrap_or(self.name.as_str())
    }
}

/// Declarative positional argument specification for a plugin subcommand.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliExtensionPositionalSpec {
    pub name: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Execution binding for a plugin CLI subcommand.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CliExtensionBinding {
    Mcp { tool: String },
    Worker { handler: String },
}

/// Single subcommand specification inside a `contents/cli/*.json` resource.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliExtensionCommandSpec {
    pub name: String,
    pub summary: String,
    pub binding: CliExtensionBinding,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub positionals: Vec<CliExtensionPositionalSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<CliExtensionFlagSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<String>,
}

/// Parsed `kind: "cli.command"` contribution stored on [`PluginPackage`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliCommandContribution {
    pub id: String,
    pub namespace: String,
    pub resource: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub commands: Vec<CliExtensionCommandSpec>,
}

/// Registry input entry representing one enabled plugin's CLI contribution.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliExtensionEntry {
    pub plugin_id: String,
    pub publisher: String,
    pub canonical_key: String,
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub commands: Vec<CliExtensionCommandSpec>,
}

impl CliExtensionEntry {
    /// Extracts all `cli.command` entries declared by a single [`PluginPackage`].
    pub fn from_package(package: &PluginPackage) -> Vec<Self> {
        let publisher = package
            .publisher
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("local")
            .to_owned();
        let plugin_id = package.id.as_str().to_owned();
        let canonical_key = canonical_plugin_key(Some(&publisher), &plugin_id);
        package
            .app
            .cli_commands
            .iter()
            .map(|contribution| Self {
                plugin_id: plugin_id.clone(),
                publisher: publisher.clone(),
                canonical_key: canonical_key.clone(),
                namespace: contribution.namespace.clone(),
                summary: contribution.summary.clone(),
                commands: contribution.commands.clone(),
            })
            .collect()
    }
}

/// Effective resolution state for a short `dimo x <namespace>`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "status", content = "value", rename_all = "camelCase")]
pub enum NamespaceResolution {
    /// Exactly one enabled plugin claims this short namespace.
    Unique(String),
    /// Multiple enabled plugins claim this namespace, and an active user alias pins one.
    Pinned(String),
    /// Multiple enabled plugins claim this namespace with no valid active pin (Fail-Closed).
    Conflict(Vec<String>),
}

impl NamespaceResolution {
    pub fn resolved_canonical_key(&self) -> Option<&str> {
        match self {
            Self::Unique(key) | Self::Pinned(key) => Some(key.as_str()),
            Self::Conflict(_) => None,
        }
    }
}

/// Target address passed to [`CliExtensionRegistry::resolve_invocation`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CliExtensionTarget {
    Canonical { plugin: String },
    Namespace { namespace: String },
}

impl CliExtensionTarget {
    pub fn canonical(plugin: impl Into<String>) -> Self {
        Self::Canonical {
            plugin: plugin.into(),
        }
    }

    pub fn namespace(namespace: impl Into<String>) -> Self {
        Self::Namespace {
            namespace: namespace.into(),
        }
    }

    /// Parses a CLI target token: `<publisher>/<plugin-id>` becomes `Canonical`,
    /// otherwise `Namespace`.
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.contains('/') {
            Self::Canonical {
                plugin: trimmed.to_owned(),
            }
        } else {
            Self::Namespace {
                namespace: trimmed.to_owned(),
            }
        }
    }
}

/// Deterministically resolved CLI extension invocation target.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedCliInvocation {
    pub plugin_id: String,
    pub publisher: String,
    pub canonical_key: String,
    pub namespace: String,
    pub command: CliExtensionCommandSpec,
    pub via_canonical: bool,
}

/// Structured resolution error returned by [`CliExtensionRegistry::resolve_invocation`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CliExtensionResolveError {
    #[error(
        "CLI namespace `{namespace}` is claimed by multiple enabled plugins: {}; use canonical `dimo x <publisher>/<plugin-id>` or pin with `dimo plugin cli-alias set {namespace} <publisher>/<plugin-id>`",
        candidates.join(", ")
    )]
    Conflict {
        namespace: String,
        candidates: Vec<String>,
    },
    #[error("{message}")]
    NotFound {
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subcommand: Option<String>,
        message: String,
    },
}

/// Immutable snapshot of active plugin CLI extensions and Option A namespace resolutions.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CliExtensionRegistry {
    entries: Vec<CliExtensionEntry>,
    canonical_index: BTreeMap<(String, String), ResolvedCliInvocation>,
    namespace_index: BTreeMap<String, NamespaceResolution>,
    namespace_candidates: BTreeMap<String, Vec<String>>,
    namespace_command_index: BTreeMap<(String, String, String), ResolvedCliInvocation>,
}

impl CliExtensionRegistry {
    /// Builds an immutable registry snapshot from active plugin entries and user alias pins.
    pub fn build(
        mut entries: Vec<CliExtensionEntry>,
        alias_overrides: &BTreeMap<String, String>,
    ) -> Self {
        entries.sort_by(|left, right| {
            left.canonical_key
                .cmp(&right.canonical_key)
                .then_with(|| left.namespace.cmp(&right.namespace))
        });

        let mut canonical_index = BTreeMap::new();
        let mut namespace_command_index = BTreeMap::new();
        let mut claimants_by_ns: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for entry in &entries {
            claimants_by_ns
                .entry(entry.namespace.clone())
                .or_default()
                .insert(entry.canonical_key.clone());

            for command in &entry.commands {
                let resolved_canonical = ResolvedCliInvocation {
                    plugin_id: entry.plugin_id.clone(),
                    publisher: entry.publisher.clone(),
                    canonical_key: entry.canonical_key.clone(),
                    namespace: entry.namespace.clone(),
                    command: command.clone(),
                    via_canonical: true,
                };
                canonical_index.insert(
                    (entry.canonical_key.clone(), command.name.clone()),
                    resolved_canonical,
                );

                let resolved_ns = ResolvedCliInvocation {
                    plugin_id: entry.plugin_id.clone(),
                    publisher: entry.publisher.clone(),
                    canonical_key: entry.canonical_key.clone(),
                    namespace: entry.namespace.clone(),
                    command: command.clone(),
                    via_canonical: false,
                };
                namespace_command_index.insert(
                    (
                        entry.canonical_key.clone(),
                        entry.namespace.clone(),
                        command.name.clone(),
                    ),
                    resolved_ns,
                );
            }
        }

        let mut namespace_index = BTreeMap::new();
        let mut namespace_candidates = BTreeMap::new();
        for (namespace, claimants_set) in claimants_by_ns {
            let claimants: Vec<String> = claimants_set.into_iter().collect();
            let resolution = if claimants.len() == 1 {
                NamespaceResolution::Unique(claimants[0].clone())
            } else if let Some(pinned) = alias_overrides.get(&namespace)
                && claimants.iter().any(|candidate| candidate == pinned)
            {
                NamespaceResolution::Pinned(pinned.clone())
            } else {
                NamespaceResolution::Conflict(claimants.clone())
            };
            namespace_candidates.insert(namespace.clone(), claimants);
            namespace_index.insert(namespace, resolution);
        }

        Self {
            entries,
            canonical_index,
            namespace_index,
            namespace_candidates,
            namespace_command_index,
        }
    }

    /// Builds a snapshot from installed plugins, automatically filtering to enabled plugins only.
    pub fn from_installed_plugins(
        plugins: &[InstalledPlugin],
        alias_overrides: &BTreeMap<String, String>,
    ) -> Self {
        let entries = plugins
            .iter()
            .filter(|plugin| plugin.activation == PluginActivation::Enabled)
            .flat_map(|plugin| CliExtensionEntry::from_package(&plugin.package))
            .collect();
        Self::build(entries, alias_overrides)
    }

    /// Returns all active CLI extension entries in deterministic order.
    pub fn entries(&self) -> &[CliExtensionEntry] {
        &self.entries
    }

    /// Returns the short-namespace resolution table.
    pub fn namespaces(&self) -> &BTreeMap<String, NamespaceResolution> {
        &self.namespace_index
    }

    /// Looks up the resolution status of a short namespace.
    pub fn get_namespace(&self, namespace: &str) -> Option<&NamespaceResolution> {
        self.namespace_index.get(namespace)
    }

    /// Returns all unresolved short-namespace conflicts as `(namespace, candidates)`.
    pub fn conflicts(&self) -> Vec<(String, Vec<String>)> {
        self.namespace_index
            .iter()
            .filter_map(|(namespace, resolution)| match resolution {
                NamespaceResolution::Conflict(candidates) => {
                    Some((namespace.clone(), candidates.clone()))
                }
                NamespaceResolution::Unique(_) | NamespaceResolution::Pinned(_) => None,
            })
            .collect()
    }

    /// Resolves a `dimo x` invocation strictly according to Option A rules:
    /// - `Canonical`: always resolves deterministically (never conflicts).
    /// - `Namespace`: resolves if `Unique` or `Pinned`; returns `Conflict` if 2+ active
    ///   plugins claim the namespace without a valid pin; returns `NotFound` if missing/disabled.
    pub fn resolve_invocation(
        &self,
        target: CliExtensionTarget,
        subcommand: &str,
    ) -> Result<ResolvedCliInvocation, CliExtensionResolveError> {
        match target {
            CliExtensionTarget::Canonical { plugin } => {
                if let Some(resolved) = self
                    .canonical_index
                    .get(&(plugin.clone(), subcommand.to_owned()))
                {
                    return Ok(resolved.clone());
                }
                let plugin_active = self
                    .entries
                    .iter()
                    .any(|entry| entry.canonical_key == plugin);
                let message = if plugin_active {
                    format!(
                        "plugin `{plugin}` does not declare CLI subcommand `{subcommand}`"
                    )
                } else {
                    format!(
                        "plugin `{plugin}` is not installed, not enabled, or provides no CLI commands; install or enable it in Dimo Settings"
                    )
                };
                Err(CliExtensionResolveError::NotFound {
                    target: plugin,
                    subcommand: Some(subcommand.to_owned()),
                    message,
                })
            }
            CliExtensionTarget::Namespace { namespace } => {
                let Some(resolution) = self.namespace_index.get(&namespace) else {
                    return Err(CliExtensionResolveError::NotFound {
                        target: namespace.clone(),
                        subcommand: Some(subcommand.to_owned()),
                        message: format!(
                            "no enabled plugin provides CLI namespace `{namespace}`; install or enable the plugin in Dimo Settings"
                        ),
                    });
                };
                let canonical_key = match resolution {
                    NamespaceResolution::Unique(key) | NamespaceResolution::Pinned(key) => {
                        key.as_str()
                    }
                    NamespaceResolution::Conflict(candidates) => {
                        return Err(CliExtensionResolveError::Conflict {
                            namespace,
                            candidates: candidates.clone(),
                        });
                    }
                };
                if let Some(resolved) = self.namespace_command_index.get(&(
                    canonical_key.to_owned(),
                    namespace.clone(),
                    subcommand.to_owned(),
                )) {
                    return Ok(resolved.clone());
                }
                Err(CliExtensionResolveError::NotFound {
                    target: namespace.clone(),
                    subcommand: Some(subcommand.to_owned()),
                    message: format!(
                        "plugin `{canonical_key}` (namespace `{namespace}`) does not declare CLI subcommand `{subcommand}`"
                    ),
                })
            }
        }
    }

    /// Serializes the active plugin CLI catalog for `plugin_cli_catalog` and
    /// `dimo agent-context --json`.
    pub fn catalog_json(&self) -> Value {
        let plugin_id_by_key: BTreeMap<&str, &str> = self
            .entries
            .iter()
            .map(|entry| (entry.canonical_key.as_str(), entry.plugin_id.as_str()))
            .collect();

        let mut namespaces_obj = Map::new();
        let mut conflicts = Vec::new();

        for (namespace, resolution) in &self.namespace_index {
            let candidates = self
                .namespace_candidates
                .get(namespace)
                .cloned()
                .unwrap_or_default();
            match resolution {
                NamespaceResolution::Unique(canonical_key) => {
                    namespaces_obj.insert(
                        namespace.clone(),
                        json!({
                            "status": "unique",
                            "canonicalKey": canonical_key,
                            "pluginId": plugin_id_by_key.get(canonical_key.as_str()).copied(),
                            "candidates": candidates,
                        }),
                    );
                }
                NamespaceResolution::Pinned(canonical_key) => {
                    namespaces_obj.insert(
                        namespace.clone(),
                        json!({
                            "status": "pinned",
                            "canonicalKey": canonical_key,
                            "pluginId": plugin_id_by_key.get(canonical_key.as_str()).copied(),
                            "candidates": candidates,
                        }),
                    );
                }
                NamespaceResolution::Conflict(conflict_candidates) => {
                    let disambiguation_command = format!(
                        "dimo plugin cli-alias set {namespace} <publisher>/<plugin-id>"
                    );
                    namespaces_obj.insert(
                        namespace.clone(),
                        json!({
                            "status": "conflict",
                            "canonicalKey": Value::Null,
                            "candidates": conflict_candidates,
                            "disambiguationCommand": disambiguation_command,
                        }),
                    );
                    conflicts.push(json!({
                        "namespace": namespace,
                        "candidates": conflict_candidates,
                        "disambiguationCommand": format!(
                            "dimo plugin cli-alias set {namespace} <publisher>/<plugin-id>"
                        ),
                    }));
                }
            }
        }

        let mut commands = Vec::new();
        for entry in &self.entries {
            let namespace_active = self
                .namespace_index
                .get(&entry.namespace)
                .and_then(NamespaceResolution::resolved_canonical_key)
                == Some(entry.canonical_key.as_str());
            for command in &entry.commands {
                commands.push(json!({
                    "canonicalKey": entry.canonical_key,
                    "pluginId": entry.plugin_id,
                    "publisher": entry.publisher,
                    "namespace": entry.namespace,
                    "namespaceActive": namespace_active,
                    "name": command.name,
                    "summary": command.summary,
                    "binding": command.binding,
                    "positionals": command.positionals,
                    "flags": command.flags,
                    "examples": command.examples,
                }));
            }
        }

        json!({
            "canonicalEntries": self.entries,
            "namespaces": Value::Object(namespaces_obj),
            "conflicts": conflicts,
            "commands": commands,
        })
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CliAliasFile {
    #[serde(default = "alias_schema_version")]
    schema_version: u32,
    #[serde(default)]
    aliases: BTreeMap<String, String>,
}

fn alias_schema_version() -> u32 {
    1
}

/// Lightweight JSON file store (`<data_dir>/plugin-cli-aliases.json`) for
/// explicit user `dimo x <namespace>` disambiguation pins.
#[derive(Clone, Debug)]
pub struct CliAliasStore {
    path: PathBuf,
}

impl CliAliasStore {
    /// Creates a store backed by `<data_dir>/plugin-cli-aliases.json`.
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        Self {
            path: data_dir.as_ref().join(CLI_ALIASES_FILENAME),
        }
    }

    /// Creates a store backed by an explicit file path.
    pub fn from_path(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Lists all saved namespace -> canonical plugin key overrides.
    pub fn list(&self) -> Result<BTreeMap<String, String>, PluginError> {
        if !self.path.is_file() {
            return Ok(BTreeMap::new());
        }
        let raw = fs::read_to_string(&self.path)
            .map_err(|error| PluginError::io("read plugin CLI aliases", error))?;
        let parsed: CliAliasFile = serde_json::from_str(&raw).map_err(|error| {
            PluginError::coded(
                "cli_aliases_corrupt",
                format!("invalid plugin CLI aliases file: {error}"),
            )
        })?;
        Ok(parsed.aliases)
    }

    /// Pins `namespace` to `canonical_key` (`<publisher>/<plugin-id>`) and persists atomically.
    pub fn set(
        &self,
        namespace: &str,
        canonical_key: &str,
    ) -> Result<BTreeMap<String, String>, PluginError> {
        validate_cli_namespace(namespace)?;
        validate_canonical_plugin_key(canonical_key)?;
        let mut aliases = self.list()?;
        aliases.insert(namespace.to_owned(), canonical_key.to_owned());
        self.write_all(&aliases)?;
        Ok(aliases)
    }

    /// Removes the pin for `namespace`, returning `true` if one existed.
    pub fn clear(&self, namespace: &str) -> Result<bool, PluginError> {
        let mut aliases = self.list()?;
        let removed = aliases.remove(namespace).is_some();
        if removed {
            self.write_all(&aliases)?;
        }
        Ok(removed)
    }

    /// Removes any alias pins pointing to `canonical_key` (e.g., on plugin disable/uninstall).
    /// Returns the list of cleared namespaces.
    pub fn prune_for_plugin(&self, canonical_key: &str) -> Result<Vec<String>, PluginError> {
        let mut aliases = self.list()?;
        let cleared: Vec<String> = aliases
            .iter()
            .filter(|(_, target)| *target == canonical_key)
            .map(|(ns, _)| ns.clone())
            .collect();
        if !cleared.is_empty() {
            for ns in &cleared {
                aliases.remove(ns);
            }
            self.write_all(&aliases)?;
        }
        Ok(cleared)
    }

    fn write_all(&self, aliases: &BTreeMap<String, String>) -> Result<(), PluginError> {
        let parent = self.path.parent().ok_or_else(|| {
            PluginError::coded(
                "cli_aliases_invalid_path",
                "plugin CLI aliases path has no parent directory",
            )
        })?;
        fs::create_dir_all(parent)
            .map_err(|error| PluginError::io("create plugin CLI aliases directory", error))?;
        let payload = CliAliasFile {
            schema_version: 1,
            aliases: aliases.clone(),
        };
        let mut temporary = tempfile::NamedTempFile::new_in(parent)
            .map_err(|error| PluginError::io("create plugin CLI aliases temp file", error))?;
        serde_json::to_writer_pretty(&mut temporary, &payload)
            .map_err(|error| PluginError::io("serialize plugin CLI aliases", error))?;
        temporary
            .write_all(b"\n")
            .map_err(|error| PluginError::io("write plugin CLI aliases", error))?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| PluginError::io("sync plugin CLI aliases", error))?;
        temporary
            .persist(&self.path)
            .map_err(|error| PluginError::io("persist plugin CLI aliases", error.error))?;
        Ok(())
    }
}

/// Parses and validates all `kind: "cli.command"` integrations for a plugin package.
///
/// Enforces:
/// - Namespace regex + `RESERVED_OFFICIAL_DOMAINS` + no duplicate namespaces within one plugin
/// - Resource path under `contents/cli/*.json` inside the package
/// - `schemaVersion: 1`, non-empty `commands[]`, unique valid command names, valid flags/positionals
/// - Self-owned binding enforcement (`mcp` tool declared in THIS plugin's `content.mcp`;
///   `worker` handler only when THIS plugin declares `entrypoints.worker`)
pub(crate) fn parse_cli_command_contributions(
    root: &Path,
    object: &Map<String, Value>,
    entrypoints: &PluginEntrypoints,
    mcp: &Value,
) -> Result<Vec<CliCommandContribution>, PluginError> {
    let Some(integrations) = object.get("integrations").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let owned_mcp_tools = collect_owned_mcp_tools(mcp);
    let has_worker = entrypoints.worker.is_some();

    let mut contributions = Vec::new();
    let mut seen_namespaces = BTreeSet::new();

    for value in integrations {
        let Some(integration) = value.as_object() else {
            continue;
        };
        if integration.get("kind").and_then(Value::as_str) != Some("cli.command") {
            continue;
        }
        let id = integration
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| PluginError::invalid_manifest("cli.command integration requires id"))?
            .to_owned();
        let namespace = integration
            .get("namespace")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                PluginError::coded(
                    "cli_command_namespace_invalid",
                    format!("cli.command `{id}` requires a string `namespace`"),
                )
            })?;
        validate_cli_namespace(namespace)?;
        if !seen_namespaces.insert(namespace.to_owned()) {
            return Err(PluginError::coded(
                "cli_command_namespace_duplicate",
                format!("duplicate cli.command namespace `{namespace}` in plugin"),
            ));
        }

        let resource = integration
            .get("resource")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                PluginError::invalid_manifest(format!(
                    "cli.command `{id}` requires a string `resource`"
                ))
            })?;
        let normalized_resource = resource.replace('\\', "/");
        if !normalized_resource.starts_with("contents/cli/")
            || !normalized_resource.ends_with(".json")
        {
            return Err(PluginError::invalid_manifest(format!(
                "cli.command `{id}` resource `{resource}` must be inside `contents/cli/*.json`"
            )));
        }
        let path = checked_package_path(root, resource)?;
        let raw = fs::read_to_string(&path)
            .map_err(|error| PluginError::io("read cli.command resource", error))?;
        let parsed: Value = serde_json::from_str(&raw).map_err(|error| {
            PluginError::coded(
                "cli_command_resource_invalid",
                format!("cli.command resource `{resource}` is not valid JSON: {error}"),
            )
        })?;
        let (summary, commands) = parse_cli_resource_json(
            &parsed,
            &normalized_resource,
            &owned_mcp_tools,
            has_worker,
        )?;
        contributions.push(CliCommandContribution {
            id,
            namespace: namespace.to_owned(),
            resource: normalized_resource,
            summary,
            commands,
        });
    }

    Ok(contributions)
}

fn collect_owned_mcp_tools(mcp: &Value) -> BTreeSet<String> {
    let mut tools = BTreeSet::new();
    let Some(servers) = mcp.as_object() else {
        return tools;
    };
    for server in servers.values() {
        let Some(entries) = server.get("tools").and_then(Value::as_array) else {
            continue;
        };
        for entry in entries {
            let name = entry
                .as_str()
                .or_else(|| entry.get("name").and_then(Value::as_str))
                .map(str::trim)
                .filter(|value| !value.is_empty());
            if let Some(name) = name {
                tools.insert(name.to_owned());
            }
        }
    }
    tools
}

fn parse_cli_resource_json(
    value: &Value,
    resource: &str,
    owned_mcp_tools: &BTreeSet<String>,
    has_worker: bool,
) -> Result<(Option<String>, Vec<CliExtensionCommandSpec>), PluginError> {
    let object = value.as_object().ok_or_else(|| {
        PluginError::coded(
            "cli_command_resource_invalid",
            format!("cli.command resource `{resource}` must be a JSON object"),
        )
    })?;
    if object.get("schemaVersion").and_then(Value::as_u64)
        != Some(u64::from(CLI_EXTENSION_RESOURCE_SCHEMA_VERSION))
    {
        return Err(PluginError::coded(
            "cli_command_resource_invalid",
            format!("cli.command resource `{resource}` requires schemaVersion: 1"),
        ));
    }
    let summary = match object.get("summary") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            return Err(PluginError::coded(
                "cli_command_resource_invalid",
                format!("cli.command resource `{resource}` summary must be a string"),
            ));
        }
    };
    let raw_commands = object
        .get("commands")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| {
            PluginError::coded(
                "cli_command_resource_invalid",
                format!("cli.command resource `{resource}` requires a non-empty commands array"),
            )
        })?;

    let mut commands = Vec::with_capacity(raw_commands.len());
    let mut seen_names = BTreeSet::new();

    for (index, raw_command) in raw_commands.iter().enumerate() {
        let cmd = parse_command_spec(raw_command, index, resource, owned_mcp_tools, has_worker)?;
        if !seen_names.insert(cmd.name.clone()) {
            return Err(PluginError::coded(
                "cli_command_duplicate_name",
                format!(
                    "duplicate cli.command name `{}` in `{resource}`",
                    cmd.name
                ),
            ));
        }
        commands.push(cmd);
    }

    Ok((summary, commands))
}

fn parse_command_spec(
    value: &Value,
    index: usize,
    resource: &str,
    owned_mcp_tools: &BTreeSet<String>,
    has_worker: bool,
) -> Result<CliExtensionCommandSpec, PluginError> {
    let cmd_path = format!("{resource}:commands[{index}]");
    let object = value.as_object().ok_or_else(|| {
        PluginError::coded(
            "cli_command_invalid",
            format!("{cmd_path} must be an object"),
        )
    })?;

    let name = object
        .get("name")
        .and_then(Value::as_str)
        .filter(|value| is_valid_cli_identifier(value))
        .ok_or_else(|| {
            PluginError::coded(
                "cli_command_name_invalid",
                format!("{cmd_path}.name must match ^[a-z][a-z0-9-]{{0,63}}$"),
            )
        })?
        .to_owned();

    let summary = object
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            PluginError::coded(
                "cli_command_invalid",
                format!("{cmd_path}.summary must be a non-empty string"),
            )
        })?
        .to_owned();

    let binding = parse_binding(
        object.get("binding"),
        &cmd_path,
        owned_mcp_tools,
        has_worker,
    )?;
    let positionals = parse_positionals(object.get("positionals"), &cmd_path)?;
    let flags = parse_flags(object.get("flags"), &cmd_path)?;
    let examples = parse_examples(object.get("examples"), &cmd_path)?;

    Ok(CliExtensionCommandSpec {
        name,
        summary,
        binding,
        positionals,
        flags,
        examples,
    })
}

fn parse_binding(
    value: Option<&Value>,
    cmd_path: &str,
    owned_mcp_tools: &BTreeSet<String>,
    has_worker: bool,
) -> Result<CliExtensionBinding, PluginError> {
    let object = value.and_then(Value::as_object).ok_or_else(|| {
        PluginError::coded(
            "cli_command_binding_invalid",
            format!("{cmd_path}.binding must be an object"),
        )
    })?;
    match object.get("type").and_then(Value::as_str) {
        Some("mcp") => {
            let tool = object
                .get("tool")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    PluginError::coded(
                        "cli_command_binding_invalid",
                        format!("{cmd_path}.binding.tool must be a non-empty string"),
                    )
                })?;
            if !owned_mcp_tools.contains(tool) {
                return Err(PluginError::coded(
                    "cli_command_binding_unowned",
                    format!(
                        "{cmd_path}.binding.tool `{tool}` is not declared in this plugin's own content.mcp tools"
                    ),
                ));
            }
            Ok(CliExtensionBinding::Mcp {
                tool: tool.to_owned(),
            })
        }
        Some("worker") => {
            let handler = object
                .get("handler")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    PluginError::coded(
                        "cli_command_binding_invalid",
                        format!("{cmd_path}.binding.handler must be a non-empty string"),
                    )
                })?;
            if !has_worker {
                return Err(PluginError::coded(
                    "cli_command_binding_unowned",
                    format!(
                        "{cmd_path}.binding type `worker` requires entrypoints.worker in this plugin"
                    ),
                ));
            }
            Ok(CliExtensionBinding::Worker {
                handler: handler.to_owned(),
            })
        }
        _ => Err(PluginError::coded(
            "cli_command_binding_invalid",
            format!("{cmd_path}.binding.type must be `mcp` or `worker`"),
        )),
    }
}

fn parse_positionals(
    value: Option<&Value>,
    cmd_path: &str,
) -> Result<Vec<CliExtensionPositionalSpec>, PluginError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value.as_array().ok_or_else(|| {
        PluginError::coded(
            "cli_command_invalid",
            format!("{cmd_path}.positionals must be an array"),
        )
    })?;
    let mut parsed = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| {
            PluginError::coded(
                "cli_command_invalid",
                format!("{cmd_path}.positionals[{index}] must be an object"),
            )
        })?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .filter(|value| is_valid_cli_identifier(value))
            .ok_or_else(|| {
                PluginError::coded(
                    "cli_command_invalid",
                    format!("{cmd_path}.positionals[{index}].name is invalid"),
                )
            })?
            .to_owned();
        if !seen.insert(name.clone()) {
            return Err(PluginError::coded(
                "cli_command_invalid",
                format!("duplicate positional `{name}` in {cmd_path}"),
            ));
        }
        let required = match obj.get("required") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => {
                return Err(PluginError::coded(
                    "cli_command_invalid",
                    format!("{cmd_path}.positionals[{index}].required must be a boolean"),
                ));
            }
        };
        let description = match obj.get("description") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => {
                return Err(PluginError::coded(
                    "cli_command_invalid",
                    format!("{cmd_path}.positionals[{index}].description must be a string"),
                ));
            }
        };
        parsed.push(CliExtensionPositionalSpec {
            name,
            required,
            description,
        });
    }
    Ok(parsed)
}

fn parse_flags(
    value: Option<&Value>,
    cmd_path: &str,
) -> Result<Vec<CliExtensionFlagSpec>, PluginError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value.as_array().ok_or_else(|| {
        PluginError::coded(
            "cli_command_flag_invalid",
            format!("{cmd_path}.flags must be an array"),
        )
    })?;
    let mut parsed = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        let flag_path = format!("{cmd_path}.flags[{index}]");
        let obj = item.as_object().ok_or_else(|| {
            PluginError::coded(
                "cli_command_flag_invalid",
                format!("{flag_path} must be an object"),
            )
        })?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .filter(|value| is_valid_cli_identifier(value))
            .ok_or_else(|| {
                PluginError::coded(
                    "cli_command_flag_invalid",
                    format!("{flag_path}.name must match ^[a-z][a-z0-9-]{{0,63}}$"),
                )
            })?
            .to_owned();
        if !seen.insert(name.clone()) {
            return Err(PluginError::coded(
                "cli_command_flag_invalid",
                format!("duplicate flag `{name}` in {cmd_path}"),
            ));
        }
        let flag_type = obj
            .get("type")
            .and_then(Value::as_str)
            .and_then(CliExtensionFlagType::parse)
            .ok_or_else(|| {
                PluginError::coded(
                    "cli_command_flag_invalid",
                    format!("{flag_path}.type is invalid"),
                )
            })?;
        let required = match obj.get("required") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => {
                return Err(PluginError::coded(
                    "cli_command_flag_invalid",
                    format!("{flag_path}.required must be a boolean"),
                ));
            }
        };
        let repeatable = match obj.get("repeatable") {
            None | Some(Value::Null) => flag_type == CliExtensionFlagType::StringList,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => {
                return Err(PluginError::coded(
                    "cli_command_flag_invalid",
                    format!("{flag_path}.repeatable must be a boolean"),
                ));
            }
        };
        let description = match obj.get("description") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => {
                return Err(PluginError::coded(
                    "cli_command_flag_invalid",
                    format!("{flag_path}.description must be a string"),
                ));
            }
        };
        let param = match obj.get("param") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if !text.trim().is_empty() => Some(text.trim().to_owned()),
            Some(_) => {
                return Err(PluginError::coded(
                    "cli_command_flag_invalid",
                    format!("{flag_path}.param must be a non-empty string"),
                ));
            }
        };
        let allowed_values = match obj.get("enum") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) if !items.is_empty() => items
                .iter()
                .map(|entry| {
                    entry
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .ok_or_else(|| {
                            PluginError::coded(
                                "cli_command_flag_invalid",
                                format!("{flag_path}.enum must contain non-empty strings"),
                            )
                        })
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => {
                return Err(PluginError::coded(
                    "cli_command_flag_invalid",
                    format!("{flag_path}.enum must be a non-empty array of strings"),
                ));
            }
        };
        parsed.push(CliExtensionFlagSpec {
            name,
            flag_type,
            required,
            repeatable,
            description,
            allowed_values,
            param,
        });
    }
    Ok(parsed)
}

fn parse_examples(value: Option<&Value>, cmd_path: &str) -> Result<Vec<String>, PluginError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value.as_array().ok_or_else(|| {
        PluginError::coded(
            "cli_command_invalid",
            format!("{cmd_path}.examples must be an array"),
        )
    })?;
    items
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| {
                    PluginError::coded(
                        "cli_command_invalid",
                        format!("{cmd_path}.examples must contain non-empty strings"),
                    )
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PluginSourceKind;

    fn sample_command(name: &str, tool: &str) -> CliExtensionCommandSpec {
        CliExtensionCommandSpec {
            name: name.to_owned(),
            summary: format!("Run {name}"),
            binding: CliExtensionBinding::Mcp {
                tool: tool.to_owned(),
            },
            positionals: Vec::new(),
            flags: vec![CliExtensionFlagSpec {
                name: "target-id".to_owned(),
                flag_type: CliExtensionFlagType::String,
                required: true,
                repeatable: false,
                description: Some("Target identifier".to_owned()),
                allowed_values: Vec::new(),
                param: Some("targetId".to_owned()),
            }],
            examples: vec![format!("dimo x alpha {name} --target-id t1 --json")],
        }
    }

    fn sample_entry(publisher: &str, plugin_id: &str, namespace: &str) -> CliExtensionEntry {
        CliExtensionEntry {
            plugin_id: plugin_id.to_owned(),
            publisher: publisher.to_owned(),
            canonical_key: canonical_plugin_key(Some(publisher), plugin_id),
            namespace: namespace.to_owned(),
            summary: Some(format!("{plugin_id} CLI")),
            commands: vec![sample_command("ping", &format!("{plugin_id}_ping"))],
        }
    }

    fn write_fixture(root: &Path, relative: &str, content: &str) {
        let full = root.join(relative);
        fs::create_dir_all(full.parent().expect("parent")).expect("create parent");
        fs::write(full, content).expect("write fixture");
    }

    fn write_minimal_v4_plugin(
        root: &Path,
        namespace: &str,
        cli_json: &str,
        mcp_tools: &[&str],
        with_worker: bool,
    ) {
        let mut integrations = vec![json!({
            "id": "demo-cli",
            "kind": "cli.command",
            "namespace": namespace,
            "resource": "contents/cli/demo.json"
        })];
        if !mcp_tools.is_empty() {
            integrations.push(json!({
                "id": "demo-mcp",
                "kind": "content.mcp",
                "resource": "contents/mcps/demo.json"
            }));
        }
        let mut manifest = json!({
            "manifestVersion": 4,
            "apiVersion": "2.0",
            "id": "demo-plugin",
            "publisher": "acme",
            "version": "1.0.0",
            "name": "Demo Plugin",
            "readme": "README.md",
            "content": {
                "root": "contents",
                "index": ".dimo-plugin/content.index.json"
            },
            "config": {
                "schema": { "type": "object", "properties": {}, "additionalProperties": false }
            },
            "engines": {
                "dimo": ">=0.1.3 <1.0.0",
                "pluginSdk": "^2.0.0"
            },
            "integrations": integrations
        });
        if with_worker {
            manifest["entrypoints"] = json!({
                "worker": {
                    "path": "dist/worker.mjs",
                    "runtime": "node",
                    "protocol": "1.1"
                }
            });
            write_fixture(root, "dist/worker.mjs", "export default {};\n");
        }
        write_fixture(
            root,
            ".dimo-plugin/plugin.json",
            &serde_json::to_string_pretty(&manifest).expect("manifest json"),
        );
        write_fixture(root, "README.md", "---\nsummary: Demo CLI plugin.\n---\n# Demo\n");
        write_fixture(root, "config.json", "{}\n");
        write_fixture(root, "contents/cli/demo.json", cli_json);
        let mut index_items = vec![json!({
            "path": "contents/cli/demo.json",
            "kind": "cli",
            "title": "Demo CLI"
        })];
        if !mcp_tools.is_empty() {
            write_fixture(root, "dist/mcp/demo.mjs", "export {};\n");
            let tools: Vec<Value> = mcp_tools
                .iter()
                .map(|name| json!({ "name": name, "group": "demo" }))
                .collect();
            write_fixture(
                root,
                "contents/mcps/demo.json",
                &serde_json::to_string_pretty(&json!({
                    "managedRuntime": {
                        "entrypoint": "dist/mcp/demo.mjs",
                        "protocolRevision": "2026-07-28",
                        "defaultBinding": "all-compatible-agents"
                    },
                    "tools": tools
                }))
                .expect("mcp json"),
            );
            index_items.push(json!({
                "path": "contents/mcps/demo.json",
                "kind": "mcp",
                "title": "Demo MCP"
            }));
        }
        write_fixture(
            root,
            ".dimo-plugin/content.index.json",
            &serde_json::to_string_pretty(&json!({
                "schemaVersion": 1,
                "items": index_items
            }))
            .expect("content index json"),
        );
    }

    #[test]
    fn reserved_official_domains_are_rejected() {
        for reserved in RESERVED_OFFICIAL_DOMAINS {
            let err = validate_cli_namespace(reserved)
                .expect_err("reserved official domain must be rejected");
            assert_eq!(err.code(), "cli_command_namespace_reserved");
        }
        assert!(validate_cli_namespace("computer").is_ok());
        assert!(validate_cli_namespace("my-tool-2").is_ok());

        for bad in ["dimo/computer", "Computer", "a", "1tool", "bad_name"] {
            let err = validate_cli_namespace(bad).expect_err("invalid namespace must fail");
            assert_eq!(err.code(), "cli_command_namespace_invalid");
        }
    }

    #[test]
    fn package_inspect_rejects_reserved_domain_and_unowned_bindings() {
        let reserved_dir = tempfile::tempdir().expect("tempdir");
        let valid_cli = serde_json::to_string(&json!({
            "schemaVersion": 1,
            "summary": "Demo",
            "commands": [{
                "name": "ping",
                "summary": "Ping",
                "binding": { "type": "mcp", "tool": "demo_ping" }
            }]
        }))
        .unwrap();
        write_minimal_v4_plugin(reserved_dir.path(), "browser", &valid_cli, &["demo_ping"], false);
        let err = PluginPackage::inspect(reserved_dir.path(), PluginSourceKind::Snapshot)
            .expect_err("reserved namespace must fail package inspect");
        assert_eq!(err.code(), "cli_command_namespace_reserved");

        // Unowned MCP tool binding must fail
        let unowned_mcp_dir = tempfile::tempdir().expect("tempdir");
        let unowned_mcp_cli = serde_json::to_string(&json!({
            "schemaVersion": 1,
            "commands": [{
                "name": "steal",
                "summary": "Reference foreign tool",
                "binding": { "type": "mcp", "tool": "foreign_tool" }
            }]
        }))
        .unwrap();
        write_minimal_v4_plugin(
            unowned_mcp_dir.path(),
            "demo",
            &unowned_mcp_cli,
            &["demo_ping"],
            false,
        );
        let err = PluginPackage::inspect(unowned_mcp_dir.path(), PluginSourceKind::Snapshot)
            .expect_err("unowned MCP tool must fail inspect");
        assert_eq!(err.code(), "cli_command_binding_unowned");

        // Worker binding without worker entrypoint must fail
        let no_worker_dir = tempfile::tempdir().expect("tempdir");
        let worker_cli = serde_json::to_string(&json!({
            "schemaVersion": 1,
            "commands": [{
                "name": "run",
                "summary": "Run worker",
                "binding": { "type": "worker", "handler": "cli.run" }
            }]
        }))
        .unwrap();
        write_minimal_v4_plugin(no_worker_dir.path(), "demo", &worker_cli, &[], false);
        let err = PluginPackage::inspect(no_worker_dir.path(), PluginSourceKind::Snapshot)
            .expect_err("worker binding without worker entrypoint must fail inspect");
        assert_eq!(err.code(), "cli_command_binding_unowned");

        // Duplicate command names must fail
        let dup_dir = tempfile::tempdir().expect("tempdir");
        let dup_cli = serde_json::to_string(&json!({
            "schemaVersion": 1,
            "commands": [
                { "name": "ping", "summary": "First", "binding": { "type": "mcp", "tool": "demo_ping" } },
                { "name": "ping", "summary": "Second", "binding": { "type": "mcp", "tool": "demo_ping" } }
            ]
        }))
        .unwrap();
        write_minimal_v4_plugin(dup_dir.path(), "demo", &dup_cli, &["demo_ping"], false);
        let err = PluginPackage::inspect(dup_dir.path(), PluginSourceKind::Snapshot)
            .expect_err("duplicate command names must fail inspect");
        assert_eq!(err.code(), "cli_command_duplicate_name");

        // Valid MCP + worker plugin succeeds
        let ok_dir = tempfile::tempdir().expect("tempdir");
        let ok_cli = serde_json::to_string(&json!({
            "schemaVersion": 1,
            "summary": "Demo CLI",
            "commands": [
                { "name": "ping", "summary": "Ping via MCP", "binding": { "type": "mcp", "tool": "demo_ping" } },
                { "name": "run", "summary": "Run via worker", "binding": { "type": "worker", "handler": "cli.run" } }
            ]
        }))
        .unwrap();
        write_minimal_v4_plugin(ok_dir.path(), "demo", &ok_cli, &["demo_ping"], true);
        let pkg = PluginPackage::inspect(ok_dir.path(), PluginSourceKind::Snapshot)
            .expect("valid cli.command plugin must inspect");
        assert_eq!(pkg.app.cli_commands.len(), 1);
        assert_eq!(pkg.app.cli_commands[0].namespace, "demo");
        assert_eq!(pkg.app.cli_commands[0].commands.len(), 2);
    }

    #[test]
    fn unique_namespace_resolves_short_and_canonical_targets() {
        let entry = sample_entry("acme", "alpha-plugin", "alpha");
        let registry = CliExtensionRegistry::build(vec![entry], &BTreeMap::new());

        assert_eq!(
            registry.get_namespace("alpha"),
            Some(&NamespaceResolution::Unique("acme/alpha-plugin".to_owned()))
        );
        assert!(registry.conflicts().is_empty());

        let by_ns = registry
            .resolve_invocation(CliExtensionTarget::namespace("alpha"), "ping")
            .expect("unique namespace resolves");
        assert_eq!(by_ns.canonical_key, "acme/alpha-plugin");
        assert_eq!(by_ns.plugin_id, "alpha-plugin");
        assert!(!by_ns.via_canonical);

        let by_canon = registry
            .resolve_invocation(CliExtensionTarget::canonical("acme/alpha-plugin"), "ping")
            .expect("canonical key resolves");
        assert_eq!(by_canon.canonical_key, "acme/alpha-plugin");
        assert!(by_canon.via_canonical);

        let catalog = registry.catalog_json();
        assert_eq!(catalog["canonicalEntries"].as_array().unwrap().len(), 1);
        assert_eq!(catalog["conflicts"].as_array().unwrap().len(), 0);
        assert_eq!(catalog["namespaces"]["alpha"]["status"], "unique");
        assert_eq!(catalog["commands"][0]["namespaceActive"], true);
    }

    #[test]
    fn two_plugins_claiming_same_namespace_fail_closed_while_canonical_works() {
        let first = sample_entry("acme", "plugin-a", "shared");
        let second = sample_entry("beta", "plugin-b", "shared");
        let registry = CliExtensionRegistry::build(vec![first, second], &BTreeMap::new());

        assert_eq!(
            registry.get_namespace("shared"),
            Some(&NamespaceResolution::Conflict(vec![
                "acme/plugin-a".to_owned(),
                "beta/plugin-b".to_owned(),
            ]))
        );

        let err = registry
            .resolve_invocation(CliExtensionTarget::namespace("shared"), "ping")
            .expect_err("colliding short namespace must fail closed");
        assert_eq!(
            err,
            CliExtensionResolveError::Conflict {
                namespace: "shared".to_owned(),
                candidates: vec!["acme/plugin-a".to_owned(), "beta/plugin-b".to_owned()],
            }
        );

        // Canonical addresses ALWAYS continue resolving cleanly during conflict.
        let resolved_a = registry
            .resolve_invocation(CliExtensionTarget::canonical("acme/plugin-a"), "ping")
            .expect("canonical A resolves during conflict");
        assert_eq!(resolved_a.plugin_id, "plugin-a");
        assert!(resolved_a.via_canonical);

        let resolved_b = registry
            .resolve_invocation(CliExtensionTarget::canonical("beta/plugin-b"), "ping")
            .expect("canonical B resolves during conflict");
        assert_eq!(resolved_b.plugin_id, "plugin-b");
        assert!(resolved_b.via_canonical);

        let catalog = registry.catalog_json();
        assert_eq!(catalog["conflicts"].as_array().unwrap().len(), 1);
        assert_eq!(catalog["namespaces"]["shared"]["status"], "conflict");
        assert_eq!(catalog["commands"][0]["namespaceActive"], false);
        assert_eq!(catalog["commands"][1]["namespaceActive"], false);
    }

    #[test]
    fn user_alias_pin_resolves_conflict_and_disabling_plugin_cleans_up() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = CliAliasStore::new(dir.path());
        assert!(store.list().unwrap().is_empty());

        let aliases = store.set("shared", "beta/plugin-b").expect("pin alias");
        assert_eq!(aliases.get("shared").map(String::as_str), Some("beta/plugin-b"));

        let first = sample_entry("acme", "plugin-a", "shared");
        let second = sample_entry("beta", "plugin-b", "shared");
        let registry = CliExtensionRegistry::build(vec![first.clone(), second], &aliases);

        assert_eq!(
            registry.get_namespace("shared"),
            Some(&NamespaceResolution::Pinned("beta/plugin-b".to_owned()))
        );
        let resolved = registry
            .resolve_invocation(CliExtensionTarget::namespace("shared"), "ping")
            .expect("pinned namespace resolves");
        assert_eq!(resolved.canonical_key, "beta/plugin-b");
        assert!(!resolved.via_canonical);

        // Disable/uninstall beta/plugin-b: prune alias and rebuild registry without plugin-b
        let cleared = store.prune_for_plugin("beta/plugin-b").expect("prune");
        assert_eq!(cleared, vec!["shared".to_owned()]);
        assert!(store.list().unwrap().is_empty());

        // With only plugin-a remaining, namespace becomes unique to plugin-a.
        let after_disable = CliExtensionRegistry::build(vec![first], &store.list().unwrap());
        assert_eq!(
            after_disable.get_namespace("shared"),
            Some(&NamespaceResolution::Unique("acme/plugin-a".to_owned()))
        );

        // With all plugins disabled, namespace returns NotFound.
        let empty = CliExtensionRegistry::build(Vec::new(), &store.list().unwrap());
        let missing = empty
            .resolve_invocation(CliExtensionTarget::namespace("shared"), "ping")
            .expect_err("disabled plugin must return NotFound");
        assert!(matches!(missing, CliExtensionResolveError::NotFound { .. }));

        // Also test clear() directly.
        store.set("shared", "acme/plugin-a").unwrap();
        assert!(store.clear("shared").unwrap());
        assert!(!store.clear("shared").unwrap());
    }

    #[test]
    fn stale_pin_pointing_to_disabled_plugin_does_not_bypass_conflict() {
        let mut aliases = BTreeMap::new();
        aliases.insert("shared".to_owned(), "gamma/disabled-plugin".to_owned());

        let first = sample_entry("acme", "plugin-a", "shared");
        let second = sample_entry("beta", "plugin-b", "shared");
        let registry = CliExtensionRegistry::build(vec![first, second], &aliases);

        assert_eq!(
            registry.get_namespace("shared"),
            Some(&NamespaceResolution::Conflict(vec![
                "acme/plugin-a".to_owned(),
                "beta/plugin-b".to_owned(),
            ]))
        );
    }

    #[test]
    fn from_installed_plugins_excludes_disabled_plugins() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pkg = PluginPackage::for_test(
            "alpha-plugin",
            "Alpha",
            "1.0.0",
            PluginSourceKind::Snapshot,
            dir.path(),
        );
        let mut enabled_pkg = pkg.clone();
        enabled_pkg.publisher = Some("acme".to_owned());
        enabled_pkg.app.cli_commands.push(CliCommandContribution {
            id: "alpha-cli".to_owned(),
            namespace: "alpha".to_owned(),
            resource: "contents/cli/alpha.json".to_owned(),
            summary: Some("Alpha CLI".to_owned()),
            commands: vec![sample_command("ping", "alpha_ping")],
        });

        let mut disabled_pkg = enabled_pkg.clone();
        disabled_pkg.id = crate::PluginId::from_string("beta-plugin".to_owned());
        disabled_pkg.publisher = Some("beta".to_owned());

        let plugins = vec![
            InstalledPlugin {
                package: enabled_pkg,
                activation: PluginActivation::Enabled,
                package_digest: "digest-a".to_owned(),
            },
            InstalledPlugin {
                package: disabled_pkg,
                activation: PluginActivation::Disabled,
                package_digest: "digest-b".to_owned(),
            },
        ];

        let registry = CliExtensionRegistry::from_installed_plugins(&plugins, &BTreeMap::new());
        assert_eq!(
            registry.get_namespace("alpha"),
            Some(&NamespaceResolution::Unique("acme/alpha-plugin".to_owned()))
        );
        assert!(
            registry
                .resolve_invocation(CliExtensionTarget::canonical("beta/beta-plugin"), "ping")
                .is_err()
        );
    }

    #[test]
    fn computer_use_dogfood_package_inspects_and_resolves_all_18_commands() {
        let plugin_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/computer-use");
        let package = PluginPackage::inspect(&plugin_root, PluginSourceKind::Snapshot)
            .expect("plugins/computer-use must pass Rust package inspection");
        assert_eq!(package.app.cli_commands.len(), 1);
        let contribution = &package.app.cli_commands[0];
        assert_eq!(contribution.id, "computer-cli");
        assert_eq!(contribution.namespace, "computer");
        assert_eq!(contribution.commands.len(), 18);

        let entries = CliExtensionEntry::from_package(&package);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].canonical_key, "dimo/dimo-plugin-computer-use");

        let registry = CliExtensionRegistry::build(entries, &BTreeMap::new());
        assert_eq!(
            registry.get_namespace("computer"),
            Some(&NamespaceResolution::Unique(
                "dimo/dimo-plugin-computer-use".to_owned()
            ))
        );

        let expected_commands = [
            "apps",
            "windows",
            "snapshot",
            "screenshot",
            "verify",
            "click",
            "drag",
            "scroll",
            "type",
            "press-key",
            "hold-key",
            "set-value",
            "restore",
            "invoke-menu",
            "launch-app",
            "set-window-frame",
            "clipboard-read",
            "clipboard-write",
        ];
        for name in expected_commands {
            let via_ns = registry
                .resolve_invocation(CliExtensionTarget::namespace("computer"), name)
                .unwrap_or_else(|err| panic!("short namespace `{name}` should resolve: {err}"));
            assert!(!via_ns.via_canonical);
            let via_canon = registry
                .resolve_invocation(
                    CliExtensionTarget::canonical("dimo/dimo-plugin-computer-use"),
                    name,
                )
                .unwrap_or_else(|err| panic!("canonical `{name}` should resolve: {err}"));
            assert!(via_canon.via_canonical);
            assert_eq!(via_ns.command.binding, via_canon.command.binding);
        }
    }
}
