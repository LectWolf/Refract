use std::{path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use refract_ir::{CanonicalError, ExecutionPath, NormalizedUsage, Protocol, RequestMetrics};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use tracing::{error, warn};
use uuid::Uuid;

use crate::pricing::CostBreakdown;

fn is_zero(value: &i64) -> bool {
    *value == 0
}

/// Complete billing + latency/cache/TPS audit event produced after each request finishes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestChargeEvent {
    pub request_id: Uuid,
    pub tenant_id: Uuid,
    pub api_key_id: Uuid,
    #[serde(default)]
    pub api_key_name: String,
    pub group_id: Uuid,
    pub account_id: Option<Uuid>,
    pub model: String,
    pub ingress_protocol: Protocol,
    pub upstream_protocol: Protocol,
    pub execution_path: ExecutionPath,
    pub status_code: u16,
    pub usage: NormalizedUsage,
    pub metrics: RequestMetrics,
    pub cost: CostBreakdown,
    #[serde(default)]
    pub upstream_cost_nano_cny: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub a6_cost_pending: bool,
    /// The retail charge was waived after routing around an unavailable primary.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failover_compensated: bool,
    /// Retail charge waived for this request, in nano-CNY.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub compensated_cost_nano_cny: i64,
    #[serde(default)]
    pub profit_nano_cny: i64,
    pub error_kind: Option<String>,
    /// Execution mode: "stream", "sync", "compact", or "image".
    #[serde(default)]
    pub request_mode: Option<String>,
    /// Reasoning effort parsed from request payload (e.g. "low", "medium", "high", "xhigh").
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    /// Upstream status code recorded on failed requests (for admin error inspection).
    #[serde(default)]
    pub upstream_status_code: Option<u16>,
    /// Redacted upstream error summary (visible to admins only).
    #[serde(default)]
    pub upstream_error_message: Option<String>,
    /// Detailed redacted upstream diagnostic payload (visible to admins only).
    #[serde(default)]
    pub upstream_error_detail: Option<String>,
    /// True when the request executed via the user's own BYO self-added account (0 CNY billed).
    #[serde(default)]
    pub is_self_account: bool,
    /// Client IP extracted from proxy forwarded headers (`cf-connecting-ip`, `x-forwarded-for`, etc.).
    #[serde(default)]
    pub client_ip: Option<String>,
}

impl RequestChargeEvent {
    pub fn with_failover_compensation(mut self, eligible: bool, require_low_cache: bool) -> Self {
        let total_input = u128::from(self.usage.total_input_tokens());
        let low_cache = u128::from(self.usage.cache_read_tokens) * 2 < total_input;
        if eligible && (!require_low_cache || low_cache)
            && (200..300).contains(&self.status_code) && self.cost.total_nano_cny > 0
        {
            self.failover_compensated = true;
            self.compensated_cost_nano_cny = std::mem::take(&mut self.cost.total_nano_cny);
            self.profit_nano_cny = -self.upstream_cost_nano_cny;
        }
        self
    }

    pub fn request_timestamp(&self) -> Option<DateTime<Utc>> {
        self.request_id.get_timestamp().and_then(|timestamp| {
            let (seconds, nanos) = timestamp.to_unix();
            DateTime::from_timestamp(seconds as i64, nanos)
        })
    }

    pub fn has_recorded_usage(&self) -> bool {
        self.usage.total_input_tokens() > 0 || self.usage.billable_output_tokens() > 0
            || self.usage.image_count > 0 || self.usage.web_search_calls > 0
            || self.cost.total_nano_cny != 0 || self.upstream_cost_nano_cny != 0 || self.a6_cost_pending
            || self.failover_compensated || self.compensated_cost_nano_cny != 0
    }
}

#[async_trait]
pub trait LedgerSink: Send + Sync {
    async fn flush_batch(&self, batch: Vec<RequestChargeEvent>) -> Result<(), CanonicalError>;
}

/// Test/local sink accumulating flushed batches in memory, with optional local JSON persistence.
#[derive(Debug, Default)]
pub struct InMemoryLedgerSink {
    pub batches: Mutex<Vec<Vec<RequestChargeEvent>>>,
    persist_path: Option<PathBuf>,
    recent_limit: Option<usize>,
}

impl InMemoryLedgerSink {
    pub fn with_recent_limit(limit: usize) -> Self {
        Self { recent_limit: Some(limit), ..Self::default() }
    }

    pub fn with_persist_path(path: PathBuf) -> Self {
        let mut initial_batches = Vec::new();
        if path.is_file() {
            match std::fs::read_to_string(&path) {
                Ok(raw) => match serde_json::from_str::<Vec<RequestChargeEvent>>(&raw) {
                    Ok(events) if !events.is_empty() => {
                        initial_batches.push(events);
                    }
                    Ok(_) => {}
                    Err(e) => {
                        warn!(path = %path.display(), error = %e, "failed to parse local usage_logs snapshot");
                    }
                },
                Err(e) => {
                    warn!(path = %path.display(), error = %e, "failed to read local usage_logs snapshot");
                }
            }
        }
        Self {
            batches: Mutex::new(initial_batches),
            persist_path: Some(path),
            recent_limit: None,
        }
    }

