//! Redis-backed cross-replica coordination for OAuth token refresh.
//!
//! Two pieces:
//! - a per-account lease (`refract:oauth_lock:<account>`), so only one replica
//!   rotates a refresh token at a time;
//! - a token snapshot (`refract:oauth_snapshot:<account>`), so the replicas that
//!   lost the race adopt the freshly rotated token instead of replaying a stale
//!   refresh token (OpenAI invalidates the old one on rotation).

use std::sync::Arc;

use async_trait::async_trait;
use refract_ir::CanonicalError;
use refract_store::RedisCoordinator;
use refract_upstream::auth::{OAuthRefreshLock, OAuthRefreshSnapshot};

/// Above the refresh call budget: Antigravity retries 4x with 1s/2s/4s backoff
/// and a 20s per-attempt timeout (~87s worst case), so 120s keeps the lease
/// alive until the holder either publishes a token or fails.
const LOCK_TTL_MS: u64 = 120_000;
/// Snapshots are only a cross-replica cache; the durable copy lives in the DB.
const SNAPSHOT_TTL_SECS: u64 = 7 * 24 * 60 * 60;

pub struct RedisRefreshLock {
    redis: Arc<RedisCoordinator>,
}

impl RedisRefreshLock {
    pub fn new(redis: RedisCoordinator) -> Self {
        Self {
            redis: Arc::new(redis),
        }
    }

    fn snapshot_key(account_id: &str) -> String {
        format!("oauth:snapshot:{account_id}")
    }
}

#[async_trait]
impl OAuthRefreshLock for RedisRefreshLock {
    async fn try_acquire(&self, account_id: &str) -> Result<Option<String>, CanonicalError> {
        let owner = uuid::Uuid::new_v4().to_string();
        if self
            .redis
            .acquire_oauth_lock(account_id, &owner, LOCK_TTL_MS)
            .await?
        {
            Ok(Some(owner))
        } else {
            Ok(None)
        }
    }

    async fn release(&self, account_id: &str, owner: &str) -> Result<(), CanonicalError> {
        self.redis.release_oauth_lock(account_id, owner).await
    }

    async fn load_snapshot(
        &self,
        account_id: &str,
    ) -> Result<Option<OAuthRefreshSnapshot>, CanonicalError> {
        let Some(raw) = self
            .redis
            .get_ephemeral(&Self::snapshot_key(account_id))
            .await?
        else {
            return Ok(None);
        };
        Ok(serde_json::from_str(&raw).ok())
    }

    async fn store_snapshot(
        &self,
        account_id: &str,
        snapshot: &OAuthRefreshSnapshot,
    ) -> Result<(), CanonicalError> {
        let Ok(raw) = serde_json::to_string(snapshot) else {
            return Ok(());
        };
        self.redis
            .set_ephemeral(&Self::snapshot_key(account_id), &raw, SNAPSHOT_TTL_SECS)
            .await
    }
}
