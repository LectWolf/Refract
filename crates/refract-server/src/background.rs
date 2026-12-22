use std::{
    cmp::Ordering,
    collections::HashMap,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use refract_ir::{CanonicalError, ErrorKind, Protocol, ProtocolProbeStatus};
use refract_upstream::{
    compare_codex_versions, execute_health_probe, is_codex_backend_url, normalize_codex_client_version,
    probe_single_protocol,
};
use serde::Serialize;
use serde_json::Value;
use tracing::{info, warn};

use crate::state::{AppState, effective_codex_client_version, sync_runtime_codex_version};

pub fn spawn_group_picker_cache_loop(state: AppState) {
    crate::group_cache::spawn_refresh(state);
}

#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
enum BalanceAlertTarget {
    Tenant(uuid::Uuid),
    Channel(String),
}

pub fn spawn_low_balance_email_loop(state: AppState) {
    use futures_util::StreamExt;

    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            if state.node_control.paused() || state.node_control.draining() { continue; }
            let mut pending = {
                let guard = state.records.read().await;
                if guard.site_settings.smtp.host.trim().is_empty() {
                    continue;
                }
                let now = Utc::now();
                let users = guard.tenants.values().filter_map(|tenant| {
                    let alert = &tenant.balance_alert;
                    let since = alert.cycle.due(now)?;
                    (tenant.active && tenant.email.as_deref().is_some_and(crate::smtp::valid_smtp_recipient)
                        && alert.enabled && tenant.balance_nano_cny < alert.threshold_nano_cny)
                        .then_some((since, BalanceAlertTarget::Tenant(tenant.id)))
                });
                let alert = &guard.site_settings.channel_balance_alert;
                let has_admin_recipient = guard.admin_notification_recipients().next().is_some();
                let channels = guard.accounts.values().filter_map(|account| {
                    let since = account.balance_alert_cycle.due(now)?;
                    (alert.enabled && has_admin_recipient
                        && alert.balance_nano_cny(account).is_some_and(|balance| balance < alert.threshold_nano_cny))
                        .then(|| (since, BalanceAlertTarget::Channel(account.id.clone())))
                });
                users.chain(channels).collect::<Vec<_>>()
            };
            pending.sort_unstable();
            let results = futures_util::stream::iter(pending.into_iter().take(24))
                .map(|(since, target)| send_balance_alert(&state, since, target))
                .buffer_unordered(4)
                .collect::<Vec<_>>()
                .await;
            if results.into_iter().any(|changed| changed) {
                state.persist_site_state().await;
            }
        }
    });
}

