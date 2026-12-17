use std::{path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use refract_ir::{CanonicalError, ExecutionPath, NormalizedUsage, Protocol, RequestMetrics};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use tracing::{error, warn};
use uuid::Uuid;

use crate::pricing::CostBreakdown;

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
    pub fn has_recorded_usage(&self) -> bool {
        self.usage.total_input_tokens() > 0 || self.usage.billable_output_tokens() > 0
            || self.usage.image_count > 0 || self.usage.web_search_calls > 0
            || self.cost.total_nano_cny != 0 || self.upstream_cost_nano_cny != 0 || self.a6_cost_pending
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

/// Handle to the non-blocking background billing & request-log batch writer.
pub struct LedgerWorkerHandle {
    tx: Option<mpsc::Sender<RequestChargeEvent>>,
    join: JoinHandle<()>,
}

impl LedgerWorkerHandle {
    /// Enqueues a billing event without blocking the request hot path.
    pub fn enqueue(&self, event: RequestChargeEvent) -> bool {
        let Some(tx) = &self.tx else {
            return false;
        };
        tx.try_send(event).is_ok()
    }

    /// Closes the channel and flushes all remaining buffered events before server exit.
    pub async fn shutdown(mut self) {
        self.tx.take();
        let _ = self.join.await;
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
                                let batch = std::mem::take(&mut buffer);
                                if let Err(e) = sink.flush_batch(batch).await {
                                    error!("ledger batch flush failed: {e}");
                                }
                            }
                        }
                        None => {
                            if !buffer.is_empty() {
                                let batch = std::mem::take(&mut buffer);
                                if let Err(e) = sink.flush_batch(batch).await {
                                    error!("final ledger batch flush failed: {e}");
                                }
                            }
                            break;
                        }
                    }
                }
                _ = ticker.tick() => {
                    if !buffer.is_empty() {
                        let batch = std::mem::take(&mut buffer);
                        if let Err(e) = sink.flush_batch(batch).await {
                            error!("periodic ledger batch flush failed: {e}");
                        }
                    }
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

    #[tokio::test]
    async fn worker_flushes_all_buffered_events_across_batches_on_shutdown() {
        let sink = Arc::new(InMemoryLedgerSink::default());
        let handle = spawn_ledger_worker(sink.clone(), 512, 100, Duration::from_secs(10));

        for i in 0..250 {
            assert!(handle.enqueue(dummy_event(i)));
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
}
