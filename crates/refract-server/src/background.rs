use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use refract_ir::Protocol;
use refract_upstream::execute_health_probe;
use tracing::{info, warn};

use crate::state::AppState;

/// Periodically checks failed Primary accounts whose failback probe interval (5m -> 10m -> 10m) is due.
pub fn spawn_failback_probe_loop(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(30));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let now = Instant::now();
            let due_ids = state.router.due_failback_probes(now);
            for acc_id in due_ids {
                let runtime = {
                    let guard = state.records.read().await;
                    guard.runtimes.get(&acc_id).cloned()
                };
                let Some(rt) = runtime else {
                    continue;
                };
                let Ok(client) = state.clients.client_for(&rt.proxy).await else {
                    continue;
                };
                let probe_proto = rt
                    .endpoint
                    .enabled_protocols
                    .iter()
                    .copied()
                    .next()
                    .unwrap_or(Protocol::OpenAiChat);
                let base = rt.endpoint.base_url.trim_end_matches('/');
                let probe_url = format!("{base}/v1/models");
                let auth_headers = state
                    .creds
                    .resolve_auth_headers(&acc_id, probe_proto, false)
                    .await
                    .unwrap_or_default();

                let healthy = execute_health_probe(
                    &client,
                    &probe_url,
                    &auth_headers,
                    Duration::from_secs(10),
                )
                .await;
                if healthy {
                    info!(account_id = %acc_id, "Primary account recovered, auto-failing back");
                    state.router.record_probe_result(&acc_id, true, None, Instant::now());
                } else {
                    warn!(account_id = %acc_id, "Primary account failback probe still failing");
                    state.router.record_probe_result(
                        &acc_id,
                        false,
                        Some("failback probe failed".to_string()),
                        Instant::now(),
                    );
                }
            }
        }
    });
}

/// Ensures daily partitions exist and drops expired `request_logs_YYYYMMDD` partitions in PG 18.
pub fn spawn_log_partition_maintenance_loop(state: AppState) {
    let Some(pg) = state.pg.clone() else {
        return;
    };
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(6 * 3600));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if let Err(e) = pg.ensure_daily_log_partitions(7).await {
                warn!("failed ensuring daily log partitions: {e}");
            }
            match pg.get_log_retention_days().await {
                Ok(days) => {
                    if let Ok(dropped) = pg.drop_expired_log_partitions(days).await
                        && !dropped.is_empty()
                    {
                        info!(?dropped, retention_days = days, "dropped expired request_logs partitions");
                    }
                }
                Err(e) => warn!("failed reading log_retention_days: {e}"),
            }
        }
    });
}

/// Periodically runs upstream billing rate probe across enabled API-key accounts according to `upstream_rate_probe`.
pub fn spawn_upstream_rate_probe_loop(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let cfg = {
                let guard = state.records.read().await;
                guard.site_settings.upstream_rate_probe.clone()
            };
            if !cfg.enabled {
                continue;
            }
            let interval_secs = (cfg.interval_minutes.clamp(5, 1440) as i64) * 60;
            let last_run = state.upstream_probe_status.read().await.last_run_at;
            let is_due = last_run
                .is_none_or(|t| (chrono::Utc::now() - t).num_seconds() >= interval_secs);
            if is_due {
                let status = crate::routes::probe_all_upstream_rates(&state).await;
                if status.synced_count > 0 {
                    info!(
                        probed = status.probed_count,
                        synced = status.synced_count,
                        "upstream multiplier probe cycle synced rates"
                    );
                }
            }
        }
    });
}

/// Periodically probes upstream account balances for channels with `balance_probe.interval_secs > 0`,
/// updating `last_balance` and automatically toggling `upstream_balance_low` temporary isolation.
pub fn spawn_balance_probe_loop(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let now = chrono::Utc::now();
            let due_ids: Vec<String> = {
                let guard = state.records.read().await;
                guard
                    .accounts
                    .values()
                    .filter(|acc| acc.enabled)
                    .filter(|acc| {
                        acc.balance_probe.as_ref().is_some_and(|cfg| {
                            cfg.interval_secs > 0
                                && acc.last_balance_checked_at.is_none_or(|t| {
                                    (now - t).num_seconds() >= cfg.interval_secs as i64
                                })
                        })
                    })
                    .map(|acc| acc.id.clone())
                    .collect()
            };
            for aid in due_ids {
                if let Err(e) = crate::routes::probe_single_account_balance(&state, &aid, None).await {
                    warn!(account_id = %aid, error = %e.message, "scheduled balance probe failed");
                }
            }
        }
    });
}

/// Periodically queries 5h/7d quota snapshots for enabled OAuth accounts (ChatGPT Codex & Claude),
/// refreshing on startup/missing snapshot, after window resets expire, or every 5 minutes.
pub fn spawn_oauth_quota_probe_loop(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_attempted: HashMap<String, Instant> = HashMap::new();
        loop {
            ticker.tick().await;
            let now = chrono::Utc::now();
            let now_inst = Instant::now();
            let due_ids: Vec<String> = {
                let guard = state.records.read().await;
                guard
                    .accounts
                    .values()
                    .filter(|acc| {
                        acc.enabled
                            && (acc.credential_kind.starts_with("oauth")
                                || acc.account_type == "oauth")
                    })
                    .filter(|acc| {
                        let has_expired_active_window = acc.oauth_quota.as_ref().is_some_and(|q| {
                            q.window_5h_reset_at
                                .is_some_and(|r| r <= now && q.window_5h_used_pct.unwrap_or(0) > 0)
                                || q.window_7d_reset_at.is_some_and(|r| {
                                    r <= now && q.window_7d_used_pct.unwrap_or(0) > 0
                                })
                        });
                        let min_cooldown_secs = if has_expired_active_window { 60 } else { 300 };
                        let cooldown_ok = last_attempted
                            .get(&acc.id)
                            .is_none_or(|t| now_inst.duration_since(*t).as_secs() >= min_cooldown_secs);
                        if !cooldown_ok {
                            return false;
                        }
                        match &acc.oauth_quota {
                            None => true,
                            Some(_) if has_expired_active_window => true,
                            Some(q) => q
                                .updated_at
                                .is_none_or(|t| (now - t).num_seconds() >= 300),
                        }
                    })
                    .map(|acc| acc.id.clone())
                    .collect()
            };
            for aid in due_ids {
                last_attempted.insert(aid.clone(), now_inst);
                if let Err(e) = crate::routes::probe_account_usage_for_id(&state, &aid).await {
                    warn!(account_id = %aid, error = %e.message, "scheduled oauth 5h/7d quota probe failed");
                }
            }
        }
    });
}
