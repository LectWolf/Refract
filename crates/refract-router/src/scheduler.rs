use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, RwLock,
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
        load_adjusted_weight, resolve_wildcard_map, weighted_index,
    },
    sticky::{InMemoryStickyStore, StickyStore},
};

pub const ACCOUNT_STICKY_TTL: Duration = Duration::from_secs(3600);

fn current_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}



#[derive(Debug, Clone)]
pub struct RouteRequest {
    pub group_id: String,
    pub ingress_protocol: Protocol,
    pub requested_model: String,
    pub sticky_key: Option<String>,
    pub required_account_id: Option<String>,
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

/// Layer 3 group router with weighted priority pools and auto-failback probing.
pub struct RouterEngine {
    state: RwLock<RouterState>,
    sticky: Arc<dyn StickyStore>,
    pending_sessions: Mutex<HashMap<String, (String, usize)>>,
    rr_counter: AtomicU64,
}

pub struct PendingSession {
    router: Arc<RouterEngine>,
    key: String,
}

impl Drop for PendingSession {
    fn drop(&mut self) {
        if let Ok(mut sessions) = self.router.pending_sessions.lock()
            && let Some((_, active)) = sessions.get_mut(&self.key)
        {
            *active -= 1;
            if *active == 0 {
                sessions.remove(&self.key);
            }
        }
    }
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
            pending_sessions: Mutex::new(HashMap::new()),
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

    /// Replace one configuration snapshot without losing live load or sticky waiters.
    pub fn replace_account_constraints(&self, id: &str, mut snapshot: AccountSchedulingConstraints) {
        if let Ok(mut guard) = self.state.write() {
            let current = guard.constraints.entry(id.to_owned()).or_default();
            snapshot.active_inflight = current.active_inflight;
            snapshot.sticky_waiting = current.sticky_waiting;
            snapshot.last_used = current.last_used;
            *current = snapshot;
        }
    }

    pub fn set_account_auth_error(&self, account_id: &str, auth_error: bool) {
        if let Ok(mut guard) = self.state.write() {
            guard.constraints.entry(account_id.to_string()).or_default().auth_error = auth_error;
        }
    }

    pub fn set_provider_quota(&self, account_id: &str, quota: crate::pool::AccountProviderQuota) {
        if let Ok(mut guard) = self.state.write() {
            guard.constraints.entry(account_id.to_string()).or_default().provider_quota = quota;
        }
    }

    pub fn next_routing_sequence(&self) -> u64 {
        self.rr_counter.fetch_add(1, Ordering::Relaxed)
    }

    pub fn session_account(&self, key: &str, now: Instant) -> Option<String> {
        self.sticky.get(key, now)
    }

    pub fn pending_session_account(&self, key: &str) -> Option<String> {
        self.pending_sessions.lock().ok()?.get(key).map(|(id, _)| id.clone())
    }

    pub fn hold_pending_session(self: &Arc<Self>, key: &str, id: &str) -> Option<PendingSession> {
        let mut sessions = self.pending_sessions.lock().ok()?;
        let (account, active) = sessions.entry(key.to_owned()).or_insert_with(|| (id.to_owned(), 0));
        if account != id {
            return None;
        }
        *active += 1;
        Some(PendingSession { router: self.clone(), key: key.into() })
    }

    pub fn remember_session(&self, key: String, id: String, now: Instant) {
        self.sticky.set(key, id, ACCOUNT_STICKY_TTL, now);
    }

