use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::pricing::PricingCatalog;

fn default_routing_mode() -> String {
    "fixed_group".to_string()
}

/// Cached hot-path user + API key authorization snapshot (zero DB query on hot path).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiKeySnapshot {
    pub api_key_id: Uuid,
    #[serde(default)]
    pub reward_key: bool,
    #[serde(default)]
    pub api_key_name: String,
    pub tenant_id: Uuid,
    pub group_id: Uuid,
    pub group_slug: String,
    pub group_multiplier_bps: u32,
    pub user_multiplier_bps: u32,
    pub balance_nano_cny: i64,
    pub quota_nano_cny: Option<i64>,
    pub spent_nano_cny: i64,
    pub concurrency_limit: Option<u32>,
    pub rpm_limit: Option<u32>,
    pub active: bool,
    #[serde(default = "default_routing_mode")]
    pub routing_mode: String,
    #[serde(default)]
    pub allowed_models: Vec<String>,
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub allow_self_accounts: bool,
    #[serde(default)]
    pub self_account_ids: Vec<String>,
}

#[derive(Debug)]
struct CachedKeyEntry {
    snapshot: ApiKeySnapshot,
    expires_at: Instant,
}

/// Low-footprint L1 in-process cache for hot-path auth, multipliers, and CNY pricing rules.
pub struct HotCache {
    key_ttl: Duration,
    api_keys: RwLock<HashMap<String, CachedKeyEntry>>,
    pricing: RwLock<PricingCatalog>,
}

impl Default for HotCache {
    fn default() -> Self {
        Self::new(Duration::from_secs(30))
    }
}

impl HotCache {
    pub fn new(key_ttl: Duration) -> Self {
        Self {
            key_ttl,
            api_keys: RwLock::new(HashMap::new()),
            pricing: RwLock::new(PricingCatalog::default()),
        }
    }

    pub async fn get_api_key(&self, key_hash: &str, now: Instant) -> Option<ApiKeySnapshot> {
        let guard = self.api_keys.read().await;
        let entry = guard.get(key_hash)?;
        if now < entry.expires_at {
            Some(entry.snapshot.clone())
        } else {
            None
        }
    }

    pub async fn put_api_key(&self, key_hash: String, snapshot: ApiKeySnapshot, now: Instant) {
        self.api_keys.write().await.insert(
            key_hash,
            CachedKeyEntry {
                snapshot,
                expires_at: now + self.key_ttl,
            },
        );
    }

    pub async fn invalidate_api_key(&self, key_hash: &str) {
        self.api_keys.write().await.remove(key_hash);
    }

    pub async fn invalidate_all(&self) {
        self.api_keys.write().await.clear();
    }

    pub async fn replace_pricing(&self, catalog: PricingCatalog) {
        *self.pricing.write().await = catalog;
    }

    pub async fn pricing_snapshot(&self) -> PricingCatalog {
        self.pricing.read().await.clone()
    }
}

/// Computes lowercase SHA-256 hex digest for API keys and redeem codes.
pub fn hash_secret(raw: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw.as_bytes());
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hot_cache_respects_ttl_and_invalidation() {
        let cache = HotCache::new(Duration::from_secs(5));
        let now = Instant::now();
        let key_hash = hash_secret("sk-refract-demo");
        let snap = ApiKeySnapshot {
            reward_key: false,
            api_key_id: Uuid::now_v7(),
            api_key_name: "Demo Key".into(),
            tenant_id: Uuid::now_v7(),
            group_id: Uuid::now_v7(),
            group_slug: "openai".into(),
            group_multiplier_bps: 10000,
            user_multiplier_bps: 10000,
            balance_nano_cny: 1_000_000_000,
            quota_nano_cny: None,
            spent_nano_cny: 0,
            concurrency_limit: Some(10),
            rpm_limit: Some(60),
            active: true,
            routing_mode: "fixed_group".into(),
            allowed_models: Vec::new(),
            expires_at: None,
            allow_self_accounts: false,
            self_account_ids: Vec::new(),
        };

        cache.put_api_key(key_hash.clone(), snap.clone(), now).await;
        assert!(cache.get_api_key(&key_hash, now + Duration::from_secs(2)).await.is_some());
        assert!(cache.get_api_key(&key_hash, now + Duration::from_secs(6)).await.is_none());

        cache.put_api_key(key_hash.clone(), snap, now).await;
        cache.invalidate_api_key(&key_hash).await;
        assert!(cache.get_api_key(&key_hash, now).await.is_none());
    }
}
