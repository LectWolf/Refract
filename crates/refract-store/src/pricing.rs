use std::collections::{BTreeMap, HashMap};

use refract_ir::{CanonicalError, ImageOperation, NormalizedUsage};
use serde::{Deserialize, Serialize};

/// 1 CNY = 1,000,000,000 nano-CNY for exact integer billing without floating-point drift.
pub const NANO_PER_CNY: i64 = 1_000_000_000;
pub const BPS_DENOMINATOR: i128 = 10_000;

pub fn cny_to_nano(cny: f64) -> i64 {
    (cny * (NANO_PER_CNY as f64)).round() as i64
}

pub fn nano_to_cny_string(nano: i64) -> String {
    let sign = if nano < 0 { "-" } else { "" };
    let abs = nano.unsigned_abs();
    let yuan = abs / (NANO_PER_CNY as u64);
    let frac = (abs % (NANO_PER_CNY as u64)) / 1000; // 6 decimal places (micro-CNY)
    format!("{sign}{yuan}.{frac:06}")
}

/// Token prices in nano-CNY per 1,000,000 tokens.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TokenPriceCny {
    pub input_per_m_nano: i64,
    pub cache_read_per_m_nano: i64,
    pub cache_write_5m_per_m_nano: i64,
    pub cache_write_1h_per_m_nano: i64,
    pub output_per_m_nano: i64,
    pub reasoning_per_m_nano: Option<i64>,
}

impl TokenPriceCny {
    pub fn from_cny_per_million(
        input_cny: f64,
        cache_read_cny: f64,
        cache_write_5m_cny: f64,
        cache_write_1h_cny: f64,
        output_cny: f64,
        reasoning_cny: Option<f64>,
    ) -> Self {
        Self {
            input_per_m_nano: cny_to_nano(input_cny),
            cache_read_per_m_nano: cny_to_nano(cache_read_cny),
            cache_write_5m_per_m_nano: cny_to_nano(cache_write_5m_cny),
            cache_write_1h_per_m_nano: cny_to_nano(cache_write_1h_cny),
            output_per_m_nano: cny_to_nano(output_cny),
            reasoning_per_m_nano: reasoning_cny.map(cny_to_nano),
        }
    }
}

/// Per-image prices in nano-CNY, supporting optional `"size:quality"`, `"size"`, `"quality"`,
/// and img2img reference-image count overrides/surcharges.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImagePriceCny {
    pub default_per_image_nano: i64,
    pub tier_overrides: BTreeMap<String, i64>,
    /// Reference image count tiered overrides (output image unit price in nano-CNY).
    /// Key is reference image count (1, 2, 3, ...). When `ref_image_count > 0`, matches
    /// the exact key or highest key `<= ref_image_count`.
    #[serde(default)]
    pub ref_image_overrides: BTreeMap<u32, i64>,
    /// Extra surcharge per reference image (nano-CNY per reference image per output image).
    #[serde(default)]
    pub extra_per_ref_image_nano: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_operation: Option<ImageOperation>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub strict_resolution: bool,
}

/// Classify an image size or tier hint (e.g. `"1024x1024"`, `"1536x1024"`, `"2K"`)
/// into standardized resolution billing tiers.
pub fn classify_image_resolution_tier(size: &str) -> Option<&'static str> {
    let s = size.trim().to_ascii_lowercase();
    if s.is_empty() || s == "auto" {
        return None;
    }
    match s.as_str() {
        "1k" => return Some("1k"),
        "1.5k" => return Some("1.5k"),
        "2k" => return Some("2k"),
        "3k" => return Some("3k"),
        "4k" => return Some("4k"),
        _ => {}
    }
    if let Some((w_str, h_str)) = s.split_once('x')
        && let (Ok(w), Ok(h)) = (w_str.trim().parse::<u32>(), h_str.trim().parse::<u32>())
        && w > 0
        && h > 0
    {
        let max_dim = w.max(h);
        return Some(if max_dim <= 1200 {
            "1k"
        } else if max_dim <= 1792 {
            "1.5k"
        } else if max_dim <= 2560 {
            "2k"
        } else if max_dim <= 3072 {
            "3k"
        } else {
            "4k"
        });
    }
    None
}

impl ImagePriceCny {
    pub fn from_cny(default_cny: f64) -> Self {
        Self {
            default_per_image_nano: cny_to_nano(default_cny),
            ..Self::default()
        }
    }

    pub fn with_override(mut self, tier_key: impl Into<String>, cny: f64) -> Self {
        self.tier_overrides
            .insert(tier_key.into(), cny_to_nano(cny));
        self
    }

    pub fn with_ref_override(mut self, ref_count: u32, cny: f64) -> Self {
        self.ref_image_overrides.insert(ref_count, cny_to_nano(cny));
        self
    }

    pub fn with_extra_per_ref_cny(mut self, cny: f64) -> Self {
        self.extra_per_ref_image_nano = cny_to_nano(cny);
        self
    }

    pub fn price_per_image_nano(&self, size: Option<&str>, quality: Option<&str>) -> i64 {
        if let (Some(s), Some(q)) = (size, quality) {
            let key = format!("{s}:{q}");
            if let Some(&p) = self.tier_overrides.get(&key) {
                return p;
            }
        }
        if let Some(s) = size
            && let Some(&p) = self.tier_overrides.get(s)
        {
            return p;
        }
        if let Some(s) = size
            && let Some(tier) = classify_image_resolution_tier(s)
            && let Some(p) = self.resolution_price(tier).or_else(|| {
                // Existing rules priced 2561–3072 px images at the 4K tier.
                (tier == "3k" && !self.strict_resolution).then(|| self.resolution_price("4k")).flatten()
            })
        {
            return p;
        }
        if let Some(q) = quality
            && let Some(&p) = self.tier_overrides.get(q)
        {
            return p;
        }
        self.default_per_image_nano
    }

    pub fn resolution_price(&self, tier: &str) -> Option<i64> {
        self.tier_overrides.get(tier).or_else(|| self.tier_overrides.get(&tier.to_ascii_uppercase())).copied()
    }

