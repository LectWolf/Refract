use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, TimeDelta, Utc};
use refract_router::GroupVisibility;
use serde::Serialize;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{
    pipeline::logged_failure_affects_availability, routes::compute_group_available_models,
    state::AppState,
};

const CACHE_TTL: Duration = Duration::from_secs(120);
const TREND_HOURS: usize = 24;
const MIN_SUCCESS_SAMPLES: usize = 20;
const MIN_CACHE_SAMPLES: usize = 100;
const MIN_LATENCY_SAMPLES: usize = 10;

type GroupCache = Arc<Mutex<Option<CachedPerformance>>>;
#[derive(Clone, Default)]
pub(crate) struct PerformanceCache(Arc<Mutex<HashMap<Uuid, GroupCache>>>);

struct CachedPerformance {
    measured_at: Instant,
    models: Vec<String>,
    cache_threshold: u8,
    excluded_users: BTreeSet<Uuid>,
    payload: Arc<PerformanceResponse>,
}

#[derive(Serialize)]
struct Metric {
    value: f64,
    samples: usize,
    window: &'static str,
}

#[derive(Serialize)]
struct Latency {
    kind: &'static str,
    #[serde(flatten)]
    metric: Metric,
}

#[derive(Serialize)]
struct Performance {
    success: Option<Metric>,
    cache: Option<Metric>,
    latency: Option<Latency>,
}

#[derive(Clone, Default, Serialize)]
struct TrendBucket {
    requests: usize,
    successes: usize,
}

#[derive(Serialize)]
struct PerformanceResponse {
    sampled_at: DateTime<Utc>,
    cache_threshold: u8,
    group: Performance,
    models: BTreeMap<String, Performance>,
    trend: Vec<TrendBucket>,
}

#[derive(Default)]
struct Sample {
    requests: usize,
    successes: usize,
    cache_sum: f64,
    cache_samples: usize,
    latencies: [Vec<u64>; 3],
}

#[derive(Default)]
struct Windows {
    day: Sample,
    week: Sample,
}

impl Sample {
    fn record(&mut self, ok: bool, cache: Option<f64>, latency: Option<(usize, u64)>) {
        self.requests += 1;
        if !ok {
            return;
        }
        self.successes += 1;
        if let Some(cache) = cache {
            self.cache_sum += cache;
            self.cache_samples += 1;
        }
        if let Some((kind, ms)) = latency {
            self.latencies[kind].push(ms);
        }
    }
}

impl Windows {
    fn record(
        &mut self,
        recent: bool,
        ok: bool,
        cache: Option<f64>,
        latency: Option<(usize, u64)>,
    ) {
        if recent {
            self.day.record(ok, cache, latency);
        }
        self.week.record(ok, cache, latency);
    }

    fn summarize(mut self, min_success_samples: usize) -> Performance {
        let metric = |value, samples, window| Metric {
            value,
            samples,
            window,
        };
        let success = [(&self.day, "24h"), (&self.week, "7d")]
            .into_iter()
            .find_map(|(s, window)| {
                (s.requests >= min_success_samples)
                    .then(|| metric(s.successes as f64 / s.requests as f64, s.requests, window))
            });
        let cache = [(&self.day, "24h"), (&self.week, "7d")]
            .into_iter()
            .find_map(|(s, window)| {
                (s.cache_samples >= MIN_CACHE_SAMPLES).then(|| {
                    metric(
                        s.cache_sum / s.cache_samples as f64,
                        s.cache_samples,
                        window,
                    )
                })
            });
        // A group can contain several kinds of models. Show one comparable latency series.
        let latency = ["first_token", "image", "embedding"]
            .into_iter()
            .enumerate()
            .find_map(|(index, kind)| {
                let (samples, window) = if self.day.latencies[index].len() >= MIN_LATENCY_SAMPLES {
                    (&mut self.day.latencies[index], "24h")
                } else {
                    (&mut self.week.latencies[index], "7d")
                };
                let count = samples.len();
                if count < MIN_LATENCY_SAMPLES {
                    return None;
                }
                let (lower, mid, _) = samples.select_nth_unstable(count / 2);
                let upper = *mid as f64;
                let value = if count.is_multiple_of(2) {
                    (upper + lower.iter().max().copied().unwrap_or_default() as f64) / 2.0
                } else {
                    upper
                };
                Some(Latency {
                    kind,
                    metric: metric(value, count, window),
                })
            });
        Performance {
            success,
            cache,
            latency,
        }
    }
}

fn latency_sample(
    mode: Option<&str>,
    first_token: Option<u64>,
    duration: u64,
) -> Option<(usize, u64)> {
    match mode {
        Some("image") => Some((1, duration)),
        Some("embeddings") => Some((2, duration)),
        Some("stream") | None => first_token.map(|ms| (0, ms)),
        _ => None,
    }
}