    pub async fn persist_snapshot(&self) {
        let Some(path) = &self.persist_path else {
            return;
        };
        let events: Vec<RequestChargeEvent> = {
            let guard = self.batches.lock().await;
            guard.iter().flatten().cloned().collect()
        };
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            error!(path = %path.display(), error = %e, "failed creating local logs dir");
            return;
        }
        match serde_json::to_string_pretty(&events) {
            Ok(json) => {
                let tmp = path.with_extension("tmp");
                if let Err(e) = std::fs::write(&tmp, json) {
                    error!(path = %tmp.display(), error = %e, "failed writing temp usage_logs snapshot");
                    return;
                }
                if let Err(e) = std::fs::rename(&tmp, path) {
                    let _ = std::fs::remove_file(path);
                    if let Err(e2) = std::fs::rename(&tmp, path) {
                        error!(path = %path.display(), error = %e, fallback_err = %e2, "failed replacing local usage_logs snapshot");
                    }
                }
            }
            Err(e) => {
                error!(error = %e, "failed serializing local usage_logs snapshot");
            }
        }
    }
}

#[async_trait]
impl LedgerSink for InMemoryLedgerSink {
    async fn flush_batch(&self, batch: Vec<RequestChargeEvent>) -> Result<(), CanonicalError> {
        {
            let mut batches = self.batches.lock().await;
            batches.push(batch);
            if let Some(limit) = self.recent_limit {
                let mut excess = batches.iter().map(Vec::len).sum::<usize>().saturating_sub(limit);
                let full_batches = batches.iter().take_while(|batch| {
                    if excess < batch.len() {
                        return false;
                    }
                    excess -= batch.len();
                    true
                }).count();
                batches.drain(..full_batches);
                if excess > 0 && let Some(oldest) = batches.first_mut() {
                    oldest.drain(..excess);
                }
            }
        }
        if self.persist_path.is_some() {
            self.persist_snapshot().await;
        }
        Ok(())
    }
}

/// Composite sink that writes batches to a primary persistent store (e.g. PostgreSQL)
/// while keeping the in-memory read cache synchronized for live dashboard queries.
pub struct DualLedgerSink {
    pub primary: Arc<dyn LedgerSink>,
    pub mirror: Arc<InMemoryLedgerSink>,
}

#[async_trait]
impl LedgerSink for DualLedgerSink {
    async fn flush_batch(&self, batch: Vec<RequestChargeEvent>) -> Result<(), CanonicalError> {
        self.primary.flush_batch(batch.clone()).await?;
        let _ = self.mirror.flush_batch(batch).await;
        Ok(())
    }
}

/// Handle to the bounded background billing & request-log batch writer.
pub struct LedgerWorkerHandle {
    tx: Option<mpsc::Sender<RequestChargeEvent>>,
    join: JoinHandle<()>,
}

impl LedgerWorkerHandle {
    /// Wait for capacity before updating the local balance or spending counters.
    pub async fn reserve(&self) -> Option<mpsc::Permit<'_, RequestChargeEvent>> {
        self.tx.as_ref()?.reserve().await.ok()
    }

    /// Closes the channel and flushes all remaining buffered events before server exit.
    pub async fn shutdown(mut self) {
        self.tx.take();
        let _ = self.join.await;
    }
}

async fn flush_with_retry(sink: &dyn LedgerSink, buffer: &mut Vec<RequestChargeEvent>) {
    if buffer.is_empty() {
        return;
    }
    let mut delay = Duration::from_millis(250);
    loop {
        match sink.flush_batch(buffer.clone()).await {
            Ok(()) => {
                buffer.clear();
                return;
            }
            Err(error) => {
                error!(%error, retry_ms = delay.as_millis(), events = buffer.len(), "ledger batch flush failed; retrying");
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(5));
            }
        }
    }
}

