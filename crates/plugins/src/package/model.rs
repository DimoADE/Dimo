use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{contributions::PackageAppContributions, product_contract::checked_package_path};
use crate::{PluginError, PluginId};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageFormat {
    #[serde(alias = "vibe_x")]
    Dimo,
    Codex,
    ClaudeCode,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSourceKind {
    Builtin,
    Snapshot,
    Marketplace,
    DeveloperLink,
    CodexNative,
    ClaudeCodeNative,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSource {
    pub kind: PluginSourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_lock: Option<crate::PluginSourceLock>,
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_sha: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_tree: Option<bool>,
}

impl PluginSource {
    pub fn new(kind: PluginSourceKind, path: PathBuf) -> Self {
        Self {
            kind,
            update_lock: None,
            path,
            origin: None,
            git_ref: None,
            git_sha: None,
            locked: false,
            show_tree: None,
        }
    }

    pub fn with_lock(
        mut self,
        origin: Option<String>,
        git_ref: Option<String>,
        git_sha: Option<String>,
        locked: bool,
    ) -> Self {
        self.origin = origin;
        self.git_ref = git_ref;
        self.git_sha = git_sha;
        self.locked = locked;
        self
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageSkill {
    pub id: String,
    pub path: String,
    /// Optional Skill-library group this Skill belongs to.
    ///
    /// A Skill without a domain is always projected. A Skill that declares one
    /// is projected only while the Plugin config switches that domain on, so a
    /// package can ship a large optional library — a domain-specific reference
    /// set, for example — without flooding every Agent's Skill directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageWarning {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contribution: Option<String>,
}

pub(super) fn default_worker_max_frame_bytes() -> usize {
    dimo_plugin_sdk::protocol::MAX_FRAME_BYTES
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginEntrypoints {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_runtime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_document: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_styles: Option<String>,
    /// Wire frame for this Worker. `entrypoints.worker.maxFrameMiB` overrides the 32 MiB default.
    #[serde(default = "default_worker_max_frame_bytes")]
    pub worker_max_frame_bytes: usize,
}

impl Default for PluginEntrypoints {
    fn default() -> Self {
        Self {
            worker: None,
            worker_runtime: None,
            app: None,
            app_document: None,
            app_styles: None,
            worker_max_frame_bytes: default_worker_max_frame_bytes(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityRequest {
    #[serde(default)]
    pub id: String,
    pub capability: String,
    #[serde(default)]
    pub scope: Value,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub optional: bool,
    #[serde(default = "default_permission_trust_tier")]
    pub trust_tier: String,
}

pub(super) fn default_permission_trust_tier() -> String {
    "sandboxed_worker".to_owned()
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum RuntimeInstall {
    Existing,
    Binary {
        url: String,
        #[serde(default)]
        sha256: Option<String>,
    },
    Archive {
        url: String,
        #[serde(default)]
        sha256: Option<String>,
    },
    Npm {
        package: String,
    },
    Pipx {
        package: String,
    },
    Cargo {
        crate_name: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeContribution {
    pub id: String,
    pub command: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default = "external_runtime_target")]
    pub target: String,
    #[serde(default)]
    pub content_digest: String,
    #[serde(default)]
    pub probe: Vec<String>,
    pub install: RuntimeInstall,
}

pub(super) fn external_runtime_target() -> String {
    "external".to_owned()
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InvocationKind {
    Action,
    Command,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InvocationDefinition {
    pub id: String,
    pub label: String,
    pub prompt: String,
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub required_skills: Vec<String>,
    #[serde(default)]
    pub required_runtimes: Vec<String>,
    #[serde(default)]
    pub handler: Option<String>,
    #[serde(default)]
    pub artifact_intent: Option<crate::ArtifactIntent>,
    pub kind: InvocationKind,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPackage {
    #[serde(default = "legacy_manifest_version")]
    pub manifest_version: u32,
    #[serde(default = "legacy_api_version")]
    pub api_version: String,
    pub id: PluginId,
    #[serde(default)]
    pub publisher: Option<String>,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default = "default_readme_path")]
    pub readme_path: String,
    #[serde(default)]
    pub content_index: PluginContentIndex,
    #[serde(default = "default_plugin_config")]
    pub config: Value,
    #[serde(default)]
    pub config_schema: Option<Value>,
    #[serde(default)]
    pub minimum_host_version: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub entrypoints: PluginEntrypoints,
    #[serde(default = "default_package_class")]
    pub package_class: String,
    #[serde(default)]
    pub permissions: Vec<CapabilityRequest>,
    #[serde(default)]
    pub app: PackageAppContributions,
    #[serde(default)]
    pub mcp: Value,
    pub source: PluginSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_root: Option<PathBuf>,
    pub formats: Vec<PackageFormat>,
    pub skills: Vec<PackageSkill>,
    pub runtimes: Vec<RuntimeContribution>,
    #[serde(default)]
    pub invocations: Vec<InvocationDefinition>,
    pub warnings: Vec<PackageWarning>,
    pub extensions: Map<String, Value>,
    pub manifest: Value,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginContentIndex {
    #[serde(default = "content_index_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub items: Vec<PluginContentItem>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginContentItem {
    pub path: String,
    pub kind: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginProductDetail {
    pub summary: String,
    pub readme: String,
    pub contents: Vec<PluginContentDocument>,
    pub config: Value,
    pub config_schema: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginContentDocument {
    pub path: String,
    pub kind: String,
    pub title: String,
    pub content: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDependency {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    #[serde(default = "default_dependency_version_range")]
    pub version_range: String,
    #[serde(default = "default_dependency_required")]
    pub required: bool,
}

fn default_dependency_version_range() -> String {
    "*".to_owned()
}

fn default_dependency_required() -> bool {
    true
}

fn content_index_version() -> u32 {
    1
}

fn default_package_class() -> String {
    "full-trust".to_owned()
}

fn default_readme_path() -> String {
    "README.md".to_owned()
}

fn default_plugin_config() -> Value {
    Value::Object(Map::new())
}

pub(super) fn legacy_manifest_version() -> u32 {
    3
}

pub(super) fn legacy_api_version() -> String {
    "0.3".to_owned()
}

impl PluginPackage {
    pub fn checked_file(&self, relative: &str) -> Result<PathBuf, PluginError> {
        checked_package_path(self.content_root(), relative)
    }

    pub fn content_root(&self) -> &Path {
        self.execution_root
            .as_deref()
            .unwrap_or(self.source.path.as_path())
    }

    /// Config key holding the per-domain Skill switches that `content.skill`
    /// integrations read through [`Self::skill_is_enabled`].
    pub const SKILL_DOMAINS_CONFIG_KEY: &'static str = "domains";

    /// Whether `skill` is switched on for this package's current config.
    ///
    /// A Skill declared without a `domain` is always projected, so packages
    /// authored before domains existed keep their exact behaviour. A Skill that
    /// declares one is projected only while `config.domains.<domain>` is
    /// literally `true`; an absent switch reads as off, which is what makes a
    /// large optional library opt-in rather than opt-out.
    pub fn skill_is_enabled(&self, skill: &PackageSkill) -> bool {
        let Some(domain) = skill.domain.as_deref() else {
            return true;
        };
        self.config
            .get(Self::SKILL_DOMAINS_CONFIG_KEY)
            .and_then(|domains| domains.get(domain))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// The Skills to project for this package's current config, in declaration
    /// order.
    pub fn enabled_skills(&self) -> impl Iterator<Item = &PackageSkill> {
        self.skills
            .iter()
            .filter(|skill| self.skill_is_enabled(skill))
    }

    /// Declared cross-plugin dependencies (`dependencies: [{ "kind": "plugin", ... }]`).
    pub fn plugin_dependencies(&self) -> Vec<PluginDependency> {
        let Some(items) = self
            .extensions
            .get("_pluginDependencies")
            .or_else(|| self.manifest.get("_pluginDependencies"))
            .and_then(Value::as_array)
        else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|item| {
                let obj = item.as_object()?;
                let id = obj.get("id")?.as_str()?.to_owned();
                let publisher = obj
                    .get("publisher")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let version_range = obj
                    .get("versionRange")
                    .and_then(Value::as_str)
                    .unwrap_or("*")
                    .to_owned();
                let required = obj.get("required").and_then(Value::as_bool).unwrap_or(true);
                Some(PluginDependency {
                    id,
                    publisher,
                    version_range,
                    required,
                })
            })
            .collect()
    }

    #[doc(hidden)]
    pub fn for_test(
        id: &str,
        name: &str,
        version: &str,
        source_kind: PluginSourceKind,
        root: &Path,
    ) -> Self {
        Self {
            manifest_version: 4,
            api_version: "2.0".to_owned(),
            id: PluginId::from_string(id.to_owned()),
            publisher: Some("dev.dimo.test".to_owned()),
            name: name.to_owned(),
            version: version.to_owned(),
            summary: String::new(),
            readme_path: default_readme_path(),
            content_index: PluginContentIndex::default(),
            config: Value::Object(Map::new()),
            config_schema: None,
            minimum_host_version: None,
            description: None,
            entrypoints: PluginEntrypoints::default(),
            package_class: default_package_class(),
            permissions: Vec::new(),
            app: PackageAppContributions::default(),
            mcp: Value::Null,
            source: PluginSource::new(
                source_kind,
                root.canonicalize().unwrap_or_else(|_| root.to_path_buf()),
            ),
            execution_root: None,
            formats: vec![PackageFormat::Dimo],
            skills: vec![PackageSkill {
                id: "test".to_owned(),
                path: "skills/test/SKILL.md".to_owned(),
                domain: None,
            }],
            runtimes: Vec::new(),
            invocations: Vec::new(),
            warnings: Vec::new(),
            extensions: Map::new(),
            manifest: serde_json::json!({"id": id, "name": name, "version": version}),
        }
    }
}
