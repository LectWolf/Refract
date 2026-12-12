use chrono::{DateTime, Utc};
use refract_ir::CanonicalError;
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::{
    RequestChargeEvent,
    pg::{PgStore, decode_request_events, pg_err, request_event_columns},
};

const SUCCESS: &str = "(status_code < 400 AND error_kind IS NULL)";
const FAILOVER: &str = "(error_kind IS NOT DISTINCT FROM 'RouteFailover')";
const IMAGE_BILLING: &str =
    "(image_count > 0 OR coalesce((cost_breakdown->>'image_nano_cny')::bigint, 0) > 0)";
const EVENT_TIME: &str = "coalesce(CASE WHEN uuid_extract_version(id) = 7 THEN uuid_extract_timestamp(id) END, created_at)";

pub struct UsageLogFilter<'a> {
    pub tenant: Option<Uuid>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub users: Option<&'a [Uuid]>,
    pub match_tenant_id: Option<&'a str>,
    pub accounts: Option<&'a [Uuid]>,
    pub groups: Option<&'a [Uuid]>,
    pub self_account: bool,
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
            query.push(" AND NOT ").push(FAILOVER);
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
            query
                .push(" AND ")
                .push(SUCCESS)
                .push(" = ")
                .push_bind(success);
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
    query
        .push(" AND ")
        .push(SUCCESS)
        .push(" = ")
        .push_bind(success);
    query
        .push(" ORDER BY created_at DESC, id DESC LIMIT ")
        .push_bind(limit);
    query.push(" OFFSET ").push_bind(offset);
    query
}

fn usage_options_query(filter: &UsageLogFilter<'_>) -> QueryBuilder<'static, Postgres> {
    let mut query = QueryBuilder::new(
        "SELECT model, CASE WHEN is_self_account THEN NULL ELSE group_id END AS group_id,
            is_self_account",
    );
    filter.push_range(&mut query);
    query.push(
        " GROUP BY GROUPING SETS ((model),
        (CASE WHEN is_self_account THEN NULL ELSE group_id END, is_self_account))",
    );
    query
}

fn usage_rollup_query(
    filter: &UsageLogFilter<'_>,
    bounds: UsageBucketBounds,
) -> QueryBuilder<'static, Postgres> {
    let mut query = QueryBuilder::new(
            "WITH filtered AS (SELECT model,
                CASE WHEN is_self_account THEN NULL ELSE group_id END AS group_id,
                is_self_account, ingress_protocol AS protocol, tenant_id,
                greatest(uncached_input_tokens, 0) AS input_tokens,
                greatest(cache_read_tokens, 0) AS cache_read_tokens,
                greatest(cache_write_5m_tokens, 0) + greatest(cache_write_1h_tokens, 0) AS cache_write_tokens,
                greatest(cache_write_5m_tokens + cache_write_1h_tokens, 0) AS cache_write_for_hit,
                greatest(output_tokens, 0) AS output_tokens,
                coalesce((cost_breakdown->>'total_nano_cny')::bigint, cost_nano_cny) AS actual_cost,
                coalesce((cost_breakdown->>'base_nano_cny')::bigint, 0) AS standard_cost,
                greatest(total_duration_ms, 0) AS duration,
                CASE WHEN ttft_ms IS NOT NULL THEN greatest(ttft_ms, 0) END AS first_token, ",
        );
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
                model, group_id, is_self_account, protocol, ",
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
                count(*) FILTER (WHERE NOT ok AND NOT failover) AS errors,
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
        query.push("coalesce(CASE WHEN grouping(trend_bucket) = 0 OR grouping(heatmap_bucket) = 0");
        if filter.tenant.is_none() {
            query.push(" OR grouping(tenant_id) = 0");
        }
        query
            .push(" THEN sum(")
            .push(column)
            .push(") FILTER (WHERE NOT failover) ELSE sum(")
            .push(column)
            .push(") FILTER (WHERE ok) END, 0)::bigint AS ")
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
              GROUP BY GROUPING SETS ((), (model), (group_id, is_self_account), (protocol),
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

    #[tokio::test]
    #[ignore = "requires a PostgreSQL 18 database via REFRACT_TEST_DATABASE_URL"]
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
        assert_eq!((total.successes, total.errors, total.failovers), (3, 1, 1));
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
