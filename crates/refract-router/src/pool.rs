use std::time::Instant;

use refract_ir::{CapabilityFlags, ProtocolEndpointConfig};
use serde::{Deserialize, Serialize};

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
        self.group_id == gid || self.group_ids.iter().any(|g| g == gid)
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
