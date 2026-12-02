use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Open capability identifier. Unknown values are intentionally preserved so
/// older clients can safely negotiate with newer servers.
#[derive(
    Clone, Debug, Deserialize, Eq, Hash, JsonSchema, Ord, PartialEq, PartialOrd, Serialize, TS,
)]
#[serde(transparent)]
pub struct CapabilityId(String);

impl CapabilityId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Response payload for protocol and feature negotiation.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize, TS)]
pub struct ServerCapabilities {
    pub server_version: String,
    pub protocol_version: String,
    pub minimum_client_version: String,
    pub capabilities: Vec<CapabilityId>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_identity_pubkey: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reachability: Vec<crate::ReachabilityOrigin>,
}

impl ServerCapabilities {
    pub fn supports(&self, capability: &CapabilityId) -> bool {
        self.capabilities.contains(capability)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_identity_pubkey_is_optional_and_roundtrips() {
        let with_key = ServerCapabilities {
            server_version: "0.1.0".to_string(),
            protocol_version: "1.0".to_string(),
            minimum_client_version: "0.1.0".to_string(),
            capabilities: vec![CapabilityId::new("conversation.read")],
            host_id: "host-1".to_string(),
            host_identity_pubkey: Some("abc123pubkey".to_string()),
            reachability: Vec::new(),
        };
        let encoded = serde_json::to_value(&with_key).expect("serialize");
        assert_eq!(encoded["host_identity_pubkey"], "abc123pubkey");
        let decoded: ServerCapabilities = serde_json::from_value(encoded).expect("deserialize");
        assert_eq!(decoded, with_key);

        let without_key = ServerCapabilities {
            host_identity_pubkey: None,
            ..with_key
        };
        let encoded_none = serde_json::to_value(&without_key).expect("serialize");
        assert!(encoded_none.get("host_identity_pubkey").is_none());
    }
}

