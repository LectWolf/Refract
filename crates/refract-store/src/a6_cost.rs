use chrono::{DateTime, Utc};
use refract_ir::CanonicalError;
use uuid::Uuid;

use super::{PgStore, pg_err};

#[derive(sqlx::FromRow)]
pub struct PendingA6Wallet {
    pub a6_user_id: String,
    pub oldest_attempt: DateTime<Utc>,
    pub latest_attempt: DateTime<Utc>,
    pub cursor: Option<String>,
}

pub struct A6CostEntry {
    pub log_id: i64,
    pub request_id: String,
    pub quota: i64,
}

impl PgStore {
    pub async fn record_a6_attempt(
        &self,
        user: &str,
        upstream_id: &str,
        request_id: Uuid,
        channel_id: &str,
    ) -> Result<(), CanonicalError> {
        sqlx::query("INSERT INTO a6_request_attempts (a6_user_id, upstream_request_id, request_id, channel_id)
            VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING")
            .bind(user).bind(upstream_id).bind(request_id).bind(channel_id)
            .execute(self.pool()).await.map_err(pg_err)?;
        Ok(())
    }

    pub async fn pending_a6_wallets(&self) -> Result<Vec<PendingA6Wallet>, CanonicalError> {
        sqlx::query_as(
            "SELECT a.a6_user_id, min(a.observed_at) AS oldest_attempt,
            max(a.observed_at) AS latest_attempt, c.cursor
            FROM a6_request_attempts a LEFT JOIN a6_reconciliation_cursors c USING (a6_user_id)
            WHERE NOT a.applied AND a.observed_at >= NOW() - INTERVAL '24 hours'
            GROUP BY a.a6_user_id, c.cursor ORDER BY oldest_attempt",
        )
        .fetch_all(self.pool())
        .await
        .map_err(pg_err)
    }

    pub async fn a6_unsettled_ids(
        &self,
        user: &str,
        older_than: DateTime<Utc>,
    ) -> Result<Vec<String>, CanonicalError> {
        sqlx::query_scalar("SELECT upstream_request_id FROM a6_request_attempts
            WHERE a6_user_id=$1 AND NOT settled AND observed_at >= NOW() - INTERVAL '14 days'
            AND observed_at <= $2 AND (last_lookup_at IS NULL OR last_lookup_at <= NOW() - INTERVAL '5 minutes')
            ORDER BY last_lookup_at NULLS FIRST, observed_at LIMIT 100")
            .bind(user).bind(older_than).fetch_all(self.pool()).await.map_err(pg_err)
    }

    pub async fn apply_a6_cost_page(
        &self,
        user: &str,
        entries: &[A6CostEntry],
        cursor: Option<&str>,
        (quota_per_usd, payment_fx_rate): (f64, f64),
        looked_up_ids: &[String],
    ) -> Result<(), CanonicalError> {
        let mut tx = self.pool().begin().await.map_err(pg_err)?;
        if !looked_up_ids.is_empty() {
            sqlx::query(
                "UPDATE a6_request_attempts SET last_lookup_at=NOW()
                WHERE a6_user_id=$1 AND upstream_request_id=ANY($2)",
            )
            .bind(user)
            .bind(looked_up_ids)
            .execute(&mut *tx)
            .await
            .map_err(pg_err)?;
        }
        let mut dirty_requests: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT request_id FROM a6_request_attempts
             WHERE a6_user_id=$1 AND settled AND NOT applied
             AND observed_at>=NOW()-INTERVAL '14 days'",
        )
        .bind(user)
        .fetch_all(&mut *tx)
        .await
        .map_err(pg_err)?;

        if !entries.is_empty() {
            let log_ids: Vec<_> = entries.iter().map(|entry| entry.log_id).collect();
            let upstream_ids: Vec<_> = entries
                .iter()
                .map(|entry| entry.request_id.as_str())
                .collect();
            let quotas: Vec<_> = entries.iter().map(|entry| entry.quota).collect();
            let inserted_requests: Vec<Uuid> = sqlx::query_scalar(
                "WITH inserted AS (
                    INSERT INTO a6_cost_entries (a6_user_id, a6_log_id, upstream_request_id, quota,
                        quota_per_usd, payment_fx_rate, cost_nano_cny)
                    SELECT $1, log_id, upstream_id, quota, $5::float8::numeric, $6::float8::numeric,
                        round(quota::numeric * $6::float8::numeric * 1000000000 / $5::float8::numeric)::bigint
                    FROM unnest($2::bigint[], $3::text[], $4::bigint[]) AS x(log_id, upstream_id, quota)
                    JOIN a6_request_attempts a ON a.a6_user_id=$1 AND a.upstream_request_id=x.upstream_id
                    ON CONFLICT DO NOTHING RETURNING upstream_request_id
                 )
                 UPDATE a6_request_attempts a SET settled=TRUE, applied=FALSE
                 FROM inserted i WHERE a.a6_user_id=$1 AND a.upstream_request_id=i.upstream_request_id
                 RETURNING a.request_id",
            ).bind(user).bind(log_ids).bind(upstream_ids).bind(quotas)
                .bind(quota_per_usd).bind(payment_fx_rate)
                .fetch_all(&mut *tx).await.map_err(pg_err)?;
            dirty_requests.extend(inserted_requests);
        }
        if !dirty_requests.is_empty() {
            sqlx::query(
                "WITH new_cost AS (
                    SELECT a.request_id, bool_or(NOT a.settled) AS pending,
                           coalesce(sum(c.cost_nano_cny),0)::bigint AS cost
                    FROM a6_request_attempts a LEFT JOIN a6_cost_entries c USING (a6_user_id, upstream_request_id)
                    WHERE a.request_id=ANY($1) GROUP BY a.request_id
                 ), updated AS (
                    UPDATE request_logs r SET
                        upstream_cost_nano_cny=r.upstream_cost_nano_cny-coalesce(r.a6_cost_nano_cny,0)+n.cost,
                        profit_nano_cny=r.cost_nano_cny-(r.upstream_cost_nano_cny-coalesce(r.a6_cost_nano_cny,0)+n.cost),
                        a6_cost_nano_cny=n.cost,
                        a6_cost_pending=n.pending AND NOT (
                            r.status_code=400 AND r.upstream_status_code IS NOT DISTINCT FROM 400
                            AND r.error_kind IS NOT DISTINCT FROM 'content_policy'
                            AND r.cost_nano_cny=0 AND r.upstream_cost_nano_cny=0 AND n.cost=0
                            AND r.uncached_input_tokens=0 AND r.cache_read_tokens=0
                            AND r.cache_write_5m_tokens=0 AND r.cache_write_1h_tokens=0
                            AND r.output_tokens=0 AND r.reasoning_tokens=0 AND r.image_count=0
                            AND r.web_search_calls=0)
                    FROM new_cost n WHERE r.id=n.request_id
                    AND r.created_at>=NOW()-INTERVAL '15 days' RETURNING r.id
                 )
                 UPDATE a6_request_attempts a SET applied=TRUE
                 FROM updated u WHERE a.request_id=u.id AND a.settled",
            ).bind(&dirty_requests).execute(&mut *tx).await.map_err(pg_err)?;
        }
        if let Some(cursor) = cursor {
            sqlx::query(
                "INSERT INTO a6_reconciliation_cursors (a6_user_id, cursor) VALUES ($1, $2)
                ON CONFLICT (a6_user_id) DO UPDATE SET cursor=EXCLUDED.cursor, updated_at=NOW()",
            )
            .bind(user)
            .bind(cursor)
            .execute(&mut *tx)
            .await
            .map_err(pg_err)?;
        }
        tx.commit().await.map_err(pg_err)
    }

    pub async fn pending_a6_request_count(
        &self,
        since: DateTime<Utc>,
    ) -> Result<i64, CanonicalError> {
        sqlx::query_scalar(
            "SELECT count(*) FROM request_logs WHERE a6_cost_pending AND created_at >= $1",
        )
        .bind(since)
        .fetch_one(self.pool())
        .await
        .map_err(pg_err)
    }
}