    pub fn remember_routed_session(&self, key: &str, expected: Option<&str>, id: &str) -> bool {
        self.sticky.set_if_current(key, expected, id, ACCOUNT_STICKY_TTL, Instant::now())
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
            if let Some(slot) = guard.accounts.get_mut(account_id)
                && !matches!(slot.health, AccountHealth::Disabled { .. })
            {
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
        self.update_account_load(account_id, inflight, false);
    }

    pub fn update_account_load(&self, account_id: &str, inflight: u32, sticky_waiting: bool) {
        if let Ok(mut guard) = self.state.write() {
            let entry = guard.constraints.entry(account_id.to_string()).or_default();
            if inflight > entry.active_inflight {
                entry.last_used = Some(Instant::now());
            }
            entry.active_inflight = inflight;
            entry.sticky_waiting = sticky_waiting;
        }
    }

    pub fn account_last_used(&self, account_id: &str) -> Option<Instant> {
        self.state.read().ok()?.constraints.get(account_id)?.last_used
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

    /// Explains a backup selection without mutating routing, affinity or health.
    pub fn primary_blockers(
        &self,
        req: &RouteRequest,
        excluded: &HashMap<String, String>,
        backup_id: &str,
        now: Instant,
    ) -> Vec<(String, String, String)> {
        let Ok(guard) = self.state.read() else { return Vec::new(); };
        let Some(group) = guard.groups.get(&req.group_id) else { return Vec::new(); };
        let pinned_backup = resolve_wildcard_map(&group.model_routing, &req.requested_model)
            .is_some_and(|ids| ids.iter().any(|id| id == backup_id));
        let mut primary: Vec<_> = guard.accounts.values()
            .filter(|slot| slot.role == AccountRole::Primary && slot.belongs_to_group(&req.group_id))
            .collect();
        primary.sort_unstable_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
        let now_epoch = current_epoch_secs();
        primary.into_iter().map(|slot| {
            let reason = excluded.get(&slot.id).map(String::as_str)
                .or_else(|| match &slot.health {
                    AccountHealth::Cooldown { until, reason, .. } if *until > now => Some(reason.as_str()),
                    AccountHealth::ProbingFailback { reason, .. } => Some(reason.as_str()),
                    AccountHealth::AuthExpired { reason, .. } => Some(reason.as_str()),
                    AccountHealth::Disabled { reason } => Some(reason.as_str()),
                    _ => None,
                })
                .or_else(|| {
                    guard.constraints.get(&slot.id)
                        .and_then(|c| c.unavailable_reason(&req.requested_model, now_epoch))
                })
                .or_else(|| (!matches_capabilities(slot, req)).then_some("渠道不满足请求所需能力"))
                .or_else(|| slot.endpoint.select_model_upstream_protocol(
                    req.ingress_protocol, &group.fallback_protocols,
                    group.mapped_model(&req.requested_model).unwrap_or(&req.requested_model),
                )
                    .is_none().then_some("没有可用协议"))
                .unwrap_or(if pinned_backup { "模型路由指定备用渠道" } else { "未捕获选路时的具体原因" });
            (slot.id.clone(), slot.name.clone(), reason.to_string())
        }).collect()
    }

    /// Checks whether the selected channel replaced an otherwise applicable primary.
    pub fn replaced_unavailable_primary(
        &self,
        req: &RouteRequest,
        selected: &RouteDecision,
        failed_primaries: &[String],
        previous_binding: Option<&str>,
        now: Instant,
        primary_record_blocked: impl Fn(&AccountSlot, &GroupConfig) -> Option<bool>,
    ) -> bool {
        let Ok(guard) = self.state.read() else { return false; };
        let Some(group) = guard.groups.get(&req.group_id) else { return false; };
        let Some(selected_slot) = guard.accounts.get(&selected.account_id) else { return false; };
        let pins = resolve_wildcard_map(&group.model_routing, &req.requested_model);
        let selected_pinned = pins.is_some_and(|ids| ids.contains(&selected.account_id));
        if selected.role == AccountRole::Backup && selected_pinned && selected.sticky_hit {
            return false;
        }
        let now_epoch = current_epoch_secs();
        let mut blocked_primary = false;
        let mut ready_primary = false;
        for slot in guard.accounts.values().filter(|slot| {
            slot.role == AccountRole::Primary && slot.id != selected.account_id && slot.belongs_to_group(&req.group_id)
                && matches_capabilities(slot, req) && !matches!(slot.health, AccountHealth::Disabled { .. })
        }) {
            let pinned = pins.is_some_and(|ids| ids.contains(&slot.id));
            if selected.role == AccountRole::Backup && selected_pinned
                && (!pinned || slot.priority > selected_slot.priority)
            {
                continue;
            }
            let failed = failed_primaries.contains(&slot.id);
            let was_bound = previous_binding == Some(slot.id.as_str());
            // Without a binding, equal-priority peers can be selected by weight while healthy.
            let would_precede = (pinned && !selected_pinned)
                || (pinned == selected_pinned && slot.priority < selected_slot.priority);
            if selected.role == AccountRole::Primary && !failed
                && (selected.sticky_hit || (selected_pinned && !pinned)
                    || (!was_bound && (!would_precede || (previous_binding.is_some() && !pinned))))
            {
                continue;
            }
            let Some(record_blocked) = primary_record_blocked(slot, group) else { continue; };
            let blocked = failed || record_blocked || !slot.is_routable(now)
                || guard.constraints.get(&slot.id).is_some_and(|constraints| {
                    constraints.scheduling_block(&req.requested_model, now_epoch, true).is_some()
                });
            if selected.role == AccountRole::Primary {
                // An actual failed attempt proves the switch, even between equal-priority channels.
                if failed {
                    return true;
                }
                if was_bound && blocked {
                    return true;
                }
            }
            ready_primary |= !blocked;
            blocked_primary |= blocked && (selected.role == AccountRole::Primary
                || !selected_pinned || slot.priority < selected_slot.priority);
        }
        blocked_primary && !ready_primary
    }

    /// Read-only snapshot of a group, for handlers that must apply the same
    /// endpoint/model policy the scheduler enforces.
    pub fn group(&self, group_id: &str) -> Option<crate::group::GroupConfig> {
        let guard = self.state.read().ok()?;
        guard.groups.get(group_id).cloned()
    }

    /// Selects a healthy account using model pinning, role, priority, session affinity,
    /// and load-adjusted weights, subject to quota and availability limits.
    pub fn select_account(
        &self,
        req: &RouteRequest,
        excluded: &[String],
        now: Instant,
    ) -> Result<RouteDecision, CanonicalError> {
        self.select_account_with_sticky(req, excluded, now, None)
    }

    pub fn select_account_with_sticky(
        &self,
        req: &RouteRequest,
        excluded: &[String],
        now: Instant,
        persisted_sticky: Option<&str>,
    ) -> Result<RouteDecision, CanonicalError> {
        self.select_account_with_protocols(req, excluded, now, persisted_sticky, None, |slot, group| {
            slot.endpoint.select_model_upstream_protocol(
                req.ingress_protocol,
                &group.fallback_protocols,
                group.mapped_model(&req.requested_model).unwrap_or(&req.requested_model),
            )
        })
    }

    pub fn select_account_with_protocols(
        &self,
        req: &RouteRequest,
        excluded: &[String],
        now: Instant,
        persisted_sticky: Option<&str>,
        tool_account: Option<&str>,
        select_protocol: impl Fn(&AccountSlot, &crate::group::GroupConfig) -> Option<(Protocol, ExecutionPath)>,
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

        if !group.enabled {
            return Err(CanonicalError::new(ErrorKind::Forbidden, 403, "此分组已停用"));
        }
        if !group.supports_model(&req.requested_model) {
            return Err(CanonicalError::new(
                ErrorKind::ModelNotFound,
                404,
                format!(
                    "分组「{}」未启用模型「{}」",
                    group.name, req.requested_model
                ),
            ));
        }
        let endpoint_kind = refract_ir::EndpointKind::for_ingress(req.ingress_protocol);
        if !group.allows_endpoint(&req.requested_model, endpoint_kind) {
            return Err(CanonicalError::new(
                ErrorKind::ModelNotFound,
                404,
                format!(
                    "分组「{}」未为模型「{}」开放 {} 端点",
                    group.name, req.requested_model, endpoint_kind.label()
                ),
            ));
        }

        if let Some(id) = tool_account {
            return guard.accounts.get(id)
                .filter(|slot| !excluded.contains(&slot.id) && slot_is_ready(&guard, slot, req, now, now_epoch, false))
                .and_then(|slot| {
                    let (upstream_protocol, execution_path) = select_protocol(slot, group)?;
                    Some(RouteDecision {
                        account_id: slot.id.clone(),
                        group_id: group.id.clone(),
                        role: slot.role,
                        upstream_protocol,
                        execution_path,
                        sticky_hit: false,
                    })
                })
                .ok_or_else(|| CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "指定的联网工具渠道暂不可用"));
        }
        let is_slot_ready = |slot: &AccountSlot, allow_wait| -> bool {
            slot.belongs_to_group(&req.group_id) && !excluded.contains(&slot.id)
                && slot_is_ready(&guard, slot, req, now, now_epoch, allow_wait)
        };
        let sequence = self.next_routing_sequence();
        let candidate = |slot: &AccountSlot| {
            let (protocol, path) = select_protocol(slot, group)?;
            let (inflight, limit) = guard.constraints.get(&slot.id)
                .map_or((0, 0), |c| (c.active_inflight, c.concurrency_limit));
            let weight = load_adjusted_weight(slot.weight, inflight, limit);
            Some((protocol, path, weight))
        };
        if let Some(id) = &req.required_account_id {
            return guard.accounts.get(id)
                .filter(|slot| is_slot_ready(slot, true))
                .and_then(|slot| {
                    let (upstream_protocol, execution_path, _) = candidate(slot)?;
                    (execution_path == ExecutionPath::FastPath).then(|| RouteDecision {
                        account_id: slot.id.clone(),
                        group_id: req.group_id.clone(),
                        role: slot.role,
                        upstream_protocol,
                        execution_path,
                        sticky_hit: true,
                    })
                })
                .ok_or_else(|| CanonicalError::new(ErrorKind::UpstreamUnavailable, 503,
                    "此次续接的原渠道暂不可用，请稍后重试，或发送完整上下文开启新请求"));
        }
        let pick = |mut choices: Vec<(&AccountSlot, Protocol, ExecutionPath, u64)>| {
            choices.sort_unstable_by(|(a, _, path_a, _), (b, _, path_b, _)| {
                a.priority.cmp(&b.priority)
                    .then_with(|| (*path_a != ExecutionPath::FastPath).cmp(&(*path_b != ExecutionPath::FastPath)))
                    .then_with(|| a.id.cmp(&b.id))
            });
            let priority = choices.first()?.0.priority;
            let eligible = choices.iter().take_while(|(account, _, _, _)| account.priority == priority);
            let index = weighted_index(eligible.map(|(_, _, _, weight)| *weight), sequence)?;
            let mut chosen = choices[index];
            let last_used = |slot: &AccountSlot| guard.constraints.get(&slot.id).and_then(|c| c.last_used);
            for &peer in choices.iter().take_while(|(slot, _, _, _)| slot.priority == priority) {
                if peer.3 == chosen.3 && last_used(peer.0) < last_used(chosen.0) {
                    chosen = peer;
                }
            }
            let (slot, upstream_protocol, execution_path, _) = chosen;
            Some(RouteDecision {
                account_id: slot.id.clone(),
                group_id: req.group_id.clone(),
                role: slot.role,
                upstream_protocol,
                execution_path,
                sticky_hit: false,
            })
        };

        let pinned = resolve_wildcard_map(&group.model_routing, &req.requested_model);
        let pinned_slots = || pinned.into_iter().flatten().filter_map(|id| guard.accounts.get(id));
        let sticky_slot = req.sticky_key.as_deref()
            .and_then(|key| self.sticky.get(key, now)
                .or_else(|| persisted_sticky.map(str::to_owned))
                .or_else(|| self.pending_session_account(key)))
            .and_then(|id| guard.accounts.get(&id))
            .filter(|slot| is_slot_ready(slot, true));
        let sticky_decision = |slot: &AccountSlot| {
            let (upstream_protocol, execution_path, _) = candidate(slot)?;
            Some(RouteDecision {
                account_id: slot.id.clone(), group_id: req.group_id.clone(),
                role: slot.role, upstream_protocol, execution_path, sticky_hit: true,
            })
        };

        // Keep established sessions within their eligible pool across numeric priority changes.
        if let Some(slot) = sticky_slot.filter(|slot| pinned.is_some_and(|ids| ids.contains(&slot.id)))
            && let Some(decision) = sticky_decision(slot)
        {
            return Ok(decision);
        }
        if let Some(decision) = pick(pinned_slots()
            .filter(|slot| is_slot_ready(slot, false))
            .filter_map(|slot| candidate(slot).map(|(protocol, path, weight)| (slot, protocol, path, weight)))
            .collect())
        {
            return Ok(decision);
        }
        if let Some(slot) = sticky_slot
            && (slot.role == AccountRole::Primary || !guard.accounts.values().any(|peer| {
                peer.role == AccountRole::Primary
                    && is_slot_ready(peer, false) && candidate(peer).is_some()
            }))
            && let Some(decision) = sticky_decision(slot)
        {
            return Ok(decision);
        }

        for role in [AccountRole::Primary, AccountRole::Backup] {
            let candidates = guard.accounts.values()
                .filter(|slot| slot.role == role && is_slot_ready(slot, false))
                .filter_map(|slot| candidate(slot).map(|(protocol, path, weight)| (slot, protocol, path, weight)))
                .collect();
            if let Some(decision) = pick(candidates) {
                return Ok(decision);
            }
        }

        Err(CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            503,
            format!(
                "分组「{}」暂无可用的健康上游渠道，请检查渠道配置或状态",
                group.name
            ),
        ))
    }

