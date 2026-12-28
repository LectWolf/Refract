use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use futures_util::TryStreamExt;
use refract_ir::{CanonicalError, ErrorKind};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool, postgres::PgPoolOptions};
use uuid::Uuid;

use crate::{
    cache::ApiKeySnapshot,
    ledger_worker::{LedgerSink, RequestChargeEvent},
    pricing::{CostBreakdown, ModelPriceRule, PricingCatalog, PricingMode},
};
use refract_ir::{ExecutionPath, NormalizedUsage, Protocol, RequestMetrics};

#[path = "a6_cost.rs"]
pub mod a6_cost;

/// User-facing request performance & billing detail row.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct RequestLogItem {
    pub id: Uuid,
    pub model: String,
    pub ingress_protocol: String,
    pub upstream_protocol: String,
    pub execution_path: String,
    pub status_code: i32,
    pub cost_nano_cny: i64,
    pub group_multiplier_bps: i32,
    pub user_multiplier_bps: i32,
    pub uncached_input_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_5m_tokens: i64,
    pub cache_write_1h_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_tokens: i64,
    pub image_count: i32,
    pub cache_hit_rate: f64,
    pub ttft_ms: Option<i32>,
    pub total_duration_ms: i32,
    pub tps: f64,
    pub error_kind: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// PostgreSQL 19 repository wrapper sized for lean memory footprint (default max 10 conns).
#[derive(Clone)]
pub struct PgStore {
    pool: PgPool,
}

#[derive(FromRow)]
pub struct GroupMonitorLog {
    pub tenant_id: Uuid,
    pub group_id: Uuid,
    pub account_id: Option<Uuid>,
    pub is_self_account: bool,
    pub created_at: DateTime<Utc>,
    pub status_code: i32,
    pub error_kind: Option<String>,
    pub upstream_message: Option<String>,
    pub cache_hit_rate: f64,
    pub ttft_ms: Option<i32>,
}

#[derive(FromRow)]
pub struct AccountUsageLog {
    pub id: Uuid,
    pub request_at: DateTime<Utc>,
    pub model: String,
    pub status_code: i32,
    pub cost_nano_cny: i64,
    pub upstream_cost_nano_cny: i64,
    pub uncached_input_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub output_tokens: i64,
    pub image_count: i32,
    pub cache_hit_rate: f64,
    pub ttft_ms: Option<i64>,
    pub total_duration_ms: i64,
    pub tps: f64,
    pub error_kind: Option<String>,
    pub upstream_status_code: Option<i32>,
    pub upstream_message: Option<String>,
}

#[derive(FromRow)]
pub struct PublicPerformanceLog {
    pub tenant_id: Uuid,
    pub model: String,
    pub account_id: Option<Uuid>,
    pub request_at: DateTime<Utc>,
    pub status_code: i32,
    pub error_kind: Option<String>,
    pub upstream_message: Option<String>,
    pub cache_hit_rate: Option<f64>,
    pub request_mode: Option<String>,
    pub ttft_ms: Option<i32>,
    pub duration_ms: i32,
}

#[derive(Debug, sqlx::FromRow)]
pub struct GroupCacheMinute {
    pub group_id: Uuid,
    pub minute: i64,
    pub requests: i64,
    pub hit_sum: f64,
}

#[derive(Default, FromRow)]
pub struct OverviewTotals {
    pub bucket: Option<DateTime<Utc>>,
    pub model: Option<String>,
    pub protocol: Option<String>,
    pub requests: i64,
    pub revenue: i64,
    pub upstream_cost: i64,
    pub tokens: i64,
    pub avg_ttft_ms: Option<i64>,
    pub cache_hit_rate: f64,
    pub fast_paths: i64,
    pub ir_paths: i64,
    pub errors: i64,
}

#[derive(Default, FromRow)]
pub struct TenantReserveUsage {
    pub cost_24h: i64,
    pub cost_7d: i64,
    pub active_7d: bool,
    pub pending_a6_7d: i64,
}

macro_rules! request_event_columns {
    () => {
        "id, tenant_id, api_key_id, api_key_name, group_id, account_id, model, \
                    ingress_protocol, upstream_protocol, execution_path, status_code, \
                    cost_nano_cny, upstream_cost_nano_cny, profit_nano_cny, \
                    group_multiplier_bps, user_multiplier_bps, \
                    uncached_input_tokens, cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens, \
                    output_tokens, reasoning_tokens, image_count, ttft_ms, total_duration_ms, \
                    error_kind, request_mode, reasoning_effort, upstream_status_code, \
                    upstream_error_message, upstream_error_detail, web_search_calls, cost_breakdown, \
                    web_search_nano_cny, service_tier, is_self_account, client_ip, a6_cost_pending, \
                    failover_compensated, compensated_cost_nano_cny"
    };
}
pub(super) use request_event_columns;

