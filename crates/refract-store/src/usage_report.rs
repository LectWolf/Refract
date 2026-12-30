use std::collections::HashMap;

use chrono::{DateTime, Utc};
use futures_util::TryStreamExt;
use refract_ir::{CanonicalError, Protocol};
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::{
    CostBreakdown, NANO_PER_CNY, RequestChargeEvent,
    pg::{PgStore, decode_request_events, pg_err, request_event_columns},
};

const SUCCESS: &str = "(status_code < 400 AND error_kind IS NULL)";
const USAGE_DETAILS: &str = "((status_code < 400 AND error_kind IS NULL) OR status_code = 499)";
const USAGE_ERRORS: &str = "(status_code <> 499 AND (status_code >= 400 OR error_kind IS NOT NULL))";
const FAILOVER: &str = "(error_kind IS NOT DISTINCT FROM 'RouteFailover')";
const IMAGE_BILLING: &str =
    "(image_count > 0 OR coalesce((cost_breakdown->>'image_nano_cny')::bigint, 0) > 0)";
pub(crate) const EVENT_TIME: &str = "coalesce(CASE WHEN uuid_extract_version(id) = 7 THEN uuid_extract_timestamp(id) END, created_at)";

const MIN_MODEL_TOKEN_SAMPLES: u64 = 100;

#[derive(Clone, serde::Serialize)]
pub struct ModelTokenEstimate {
    pub million_tokens_per_yuan: f64,
    pub requests: u64,
}

pub type GroupModelTokenEstimates = HashMap<Uuid, HashMap<String, ModelTokenEstimate>>;

#[derive(Default)]
struct ModelTokenSample {
    requests: u64,
    tokens: u64,
    cost_nano: f64,
}

#[derive(Default)]
pub struct ModelTokenSamples(HashMap<Uuid, HashMap<String, ModelTokenSample>>);

impl ModelTokenSamples {
    pub fn record_event(&mut self, event: &RequestChargeEvent, min_hit_rate: f64) {
        if !(200..300).contains(&event.status_code)
            || event.error_kind.is_some()
            || event.is_self_account
            || event.usage.cache_hit_rate() < min_hit_rate
        {
            return;
        }
        let tokens = event.usage.total_input_tokens().saturating_add(event.usage.billable_output_tokens());
        let has_images = event.usage.image_count > 0
            || matches!(event.ingress_protocol, Protocol::OpenAiImage | Protocol::GeminiImage);
        let has_search = event.usage.web_search_calls > 0 || event.cost.web_search_calls > 0;
        if let Some(charge) = event.cost.settled_token_nano(has_images, has_search) {
            self.add(event.group_id, &event.model, 1, tokens, charge);
        }
    }

    fn add(&mut self, group_id: Uuid, model: &str, requests: u64, tokens: u64, charge: f64) {
        if tokens == 0 || !charge.is_finite() || charge <= 0.0 {
            return;
        }
        let sample = self.0.entry(group_id).or_default().entry(model.to_owned()).or_default();
        sample.requests += requests;
        sample.tokens = sample.tokens.saturating_add(tokens);
        sample.cost_nano += charge;
    }

    pub fn into_estimates(self) -> GroupModelTokenEstimates {
        self.0.into_iter().filter_map(|(group_id, samples)| {
            let estimates: HashMap<_, _> = samples.into_iter().filter_map(|(model, sample)| {
                (sample.requests >= MIN_MODEL_TOKEN_SAMPLES).then_some((
                    model,
                    ModelTokenEstimate {
                        million_tokens_per_yuan: sample.tokens as f64 / sample.cost_nano
                            * (NANO_PER_CNY as f64 / 1_000_000.0),
                        requests: sample.requests,
                    },
                ))
            }).collect();
            (!estimates.is_empty()).then_some((group_id, estimates))
        }).collect()
    }
}

#[derive(FromRow)]
struct ModelTokenRow {
    group_id: Uuid,
    model: String,
    requests: i64,
    tokens: i64,
    cost_nano_cny: f64,
    has_images: bool,
    has_search: bool,
    cost_breakdown: Option<sqlx::types::Json<serde_json::Value>>,
}

