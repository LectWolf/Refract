use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use refract_ir::CanonicalError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::state::AppState;

const SAMPLE_MINIMUM: u64 = 100;
const WINDOW_MINUTES: i64 = 90;
const STATE_KEY: &str = "group_picker_cache_v1";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct CacheSnapshot {
    pub hit_rate: f64,
    pub requests: u64,
    pub sampled_at: DateTime<Utc>,
    // Snapshots written before the filter included every eligible request.
    #[serde(default)]
    pub min_hit_pct: u8,
    #[serde(default)]
    pub excluded_users_hash: [u8; 32],
}

pub(crate) fn excluded_users_hash(ids: &BTreeSet<Uuid>) -> [u8; 32] {
    if ids.is_empty() {
        return [0; 32];
    }
    let mut hash = Sha256::new();
    for id in ids {
        hash.update(id.as_bytes());
    }
    hash.finalize().into()
}

#[derive(Default)]
struct MinuteSample {
    requests: u64,
    hit_sum: f64,
}

fn latest_snapshot(
    minutes: &BTreeMap<i64, MinuteSample>,
    previous: Option<CacheSnapshot>,
    min_hit_pct: u8,
    excluded_users_hash: [u8; 32],
) -> Option<CacheSnapshot> {
    let previous = previous.filter(|sample| {
        sample.min_hit_pct == min_hit_pct && sample.excluded_users_hash == excluded_users_hash
    });
    let after = previous.map_or(i64::MIN, |sample| {
        sample.sampled_at.timestamp().div_euclid(60)
    });
    let mut window = VecDeque::new();
    let mut requests = 0;
    let mut hit_sum = 0.0;
    let mut latest = previous;

    for (&minute, sample) in minutes.range(after..) {
        window.push_back((minute, sample));
        requests += sample.requests;
        hit_sum += sample.hit_sum;
        while let Some(&(start, sample)) = window.front() {
            if minute - start < WINDOW_MINUTES {
                break;
            }
            requests -= sample.requests;
            hit_sum -= sample.hit_sum;
            window.pop_front();
        }
        if requests >= SAMPLE_MINIMUM
            && let Some(sampled_at) = DateTime::from_timestamp((minute + 1) * 60, 0)
        {
            latest = Some(CacheSnapshot {
                hit_rate: (hit_sum / requests as f64).clamp(0.0, 100.0),
                requests,
                sampled_at,
                min_hit_pct,
                excluded_users_hash,
            });
            window.clear();
            requests = 0;
            hit_sum = 0.0;
        }
    }
    latest
}

async fn refresh(
    state: &AppState, history: TimeDelta, min_hit_pct: u8, excluded_users: &BTreeSet<Uuid>,
) -> Result<(), CanonicalError> {
    // Ignore the current partial minute so a sample cannot be counted twice.
    let end = DateTime::from_timestamp(Utc::now().timestamp().div_euclid(60) * 60, 0).unwrap();
    let start = end - history;
    let min_hit_rate = f64::from(min_hit_pct) / 100.0;
    let mut by_group = HashMap::<Uuid, BTreeMap<i64, MinuteSample>>::new();
    let mut add = |id: Uuid, timestamp: DateTime<Utc>, hit: f64| {
        let entry = by_group
            .entry(id)
            .or_default()
            .entry(timestamp.timestamp().div_euclid(60))
            .or_default();
        entry.requests += 1;
        entry.hit_sum += hit;
    };
    if let Some(pg) = &state.pg {
        let excluded_users: Vec<_> = excluded_users.iter().copied().collect();
        for row in pg.group_cache_samples(start, end, min_hit_rate, &excluded_users).await? {
            by_group.entry(row.group_id).or_default().insert(
                row.minute,
                MinuteSample {
                    requests: row.requests as u64,
                    hit_sum: row.hit_sum,
                },
            );
        }
    } else {
        let batches = state.mem_logs.batches.lock().await;
        for event in batches.iter().flatten() {
            let timestamp = crate::routes::event_timestamp(event);
            let hit_rate = event.usage.cache_hit_rate();
            if timestamp >= start
                && timestamp < end
                && !event.is_self_account
                && !excluded_users.contains(&event.tenant_id)
                && (200..300).contains(&event.status_code)
                && event.error_kind.is_none()
                && event.usage.total_input_tokens() > 0
                && hit_rate >= min_hit_rate
            {
                add(
                    event.group_id,
                    timestamp,
                    hit_rate * 100.0,
                );
            }
        }
    }

    let stored = state.group_picker_cache.read().await;
    let mut snapshots = stored.clone();
    drop(stored);
    let mut changed = false;
    let excluded_users_hash = excluded_users_hash(excluded_users);
    for (group_id, minutes) in by_group {
        let previous = snapshots.get(&group_id).copied();
        if let Some(snapshot) = latest_snapshot(&minutes, previous, min_hit_pct, excluded_users_hash)
            && Some(snapshot) != previous
        {
            snapshots.insert(group_id, snapshot);
            changed = true;
        }
    }
    if changed {
        if let Some(pg) = &state.pg {
            let value = serde_json::to_value(&snapshots)
                .map_err(|error| CanonicalError::codec(error.to_string()))?;
            if state.node_control.can_persist() {
                pg.save_runtime_state_json(STATE_KEY, &value).await?;
            }
        }
        *state.group_picker_cache.write().await = snapshots;
    }
    Ok(())
}

