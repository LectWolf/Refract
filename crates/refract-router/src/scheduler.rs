use std::{
    collections::HashMap,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use refract_ir::{
    CanonicalError, ErrorKind, ExecutionPath, FirstByteBarrier, Protocol, RetryDisposition,
};

use crate::{
    group::GroupConfig,
    pool::{AccountHealth, AccountRole, AccountSlot},
    sticky::{InMemoryStickyStore, StickyStore},
};

const DEFAULT_STICKY_TTL: Duration = Duration::from_secs(900);

#[derive(Debug, Clone)]
pub struct RouteRequest {
    pub group_id: String,
    pub ingress_protocol: Protocol,
    pub requested_model: String,
    pub sticky_key: Option<String>,
    pub require_thinking: bool,
    pub require_vision: bool,
    pub require_image: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteDecision {
    pub account_id: String,
    pub group_id: String,
    pub role: AccountRole,
    pub upstream_protocol: Protocol,
    pub execution_path: ExecutionPath,
    pub sticky_hit: bool,
}

#[derive(Debug, Default)]
struct RouterState {
    groups: HashMap<String, GroupConfig>,
    accounts: HashMap<String, AccountSlot>,
}

/// Layer 3 group/priority/primary-backup router with Fast-Path preference & auto-failback probing.
pub struct RouterEngine {
    state: RwLock<RouterState>,
    sticky: Arc<dyn StickyStore>,
    rr_counter: AtomicU64,
}

impl Default for RouterEngine {
    fn default() -> Self {
        Self::new(Arc::new(InMemoryStickyStore::default()))
    }
}

impl RouterEngine {
    pub fn new(sticky: Arc<dyn StickyStore>) -> Self {
        Self {
            state: RwLock::new(RouterState::default()),
            sticky,
            rr_counter: AtomicU64::new(0),
        }
    }

    pub fn register_group(&self, group: GroupConfig) {
        if let Ok(mut guard) = self.state.write() {
            guard.groups.insert(group.id.clone(), group);
        }
    }

    pub fn remove_group(&self, group_id: &str) {
        if let Ok(mut guard) = self.state.write() {
            guard.groups.remove(group_id);
        }
    }

    pub fn upsert_account(&self, account: AccountSlot) {
        if let Ok(mut guard) = self.state.write() {
            guard.accounts.insert(account.id.clone(), account);
        }
    }

    pub fn remove_account(&self, account_id: &str) {
        if let Ok(mut guard) = self.state.write() {
            guard.accounts.remove(account_id);
        }
    }

    pub fn get_account(&self, account_id: &str) -> Option<AccountSlot> {
        self.state
            .read()
            .ok()
            .and_then(|g| g.accounts.get(account_id).cloned())
    }

    pub fn has_healthy_account(&self, group_id: &str) -> bool {
        self.state.read().ok().is_some_and(|g| {
            g.accounts.values().any(|a| {
                a.belongs_to_group(group_id)
                    && matches!(
                        a.health,
                        AccountHealth::Healthy | AccountHealth::ProbingFailback { .. }
                    )
            })
        })
    }

    /// Selects the highest-priority healthy account (Primary pool before Backup pool),
    /// preferring `ExecutionPath::FastPath` when priorities match.
    pub fn select_account(
        &self,
        req: &RouteRequest,
        excluded: &[String],
        now: Instant,
    ) -> Result<RouteDecision, CanonicalError> {
        let guard = self
            .state
            .read()
            .map_err(|_| CanonicalError::new(ErrorKind::Internal, 500, "router lock poisoned"))?;

        let group = guard.groups.get(&req.group_id).ok_or_else(|| {
            CanonicalError::new(
                ErrorKind::ModelNotFound,
                404,
                format!("未找到路由分组「{}」", req.group_id),
            )
        })?;

        if !group.supported_models.is_empty()
            && !group
                .supported_models
                .iter()
                .any(|m| m == "*" || m == &req.requested_model)
        {
            return Err(CanonicalError::new(
                ErrorKind::ModelNotFound,
                404,
                format!(
                    "分组「{}」未启用模型「{}」",
                    group.slug, req.requested_model
                ),
            ));
        }

        // 1. Check Sticky Session affinity first.
        if let Some(skey) = &req.sticky_key
            && let Some(acc_id) = self.sticky.get(skey, now)
            && !excluded.contains(&acc_id)
            && let Some(slot) = guard.accounts.get(&acc_id)
            && slot.belongs_to_group(&req.group_id)
            && slot.is_routable(now)
            && matches_capabilities(slot, req)
            && let Some((upstream_protocol, execution_path)) = slot
                .endpoint
                .select_upstream_protocol(req.ingress_protocol, &group.fallback_protocols)
        {
            return Ok(RouteDecision {
                account_id: slot.id.clone(),
                group_id: req.group_id.clone(),
                role: slot.role,
                upstream_protocol,
                execution_path,
                sticky_hit: true,
            });
        }

        // 2. Collect candidates from Primary pool first, falling back to Backup pool.
        let rr_seed = self.rr_counter.fetch_add(1, Ordering::Relaxed);
        for target_role in [AccountRole::Primary, AccountRole::Backup] {
            let mut candidates: Vec<(&AccountSlot, Protocol, ExecutionPath)> = guard
                .accounts
                .values()
                .filter(|slot| {
                    slot.belongs_to_group(&req.group_id)
                        && slot.role == target_role
                        && !excluded.contains(&slot.id)
                        && slot.is_routable(now)
                        && matches_capabilities(slot, req)
                })
                .filter_map(|slot| {
                    slot.endpoint
                        .select_upstream_protocol(req.ingress_protocol, &group.fallback_protocols)
                        .map(|(proto, path)| (slot, proto, path))
                })
                .collect();

            if candidates.is_empty() {
                continue;
            }

            candidates.sort_by(|(a, _, path_a), (b, _, path_b)| {
                let fast_a = usize::from(*path_a != ExecutionPath::FastPath);
                let fast_b = usize::from(*path_b != ExecutionPath::FastPath);
                a.priority
                    .cmp(&b.priority)
                    .then_with(|| fast_a.cmp(&fast_b))
                    .then_with(|| a.id.cmp(&b.id))
            });

            // Among candidates tied for best (priority, fast_path), rotate via rr_seed.
            let best_priority = candidates[0].0.priority;
            let best_fast = candidates[0].2 == ExecutionPath::FastPath;
            let tied_count = candidates
                .iter()
                .take_while(|(s, _, p)| {
                    s.priority == best_priority && (*p == ExecutionPath::FastPath) == best_fast
                })
                .count();
            let chosen_idx = (rr_seed as usize) % tied_count;
            let (slot, upstream_protocol, execution_path) = candidates[chosen_idx];

            if let Some(skey) = &req.sticky_key {
                self.sticky
                    .set(skey.clone(), slot.id.clone(), DEFAULT_STICKY_TTL, now);
            }

            return Ok(RouteDecision {
                account_id: slot.id.clone(),
                group_id: req.group_id.clone(),
                role: slot.role,
                upstream_protocol,
                execution_path,
                sticky_hit: false,
            });
        }

        Err(CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            503,
            format!(
                "分组「{}」暂无可用的健康上游渠道，请检查渠道配置或状态",
                group.slug
            ),
        ))
    }

    /// Updates account health on failure and returns whether the pipeline may fail over.
    pub fn report_failure(
        &self,
        account_id: &str,
        err: &CanonicalError,
        barrier: FirstByteBarrier,
        now: Instant,
    ) -> RetryDisposition {
        let disposition = err.retry_disposition(barrier);
        if let Ok(mut guard) = self.state.write() {
            let group_policy = guard
                .accounts
                .get(account_id)
                .and_then(|a| guard.groups.get(&a.group_id))
                .map(|g| g.failback_policy.clone())
                .unwrap_or_default();

            if let Some(slot) = guard.accounts.get_mut(account_id) {
                match err.kind {
                    ErrorKind::UpstreamAuthExpired => {
                        slot.health = AccountHealth::AuthExpired {
                            since: now,
                            reason: err.message.clone(),
                        };
                    }
                    ErrorKind::UpstreamUnavailable
                    | ErrorKind::UpstreamTimeout
                    | ErrorKind::RateLimited => {
                        if slot.role == AccountRole::Primary {
                            let next_probe_at = now + group_policy.interval_for_attempt(0);
                            slot.health = AccountHealth::ProbingFailback {
                                since: now,
                                attempt: 0,
                                next_probe_at,
                                reason: err.message.clone(),
                            };
                        } else {
                            let prev_failures = match &slot.health {
                                AccountHealth::Cooldown { failures, .. } => *failures,
                                _ => 0,
                            };
                            let failures = prev_failures.saturating_add(1);
                            let cooldown_secs = err
                                .retry_after_ms
                                .map(|ms| (ms / 1000).max(5))
                                .unwrap_or_else(|| (30 * (1u64 << (failures - 1).min(3))).min(300));
                            slot.health = AccountHealth::Cooldown {
                                until: now + Duration::from_secs(cooldown_secs),
                                failures,
                                reason: err.message.clone(),
                            };
                        }
                    }
                    _ => {}
                }
            }
        }
        disposition
    }

    /// Returns Primary account IDs whose failback active probe timer is due at `now`.
    pub fn due_failback_probes(&self, now: Instant) -> Vec<String> {
        let Ok(guard) = self.state.read() else {
            return Vec::new();
        };
        guard
            .accounts
            .values()
            .filter_map(|slot| match &slot.health {
                AccountHealth::ProbingFailback { next_probe_at, .. } if *next_probe_at <= now => {
                    Some(slot.id.clone())
                }
                _ => None,
            })
            .collect()
    }

    /// Applies the outcome of an active failback probe; healthy accounts immediately return to Primary pool.
    pub fn record_probe_result(
        &self,
        account_id: &str,
        healthy: bool,
        reason: Option<String>,
        now: Instant,
    ) {
        let Ok(mut guard) = self.state.write() else {
            return;
        };
        let policy = guard
            .accounts
            .get(account_id)
            .and_then(|a| guard.groups.get(&a.group_id))
            .map(|g| g.failback_policy.clone())
            .unwrap_or_default();

        if let Some(slot) = guard.accounts.get_mut(account_id) {
            if healthy {
                slot.health = AccountHealth::Healthy;
            } else if let AccountHealth::ProbingFailback {
                since,
                attempt,
                reason: prev_reason,
                ..
            } = &slot.health
            {
                let next_attempt = attempt.saturating_add(1);
                let next_probe_at = now + policy.interval_for_attempt(next_attempt);
                slot.health = AccountHealth::ProbingFailback {
                    since: *since,
                    attempt: next_attempt,
                    next_probe_at,
                    reason: reason.unwrap_or_else(|| prev_reason.clone()),
                };
            }
        }
    }
}

fn matches_capabilities(slot: &AccountSlot, req: &RouteRequest) -> bool {
    if req.require_thinking && !slot.capabilities.thinking {
        return false;
    }
    if req.require_vision && !slot.capabilities.vision {
        return false;
    }
    if req.require_image
        && !slot.capabilities.image_generation
        && !slot.endpoint.enabled_protocols.contains(&Protocol::OpenAiImage)
        && !slot.endpoint.enabled_protocols.contains(&Protocol::GeminiImage)
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::group::{FailbackPolicy, GroupCategory, GroupVisibility};
    use refract_ir::{CapabilityFlags, ProtocolEndpointConfig};

    fn make_slot(
        id: &str,
        group_id: &str,
        role: AccountRole,
        priority: u32,
        protocols: &[Protocol],
    ) -> AccountSlot {
        let mut endpoint = ProtocolEndpointConfig::new("https://api.example.com");
        for &p in protocols {
            endpoint = endpoint.with_enabled_protocol(p);
        }
        AccountSlot {
            id: id.to_string(),
            group_id: group_id.to_string(),
            group_ids: vec![group_id.to_string()],
            name: id.to_string(),
            role,
            priority,
            weight: 100,
            endpoint,
            capabilities: CapabilityFlags {
                streaming: true,
                thinking: true,
                ..CapabilityFlags::default()
            },
            health: AccountHealth::Healthy,
        }
    }

    #[test]
    fn primary_backup_priority_and_5m_10m_auto_failback_cycle() {
        let router = RouterEngine::default();
        router.register_group(GroupConfig {
            id: "grp_openai".into(),
            slug: "openai".into(),
            name: "OpenAI".into(),
            description: String::new(),
            category: GroupCategory::OpenAi,
            rate_multiplier_bps: 10000,
            supported_models: vec!["gpt-6-luna".into()],
            fallback_protocols: vec![Protocol::OpenAiChat, Protocol::OpenAiResponses],
            failback_policy: FailbackPolicy::default(), // 5m -> 10m -> 10m
            visibility: GroupVisibility::Public,
            min_profit_margin_bps: 0,
            model_mapping: Default::default(),
            system_prompt_enabled: false,
            system_prompt: String::new(),
            enabled: true,
            sort_order: 0,
            web_search_price_per_call_nano: None,
        });

        router.upsert_account(make_slot(
            "pri_1",
            "grp_openai",
            AccountRole::Primary,
            1,
            &[Protocol::OpenAiChat],
        ));
        router.upsert_account(make_slot(
            "pri_fast",
            "grp_openai",
            AccountRole::Primary,
            1,
            &[Protocol::OpenAiResponses, Protocol::OpenAiChat],
        ));
        router.upsert_account(make_slot(
            "bak_1",
            "grp_openai",
            AccountRole::Backup,
            1,
            &[Protocol::OpenAiChat],
        ));

        let t0 = Instant::now();
        let req = RouteRequest {
            group_id: "grp_openai".into(),
            ingress_protocol: Protocol::OpenAiResponses,
            requested_model: "gpt-6-luna".into(),
            sticky_key: Some("sess_1".into()),
            require_thinking: false,
            require_vision: false,
            require_image: false,
        };

        // Same priority=1: prefers `pri_fast` because it enables FastPath on OpenAiResponses.
        let d1 = router.select_account(&req, &[], t0).unwrap();
        assert_eq!(d1.account_id, "pri_fast");
        assert_eq!(d1.execution_path, ExecutionPath::FastPath);

        // Sticky hit returns `pri_fast` again.
        let d_sticky = router.select_account(&req, &[], t0 + Duration::from_secs(10)).unwrap();
        assert!(d_sticky.sticky_hit);
        assert_eq!(d_sticky.account_id, "pri_fast");

        // Simulate 503 Service temporarily unavailable on both Primary accounts before first byte.
        let err_503 = CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            503,
            "Service temporarily unavailable",
        )
        .with_upstream_meta(None, Some("api_error".into()), None);

        assert_eq!(
            router.report_failure("pri_fast", &err_503, FirstByteBarrier::PreFirstByte, t0),
            RetryDisposition::FailoverNextAccount
        );
        assert_eq!(
            router.report_failure("pri_1", &err_503, FirstByteBarrier::PreFirstByte, t0),
            RetryDisposition::FailoverNextAccount
        );

        // New selection automatically falls back to Backup pool (`bak_1`) via IrPath.
        let d_bak = router.select_account(&req, &[], t0 + Duration::from_secs(1)).unwrap();
        assert_eq!(d_bak.account_id, "bak_1");
        assert_eq!(d_bak.role, AccountRole::Backup);
        assert_eq!(d_bak.execution_path, ExecutionPath::IrPath);

        // Before 5 minutes, no probe is due.
        assert!(router.due_failback_probes(t0 + Duration::from_secs(299)).is_empty());

        // At 5 minutes (300s), probes are due; simulate `pri_fast` still failing probe #1.
        let t_5m = t0 + Duration::from_secs(300);
        let due_1 = router.due_failback_probes(t_5m);
        assert_eq!(due_1.len(), 2);
        router.record_probe_result("pri_fast", false, Some("still 503".into()), t_5m);

        // Next probe for `pri_fast` is scheduled +10 minutes (t_5m + 600s).
        let t_14m = t_5m + Duration::from_secs(599);
        assert!(!router.due_failback_probes(t_14m).contains(&"pri_fast".to_string()));
        let t_15m = t_5m + Duration::from_secs(600);
        assert!(router.due_failback_probes(t_15m).contains(&"pri_fast".to_string()));

        // Probe #2 succeeds -> `pri_fast` returns to Healthy and new traffic fails back to Primary.
        router.record_probe_result("pri_fast", true, None, t_15m);
        let req_new_sess = RouteRequest {
            sticky_key: Some("sess_2".into()),
            ..req
        };
        let d_recovered = router.select_account(&req_new_sess, &[], t_15m).unwrap();
        assert_eq!(d_recovered.account_id, "pri_fast");
        assert_eq!(d_recovered.role, AccountRole::Primary);

        // Committed first-byte barrier blocks failover even on 503.
        assert_eq!(
            router.report_failure("pri_fast", &err_503, FirstByteBarrier::Committed, t_15m),
            RetryDisposition::PostFirstByteFatal
        );
    }
}