async fn send_balance_alert(state: &AppState, since: DateTime<Utc>, target: BalanceAlertTarget) -> bool {
    use crate::smtp::{CHANNEL_LOW_BALANCE_TEMPLATE, LOW_BALANCE_TEMPLATE, balance_email_amount};

    let (smtp, recipients, subject, html, threshold) = {
        let guard = state.records.read().await;
        let site = &guard.site_settings;
        if site.smtp.host.trim().is_empty() {
            return false;
        }
        let (template, label, balance, threshold, recipients) = match &target {
            BalanceAlertTarget::Tenant(id) => {
                let Some(tenant) = guard.tenants.get(id).filter(|tenant| tenant.active) else {
                    return false;
                };
                let alert = &tenant.balance_alert;
                if !alert.enabled || alert.cycle.due(Utc::now()) != Some(since) || tenant.balance_nano_cny >= alert.threshold_nano_cny {
                    return false;
                }
                let Some(email) = tenant.email.as_deref().filter(|email| crate::smtp::valid_smtp_recipient(email)) else {
                    return false;
                };
                (LOW_BALANCE_TEMPLATE, ("username", tenant.username.as_str()), tenant.balance_nano_cny,
                    alert.threshold_nano_cny, vec![email.to_owned()])
            }
            BalanceAlertTarget::Channel(id) => {
                let alert = &site.channel_balance_alert;
                let Some(account) = guard.accounts.get(id).filter(|account| account.balance_alert_cycle.due(Utc::now()) == Some(since)) else {
                    return false;
                };
                let Some(balance) = alert.balance_nano_cny(account).filter(|balance| alert.enabled && *balance < alert.threshold_nano_cny) else {
                    return false;
                };
                let mut emails: Vec<_> = guard.admin_notification_recipients().map(|(_, email)| email.to_owned()).collect();
                emails.sort_unstable();
                emails.dedup();
                if emails.is_empty() {
                    return false;
                }
                (CHANNEL_LOW_BALANCE_TEMPLATE, ("channel_name", account.name.as_str()), balance,
                    alert.threshold_nano_cny, emails)
            }
        };
        let (subject, html) = crate::smtp::render_configured_email(&site.smtp, template, None, &[
            ("site_name", site.site_name.as_str()),
            ("contact_text", site.contact_text.as_str()),
            ("balance", &balance_email_amount(balance)),
            ("threshold", &balance_email_amount(threshold)),
            label,
        ]);
        (site.smtp.clone(), recipients, subject, html, threshold)
    };
    let emails: Vec<_> = recipients.iter().map(String::as_str).collect();
    let sent = crate::smtp::send_smtp_html_email_to_recipients(&smtp, &emails, &subject, &html).await.is_ok();
    if !sent {
        warn!(?target, "Failed to send low balance reminder");
    }
    let mut guard = state.records.write().await;
    let cycle = match &target {
        BalanceAlertTarget::Tenant(id) => guard.tenants.get_mut(id)
            .filter(|tenant| tenant.balance_alert.threshold_nano_cny == threshold
                && tenant.email.as_ref() == recipients.first())
            .map(|tenant| &mut tenant.balance_alert.cycle),
        BalanceAlertTarget::Channel(id) => guard.accounts.get_mut(id).map(|account| &mut account.balance_alert_cycle),
    };
    cycle.is_some_and(|cycle| cycle.complete(since, sent))
}

/// Checks enabled OAuth accounts every minute, including idle accounts, and
/// refreshes credentials within five minutes of expiry.
pub fn spawn_oauth_refresh_loop(state: AppState) {
    use futures_util::StreamExt;

    tokio::spawn(async move {
        const TICK: Duration = Duration::from_secs(60);
        const WINDOW_SECS: i64 = 300;
        let mut failures: HashMap<String, (i64, u32)> = HashMap::new();
        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if state.node_control.paused() || state.node_control.draining() { continue; }
            let eligible: std::collections::HashSet<_> = {
                let records = state.records.read().await;
                records.accounts.values()
                    .filter(|account| account.enabled && records.runtimes.contains_key(&account.id))
                    .filter(|account| account.auth_error.as_deref() != Some(crate::state::OPENAI_REFRESH_REAUTHORIZE))
                    .map(|account| account.id.clone())
                    .collect()
            };
            failures.retain(|account_id, _| eligible.contains(account_id));
            let now = refract_upstream::auth::now_epoch_secs();
            let due: Vec<_> = state.creds.oauth_accounts().await.into_iter()
                .filter(|(id, _, expires_at, has_refresh_token)| {
                    *has_refresh_token && now + WINDOW_SECS >= *expires_at && eligible.contains(id)
                        && failures.get(id).is_none_or(|(retry_at, _)| now >= *retry_at)
                })
                .collect();
            let mut results = futures_util::stream::iter(due)
                .map(|(account_id, provider, ..)| {
                    let state = &state;
                    async move {
                        let result = state.creds.refresh_if_due(&account_id, WINDOW_SECS).await;
                        (account_id, provider, result)
                    }
                })
                .buffer_unordered(4);
            while let Some((account_id, provider, result)) = results.next().await {
                match result {
                    Ok(_) => {
                        failures.remove(&account_id);
                    }
                    Err(error) => {
                        let attempt = failures.get(&account_id).map(|(_, n)| *n).unwrap_or(0) + 1;
                        let ceiling = if provider == refract_upstream::OAuthProvider::ChatGptCodex { 120 } else { 600 };
                        let delay = (30u64 << attempt.min(4)).min(ceiling);
                        warn!(
                            account_id = %account_id,
                            "OAuth 后台刷新失败（{}s 后重试）: {}",
                            delay,
                            error.message
                        );
                        let retry_at = refract_upstream::auth::now_epoch_secs() + delay as i64;
                        failures.insert(account_id, (retry_at, attempt));
                    }
                }
            }
        }
    });
}

