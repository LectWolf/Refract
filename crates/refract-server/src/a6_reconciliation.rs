use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::Utc;
use refract_ir::CanonicalError;
use refract_store::pg::a6_cost::{A6CostEntry, PendingA6Wallet};
use refract_upstream::{
    BalanceProbeConfig,
    driver::ReceiptHook,
    probe::{A6_SITE_STATUS_URL, a6_quota_fx, is_a6_endpoint},
};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::state::{AccountAdminRecord, AppState};

const LOG_URL: &str = "https://a6api.vip/api/log/self";
const POLL_INTERVAL: Duration = Duration::from_secs(60);
const SETTLEMENT_WAIT: i64 = 60;

struct PollSchedule {
    next: Instant,
    failures: u32,
    last_receipt: chrono::DateTime<Utc>,
    idle_delay: bool,
}

fn configured_wallet(config: &BalanceProbeConfig) -> Option<(&str, &str)> {
    if config.template.as_deref() != Some("a6api") {
        return None;
    }
    let header = |name: &str| {
        config
            .extra_headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim())
            .filter(|value| !value.is_empty())
    };
    Some((header("New-Api-User")?, header("Authorization")?))
}

pub(crate) fn uses_actual_cost(account: &AccountAdminRecord) -> bool {
    account.owner_tenant_id.is_none()
        && account
            .runtime
            .endpoint
            .base_url
            .parse()
            .is_ok_and(|url| is_a6_endpoint(&url))
        && account
            .balance_probe
            .as_ref()
            .and_then(configured_wallet)
            .is_some()
}

pub(crate) fn receipt_hook(
    state: &AppState,
    account: Option<&AccountAdminRecord>,
    request_id: Uuid,
    monthly_cost: bool,
) -> Option<ReceiptHook> {
    let pg = state.pg.clone()?;
    let account = account.filter(|account| !monthly_cost && uses_actual_cost(account))?;
    let (user, _) = configured_wallet(account.balance_probe.as_ref()?)?;
    let user = user.to_owned();
    let channel = account.id.clone();
    Some(ReceiptHook(Arc::new(move |id| {
        let (pg, user, channel) = (pg.clone(), user.clone(), channel.clone());
        Box::pin(async move {
            match tokio::time::timeout(
                Duration::from_secs(2),
                pg.record_a6_attempt(&user, &id, request_id, &channel),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => {
                    tracing::warn!(%request_id, "A6 receipt could not be stored")
                }
            }
        })
    })))
}

#[derive(Deserialize)]
struct Envelope<T> {
    success: bool,
    code: Option<String>,
    data: Option<T>,
}

#[derive(Deserialize)]
struct LogPage {
    items: Vec<LogEntry>,
    next_cursor: Option<String>,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    pending: bool,
    #[serde(default)]
    retry_after_seconds: u64,
}

#[derive(Deserialize)]
struct LogEntry {
    id: i64,
    #[serde(rename = "type")]
    kind: u8,
    #[serde(default)]
    request_id: String,
    #[serde(default)]
    quota: Option<i64>,
    #[serde(default)]
    other: Option<String>,
}

impl LogEntry {
    fn settled_entry(self) -> Option<A6CostEntry> {
        let detail: Value = serde_json::from_str(self.other.as_deref()?).ok()?;
        (self.kind == 2
            && detail["settle_phase"] == "request_settled"
            && self.id > 0
            && !self.request_id.is_empty()
            && self.request_id.len() <= 64)
            .then_some(A6CostEntry {
                log_id: self.id,
                request_id: self.request_id,
                quota: self.quota?,
            })
    }
}

enum PollError {
    Retry(Option<Duration>),
    InvalidCursor,
}

impl From<CanonicalError> for PollError {
    fn from(_: CanonicalError) -> Self {
        Self::Retry(None)
    }
}

