use std::{
    collections::HashMap,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use refract_ir::{
    CanonicalError, ErrorKind, ExecutionPath, FirstByteBarrier, Protocol, RetryDisposition,
};

use crate::{
    group::GroupConfig,
    pool::{
        AccountHealth, AccountRole, AccountSchedulingConstraints, AccountSlot,
        matches_model_pattern, resolve_wildcard_map,
    },
    sticky::{InMemoryStickyStore, StickyStore},
};

const DEFAULT_STICKY_TTL: Duration = Duration::from_secs(1800);

fn current_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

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
    constraints: HashMap<String, AccountSchedulingConstraints>,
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
            guard.constraints.remove(account_id);
        }
    }

    pub fn get_account(&self, account_id: &str) -> Option<AccountSlot> {
        self.state
            .read()
            .ok()
            .and_then(|g| g.accounts.get(account_id).cloned())
    }

    pub fn get_constraints(&self, account_id: &str) -> Option<AccountSchedulingConstraints> {
        self.state
            .read()
            .ok()
            .and_then(|g| g.constraints.get(account_id).cloned())
    }

    pub fn set_temp_unschedulable(
        &self,
        account_id: &str,
        until_epoch: Option<i64>,
        reason: Option<String>,
    ) {
        if let Ok(mut guard) = self.state.write() {
            let entry = guard.constraints.entry(account_id.to_string()).or_default();
            entry.temp_unschedulable_until_epoch = until_epoch;
            entry.temp_unschedulable_reason = reason;
        }
    }

    pub fn set_rate_limit_reset(&self, account_id: &str, reset_at_epoch: Option<i64>) {
        if let Ok(mut guard) = self.state.write() {
            let entry = guard.constraints.entry(account_id.to_string()).or_default();
            entry.rate_limit_reset_at_epoch = reset_at_epoch;
        }
    }

    pub fn set_overload_until(&self, account_id: &str, until_epoch: Option<i64>) {
        if let Ok(mut guard) = self.state.write() {
            let entry = guard.constraints.entry(account_id.to_string()).or_default();
            entry.overload_until_epoch = until_epoch;
        }
    }

    pub fn set_model_rate_limit(&self, account_id: &str, model: &str, until_epoch: i64) {
        if let Ok(mut guard) = self.state.write() {
            let entry = guard.constraints.entry(account_id.to_string()).or_default();
            entry.model_rate_limits_epoch.insert(model.to_string(), until_epoch);
        }
    }

    pub fn clear_account_blocks(&self, account_id: &str) {
        if let Ok(mut guard) = self.state.write() {
            if let Some(slot) = guard.accounts.get_mut(account_id) {
                slot.health = AccountHealth::Healthy;
            }
            if let Some(c) = guard.constraints.get_mut(account_id) {
                c.temp_unschedulable_until_epoch = None;
                c.temp_unschedulable_reason = None;
                c.rate_limit_reset_at_epoch = None;
                c.overload_until_epoch = None;
                c.model_rate_limits_epoch.clear();
            }
        }
    }

    pub fn update_account_quota(
        &self,
        account_id: &str,
        pct_5h: Option<f64>,
        reset_5h: Option<i64>,
        pct_7d: Option<f64>,
        reset_7d: Option<i64>,
    ) {
        if let Ok(mut guard) = self.state.write() {
            let entry = guard.constraints.entry(account_id.to_string()).or_default();
            if let Some(p) = pct_5h {
                entry.quota_5h_used_pct = Some(p);
            }
            if reset_5h.is_some() {
                entry.quota_5h_reset_at_epoch = reset_5h;
            }
            if let Some(p) = pct_7d {
                entry.quota_7d_used_pct = Some(p);
            }
            if reset_7d.is_some() {
                entry.quota_7d_reset_at_epoch = reset_7d;
            }
        }
    }

    pub fn update_account_limits(
        &self,
        account_id: &str,
        concurrency_limit: u32,
        pause_5h_threshold: f64,
        pause_7d_threshold: f64,
    ) {
        if let Ok(mut guard) = self.state.write() {
            let entry = guard.constraints.entry(account_id.to_string()).or_default();
            entry.concurrency_limit = concurrency_limit;
            entry.pause_5h_threshold = pause_5h_threshold;
            entry.pause_7d_threshold = pause_7d_threshold;
        }
    }

    pub fn update_account_inflight(&self, account_id: &str, inflight: u32) {
        if let Ok(mut guard) = self.state.write() {
            let entry = guard.constraints.entry(account_id.to_string()).or_default();
            entry.active_inflight = inflight;
        }
    }

    pub fn mark_account_used(&self, account_id: &str) {
        if let Ok(mut guard) = self.state.write() {
            let entry = guard.constraints.entry(account_id.to_string()).or_default();
            entry.last_used_epoch_ms = current_epoch_ms();
        }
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

    /// Selects the highest-priority healthy account (Layer 1 model routing -> Sticky -> Load/Weight/LRU pool),
    /// respecting temporary unschedulable windows, 5h/7d quotas, and FastPath preference.
    pub fn select_account(
        &self,
        req: &RouteRequest,
        excluded: &[String],
        now: Instant,
    ) -> Result<RouteDecision, CanonicalError> {
        let now_epoch = current_epoch_secs();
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
                .any(|m| matches_model_pattern(m, &req.requested_model))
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

        let is_slot_ready = |slot: &AccountSlot| -> bool {
            if !slot.belongs_to_group(&req.group_id)
                || excluded.contains(&slot.id)
                || !slot.is_routable(now)
                || !matches_capabilities(slot, req)
            {
                return false;
            }
            guard
                .constraints
                .get(&slot.id)
                .is_none_or(|c| c.is_available_for(&req.requested_model, now_epoch))
        };

        // Layer 1: Group model-to-account pinning (`model_routing`, supports prefix* wildcards).
        if let Some(pinned_ids) = resolve_wildcard_map(&group.model_routing, &req.requested_model)
            && !pinned_ids.is_empty()
        {
            let mut pinned_candidates: Vec<(&AccountSlot, Protocol, ExecutionPath, u64, i64)> =
                pinned_ids
                    .iter()
                    .filter_map(|aid| guard.accounts.get(aid))
                    .filter(|slot| is_slot_ready(slot))
                    .filter_map(|slot| {
                        let c = guard.constraints.get(&slot.id);
                        let load = c.map_or(0, |x| x.load_ratio_milli());
                        let lru = c.map_or(0, |x| x.last_used_epoch_ms);
                        slot.endpoint
                            .select_upstream_protocol(req.ingress_protocol, &group.fallback_protocols)
                            .map(|(proto, path)| (slot, proto, path, load, lru))
                    })
                    .collect();
            if !pinned_candidates.is_empty() {
                pinned_candidates.sort_by(|a, b| {
                    a.3.cmp(&b.3)
                        .then_with(|| a.0.priority.cmp(&b.0.priority))
                        .then_with(|| a.4.cmp(&b.4))
                });
                let (slot, upstream_protocol, execution_path, _, _) = pinned_candidates[0];
                return Ok(RouteDecision {
                    account_id: slot.id.clone(),
                    group_id: req.group_id.clone(),
                    role: slot.role,
                    upstream_protocol,
                    execution_path,
                    sticky_hit: false,
                });
            }
        }

        // Layer 2: Sticky Session affinity (with sliding renewal & full routability validation).
        if let Some(skey) = &req.sticky_key
            && let Some(acc_id) = self.sticky.get(skey, now)
            && let Some(slot) = guard.accounts.get(&acc_id)
            && is_slot_ready(slot)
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

        // Layer 3: Primary pool before Backup pool, sorted by (priority, load_bucket, fast_path, lru_weight).
        let rr_seed = self.rr_counter.fetch_add(1, Ordering::Relaxed);
        for target_role in [AccountRole::Primary, AccountRole::Backup] {
            let mut candidates: Vec<(&AccountSlot, Protocol, ExecutionPath, u64, i64)> = guard
                .accounts
                .values()
                .filter(|slot| slot.role == target_role && is_slot_ready(slot))
                .filter_map(|slot| {
                    let c = guard.constraints.get(&slot.id);
                    // Group load ratio into 10% buckets so LRU + weight spread evenly inside low load bands.
                    let load_bucket = c.map_or(0, |x| x.load_ratio_milli() / 100);
                    let lru = c.map_or(0, |x| x.last_used_epoch_ms);
                    slot.endpoint
                        .select_upstream_protocol(req.ingress_protocol, &group.fallback_protocols)
                        .map(|(proto, path)| (slot, proto, path, load_bucket, lru))
                })
                .collect();

            if candidates.is_empty() {
                continue;
            }

            candidates.sort_by(|(a, _, path_a, load_a, lru_a), (b, _, path_b, load_b, lru_b)| {
                let fast_a = usize::from(*path_a != ExecutionPath::FastPath);
                let fast_b = usize::from(*path_b != ExecutionPath::FastPath);
                a.priority
                    .cmp(&b.priority)
                    .then_with(|| load_a.cmp(load_b))
                    .then_with(|| fast_a.cmp(&fast_b))
                    .then_with(|| b.weight.cmp(&a.weight))
                    .then_with(|| lru_a.cmp(lru_b))
                    .then_with(|| a.id.cmp(&b.id))
            });

            // Among candidates tied at the best (priority, load_bucket, fast_path, weight), rotate cleanly or pick LRU.
            let best_priority = candidates[0].0.priority;
            let best_load = candidates[0].3;
            let best_fast = candidates[0].2 == ExecutionPath::FastPath;
            let best_weight = candidates[0].0.weight;
            let tied_count = candidates
                .iter()
                .take_while(|(s, _, p, l, _)| {
                    s.priority == best_priority
                        && *l == best_load
                        && (*p == ExecutionPath::FastPath) == best_fast
                        && s.weight == best_weight
                })
                .count();
            let chosen_idx = if candidates[0].4 != candidates[tied_count - 1].4 {
                0 // Prefer least-recently-used when LRU timestamps differ.
            } else {
                (rr_seed as usize) % tied_count
            };
            let (slot, upstream_protocol, execution_path, _, _) = candidates[chosen_idx];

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
            model_routing: Default::default(),
            fallback_group_id: None,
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
