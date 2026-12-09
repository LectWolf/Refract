use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::protocol::{ExecutionPath, Protocol};

/// Per-protocol probe verification outcome for an upstream account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ProtocolProbeStatus {
    #[default]
    Untested,
    Supported,
    Unsupported {
        reason: String,
    },
}

/// Upstream account endpoint routing: one base URL + optional per-protocol override +
/// explicit protocol capability switches so native-compatible protocols take FastPath.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProtocolEndpointConfig {
    pub base_url: String,
    pub overrides: BTreeMap<Protocol, String>,
    pub enabled_protocols: BTreeSet<Protocol>,
}

impl ProtocolEndpointConfig {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            overrides: BTreeMap::new(),
            enabled_protocols: BTreeSet::new(),
        }
    }

    pub fn with_override(mut self, protocol: Protocol, url: impl Into<String>) -> Self {
        self.overrides.insert(protocol, url.into());
        self
    }

    pub fn with_enabled_protocol(mut self, protocol: Protocol) -> Self {
        self.enabled_protocols.insert(protocol);
        self
    }

    /// Resolves the final request URL for `protocol` without duplicating `/v1` or `/v1beta`.
    pub fn resolve_url(&self, protocol: Protocol, model: Option<&str>, stream: bool) -> String {
        let base = self
            .overrides
            .get(&protocol)
            .map(String::as_str)
            .unwrap_or(&self.base_url)
            .trim_end_matches('/');

        match protocol {
            Protocol::OpenAiChat => ensure_v1_suffix(base, "/chat/completions"),
            Protocol::OpenAiResponses => ensure_v1_suffix(base, "/responses"),
            Protocol::AnthropicMessages => ensure_v1_suffix(base, "/messages"),
            Protocol::OpenAiImage => ensure_v1_suffix(base, "/images/generations"),
            Protocol::GeminiGenAi | Protocol::GeminiImage => {
                let model_name = model.unwrap_or("gemini-2.5-flash");
                let action = if stream && protocol == Protocol::GeminiGenAi {
                    "streamGenerateContent?alt=sse"
                } else {
                    "generateContent"
                };
                if base.contains(":generateContent") || base.contains(":streamGenerateContent") {
                    base.to_string()
                } else if base.ends_with("/v1beta") {
                    format!("{base}/models/{model_name}:{action}")
                } else {
                    format!("{base}/v1beta/models/{model_name}:{action}")
                }
            }
        }
    }

    /// Picks FastPath whenever the upstream account natively enables `ingress`;
    /// otherwise picks the first enabled protocol from `fallback_order` with IrPath.
    pub fn select_upstream_protocol(
        &self,
        ingress: Protocol,
        fallback_order: &[Protocol],
    ) -> Option<(Protocol, ExecutionPath)> {
        if self.enabled_protocols.contains(&ingress) {
            return Some((ingress, ExecutionPath::FastPath));
        }
        fallback_order
            .iter()
            .copied()
            .find(|p| self.enabled_protocols.contains(p))
            .map(|upstream| (upstream, ExecutionPath::IrPath))
    }
}

fn ensure_v1_suffix(base: &str, resource_path: &str) -> String {
    if base.ends_with(resource_path) {
        return base.to_string();
    }
    if base.ends_with("/v1") || base.to_ascii_lowercase().contains("/backend-api/codex") {
        format!("{base}{resource_path}")
    } else {
        format!("{base}/v1{resource_path}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_urls_without_duplicate_v1_segments() {
        let with_v1 = ProtocolEndpointConfig::new("https://api.example.com/v1/");
        assert_eq!(
            with_v1.resolve_url(Protocol::OpenAiChat, None, true),
            "https://api.example.com/v1/chat/completions"
        );
        assert_eq!(
            with_v1.resolve_url(Protocol::OpenAiResponses, None, false),
            "https://api.example.com/v1/responses"
        );
        assert_eq!(
            with_v1.resolve_url(Protocol::AnthropicMessages, None, false),
            "https://api.example.com/v1/messages"
        );

        let root_only = ProtocolEndpointConfig::new("https://api.example.com")
            .with_override(
                Protocol::OpenAiChat,
                "https://custom.example.com/v1/chat/completions",
            );
        assert_eq!(
            root_only.resolve_url(Protocol::AnthropicMessages, None, true),
            "https://api.example.com/v1/messages"
        );
        assert_eq!(
            root_only.resolve_url(Protocol::OpenAiChat, None, false),
            "https://custom.example.com/v1/chat/completions"
        );
        assert_eq!(
            root_only.resolve_url(Protocol::GeminiGenAi, Some("gemini-2.5-pro"), true),
            "https://api.example.com/v1beta/models/gemini-2.5-pro:streamGenerateContent?alt=sse"
        );

        let codex = ProtocolEndpointConfig::new("https://chatgpt.com/backend-api/codex");
        assert_eq!(
            codex.resolve_url(Protocol::OpenAiResponses, None, true),
            "https://chatgpt.com/backend-api/codex/responses"
        );
        assert_eq!(
            codex.resolve_url(Protocol::OpenAiImage, None, false),
            "https://chatgpt.com/backend-api/codex/images/generations"
        );
    }

    #[test]
    fn prefers_fast_path_when_ingress_protocol_is_enabled() {
        let cfg = ProtocolEndpointConfig::new("https://api.example.com")
            .with_enabled_protocol(Protocol::OpenAiChat)
            .with_enabled_protocol(Protocol::AnthropicMessages);

        assert_eq!(
            cfg.select_upstream_protocol(
                Protocol::AnthropicMessages,
                &[Protocol::OpenAiChat, Protocol::OpenAiResponses],
            ),
            Some((Protocol::AnthropicMessages, ExecutionPath::FastPath))
        );
        assert_eq!(
            cfg.select_upstream_protocol(
                Protocol::OpenAiResponses,
                &[Protocol::OpenAiChat, Protocol::AnthropicMessages],
            ),
            Some((Protocol::OpenAiChat, ExecutionPath::IrPath))
        );
    }
}
