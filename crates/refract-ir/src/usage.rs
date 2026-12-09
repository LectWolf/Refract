use serde::{Deserialize, Serialize};

/// How an incoming usage update applies to the accumulated stream usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageUpdateMode {
    /// Overwrites non-zero cumulative counters (OpenAI Chat/Responses, Gemini).
    Cumulative,
    /// Merges incremental partial counters (Anthropic message_start + message_delta).
    MergeDelta,
}

/// Optional per-request image billing metadata for size/quality/count/reference-image pricing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageBillingDetail {
    pub size: Option<String>,
    pub quality: Option<String>,
    pub count: u32,
    pub reference_image_count: u32,
}

/// Orthogonal 5-dimension token usage + per-call image count.
/// Single source of truth for CNY billing and cache-aware observability.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NormalizedUsage {
    /// Newly billed input tokens (strictly excludes cache_read and cache_write).
    pub uncached_input_tokens: u64,
    /// Tokens read from prompt cache.
    pub cache_read_tokens: u64,
    /// Total tokens written to prompt cache.
    pub cache_write_tokens: u64,
    /// 5-minute TTL cache creation tokens (Anthropic).
    pub cache_write_5m_tokens: u64,
    /// 1-hour TTL cache creation tokens (Anthropic).
    pub cache_write_1h_tokens: u64,
    /// Output tokens (whether reasoning is included is controlled by `output_includes_reasoning`).
    pub output_tokens: u64,
    /// Explicitly tracked reasoning/thinking tokens.
    pub reasoning_tokens: u64,
    /// OpenAI & Anthropic include reasoning inside `output_tokens`; Gemini reports it separately.
    pub output_includes_reasoning: bool,
    /// Number of generated/edited images for per-image CNY billing.
    pub image_count: u32,
    pub image_billing: Option<ImageBillingDetail>,
    /// Number of server-side web search calls (`web_search_call` / `x_search_call` / `web_search`).
    pub web_search_calls: u32,
    /// Optional upstream/request service tier (e.g. `"priority"`, `"flex"`).
    pub service_tier: Option<String>,
}

impl NormalizedUsage {
    /// Normalizes OpenAI Chat / Responses usage where `prompt_tokens` includes `cached_tokens`
    /// and `completion_tokens` already includes `reasoning_tokens`.
    pub fn from_openai(
        prompt_tokens: u64,
        cached_tokens: u64,
        completion_tokens: u64,
        reasoning_tokens: u64,
    ) -> Self {
        Self {
            uncached_input_tokens: prompt_tokens.saturating_sub(cached_tokens),
            cache_read_tokens: cached_tokens,
            output_tokens: completion_tokens,
            reasoning_tokens,
            output_includes_reasoning: true,
            ..Self::default()
        }
    }

    /// Normalizes Anthropic usage where `input_tokens` already excludes cache read/write tokens
    /// and `output_tokens` already includes thinking tokens.
    pub fn from_anthropic(
        input_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
        cache_write_5m_tokens: u64,
        cache_write_1h_tokens: u64,
        output_tokens: u64,
    ) -> Self {
        let write_total = if cache_write_tokens > 0 {
            cache_write_tokens
        } else {
            cache_write_5m_tokens.saturating_add(cache_write_1h_tokens)
        };
        Self {
            uncached_input_tokens: input_tokens,
            cache_read_tokens,
            cache_write_tokens: write_total,
            cache_write_5m_tokens,
            cache_write_1h_tokens,
            output_tokens,
            reasoning_tokens: 0,
            output_includes_reasoning: true,
            ..Self::default()
        }
    }

    /// Normalizes Gemini `usageMetadata` where `promptTokenCount` includes `cachedContentTokenCount`
    /// while `thoughtsTokenCount` is billed separately from `candidatesTokenCount`.
    pub fn from_gemini(
        prompt_tokens: u64,
        cached_tokens: u64,
        candidates_tokens: u64,
        thoughts_tokens: u64,
    ) -> Self {
        Self {
            uncached_input_tokens: prompt_tokens.saturating_sub(cached_tokens),
            cache_read_tokens: cached_tokens,
            output_tokens: candidates_tokens,
            reasoning_tokens: thoughts_tokens,
            output_includes_reasoning: false,
            ..Self::default()
        }
    }

    /// Normalizes per-image generation/editing usage.
    pub fn from_image(count: u32, size: Option<String>, quality: Option<String>) -> Self {
        Self {
            image_count: count,
            image_billing: Some(ImageBillingDetail {
                size,
                quality,
                count,
                reference_image_count: 0,
            }),
            ..Self::default()
        }
    }