impl PgStore {
    pub async fn model_token_samples(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        group_ids: &[Uuid],
        min_hit_rate: f64,
        excluded_users: &[Uuid],
    ) -> Result<ModelTokenSamples, CanonicalError> {
        let query = format!(
            "WITH eligible AS (
                 SELECT group_id, model, cost_nano_cny, cost_breakdown,
                        uncached_input_tokens + cache_read_tokens + cache_write_5m_tokens + cache_write_1h_tokens
                        + output_tokens + CASE WHEN upstream_protocol IN ('GeminiGenAi', 'GeminiImage')
                                               THEN reasoning_tokens ELSE 0 END AS tokens,
                        (image_count > 0 OR ingress_protocol IN ('OpenAiImage', 'GeminiImage') OR
                         COALESCE((cost_breakdown->'image_nano_cny') > '0'::jsonb, false)) AS has_images,
                        (web_search_calls > 0 OR web_search_nano_cny > 0
                         OR coalesce(cost_breakdown->>'web_fetch_calls', '0') <> '0') AS has_search
                 FROM request_logs
                 WHERE created_at BETWEEN $1 AND $2 AND {EVENT_TIME} BETWEEN $1 AND $2
                   AND group_id = ANY($3) AND NOT is_self_account
                   AND status_code >= 200 AND status_code < 300 AND error_kind IS NULL
                   AND cost_nano_cny > 0 AND cache_hit_rate >= $4 AND tenant_id <> ALL($5)
             )
             SELECT group_id, model, count(*) AS requests, sum(tokens)::bigint AS tokens,
                    sum(cost_nano_cny)::float8 AS cost_nano_cny,
                    false AS has_images, false AS has_search, NULL::jsonb AS cost_breakdown
             FROM eligible WHERE tokens > 0 AND NOT (has_images OR has_search)
             GROUP BY group_id, model
             UNION ALL
             SELECT group_id, model, 1::bigint, tokens, cost_nano_cny::float8, has_images, has_search, cost_breakdown
             FROM eligible WHERE tokens > 0 AND (has_images OR has_search) AND cost_breakdown IS NOT NULL"
        );
        let mut rows = sqlx::query_as::<_, ModelTokenRow>(&query)
            .bind(start).bind(end).bind(group_ids).bind(min_hit_rate).bind(excluded_users).fetch(self.pool());
        let mut samples = ModelTokenSamples::default();
        while let Some(row) = rows.try_next().await.map_err(pg_err)? {
            let charge = if row.has_images || row.has_search {
                row.cost_breakdown
                    .and_then(|value| serde_json::from_value::<CostBreakdown>(value.0).ok())
                    .and_then(|cost| cost.settled_token_nano(row.has_images, row.has_search))
            } else {
                Some(row.cost_nano_cny)
            };
            if let Some(charge) = charge {
                samples.add(row.group_id, &row.model, row.requests as u64, row.tokens as u64, charge);
            }
        }
        Ok(samples)
    }
}

pub struct UsageLogFilter<'a> {
    pub tenant: Option<Uuid>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub users: Option<&'a [Uuid]>,
    pub match_tenant_id: Option<&'a str>,
    pub accounts: Option<&'a [Uuid]>,
    pub groups: Option<&'a [Uuid]>,
    pub self_account: bool,
    pub reward_filter: Option<bool>,
    pub reward_keys: &'a [Uuid],
    pub key_name: Option<&'a str>,
    pub model: Option<&'a str>,
    pub success: Option<bool>,
    pub image_request: Option<bool>,
    pub protocol: Option<&'a str>,
    pub image_billing: Option<bool>,
    pub execution_path: Option<&'a str>,
}