#[derive(FromRow)]
pub(crate) struct LogRow {
    id: Uuid,
    tenant_id: Uuid,
    api_key_id: Uuid,
    api_key_name: String,
    group_id: Uuid,
    account_id: Option<Uuid>,
    model: String,
    ingress_protocol: String,
    upstream_protocol: String,
    execution_path: String,
    status_code: i32,
    cost_nano_cny: i64,
    upstream_cost_nano_cny: i64,
    profit_nano_cny: i64,
    group_multiplier_bps: i32,
    user_multiplier_bps: i32,
    uncached_input_tokens: i64,
    cache_read_tokens: i64,
    cache_write_5m_tokens: i64,
    cache_write_1h_tokens: i64,
    output_tokens: i64,
    reasoning_tokens: i64,
    image_count: i32,
    ttft_ms: Option<i32>,
    total_duration_ms: i32,
    error_kind: Option<String>,
    request_mode: Option<String>,
    reasoning_effort: Option<String>,
    upstream_status_code: Option<i32>,
    upstream_error_message: Option<String>,
    upstream_error_detail: Option<String>,
    web_search_calls: i32,
    web_search_nano_cny: i64,
    cost_breakdown: Option<sqlx::types::Json<CostBreakdown>>,
    a6_cost_pending: bool,
    failover_compensated: bool,
    compensated_cost_nano_cny: i64,
    service_tier: Option<String>,
    is_self_account: bool,
    client_ip: Option<String>,
}
pub(crate) async fn decode_request_events(
    mut rows: impl futures_util::Stream<Item = Result<LogRow, sqlx::Error>> + Unpin,
) -> Result<Vec<RequestChargeEvent>, CanonicalError> {
    let parse_proto = |s: &str| match s {
        "OpenAiResponses" => Protocol::OpenAiResponses,
        "AnthropicMessages" => Protocol::AnthropicMessages,
        "GeminiGenAi" => Protocol::GeminiGenAi,
        "OpenAiImage" => Protocol::OpenAiImage,
        "GeminiImage" => Protocol::GeminiImage,
        _ => Protocol::OpenAiChat,
    };
    let mut out = Vec::new();
    while let Some(r) = rows.try_next().await.map_err(pg_err)? {
            let exec = if r.execution_path == "IrPath" {
                ExecutionPath::IrPath
            } else {
                ExecutionPath::FastPath
            };
            let upstream_protocol = parse_proto(&r.upstream_protocol);
            out.push(RequestChargeEvent {
                request_id: r.id,
                tenant_id: r.tenant_id,
                api_key_id: r.api_key_id,
                api_key_name: r.api_key_name,
                group_id: r.group_id,
                account_id: r.account_id,
                model: r.model,
                ingress_protocol: parse_proto(&r.ingress_protocol),
                upstream_protocol,
                execution_path: exec,
                status_code: r.status_code as u16,
                usage: NormalizedUsage {
                    uncached_input_tokens: r.uncached_input_tokens.max(0) as u64,
                    cache_read_tokens: r.cache_read_tokens.max(0) as u64,
                    cache_write_tokens: r
                        .cache_write_5m_tokens
                        .saturating_add(r.cache_write_1h_tokens)
                        .max(0) as u64,
                    cache_write_5m_tokens: r.cache_write_5m_tokens.max(0) as u64,
                    cache_write_1h_tokens: r.cache_write_1h_tokens.max(0) as u64,
                    output_tokens: r.output_tokens.max(0) as u64,
                    reasoning_tokens: r.reasoning_tokens.max(0) as u64,
                    output_includes_reasoning: matches!(
                        upstream_protocol,
                        Protocol::OpenAiChat | Protocol::OpenAiResponses | Protocol::AnthropicMessages
                    ),
                    image_count: r.image_count.max(0) as u32,
                    image_billing: None,
                    web_search_calls: r.web_search_calls.max(0) as u32,
                    service_tier: r.service_tier,
                },
                metrics: RequestMetrics {
                    ttft_ms: r.ttft_ms.map(|v| v.max(0) as u64),
                    total_duration_ms: r.total_duration_ms.max(0) as u64,
                },
                a6_cost_pending: r.a6_cost_pending,
                failover_compensated: r.failover_compensated,
                compensated_cost_nano_cny: r.compensated_cost_nano_cny,
                cost: r.cost_breakdown.map(|cost| cost.0).unwrap_or_else(|| CostBreakdown {
                    total_nano_cny: r.cost_nano_cny,
                    group_multiplier_bps: r.group_multiplier_bps.max(0) as u32,
                    user_multiplier_bps: r.user_multiplier_bps.max(0) as u32,
                    web_search_calls: r.web_search_calls.max(0) as u32,
                    web_search_nano_cny: r.web_search_nano_cny,
                    ..CostBreakdown::default()
                }),
                upstream_cost_nano_cny: r.upstream_cost_nano_cny,
                profit_nano_cny: r.profit_nano_cny,
                error_kind: r.error_kind,
                request_mode: r.request_mode,
                reasoning_effort: r.reasoning_effort,
                upstream_status_code: r.upstream_status_code.map(|s| s as u16),
                upstream_error_message: r.upstream_error_message,
                upstream_error_detail: r.upstream_error_detail,
                is_self_account: r.is_self_account,
                client_ip: r.client_ip,
            });
    }
    out.reverse();
    Ok(out)
}

impl PgStore {
    pub async fn visit_account_usage_logs(
        &self,
        account_id: Uuid,
        tenant_id: Option<Uuid>,
        mut visit: impl FnMut(AccountUsageLog),
    ) -> Result<(), CanonicalError> {
        use crate::usage_report::EVENT_TIME;
        let query = format!(
            "SELECT id, {EVENT_TIME} AS request_at, model, status_code, cost_nano_cny,
                    upstream_cost_nano_cny, uncached_input_tokens, cache_read_tokens,
                    cache_write_5m_tokens + cache_write_1h_tokens AS cache_write_tokens,
                    output_tokens, image_count, cache_hit_rate, ttft_ms::bigint,
                    total_duration_ms::bigint, tps, error_kind, upstream_status_code,
                    COALESCE(upstream_error_message, upstream_error_detail) AS upstream_message
             FROM request_logs WHERE account_id = $1 AND ($2::uuid IS NULL OR tenant_id = $2)"
        );
        let mut rows = sqlx::query_as::<_, AccountUsageLog>(&query)
            .bind(account_id).bind(tenant_id).fetch(&self.pool);
        while let Some(row) = rows.try_next().await.map_err(pg_err)? {
            visit(row);
        }
        Ok(())
    }