pub fn spawn_oauth_persistence_loop(state: AppState) {
    tokio::spawn(async move {
        loop {
            state.creds.wait_for_refresh().await;
            if state.apply_oauth_refresh_updates().await {
                state.persist_site_state().await;
            }
        }
    });
}

pub fn spawn_model_protocol_persistence_loop(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(30));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            if state.node_control.paused() || state.node_control.draining() { continue; }
            state.flush_model_protocol_observations().await;
        }
    });
}

/// Periodically checks failed Primary accounts whose failback probe interval (5m -> 10m -> 10m) is due.
pub fn spawn_failback_probe_loop(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(30));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if state.node_control.paused() || state.node_control.draining() { continue; }
            let now = Instant::now();
            let due_ids = state.router.due_failback_probes(now);
            for acc_id in due_ids {
                let (runtime, account) = {
                    let guard = state.records.read().await;
                    (guard.runtimes.get(&acc_id).cloned(), guard.accounts.get(&acc_id).cloned())
                };
                let (Some(rt), Some(account)) = (runtime, account) else {
                    continue;
                };
                if !account.enabled {
                    continue;
                }
                let failure = async {
                    let client = rt.client(&state.clients).await.map_err(|error| error.message)?;
                    let is_codex = is_codex_backend_url(&rt.endpoint.base_url);
                    let probe_proto = if is_codex {
                        Protocol::OpenAiResponses
                    } else {
                        rt.endpoint.enabled_protocols.first().copied().unwrap_or(Protocol::OpenAiChat)
                    };
                    let auth_headers = state.creds.resolve_auth_headers(&acc_id, probe_proto, false)
                        .await.map_err(|error| error.message)?;
                    if !is_codex {
                        let base = rt.endpoint.base_url.trim_end_matches('/');
                        let url = format!("{}/v1/models", base.trim_end_matches("/v1"));
                        return execute_health_probe(&client, &url, &auth_headers, Duration::from_secs(10))
                            .await.then_some(()).ok_or_else(|| "模型列表探测失败".to_string());
                    }
                    let model = crate::routes::pick_probe_model_for_account(&account, probe_proto, None, None);
                    let model = account.model_mapping.get(&model).unwrap_or(&model);
                    match probe_single_protocol(&client, &rt.endpoint, probe_proto, model, &auth_headers).await {
                        ProtocolProbeStatus::Supported => Ok(()),
                        ProtocolProbeStatus::Unsupported { reason } | ProtocolProbeStatus::Inconclusive { reason } => Err(reason),
                        ProtocolProbeStatus::Untested => Err("未完成探测".to_string()),
                    }
                }.await.err().map(|reason| crate::pipeline::redact_sensitive_text(&reason));
                if let Some(reason) = failure {
                    tracing::debug!(account_id = %acc_id, %reason, "Primary account failback probe still failing");
                    state.router.record_probe_result(&acc_id, false, Some(reason), Instant::now());
                } else {
                    info!(account_id = %acc_id, "Primary account recovered, auto-failing back");
                    state.router.record_probe_result(&acc_id, true, None, Instant::now());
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
            if state.node_control.paused() || state.node_control.draining() { continue; }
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
            if state.node_control.paused() || state.node_control.draining() { continue; }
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
        let mut ticker = tokio::time::interval(Duration::from_secs(15));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if state.node_control.paused() || state.node_control.draining() { continue; }
            let now = chrono::Utc::now();
            let due_ids: Vec<String> = {
                let guard = state.records.read().await;
                guard
                    .accounts
                    .values()
                    .filter(|acc| acc.enabled)
                    .filter(|acc| {
                        acc.balance_probe_config().is_some_and(|cfg| {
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

pub fn spawn_a6_reconciliation_loop(state: AppState) {
    crate::a6_reconciliation::spawn(state);
}

pub fn spawn_fingerprint_monitor_loop(state: AppState) {
    crate::fingerprint::spawn(state);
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
            if state.node_control.paused() || state.node_control.draining() { continue; }
            let now = chrono::Utc::now();
            let now_inst = Instant::now();
            let due_ids: Vec<String> = {
                let guard = state.records.read().await;
                guard
                    .accounts
                    .values()
                    .filter(|acc| {
                        acc.enabled
                            && acc.auth_error.as_deref() != Some(crate::state::OPENAI_REFRESH_REAUTHORIZE)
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

const CODEX_VERSION_SYNC_INTERVAL_SECS: i64 = 6 * 3600;
const CODEX_RELEASES_LATEST_URL: &str =
    "https://api.github.com/repos/openai/codex/releases/latest";
const CODEX_RELEASES_LIST_URL: &str =
    "https://api.github.com/repos/openai/codex/releases?per_page=30";

#[derive(Debug, Clone, Serialize)]
pub struct CodexVersionSyncResult {
    pub synced: bool,
    pub previous: String,
    pub version: String,
    pub effective: String,
    pub synced_at: Option<DateTime<Utc>>,
}

/// Extracts the highest stable `rust-v*` Codex release version from GitHub release JSON items.
/// Matches LinkSyncx's `latestCodexStableReleaseVersion` semantics (skips draft, prerelease, and
/// unrelated component tags such as `rusty-v8-*`).
pub fn latest_codex_stable_release_version(releases: &[Value]) -> Option<String> {
    let mut best: Option<String> = None;
    for release in releases {
        let Some(obj) = release.as_object() else {
            continue;
        };
        if obj.get("draft").and_then(Value::as_bool) == Some(true)
            || obj.get("prerelease").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        let Some(tag) = obj.get("tag_name").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        let Some(raw_ver) = tag.strip_prefix("rust-v") else {
            continue;
        };
        let Some(version) = normalize_codex_client_version(raw_ver) else {
            continue;
        };
        if version.contains('-') {
            continue;
        }
        let replace = best
            .as_deref()
            .is_none_or(|b| compare_codex_versions(&version, b) == Ordering::Greater);
        if replace {
            best = Some(version);
        }
    }
    best
}

async fn fetch_latest_codex_stable_version_from_github() -> Result<String, CanonicalError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|e| CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, e.to_string()))?;

    if let Ok(resp) = client
        .get(CODEX_RELEASES_LATEST_URL)
        .header("User-Agent", "Refract-Gateway/1.0")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        && resp.status().is_success()
        && let Ok(val) = resp.json::<Value>().await
        && let Some(ver) = latest_codex_stable_release_version(&[val])
    {
        return Ok(ver);
    }

    let resp = client
        .get(CODEX_RELEASES_LIST_URL)
        .header("User-Agent", "Refract-Gateway/1.0")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| {
            CanonicalError::new(
                ErrorKind::UpstreamUnavailable,
                502,
                format!("拉取 GitHub openai/codex releases 失败: {e}"),
            )
        })?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            status.as_u16(),
            format!("GitHub releases 返回 {status}: {text}"),
        ));
    }
    let arr = resp.json::<Vec<Value>>().await.map_err(|e| {
        CanonicalError::codec(format!("解析 GitHub releases JSON 失败: {e}"))
    })?;
    latest_codex_stable_release_version(&arr).ok_or_else(|| {
        CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            502,
            "GitHub openai/codex 最近 release 中未找到稳定版 rust-v* 标签",
        )
    })
}

/// Fetches the latest stable `openai/codex` version from GitHub, advancing `openai_codex_client_version_synced`
/// monotonically without downgrading or overwriting an admin's manual override.
pub async fn sync_openai_codex_client_version_once(
    state: &AppState,
    force: bool,
) -> Result<CodexVersionSyncResult, CanonicalError> {
    let (auto_enabled, prev_synced) = {
        let guard = state.records.read().await;
        (
            guard.site_settings.openai_codex_version_auto_sync_enabled,
            normalize_codex_client_version(&guard.site_settings.openai_codex_client_version_synced)
                .unwrap_or_default(),
        )
    };
    if !force && !auto_enabled {
        let guard = state.records.read().await;
        return Ok(CodexVersionSyncResult {
            synced: false,
            previous: prev_synced.clone(),
            version: prev_synced,
            effective: effective_codex_client_version(&guard.site_settings),
            synced_at: guard.site_settings.openai_codex_version_synced_at,
        });
    }

    let latest = fetch_latest_codex_stable_version_from_github().await?;
    let now = Utc::now();
    let (advanced, final_ver, effective) = {
        let mut guard = state.records.write().await;
        let s = &mut guard.site_settings;
        let current = normalize_codex_client_version(&s.openai_codex_client_version_synced)
            .unwrap_or_default();
        let should_advance = current.is_empty()
            || compare_codex_versions(&latest, &current) == Ordering::Greater;
        if should_advance {
            s.openai_codex_client_version_synced = latest.clone();
        }
        s.openai_codex_version_synced_at = Some(now);
        sync_runtime_codex_version(s);
        let eff = effective_codex_client_version(s);
        let final_v = s.openai_codex_client_version_synced.clone();
        (should_advance, final_v, eff)
    };
    state.persist_site_state().await;
    if advanced {
        info!(previous = %prev_synced, version = %final_ver, effective = %effective, "openai_codex_version_synced");
    }

    Ok(CodexVersionSyncResult {
        synced: advanced,
        previous: prev_synced,
        version: final_ver,
        effective,
        synced_at: Some(now),
    })
}

/// Periodically syncs the latest stable `openai/codex` release version every 6 hours, matching
/// LinkSyncx's `OpenAICodexVersionSyncService`.
pub fn spawn_codex_version_sync_loop(state: AppState) {
    tokio::spawn(async move {
        let synced_recently = {
            let guard = state.records.read().await;
            let s = &guard.site_settings;
            normalize_codex_client_version(&s.openai_codex_client_version_synced).is_some()
                && s.openai_codex_version_synced_at
                    .is_some_and(|t| (Utc::now() - t).num_seconds() < CODEX_VERSION_SYNC_INTERVAL_SECS)
        };
        if !synced_recently && !state.node_control.paused()
            && let Err(e) = sync_openai_codex_client_version_once(&state, false).await
        {
            warn!(error = %e.message, "initial openai codex client version sync failed");
        }

        let mut ticker = tokio::time::interval(Duration::from_secs(CODEX_VERSION_SYNC_INTERVAL_SECS as u64));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await;
        loop {
            ticker.tick().await;
            if state.node_control.paused() || state.node_control.draining() { continue; }
            if let Err(e) = sync_openai_codex_client_version_once(&state, false).await {
                warn!(error = %e.message, "scheduled openai codex client version sync failed");
            }
        }
    });
}

pub fn spawn_managed_clash_loop(state: AppState) {
    let Some(runtime) = state.managed_clash.clone() else { return; };
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(15));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if state.node_control.paused() || state.node_control.draining() { continue; }
            if runtime.sync(&state).await.is_err() {
                warn!("managed Mihomo configuration or startup failed");
            }
            runtime.flush().await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn receive_test_balance_email(listener: tokio::net::TcpListener, recipients: &[&str]) -> String {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let (socket, _) = listener.accept().await.unwrap();
        let mut smtp = BufReader::new(socket);
        smtp.get_mut().write_all(b"220 local SMTP\r\n").await.unwrap();
        let mut commands = vec![
            ("EHLO ".to_string(), "250 local SMTP\r\n"),
            ("MAIL FROM:<sender@example.com>".to_string(), "250 OK\r\n"),
        ];
        commands.extend(recipients.iter().map(|email| (format!("RCPT TO:<{email}>"), "250 OK\r\n")));
        commands.push(("DATA".to_string(), "354 Send data\r\n"));
        for (prefix, response) in commands {
            let mut line = String::new();
            smtp.read_line(&mut line).await.unwrap();
            assert!(line.starts_with(&prefix), "{line}");
            smtp.get_mut().write_all(response.as_bytes()).await.unwrap();
        }
        let mut message = String::new();
        loop {
            let mut line = String::new();
            assert_ne!(smtp.read_line(&mut line).await.unwrap(), 0);
            if line == ".\r\n" {
                break;
            }
            message.push_str(&line);
        }
        smtp.get_mut().write_all(b"250 Message queued\r\n").await.unwrap();
        let mut quit = String::new();
        smtp.read_line(&mut quit).await.unwrap();
        smtp.get_mut().write_all(b"221 Bye\r\n").await.unwrap();
        let (_, body) = message.split_once("\r\n\r\n").unwrap();
        let decoded = STANDARD.decode(body.lines().collect::<String>()).unwrap();
        String::from_utf8(decoded).unwrap()
    }

    #[tokio::test]
    async fn low_balance_reminder_sends_to_account_email() {
        use refract_store::NANO_PER_CNY;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mail = tokio::spawn(receive_test_balance_email(listener, &["recipient@example.com"]));

        let state = AppState::new_local("adm");
        let tenant_id = {
            let mut guard = state.records.write().await;
            let smtp = &mut guard.site_settings.smtp;
            smtp.host = "127.0.0.1".into();
            smtp.port = port;
            smtp.from_email = "sender@example.com".into();
            smtp.tls_mode = "none".into();
            let tenant = guard.tenants.values_mut().next().unwrap();
            tenant.email = Some("recipient@example.com".into());
            tenant.balance_nano_cny = 6 * NANO_PER_CNY;
            tenant.adjust_balance(-2 * NANO_PER_CNY);
            tenant.id
        };
        spawn_low_balance_email_loop(state.clone());
        let body = tokio::time::timeout(Duration::from_secs(3), mail).await.unwrap().unwrap();
        assert!(body.contains("当前可用余额") && body.contains("¥4.00</td>"), "{body}");
        assert!(body.contains("提醒金额") && body.contains("¥5.00</td>"), "{body}");
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if state.records.read().await.tenants[&tenant_id].balance_alert.cycle.notified {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
    }

    #[tokio::test]
    async fn channel_balance_alert_uses_probe_and_sends_once_per_low_balance_period() {
        use axum::{Json, Router, body::Body, http::{Request, StatusCode}, routing::get};
        use tokio::net::TcpListener;
        use tower::ServiceExt;

        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", upstream.local_addr().unwrap());
        let probe_server = tokio::spawn(async move {
            axum::serve(upstream, Router::new().route("/v1/usage", get(|| async {
                Json(json!({"mode": "unrestricted", "remaining": 0.5, "unit": "USD"}))
            }))).await.unwrap();
        });
        let smtp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let state = AppState::new_local("adm");
        let (group_id, admin_id, user_id) = {
            let mut guard = state.records.write().await;
            let smtp = &mut guard.site_settings.smtp;
            smtp.host = "127.0.0.1".into();
            smtp.port = smtp_listener.local_addr().unwrap().port();
            smtp.from_email = "sender@example.com".into();
            smtp.tls_mode = "none".into();
            let admin = guard.tenants.values_mut().next().unwrap();
            admin.email = Some("admin@example.com".into());
            let admin_id = admin.id;
            let mut user_id = None;
            for (email, role) in [("second@example.com", "admin"), ("user@example.com", "user")] {
                let mut tenant = guard.tenants.values().next().unwrap().clone();
                tenant.id = uuid::Uuid::now_v7();
                tenant.email = Some(email.into());
                tenant.role = role.into();
                if role == "user" {
                    user_id = Some(tenant.id);
                }
                guard.tenants.insert(tenant.id, tenant);
            }
            (guard.groups[0].id.clone(), admin_id, user_id.unwrap())
        };
        let app = crate::routes::build_app(state.clone());
        let request_settings = |id| Request::put("/admin/settings/general")
            .header("Authorization", "Bearer adm")
            .header("Content-Type", "application/json")
            .body(Body::from(json!({"notification_admin_ids": [id],
                "channel_balance_alert": {"enabled": true, "threshold_nano_cny": 5 * refract_store::NANO_PER_CNY, "usd_to_cny": 6.7}
            }).to_string())).unwrap();
        assert_eq!(app.clone().oneshot(request_settings(user_id)).await.unwrap().status(), StatusCode::BAD_REQUEST);
        let response = app.clone().oneshot(Request::post("/admin/accounts")
            .header("Authorization", "Bearer adm")
            .header("Content-Type", "application/json")
            .body(Body::from(json!({
                "group_id": group_id, "name": "A < B", "role": "primary", "priority": 10,
                "base_url": url, "credential": {"kind": "api_key", "key": "fixture"},
                "balance_probe": refract_upstream::probe::balance_probe_preset("sub2api"),
            }).to_string())).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let id = state.records.read().await.accounts.values().find(|account| account.name == "A < B").unwrap().id.clone();
        crate::routes::probe_single_account_balance(&state, &id, None).await.unwrap();
        probe_server.abort();
        let since = state.records.read().await.accounts[&id].balance_alert_cycle.due(Utc::now()).unwrap();

        assert!(!send_balance_alert(&state, since, BalanceAlertTarget::Channel(id.clone())).await);
        assert_eq!(app.oneshot(request_settings(admin_id)).await.unwrap().status(), StatusCode::OK);
        let mail = tokio::spawn(receive_test_balance_email(smtp_listener, &["admin@example.com"]));
        assert!(send_balance_alert(&state, since, BalanceAlertTarget::Channel(id.clone())).await);
        let html = tokio::time::timeout(Duration::from_secs(3), mail).await.unwrap().unwrap();
        assert!(html.contains("A &lt; B") && html.contains("¥3.35") && html.contains("¥5.00"));

        let mut guard = state.records.write().await;
        let settings = guard.site_settings.channel_balance_alert.clone();
        let account = guard.accounts.get_mut(&id).unwrap();
        assert!(account.balance_alert_cycle.notified);
        account.last_balance.as_mut().unwrap().remaining = None;
        settings.observe(account);
        assert!(account.balance_alert_cycle.notified);
        account.last_balance.as_mut().unwrap().remaining = Some(0.0);
        settings.observe(account);
        assert!(account.balance_alert_cycle.due(Utc::now()).is_none());
        let balance = account.last_balance.as_mut().unwrap();
        balance.currency = Some("CNY".into());
        balance.remaining = Some(5.0);
        settings.observe(account);
        assert!(!account.balance_alert_cycle.notified);
        account.last_balance.as_mut().unwrap().remaining = Some(0.0);
        settings.observe(account);
        assert!(account.balance_alert_cycle.due(Utc::now()).is_some());
    }

    #[test]
    fn picks_highest_stable_rust_v_release_ignoring_prerelease_draft_and_other_tags() {
        let releases = vec![
            json!({ "tag_name": "rusty-v8-9.9.9", "draft": false, "prerelease": false }),
            json!({ "tag_name": "rust-v0.180.0-alpha.1", "draft": false, "prerelease": true }),
            json!({ "tag_name": "rust-v0.178.0", "draft": true, "prerelease": false }),
            json!({ "tag_name": "rust-v0.174.0", "draft": false, "prerelease": false }),
            json!({ "tag_name": "rust-v0.176.1", "draft": false, "prerelease": false }),
            json!({ "tag_name": "rust-v0.175.0", "draft": false, "prerelease": false }),
        ];
        assert_eq!(
            latest_codex_stable_release_version(&releases).as_deref(),
            Some("0.176.1")
        );
    }

    #[tokio::test]
    async fn wechat_offline_reminder_only_reaches_selected_admin_once() {
        use crate::wechat_payment::notify_offline;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let state = AppState::new_local("adm");
        let (settings, selected_id) = {
            let mut guard = state.records.write().await;
            let mut other = guard.tenants.values().next().unwrap().clone();
            other.id = uuid::Uuid::now_v7();
            other.email = Some("other@example.com".into());
            let selected = guard.tenants.values_mut().next().unwrap();
            selected.email = Some("recipient@example.com".into());
            let selected_id = selected.id;
            guard.tenants.insert(other.id, other);
            let site = &mut guard.site_settings;
            site.smtp.host = "127.0.0.1".into();
            site.smtp.port = listener.local_addr().unwrap().port();
            site.smtp.from_email = "sender@example.com".into();
            site.smtp.tls_mode = "none".into();
            site.payment.enabled = true;
            site.notification_admin_ids.insert(selected_id);
            let settings = &mut site.payment.wechat_listener;
            settings.enabled = true;
            settings.account_id = "account".into();
            settings.offline_alert_enabled = true;
            (settings.clone(), selected_id)
        };
        let mail = tokio::spawn(receive_test_balance_email(listener, &["recipient@example.com"]));
        notify_offline(&state, &settings).await;
        let html = tokio::time::timeout(Duration::from_secs(3), mail).await.unwrap().unwrap();
        assert!(html.contains("微信收款监听不可用") && html.contains("重新扫码登录"));
        notify_offline(&state, &settings).await;
        assert_eq!(state.records.read().await.wechat_payment.offline_notified["account"], [selected_id].into_iter().collect());
    }
}