impl UsageLogFilter<'_> {
    fn push_range(&self, query: &mut QueryBuilder<'_, Postgres>) {
        query
            .push(" FROM request_logs WHERE created_at >= ")
            .push_bind(self.start);
        query.push(" AND created_at <= ").push_bind(self.end);
        query
            .push(" AND ")
            .push(EVENT_TIME)
            .push(" >= ")
            .push_bind(self.start);
        query
            .push(" AND ")
            .push(EVENT_TIME)
            .push(" <= ")
            .push_bind(self.end);
        if let Some(tenant) = self.tenant {
            query.push(" AND tenant_id = ").push_bind(tenant);
        }
        query.push(" AND NOT ").push(FAILOVER).push(
            " AND (status_code <> 499 OR uncached_input_tokens > 0 OR cache_read_tokens > 0
                OR cache_write_5m_tokens > 0 OR cache_write_1h_tokens > 0 OR output_tokens > 0
                OR reasoning_tokens > 0 OR image_count > 0 OR web_search_calls > 0
                OR cost_nano_cny <> 0 OR upstream_cost_nano_cny <> 0 OR a6_cost_pending)",
        );
    }

    fn push_reward_expression(&self, query: &mut QueryBuilder<'_, Postgres>) {
        query.push("(coalesce((cost_breakdown->>'reward_tokens')::bigint, 0) > 0 OR (group_multiplier_bps = 0 AND api_key_id = ANY(")
            .push_bind(self.reward_keys.to_vec()).push(")))");
    }

    fn push_group_filter(&self, query: &mut QueryBuilder<'_, Postgres>) {
        if let Some(reward) = self.reward_filter {
            query.push(if reward { " AND " } else { " AND NOT " });
            self.push_reward_expression(query);
        }
        if let Some(groups) = self.groups {
            query
                .push(" AND ((NOT is_self_account AND group_id = ANY(")
                .push_bind(groups.to_vec())
                .push("))");
            if self.self_account {
                query.push(" OR is_self_account");
            }
            query.push(")");
        } else if self.self_account {
            query.push(" AND is_self_account");
        }
    }

    fn push_filters(&self, query: &mut QueryBuilder<'_, Postgres>) {
        if let Some(users) = self.users {
            query
                .push(" AND (tenant_id = ANY(")
                .push_bind(users.to_vec())
                .push(")");
            if let Some(text) = self.match_tenant_id {
                query
                    .push(" OR strpos(tenant_id::text, ")
                    .push_bind(text.to_owned())
                    .push(") > 0");
            }
            query.push(")");
        }
        if let Some(accounts) = self.accounts {
            query
                .push(" AND account_id = ANY(")
                .push_bind(accounts.to_vec())
                .push(")");
        }
        self.push_group_filter(query);
        if let Some(text) = self.key_name {
            query
                .push(" AND strpos(lower(api_key_name), ")
                .push_bind(text.to_owned())
                .push(") > 0");
        }
        if let Some(model) = self.model {
            query.push(" AND model = ").push_bind(model.to_owned());
        }
        if let Some(success) = self.success {
            query.push(" AND ").push(if success { USAGE_DETAILS } else { USAGE_ERRORS });
        }
        if let Some(image) = self.image_request {
            query.push(" AND (image_count > 0 OR ingress_protocol IN ('OpenAiImage', 'GeminiImage')) = ")
                .push_bind(image);
        }
        if let Some(protocol) = self.protocol {
            query
                .push(" AND ingress_protocol = ")
                .push_bind(protocol.to_owned());
        }
        if let Some(image) = self.image_billing {
            query
                .push(" AND ")
                .push(IMAGE_BILLING)
                .push(" = ")
                .push_bind(image);
        }
        if let Some(path) = self.execution_path {
            query
                .push(" AND execution_path = ")
                .push_bind(path.to_owned());
        }
    }
}

#[derive(FromRow)]
pub struct UsageFilterOption {
    pub model: Option<String>,
    pub group_id: Option<Uuid>,
    pub is_self_account: Option<bool>,
    pub is_reward: Option<bool>,
}

pub struct UsageBucketBounds {
    pub trend_interval_ms: i64,
    pub trend_origin_ms: i64,
    pub heatmap_interval_ms: i64,
    pub heatmap_origin_ms: i64,
    pub heatmap_last_index: i64,
}

