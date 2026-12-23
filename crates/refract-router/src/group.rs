use std::{collections::BTreeMap, time::Duration};

use refract_ir::{EndpointKind, Protocol};
use serde::{Deserialize, Serialize};

/// Logical vendor/category grouping shown in admin & user billing.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupCategory {
    OpenAi,
    Claude,
    Gemini,
    DeepSeek,
    Custom(String),
}

/// Group visibility: Public is open to all users; Exclusive requires explicit per-user authorization.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupVisibility {
    #[default]
    Public,
    Exclusive,
}

impl GroupConfig {
    pub fn allows_all_models(&self) -> bool {
        (!self.restrict_models && self.supported_models.is_empty())
            || self.supported_models.iter().any(|model| model.trim() == "*")
    }

    pub fn supports_model(&self, model: &str) -> bool {
        self.allows_all_models()
            || self.supported_models.iter().any(|pattern| crate::pool::matches_model_pattern(pattern, model))
            || self.mapped_model(model).is_some()
    }

    /// Endpoint allowlist for a model, or `None` when the group declares none.
    pub fn model_endpoint_policy(&self, model: &str) -> Option<&[EndpointKind]> {
        if self.model_endpoints.is_empty() {
            return None;
        }
        crate::pool::resolve_wildcard_map(&self.model_endpoints, model)
            .map(Vec::as_slice)
    }

    /// Explicit policy when declared, otherwise the endpoint family inferred from
    /// the model id (embedding models are embedding-only without any config).
    pub fn effective_model_endpoints(&self, model: &str) -> Option<Vec<EndpointKind>> {
        if let Some(explicit) = self.model_endpoint_policy(model) {
            return Some(explicit.to_vec());
        }
        EndpointKind::infer_model_kind(model)
            .or_else(|| self.mapped_model(model).and_then(EndpointKind::infer_model_kind))
            .map(|kind| vec![kind])
    }

    pub fn advertises_embeddings(&self, model: &str) -> bool {
        self.effective_model_endpoints(model)
            .is_some_and(|allowed| allowed.contains(&EndpointKind::Embeddings))
    }

    /// Whether `kind` may be served for `model`. Undeclared chat models stay open so
    /// adding one restriction never silently locks the rest of the group.
    pub fn allows_endpoint(&self, model: &str, kind: EndpointKind) -> bool {
        self.effective_model_endpoints(model)
            .is_none_or(|allowed| allowed.contains(&kind))
    }

    pub fn mapped_model(&self, model: &str) -> Option<&str> {
        crate::pool::resolve_wildcard_map(&self.model_mapping, model).map(String::as_str)
    }
}

/// Step-backoff active probe schedule for failed Primary accounts (auto-failback).
/// Default: first probe at 5 minutes (300s), then every 10 minutes (600s) continuously.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailbackPolicy {
    pub intervals_secs: Vec<u64>,
}

impl Default for FailbackPolicy {
    fn default() -> Self {
        Self {
            intervals_secs: vec![300, 600],
        }
    }
}

