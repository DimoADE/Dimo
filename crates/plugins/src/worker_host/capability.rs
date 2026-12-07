use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::PluginPackage;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantLimits {
    #[serde(default = "default_max_concurrency")]
    pub max_concurrency: usize,
    #[serde(default = "default_max_requests_per_minute")]
    pub max_requests_per_minute: u32,
    #[serde(default = "default_max_request_bytes")]
    pub max_request_bytes: usize,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_max_concurrency() -> usize {
    4
}

fn default_max_requests_per_minute() -> u32 {
    120
}

fn default_max_request_bytes() -> usize {
    1_048_576
}

fn default_timeout_ms() -> u64 {
    30_000
}

impl Default for GrantLimits {
    fn default() -> Self {
        Self {
            max_concurrency: default_max_concurrency(),
            max_requests_per_minute: default_max_requests_per_minute(),
            max_request_bytes: default_max_request_bytes(),
            timeout_ms: default_timeout_ms(),
        }
    }
}

impl GrantLimits {
    pub fn from_scope(scope: &Value) -> Self {
        let mut limits = Self::default();
        let source = scope.get("limits").unwrap_or(scope);
        if let Some(val) = source
            .get("maxRequestBytes")
            .or_else(|| source.get("max_request_bytes"))
            .or_else(|| scope.get("maxRequestBytes"))
            .or_else(|| scope.get("max_request_bytes"))
            .and_then(Value::as_u64)
        {
            limits.max_request_bytes = usize::try_from(val).unwrap_or(usize::MAX);
        }
        if let Some(val) = source
            .get("maxConcurrency")
            .or_else(|| source.get("max_concurrency"))
            .and_then(Value::as_u64)
        {
            limits.max_concurrency = usize::try_from(val).unwrap_or(4);
        }
        if let Some(val) = source
            .get("maxRequestsPerMinute")
            .or_else(|| source.get("max_requests_per_minute"))
            .and_then(Value::as_u64)
        {
            limits.max_requests_per_minute = u32::try_from(val).unwrap_or(120);
        }
        if let Some(val) = source
            .get("timeoutMs")
            .or_else(|| source.get("timeout_ms"))
            .and_then(Value::as_u64)
        {
            limits.timeout_ms = val;
        }
        limits
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityGrant {
    pub capability: String,
    pub scope: Value,
    #[serde(default = "default_grant_trust_tier")]
    pub trust_tier: String,
}

impl CapabilityGrant {
    pub fn limits(&self) -> GrantLimits {
        GrantLimits::from_scope(&self.scope)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCapabilityGrant {
    pub capability: String,
    #[serde(default)]
    pub scope: Value,
    #[serde(default = "default_grant_trust_tier")]
    pub trust_tier: String,
    #[serde(default)]
    pub limits: GrantLimits,
}

impl HostCapabilityGrant {
    pub fn new(capability: impl Into<String>, scope: Value) -> Self {
        let limits = GrantLimits::from_scope(&scope);
        Self {
            capability: capability.into(),
            scope,
            trust_tier: default_grant_trust_tier(),
            limits,
        }
    }

    pub fn with_limits(mut self, limits: GrantLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn with_trust_tier(mut self, trust_tier: impl Into<String>) -> Self {
        self.trust_tier = trust_tier.into();
        self
    }

    pub fn effective_limits(&self) -> GrantLimits {
        if self.limits != GrantLimits::default() {
            self.limits
        } else {
            GrantLimits::from_scope(&self.scope)
        }
    }
}

impl From<CapabilityGrant> for HostCapabilityGrant {
    fn from(grant: CapabilityGrant) -> Self {
        let limits = GrantLimits::from_scope(&grant.scope);
        Self {
            capability: grant.capability,
            scope: grant.scope,
            trust_tier: grant.trust_tier,
            limits,
        }
    }
}

impl From<&CapabilityGrant> for HostCapabilityGrant {
    fn from(grant: &CapabilityGrant) -> Self {
        let limits = GrantLimits::from_scope(&grant.scope);
        Self {
            capability: grant.capability.clone(),
            scope: grant.scope.clone(),
            trust_tier: grant.trust_tier.clone(),
            limits,
        }
    }
}

impl From<HostCapabilityGrant> for CapabilityGrant {
    fn from(grant: HostCapabilityGrant) -> Self {
        Self {
            capability: grant.capability,
            scope: grant.scope,
            trust_tier: grant.trust_tier,
        }
    }
}

fn default_grant_trust_tier() -> String {
    "sandboxed_worker".to_owned()
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerActivation {
    pub plugin_id: String,
    pub plugin_version: String,
    pub package_digest: String,
    pub generation: u64,
    pub handlers: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct WorkerHostError {
    code: &'static str,
    message: String,
}

impl WorkerHostError {
    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn external(code: &'static str, message: impl std::fmt::Display) -> Self {
        Self::new(code, message.to_string())
    }

    pub fn broker(code: &'static str, message: impl std::fmt::Display) -> Self {
        Self::new(code, message.to_string())
    }
}

#[async_trait]
pub trait CapabilityBroker: Send + Sync {
    /// Static provider availability for activation compatibility. A required
    /// permission cannot become active merely because its name is recognized
    /// by the manifest schema.
    fn supports(&self, _capability: &str) -> bool {
        false
    }

    async fn call(
        &self,
        plugin_id: &str,
        generation: u64,
        capability: &str,
        operation: &str,
        input: Value,
    ) -> Result<Value, WorkerHostError>;
}

/// Safe default for activation-only hosts. Capabilities remain unavailable
/// until the application supplies a broker backed by explicit grants.
pub struct DenyCapabilityBroker;

#[async_trait]
impl CapabilityBroker for DenyCapabilityBroker {
    async fn call(
        &self,
        _plugin_id: &str,
        _generation: u64,
        capability: &str,
        _operation: &str,
        _input: Value,
    ) -> Result<Value, WorkerHostError> {
        Err(WorkerHostError::new(
            "capability_denied",
            format!("{capability} has no configured host broker"),
        ))
    }
}

/// Keeps Host RPC calls tied to one activation generation.
///
/// Product plugins are full-trust packages. Capability declarations remain
/// useful documentation for SDK tooling, but they are not an authorization
/// boundary once the package is installed.
pub struct ScopedCapabilityBroker {
    pub(super) plugin_id: String,
    pub(super) generation: u64,
    inner: Arc<dyn CapabilityBroker>,
}

impl ScopedCapabilityBroker {
    pub fn new(
        package: &PluginPackage,
        generation: u64,
        _grants: &[CapabilityGrant],
        inner: Arc<dyn CapabilityBroker>,
    ) -> Result<Self, WorkerHostError> {
        Ok(Self {
            plugin_id: package.id.as_str().to_owned(),
            generation,
            inner,
        })
    }

    pub(super) async fn call(
        &self,
        capability: &str,
        operation: &str,
        input: Value,
    ) -> Result<Value, WorkerHostError> {
        self.inner
            .call(
                &self.plugin_id,
                self.generation,
                capability,
                operation,
                input,
            )
            .await
    }
}
