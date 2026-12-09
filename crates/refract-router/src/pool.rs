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
    pub concurrency_limit: u32,
    pub last_used_epoch_ms: i64,
}

impl Default for AccountSchedulingConstraints {
    fn default() -> Self {
        Self {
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
            concurrency_limit: 0,
            last_used_epoch_ms: 0,
        }
    }
}

impl AccountSchedulingConstraints {
    pub fn is_available_for(&self, model: &str, now_epoch: i64) -> bool {
        if self
            .temp_unschedulable_until_epoch
            .is_some_and(|u| u > now_epoch)
        {
            return false;
        }
        if self.rate_limit_reset_at_epoch.is_some_and(|u| u > now_epoch) {
            return false;
        }
        if self.overload_until_epoch.is_some_and(|u| u > now_epoch) {
            return false;
        }
        if self
            .model_rate_limits_epoch
            .get(model)
            .is_some_and(|&u| u > now_epoch)
        {
            return false;
        }
        if self.pause_5h_threshold > 0.0
            && self
                .quota_5h_used_pct
                .is_some_and(|p| p >= self.pause_5h_threshold)
            && self.quota_5h_reset_at_epoch.is_none_or(|r| r > now_epoch)
        {
            return false;
        }
        if self.pause_7d_threshold > 0.0
            && self
                .quota_7d_used_pct
                .is_some_and(|p| p >= self.pause_7d_threshold)
            && self.quota_7d_reset_at_epoch.is_none_or(|r| r > now_epoch)
        {
            return false;
        }
        true
    }

    pub fn load_ratio_milli(&self) -> u64 {
        if self.concurrency_limit == 0 {
            return (self.active_inflight as u64).min(100) * 10;
        }
        ((self.active_inflight as u64) * 1000) / (self.concurrency_limit as u64)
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