#[derive(FromRow)]
pub struct UsageRollup {
    pub dimension: String,
    pub model: Option<String>,
    pub group_id: Option<Uuid>,
    pub is_self_account: Option<bool>,
    pub is_reward: Option<bool>,
    pub protocol: Option<String>,
    pub tenant_id: Option<Uuid>,
    pub trend_bucket: Option<i64>,
    pub heatmap_bucket: Option<i64>,
    pub matching: i64,
    pub successes: i64,
    pub errors: i64,
    pub failovers: i64,
    pub input_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub output_tokens: i64,
    pub actual_cost: i64,
    pub standard_cost: i64,
    pub duration_sum: i64,
    pub first_token_sum: i64,
    pub first_token_count: i64,
    pub hit_sum: f64,
}

impl PgStore {
    pub async fn usage_page(
        &self,
        filter: &UsageLogFilter<'_>,
        success: bool,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<RequestChargeEvent>, CanonicalError> {
        let mut query = usage_page_query(filter, success, limit, offset);
        let rows = query.build_query_as().fetch(self.pool());
        decode_request_events(rows).await
    }

    pub async fn usage_filter_options(
        &self,
        filter: &UsageLogFilter<'_>,
    ) -> Result<Vec<UsageFilterOption>, CanonicalError> {
        usage_options_query(filter)
            .build_query_as()
            .fetch_all(self.pool())
            .await
            .map_err(pg_err)
    }

    pub async fn usage_rollups(
        &self,
        filter: &UsageLogFilter<'_>,
        bounds: UsageBucketBounds,
    ) -> Result<Vec<UsageRollup>, CanonicalError> {
        usage_rollup_query(filter, bounds)
            .build_query_as()
            .fetch_all(self.pool())
            .await
            .map_err(pg_err)
    }
}

fn usage_page_query(
    filter: &UsageLogFilter<'_>,
    success: bool,
    limit: i64,
    offset: i64,
) -> QueryBuilder<'static, Postgres> {
    let mut query = QueryBuilder::new(concat!("SELECT ", request_event_columns!()));
    filter.push_range(&mut query);
    filter.push_filters(&mut query);
    // Filter first and use the log's indexed insertion timestamp for stable ordering.
    query.push(" AND ").push(if success { USAGE_DETAILS } else { USAGE_ERRORS });
    query
        .push(" ORDER BY created_at DESC, id DESC LIMIT ")
        .push_bind(limit);
    query.push(" OFFSET ").push_bind(offset);
    query
}