    pub fn can_dispatch(&self, req: &RouteRequest, account_id: &str, now: Instant) -> bool {
        self.state.read().ok().is_some_and(|guard| {
            guard.groups.get(&req.group_id).is_some_and(|group| {
                group.enabled && group.supports_model(&req.requested_model)
                    && guard.accounts.get(account_id).is_some_and(|slot| {
                        slot.belongs_to_group(&req.group_id)
                            && slot_is_ready(&guard, slot, req, now, current_epoch_secs(), true)
                            && slot.endpoint.select_model_upstream_protocol(
                                req.ingress_protocol, &group.fallback_protocols,
                                group.mapped_model(&req.requested_model).unwrap_or(&req.requested_model),
                            ).is_some_and(|(_, path)| {
                                req.required_account_id.is_none() || path == ExecutionPath::FastPath
                            })
                    })
            })
        })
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
                                probe_error: None,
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

        if let Some(slot) = guard.accounts.get_mut(account_id)
            && let AccountHealth::ProbingFailback {
                since,
                attempt,
                reason: prev_reason,
                probe_error,
                ..
            } = &slot.health
        {
            if healthy {
                slot.health = AccountHealth::Healthy;
                return;
            }
            let next_attempt = attempt.saturating_add(1);
            let next_probe_at = now + policy.interval_for_attempt(next_attempt);
            slot.health = AccountHealth::ProbingFailback {
                since: *since,
                attempt: next_attempt,
                next_probe_at,
                reason: prev_reason.clone(),
                probe_error: reason.or_else(|| probe_error.clone()),
            };
        }
    }
}

fn slot_is_ready(
    state: &RouterState,
    slot: &AccountSlot,
    req: &RouteRequest,
    now: Instant,
    now_epoch: i64,
    allow_wait: bool,
) -> bool {
    slot.is_routable(now)
        && matches_capabilities(slot, req)
        && state.constraints.get(&slot.id).is_none_or(|constraints| {
            constraints.scheduling_block(&req.requested_model, now_epoch, allow_wait).is_none()
        })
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
    fn backup_compensation_requires_an_applicable_primary_outage() {
        let router = RouterEngine::default();
        let mut group = GroupConfig {
            id: "group".into(),
            slug: "group".into(),
            name: "Group".into(),
            description: String::new(),
            category: GroupCategory::OpenAi,
            rate_multiplier_bps: 10_000,
            supported_models: vec!["test-model".into()],
            restrict_models: false,
            fallback_protocols: vec![Protocol::OpenAiChat],
            failback_policy: FailbackPolicy::default(),
            visibility: GroupVisibility::Public,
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
            model_endpoints: Default::default(),
        };
        let model = "test-model";
        router.register_group(group.clone());
        for (id, role, priority) in [
            ("primary", AccountRole::Primary, 0),
            ("second", AccountRole::Primary, 0),
            ("backup", AccountRole::Backup, 1),
        ] {
            router.upsert_account(make_slot(id, &group.id, role, priority, &[Protocol::OpenAiChat]));
        }
        let req = RouteRequest {
            group_id: group.id.clone(),
            requested_model: model.into(),
            ingress_protocol: Protocol::OpenAiChat,
            sticky_key: Some("unbound-session".into()),
            required_account_id: None,
            require_thinking: false,
            require_vision: false,
            require_image: false,
        };
        let now = Instant::now();
        let primary_exclusions = ["primary".to_owned(), "second".to_owned()];
        let backup = router.select_account(&req, &primary_exclusions, now).unwrap();
        let qualifies = |failed: &[String]| router.replaced_unavailable_primary(
            &req, &backup, failed, None, now, |_, _| Some(false),
        );
        assert!(!qualifies(&[]));
        assert!(!qualifies(&primary_exclusions[..1]));
        assert!(qualifies(&primary_exclusions));
        router.set_account_auth_error("primary", true);
        router.set_account_auth_error("second", true);
        assert!(qualifies(&[]));
        assert!(!router.replaced_unavailable_primary(
            &req, &backup, &[], None, now, |_, _| None,
        ));

        group.model_routing.insert(model.into(), vec!["backup".into()]);
        router.register_group(group.clone());
        assert!(!qualifies(&primary_exclusions));
        group.model_routing.insert(model.into(), vec!["primary".into(), "backup".into()]);
        router.register_group(group.clone());
        assert!(qualifies(&[]));
        router.remember_session("unbound-session".into(), "backup".into(), now);
        let sticky_backup = router.select_account(&req, &[], now).unwrap();
        assert!(sticky_backup.sticky_hit);
        assert!(!router.replaced_unavailable_primary(
            &req, &sticky_backup, &[], None, now, |_, _| Some(false),
        ));

        group.model_routing.clear();
        router.register_group(group);
        router.set_account_auth_error("second", false);
        let second = router.select_account(&req, &[], now).unwrap();
        assert_eq!(second.account_id, "second");
        let primary_switch = |failed: &[String], binding| router.replaced_unavailable_primary(
            &req, &second, failed, binding, now, |_, _| Some(false),
        );
        assert!(!primary_switch(&[], None), "equal-priority selection without affinity");
        assert!(primary_switch(&[], Some("primary")), "the bound primary is down");
        router.set_account_auth_error("primary", false);
        assert!(!primary_switch(&[], Some("primary")), "healthy affinity alone cannot waive billing");
        assert!(primary_switch(&primary_exclusions[..1], None), "an attempted primary failed");
    }

    #[test]
    fn primary_backup_priority_and_5m_10m_auto_failback_cycle() {
        let router = Arc::new(RouterEngine::default());
        router.register_group(GroupConfig {
            id: "grp_openai".into(),
            slug: "openai".into(),
            name: "OpenAI".into(),
            description: String::new(),
            category: GroupCategory::OpenAi,
            rate_multiplier_bps: 10000,
            supported_models: vec!["gpt-6-luna".into()],
            restrict_models: false,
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
            web_fetch_price_per_call_nano: None,
            web_tool_channels: Default::default(),
            deepseek_chat_compatibility: Default::default(),
            model_routing: Default::default(),
            fallback_group_id: None,
            model_endpoints: Default::default(),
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
            required_account_id: None,
            require_thinking: false,
            require_vision: false,
            require_image: false,
        };

        // The first draw selects the account that directly supports OpenAiResponses.
        let d1 = router.select_account(&req, &[], t0).unwrap();
        assert_eq!(d1.account_id, "pri_fast");
        assert_eq!(d1.execution_path, ExecutionPath::FastPath);
        let pending = router.hold_pending_session("sess_1", "pri_fast").unwrap();
        let concurrent = router.hold_pending_session("sess_1", "pri_fast").unwrap();
        assert!(router.hold_pending_session("sess_1", "pri_1").is_none());
        assert!(router.session_account("sess_1", t0).is_none());
        drop(pending);
        let while_streaming = router.select_account(&req, &[], t0).unwrap();
        assert!(while_streaming.sticky_hit);
        assert_eq!(while_streaming.account_id, "pri_fast");
        drop(concurrent);
        assert!(router.pending_session_account("sess_1").is_none());
        router.remember_session("sess_1".into(), d1.account_id, t0);

        // Sticky hit returns `pri_fast` again.
        let d_sticky = router.select_account(&req, &[], t0 + Duration::from_secs(10)).unwrap();
        assert!(d_sticky.sticky_hit);
        assert_eq!(d_sticky.account_id, "pri_fast");

        // Equal live weights prefer the account that has been idle longer.
        let mut unbound = req.clone();
        unbound.sticky_key = None;
        router.update_account_inflight("pri_fast", 1);
        router.update_account_inflight("pri_fast", 0);
        assert!((0..8).all(|_| router.select_account(&unbound, &[], t0).unwrap().account_id == "pri_1"));

        // Both direct and convertible channels share traffic at the same priority.
        let mut direct = make_slot("pri_fast", "grp_openai", AccountRole::Primary, 1, &[Protocol::OpenAiResponses]);
        direct.weight = 300;
        router.upsert_account(direct);
        router.update_account_limits("pri_fast", 5, 100.0, 100.0);
        let direct_share = || (0..1000).filter(|_| router.select_account(&unbound, &[], t0).unwrap().account_id == "pri_fast").count();
        assert!((745..=755).contains(&direct_share()));
        router.update_account_inflight("pri_fast", 4);
        assert!((370..=380).contains(&direct_share()));
        router.update_account_inflight("pri_fast", 5);
        assert!(router.select_account(&req, &[], t0).unwrap().sticky_hit);
        assert_eq!(router.select_account(&unbound, &[], t0).unwrap().account_id, "pri_1");
        router.update_account_load("pri_fast", 4, true);
        assert_eq!(router.select_account(&unbound, &[], t0).unwrap().account_id, "pri_1");
        router.set_account_auth_error("pri_fast", true);
        assert_eq!(router.select_account(&req, &[], t0).unwrap().account_id, "pri_1");
        router.set_account_auth_error("pri_fast", false);
        router.update_account_inflight("pri_fast", 0);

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
        assert!(matches!(
            router.get_account("pri_fast").unwrap().health,
            AccountHealth::ProbingFailback { reason, probe_error: Some(probe), .. }
                if reason == err_503.message && probe == "still 503"
        ));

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