    pub async fn reward_usage_totals(
        &self,
        keys: &[Uuid],
        from: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<(i64, i64, i64, i64), CanonicalError> {
        sqlx::query_as(
            "SELECT count(*) FILTER (WHERE ok),
                    coalesce(sum(coalesce((cost_breakdown->>'reward_tokens')::bigint,
                        uncached_input_tokens + cache_read_tokens + cache_write_5m_tokens
                        + cache_write_1h_tokens + output_tokens
                        + CASE WHEN upstream_protocol = 'GeminiGenAi' THEN reasoning_tokens ELSE 0 END))
                        FILTER (WHERE ok), 0)::bigint,
                    coalesce(sum(upstream_cost_nano_cny), 0)::bigint,
                    count(*) FILTER (WHERE a6_cost_pending)
             FROM (
                 SELECT *, status_code >= 200 AND status_code < 300 AND error_kind IS NULL AS ok
                 FROM request_logs WHERE created_at >= $1 AND created_at < $2
                     AND (coalesce((cost_breakdown->>'reward_tokens')::bigint,0) > 0
                       OR (group_multiplier_bps = 0 AND api_key_id = ANY($3)))
                     AND error_kind IS DISTINCT FROM 'RouteFailover'
             ) AS reward_logs",
        )
        .bind(from).bind(until).bind(keys).fetch_one(self.pool()).await.map_err(pg_err)
    }

    pub async fn reward_qualifying_requests(&self, tenant: Uuid, start: DateTime<Utc>, limit: u32) -> Result<i64, CanonicalError> {
        sqlx::query_scalar("SELECT count(DISTINCT id) FROM (
            SELECT id FROM request_logs WHERE tenant_id=$1 AND created_at >= $2
            AND status_code>=200 AND status_code<300 AND error_kind IS NULL AND cost_nano_cny>0
            AND account_id IS NOT NULL AND NOT is_self_account LIMIT $3
        ) AS eligible")
            .bind(tenant).bind(start).bind(i64::from(limit)).fetch_one(self.pool()).await.map_err(pg_err)
    }

    pub async fn tenant_reserve_usage(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<(Uuid, TenantReserveUsage)>, CanonicalError> {
        let rows: Vec<(Uuid, i64, i64, bool, i64)> = sqlx::query_as(
            "SELECT tenant_id,
                    coalesce(sum(upstream_cost_nano_cny) FILTER (WHERE created_at >= $2), 0)::bigint,
                    coalesce(sum(upstream_cost_nano_cny), 0)::bigint,
                    bool_or(status_code >= 200 AND status_code < 300 AND error_kind IS NULL),
                    count(*) FILTER (WHERE a6_cost_pending)
             FROM request_logs
             WHERE created_at >= $1 AND created_at < $3 AND error_kind IS DISTINCT FROM 'RouteFailover'
             GROUP BY tenant_id",
        )
        .bind(now - Duration::days(7))
        .bind(now - Duration::days(1))
        .bind(now)
        .fetch_all(&self.pool)
        .await
        .map_err(pg_err)?;
        Ok(rows.into_iter().map(|(id, cost_24h, cost_7d, active_7d, pending_a6_7d)| {
            (id, TenantReserveUsage { cost_24h, cost_7d, active_7d, pending_a6_7d })
        }).collect())
    }

    pub async fn overview_totals(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        daily: bool,
    ) -> Result<Vec<OverviewTotals>, CanonicalError> {
        sqlx::query_as::<_, OverviewTotals>(
            "SELECT date_bin(CASE WHEN $3 THEN interval '1 day' ELSE interval '1 hour' END,
                        created_at, TIMESTAMPTZ '1970-01-01 00:00:00+08') AS bucket,
                    model, ingress_protocol AS protocol,
                    CASE WHEN GROUPING(model) = 0 THEN count(*) FILTER (WHERE ok) ELSE count(*) END AS requests,
                    coalesce(CASE WHEN GROUPING(model) = 0 THEN sum(cost_nano_cny) FILTER (WHERE ok)
                        ELSE sum(cost_nano_cny) END, 0)::bigint AS revenue,
                    coalesce(CASE WHEN GROUPING(model) = 0 THEN sum(upstream_cost_nano_cny) FILTER (WHERE ok)
                        ELSE sum(upstream_cost_nano_cny) END, 0)::bigint AS upstream_cost,
                    coalesce(CASE WHEN GROUPING(model) = 0 THEN sum(used_tokens) FILTER (WHERE ok)
                        ELSE sum(used_tokens) END, 0)::bigint AS tokens,
                    floor(CASE WHEN GROUPING(model) = 0 THEN avg(ttft_ms) FILTER (WHERE ok)
                        ELSE avg(ttft_ms) END)::bigint AS avg_ttft_ms,
                    coalesce(avg(coalesce(cache_read_tokens::float8 / nullif(uncached_input_tokens
                        + cache_read_tokens + cache_write_5m_tokens + cache_write_1h_tokens, 0), 0)), 0) AS cache_hit_rate,
                    count(*) FILTER (WHERE execution_path = 'FastPath') AS fast_paths,
                    count(*) FILTER (WHERE execution_path = 'IrPath') AS ir_paths,
                    count(*) FILTER (WHERE status_code <> 499 AND (status_code >= 400 OR error_kind IS NOT NULL)) AS errors
             FROM (
                 SELECT *, status_code < 400 AND error_kind IS NULL AS ok,
                     uncached_input_tokens + cache_read_tokens + cache_write_5m_tokens
                         + cache_write_1h_tokens + output_tokens AS used_tokens
                 FROM request_logs WHERE created_at >= $1 AND created_at < $2
                    AND error_kind IS DISTINCT FROM 'RouteFailover'
             ) AS sample
             GROUP BY GROUPING SETS ((bucket), (model), (ingress_protocol), ())
             HAVING GROUPING(model) = 1 OR count(*) FILTER (WHERE ok) > 0",
        )
        .bind(start)
        .bind(end)
        .bind(daily)
        .fetch_all(&self.pool)
        .await
        .map_err(pg_err)
    }

    pub async fn key_usage_totals(
        &self, tenant: Uuid, from: DateTime<Utc>, today: DateTime<Utc>,
    ) -> Result<Vec<(Uuid, i64, i64, i64, i64)>, sqlx::Error> {
        sqlx::query_as(
            "SELECT api_key_id, COUNT(*) FILTER (WHERE created_at >= $3), COUNT(*),
                COALESCE(SUM(cost_nano_cny) FILTER (WHERE created_at >= $3),0)::bigint,
                COALESCE(SUM(cost_nano_cny),0)::bigint
             FROM request_logs WHERE tenant_id=$1 AND created_at >= $2
                AND error_kind IS DISTINCT FROM 'RouteFailover' GROUP BY api_key_id",
        ).bind(tenant).bind(from).bind(today).fetch_all(&self.pool).await
    }

    pub async fn tenant_usage_cost(
        &self,
        tenant: Uuid,
        from: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<i64, CanonicalError> {
        sqlx::query_scalar(
            "SELECT COALESCE(SUM(cost_nano_cny), 0)::bigint
             FROM request_logs WHERE tenant_id = $1 AND created_at >= $2 AND created_at < $3
                AND error_kind IS DISTINCT FROM 'RouteFailover'",
        )
        .bind(tenant)
        .bind(from)
        .bind(until)
        .fetch_one(&self.pool)
        .await
        .map_err(pg_err)
    }

    pub async fn visit_group_monitor_logs(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        mut visit: impl FnMut(GroupMonitorLog),
    ) -> Result<(), CanonicalError> {
        let mut rows = sqlx::query_as::<_, GroupMonitorLog>(
            "SELECT tenant_id, group_id, account_id, is_self_account, created_at, status_code, error_kind,
                    COALESCE(upstream_error_message, upstream_error_detail) AS upstream_message,
                    COALESCE(cache_read_tokens::float8 / NULLIF(uncached_input_tokens + cache_read_tokens
                        + cache_write_5m_tokens + cache_write_1h_tokens, 0), 0) AS cache_hit_rate, ttft_ms
             FROM request_logs WHERE created_at >= $1 AND created_at < $2",
        ).bind(start).bind(end).fetch(&self.pool);
        while let Some(row) = rows.try_next().await.map_err(pg_err)? {
            visit(row);
        }
        Ok(())
    }

    pub async fn group_cache_samples(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        min_hit_rate: f64,
        excluded_users: &[Uuid],
    ) -> Result<Vec<GroupCacheMinute>, CanonicalError> {
        use crate::usage_report::EVENT_TIME;
        let query = format!(
            "SELECT group_id, floor(extract(epoch FROM {EVENT_TIME}) / 60)::bigint AS minute,
                    COUNT(*) AS requests, SUM(cache_hit_rate * 100) AS hit_sum
             FROM request_logs
             WHERE created_at >= $1 AND {EVENT_TIME} >= $1 AND {EVENT_TIME} < $2 AND NOT is_self_account
               AND status_code >= 200 AND status_code < 300 AND error_kind IS NULL
               AND cache_hit_rate >= $3 AND tenant_id <> ALL($4)
               AND (uncached_input_tokens > 0 OR cache_read_tokens > 0
                    OR cache_write_5m_tokens > 0 OR cache_write_1h_tokens > 0)
             GROUP BY group_id, minute",
        );
        sqlx::query_as(&query)
        .bind(start)
        .bind(end)
        .bind(min_hit_rate)
        .bind(excluded_users)
        .fetch_all(&self.pool)
        .await
        .map_err(pg_err)
    }

    pub async fn visit_public_performance_logs(
        &self,
        group_id: Uuid,
        models: &[String],
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        mut visit: impl FnMut(PublicPerformanceLog),
    ) -> Result<(), CanonicalError> {
        use crate::usage_report::EVENT_TIME;
        let query = format!(
            "SELECT tenant_id, model, account_id, {EVENT_TIME} AS request_at, status_code, error_kind,
                    COALESCE(upstream_error_message, upstream_error_detail) AS upstream_message,
                    cache_read_tokens::float8 / NULLIF(uncached_input_tokens + cache_read_tokens
                        + cache_write_5m_tokens + cache_write_1h_tokens, 0) AS cache_hit_rate,
                    request_mode, ttft_ms, total_duration_ms AS duration_ms
             FROM request_logs
             WHERE group_id = $1 AND created_at >= $2
               AND {EVENT_TIME} >= $2 AND {EVENT_TIME} < $3
               AND model = ANY($4) AND NOT is_self_account
               AND error_kind IS DISTINCT FROM 'RouteFailover'",
        );
        let mut rows = sqlx::query_as::<_, PublicPerformanceLog>(&query)
            .bind(group_id).bind(start).bind(end).bind(models).fetch(&self.pool);
        while let Some(row) = rows.try_next().await.map_err(pg_err)? {
            visit(row);
        }
        Ok(())
    }

    pub async fn connect(database_url: &str, max_connections: u32) -> Result<Self, CanonicalError> {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections.max(2))
            .acquire_timeout(std::time::Duration::from_secs(10))
            .connect(database_url)
            .await
            .map_err(pg_err)?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn ping(&self) -> Result<(), CanonicalError> {
        sqlx::query("SELECT 1")
            .execute(&self.pool)
            .await
            .map_err(pg_err)?;
        Ok(())
    }

    pub async fn is_writable_primary(&self) -> Result<bool, CanonicalError> {
        sqlx::query_scalar("SELECT NOT pg_is_in_recovery() AND current_setting('transaction_read_only') = 'off'")
            .fetch_one(&self.pool)
            .await
            .map_err(pg_err)
    }

    pub async fn load_runtime_state_json(
        &self,
        state_key: &str,
    ) -> Result<Option<serde_json::Value>, CanonicalError> {
        let row: Option<(serde_json::Value,)> = sqlx::query_as(
            "SELECT payload FROM refract_runtime_state WHERE state_key = $1",
        )
        .bind(state_key)
        .fetch_optional(&self.pool)
        .await
        .map_err(pg_err)?;
        Ok(row.map(|(v,)| v))
    }

    pub async fn save_runtime_state_json(
        &self,
        state_key: &str,
        payload: &serde_json::Value,
    ) -> Result<(), CanonicalError> {
        sqlx::query(
            "INSERT INTO refract_runtime_state (state_key, payload, updated_at) \
             VALUES ($1, $2, NOW()) \
             ON CONFLICT (state_key) DO UPDATE SET payload = EXCLUDED.payload, updated_at = NOW()",
        )
        .bind(state_key)
        .bind(payload)
        .execute(&self.pool)
        .await
        .map_err(pg_err)?;
        Ok(())
    }

    pub async fn load_runtime_account_credential(
        &self,
        account_id: &str,
    ) -> Result<Option<serde_json::Value>, CanonicalError> {
        sqlx::query_scalar(
            "SELECT payload->'account_credentials'->$1::text FROM refract_runtime_state
             WHERE state_key = 'runtime_v1' AND payload->'accounts' ? $1::text
               AND payload->'account_credentials' ? $1::text",
        )
        .bind(account_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(pg_err)
    }

    pub async fn replace_runtime_codex_credential(
        &self,
        account_id: &str,
        access_token: &str,
        refresh_token: &str,
        credential: &serde_json::Value,
    ) -> Result<bool, CanonicalError> {
        let mut tx = self.pool.begin().await.map_err(pg_err)?;
        // Let PostgreSQL cancel a blocked write before returning control to the
        // snapshot writer. A client-side timeout alone leaves the write in flight.
        sqlx::query("SET LOCAL statement_timeout = '4s'")
            .execute(&mut *tx)
            .await
            .map_err(pg_err)?;
        let result = sqlx::query(
            "UPDATE refract_runtime_state
             SET payload = jsonb_set(payload, ARRAY['account_credentials', $1::text], $4, false),
                 updated_at = now()
             WHERE state_key = 'runtime_v1' AND payload->'accounts' ? $1::text
               AND payload #>> ARRAY['account_credentials', $1::text, 'provider'] = 'chat_gpt_codex'
               AND payload #>> ARRAY['account_credentials', $1::text, 'state', 'access_token'] = $2
               AND payload #>> ARRAY['account_credentials', $1::text, 'state', 'refresh_token'] = $3",
        )
        .bind(account_id)
        .bind(access_token)
        .bind(refresh_token)
        .bind(credential)
        .execute(&mut *tx)
        .await
        .map_err(pg_err)?;
        tx.commit().await.map_err(pg_err)?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn load_recent_request_logs(
        &self,
        limit: i64,
    ) -> Result<Vec<RequestChargeEvent>, CanonicalError> {
        self.load_request_events(None, None, None, Some(limit.max(1))).await
    }

    pub async fn load_request_events(
        &self,
        tenant_id: Option<Uuid>,
        from: Option<DateTime<Utc>>,
        through: Option<DateTime<Utc>>,
        limit: Option<i64>,
    ) -> Result<Vec<RequestChargeEvent>, CanonicalError> {
        let rows = sqlx::query_as::<_, LogRow>(
            concat!("SELECT ", request_event_columns!(), " FROM request_logs
             WHERE ($1::uuid IS NULL OR (tenant_id = $1 AND error_kind IS DISTINCT FROM 'RouteFailover')) \
               AND ($2::timestamptz IS NULL OR created_at >= $2) \
               AND ($3::timestamptz IS NULL OR created_at <= $3) \
             ORDER BY created_at DESC, id DESC \
             LIMIT $4"),
        )
        .bind(tenant_id)
        .bind(from)
        .bind(through)
        .bind(limit)
        .fetch(&self.pool);

        decode_request_events(rows).await
    }

    pub async fn run_migrations(&self) -> Result<(), CanonicalError> {
        sqlx::migrate!("../../migrations")
            .run(&self.pool)
            .await
            .map_err(|e| CanonicalError::new(ErrorKind::Internal, 500, format!("migration error: {e}")))
    }

    /// Pre-creates daily range partitions for `request_logs` from today through `days_ahead`.
    pub async fn ensure_daily_log_partitions(&self, days_ahead: i64) -> Result<(), CanonicalError> {
        let today = Utc::now().date_naive();
        for offset in 0..=days_ahead.max(1) {
            let day = today + Duration::days(offset);
            let next_day = day + Duration::days(1);
            let part_name = partition_name_for_date(day);
            let sql = format!(
                "CREATE TABLE IF NOT EXISTS {part_name} PARTITION OF request_logs \
                 FOR VALUES FROM ('{} 00:00:00+00') TO ('{} 00:00:00+00')",
                day.format("%Y-%m-%d"),
                next_day.format("%Y-%m-%d")
            );
            sqlx::query(&sql).execute(&self.pool).await.map_err(pg_err)?;
        }
        Ok(())
    }

    /// Drops daily `request_logs_YYYYMMDD` partitions strictly older than `retention_days`.
    pub async fn drop_expired_log_partitions(
        &self,
        retention_days: i64,
    ) -> Result<Vec<String>, CanonicalError> {
        let cutoff = Utc::now().date_naive() - Duration::days(retention_days.max(1));
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT c.relname::text \
             FROM pg_inherits i \
             JOIN pg_class p ON p.oid = i.inhparent \
             JOIN pg_class c ON c.oid = i.inhrelid \
             WHERE p.relname = 'request_logs'",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(pg_err)?;

        let mut dropped = Vec::new();
        for (name,) in rows {
            if is_partition_expired(&name, cutoff) {
                let drop_sql = format!("DROP TABLE IF EXISTS {name}");
                sqlx::query(&drop_sql)
                    .execute(&self.pool)
                    .await
                    .map_err(pg_err)?;
                dropped.push(name);
            }
        }
        Ok(dropped)
    }

    pub async fn get_log_retention_days(&self) -> Result<i64, CanonicalError> {
        let row: Option<(serde_json::Value,)> =
            sqlx::query_as("SELECT value FROM system_settings WHERE key = 'log_retention_days'")
                .fetch_optional(&self.pool)
                .await
                .map_err(pg_err)?;
        Ok(row
            .and_then(|(v,)| v.as_i64())
            .unwrap_or(30)
            .max(1))
    }

    pub async fn set_log_retention_days(&self, days: i64) -> Result<(), CanonicalError> {
        let clamped = days.max(1);
        sqlx::query(
            "INSERT INTO system_settings (key, value, updated_at) \
             VALUES ('log_retention_days', $1, NOW()) \
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
        )
        .bind(serde_json::json!(clamped))
        .execute(&self.pool)
        .await
        .map_err(pg_err)?;
        Ok(())
    }

    pub async fn load_pricing_catalog(&self) -> Result<PricingCatalog, CanonicalError> {
        let rows: Vec<(String, serde_json::Value, bool)> = sqlx::query_as(
            "SELECT model_id, price_config, enabled FROM model_prices",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(pg_err)?;

        let mut catalog = PricingCatalog::default();
        for (rule_key, mut price_config, enabled) in rows {
            let obj = price_config.as_object_mut();
            let id = obj
                .as_ref()
                .and_then(|o| o.get("id"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| rule_key.clone());
            let model_id = price_config
                .as_object_mut()
                .and_then(|o| o.remove("model_id"))
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or(rule_key);
            if let Some(o) = price_config.as_object_mut() {
                o.remove("id");
            }
            let name = price_config
                .as_object_mut()
                .and_then(|o| o.remove("name"))
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let model_aliases = price_config
                .as_object_mut()
                .and_then(|o| o.remove("model_aliases"))
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let group_ids = price_config
                .as_object_mut()
                .and_then(|o| o.remove("group_ids"))
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let usage_scope = price_config
                .as_object_mut()
                .and_then(|o| o.remove("usage_scope"))
                .and_then(|v| serde_json::from_value::<String>(v).ok())
                .unwrap_or_else(|| "both".to_string());
            let account_ids = price_config
                .as_object_mut()
                .and_then(|o| o.remove("account_ids"))
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let time_windows = price_config
                .as_object_mut()
                .and_then(|o| o.remove("time_windows"))
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let context_tiers = price_config
                .as_object_mut()
                .and_then(|o| o.remove("context_tiers"))
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let web_search_price_per_call_nano = price_config
                .get("web_search_price_per_call_nano")
                .and_then(serde_json::Value::as_i64);
            let priority_tier_multiplier_bps = price_config
                .get("priority_tier_multiplier_bps")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok());
            let ultrafast_tier_multiplier_bps = price_config
                .get("ultrafast_tier_multiplier_bps")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok());
            let flex_tier_multiplier_bps = price_config
                .get("flex_tier_multiplier_bps")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok());
            let original_price_display = price_config
                .as_object_mut()
                .and_then(|obj| obj.remove("original_price_display"))
                .and_then(|value| serde_json::from_value(value).ok());
            if let Ok(mode) = serde_json::from_value::<PricingMode>(price_config) {
                catalog.upsert(ModelPriceRule {
                    id,
                    model_id,
                    name,
                    enabled,
                    mode,
                    original_price_display,
                    model_aliases,
                    group_ids,
                    usage_scope,
                    account_ids,
                    time_windows,
                    context_tiers,
                    web_search_price_per_call_nano,
                    priority_tier_multiplier_bps,
                    ultrafast_tier_multiplier_bps,
                    flex_tier_multiplier_bps,
                });
            }
        }
        Ok(catalog)
    }

    pub async fn upsert_model_price(&self, rule: &ModelPriceRule) -> Result<(), CanonicalError> {
        let pricing_mode = match &rule.mode {
            PricingMode::PerToken(_) => "per_token",
            PricingMode::PerImage(_) => "per_image",
            PricingMode::Hybrid { .. } => "hybrid",
        };
        let rule_key = rule.effective_key();
        let mut price_json = serde_json::to_value(&rule.mode)
            .map_err(|e| CanonicalError::codec(format!("failed serializing price rule: {e}")))?;
        if let Some(obj) = price_json.as_object_mut() {
            obj.insert("id".into(), serde_json::Value::String(rule_key.clone()));
            if let Some(price) = rule.web_search_price_per_call_nano {
                obj.insert("web_search_price_per_call_nano".into(), price.into());
            }
            if let Some(multiplier) = rule.priority_tier_multiplier_bps {
                obj.insert("priority_tier_multiplier_bps".into(), multiplier.into());
            }
            if let Some(multiplier) = rule.ultrafast_tier_multiplier_bps {
                obj.insert("ultrafast_tier_multiplier_bps".into(), multiplier.into());
            }
            if let Some(multiplier) = rule.flex_tier_multiplier_bps {
                obj.insert("flex_tier_multiplier_bps".into(), multiplier.into());
            }
            if let Some(display) = rule.original_price_display {
                obj.insert(
                    "original_price_display".into(),
                    serde_json::to_value(display)
                        .map_err(|e| CanonicalError::codec(format!("failed serializing original price display: {e}")))?,
                );
            }
            obj.insert(
                "model_id".into(),
                serde_json::Value::String(rule.model_id.trim().to_string()),
            );
            if !rule.name.trim().is_empty() {
                obj.insert("name".into(), serde_json::Value::String(rule.name.trim().to_string()));
            }
            if !rule.model_aliases.is_empty()
                && let Ok(val) = serde_json::to_value(&rule.model_aliases)
            {
                obj.insert("model_aliases".into(), val);
            }
            if !rule.group_ids.is_empty()
                && let Ok(val) = serde_json::to_value(&rule.group_ids)
            {
                obj.insert("group_ids".into(), val);
            }
            obj.insert(
                "usage_scope".into(),
                serde_json::Value::String(rule.usage_scope.clone()),
            );
            if !rule.account_ids.is_empty()
                && let Ok(val) = serde_json::to_value(&rule.account_ids)
            {
                obj.insert("account_ids".into(), val);
            }
            if !rule.time_windows.is_empty()
                && let Ok(val) = serde_json::to_value(&rule.time_windows)
            {
                obj.insert("time_windows".into(), val);
            }
            if !rule.context_tiers.is_empty()
                && let Ok(val) = serde_json::to_value(&rule.context_tiers)
            {
                obj.insert("context_tiers".into(), val);
            }
        }

        sqlx::query(
            "INSERT INTO model_prices (model_id, pricing_mode, price_config, enabled, updated_at) \
             VALUES ($1, $2, $3, $4, NOW()) \
             ON CONFLICT (model_id) DO UPDATE SET \
                pricing_mode = EXCLUDED.pricing_mode, \
                price_config = EXCLUDED.price_config, \
                enabled = EXCLUDED.enabled, \
                updated_at = NOW()",
        )
        .bind(&rule_key)
        .bind(pricing_mode)
        .bind(price_json)
        .bind(rule.enabled)
        .execute(&self.pool)
        .await
        .map_err(pg_err)?;
        Ok(())
    }

    pub async fn delete_model_price(&self, rule_key: &str) -> Result<(), CanonicalError> {
        sqlx::query("DELETE FROM model_prices WHERE model_id = $1")
            .bind(rule_key)
            .execute(&self.pool)
            .await
            .map_err(pg_err)?;
        Ok(())
    }

    pub async fn lookup_api_key(
        &self,
        key_hash: &str,
    ) -> Result<Option<ApiKeySnapshot>, CanonicalError> {
        #[derive(FromRow)]
        struct Row {
            api_key_id: Uuid,
            api_key_name: String,
            tenant_id: Uuid,
            group_id: Uuid,
            group_slug: String,
            group_multiplier_bps: i32,
            user_multiplier_bps: i32,
            balance_nano_cny: i64,
            quota_nano_cny: Option<i64>,
            spent_nano_cny: i64,
            concurrency_limit: Option<i32>,
            rpm_limit: Option<i32>,
            key_status: String,
            tenant_status: String,
            expires_at: Option<DateTime<Utc>>,
        }

        let row: Option<Row> = sqlx::query_as(
            "SELECT k.id AS api_key_id, k.name AS api_key_name, k.tenant_id, k.group_id, g.slug AS group_slug, \
                    g.rate_multiplier_bps AS group_multiplier_bps, \
                    t.rate_multiplier_bps AS user_multiplier_bps, \
                    t.balance_nano_cny, k.quota_nano_cny, k.spent_nano_cny, \
                    k.concurrency_limit, k.rpm_limit, \
                    k.status AS key_status, t.status AS tenant_status, k.expires_at \
             FROM api_keys k \
             JOIN tenants t ON t.id = k.tenant_id \
             JOIN groups g ON g.id = k.group_id \
             WHERE k.key_hash = $1 AND (k.expires_at IS NULL OR k.expires_at > NOW())",
        )
        .bind(key_hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(pg_err)?;

        Ok(row.map(|r| ApiKeySnapshot {
            reward_key: false,
            api_key_id: r.api_key_id,
            api_key_name: r.api_key_name,
            tenant_id: r.tenant_id,
            group_id: r.group_id,
            group_slug: r.group_slug,
            group_multiplier_bps: r.group_multiplier_bps.max(0) as u32,
            user_multiplier_bps: r.user_multiplier_bps.max(0) as u32,
            balance_nano_cny: r.balance_nano_cny,
            quota_nano_cny: r.quota_nano_cny,
            spent_nano_cny: r.spent_nano_cny,
            concurrency_limit: r.concurrency_limit.map(|v| v.max(0) as u32),
            rpm_limit: r.rpm_limit.map(|v| v.max(0) as u32),
            active: r.key_status == "active" && r.tenant_status == "active",
            routing_mode: "fixed_group".to_string(),
            allowed_models: Vec::new(),
            expires_at: r.expires_at,
            allow_self_accounts: false,
            self_account_ids: Vec::new(),
        }))
    }

    pub async fn list_tenant_request_logs(
        &self,
        tenant_id: Uuid,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<RequestLogItem>, CanonicalError> {
        sqlx::query_as::<_, RequestLogItem>(
            "SELECT id, model, ingress_protocol, upstream_protocol, execution_path, status_code, \
                    cost_nano_cny, group_multiplier_bps, user_multiplier_bps, \
                    uncached_input_tokens, cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens, \
                    output_tokens, reasoning_tokens, image_count, cache_hit_rate, ttft_ms, total_duration_ms, \
                    tps, error_kind, created_at \
             FROM request_logs \
             WHERE tenant_id = $1 AND error_kind IS DISTINCT FROM 'RouteFailover' \
             ORDER BY created_at DESC \
             LIMIT $2 OFFSET $3",
        )
        .bind(tenant_id)
        .bind(limit.clamp(1, 200))
        .bind(offset.max(0))
        .fetch_all(&self.pool)
        .await
        .map_err(pg_err)
    }
}

/// PostgreSQL 19 batched ledger sink writing logs, aggregating tenant debits, and idempotent ledger rows.
pub struct PgLedgerSink {
    store: PgStore,
}

impl PgLedgerSink {
    pub fn new(store: PgStore) -> Self {
        Self { store }
    }
}

#[async_trait]
impl LedgerSink for PgLedgerSink {
    async fn flush_batch(&self, batch: Vec<RequestChargeEvent>) -> Result<(), CanonicalError> {
        if batch.is_empty() {
            return Ok(());
        }

        let mut tx = self.store.pool().begin().await.map_err(pg_err)?;
        let mut tenant_debits: HashMap<Uuid, i64> = HashMap::new();
        let mut key_spents: HashMap<Uuid, i64> = HashMap::new();

        for ev in &batch {
            let cache_hit_rate = ev.usage.cache_hit_rate();
            let tps = ev.metrics.tps(&ev.usage);
            let ttft_i32 = ev.metrics.ttft_ms.map(|v| v as i32);
            let dur_i32 = ev.metrics.total_duration_ms as i32;

            let inserted = sqlx::query(
                "INSERT INTO request_logs ( \
                    id, tenant_id, api_key_id, api_key_name, group_id, account_id, model, \
                    ingress_protocol, upstream_protocol, execution_path, status_code, \
                    cost_nano_cny, upstream_cost_nano_cny, profit_nano_cny, \
                    group_multiplier_bps, user_multiplier_bps, \
                    uncached_input_tokens, cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens, \
                    output_tokens, reasoning_tokens, image_count, cache_hit_rate, ttft_ms, total_duration_ms, \
                    tps, error_kind, request_mode, reasoning_effort, upstream_status_code, \
                    upstream_error_message, upstream_error_detail, web_search_calls, \
                    web_search_nano_cny, service_tier, is_self_account, client_ip, cost_breakdown, a6_cost_pending, \
                    failover_compensated, compensated_cost_nano_cny, created_at \
                 ) VALUES ( \
                    $1, $2, $3, $4, $5, $6, $7, \
                    $8, $9, $10, $11, \
                    $12, $13, $14, \
                    $15, $16, \
                    $17, $18, $19, $20, \
                    $21, $22, $23, $24, $25, $26, \
                    $27, $28, $29, $30, $31, \
                    $32, $33, $34, \
                    $35, $36, $37, $38, $39, \
                    (($40 OR EXISTS(SELECT 1 FROM a6_request_attempts WHERE request_id=$1))
                    AND NOT ($11=400 AND $31 IS NOT DISTINCT FROM 400
                        AND $28 IS NOT DISTINCT FROM 'content_policy'
                        AND $12::bigint=0 AND $13::bigint=0 AND $17::bigint=0 AND $18::bigint=0 AND $19::bigint=0
                        AND $20::bigint=0 AND $21::bigint=0 AND $22::bigint=0 AND $23=0 AND $34=0)), $41, $42, $43 \
                 ) ON CONFLICT DO NOTHING",
            )
            .bind(ev.request_id)
            .bind(ev.tenant_id)
            .bind(ev.api_key_id)
            .bind(&ev.api_key_name)
            .bind(ev.group_id)
            .bind(ev.account_id)
            .bind(&ev.model)
            .bind(format!("{:?}", ev.ingress_protocol))
            .bind(format!("{:?}", ev.upstream_protocol))
            .bind(format!("{:?}", ev.execution_path))
            .bind(ev.status_code as i32)
            .bind(ev.cost.total_nano_cny)
            .bind(ev.upstream_cost_nano_cny)
            .bind(ev.profit_nano_cny)
            .bind(ev.cost.group_multiplier_bps as i32)
            .bind(ev.cost.user_multiplier_bps as i32)
            .bind(ev.usage.uncached_input_tokens as i64)
            .bind(ev.usage.cache_read_tokens as i64)
            .bind(ev.usage.cache_write_5m_tokens as i64)
            .bind(ev.usage.cache_write_1h_tokens as i64)
            .bind(ev.usage.output_tokens as i64)
            .bind(ev.usage.reasoning_tokens as i64)
            .bind(ev.usage.image_count as i32)
            .bind(cache_hit_rate)
            .bind(ttft_i32)
            .bind(dur_i32)
            .bind(tps)
            .bind(&ev.error_kind)
            .bind(&ev.request_mode)
            .bind(&ev.reasoning_effort)
            .bind(ev.upstream_status_code.map(|s| s as i32))
            .bind(&ev.upstream_error_message)
            .bind(&ev.upstream_error_detail)
            .bind(ev.usage.web_search_calls as i32)
            .bind(ev.cost.web_search_nano_cny)
            .bind(&ev.usage.service_tier)
            .bind(ev.is_self_account)
            .bind(&ev.client_ip)
            .bind(sqlx::types::Json(&ev.cost))
            .bind(ev.a6_cost_pending)
            .bind(ev.failover_compensated)
            .bind(ev.compensated_cost_nano_cny)
            // The partitioned primary key includes created_at. Keep it stable across retries.
            .bind(ev.request_timestamp().unwrap_or(DateTime::<Utc>::UNIX_EPOCH))
            .execute(&mut *tx)
            .await
            .map_err(pg_err)?
            .rows_affected() != 0;

            if inserted && !ev.is_self_account && ev.cost.total_nano_cny > 0 {
                *tenant_debits.entry(ev.tenant_id).or_insert(0) += ev.cost.total_nano_cny;
                *key_spents.entry(ev.api_key_id).or_insert(0) += ev.cost.total_nano_cny;
            }
        }

        for (tenant_id, debit) in tenant_debits {
            if let Some((new_balance,)) = sqlx::query_as::<_, (i64,)>(
                "UPDATE tenants \
                 SET balance_nano_cny = balance_nano_cny - $1, updated_at = NOW() \
                 WHERE id = $2 \
                 RETURNING balance_nano_cny",
            )
            .bind(debit)
            .bind(tenant_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(pg_err)?
            {
                let batch_ref = format!("batch:{}", Uuid::now_v7());
                sqlx::query(
                    "INSERT INTO balance_ledger (tenant_id, delta_nano_cny, balance_after_nano_cny, reason, ref_id) \
                     VALUES ($1, $2, $3, 'api_usage_batch', $4) \
                     ON CONFLICT (ref_id) DO NOTHING",
                )
                .bind(tenant_id)
                .bind(-debit)
                .bind(new_balance)
                .bind(batch_ref)
                .execute(&mut *tx)
                .await
                .map_err(pg_err)?;
            }
        }

        for (key_id, spent) in key_spents {
            let _ = sqlx::query(
                "UPDATE api_keys SET spent_nano_cny = spent_nano_cny + $1 WHERE id = $2",
            )
            .bind(spent)
            .bind(key_id)
            .execute(&mut *tx)
            .await
            .map_err(pg_err)?;
        }

        tx.commit().await.map_err(pg_err)?;
        Ok(())
    }
}

pub fn partition_name_for_date(date: NaiveDate) -> String {
    format!("request_logs_{}", date.format("%Y%m%d"))
}

pub fn is_partition_expired(table_name: &str, cutoff_date: NaiveDate) -> bool {
    let Some(suffix) = table_name.strip_prefix("request_logs_") else {
        return false;
    };
    if suffix.len() != 8 || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let Ok(part_date) = NaiveDate::parse_from_str(suffix, "%Y%m%d") else {
        return false;
    };
    part_date < cutoff_date
}

pub(crate) fn pg_err(e: sqlx::Error) -> CanonicalError {
    CanonicalError::new(ErrorKind::Internal, 500, format!("PostgreSQL error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_partition_expiry_checks_date_prefix_safely() {
        let cutoff = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        assert!(is_partition_expired("request_logs_20261130", cutoff));
        assert!(!is_partition_expired("request_logs_20261201", cutoff));
        assert!(!is_partition_expired("request_logs_default", cutoff));
        assert_eq!(
            partition_name_for_date(cutoff),
            "request_logs_20261201".to_string()
        );
    }
}