fn usage_options_query(filter: &UsageLogFilter<'_>) -> QueryBuilder<'static, Postgres> {
    let mut query = QueryBuilder::new(
        "SELECT model, group_id, is_self_account, is_reward FROM (
            SELECT CASE WHEN ",
    );
    query.push(SUCCESS);
    filter.push_group_filter(&mut query);
    query.push(" AND btrim(model) <> '' THEN model END AS model, CASE WHEN is_self_account OR ");
    filter.push_reward_expression(&mut query);
    query.push(" THEN NULL ELSE group_id END AS group_id, is_self_account, ");
    filter.push_reward_expression(&mut query);
    query.push(" AS is_reward");
    filter.push_range(&mut query);
    query.push(
        ") AS candidates GROUP BY GROUPING SETS ((model), (group_id, is_self_account, is_reward))
           HAVING model IS NOT NULL OR GROUPING(model) = 1",
    );
    query
}

fn usage_rollup_query(
    filter: &UsageLogFilter<'_>,
    bounds: UsageBucketBounds,
) -> QueryBuilder<'static, Postgres> {
    let mut query = QueryBuilder::new("WITH filtered AS (SELECT model, CASE WHEN is_self_account OR ");
    filter.push_reward_expression(&mut query);
    query.push(" THEN NULL ELSE group_id END AS group_id, ");
    filter.push_reward_expression(&mut query);
    query.push(" AS is_reward,
                is_self_account, ingress_protocol AS protocol, tenant_id, status_code = 499 AS client_cancelled,
                greatest(uncached_input_tokens, 0) AS input_tokens,
                greatest(cache_read_tokens, 0) AS cache_read_tokens,
                greatest(cache_write_5m_tokens, 0) + greatest(cache_write_1h_tokens, 0) AS cache_write_tokens,
                greatest(cache_write_5m_tokens + cache_write_1h_tokens, 0) AS cache_write_for_hit,
                greatest(output_tokens, 0) AS output_tokens,
                coalesce((cost_breakdown->>'total_nano_cny')::bigint, cost_nano_cny) AS actual_cost,
                coalesce((cost_breakdown->>'base_nano_cny')::bigint, 0) AS standard_cost,
                greatest(total_duration_ms, 0) AS duration,
                CASE WHEN ttft_ms IS NOT NULL THEN greatest(ttft_ms, 0) END AS first_token, ");
    query
        .push(SUCCESS)
        .push(" AS ok, ")
        .push(FAILOVER)
        .push(" AS failover, ")
        .push("floor(extract(epoch FROM ")
        .push(EVENT_TIME)
        .push(") * 1000)::bigint AS event_ms");
    filter.push_range(&mut query);
    filter.push_filters(&mut query);
    query
        .push("), buckets AS (SELECT *, ")
        .push_bind(bounds.trend_origin_ms)
        .push("::bigint + (event_ms - ")
        .push_bind(bounds.trend_origin_ms)
        .push("::bigint) / ")
        .push_bind(bounds.trend_interval_ms)
        .push("::bigint * ")
        .push_bind(bounds.trend_interval_ms)
        .push("::bigint AS trend_bucket, ")
        .push("least(")
        .push_bind(bounds.heatmap_last_index)
        .push("::bigint, (event_ms - ")
        .push_bind(bounds.heatmap_origin_ms)
        .push("::bigint) / ")
        .push_bind(bounds.heatmap_interval_ms)
        .push(
            "::bigint) AS heatmap_bucket FROM filtered)
            SELECT CASE
                WHEN grouping(model) = 0 THEN 'model'
                WHEN grouping(group_id) = 0 THEN 'group'
                WHEN grouping(protocol) = 0 THEN 'protocol' ",
        );
    if filter.tenant.is_none() {
        query.push("WHEN grouping(tenant_id) = 0 THEN 'tenant' ");
    }
    query
        .push(
            "
                WHEN grouping(trend_bucket) = 0 THEN 'trend'
                WHEN grouping(heatmap_bucket) = 0 THEN 'heatmap'
                ELSE 'total' END AS dimension,
                model, group_id, is_self_account, is_reward, protocol, ",
        )
        .push(if filter.tenant.is_none() {
            "tenant_id"
        } else {
            "NULL::uuid"
        })
        .push(
            " AS tenant_id, trend_bucket, heatmap_bucket,
                count(*) AS matching,
                count(*) FILTER (WHERE ok) AS successes,
                count(*) FILTER (WHERE NOT ok AND NOT client_cancelled AND NOT failover) AS errors,
                count(*) FILTER (WHERE failover) AS failovers, ",
        );
    for column in [
        "input_tokens",
        "cache_read_tokens",
        "cache_write_tokens",
        "output_tokens",
        "actual_cost",
        "standard_cost",
    ] {
        if matches!(column, "actual_cost" | "standard_cost") {
            query.push("coalesce(sum(").push(column)
                .push(") FILTER (WHERE NOT failover), 0)::bigint AS ").push(column).push(", ");
            continue;
        }
        query.push("coalesce(CASE WHEN grouping(trend_bucket) = 0 OR grouping(heatmap_bucket) = 0");
        if filter.tenant.is_none() {
            query.push(" OR grouping(tenant_id) = 0");
        }
        query
            .push(" THEN sum(")
            .push(column)
            .push(") FILTER (WHERE NOT failover) ELSE sum(")
            .push(column)
            .push(") FILTER (WHERE ok OR client_cancelled) END, 0)::bigint AS ")
            .push(column)
            .push(", ");
    }
    query.push(
        "
                coalesce(sum(duration) FILTER (WHERE ok), 0)::bigint AS duration_sum,
                coalesce(sum(first_token) FILTER (WHERE ok), 0)::bigint AS first_token_sum,
                count(first_token) FILTER (WHERE ok) AS first_token_count,
                coalesce(sum(coalesce(cache_read_tokens::float8 /
                    nullif(input_tokens + cache_read_tokens + cache_write_for_hit, 0), 0))
                    FILTER (WHERE ok), 0) AS hit_sum
              FROM buckets
              GROUP BY GROUPING SETS ((), (model), (group_id, is_self_account, is_reward), (protocol),
                (trend_bucket), (heatmap_bucket)",
    );
    if filter.tenant.is_none() {
        query.push(", (tenant_id)");
    }
    query.push(")");
    query
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Connection;

    #[test]
    fn model_estimates_require_one_hundred_paid_requests_above_the_cache_threshold() {
        let mut event = RequestChargeEvent {
            request_id: Uuid::now_v7(),
            tenant_id: Uuid::nil(),
            api_key_id: Uuid::nil(),
            api_key_name: String::new(),
            group_id: Uuid::nil(),
            account_id: None,
            model: "model-main".into(),
            ingress_protocol: Protocol::OpenAiChat,
            upstream_protocol: Protocol::OpenAiChat,
            execution_path: refract_ir::ExecutionPath::FastPath,
            status_code: 200,
            usage: refract_ir::NormalizedUsage { uncached_input_tokens: 500_000, cache_read_tokens: 500_000, ..Default::default() },
            metrics: Default::default(),
            cost: CostBreakdown { total_nano_cny: 500_000_000, ..Default::default() },
            upstream_cost_nano_cny: 0,
            a6_cost_pending: false,
            failover_compensated: false,
            compensated_cost_nano_cny: 0,
            profit_nano_cny: 0,
            error_kind: None,
            request_mode: None,
            reasoning_effort: None,
            upstream_status_code: None,
            upstream_error_message: None,
            upstream_error_detail: None,
            is_self_account: false,
            client_ip: None,
        };
        let mut samples = ModelTokenSamples::default();
        for _ in 0..100 {
            samples.record_event(&event, 0.5);
        }
        samples.record_event(&event, 0.51);
        event.model = "model-alias".into();
        for _ in 0..99 {
            samples.record_event(&event, 0.5);
        }
        samples.record_event(&event, 0.51);
        event.cost.total_nano_cny = 0;
        samples.record_event(&event, 0.5);

        let second_group = Uuid::from_u128(1);
        event.group_id = second_group;
        event.model = "model-main".into();
        event.cost.total_nano_cny = 1_000_000_000;
        for _ in 0..100 {
            samples.record_event(&event, 0.5);
        }
        let sparse_group = Uuid::from_u128(2);
        event.group_id = sparse_group;
        for _ in 0..99 {
            samples.record_event(&event, 0.5);
        }

        let estimates = samples.into_estimates();
        let first_group = &estimates[&Uuid::nil()];
        assert!(!first_group.contains_key("model-alias"));
        assert_eq!(first_group["model-main"].requests, 100);
        assert_eq!(first_group["model-main"].million_tokens_per_yuan, 2.0);
        assert_eq!(estimates[&second_group]["model-main"].requests, 100);
        assert_eq!(estimates[&second_group]["model-main"].million_tokens_per_yuan, 1.0);
        assert!(!estimates.contains_key(&sparse_group));
    }

    #[tokio::test]
    #[ignore = "requires a PostgreSQL 19 database via REFRACT_TEST_DATABASE_URL"]
    async fn usage_rollups_keep_billing_errors_and_retries_in_their_respective_totals() {
        let url = std::env::var("REFRACT_TEST_DATABASE_URL").unwrap();
        let mut conn = sqlx::PgConnection::connect(&url).await.unwrap();
        sqlx::raw_sql(
            "CREATE TEMP TABLE request_logs (
                id uuid NOT NULL, created_at timestamptz NOT NULL DEFAULT now(), tenant_id uuid NOT NULL,
                group_id uuid NOT NULL DEFAULT gen_random_uuid(), model text NOT NULL DEFAULT 'fixture',
                ingress_protocol text NOT NULL DEFAULT 'OpenAiChat', is_self_account boolean NOT NULL DEFAULT false,
                status_code int NOT NULL, error_kind text, uncached_input_tokens bigint NOT NULL DEFAULT 4,
                cache_read_tokens bigint NOT NULL DEFAULT 6, cache_write_5m_tokens bigint NOT NULL DEFAULT 0,
                cache_write_1h_tokens bigint NOT NULL DEFAULT 0, output_tokens bigint NOT NULL DEFAULT 2,
                cost_nano_cny bigint NOT NULL DEFAULT 5, cost_breakdown jsonb,
                total_duration_ms int NOT NULL DEFAULT 40, ttft_ms int
            );
            INSERT INTO request_logs (id, tenant_id, status_code, error_kind, cost_breakdown, ttft_ms, is_self_account)
            VALUES
                (uuidv7(), '00000000-0000-0000-0000-000000000001', 200, NULL, '{\"total_nano_cny\":7,\"base_nano_cny\":14}', 20, true),
                (uuidv7(), '00000000-0000-0000-0000-000000000001', 200, NULL, NULL, NULL, true),
                (uuidv7(), '00000000-0000-0000-0000-000000000001', 400, 'BadRequest', '{\"total_nano_cny\":0}', NULL, false),
                (uuidv7(), '00000000-0000-0000-0000-000000000001', 502, 'RouteFailover', '{\"total_nano_cny\":0}', NULL, false),
                (uuidv7(), '00000000-0000-0000-0000-000000000002', 200, NULL, NULL, NULL, false);",
        )
        .execute(&mut conn)
        .await
        .unwrap();
        let end = Utc::now();
        let start = end - chrono::Duration::hours(1);
        let mut filter = UsageLogFilter {
            tenant: None,
            start,
            end,
            users: None,
            match_tenant_id: None,
            accounts: None,
            groups: None,
            self_account: false,
            reward_filter: None,
            reward_keys: &[],
            key_name: None,
            model: None,
            success: None,
            image_request: None,
            protocol: None,
            image_billing: None,
            execution_path: None,
        };
        let fetch = |filter: &UsageLogFilter<'_>| {
            usage_rollup_query(
                filter,
                UsageBucketBounds {
                    trend_interval_ms: 3_600_000,
                    trend_origin_ms: start.timestamp_millis(),
                    heatmap_interval_ms: 60_000,
                    heatmap_origin_ms: start.timestamp_millis(),
                    heatmap_last_index: 59,
                },
            )
        };
        let all: Vec<UsageRollup> = fetch(&filter)
            .build_query_as()
            .fetch_all(&mut conn)
            .await
            .unwrap();
        let total = all.iter().find(|row| row.dimension == "total").unwrap();
        assert_eq!((total.successes, total.errors, total.failovers), (3, 1, 0));
        assert_eq!(
            (total.actual_cost, total.standard_cost, total.input_tokens),
            (17, 14, 12)
        );
        assert_eq!((total.first_token_sum, total.first_token_count), (20, 1));
        assert!((total.hit_sum - 1.8).abs() < 1e-9);
        let self_group = all
            .iter()
            .find(|row| row.dimension == "group" && row.is_self_account == Some(true))
            .unwrap();
        assert_eq!(self_group.successes, 2);
        assert_eq!(
            all.iter().filter(|row| row.dimension == "tenant").count(),
            2
        );

        sqlx::raw_sql(
            "UPDATE request_logs SET model = CASE
                WHEN status_code >= 400 THEN 'wrong-model'
                WHEN is_self_account THEN 'personal-model'
                ELSE 'platform-model' END;",
        ).execute(&mut conn).await.unwrap();
        filter.self_account = true;
        let options: Vec<UsageFilterOption> = usage_options_query(&filter)
            .build_query_as().fetch_all(&mut conn).await.unwrap();
        let models: Vec<_> = options.iter().filter_map(|item| item.model.as_deref()).collect();
        assert_eq!(models, ["personal-model"]);
        assert!(options.iter().any(|item| item.group_id.is_some() && item.is_self_account == Some(false)));
        filter.self_account = false;

        filter.tenant = Some(Uuid::from_u128(1));
        let own: Vec<UsageRollup> = fetch(&filter)
            .build_query_as()
            .fetch_all(&mut conn)
            .await
            .unwrap();
        let total = own.iter().find(|row| row.dimension == "total").unwrap();
        assert_eq!(
            (
                total.matching,
                total.successes,
                total.errors,
                total.failovers
            ),
            (3, 2, 1, 0)
        );
        assert_eq!((total.actual_cost, total.standard_cost), (12, 14));
        assert!(own.iter().all(|row| row.dimension != "tenant"));
    }
}