    pub fn price_per_image_nano_with_refs(
        &self,
        size: Option<&str>,
        quality: Option<&str>,
        ref_image_count: u32,
    ) -> i64 {
        let base = self.price_per_image_nano(size, quality);
        if ref_image_count == 0 {
            return base;
        }
        if let Some((&matched_k, &tier_price)) =
            self.ref_image_overrides.range(..=ref_image_count).next_back()
        {
            let overflow = ref_image_count.saturating_sub(matched_k);
            tier_price.saturating_add(i64::from(overflow).saturating_mul(self.extra_per_ref_image_nano))
        } else {
            base.saturating_add(
                i64::from(ref_image_count).saturating_mul(self.extra_per_ref_image_nano),
            )
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PricingMode {
    PerToken(TokenPriceCny),
    PerImage(ImagePriceCny),
    Hybrid {
        token: TokenPriceCny,
        image: ImagePriceCny,
    },
}

impl PricingMode {
    pub fn image_price(&self) -> Option<&ImagePriceCny> {
        match self {
            Self::PerImage(image) | Self::Hybrid { image, .. } => Some(image),
            Self::PerToken(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimeWindowMultiplier {
    pub label: String,
    pub start_hour: u8,
    pub end_hour: u8,
    pub multiplier_bps: u32,
    pub weekdays_only: bool,
}

impl Default for TimeWindowMultiplier {
    fn default() -> Self {
        Self {
            label: String::new(),
            start_hour: 0,
            end_hour: 24,
            multiplier_bps: 10_000,
            weekdays_only: false,
        }
    }
}

impl TimeWindowMultiplier {
    /// Checks whether Beijing time (UTC+8) hour `0..23` falls into this window.
    /// Supports overnight wrap-around when `start_hour > end_hour`.
    pub fn matches_bj_hour(&self, bj_hour: u8) -> bool {
        if self.start_hour < self.end_hour {
            bj_hour >= self.start_hour && bj_hour < self.end_hour
        } else if self.start_hour > self.end_hour {
            bj_hour >= self.start_hour || bj_hour < self.end_hour
        } else {
            true
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextLengthTier {
    pub min_prompt_tokens: u64,
    pub token_price: TokenPriceCny,
}

fn default_price_usage_scope() -> String {
    "both".to_string()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OriginalPriceCurrency {
    #[default]
    Cny,
    Usd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OriginalPriceDisplay {
    pub currency: OriginalPriceCurrency,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelPriceRule {
    #[serde(default)]
    pub id: String,
    pub model_id: String,
    #[serde(default)]
    pub name: String,
    pub enabled: bool,
    pub mode: PricingMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_price_display: Option<OriginalPriceDisplay>,
    #[serde(default)]
    pub model_aliases: Vec<String>,
    #[serde(default)]
    pub group_ids: Vec<String>,
    #[serde(default = "default_price_usage_scope")]
    pub usage_scope: String,
    #[serde(default)]
    pub account_ids: Vec<String>,
    #[serde(default)]
    pub time_windows: Vec<TimeWindowMultiplier>,
    #[serde(default)]
    pub context_tiers: Vec<ContextLengthTier>,
    /// Per-call web search fee in nano-CNY. `Some(0)` is free. `None` uses the applicable fallback.
    #[serde(default)]
    pub web_search_price_per_call_nano: Option<i64>,
    /// Fast (`priority`) service tier multiplier in basis points. `None` uses the standard rate.
    #[serde(default)]
    pub priority_tier_multiplier_bps: Option<u32>,
    /// Ultra Fast multiplier. Unset keeps the standard rate.
    #[serde(default)]
    pub ultrafast_tier_multiplier_bps: Option<u32>,
    /// Flex service tier multiplier in basis points. `None` uses the standard rate.
    #[serde(default)]
    pub flex_tier_multiplier_bps: Option<u32>,
}

impl ModelPriceRule {
    pub fn effective_key(&self) -> String {
        let trimmed = self.id.trim();
        if !trimmed.is_empty() {
            trimmed.to_string()
        } else {
            self.model_id.trim().to_string()
        }
    }

    pub fn matches_model(&self, model: &str) -> bool {
        let match_pat = |pat: &str| -> bool {
            let p = pat.trim();
            if p == "*" {
                return true;
            }
            if let Some(prefix) = p.strip_suffix('*') {
                return !prefix.is_empty() && model.starts_with(prefix);
            }
            p == model
        };
        match_pat(&self.model_id) || self.model_aliases.iter().any(|a| match_pat(a))
    }

    pub fn applies_to_user(&self) -> bool {
        self.usage_scope.trim() != "upstream"
    }

    pub fn applies_to_upstream(&self) -> bool {
        self.usage_scope.trim() != "user"
    }

    pub fn all_model_ids(&self) -> Vec<&str> {
        let mut ids = Vec::with_capacity(1 + self.model_aliases.len());
        let primary = self.model_id.trim();
        if !primary.is_empty() {
            ids.push(primary);
        }
        for alias in &self.model_aliases {
            let trimmed = alias.trim();
            if !trimmed.is_empty() && !ids.contains(&trimmed) {
                ids.push(trimmed);
            }
        }
        ids
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostBreakdown {
    #[serde(default)]
    pub billing_service_tier: Option<String>,
    #[serde(default = "default_time_multiplier_bps")]
    pub service_tier_multiplier_bps: u32,
    pub base_nano_cny: i64,
    #[serde(default = "default_time_multiplier_bps")]
    pub time_multiplier_bps: u32,
    pub group_multiplier_bps: u32,
    pub user_multiplier_bps: u32,
    pub total_nano_cny: i64,
    pub input_nano_cny: i64,
    pub cache_read_nano_cny: i64,
    pub cache_write_nano_cny: i64,
    pub output_nano_cny: i64,
    pub image_nano_cny: i64,
    #[serde(default)]
    pub web_search_calls: u32,
    #[serde(default)]
    pub web_search_nano_cny: i64,
    #[serde(default)]
    pub web_fetch_calls: u32,
    #[serde(default)]
    pub web_fetch_nano_cny: i64,
    #[serde(default)]
    pub standalone_search_nano_cny: i64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub reward_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub reward_discount_nano_cny: i64,
}

fn is_zero_u64(value: &u64) -> bool { *value == 0 }
fn is_zero_i64(value: &i64) -> bool { *value == 0 }

impl CostBreakdown {
    /// Prorate the settled token charge while retaining per-call tool and image charges.
    pub fn apply_reward(&mut self, covered_tokens: u64, total_tokens: u64) {
        if total_tokens == 0 || covered_tokens == 0 || self.reward_tokens > 0 { return; }
        let covered_tokens = covered_tokens.min(total_tokens);
        let token_subtotal = i128::from(self.input_nano_cny) + i128::from(self.cache_read_nano_cny)
            + i128::from(self.cache_write_nano_cny) + i128::from(self.output_nano_cny);
        let scaled = |value: i128, bps: u32| (value * i128::from(bps) + 5_000) / 10_000;
        let token_price = (scaled(scaled(token_subtotal, self.service_tier_multiplier_bps), self.time_multiplier_bps)
            * i128::from(self.group_multiplier_bps) * i128::from(self.user_multiplier_bps)
            + 50_000_000) / 100_000_000;
        let token_price = token_price.clamp(0, i128::from(self.total_nano_cny.max(0)));
        let rounded = (token_price * i128::from(covered_tokens) + i128::from(total_tokens) / 2)
            / i128::from(total_tokens);
        self.reward_tokens = covered_tokens;
        self.reward_discount_nano_cny = rounded as i64;
        self.total_nano_cny -= self.reward_discount_nano_cny;
    }

    /// Estimates the settled charge for a raw pricing component after service tier,
    /// time, group and user multipliers. Search is independent of the service tier.
    pub fn settled_component_nano(&self, component: f64) -> Option<f64> {
        if self.total_nano_cny == 0 {
            return Some(0.0);
        }
        let subtotal = self.token_subtotal_nano() + self.image_nano_cny as f64;
        if subtotal <= 0.0 || self.base_nano_cny <= 0 {
            return None;
        }
        let base = self.base_nano_cny as f64;
        let search = (self.web_search_nano_cny.saturating_sub(self.standalone_search_nano_cny) as f64 * f64::from(self.time_multiplier_bps)
            / BPS_DENOMINATOR as f64)
            .round();
        let flat = self.standalone_search_nano_cny.saturating_add(self.web_fetch_nano_cny) as f64;
        Some((self.total_nano_cny as f64 - flat).max(0.0) * ((base - search).max(0.0) / base) * (component / subtotal))
    }

    fn token_subtotal_nano(&self) -> f64 {
        self.input_nano_cny as f64
            + self.cache_read_nano_cny as f64
            + self.cache_write_nano_cny as f64
            + self.output_nano_cny as f64
    }

    /// Legacy logs can contribute when their entire charge is attributable to text tokens.
    pub fn settled_token_nano(&self, has_images: bool, has_search: bool) -> Option<f64> {
        if self.total_nano_cny <= 0 {
            return None;
        }
        if !has_images && !has_search && self.image_nano_cny == 0
            && self.web_search_nano_cny == 0 && self.web_fetch_nano_cny == 0 {
            return Some(self.total_nano_cny as f64);
        }
        self.settled_component_nano(self.token_subtotal_nano())
            .filter(|charge| *charge > 0.0)
    }
}

fn default_time_multiplier_bps() -> u32 {
    10_000
}

/// Global CNY model price catalog.
/// Hard rule: models without an enabled rule are rejected (403 ModelPriceNotConfigured); 0 CNY must be explicit.
#[derive(Debug, Clone, Default)]
pub struct PricingCatalog {
    rules: HashMap<String, ModelPriceRule>,
}

#[derive(Clone, Copy)]
pub enum WebCallPrice {
    ModelDefault,
    Fallback(i64),
    Override(i64),
}

pub const DEFAULT_NATIVE_WEB_CALL_PRICE_NANO: i64 = 10_000_000;

impl PricingCatalog {
    pub fn rule_by_id(&self, id: &str) -> Option<&ModelPriceRule> {
        self.rules.get(id)
    }

    pub fn has_usd_original_price(&self) -> bool {
        self.rules.values().any(|rule| rule.enabled && rule.applies_to_user()
            && rule.original_price_display.is_some_and(|display| display.currency == OriginalPriceCurrency::Usd))
    }

    pub fn upsert(&mut self, mut rule: ModelPriceRule) {
        rule.usage_scope = match rule.usage_scope.trim() {
            "user" => "user".to_string(),
            "upstream" => "upstream".to_string(),
            _ => "both".to_string(),
        };
        let key = rule.effective_key();
        rule.id = key.clone();
        self.rules.insert(key, rule);
    }

    pub fn remove(&mut self, key_or_model_id: &str) -> Option<ModelPriceRule> {
        if let Some(removed) = self.rules.remove(key_or_model_id) {
            return Some(removed);
        }
        let target_key = self
            .rules
            .iter()
            .find(|(_, r)| r.model_id == key_or_model_id)
            .map(|(k, _)| k.clone())?;
        self.rules.remove(&target_key)
    }

    pub fn list_rules(&self) -> Vec<ModelPriceRule> {
        let mut items: Vec<ModelPriceRule> = self.rules.values().cloned().collect();
        items.sort_by(|a, b| {
            a.model_id
                .cmp(&b.model_id)
                .then_with(|| a.effective_key().cmp(&b.effective_key()))
        });
        items
    }

    fn pick_preferred_candidate<'a>(
        candidates: &[&'a ModelPriceRule],
        model: &str,
    ) -> Option<&'a ModelPriceRule> {
        candidates
            .iter()
            .copied()
            .find(|r| r.model_id.trim() == model)
            .or_else(|| candidates.first().copied())
    }

    /// Resolves the billing rule for user-facing charging (ignoring upstream-only rules).
    /// When `group_id` is `Some`, prefers group-specific rules before falling back to global rules.
    /// When `group_id` is `None` (pre-route gate / catalog check), prefers global rules first and
    /// accepts any enabled user-applicable rule so group-scoped models remain accessible.
    pub fn resolve_user_rule(
        &self,
        model: &str,
        group_id: Option<&str>,
    ) -> Result<&ModelPriceRule, CanonicalError> {
        let user_candidates: Vec<&ModelPriceRule> = self
            .rules
            .values()
            .filter(|r| r.enabled && r.applies_to_user() && r.matches_model(model))
            .collect();
        if let Some(gid) = group_id {
            let scoped: Vec<&ModelPriceRule> = user_candidates
                .iter()
                .copied()
                .filter(|r| !r.group_ids.is_empty() && r.group_ids.iter().any(|g| g == gid))
                .collect();
            if let Some(hit) = Self::pick_preferred_candidate(&scoped, model) {
                return Ok(hit);
            }
            let global: Vec<&ModelPriceRule> = user_candidates
                .iter()
                .copied()
                .filter(|r| r.group_ids.is_empty())
                .collect();
            if let Some(hit) = Self::pick_preferred_candidate(&global, model) {
                return Ok(hit);
            }
            return Err(CanonicalError::model_price_not_configured(model));
        }

        let global: Vec<&ModelPriceRule> = user_candidates
            .iter()
            .copied()
            .filter(|r| r.group_ids.is_empty())
            .collect();
        if let Some(hit) = Self::pick_preferred_candidate(&global, model) {
            return Ok(hit);
        }
        if let Some(hit) = Self::pick_preferred_candidate(&user_candidates, model) {
            return Ok(hit);
        }
        Err(CanonicalError::model_price_not_configured(model))
    }

    pub fn require_rule(&self, model: &str) -> Result<&ModelPriceRule, CanonicalError> {
        self.resolve_user_rule(model, None)
    }

    /// Resolves the upstream cost rule: prefers rules bound to `account_id`, then rules for
    /// `group_id`, then global upstream/both rules, and finally falls back to the user rule.
    pub fn resolve_upstream_rule(
        &self,
        model: &str,
        account_id: Option<&str>,
        group_id: Option<&str>,
    ) -> Option<&ModelPriceRule> {
        let up_candidates: Vec<&ModelPriceRule> = self
            .rules
            .values()
            .filter(|r| r.enabled && r.applies_to_upstream() && r.matches_model(model))
            .collect();
        if let Some(aid) = account_id {
            let acc_scoped: Vec<&ModelPriceRule> = up_candidates
                .iter()
                .copied()
                .filter(|r| {
                    r.account_ids.iter().any(|a| a == aid)
                        && (r.group_ids.is_empty()
                            || group_id.is_some_and(|gid| r.group_ids.iter().any(|g| g == gid)))
                })
                .collect();
            if let Some(hit) = Self::pick_preferred_candidate(&acc_scoped, model) {
                return Some(hit);
            }
        }
        if let Some(gid) = group_id {
            let grp_scoped: Vec<&ModelPriceRule> = up_candidates
                .iter()
                .copied()
                .filter(|r| {
                    r.account_ids.is_empty() && r.group_ids.iter().any(|g| g == gid)
                })
                .collect();
            if let Some(hit) = Self::pick_preferred_candidate(&grp_scoped, model) {
                return Some(hit);
            }
        }
        let global: Vec<&ModelPriceRule> = up_candidates
            .iter()
            .copied()
            .filter(|r| r.account_ids.is_empty() && r.group_ids.is_empty())
            .collect();
        if let Some(hit) = Self::pick_preferred_candidate(&global, model) {
            return Some(hit);
        }
        self.resolve_user_rule(model, group_id).ok()
    }

    pub fn calculate_cost(
        &self,
        model: &str,
        usage: &NormalizedUsage,
        group_multiplier_bps: u32,
        user_multiplier_bps: u32,
    ) -> Result<CostBreakdown, CanonicalError> {
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        self.calculate_cost_at(
            model,
            usage,
            group_multiplier_bps,
            user_multiplier_bps,
            now_secs,
        )
    }

    pub fn calculate_cost_for_group(
        &self,
        model: &str,
        usage: &NormalizedUsage,
        group_id: Option<&str>,
        group_multiplier_bps: u32,
        user_multiplier_bps: u32,
    ) -> Result<CostBreakdown, CanonicalError> {
        self.calculate_cost_for_group_with_search(
            model,
            usage,
            group_id,
            None,
            group_multiplier_bps,
            user_multiplier_bps,
        )
    }

    pub fn calculate_cost_for_group_with_search(
        &self,
        model: &str,
        usage: &NormalizedUsage,
        group_id: Option<&str>,
        group_search_price_nano: Option<i64>,
        group_multiplier_bps: u32,
        user_multiplier_bps: u32,
    ) -> Result<CostBreakdown, CanonicalError> {
        self.calculate_cost_for_group_with_web_price(
            model, usage, group_id,
            group_search_price_nano.map_or(WebCallPrice::ModelDefault, WebCallPrice::Fallback),
            group_multiplier_bps, user_multiplier_bps,
        )
    }

    pub fn calculate_cost_for_group_with_web_price(
        &self,
        model: &str,
        usage: &NormalizedUsage,
        group_id: Option<&str>,
        web_price: WebCallPrice,
        group_multiplier_bps: u32,
        user_multiplier_bps: u32,
    ) -> Result<CostBreakdown, CanonicalError> {
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let rule = self.resolve_user_rule(model, group_id)?;
        let override_price = match web_price {
            WebCallPrice::Override(price) => Some(price),
            WebCallPrice::Fallback(price) if rule.web_search_price_per_call_nano.is_none() => Some(price),
            _ => None,
        };
        if let Some(override_price) = override_price {
            let mut effective_rule = rule.clone();
            effective_rule.web_search_price_per_call_nano = Some(override_price);
            return Ok(Self::calculate_cost_for_rule(
                &effective_rule,
                usage,
                group_multiplier_bps,
                user_multiplier_bps,
                now_secs,
            ));
        }
        Ok(Self::calculate_cost_for_rule(
            rule,
            usage,
            group_multiplier_bps,
            user_multiplier_bps,
            now_secs,
        ))
    }

    pub fn calculate_upstream_cost(
        &self,
        model: &str,
        usage: &NormalizedUsage,
        account_id: Option<&str>,
        group_id: Option<&str>,
        account_cost_mult_bps: u32,
        native_web_tool: bool,
    ) -> Option<i64> {
        let rule = self.resolve_upstream_rule(model, account_id, group_id)?;
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let default_rule = (native_web_tool && rule.web_search_price_per_call_nano.is_none()).then(|| {
            let mut rule = rule.clone();
            rule.web_search_price_per_call_nano = Some(DEFAULT_NATIVE_WEB_CALL_PRICE_NANO);
            rule
        });
        let bd = Self::calculate_cost_for_rule(default_rule.as_ref().unwrap_or(rule), usage, 10_000, 10_000, now_secs);
        let scaled =
            (i128::from(bd.base_nano_cny) * i128::from(account_cost_mult_bps) + 5_000) / 10_000;
        Some(scaled as i64)
    }

    pub fn calculate_cost_at(
        &self,
        model: &str,
        usage: &NormalizedUsage,
        group_multiplier_bps: u32,
        user_multiplier_bps: u32,
        utc_timestamp_secs: i64,
    ) -> Result<CostBreakdown, CanonicalError> {
        let rule = self.require_rule(model)?;
        Ok(Self::calculate_cost_for_rule(
            rule,
            usage,
            group_multiplier_bps,
            user_multiplier_bps,
            utc_timestamp_secs,
        ))
    }

    pub fn calculate_cost_for_rule(
        rule: &ModelPriceRule,
        usage: &NormalizedUsage,
        group_multiplier_bps: u32,
        user_multiplier_bps: u32,
        utc_timestamp_secs: i64,
    ) -> CostBreakdown {
        let mut input_nano: i128 = 0;
        let mut cache_read_nano: i128 = 0;
        let mut cache_write_nano: i128 = 0;
        let mut output_nano: i128 = 0;
        let mut image_nano: i128 = 0;

        let prompt_tokens = usage
            .uncached_input_tokens
            .saturating_add(usage.cache_read_tokens)
            .saturating_add(usage.cache_write_5m_tokens)
            .saturating_add(usage.cache_write_1h_tokens);

        let resolve_token_price = select_context_token_price;

        match &rule.mode {
            PricingMode::PerToken(tp) => {
                let effective = resolve_token_price(tp, &rule.context_tiers, prompt_tokens);
                calc_token_components(
                    effective,
                    usage,
                    &mut input_nano,
                    &mut cache_read_nano,
                    &mut cache_write_nano,
                    &mut output_nano,
                );
            }
            PricingMode::PerImage(ip) => {
                image_nano = calc_image_component(ip, usage);
            }
            PricingMode::Hybrid { token, image } => {
                let effective = resolve_token_price(token, &rule.context_tiers, prompt_tokens);
                calc_token_components(
                    effective,
                    usage,
                    &mut input_nano,
                    &mut cache_read_nano,
                    &mut cache_write_nano,
                    &mut output_nano,
                );
                image_nano = calc_image_component(image, usage);
            }
        }

        let raw_token_and_image =
            input_nano + cache_read_nano + cache_write_nano + output_nano + image_nano;

        // Apply optional service tier multiplier (`priority` / `flex`) to token+image cost.
        let tier_bps: i128 = match usage.service_tier.as_deref().map(str::trim) {
            Some(t) if t.eq_ignore_ascii_case("priority") || t.eq_ignore_ascii_case("fast") => {
                i128::from(rule.priority_tier_multiplier_bps.unwrap_or(10_000))
            }
            Some(t) if t.eq_ignore_ascii_case("ultrafast") => {
                i128::from(rule.ultrafast_tier_multiplier_bps.unwrap_or(10_000))
            }
            Some(t) if t.eq_ignore_ascii_case("flex") => {
                i128::from(rule.flex_tier_multiplier_bps.unwrap_or(10_000))
            }
            _ => 10_000,
        };
        let tier_adjusted = if tier_bps == 10_000 {
            raw_token_and_image
        } else {
            (raw_token_and_image * tier_bps + (BPS_DENOMINATOR / 2)) / BPS_DENOMINATOR
        };

        let search_unit_nano = rule.web_search_price_per_call_nano.unwrap_or(0);
        let web_search_nano = if usage.web_search_calls > 0 && search_unit_nano > 0 {
            i128::from(usage.web_search_calls) * i128::from(search_unit_nano)
        } else {
            0
        };

        let raw_base = tier_adjusted + web_search_nano;
        let bj_timestamp = utc_timestamp_secs.saturating_add(8 * 3600);
        let bj_hour = (bj_timestamp.rem_euclid(86_400) / 3600) as u8;
        // January 1, 1970 was Thursday, the fourth day of the ISO week.
        let bj_weekday = (bj_timestamp.div_euclid(86_400) + 3).rem_euclid(7) < 5;
        let time_multiplier_bps = rule
            .time_windows
            .iter()
            .find(|w| (!w.weekdays_only || bj_weekday) && w.matches_bj_hour(bj_hour))
            .map(|w| w.multiplier_bps)
            .unwrap_or(10_000);

        let time_adjusted_base = if time_multiplier_bps == 10_000 {
            raw_base
        } else {
            (raw_base * i128::from(time_multiplier_bps) + (BPS_DENOMINATOR / 2)) / BPS_DENOMINATOR
        };

        let gm = i128::from(group_multiplier_bps);
        let um = i128::from(user_multiplier_bps);
        let denom = BPS_DENOMINATOR * BPS_DENOMINATOR;
        let scaled_total = (time_adjusted_base * gm * um + (denom / 2)) / denom;

        CostBreakdown {
            billing_service_tier: usage.service_tier.clone(),
            service_tier_multiplier_bps: tier_bps as u32,
            base_nano_cny: time_adjusted_base as i64,
            time_multiplier_bps,
            group_multiplier_bps,
            user_multiplier_bps,
            total_nano_cny: scaled_total as i64,
            input_nano_cny: input_nano as i64,
            cache_read_nano_cny: cache_read_nano as i64,
            cache_write_nano_cny: cache_write_nano as i64,
            output_nano_cny: output_nano as i64,
            image_nano_cny: image_nano as i64,
            web_search_calls: usage.web_search_calls,
            web_search_nano_cny: web_search_nano as i64,
            ..Default::default()
        }
    }
}

fn select_context_token_price<'a>(
    base: &'a TokenPriceCny,
    tiers: &'a [ContextLengthTier],
    prompt_tokens: u64,
) -> &'a TokenPriceCny {
    tiers
        .iter()
        .filter(|t| t.min_prompt_tokens <= prompt_tokens)
        .max_by_key(|t| t.min_prompt_tokens)
        .map(|t| &t.token_price)
        .unwrap_or(base)
}

fn per_million(tokens: u64, price_per_m_nano: i64) -> i128 {
    (i128::from(tokens) * i128::from(price_per_m_nano) + 500_000) / 1_000_000
}

fn calc_token_components(
    tp: &TokenPriceCny,
    usage: &NormalizedUsage,
    input_nano: &mut i128,
    cache_read_nano: &mut i128,
    cache_write_nano: &mut i128,
    output_nano: &mut i128,
) {
    *input_nano = per_million(usage.uncached_input_tokens, tp.input_per_m_nano);
    *cache_read_nano = per_million(usage.cache_read_tokens, tp.cache_read_per_m_nano);

    let write_5m = usage.cache_write_5m_tokens;
    let write_1h = usage.cache_write_1h_tokens;
    let untyped_write = usage
        .cache_write_tokens
        .saturating_sub(write_5m.saturating_add(write_1h));
    *cache_write_nano = per_million(write_5m + untyped_write, tp.cache_write_5m_per_m_nano)
        + per_million(write_1h, tp.cache_write_1h_per_m_nano);

    let reasoning_price = tp.reasoning_per_m_nano.unwrap_or(tp.output_per_m_nano);
    if usage.output_includes_reasoning {
        if tp.reasoning_per_m_nano.is_some() && usage.reasoning_tokens <= usage.output_tokens {
            let visible = usage.output_tokens - usage.reasoning_tokens;
            *output_nano = per_million(visible, tp.output_per_m_nano)
                + per_million(usage.reasoning_tokens, reasoning_price);
        } else {
            *output_nano = per_million(usage.output_tokens, tp.output_per_m_nano);
        }
    } else {
        *output_nano = per_million(usage.output_tokens, tp.output_per_m_nano)
            + per_million(usage.reasoning_tokens, reasoning_price);
    }
}

fn calc_image_component(ip: &ImagePriceCny, usage: &NormalizedUsage) -> i128 {
    let (count, size, quality, ref_count) = match &usage.image_billing {
        Some(detail) => (
            detail.count.max(usage.image_count),
            detail.size.as_deref(),
            detail.quality.as_deref(),
            detail.reference_image_count,
        ),
        None => (usage.image_count, None, None, 0),
    };
    if count == 0 {
        return 0;
    }
    let unit = ip.price_per_image_nano_with_refs(size, quality, ref_count);
    i128::from(count) * i128::from(unit)
}

#[cfg(test)]
mod tests {
    #[test]
    fn settled_token_charge_excludes_search_and_images() {
        let cost = super::CostBreakdown {
            input_nano_cny: 300,
            output_nano_cny: 300,
            image_nano_cny: 200,
            web_search_nano_cny: 200,
            time_multiplier_bps: 20_000,
            base_nano_cny: 2_000,
            total_nano_cny: 1_000,
            ..Default::default()
        };
        assert_eq!(cost.settled_token_nano(true, true), Some(600.0));

        let legacy = super::CostBreakdown {
            total_nano_cny: 1_000,
            ..Default::default()
        };
        assert_eq!(legacy.settled_token_nano(false, false), Some(1_000.0));
        assert_eq!(legacy.settled_token_nano(true, false), None);
        assert_eq!(legacy.settled_token_nano(false, true), None);
        assert_eq!(super::CostBreakdown::default().settled_token_nano(false, false), None);
    }

    use refract_ir::ErrorKind;

    use super::*;

    #[test]
    fn rejects_unconfigured_model_and_allows_explicit_zero_price() {
        let mut catalog = PricingCatalog::default();
        let usage = NormalizedUsage::from_openai(1000, 0, 500, 0);

        let err = catalog
            .calculate_cost("unpriced-model", &usage, 10000, 10000)
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::ModelPriceNotConfigured);
        assert_eq!(err.http_status, 403);

        catalog.upsert(ModelPriceRule {
            id: String::new(),
            original_price_display: None,
            model_id: "free-test".into(),
            name: String::new(),
            enabled: true,
            mode: PricingMode::PerToken(TokenPriceCny::default()),
            model_aliases: vec![],
            group_ids: vec![],
            usage_scope: "both".into(),
            account_ids: vec![],
            time_windows: vec![],
            context_tiers: vec![],
            web_search_price_per_call_nano: None,
            priority_tier_multiplier_bps: None,
            ultrafast_tier_multiplier_bps: None,
            flex_tier_multiplier_bps: None,
        });
        let free_cost = catalog
            .calculate_cost("free-test", &usage, 12000, 8000)
            .unwrap();
        assert_eq!(free_cost.total_nano_cny, 0);
    }

    #[test]
    fn calculates_five_dimension_token_and_per_image_cny_with_multipliers() {
        let mut catalog = PricingCatalog::default();
        // 10 CNY/M uncached, 1 CNY/M cache read, 12.5 CNY/M 5m write, 20 CNY/M 1h write, 40 CNY/M output
        catalog.upsert(ModelPriceRule {
            id: String::new(),
            original_price_display: None,
            model_id: "claude-sonnet-4-5".into(),
            name: String::new(),
            enabled: true,
            mode: PricingMode::PerToken(TokenPriceCny::from_cny_per_million(
                10.0, 1.0, 12.5, 20.0, 40.0, None,
            )),
            model_aliases: vec![],
            group_ids: vec![],
            usage_scope: "both".into(),
            account_ids: vec![],
            time_windows: vec![],
            context_tiers: vec![],
            web_search_price_per_call_nano: None,
            priority_tier_multiplier_bps: None,
            ultrafast_tier_multiplier_bps: None,
            flex_tier_multiplier_bps: None,
        });

        let usage = NormalizedUsage::from_anthropic(100_000, 500_000, 0, 80_000, 20_000, 50_000);
        // Base = 1.0 + 0.5 + 1.0 + 0.4 + 2.0 = 4.90 CNY
        // With group 1.20x (12000) and user 0.80x (8000) -> 4.90 * 0.96 = 4.704 CNY
        let cost = catalog
            .calculate_cost("claude-sonnet-4-5", &usage, 12000, 8000)
            .unwrap();
        assert_eq!(cost.base_nano_cny, cny_to_nano(4.9));
        assert_eq!(cost.total_nano_cny, cny_to_nano(4.704));
        assert_eq!(nano_to_cny_string(cost.total_nano_cny), "4.704000");

        // Gemini separate reasoning billing
        catalog.upsert(ModelPriceRule {
            id: String::new(),
            original_price_display: None,
            model_id: "gemini-2.5-pro".into(),
            name: String::new(),
            enabled: true,
            mode: PricingMode::PerToken(TokenPriceCny::from_cny_per_million(
                10.0,
                1.0,
                10.0,
                10.0,
                40.0,
                Some(40.0),
            )),
            model_aliases: vec![],
            group_ids: vec![],
            usage_scope: "both".into(),
            account_ids: vec![],
            time_windows: vec![],
            context_tiers: vec![],
            web_search_price_per_call_nano: None,
            priority_tier_multiplier_bps: None,
            ultrafast_tier_multiplier_bps: None,
            flex_tier_multiplier_bps: None,
        });
        let gem_usage = NormalizedUsage::from_gemini(1_000_000, 0, 250_000, 250_000);
        // Base = 10 + 10 + 10 = 30 CNY
        let gem_cost = catalog
            .calculate_cost("gemini-2.5-pro", &gem_usage, 10000, 10000)
            .unwrap();
        assert_eq!(gem_cost.total_nano_cny, cny_to_nano(30.0));

        // Image per-call billing with size:quality override
        catalog.upsert(ModelPriceRule {
            id: String::new(),
            original_price_display: None,
            model_id: "gpt-image-1".into(),
            name: String::new(),
            enabled: true,
            mode: PricingMode::PerImage(
                ImagePriceCny::from_cny(0.30).with_override("1024x1024:high", 0.55),
            ),
            model_aliases: vec![],
            group_ids: vec![],
            usage_scope: "both".into(),
            account_ids: vec![],
            time_windows: vec![],
            context_tiers: vec![],
            web_search_price_per_call_nano: None,
            priority_tier_multiplier_bps: None,
            ultrafast_tier_multiplier_bps: None,
            flex_tier_multiplier_bps: None,
        });
        let img_usage =
            NormalizedUsage::from_image(2, Some("1024x1024".into()), Some("high".into()));
        // 2 * 0.55 = 1.10 CNY * 1.10x (group) = 1.21 CNY
        let img_cost = catalog
            .calculate_cost("gpt-image-1", &img_usage, 11000, 10000)
            .unwrap();
        assert_eq!(img_cost.base_nano_cny, cny_to_nano(1.10));
        assert_eq!(img_cost.total_nano_cny, cny_to_nano(1.21));

        // Resolution-tier billing (1k / 1.5k / 2k / 4k)
        catalog.upsert(ModelPriceRule {
            id: String::new(),
            original_price_display: None,
            model_id: "gpt-image-tiered".into(),
            name: String::new(),
            enabled: true,
            mode: PricingMode::PerImage(
                ImagePriceCny::from_cny(0.30)
                    .with_override("1k", 0.30)
                    .with_override("1.5k", 0.50)
                    .with_override("2k", 0.80)
                    .with_override("4k", 1.50),
            ),
            model_aliases: vec![],
            group_ids: vec![],
            usage_scope: "both".into(),
            account_ids: vec![],
            time_windows: vec![],
            context_tiers: vec![],
            web_search_price_per_call_nano: None,
            priority_tier_multiplier_bps: None,
            ultrafast_tier_multiplier_bps: None,
            flex_tier_multiplier_bps: None,
        });
        let cost_1k = catalog
            .calculate_cost(
                "gpt-image-tiered",
                &NormalizedUsage::from_image(1, Some("1024x1024".into()), Some("high".into())),
                10000,
                10000,
            )
            .unwrap();
        assert_eq!(cost_1k.total_nano_cny, cny_to_nano(0.30));
        let cost_15k = catalog
            .calculate_cost(
                "gpt-image-tiered",
                &NormalizedUsage::from_image(1, Some("1536x1024".into()), Some("high".into())),
                10000,
                10000,
            )
            .unwrap();
        assert_eq!(cost_15k.total_nano_cny, cny_to_nano(0.50));
        let cost_2k = catalog
            .calculate_cost(
                "gpt-image-tiered",
                &NormalizedUsage::from_image(1, Some("2048x2048".into()), None),
                10000,
                10000,
            )
            .unwrap();
        assert_eq!(cost_2k.total_nano_cny, cny_to_nano(0.80));
    }

    #[test]
    fn supports_shared_model_aliases_peak_offpeak_and_context_length_tiers() {
        let mut catalog = PricingCatalog::default();
        catalog.upsert(ModelPriceRule {
            id: String::new(),
            original_price_display: None,
            model_id: "deepseek-v4.1-flash".into(),
            name: "DeepSeek V4.1 Flash".into(),
            enabled: true,
            mode: PricingMode::PerToken(TokenPriceCny::from_cny_per_million(
                1.0, 0.1, 1.25, 2.0, 4.0, None,
            )),
            model_aliases: vec![
                "deepseek-flash".into(),
                "deepseek-v4.1-flash-1017".into(),
            ],
            group_ids: vec![],
            usage_scope: "both".into(),
            account_ids: vec![],
            time_windows: vec![
                TimeWindowMultiplier {
                    label: "低谷优惠".into(),
                    start_hour: 22,
                    end_hour: 6, // overnight 22:00..06:00 UTC+8
                    multiplier_bps: 5_000,
                    weekdays_only: false,
                },
                TimeWindowMultiplier {
                    label: "白天高峰".into(),
                    start_hour: 9,
                    end_hour: 12,
                    multiplier_bps: 15_000,
                    weekdays_only: true,
                },
            ],
            context_tiers: vec![
                ContextLengthTier {
                    min_prompt_tokens: 128_000,
                    token_price: TokenPriceCny::from_cny_per_million(
                        2.0, 0.2, 2.5, 4.0, 8.0, None,
                    ),
                },
                ContextLengthTier {
                    min_prompt_tokens: 200_000,
                    token_price: TokenPriceCny::from_cny_per_million(
                        3.0, 0.3, 3.75, 6.0, 12.0, None,
                    ),
                },
            ],
            web_search_price_per_call_nano: None,
            priority_tier_multiplier_bps: None,
            ultrafast_tier_multiplier_bps: None,
            flex_tier_multiplier_bps: None,
        });

        // 1. Alias resolution
        assert_eq!(
            catalog.require_rule("deepseek-flash").unwrap().model_id,
            "deepseek-v4.1-flash"
        );
        assert_eq!(
            catalog
                .require_rule("deepseek-v4.1-flash-1017")
                .unwrap()
                .model_id,
            "deepseek-v4.1-flash"
        );

        // 2. Context < 128K during normal UTC+8 13:00 (05:00 UTC -> 18000s) -> 1.0x
        let normal_usage = NormalizedUsage::from_openai(100_000, 0, 100_000, 0);
        // base = 0.1 + 0.4 = 0.50 CNY
        let normal_cost = catalog
            .calculate_cost_at("deepseek-flash", &normal_usage, 10_000, 10_000, 5 * 3600)
            .unwrap();
        assert_eq!(normal_cost.time_multiplier_bps, 10_000);
        assert_eq!(normal_cost.total_nano_cny, cny_to_nano(0.50));

        // 3. Context >= 128K during peak UTC+8 10:00 (02:00 UTC -> 7200s) -> 1.5x peak + 128K tier
        let long_128k = NormalizedUsage::from_openai(150_000, 0, 50_000, 0);
        // tier 128K base = 0.15 * 2 + 0.05 * 8 = 0.3 + 0.4 = 0.70 CNY; * 1.5 = 1.05 CNY
        let peak_cost = catalog
            .calculate_cost_at("deepseek-v4.1-flash-1017", &long_128k, 10_000, 10_000, 2 * 3600)
            .unwrap();
        assert_eq!(peak_cost.time_multiplier_bps, 15_000);
        assert_eq!(peak_cost.total_nano_cny, cny_to_nano(1.05));
        let saturday_cost = catalog
            .calculate_cost_at("deepseek-flash", &long_128k, 10_000, 10_000, 2 * 86_400 + 2 * 3600)
            .unwrap();
        assert_eq!(saturday_cost.time_multiplier_bps, 10_000);
        assert_eq!(saturday_cost.total_nano_cny, cny_to_nano(0.70));

        // 4. Context >= 200K during overnight off-peak UTC+8 01:00 (17:00 UTC -> 61200s) -> 0.5x off-peak
        let long_200k = NormalizedUsage::from_openai(250_000, 50_000, 100_000, 0);
        // uncached=200K, cache_read=50K -> prompt_tokens=250K -> tier 200K:
        // base = 0.2*3 + 0.05*0.3 + 0.1*12 = 0.6 + 0.015 + 1.2 = 1.815 CNY
        // * 0.5 = 0.9075 CNY
        let offpeak_cost = catalog
            .calculate_cost_at("deepseek-flash", &long_200k, 10_000, 10_000, 17 * 3600)
            .unwrap();
        assert_eq!(offpeak_cost.time_multiplier_bps, 5_000);
        assert_eq!(offpeak_cost.total_nano_cny, cny_to_nano(0.9075));
    }

    #[test]
    fn resolves_group_scoped_user_pricing_and_account_scoped_upstream_pricing() {
        let mut catalog = PricingCatalog::default();
        // Global user/both rule: 10 CNY/M input, 20 CNY/M output
        catalog.upsert(ModelPriceRule {
            id: "deepseek-v4.1-flash".into(),
            original_price_display: None,
            model_id: "deepseek-v4.1-flash".into(),
            name: "Global User Rule".into(),
            enabled: true,
            mode: PricingMode::PerToken(TokenPriceCny::from_cny_per_million(
                10.0, 1.0, 10.0, 10.0, 20.0, None,
            )),
            model_aliases: vec![],
            group_ids: vec![],
            usage_scope: "user".into(),
            account_ids: vec![],
            time_windows: vec![],
            context_tiers: vec![],
            web_search_price_per_call_nano: None,
            priority_tier_multiplier_bps: None,
            ultrafast_tier_multiplier_bps: None,
            flex_tier_multiplier_bps: None,
        });
        // Group-specific user rule for grp-vip: 2 CNY/M input, 4 CNY/M output
        catalog.upsert(ModelPriceRule {
            id: "deepseek-v4.1-flash#vip".into(),
            original_price_display: None,
            model_id: "deepseek-v4.1-flash".into(),
            name: "VIP Group Rule".into(),
            enabled: true,
            mode: PricingMode::PerToken(TokenPriceCny::from_cny_per_million(
                2.0, 0.2, 2.0, 2.0, 4.0, None,
            )),
            model_aliases: vec![],
            group_ids: vec!["grp-vip".into()],
            usage_scope: "user".into(),
            account_ids: vec![],
            time_windows: vec![],
            context_tiers: vec![],
            web_search_price_per_call_nano: None,
            priority_tier_multiplier_bps: None,
            ultrafast_tier_multiplier_bps: None,
            flex_tier_multiplier_bps: None,
        });
        // Channel-specific upstream rule for acc-od: 1 CNY/M input, 4 CNY/M output
        catalog.upsert(ModelPriceRule {
            id: "deepseek-v4.1-flash#upstream-od".into(),
            original_price_display: None,
            model_id: "deepseek-v4.1-flash".into(),
            name: "OpenDesign Upstream Cost".into(),
            enabled: true,
            mode: PricingMode::PerToken(TokenPriceCny::from_cny_per_million(
                1.0, 0.02, 1.0, 1.0, 4.0, None,
            )),
            model_aliases: vec![],
            group_ids: vec![],
            usage_scope: "upstream".into(),
            account_ids: vec!["acc-od".into()],
            time_windows: vec![],
            context_tiers: vec![],
            web_search_price_per_call_nano: None,
            priority_tier_multiplier_bps: None,
            ultrafast_tier_multiplier_bps: None,
            flex_tier_multiplier_bps: None,
        });

        let usage = NormalizedUsage::from_openai(1_000_000, 0, 500_000, 0);
        let default_cost = catalog
            .calculate_cost_for_group("deepseek-v4.1-flash", &usage, Some("grp-default"), 10_000, 10_000)
            .unwrap();
        assert_eq!(default_cost.total_nano_cny, cny_to_nano(20.0));

        let vip_cost = catalog
            .calculate_cost_for_group("deepseek-v4.1-flash", &usage, Some("grp-vip"), 10_000, 10_000)
            .unwrap();
        assert_eq!(vip_cost.total_nano_cny, cny_to_nano(4.0));

        // Upstream cost for acc-od with 0.2x (2000 bps): (1.0 + 2.0) * 0.2 = 0.60 CNY
        let up_od = catalog
            .calculate_upstream_cost("deepseek-v4.1-flash", &usage, Some("acc-od"), Some("grp-vip"), 2000, false)
            .unwrap();
        assert_eq!(up_od, cny_to_nano(0.60));
    }

    #[test]
    fn bills_web_search_calls_and_service_tier_multipliers() {
        let mut catalog = PricingCatalog::default();
        catalog.upsert(ModelPriceRule {
            id: "gpt-5.2".into(),
            original_price_display: None,
            model_id: "gpt-5.2".into(),
            name: "GPT 5.2".into(),
            enabled: true,
            mode: PricingMode::PerToken(TokenPriceCny::from_cny_per_million(
                10.0, 1.0, 10.0, 10.0, 40.0, None,
            )),
            model_aliases: vec![],
            group_ids: vec![],
            usage_scope: "both".into(),
            account_ids: vec![],
            time_windows: vec![],
            context_tiers: vec![],
            web_search_price_per_call_nano: Some(cny_to_nano(0.05)),
            priority_tier_multiplier_bps: Some(20_000),
            ultrafast_tier_multiplier_bps: None,
            flex_tier_multiplier_bps: Some(5_000),
        });
        let mut usage = NormalizedUsage::from_openai(100_000, 0, 50_000, 0);
        usage.web_search_calls = 2;
        usage.service_tier = Some("priority".into());
        // token base = 1.0 + 2.0 = 3.0 CNY; priority 2x = 6.0 CNY; + 2 * 0.05 = 0.10 CNY -> 6.10 CNY
        let bd = catalog
            .calculate_cost_for_group("gpt-5.2", &usage, None, 10_000, 10_000)
            .unwrap();
        assert_eq!(bd.web_search_calls, 2);
        assert_eq!(bd.web_search_nano_cny, cny_to_nano(0.10));
        assert_eq!(bd.total_nano_cny, cny_to_nano(6.10));
        assert_eq!(bd.billing_service_tier.as_deref(), Some("priority"));
        assert_eq!(bd.service_tier_multiplier_bps, 20_000);
        let web_call = NormalizedUsage { web_search_calls: 1, ..Default::default() };
        for (price, expected_base, expected_total) in [
            (WebCallPrice::Fallback(cny_to_nano(0.07)), 50_000_000, 17_500_000),
            (WebCallPrice::Override(cny_to_nano(0.07)), 70_000_000, 24_500_000),
            (WebCallPrice::Override(0), 0, 0),
        ] {
            let cost = catalog.calculate_cost_for_group_with_web_price(
                "gpt-5.2", &web_call, None, price, 3500, 10_000,
            ).unwrap();
            assert_eq!((cost.base_nano_cny, cost.total_nano_cny), (expected_base, expected_total));
        }
        usage.service_tier = Some("ultrafast".into());
        let standard = catalog.calculate_cost_for_group("gpt-5.2", &usage, None, 10_000, 10_000).unwrap();
        assert_eq!(standard.total_nano_cny, cny_to_nano(3.10));
        let mut token_only_rule = catalog.rule_by_id("gpt-5.2").unwrap().clone();
        token_only_rule.web_search_price_per_call_nano = None;
        catalog.upsert(token_only_rule);
        let normal_search = catalog.calculate_cost_for_group("gpt-5.2", &usage, None, 10_000, 10_000).unwrap();
        assert_eq!(normal_search.web_search_calls, 2);
        assert_eq!(normal_search.web_search_nano_cny, 0);
        assert_eq!(normal_search.total_nano_cny, cny_to_nano(3.0));
        let native_search = catalog.calculate_cost_for_group_with_web_price(
            "gpt-5.2", &web_call, None, WebCallPrice::Fallback(super::DEFAULT_NATIVE_WEB_CALL_PRICE_NANO), 3500, 10_000,
        ).unwrap();
        assert_eq!(native_search.total_nano_cny, 3_500_000);
        assert_eq!(catalog.calculate_upstream_cost("gpt-5.2", &web_call, None, None, 3000, true), Some(3_000_000));
        assert_eq!(catalog.calculate_upstream_cost("gpt-5.2", &web_call, None, None, 3000, false), Some(0));
        let mut rule = catalog.rule_by_id("gpt-5.2").unwrap().clone();
        rule.web_search_price_per_call_nano = Some(cny_to_nano(0.05));
        rule.ultrafast_tier_multiplier_bps = Some(60_000);
        catalog.upsert(rule);
        assert_eq!(catalog.calculate_upstream_cost("gpt-5.2", &web_call, None, None, 3000, true), Some(15_000_000));
        let ultra = catalog.calculate_cost_for_group("gpt-5.2", &usage, None, 10_000, 10_000).unwrap();
        assert_eq!(ultra.total_nano_cny, cny_to_nano(18.10));
        assert_eq!(ultra.service_tier_multiplier_bps, 60_000);
        assert_eq!(ultra.billing_service_tier.as_deref(), Some("ultrafast"));
        assert_eq!(ultra.input_nano_cny, cny_to_nano(1.0));
        assert_eq!(ultra.settled_component_nano(ultra.input_nano_cny as f64).unwrap().round() as i64, cny_to_nano(6.0));
        let restored: super::CostBreakdown = serde_json::from_value(serde_json::json!({
            "base_nano_cny":0,"group_multiplier_bps":10000,"user_multiplier_bps":10000,
            "total_nano_cny":0,"input_nano_cny":0,"cache_read_nano_cny":0,
            "cache_write_nano_cny":0,"output_nano_cny":0,"image_nano_cny":0
        })).unwrap();
        assert_eq!(restored.service_tier_multiplier_bps, 10_000);
        assert_eq!(restored.billing_service_tier, None);

    }

    #[test]
    fn supports_prefix_wildcard_model_matching() {
        let rule = ModelPriceRule {
            id: "gpt5-wildcard".into(),
            original_price_display: None,
            model_id: "gpt-5*".into(),
            name: "GPT 5 Wildcard".into(),
            enabled: true,
            mode: PricingMode::PerToken(TokenPriceCny::from_cny_per_million(
                5.0, 0.5, 5.0, 5.0, 20.0, None,
            )),
            model_aliases: vec!["claude-opus-*".into()],
            group_ids: vec![],
            usage_scope: "both".into(),
            account_ids: vec![],
            time_windows: vec![],
            context_tiers: vec![],
            web_search_price_per_call_nano: None,
            priority_tier_multiplier_bps: None,
            ultrafast_tier_multiplier_bps: None,
            flex_tier_multiplier_bps: None,
        };
        assert!(rule.matches_model("gpt-5.2"));
        assert!(rule.matches_model("claude-opus-4-6"));
        assert!(!rule.matches_model("gpt-4o"));
    }

    #[test]
    fn bills_img2img_by_reference_image_count() {
        let mut catalog = PricingCatalog::default();
        // Pure surcharge mode: base 0.25 + 0.10 per ref image
        catalog.upsert(ModelPriceRule {
            id: "img-surcharge".into(),
            original_price_display: None,
            model_id: "img-surcharge".into(),
            name: "Img Surcharge".into(),
            enabled: true,
            mode: PricingMode::PerImage(
                ImagePriceCny::from_cny(0.25)
                    .with_override("2k", 0.50)
                    .with_extra_per_ref_cny(0.10),
            ),
            model_aliases: vec![],
            group_ids: vec![],
            usage_scope: "both".into(),
            account_ids: vec![],
            time_windows: vec![],
            context_tiers: vec![],
            web_search_price_per_call_nano: None,
            priority_tier_multiplier_bps: None,
            ultrafast_tier_multiplier_bps: None,
            flex_tier_multiplier_bps: None,
        });

        let mut u0 = NormalizedUsage::from_image(1, Some("1024x1024".into()), None);
        assert_eq!(
            catalog.calculate_cost("img-surcharge", &u0, 10000, 10000).unwrap().total_nano_cny,
            cny_to_nano(0.25)
        );

        u0.image_billing.as_mut().unwrap().reference_image_count = 3;
        // 0.25 + 3 * 0.10 = 0.55
        assert_eq!(
            catalog.calculate_cost("img-surcharge", &u0, 10000, 10000).unwrap().total_nano_cny,
            cny_to_nano(0.55)
        );

        let mut u_2k = NormalizedUsage::from_image(2, Some("2048x2048".into()), None);
        u_2k.image_billing.as_mut().unwrap().reference_image_count = 2;
        // 2 * (0.50 + 2 * 0.10) = 1.40
        assert_eq!(
            catalog.calculate_cost("img-surcharge", &u_2k, 10000, 10000).unwrap().total_nano_cny,
            cny_to_nano(1.40)
        );

        // Tiered ref overrides + overflow surcharge
        let tiered = ImagePriceCny::from_cny(0.40)
            .with_ref_override(1, 0.60)
            .with_ref_override(2, 0.85)
            .with_extra_per_ref_cny(0.15);
        assert_eq!(tiered.price_per_image_nano_with_refs(None, None, 0), cny_to_nano(0.40));
        assert_eq!(tiered.price_per_image_nano_with_refs(None, None, 1), cny_to_nano(0.60));
        assert_eq!(tiered.price_per_image_nano_with_refs(None, None, 2), cny_to_nano(0.85));
        // 4 refs -> matches tier 2 (0.85) + 2 * 0.15 = 1.15
        assert_eq!(tiered.price_per_image_nano_with_refs(None, None, 4), cny_to_nano(1.15));

        // Serde roundtrip with stringified u32 map keys from JSON
        let json_str = serde_json::to_string(&tiered).unwrap();
        let decoded: ImagePriceCny = serde_json::from_str(&json_str).unwrap();
        assert_eq!(decoded, tiered);
    }
}