/// Spawns the background worker flushing every `batch_size` events or `flush_interval`.
pub fn spawn_ledger_worker(
    sink: Arc<dyn LedgerSink>,
    channel_capacity: usize,
    batch_size: usize,
    flush_interval: Duration,
) -> LedgerWorkerHandle {
    let (tx, mut rx) = mpsc::channel::<RequestChargeEvent>(channel_capacity);
    let max_batch = batch_size.max(1);

    let join = tokio::spawn(async move {
        let mut buffer = Vec::with_capacity(max_batch);
        let mut ticker = tokio::time::interval(flush_interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                maybe_ev = rx.recv() => {
                    match maybe_ev {
                        Some(ev) => {
                            buffer.push(ev);
                            if buffer.len() >= max_batch {
                                flush_with_retry(sink.as_ref(), &mut buffer).await;
                            }
                        }
                        None => {
                            flush_with_retry(sink.as_ref(), &mut buffer).await;
                            break;
                        }
                    }
                }
                _ = ticker.tick() => {
                    flush_with_retry(sink.as_ref(), &mut buffer).await;
                }
            }
        }
    });

    LedgerWorkerHandle { tx: Some(tx), join }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_event(i: usize) -> RequestChargeEvent {
        RequestChargeEvent {
            request_id: Uuid::now_v7(),
            tenant_id: Uuid::now_v7(),
            api_key_id: Uuid::now_v7(),
            api_key_name: "test-key".into(),
            group_id: Uuid::now_v7(),
            account_id: None,
            model: format!("model-{i}"),
            ingress_protocol: Protocol::OpenAiChat,
            upstream_protocol: Protocol::OpenAiChat,
            execution_path: ExecutionPath::FastPath,
            status_code: 200,
            usage: NormalizedUsage::from_openai(100, 20, 50, 0),
            metrics: RequestMetrics {
                ttft_ms: Some(120),
                total_duration_ms: 1120,
            },
            cost: CostBreakdown {
                total_nano_cny: 1000,
                ..CostBreakdown::default()
            },
            upstream_cost_nano_cny: 600,
            a6_cost_pending: false,
            failover_compensated: false,
            compensated_cost_nano_cny: 0,
            profit_nano_cny: 400,
            error_kind: None,
            request_mode: Some("sync".to_string()),
            reasoning_effort: None,
            upstream_status_code: None,
            upstream_error_message: None,
            upstream_error_detail: None,
            is_self_account: false,
            client_ip: None,
        }
    }

    #[test]
    fn primary_switch_waives_only_observed_cache_rates_below_fifty_percent() {
        for (prompt, cached, waived) in [(100, 0, true), (100, 49, true), (100, 50, false), (100, 51, false), (0, 0, false)] {
            let mut event = dummy_event(1);
            event.usage = NormalizedUsage::from_openai(prompt, cached, 50, 0);
            let event = event.with_failover_compensation(true, true);
            assert_eq!(event.failover_compensated, waived, "{cached}/{prompt}");
            assert_eq!(event.cost.total_nano_cny, if waived { 0 } else { 1000 });
            assert_eq!(event.compensated_cost_nano_cny, if waived { 1000 } else { 0 });
            assert_eq!(event.profit_nano_cny, if waived { -600 } else { 400 });
        }
    }

    #[tokio::test]
    async fn worker_flushes_all_buffered_events_across_batches_on_shutdown() {
        let sink = Arc::new(InMemoryLedgerSink::default());
        let handle = spawn_ledger_worker(sink.clone(), 512, 100, Duration::from_secs(10));

        for i in 0..250 {
            handle.reserve().await.unwrap().send(dummy_event(i));
        }
        handle.shutdown().await;

        let batches = sink.batches.lock().await;
        let total: usize = batches.iter().map(Vec::len).sum();
        assert_eq!(total, 250);
        assert!(batches.len() >= 3);
    }

    #[tokio::test]
    async fn persisted_sink_round_trips_usage_logs_across_reload() {
        let tmp_path = std::env::temp_dir().join(format!("refract_usage_test_{}.json", Uuid::now_v7()));
        {
            let sink = InMemoryLedgerSink::with_persist_path(tmp_path.clone());
            sink.flush_batch(vec![dummy_event(1), dummy_event(2)])
                .await
                .expect("flush should persist");
        }
        let reloaded = InMemoryLedgerSink::with_persist_path(tmp_path.clone());
        let guard = reloaded.batches.lock().await;
        let total: usize = guard.iter().map(Vec::len).sum();
        assert_eq!(total, 2);
        drop(guard);
        let _ = std::fs::remove_file(&tmp_path);
    }

    #[tokio::test]
    async fn full_queue_waits_and_failed_flush_retries_the_same_events() {
        use std::sync::atomic::{AtomicBool, Ordering};

        #[derive(Default)]
        struct RecoveringSink {
            failed: AtomicBool,
            resume: tokio::sync::Notify,
            events: InMemoryLedgerSink,
        }

        #[async_trait]
        impl LedgerSink for RecoveringSink {
            async fn flush_batch(&self, batch: Vec<RequestChargeEvent>) -> Result<(), CanonicalError> {
                if !self.failed.swap(true, Ordering::Relaxed) {
                    self.resume.notified().await;
                    return Err(CanonicalError::new(refract_ir::ErrorKind::UpstreamUnavailable, 503, "test storage outage"));
                }
                self.events.flush_batch(batch).await
            }
        }

        let sink = Arc::new(RecoveringSink::default());
        let handle = spawn_ledger_worker(sink.clone(), 1, 1, Duration::from_secs(60));
        let events = [dummy_event(1), dummy_event(2), dummy_event(3)];
        let expected = events.each_ref().map(|event| event.request_id);
        let [first, second, third] = events;
        handle.reserve().await.unwrap().send(first);
        handle.reserve().await.unwrap().send(second);
        assert!(tokio::time::timeout(Duration::from_millis(20), handle.reserve()).await.is_err());
        sink.resume.notify_one();
        tokio::time::timeout(Duration::from_secs(5), handle.reserve()).await.unwrap().unwrap().send(third);
        handle.shutdown().await;

        let batches = sink.events.batches.lock().await;
        let actual: Vec<_> = batches.iter().flatten().map(|event| event.request_id).collect();
        assert_eq!(actual, expected);
    }
}
