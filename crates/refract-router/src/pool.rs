use std::{collections::BTreeMap, time::Instant};

use refract_ir::{CapabilityFlags, ProtocolEndpointConfig};
use serde::{Deserialize, Serialize};

/// Matches a client/model string against exact rule or prefix wildcard (`prefix*` / `*`).
pub fn matches_model_pattern(pattern: &str, model: &str) -> bool {
    let p = pattern.trim();
    if p == "*" {
        return true;
    }
    if let Some(prefix) = p.strip_suffix('*') {
        return !prefix.is_empty() && model.starts_with(prefix);
    }
    p == model
}

/// Resolves mapped value from a map supporting exact key first, then longest `prefix*` wildcard.
pub fn resolve_wildcard_map<'a, V>(map: &'a BTreeMap<String, V>, model: &str) -> Option<&'a V> {
    if let Some(v) = map.get(model) {
        return Some(v);
    }
    let mut best: Option<(usize, &'a V)> = None;
    for (pat, val) in map {
        if let Some(prefix) = pat.strip_suffix('*')
            && model.starts_with(prefix)
            && best.is_none_or(|(len, _)| prefix.len() > len)
        {
            best = Some((prefix.len(), val));
        }
    }
    best.map(|(_, v)| v)
}

/// Dynamic scheduling, temporary isolation, 5h/7d quota, and load tracking per account.
#[derive(Debug, Clone)]
pub struct AccountSchedulingConstraints {
    pub auth_error: bool,
    pub temp_unschedulable_until_epoch: Option<i64>,
    pub temp_unschedulable_reason: Option<String>,
    pub rate_limit_reset_at_epoch: Option<i64>,
    pub overload_until_epoch: Option<i64>,
    pub model_rate_limits_epoch: BTreeMap<String, i64>,
    pub quota_5h_used_pct: Option<f64>,
    pub quota_5h_reset_at_epoch: Option<i64>,
    pub quota_7d_used_pct: Option<f64>,
    pub quota_7d_reset_at_epoch: Option<i64>,
    pub pause_5h_threshold: f64,
    pub pause_7d_threshold: f64,
    pub active_inflight: u32,
    pub(crate) sticky_waiting: bool,
    pub(crate) last_used: Option<Instant>,
    pub concurrency_limit: u32,
    pub provider_quota: AccountProviderQuota,
}

#[derive(Debug, Clone, Default)]
pub struct AccountProviderQuota {
    pub windows: Vec<(f64, Option<i64>)>,
    pub enforce_windows: bool,
}

impl AccountProviderQuota {
    pub fn is_exhausted(&self, now: i64) -> bool {
        self.enforce_windows && self.active_windows(now).any(|pct| pct >= 100.0)
    }

    fn active_windows(&self, now: i64) -> impl Iterator<Item = f64> + '_ {
        self.windows.iter().filter_map(move |(pct, resets)| {
            (pct.is_finite() && resets.is_none_or(|reset| reset > now)).then_some(*pct)
        })
    }

}

pub fn load_adjusted_weight(weight: u32, inflight: u32, limit: u32) -> u64 {
    let weight = u64::from(weight.max(1)) * 1000;
    if limit == 0 {
        return (weight / (1 + u64::from(inflight))).max(1);
    }
    let available = limit.saturating_sub(inflight);
    if available == 0 {
        return 0;
    }
    ((u128::from(weight) * u128::from(available) / u128::from(limit)) as u64).max(1)
}