impl FailbackPolicy {
    pub fn interval_for_attempt(&self, attempt: u32) -> Duration {
        if self.intervals_secs.is_empty() {
            return Duration::from_secs(600);
        }
        let idx = (attempt as usize).min(self.intervals_secs.len() - 1);
        Duration::from_secs(self.intervals_secs[idx])
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebToolChannels {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub responses: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeepSeekChatCompatibility {
    pub enabled: bool,
    pub reference_fingerprints: BTreeMap<String, String>,
}

impl DeepSeekChatCompatibility {
    pub fn is_default(&self) -> bool {
        !self.enabled && self.reference_fingerprints.is_empty()
    }
}

impl WebToolChannels {
    fn is_empty(&self) -> bool {
        self.search.is_none() && self.fetch.is_none() && !self.responses
    }
}

/// Routing group configuration combining multiple Primary/Backup upstream accounts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupConfig {
    pub id: String,
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub category: GroupCategory,
    /// Rate multiplier in basis points (10000 = 1.000x, 0 = free).
    pub rate_multiplier_bps: u32,
    pub supported_models: Vec<String>,
    #[serde(default)]
    pub restrict_models: bool,
    pub fallback_protocols: Vec<Protocol>,
    #[serde(default)]
    pub failback_policy: FailbackPolicy,
    #[serde(default)]
    pub visibility: GroupVisibility,
    /// Minimum required profit margin in basis points (e.g. 1500 = 15%, 0 = disabled).
    #[serde(default)]
    pub min_profit_margin_bps: u32,
    /// Group-level client model -> upstream model alias map.
    #[serde(default)]
    pub model_mapping: BTreeMap<String, String>,
    #[serde(default)]
    pub system_prompt_enabled: bool,
    #[serde(default)]
    pub system_prompt: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub sort_order: i32,
    /// Optional per-call web_search price override in nano-CNY (`Some(0)` = free, `None` = model/default).
    #[serde(default)]
    pub web_search_price_per_call_nano: Option<i64>,
    /// Flat Fetch base price. Unset uses the effective search base price.
    #[serde(default)]
    pub web_fetch_price_per_call_nano: Option<i64>,
    #[serde(default, skip_serializing_if = "WebToolChannels::is_empty")]
    pub web_tool_channels: WebToolChannels,
    #[serde(default, skip_serializing_if = "DeepSeekChatCompatibility::is_default")]
    pub deepseek_chat_compatibility: DeepSeekChatCompatibility,
    /// Group-level model pattern -> ordered preferred account IDs (Layer 1 pinning).
    #[serde(default)]
    pub model_routing: BTreeMap<String, Vec<String>>,
    /// Optional fallback group ID when requested model/accounts are unavailable.
    #[serde(default)]
    pub fallback_group_id: Option<String>,
    /// Per-model endpoint allowlist (model pattern -> allowed [`EndpointKind`]s).
    /// Empty = unrestricted; a matching pattern restricts that model to the listed
    /// endpoints (`text-embedding-*: [embeddings]` means "embeddings only").
    #[serde(default)]
    pub model_endpoints: BTreeMap<String, Vec<EndpointKind>>,
}


#[cfg(test)]
mod tests {
    use super::*;
    use refract_ir::EndpointKind;

    fn group_with(policy: &[(&str, &[EndpointKind])]) -> GroupConfig {
        GroupConfig {
            id: "g".into(),
            slug: "g".into(),
            name: "g".into(),
            description: String::new(),
            category: GroupCategory::OpenAi,
            rate_multiplier_bps: 10_000,
            supported_models: vec!["*".into()],
            restrict_models: false,
            fallback_protocols: vec![Protocol::OpenAiChat],
            failback_policy: FailbackPolicy::default(),
            visibility: GroupVisibility::default(),
            min_profit_margin_bps: 0,
            model_mapping: Default::default(),
            system_prompt_enabled: false,
            system_prompt: String::new(),
            enabled: true,
            sort_order: 0,
            web_search_price_per_call_nano: None,
            web_fetch_price_per_call_nano: None,
            web_tool_channels: Default::default(),
            deepseek_chat_compatibility: Default::default(),
            model_routing: Default::default(),
            fallback_group_id: None,
            model_endpoints: policy
                .iter()
                .map(|(pattern, kinds)| (pattern.to_string(), kinds.to_vec()))
                .collect(),
        }
    }

    #[test]
    fn endpoint_policy_is_open_until_a_model_is_declared() {
        let open = group_with(&[]);
        // No config needed: the model id already says it is an embedding model.
        assert!(open.advertises_embeddings("text-embedding-3-small"));
        assert!(!open.allows_endpoint("text-embedding-3-small", EndpointKind::Chat));
        assert!(!open.advertises_embeddings("meta/muse-ember-1.1:free"));
        assert!(open.allows_endpoint("meta/muse-ember-1.1:free", EndpointKind::Chat));
        assert!(open.allows_endpoint("meta/muse-ember-1.1:free", EndpointKind::Responses));
        assert!(open.allows_endpoint("gpt-5.1", EndpointKind::Chat));

        // Declaring an endpoint for one model must not lock the rest of the group.
        let restricted = group_with(&[("provider/custom-vector*", &[EndpointKind::Embeddings])]);
        assert!(restricted.allows_endpoint("provider/custom-vector-1", EndpointKind::Embeddings));
        assert!(!restricted.allows_endpoint("provider/custom-vector-1", EndpointKind::Chat));
        assert!(restricted.allows_endpoint("gpt-5.1", EndpointKind::Chat));
    }

    #[test]
    fn endpoint_policy_uses_the_most_specific_pattern() {
        let group = group_with(&[
            ("provider/*", &[EndpointKind::Chat]),
            ("provider/custom-vector*", &[EndpointKind::Embeddings]),
        ]);
        assert_eq!(
            group.model_endpoint_policy("provider/custom-vector-1"),
            Some([EndpointKind::Embeddings].as_slice())
        );
        assert_eq!(
            group.model_endpoint_policy("provider/other"),
            Some([EndpointKind::Chat].as_slice())
        );
        assert!(!group.allows_endpoint("provider/other", EndpointKind::Embeddings));
    }
}