pub(crate) async fn model_performance(
    State(state): State<AppState>,
    Path(group_id): Path<Uuid>,
) -> Response {
    let catalog = state.cache.pricing_snapshot().await;
    let (mut models, visible_groups, cache_threshold, excluded_users) = {
        let records = state.records.read().await;
        let public_groups: HashMap<_, _> = records
            .groups
            .iter()
            .filter(|group| group.enabled && group.visibility == GroupVisibility::Public)
            .filter_map(|group| Some((Uuid::parse_str(&group.id).ok()?, group)))
            .collect();
        let Some(group) = public_groups.get(&group_id) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        (
            compute_group_available_models(group, &records.accounts, &catalog),
            public_groups
                .into_keys()
                .collect::<std::collections::HashSet<_>>(),
            records.site_settings.channel_cache_min_hit_pct,
            records.site_settings.channel_cache_excluded_user_ids.clone(),
        )
    };
    models.sort_unstable();
    models.dedup();
    let entry = {
        let mut cache = state.public_performance.0.lock().await;
        cache.retain(|id, _| visible_groups.contains(id));
        cache.entry(group_id).or_default().clone()
    };
    let mut cached = entry.lock().await;
    if let Some(snapshot) = cached.as_ref().filter(|snapshot| {
        snapshot.measured_at.elapsed() < CACHE_TTL
            && snapshot.cache_threshold == cache_threshold
            && snapshot.excluded_users == excluded_users
            && snapshot.models == models
    }) {
        return public_response(&snapshot.payload);
    }

    let end = Utc::now();
    let day = end - TimeDelta::hours(TREND_HOURS as i64);
    let start = end - TimeDelta::days(7);
    let mut group = Windows::default();
    let mut by_model: BTreeMap<String, Windows> = models
        .iter()
        .cloned()
        .map(|model| (model, Windows::default()))
        .collect();
    let mut trend = vec![TrendBucket::default(); TREND_HOURS];
    let mut record = |model: &str,
                      at: DateTime<Utc>,
                      account_id,
                      status,
                      kind: Option<&str>,
                      message: Option<&str>,
                      hit: Option<f64>,
                      latency| {
        let Some(model_sample) = by_model.get_mut(model) else {
            return;
        };
        let ok = (200..300).contains(&status) && kind.is_none();
        if !ok && !logged_failure_affects_availability(account_id, status, kind, message) {
            return;
        }
        let recent = at >= day;
        let cache = hit.filter(|rate| *rate >= f64::from(cache_threshold) / 100.0 && *rate <= 1.0);
        group.record(recent, ok, cache, latency);
        model_sample.record(recent, ok, cache, latency);
        if recent && let Some(bucket) = trend.get_mut((at - day).num_hours() as usize) {
            bucket.requests += 1;
            bucket.successes += usize::from(ok);
        }
    };
    if let Some(pg) = &state.pg {
        if !models.is_empty()
            && pg
                .visit_public_performance_logs(group_id, &models, start, end, |row| {
                    let latency = latency_sample(
                        row.request_mode.as_deref(),
                        row.ttft_ms.and_then(|ms| u64::try_from(ms).ok()),
                        row.duration_ms.max(0) as u64,
                    );
                    record(
                        &row.model,
                        row.request_at,
                        row.account_id,
                        row.status_code as u16,
                        row.error_kind.as_deref(),
                        row.upstream_message.as_deref(),
                        row.cache_hit_rate.filter(|_| !excluded_users.contains(&row.tenant_id)),
                        latency,
                    );
                })
                .await
                .is_err()
        {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    } else {
        let batches = state.mem_logs.batches.lock().await;
        for event in batches
            .iter()
            .flatten()
            .filter(|event| !event.is_self_account && event.group_id == group_id)
        {
            let at = crate::routes::event_timestamp(event);
            if at >= start && at < end {
                let latency = latency_sample(
                    event.request_mode.as_deref(),
                    event.metrics.ttft_ms,
                    event.metrics.total_duration_ms,
                );
                record(
                    &event.model,
                    at,
                    event.account_id,
                    event.status_code,
                    event.error_kind.as_deref(),
                    event
                        .upstream_error_message
                        .as_deref()
                        .or(event.upstream_error_detail.as_deref()),
                    (event.usage.total_input_tokens() > 0 && !excluded_users.contains(&event.tenant_id))
                        .then(|| event.usage.cache_hit_rate()),
                    latency,
                );
            }
        }
    }
    let payload = Arc::new(PerformanceResponse {
        sampled_at: end,
        cache_threshold,
        group: group.summarize(MIN_SUCCESS_SAMPLES),
        models: by_model
            .into_iter()
            .map(|(model, windows)| (model, windows.summarize(MIN_SUCCESS_SAMPLES)))
            .collect(),
        trend,
    });
    *cached = Some(CachedPerformance {
        measured_at: Instant::now(),
        models,
        cache_threshold,
        excluded_users,
        payload: payload.clone(),
    });
    public_response(&payload)
}

fn public_response(payload: &PerformanceResponse) -> Response {
    (
        [(header::CACHE_CONTROL, "public, max-age=30")],
        Json(payload),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_recent_samples_use_independent_historical_metrics() {
        let mut windows = Windows::default();
        for _ in 0..100 {
            windows.record(false, true, Some(0.86), Some((0, 1200)));
        }
        for i in 0..20 {
            windows.record(true, i < 19, None, Some((0, 800)));
        }
        let result = windows.summarize(MIN_SUCCESS_SAMPLES);
        let success = result.success.unwrap();
        assert_eq!(
            (success.window, success.samples, success.value),
            ("24h", 20, 0.95)
        );
        let cache = result.cache.unwrap();
        assert_eq!((cache.window, cache.samples), ("7d", 100));
        assert!((cache.value - 0.86).abs() < 1e-9);
        let latency = result.latency.unwrap();
        assert_eq!((latency.kind, latency.metric.value), ("first_token", 800.0));
        assert!(
            Windows::default()
                .summarize(MIN_SUCCESS_SAMPLES)
                .cache
                .is_none()
        );
    }
}