pub fn weighted_index(weights: impl Iterator<Item = u64> + Clone, sequence: u64) -> Option<usize> {
    let total = weights.clone().map(u128::from).sum::<u128>();
    if total == 0 {
        return None;
    }
    // Spread successive tickets over the pool instead of serving every weight block consecutively.
    let ticket = (u128::from(sequence.wrapping_mul(0x9e37_79b9_7f4a_7c15)) * total) >> 64;
    let mut cumulative = 0;
    weights.enumerate().find_map(|(index, weight)| {
        cumulative += u128::from(weight);
        (ticket < cumulative).then_some(index)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_distribute_requests_and_decrease_as_concurrency_fills() {
        let first_share = |inflight| {
            let weights = [load_adjusted_weight(3, inflight, 5), load_adjusted_weight(1, 0, 5)];
            (0..1000).filter(|sequence| weighted_index(weights.into_iter(), *sequence) == Some(0)).count()
        };
        assert!((745..=755).contains(&first_share(0)));
        assert!((370..=380).contains(&first_share(4)));
        assert_eq!(first_share(5), 0);
        assert_eq!(load_adjusted_weight(u32::MAX, 0, u32::MAX), u64::from(u32::MAX) * 1000);
    }
}

impl Default for AccountSchedulingConstraints {
    fn default() -> Self {
        Self {
            auth_error: false,
            temp_unschedulable_until_epoch: None,
            temp_unschedulable_reason: None,
            rate_limit_reset_at_epoch: None,
            overload_until_epoch: None,
            model_rate_limits_epoch: BTreeMap::new(),
            quota_5h_used_pct: None,
            quota_5h_reset_at_epoch: None,
            quota_7d_used_pct: None,
            quota_7d_reset_at_epoch: None,
            pause_5h_threshold: 100.0,
            pause_7d_threshold: 100.0,
            active_inflight: 0,
            sticky_waiting: false,
            last_used: None,
            concurrency_limit: 0,
            provider_quota: AccountProviderQuota::default(),
        }
    }
}

impl AccountSchedulingConstraints {
    pub fn is_available_for(&self, model: &str, now_epoch: i64) -> bool {
        self.unavailable_reason(model, now_epoch).is_none()
    }

    pub(crate) fn unavailable_reason(&self, model: &str, now_epoch: i64) -> Option<&str> {
        self.scheduling_block(model, now_epoch, false)
    }

    pub(crate) fn scheduling_block(&self, model: &str, now_epoch: i64, allow_wait: bool) -> Option<&str> {
        if self.auth_error {
            return Some("账号认证异常");
        }
        if self.provider_quota.is_exhausted(now_epoch) {
            return Some("上游额度已用尽");
        }
        if !allow_wait
            && (self.sticky_waiting
                || (self.concurrency_limit > 0 && self.active_inflight >= self.concurrency_limit))
        {
            return Some("渠道并发已满");
        }
        if self
            .temp_unschedulable_until_epoch
            .is_some_and(|u| u > now_epoch)
        {
            return Some(self.temp_unschedulable_reason.as_deref().unwrap_or("渠道临时暂停"));
        }
        if self.rate_limit_reset_at_epoch.is_some_and(|u| u > now_epoch) {
            return Some("渠道限流中");
        }
        if self.overload_until_epoch.is_some_and(|u| u > now_epoch) {
            return Some("上游过载冷却中");
        }
        if self
            .model_rate_limits_epoch
            .get(model)
            .is_some_and(|&u| u > now_epoch)
        {
            return Some("模型限流中");
        }
        if self.pause_5h_threshold > 0.0
            && self
                .quota_5h_used_pct
                .is_some_and(|p| p >= self.pause_5h_threshold)
            && self.quota_5h_reset_at_epoch.is_none_or(|r| r > now_epoch)
        {
            return Some("5 小时用量达到暂停阈值");
        }
        if self.pause_7d_threshold > 0.0
            && self
                .quota_7d_used_pct
                .is_some_and(|p| p >= self.pause_7d_threshold)
            && self.quota_7d_reset_at_epoch.is_none_or(|r| r > now_epoch)
        {
            return Some("7 天用量达到暂停阈值");
        }
        None
    }

}

/// Role of an account inside a routing group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountRole {
    Primary,
    Backup,
}

/// Runtime health state machine for an upstream account slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountHealth {
    Healthy,
    /// Temporary cooldown (primarily for Backup accounts or short rate-limits).
    Cooldown {
        until: Instant,
        failures: u32,
        reason: String,
    },
    /// Primary account failed over to Backup; awaits active health probe before auto-failback.
    ProbingFailback {
        since: Instant,
        attempt: u32,
        next_probe_at: Instant,
        reason: String,
        probe_error: Option<String>,
    },
    AuthExpired {
        since: Instant,
        reason: String,
    },
    Disabled {
        reason: String,
    },
}

/// An upstream account registered under one or more groups with priority, capabilities, and protocol switches.
#[derive(Debug, Clone)]
pub struct AccountSlot {
    pub id: String,
    pub group_id: String,
    pub group_ids: Vec<String>,
    pub name: String,
    pub role: AccountRole,
    /// Lower numeric value means higher priority (0 is highest).
    pub priority: u32,
    pub weight: u32,
    pub endpoint: ProtocolEndpointConfig,
    pub capabilities: CapabilityFlags,
    pub health: AccountHealth,
}

impl AccountSlot {
    pub fn belongs_to_group(&self, gid: &str) -> bool {
        if gid.is_empty() {
            return false;
        }
        (!self.group_id.is_empty() && self.group_id == gid)
            || self.group_ids.iter().any(|g| g == gid)
    }

    pub fn is_routable(&self, now: Instant) -> bool {
        match &self.health {
            AccountHealth::Healthy => true,
            AccountHealth::Cooldown { until, .. } => now >= *until,
            AccountHealth::ProbingFailback { .. }
            | AccountHealth::AuthExpired { .. }
            | AccountHealth::Disabled { .. } => false,
        }
    }
}