async fn get_log_page(request: reqwest::RequestBuilder) -> Result<LogPage, PollError> {
    let response = request
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|_| PollError::Retry(None))?;
    if response.status().as_u16() == 429 {
        let seconds = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse().ok());
        return Err(PollError::Retry(seconds.map(Duration::from_secs)));
    }
    if response.status().is_success() || response.status().as_u16() == 400 {
        let body: Envelope<LogPage> = response.json().await.map_err(|_| PollError::Retry(None))?;
        if body.success
            && let Some(data) = body.data
        {
            return Ok(data);
        }
        if matches!(
            body.code.as_deref(),
            Some("usage_cursor_invalid" | "usage_query_invalid")
        ) {
            return Err(PollError::InvalidCursor);
        }
    }
    Err(PollError::Retry(None))
}

async fn reconcile_wallet(
    state: &AppState,
    wallet: PendingA6Wallet,
    token: &str,
    client: &reqwest::Client,
    fx_cache: &mut Option<(Instant, (f64, f64))>,
) -> Result<(Duration, bool), PollError> {
    let pg = state.pg.as_ref().expect("PostgreSQL reconciliation");
    let now = Utc::now();
    if wallet.oldest_attempt > now - chrono::Duration::seconds(SETTLEMENT_WAIT) {
        return Ok((Duration::from_secs(10), false));
    }
    let (quota, fx) =
        if let Some((_, fx)) = fx_cache.filter(|(at, _)| at.elapsed() < Duration::from_secs(600)) {
            fx
        } else {
            let response = client
                .get(A6_SITE_STATUS_URL)
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|_| PollError::Retry(None))?;
            let fx = a6_quota_fx(&response.json().await.map_err(|_| PollError::Retry(None))?)?;
            *fx_cache = Some((Instant::now(), fx));
            fx
        };
    let idle_minutes = (now - wallet.latest_attempt).num_minutes();
    let cadence = match idle_minutes {
        30.. => Duration::from_secs(900),
        5.. => Duration::from_secs(300),
        _ => POLL_INTERVAL,
    };
    let user = wallet.a6_user_id;
    let get = |url| {
        client
            .get(url)
            .header("Authorization", token)
            .header("New-Api-User", &user)
    };
    let earliest = (wallet.oldest_attempt - chrono::Duration::hours(1))
        .timestamp()
        .to_string();
    let mut cursor = wallet.cursor;
    let mut caught_up = false;
    let mut delay = cadence;
    let mut pending = false;
    let mut upstream_delay = Duration::ZERO;
    for _ in 0..3 {
        let request = get(format!("{LOG_URL}/incremental")).query(&[("limit", "1000")]);
        let request = match cursor.as_deref() {
            Some(cursor) => request.query(&[("cursor", cursor)]),
            None => request.query(&[("start_timestamp", earliest.as_str())]),
        };
        let page = match get_log_page(request).await {
            Err(PollError::InvalidCursor) if cursor.is_some() => {
                cursor = None;
                continue;
            }
            result => result?,
        };
        let entries: Vec<_> = page
            .items
            .into_iter()
            .filter_map(LogEntry::settled_entry)
            .collect();
        pg.apply_a6_cost_page(
            &user,
            &entries,
            page.next_cursor.as_deref(),
            (quota, fx),
            &[],
        )
        .await?;
        cursor = page.next_cursor;
        upstream_delay = Duration::from_secs(page.retry_after_seconds);
        delay = cadence.max(upstream_delay);
        pending = page.pending || !upstream_delay.is_zero();
        caught_up = !page.has_more;
        if page.pending || !page.has_more || cursor.is_none() {
            break;
        }
    }
    // Some estimated entries are updated under the same log ID after the cursor passes.
    let unresolved = if pending || !caught_up {
        Vec::new()
    } else {
        pg.a6_unsettled_ids(&user, now - chrono::Duration::minutes(3))
            .await?
    };
    if !unresolved.is_empty() {
        let start = earliest;
        let end = now.timestamp().to_string();
        let ids = unresolved.join(",");
        let page = get_log_page(get(LOG_URL.to_owned()).query(&[
            ("request_ids", ids.as_str()),
            ("start_timestamp", start.as_str()),
            ("end_timestamp", end.as_str()),
            ("page_size", "100"),
        ]))
        .await?;
        let entries: Vec<_> = page
            .items
            .into_iter()
            .filter_map(LogEntry::settled_entry)
            .collect();
        pg.apply_a6_cost_page(&user, &entries, None, (quota, fx), &unresolved)
            .await?;
    }
    Ok((
        delay,
        !pending && upstream_delay.is_zero() && cadence > POLL_INTERVAL,
    ))
}

