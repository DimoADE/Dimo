//! Profile-bound native configuration editing.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use api_types::{AgentAuthenticationStatus, AgentId};
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};

use crate::{
    AuthenticationPrecedence, BuiltInProfileCatalog, NativeConfigBinding, NativeConfigField,
    NativeConfigFieldKind, NativeConfigFormat, NativeConfigSurface, NativeFileMutation,
    NativeFileSystem,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeConfigFieldSnapshot {
    pub field_id: String,
    pub label: String,
    pub description: String,
    pub kind: NativeConfigFieldKind,
    pub options: Vec<(String, String)>,
    pub secret: bool,
    pub path: PathBuf,
    pub present: bool,
    pub value: Option<String>,
    pub masked_value: Option<String>,
    pub revision: String,
    pub surface: NativeConfigSurface,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeConfigFileSnapshot {
    pub path: PathBuf,
    pub format: NativeConfigFormat,
    pub content: String,
    pub sensitive: bool,
    pub exists: bool,
    pub revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeConfigSnapshot {
    pub agent_id: AgentId,
    /// Retained as the primary path for callers that only need one location.
    pub path: PathBuf,
    pub paths: Vec<PathBuf>,
    pub exists: bool,
    pub fields: Vec<NativeConfigFieldSnapshot>,
    pub files: Vec<NativeConfigFileSnapshot>,
    pub authentication: AgentAuthenticationStatus,
}

impl NativeConfigSnapshot {
    pub fn field_present(&self, field_id: &str) -> bool {
        self.fields
            .iter()
            .find(|field| field.field_id == field_id)
            .is_some_and(|field| field.present)
    }

    pub fn field_text(&self, field_id: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|field| field.field_id == field_id)
            .and_then(|field| field.value.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeConfigPatch {
    pub base_field_revisions: BTreeMap<String, String>,
    pub values: BTreeMap<String, Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeConfigFilePatch {
    pub path: PathBuf,
    pub base_revision: String,
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigApplyEffect {
    NextSessionOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeConfigSaveResult {
    pub snapshot: NativeConfigSnapshot,
    pub effect: ConfigApplyEffect,
}

#[derive(Debug, thiserror::Error)]
pub enum NativeConfigError {
    #[error("Agent {0} has no supported native configuration profile")]
    Unsupported(AgentId),
    #[error("native configuration filesystem error: {0}")]
    FileSystem(String),
    #[error("native configuration is invalid: {0}")]
    Invalid(String),
}

#[derive(Debug, thiserror::Error)]
pub enum NativeConfigSaveError {
    #[error(transparent)]
    Read(#[from] NativeConfigError),
    #[error("native configuration fields changed externally: {fields:?}")]
    FieldConflicts { fields: Vec<String> },
    #[error("unknown native configuration field `{0}`")]
    UnknownField(String),
    #[error("unknown native configuration file `{0}`")]
    UnknownFile(PathBuf),
    #[error("sensitive native configuration file `{0}` must use structured credential fields")]
    SensitiveFile(PathBuf),
    #[error("native configuration file changed externally: `{path}`")]
    FileConflict { path: PathBuf },
}

pub struct NativeConfigProvider {
    filesystem: Arc<dyn NativeFileSystem>,
    home: PathBuf,
    environment: BTreeMap<String, String>,
    profiles: BuiltInProfileCatalog,
}

impl NativeConfigProvider {
    pub fn bundled(filesystem: Arc<dyn NativeFileSystem>, home: PathBuf) -> Self {
        Self::with_environment(filesystem, home, BTreeMap::new())
    }

    pub fn with_environment(
        filesystem: Arc<dyn NativeFileSystem>,
        home: PathBuf,
        environment: BTreeMap<String, String>,
    ) -> Self {
        Self {
            filesystem,
            home,
            environment,
            profiles: BuiltInProfileCatalog::management(),
        }
    }

    pub async fn read(
        &self,
        agent_id: &AgentId,
        account_logged_in: bool,
    ) -> Result<NativeConfigSnapshot, NativeConfigError> {
        let profile = self.profile(agent_id)?;
        let mut paths = Vec::with_capacity(profile.native_config.len());
        let mut fields = Vec::new();
        let mut files = Vec::with_capacity(profile.native_config.len());
        let mut exists = false;
        let mut vault_api_key_present = false;

        let mut legacy_antigravity_env: Option<serde_json::Map<String, Value>> = None;
        for binding in profile.native_config {
            let path = self.binding_path(binding);
            let bytes = self
                .filesystem
                .read(&path)
                .await
                .map_err(|error| NativeConfigError::FileSystem(error.to_string()))?;
            let file_exists = bytes.is_some();
            exists |= file_exists;
            let document = parse_document(binding, bytes.as_deref())?;
            if crate::AgentKind::Antigravity.matches_id(agent_id.as_str())
                && binding.binding_id == "settings"
                && let Some(env_obj) = document.get("env").and_then(Value::as_object)
            {
                legacy_antigravity_env = Some(env_obj.clone());
            }
            let content = match bytes.as_deref() {
                Some(bytes) => std::str::from_utf8(bytes)
                    .map(str::to_owned)
                    .map_err(|error| NativeConfigError::Invalid(error.to_string()))?,
                None => empty_document_preview(binding.format).to_string(),
            };
            if (binding_is_secret_vault(binding) && provider_api_key_present(&document))
                || json_inline_provider_api_key_present(&document)
            {
                vault_api_key_present = true;
            }
            fields.extend(
                binding
                    .fields
                    .iter()
                    .map(|field| field_snapshot(field, &document, path.clone())),
            );
            files.push(NativeConfigFileSnapshot {
                path: path.clone(),
                format: binding.format,
                content,
                sensitive: binding_is_secret_vault(binding),
                exists: file_exists,
                revision: file_revision(bytes.as_deref()),
            });
            paths.push(path);
        }

        if let Some(legacy_env) = legacy_antigravity_env.as_ref() {
            for (field_id, env_key) in [
                ("antigravity_api_key", "GEMINI_API_KEY"),
                ("antigravity_google_api_key", "GOOGLE_API_KEY"),
            ] {
                if let Some(field) = fields.iter_mut().find(|field| field.field_id == field_id)
                    && !field.present
                    && legacy_env
                        .get(env_key)
                        .and_then(Value::as_str)
                        .is_some_and(|value| !value.trim().is_empty())
                {
                    field.present = true;
                    field.masked_value = Some("••••••••".to_string());
                }
            }
        }

        let mut api_key_present =
            vault_api_key_present || fields.iter().any(|field| field.secret && field.present);
        let mut account_logged_in = account_logged_in;
        if crate::AgentKind::Omp.matches_id(agent_id.as_str()) {
            let presence = crate::omp_auth::credential_presence(&crate::omp_auth::agent_dir(
                &self.home,
                &self.environment,
            ));
            account_logged_in |= presence.account;
            if presence.api_key {
                api_key_present = true;
            }
        }
        Ok(NativeConfigSnapshot {
            agent_id: agent_id.clone(),
            path: paths.first().cloned().unwrap_or_else(|| self.home.clone()),
            paths,
            exists,
            fields,
            files,
            authentication: authentication_status(
                profile.authentication_precedence,
                account_logged_in,
                api_key_present,
            ),
        })
    }

    pub async fn save(
        &self,
        agent_id: &AgentId,
        patch: NativeConfigPatch,
        account_logged_in: bool,
    ) -> Result<NativeConfigSaveResult, NativeConfigSaveError> {
        let profile = self.profile(agent_id)?;
        let mut documents = Vec::new();

        // Read and validate every affected file before writing any file. This
        // prevents stale-field conflicts from producing a partial update.
        for binding in profile.native_config {
            if !patch.values.keys().any(|field_id| {
                binding
                    .fields
                    .iter()
                    .any(|field| field.field_id == field_id)
            }) {
                continue;
            }
            let path = self.binding_path(binding);
            let bytes = self
                .filesystem
                .read(&path)
                .await
                .map_err(|error| NativeConfigError::FileSystem(error.to_string()))?;
            let document = parse_document(binding, bytes.as_deref())?;
            documents.push((binding, path, bytes, document));
        }

        for field_id in patch.values.keys() {
            if !profile
                .native_config
                .iter()
                .flat_map(|binding| binding.fields.iter())
                .any(|field| field.field_id == field_id)
            {
                return Err(NativeConfigSaveError::UnknownField(field_id.clone()));
            }
        }

        let mut conflicts = Vec::new();
        for (binding, _, _, document) in &documents {
            for field in binding
                .fields
                .iter()
                .filter(|field| patch.values.contains_key(field.field_id))
            {
                let current_revision = if field.field_id == "codex_openai_base_url" {
                    field_revision(codex_base_url_value(document))
                } else if field.field_id == "codex_responses_websockets" {
                    field_revision(codex_websockets_source(document))
                } else if field.field_id == "anthropic_api_key" {
                    field_revision(claude_credential_value(document))
                } else if field.field_id == "deepseek_harness_api_key" {
                    field_revision(dsh_credential_value(document))
                } else if grok_auth_field_key(field.field_id).is_some() {
                    field_revision(grok_auth_field_value(document, field.field_id))
                } else {
                    field_revision(value_at_path(document, field.path))
                };
                if patch
                    .base_field_revisions
                    .get(field.field_id)
                    .is_none_or(|base| base != &current_revision)
                {
                    conflicts.push(field.field_id.to_string());
                }
            }
        }
        if !conflicts.is_empty() {
            return Err(NativeConfigSaveError::FieldConflicts { fields: conflicts });
        }

        let mut writes = Vec::with_capacity(documents.len());
        for (binding, path, original, document) in &mut documents {
            prepare_special_native_shape(document, &patch)?;
            for field in binding
                .fields
                .iter()
                .filter(|field| patch.values.contains_key(field.field_id))
            {
                match patch.values.get(field.field_id).cloned().flatten() {
                    Some(value) => {
                        if field.field_id == "codex_approval_policy" && value == "granular" {
                            continue;
                        }
                        if field.field_id == "codebuddy_environment"
                            && matches!(value.as_str(), "overseas" | "self_hosted")
                        {
                            continue;
                        }
                        if field.field_id == "codex_openai_base_url"
                            || field.field_id == "anthropic_api_key"
                            || field.field_id == "deepseek_harness_api_key"
                            || grok_auth_field_key(field.field_id).is_some()
                        {
                            // 延迟到 finalize_*_shape：写回位置取决于原始配置
                            // （Codex 活跃表 / 顶层键；Claude AUTH_TOKEN /
                            // API_KEY；DSH refs.DEEPSEEK_API_KEY + 顶层清理；
                            // Grok 当前 `models.default` 表），此处保留原始文档以便判断来源。
                            continue;
                        }
                        let value = parse_field_value(field, &value)?;
                        set_value_at_path(document, field.path, value)?;
                        if let Some((key, value)) = field.object_discriminator {
                            set_discriminator(document, field.path, key, value)?;
                        }
                    }
                    None => {
                        if field.field_id == "deepseek_harness_api_key" {
                            continue;
                        }
                        remove_value_at_path(document, field.path);
                    }
                }
            }
            finalize_special_native_shape(document, &patch)?;
            if agent_id.as_str() == "muse_code"
                && binding.binding_id == "settings"
                && let Some(root) = document.as_object_mut()
            {
                root.entry("schema_version".to_string())
                    .or_insert_with(|| Value::Number(Number::from(1)));
            }
            let bytes = if binding.format == NativeConfigFormat::Dotenv {
                serialize_dotenv_preserving(original.as_deref(), binding, document, &patch)?
            } else {
                serialize_document(binding, document)?
            };
            writes.push(NativeFileMutation {
                path: path.clone(),
                expected: original.clone(),
                replacement: Some(bytes),
                sensitive: binding_is_secret_vault(binding),
            });
        }
        self.filesystem
            .apply_many_atomic(&writes)
            .await
            .map_err(|error| NativeConfigError::FileSystem(error.to_string()))?;

        let snapshot = self.read(agent_id, account_logged_in).await?;
        Ok(NativeConfigSaveResult {
            snapshot,
            effect: ConfigApplyEffect::NextSessionOnly,
        })
    }

    pub async fn save_file(
        &self,
        agent_id: &AgentId,
        patch: NativeConfigFilePatch,
        account_logged_in: bool,
    ) -> Result<NativeConfigSaveResult, NativeConfigSaveError> {
        let profile = self.profile(agent_id)?;
        let Some(binding) = profile
            .native_config
            .iter()
            .find(|binding| self.binding_path(binding) == patch.path)
        else {
            return Err(NativeConfigSaveError::UnknownFile(patch.path));
        };
        if binding_is_secret_vault(binding) {
            return Err(NativeConfigSaveError::SensitiveFile(patch.path));
        }

        let path = patch.path;
        let current = self
            .filesystem
            .read(&path)
            .await
            .map_err(|error| NativeConfigError::FileSystem(error.to_string()))?;
        if file_revision(current.as_deref()) != patch.base_revision {
            return Err(NativeConfigSaveError::FileConflict { path });
        }

        let mut replacement = patch.content.into_bytes();
        if replacement.len() > 1024 * 1024 {
            return Err(NativeConfigError::Invalid(
                "native configuration file exceeds the 1 MiB editor limit".to_string(),
            )
            .into());
        }
        let mut parsed = parse_document(binding, Some(&replacement))?;
        if agent_id.as_str() == "muse_code"
            && binding.binding_id == "settings"
            && let Some(root) = parsed.as_object_mut()
            && !root.contains_key("schema_version")
        {
            root.insert("schema_version".to_string(), Value::Number(Number::from(1)));
            replacement = serialize_document(binding, &parsed)?;
        }
        if let Err(error) = self
            .filesystem
            .apply_many_atomic(&[NativeFileMutation {
                path: path.clone(),
                expected: current,
                replacement: Some(replacement),
                sensitive: false,
            }])
            .await
        {
            if error.to_string().contains("changed on disk") {
                return Err(NativeConfigSaveError::FileConflict { path });
            }
            return Err(NativeConfigError::FileSystem(error.to_string()).into());
        }

        Ok(NativeConfigSaveResult {
            snapshot: self.read(agent_id, account_logged_in).await?,
            effect: ConfigApplyEffect::NextSessionOnly,
        })
    }

    fn profile(&self, agent_id: &AgentId) -> Result<&crate::BuiltInProfile, NativeConfigError> {
        self.profiles
            .profile(agent_id)
            .filter(|profile| !profile.native_config.is_empty())
            .ok_or_else(|| NativeConfigError::Unsupported(agent_id.clone()))
    }

    fn binding_path(&self, binding: &NativeConfigBinding) -> PathBuf {
        if binding.home_relative_path == ".omp/agent/config.yml" {
            return omp_config_path(&self.home, &self.environment);
        }
        if let Some(path) = crate::metadata::mimo_native_binding_path(
            binding.binding_id,
            &self.home,
            &self.environment,
        ) {
            return path;
        }
        let override_directory = binding
            .directory_override_env
            .and_then(|name| match self.environment.get(name) {
                Some(value) => {
                    let trimmed = value.trim();
                    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
                }
                None => std::env::var_os(name)
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from),
            })
            .map(|directory| expand_home_path(&self.home, directory));
        override_directory
            .map(|directory| directory.join(binding.override_relative_path))
            .unwrap_or_else(|| self.home.join(binding.home_relative_path))
    }
}

fn omp_config_path(home: &Path, environment: &BTreeMap<String, String>) -> PathBuf {
    let mut environment = environment.clone();
    if let Ok(value) = std::env::var("PI_CODING_AGENT_DIR") {
        environment
            .entry("PI_CODING_AGENT_DIR".to_string())
            .or_insert(value);
    }
    crate::omp_auth::agent_dir(home, &environment).join("config.yml")
}

fn expand_home_path(home: &std::path::Path, path: PathBuf) -> PathBuf {
    if path == Path::new("~") {
        return home.to_path_buf();
    }
    if let Ok(relative) = path.strip_prefix("~/") {
        return home.join(relative);
    }
    if path.is_relative() {
        return home.join(path);
    }
    path
}

fn binding_is_secret_vault(binding: &NativeConfigBinding) -> bool {
    binding
        .fields
        .iter()
        .any(|field| field.kind == NativeConfigFieldKind::Secret)
        && !binding
            .fields
            .iter()
            .any(|field| field.surface == NativeConfigSurface::Configuration)
}

const fn empty_document_preview(format: NativeConfigFormat) -> &'static str {
    match format {
        NativeConfigFormat::Json => "{}",
        NativeConfigFormat::Toml => "",
        NativeConfigFormat::Yaml => "{}\n",
        NativeConfigFormat::Dotenv => "",
    }
}

fn parse_json_document(bytes: &[u8]) -> Result<Value, NativeConfigError> {
    match serde_json::from_slice(bytes) {
        Ok(value) => Ok(value),
        Err(error) => {
            let text = std::str::from_utf8(bytes)
                .map_err(|error| NativeConfigError::Invalid(error.to_string()))?;
            serde_json::from_str(&strip_jsonc_comments(text))
                .map_err(|_| NativeConfigError::Invalid(error.to_string()))
        }
    }
}

fn strip_jsonc_comments(source: &str) -> String {
    let mut output = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if in_string {
            output.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                output.push(ch);
            }
            '/' if chars.peek() == Some(&'/') => {
                chars.next();
                for next in chars.by_ref() {
                    if next == '\n' {
                        output.push(next);
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut previous = '\0';
                for next in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
            }
            _ => output.push(ch),
        }
    }
    output
}

fn parse_document(
    binding: &NativeConfigBinding,
    bytes: Option<&[u8]>,
) -> Result<Value, NativeConfigError> {
    let Some(bytes) = bytes else {
        return Ok(Value::Object(Map::new()));
    };
    let value = match binding.format {
        NativeConfigFormat::Json => parse_json_document(bytes)?,
        NativeConfigFormat::Toml => {
            let text = std::str::from_utf8(bytes)
                .map_err(|error| NativeConfigError::Invalid(error.to_string()))?;
            let value: toml::Value = toml::from_str(text)
                .map_err(|error| NativeConfigError::Invalid(error.to_string()))?;
            serde_json::to_value(value)
                .map_err(|error| NativeConfigError::Invalid(error.to_string()))?
        }
        NativeConfigFormat::Yaml => serde_yaml::from_slice(bytes)
            .map_err(|error| NativeConfigError::Invalid(error.to_string()))?,
        NativeConfigFormat::Dotenv => parse_dotenv(bytes)?,
    };
    if value.is_object() {
        Ok(value)
    } else {
        Err(NativeConfigError::Invalid(
            "top-level value must be an object".to_string(),
        ))
    }
}

fn serialize_document(
    binding: &NativeConfigBinding,
    document: &Value,
) -> Result<Vec<u8>, NativeConfigError> {
    match binding.format {
        NativeConfigFormat::Json => serde_json::to_vec_pretty(document)
            .map_err(|error| NativeConfigError::Invalid(error.to_string())),
        NativeConfigFormat::Toml => {
            let value: toml::Value = serde_json::from_value(document.clone())
                .map_err(|error| NativeConfigError::Invalid(error.to_string()))?;
            toml::to_string_pretty(&value)
                .map(String::into_bytes)
                .map_err(|error| NativeConfigError::Invalid(error.to_string()))
        }
        NativeConfigFormat::Yaml => serde_yaml::to_string(document)
            .map(String::into_bytes)
            .map_err(|error| NativeConfigError::Invalid(error.to_string())),
        NativeConfigFormat::Dotenv => serialize_dotenv(document),
    }
}

fn field_snapshot(
    field: &NativeConfigField,
    document: &Value,
    path: PathBuf,
) -> NativeConfigFieldSnapshot {
    let raw = value_at_path(document, field.path);
    let (value, revision_source) = if field.field_id == "codebuddy_environment" {
        if value_at_path(document, &["CODEBUDDY_BASE_URL"])
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
        {
            (Some("self_hosted".to_string()), raw)
        } else {
            (
                scalar_string(raw).or_else(|| Some("overseas".to_string())),
                raw,
            )
        }
    } else if field.field_id == "codex_approval_policy"
        && raw
            .and_then(|value| value.get("granular"))
            .is_some_and(Value::is_object)
    {
        (Some("granular".to_string()), raw)
    } else if field.field_id == "codex_openai_base_url" {
        // Codex 的端点可能位于顶层 `openai_base_url`、兼容键 `api_base_url`
        // 或活跃 `[model_providers.<id>].base_url`；无论来自哪里都投影到
        // 同一个 `API URL` 字段展示，让用户看到正在使用的端点。
        let effective = codex_base_url_value(document);
        (scalar_string(effective), effective)
    } else if field.field_id == "codex_responses_websockets" {
        // Codex 传输层仅由活跃 provider 的 `supports_websockets` 决定（legacy
        // `features.responses_websockets_v2` 已随引擎版本移除）。把生效值投影到
        // 该开关：false → 关闭 WebSocket（开关显示为开启）。
        let effective = codex_websockets_source(document);
        (
            Some(codex_websockets_supported(document).to_string()),
            effective,
        )
    } else if field.field_id == "anthropic_api_key" {
        // Claude Code 的凭据可能位于 `env.ANTHROPIC_AUTH_TOKEN`（优先）或
        // `env.ANTHROPIC_API_KEY`；secret 字段不返回明文，但 present 与
        // revision 必须反映实际生效的凭据来源。
        let effective = claude_credential_value(document);
        (scalar_string(effective), effective)
    } else if field.field_id == "deepseek_harness_api_key" {
        let effective = dsh_credential_value(document);
        (scalar_string(effective), effective)
    } else if field.field_id == "grok_permission" {
        (scalar_string(raw).map(canonical_grok_permission_mode), raw)
    } else if grok_auth_field_key(field.field_id).is_some() {
        let effective = grok_auth_field_value(document, field.field_id);
        (scalar_string(effective), effective)
    } else {
        (scalar_string(raw), raw)
    };
    let present = value
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let value = if present {
        value
    } else {
        field.default_value.map(str::to_string)
    };
    let secret = field.kind == NativeConfigFieldKind::Secret;
    NativeConfigFieldSnapshot {
        field_id: field.field_id.to_string(),
        label: field.label.to_string(),
        description: field.description.to_string(),
        kind: field.kind,
        options: field
            .options
            .iter()
            .map(|(value, label)| ((*value).to_string(), (*label).to_string()))
            .collect(),
        secret,
        path,
        present,
        value: (!secret).then_some(value).flatten(),
        masked_value: (secret && present).then(|| "••••••••".to_string()),
        revision: field_revision(revision_source),
        surface: field.surface,
    }
}

/// Codex 内置 provider 标识：其 `[model_providers.*]` 配置块会被引擎忽略或限制，
/// 不能当作“配置自定义”的表处理（openai 硬编码支持 WS 且配置块被忽略；
/// amazon-bedrock* 只允许覆盖端点/鉴权字段；ollama/lmstudio 不支持 WS 且块被忽略）。
const CODEX_RESERVED_PROVIDER_IDS: &[&str] = &[
    "openai",
    "amazon-bedrock",
    "amazon-bedrock-runtime",
    "ollama",
    "lmstudio",
];

/// Codex 当前活跃的 `model_provider` 标识（顶层 `model_provider` 键）。
fn codex_active_provider(document: &Value) -> Option<&str> {
    document
        .get("model_provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// Claude Code 凭据字段的有效来源：Claude Code 优先使用
/// `env.ANTHROPIC_AUTH_TOKEN`（Bearer token），其次是 `env.ANTHROPIC_API_KEY`。
fn claude_credential_value(document: &Value) -> Option<&Value> {
    value_at_path(document, &["env", "ANTHROPIC_AUTH_TOKEN"])
        .or_else(|| value_at_path(document, &["env", "ANTHROPIC_API_KEY"]))
}

/// DeepSeek Harness 凭据字段的有效来源：DSH v0.1.0-rc.6 要求密钥位于
/// `refs.DEEPSEEK_API_KEY`，兼容回退读取旧版顶层 `DEEPSEEK_API_KEY`。
fn dsh_credential_value(document: &Value) -> Option<&Value> {
    value_at_path(document, &["refs", "DEEPSEEK_API_KEY"])
        .filter(|value| value.as_str().is_some_and(|text| !text.trim().is_empty()))
        .or_else(|| {
            value_at_path(document, &["DEEPSEEK_API_KEY"])
                .filter(|value| value.as_str().is_some_and(|text| !text.trim().is_empty()))
        })
        .or_else(|| value_at_path(document, &["refs", "DEEPSEEK_API_KEY"]))
}

/// Codex 端点字段的有效来源：活跃 `[model_providers.<id>].base_url`，
/// 其次顶层 `openai_base_url`，最后兼容键 `api_base_url`。
fn codex_base_url_value(document: &Value) -> Option<&Value> {
    if let Some(provider) = codex_active_provider(document)
        && let Some(url) = document
            .get("model_providers")
            .and_then(|table| table.get(provider))
            .and_then(|entry| entry.get("base_url"))
    {
        return Some(url);
    }
    value_at_path(document, &["openai_base_url"])
        .or_else(|| value_at_path(document, &["api_base_url"]))
}

fn codex_websockets_feature(document: &Value) -> Option<&Value> {
    value_at_path(document, &["features", "responses_websockets_v2"])
}

fn codex_provider_websockets<'a>(document: &'a Value, provider: &str) -> Option<&'a Value> {
    document
        .get("model_providers")
        .and_then(|table| table.get(provider))
        .and_then(|entry| entry.get("supports_websockets"))
}

/// Codex WebSocket 开关的 revision 来源：自定义表的 `supports_websockets`，
/// 否则是用户写入的 `features.responses_websockets_v2`。内置 provider 的表
/// 不能作为可写覆盖，但 features 键必须参与冲突检测，否则保存后读回丢失。
fn codex_websockets_source(document: &Value) -> Option<&Value> {
    if let Some(provider) = codex_active_provider(document)
        && !CODEX_RESERVED_PROVIDER_IDS.contains(&provider)
    {
        return codex_provider_websockets(document, provider)
            .or_else(|| codex_websockets_feature(document));
    }
    codex_websockets_feature(document).or_else(|| {
        codex_active_provider(document)
            .and_then(|provider| codex_provider_websockets(document, provider))
    })
}

/// 活跃 provider 实际是否走 Responses WebSocket 传输（用于开关显示）：
/// 自定义 provider → 表内 `supports_websockets`，缺省为 false；
/// 未指定 / openai → 支持，但用户写入的 features 或表覆盖优先；
/// 其余内置 → 不支持，同样尊重用户覆盖，避免保存后开关弹回。
fn codex_websockets_supported(document: &Value) -> bool {
    let feature = codex_websockets_feature(document).and_then(Value::as_bool);
    let Some(provider) = codex_active_provider(document) else {
        return feature.unwrap_or(true);
    };
    if let Some(explicit) = codex_provider_websockets(document, provider).and_then(Value::as_bool) {
        return explicit;
    }
    if let Some(feature) = feature {
        return feature;
    }
    if provider == "openai" {
        return true;
    }
    if CODEX_RESERVED_PROVIDER_IDS.contains(&provider) {
        return false;
    }
    false
}


mod shapes;
use shapes::*;

#[cfg(test)]
mod tests;