pub(crate) fn spawn_refresh(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut initialized = false;
        let mut last_filter = None;
        loop {
            ticker.tick().await;
            if state.node_control.paused() || state.node_control.draining() { continue; }
            if !initialized && let Some(pg) = &state.pg {
                match pg.load_runtime_state_json(STATE_KEY).await {
                    Ok(Some(value)) => match serde_json::from_value(value) {
                        Ok(snapshots) => *state.group_picker_cache.write().await = snapshots,
                        Err(error) => {
                            tracing::warn!(%error, "invalid saved API key group cache samples")
                        }
                    },
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(%error, "failed to load API key group cache samples");
                        continue;
                    }
                }
            }
            let (min_hit_pct, excluded_users) = {
                let records = state.records.read().await;
                (records.site_settings.channel_cache_min_hit_pct,
                    records.site_settings.channel_cache_excluded_user_ids.clone())
            };
            let filter = (min_hit_pct, excluded_users_hash(&excluded_users));
            let history = if last_filter == Some(filter) {
                TimeDelta::minutes(WINDOW_MINUTES)
            } else {
                TimeDelta::hours(24)
            };
            match refresh(&state, history, min_hit_pct, &excluded_users).await {
                Ok(()) => {
                    initialized = true;
                    last_filter = Some(filter);
                }
                Err(error) => {
                    tracing::warn!(%error, "failed to update API key group cache samples")
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_traffic_keeps_last_reliable_snapshot_and_dense_traffic_replaces_it() {
        let row = |requests, hit_sum| MinuteSample { requests, hit_sum };
        let mut minutes = BTreeMap::from([(0, row(90, 8820.0)), (89, row(10, 980.0))]);
        let first = latest_snapshot(&minutes, None, 0, [0; 32]).unwrap();
        assert_eq!(first.requests, 100);
        assert_eq!(first.hit_rate, 98.0);
        assert_eq!(latest_snapshot(&BTreeMap::new(), Some(first), 0, [0; 32]), Some(first));
        assert_eq!(latest_snapshot(&BTreeMap::new(), Some(first), 0, [1; 32]), None);
        minutes.insert(91, row(3, 0.0));
        assert_eq!(latest_snapshot(&minutes, Some(first), 0, [0; 32]), Some(first));
        assert_eq!(latest_snapshot(&minutes, None, 0, [0; 32]), Some(first));
        minutes.insert(180, row(97, 4850.0));
        let second = latest_snapshot(&minutes, Some(first), 0, [0; 32]).unwrap();
        assert_eq!(second.requests, 100);
        assert_eq!(second.hit_rate, 48.5);
        assert!(second.sampled_at > first.sampled_at);
        assert!(
            latest_snapshot(&BTreeMap::new(), Some(first), 30, [0; 32]).is_none()
        );
        let filtered = BTreeMap::from([(0, row(100, 8500.0))]);
        let rebuilt = latest_snapshot(&filtered, Some(second), 30, [0; 32]).unwrap();
        assert_eq!(rebuilt.hit_rate, 85.0);
        assert_eq!(rebuilt.min_hit_pct, 30);
        assert!(
            latest_snapshot(
                &BTreeMap::from([(0, row(90, 8820.0)), (90, row(10, 980.0))]),
                None,
                0,
                [0; 32],
            )
            .is_none()
        );
    }
}
