use std::{collections::BTreeMap, time::Duration};

use refract_ir::Protocol;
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
    /// Group-level model pattern -> ordered preferred account IDs (Layer 1 pinning).
    #[serde(default)]
    pub model_routing: BTreeMap<String, Vec<String>>,
    /// Optional fallback group ID when requested model/accounts are unavailable.
    #[serde(default)]
    pub fallback_group_id: Option<String>,
}
