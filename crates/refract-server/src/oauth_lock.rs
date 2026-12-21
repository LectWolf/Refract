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
use refract_ir::{CanonicalError, ErrorKind};
use refract_store::{PgStore, RedisCoordinator};
use refract_upstream::{AccountCredential, OAuthProvider, OAuthTokenState};
use refract_upstream::auth::{CodexRefreshStore, OAuthRefreshLock, OAuthRefreshSnapshot};
use tokio::sync::Mutex;

use crate::node_control::NodeControl;

const DATABASE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) struct PgCodexRefreshStore {
    pub pg: PgStore,
    pub snapshot_lock: Arc<Mutex<()>>,
    pub node_control: NodeControl,
}

fn storage_error() -> CanonicalError {
    CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "暂时无法读取或保存 Codex OAuth 凭据")
}

#[async_trait]
impl CodexRefreshStore for PgCodexRefreshStore {
    fn snapshot_lock(&self) -> &Mutex<()> {
        &self.snapshot_lock
    }

    async fn load(&self, account_id: &str) -> Result<OAuthTokenState, CanonicalError> {
        if !self.node_control.can_persist() {
            return Err(storage_error());
        }
        let credential = tokio::time::timeout(
            DATABASE_TIMEOUT,
            self.pg.load_runtime_account_credential(account_id),
        )
        .await
        .map_err(|_| storage_error())?
        .map_err(|_| storage_error())?
        .and_then(|value| serde_json::from_value::<AccountCredential>(value).ok());
        match credential {
            Some(AccountCredential::OAuth { provider: OAuthProvider::ChatGptCodex, state }) => Ok(state),
            _ => Err(storage_error()),
        }
    }

    async fn save(
        &self,
        account_id: &str,
        previous: &OAuthTokenState,
        refreshed: &OAuthTokenState,
    ) -> Result<(), CanonicalError> {
        if !self.node_control.can_persist() {
            return Err(storage_error());
        }
        let credential = serde_json::to_value(AccountCredential::OAuth {
            provider: OAuthProvider::ChatGptCodex,
            state: refreshed.clone(),
        }).map_err(|_| storage_error())?;
        let saved = self.pg.replace_runtime_codex_credential(
            account_id, &previous.access_token, &previous.refresh_token, &credential,
        ).await.map_err(|_| storage_error())?;
        if !saved {
            return Err(storage_error());
        }
        Ok(())
    }
}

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
