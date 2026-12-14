use std::collections::BTreeMap;

use refract_ir::{CanonicalError, ErrorKind};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    cache::hash_secret,
    pg::{PgStore, pg_err},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopupResult {
    pub tenant_id: Uuid,
    pub delta_nano_cny: i64,
    pub balance_after_nano_cny: i64,
    pub ref_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlipayQrConfig {
    pub app_id: String,
    pub gateway_url: String,
    pub notify_url: String,
    pub private_key_pem: String,
    pub alipay_public_key_pem: String,
}

/// Generates a 64-character lowercase hex API key prefixed with `sk-`
/// (e.g. `sk-ddf03b20993d809a0f719beccb3760bdf27bd87c47a9c8e1c4a7f7eb49fdd1d8`).
pub fn generate_api_key_hex64() -> String {
    let mut buf = [0u8; 32];
    if getrandom::getrandom(&mut buf).is_err() {
        let u1 = Uuid::now_v7().into_bytes();
        let u2 = Uuid::now_v7().into_bytes();
        buf[..16].copy_from_slice(&u1);
        buf[16..].copy_from_slice(&u2);
    }
    format!("sk-{}", hex::encode(buf))
}

/// Generates a user-readable random redeem code and its SHA-256 hash.
pub fn generate_redeem_code(prefix: &str) -> (String, String) {
    let raw_id = Uuid::new_v4().simple().to_string().to_ascii_uppercase();
    let code = format!(
        "{}-{}-{}-{}-{}-{}",
        prefix.trim().to_uppercase(),
        &raw_id[0..4],
        &raw_id[4..8],
        &raw_id[8..12],
        &raw_id[20..24],
        &raw_id[24..28],
    );
    let hash = hash_secret(&code);
    (code, hash)
}

/// Builds the canonical Alipay RSA2 signing/verification string sorted by ASCII key order,
/// excluding `sign` and empty values as required by Alipay OpenAPI.
pub fn build_alipay_sign_content(params: &BTreeMap<String, String>) -> String {
    params
        .iter()
        .filter(|(k, v)| k.as_str() != "sign" && !v.is_empty())
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

impl PgStore {
    /// Admin manual balance adjustment with idempotent `ref_id`.
    pub async fn admin_adjust_balance(
        &self,
        tenant_id: Uuid,
        delta_nano_cny: i64,
        ref_id: &str,
        reason: &str,
    ) -> Result<TopupResult, CanonicalError> {
        let mut tx = self.pool().begin().await.map_err(pg_err)?;

        let existing: Option<(i64,)> =
            sqlx::query_as("SELECT balance_after_nano_cny FROM balance_ledger WHERE ref_id = $1")
                .bind(ref_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(pg_err)?;
        if let Some((bal,)) = existing {
            tx.commit().await.map_err(pg_err)?;
            return Ok(TopupResult {
                tenant_id,
                delta_nano_cny,
                balance_after_nano_cny: bal,
                ref_id: ref_id.to_string(),
            });
        }

        let (new_balance,): (i64,) = sqlx::query_as(
            "UPDATE tenants \
             SET balance_nano_cny = balance_nano_cny + $1, updated_at = NOW() \
             WHERE id = $2 \
             RETURNING balance_nano_cny",
        )
        .bind(delta_nano_cny)
        .bind(tenant_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg_err)?;

        sqlx::query(
            "INSERT INTO balance_ledger (tenant_id, delta_nano_cny, balance_after_nano_cny, reason, ref_id) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(tenant_id)
        .bind(delta_nano_cny)
        .bind(new_balance)
        .bind(reason)
        .bind(ref_id)
        .execute(&mut *tx)
        .await
        .map_err(pg_err)?;

        tx.commit().await.map_err(pg_err)?;
        Ok(TopupResult {
            tenant_id,
            delta_nano_cny,
            balance_after_nano_cny: new_balance,
            ref_id: ref_id.to_string(),
        })
    }

    /// Atomically redeems a card/code without double-spend race conditions.
    pub async fn redeem_code(
        &self,
        tenant_id: Uuid,
        raw_code: &str,
    ) -> Result<TopupResult, CanonicalError> {
        let code_hash = hash_secret(raw_code.trim());
        let mut tx = self.pool().begin().await.map_err(pg_err)?;

        let claimed: Option<(i64,)> = sqlx::query_as(
            "UPDATE redeem_codes \
             SET used_by_tenant_id = $1, used_at = NOW() \
             WHERE code_hash = $2 \
               AND used_by_tenant_id IS NULL \
               AND (expires_at IS NULL OR expires_at > NOW()) \
             RETURNING amount_nano_cny",
        )
        .bind(tenant_id)
        .bind(&code_hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(pg_err)?;

        let Some((amount_nano_cny,)) = claimed else {
            return Err(CanonicalError::bad_request(
                "redeem code is invalid, expired, or already used",
            ));
        };

        let (new_balance,): (i64,) = sqlx::query_as(
            "UPDATE tenants \
             SET balance_nano_cny = balance_nano_cny + $1, updated_at = NOW() \
             WHERE id = $2 \
             RETURNING balance_nano_cny",
        )
        .bind(amount_nano_cny)
        .bind(tenant_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg_err)?;

        let ref_id = format!("redeem:{code_hash}");
        sqlx::query(
            "INSERT INTO balance_ledger (tenant_id, delta_nano_cny, balance_after_nano_cny, reason, ref_id) \
             VALUES ($1, $2, $3, 'redeem_code', $4)",
        )
        .bind(tenant_id)
        .bind(amount_nano_cny)
        .bind(new_balance)
        .bind(&ref_id)
        .execute(&mut *tx)
        .await
        .map_err(pg_err)?;

        tx.commit().await.map_err(pg_err)?;
        Ok(TopupResult {
            tenant_id,
            delta_nano_cny: amount_nano_cny,
            balance_after_nano_cny: new_balance,
            ref_id,
        })
    }

    /// Idempotent Alipay QR payment completion triggered by notify callback or active poll.
    pub async fn mark_alipay_order_paid(
        &self,
        out_trade_no: &str,
        external_trade_no: &str,
    ) -> Result<Option<TopupResult>, CanonicalError> {
        let mut tx = self.pool().begin().await.map_err(pg_err)?;

        let transitioned: Option<(Uuid, i64)> = sqlx::query_as(
            "UPDATE payment_orders \
             SET status = 'paid', external_trade_no = $1, paid_at = NOW() \
             WHERE out_trade_no = $2 AND status = 'pending' \
             RETURNING tenant_id, amount_nano_cny",
        )
        .bind(external_trade_no)
        .bind(out_trade_no)
        .fetch_optional(&mut *tx)
        .await
        .map_err(pg_err)?;

        let Some((tenant_id, amount_nano_cny)) = transitioned else {
            let exists: Option<(String,)> =
                sqlx::query_as("SELECT status FROM payment_orders WHERE out_trade_no = $1")
                    .bind(out_trade_no)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(pg_err)?;
            tx.commit().await.map_err(pg_err)?;
            return if exists.is_some() {
                Ok(None)
            } else {
                Err(CanonicalError::new(
                    ErrorKind::BadRequest,
                    404,
                    "payment order not found",
                ))
            };
        };

        let (new_balance,): (i64,) = sqlx::query_as(
            "UPDATE tenants \
             SET balance_nano_cny = balance_nano_cny + $1, updated_at = NOW() \
             WHERE id = $2 \
             RETURNING balance_nano_cny",
        )
        .bind(amount_nano_cny)
        .bind(tenant_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg_err)?;

        let ref_id = format!("alipay:{out_trade_no}");
        sqlx::query(
            "INSERT INTO balance_ledger (tenant_id, delta_nano_cny, balance_after_nano_cny, reason, ref_id) \
             VALUES ($1, $2, $3, 'alipay_qr_topup', $4) \
             ON CONFLICT (ref_id) DO NOTHING",
        )
        .bind(tenant_id)
        .bind(amount_nano_cny)
        .bind(new_balance)
        .bind(&ref_id)
        .execute(&mut *tx)
        .await
        .map_err(pg_err)?;

        tx.commit().await.map_err(pg_err)?;
        Ok(Some(TopupResult {
            tenant_id,
            delta_nano_cny: amount_nano_cny,
            balance_after_nano_cny: new_balance,
            ref_id,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_key_hex64_format_is_sk_plus_64_lowercase_hex() {
        let k1 = generate_api_key_hex64();
        let k2 = generate_api_key_hex64();
        assert_ne!(k1, k2);
        assert_eq!(k1.len(), 67);
        assert!(k1.starts_with("sk-"));
        assert!(k1[3..].chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    }

    #[test]
    fn redeem_code_hash_and_alipay_canonical_sign_string_work() {
        let (code, hash) = generate_redeem_code("RFR");
        assert!(code.starts_with("RFR-"));
        assert_eq!(code.len(), 28);
        assert_eq!(hash, hash_secret(&code));
        let batch: std::collections::HashSet<_> = (0..100)
            .map(|_| generate_redeem_code("RFR").1)
            .collect();
        assert_eq!(batch.len(), 100);

        let mut params = BTreeMap::new();
        params.insert("app_id".into(), "20260001".into());
        params.insert("method".into(), "alipay.trade.precreate".into());
        params.insert("sign".into(), "SHOULD_BE_IGNORED".into());
        params.insert("empty".into(), String::new());
        params.insert("charset".into(), "utf-8".into());
        assert_eq!(
            build_alipay_sign_content(&params),
            "app_id=20260001&charset=utf-8&method=alipay.trade.precreate"
        );
    }
}