    /// Applies an incoming stream usage snapshot/delta into `self`.
    pub fn merge(&mut self, mode: UsageUpdateMode, incoming: &Self) {
        match mode {
            UsageUpdateMode::Cumulative => {
                let prev_search = self.web_search_calls;
                let prev_tier = self.service_tier.clone();
                *self = incoming.clone();
                self.web_search_calls = self.web_search_calls.max(prev_search);
                if self.service_tier.is_none() {
                    self.service_tier = prev_tier;
                }
            }
            UsageUpdateMode::MergeDelta => {
                if incoming.uncached_input_tokens > 0 {
                    self.uncached_input_tokens = incoming.uncached_input_tokens;
                }
                if incoming.cache_read_tokens > 0 {
                    self.cache_read_tokens = incoming.cache_read_tokens;
                }
                if incoming.cache_write_tokens > 0 {
                    self.cache_write_tokens = incoming.cache_write_tokens;
                }
                if incoming.cache_write_5m_tokens > 0 {
                    self.cache_write_5m_tokens = incoming.cache_write_5m_tokens;
                }
                if incoming.cache_write_1h_tokens > 0 {
                    self.cache_write_1h_tokens = incoming.cache_write_1h_tokens;
                }
                if incoming.output_tokens > 0 {
                    self.output_tokens = incoming.output_tokens;
                }
                if incoming.reasoning_tokens > 0 {
                    self.reasoning_tokens = incoming.reasoning_tokens;
                }
                if incoming.image_count > 0 {
                    self.image_count = incoming.image_count;
                    self.image_billing = incoming.image_billing.clone();
                }
                if incoming.web_search_calls > 0 {
                    self.web_search_calls = self.web_search_calls.saturating_add(incoming.web_search_calls);
                }
                if incoming.service_tier.is_some() {
                    self.service_tier = incoming.service_tier.clone();
                }
                self.output_includes_reasoning = incoming.output_includes_reasoning;
            }
        }
    }

    pub fn total_input_tokens(&self) -> u64 {
        self.uncached_input_tokens
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    pub fn billable_output_tokens(&self) -> u64 {
        if self.output_includes_reasoning {
            self.output_tokens
        } else {
            self.output_tokens.saturating_add(self.reasoning_tokens)
        }
    }

    /// Cache hit ratio in `[0.0, 1.0]`.
    pub fn cache_hit_rate(&self) -> f64 {
        let total = self.total_input_tokens();
        if total == 0 {
            0.0
        } else {
            self.cache_read_tokens as f64 / total as f64
        }
    }
}

/// Request latency and throughput metrics surfaced in user billing details.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestMetrics {
    pub ttft_ms: Option<u64>,
    pub total_duration_ms: u64,
}

impl RequestMetrics {
    /// Computes output tokens per second (TPS).
    /// When TTFT is recorded and decode time is positive, uses post-TTFT decode duration.
    pub fn tps(&self, usage: &NormalizedUsage) -> f64 {
        let tokens = usage.billable_output_tokens();
        if tokens == 0 || self.total_duration_ms == 0 {
            return 0.0;
        }
        let duration_ms = match self.ttft_ms {
            Some(ttft) if self.total_duration_ms > ttft => self.total_duration_ms - ttft,
            _ => self.total_duration_ms,
        };
        tokens as f64 / (duration_ms as f64 / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_usage_separates_cached_tokens_and_includes_reasoning() {
        let u = NormalizedUsage::from_openai(1000, 700, 250, 100);
        assert_eq!(u.uncached_input_tokens, 300);
        assert_eq!(u.cache_read_tokens, 700);
        assert_eq!(u.total_input_tokens(), 1000);
        assert_eq!(u.billable_output_tokens(), 250);
        assert!((u.cache_hit_rate() - 0.7).abs() < 1e-9);
    }

    #[test]
    fn anthropic_usage_preserves_uncached_and_cache_writes() {
        let mut u = NormalizedUsage::from_anthropic(120, 800, 0, 200, 100, 0);
        let delta = NormalizedUsage::from_anthropic(0, 0, 0, 0, 0, 340);
        u.merge(UsageUpdateMode::MergeDelta, &delta);
        assert_eq!(u.uncached_input_tokens, 120);
        assert_eq!(u.cache_read_tokens, 800);
        assert_eq!(u.cache_write_tokens, 300);
        assert_eq!(u.total_input_tokens(), 1220);
        assert_eq!(u.billable_output_tokens(), 340);
    }

    #[test]
    fn gemini_usage_adds_thoughts_to_billable_output() {
        let u = NormalizedUsage::from_gemini(500, 200, 150, 80);
        assert_eq!(u.uncached_input_tokens, 300);
        assert_eq!(u.cache_read_tokens, 200);
        assert_eq!(u.billable_output_tokens(), 230);
    }

    #[test]
    fn metrics_tps_prefers_decode_duration_after_ttft() {
        let u = NormalizedUsage::from_openai(100, 0, 200, 0);
        let m = RequestMetrics {
            ttft_ms: Some(500),
            total_duration_ms: 2500,
        };
        assert!((m.tps(&u) - 100.0).abs() < 1e-9);
    }
}