pub(crate) fn spawn(state: AppState) {
    let Some(pg) = state.pg.clone() else {
        return;
    };
    tokio::spawn(async move {
        let mut next_poll = HashMap::<String, PollSchedule>::new();
        let mut fx_cache = None;
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            if state.node_control.paused() || state.node_control.draining() { continue; }
            let wallets = match pg.pending_a6_wallets().await {
                Ok(wallets) => wallets,
                Err(error) => {
                    tracing::warn!(%error, "A6 pending-wallet query failed");
                    continue;
                }
            };
            next_poll.retain(|id, _| wallets.iter().any(|wallet| &wallet.a6_user_id == id));
            for wallet in wallets {
                let user = wallet.a6_user_id.clone();
                let last_receipt = wallet.latest_attempt;
                let previous = next_poll.get(&user);
                let failures = previous.map_or(0, |schedule| schedule.failures);
                if previous.is_some_and(|schedule| {
                    let now = Instant::now();
                    let fresh_traffic = last_receipt > schedule.last_receipt;
                    schedule.next > now && !(fresh_traffic && schedule.idle_delay)
                }) {
                    continue;
                }
                let credentials = {
                    let guard = state.records.read().await;
                    guard
                        .accounts
                        .values()
                        .chain(guard.deleted_accounts.values())
                        .filter_map(|account| {
                            let (id, token) = configured_wallet(account.balance_probe.as_ref()?)?;
                            (id == user).then_some((account, token))
                        })
                        .max_by_key(|(account, _)| {
                            (
                                account.last_balance_error.is_none(),
                                account.last_balance_checked_at,
                            )
                        })
                        .map(|(account, token)| (account.runtime.proxy.clone(), token.to_owned()))
                };
                let Some((proxy, token)) = credentials else {
                    next_poll.insert(
                        user,
                        PollSchedule {
                            next: Instant::now() + Duration::from_secs(300),
                            failures: failures.max(1),
                            last_receipt,
                            idle_delay: false,
                        },
                    );
                    continue;
                };
                let result = match state.clients.client_for_oauth(&proxy).await {
                    Ok(client) => {
                        reconcile_wallet(&state, wallet, &token, &client, &mut fx_cache).await
                    }
                    Err(error) => Err(error.into()),
                };
                let (delay, failures, idle_delay) = match result {
                    Ok((delay, idle_delay)) => (delay, 0, idle_delay),
                    Err(error) => {
                        let failures = failures.saturating_add(1);
                        let backoff = Duration::from_secs(60 * 2_u64.pow(failures.min(5)));
                        let retry_after = match error {
                            PollError::Retry(delay) => delay,
                            _ => None,
                        };
                        tracing::warn!(failures, "A6 reconciliation deferred");
                        (
                            backoff.max(retry_after.unwrap_or_default()),
                            failures,
                            false,
                        )
                    }
                };
                next_poll.insert(
                    user,
                    PollSchedule {
                        next: Instant::now() + delay.min(Duration::from_secs(86400)),
                        failures,
                        last_receipt,
                        idle_delay,
                    },
                );
            }
        }
    });
}

#[cfg(test)]
#[test]
fn only_book_settled_consumption_with_a_request_id() {
    let entry = |kind, id: &str, phase: &str| LogEntry {
        id: 4,
        kind,
        request_id: id.to_owned(),
        quota: Some(125),
        other: Some(serde_json::json!({"settle_phase":phase}).to_string()),
    };
    assert!(entry(2, "a6-request", "estimate").settled_entry().is_none());
    assert!(
        entry(5, "a6-request", "request_settled")
            .settled_entry()
            .is_none()
    );
    assert!(entry(2, "", "request_settled").settled_entry().is_none());
    assert_eq!(
        entry(2, "a6-request", "request_settled")
            .settled_entry()
            .unwrap()
            .quota,
        125
    );
}
