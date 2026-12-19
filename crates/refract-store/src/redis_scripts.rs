use redis::{AsyncCommands, Script, aio::ConnectionManager};
use refract_ir::{CanonicalError, ErrorKind};

pub const CACHE_INVALIDATE_CHANNEL: &str = "refract:cache:invalidate";

/// Atomically checks concurrency limit and increments active slot counter with safety TTL.
pub const CONCURRENCY_ACQUIRE_LUA: &str = r#"
local cur = tonumber(redis.call('GET', KEYS[1]) or '0')
local limit = tonumber(ARGV[1])
if limit > 0 and cur >= limit then
    return 0
end
local next = redis.call('INCR', KEYS[1])
redis.call('EXPIRE', KEYS[1], tonumber(ARGV[2]))
return next
"#;

/// Safely decrements concurrency slot counter clamped at 0.
pub const CONCURRENCY_RELEASE_LUA: &str = r#"
local cur = tonumber(redis.call('GET', KEYS[1]) or '0')
if cur <= 1 then
    redis.call('DEL', KEYS[1])
    return 0
end
return redis.call('DECR', KEYS[1])
"#;

const RATE_WINDOW_INCREMENT_LUA: &str = r#"
local count = redis.call('INCR', KEYS[1])
if redis.call('TTL', KEYS[1]) < 0 then
    redis.call('EXPIRE', KEYS[1], tonumber(ARGV[1]))
end
return count
"#;

/// Acquires a distributed lock only if unset (NX + PX).
pub const OAUTH_LOCK_ACQUIRE_LUA: &str = r#"
if redis.call('SET', KEYS[1], ARGV[1], 'NX', 'PX', tonumber(ARGV[2])) then
    return 1
end
return 0
"#;

/// Releases distributed lock only if held by the matching owner token.
pub const OAUTH_LOCK_RELEASE_LUA: &str = r#"
if redis.call('GET', KEYS[1]) == ARGV[1] then
    return redis.call('DEL', KEYS[1])
end
return 0
"#;

/// Redis 8 coordinator handling atomic concurrency gates, sticky sessions, OAuth locks, and cache invalidation.
#[derive(Clone)]
pub struct RedisCoordinator {
    conn: ConnectionManager,
}

impl RedisCoordinator {
    pub async fn connect(redis_url: &str) -> Result<Self, CanonicalError> {
        let client = redis::Client::open(redis_url).map_err(|e| {
            CanonicalError::new(ErrorKind::Internal, 500, format!("invalid Redis URL: {e}"))
        })?;
        let conn = ConnectionManager::new(client).await.map_err(|e| {
            CanonicalError::new(
                ErrorKind::Internal,
                500,
                format!("failed connecting to Redis: {e}"),
            )
        })?;
        Ok(Self { conn })
    }

    pub async fn acquire_concurrency(
        &self,
        scope_key: &str,
        limit: u32,
        ttl_secs: u64,
    ) -> Result<bool, CanonicalError> {
        let mut conn = self.conn.clone();
        let script = Script::new(CONCURRENCY_ACQUIRE_LUA);
        let res: i64 = script
            .key(format!("refract:conc:{scope_key}"))
            .arg(limit)
            .arg(ttl_secs)
            .invoke_async(&mut conn)
            .await
            .map_err(redis_err)?;
        Ok(res > 0)
    }

    pub async fn release_concurrency(&self, scope_key: &str) -> Result<(), CanonicalError> {
        let mut conn = self.conn.clone();
        let script = Script::new(CONCURRENCY_RELEASE_LUA);
        let _: i64 = script
            .key(format!("refract:conc:{scope_key}"))
            .invoke_async(&mut conn)
            .await
            .map_err(redis_err)?;
        Ok(())
    }

    pub async fn get_sticky(&self, session_key: &str) -> Result<Option<String>, CanonicalError> {
        let mut conn = self.conn.clone();
        conn.get(format!("refract:sticky:{session_key}"))
            .await
            .map_err(redis_err)
    }

    pub async fn set_sticky(
        &self,
        session_key: &str,
        account_id: &str,
        ttl_secs: u64,
    ) -> Result<(), CanonicalError> {
        let mut conn = self.conn.clone();
        let _: () = conn
            .set_ex(format!("refract:sticky:{session_key}"), account_id, ttl_secs)
            .await
            .map_err(redis_err)?;
        Ok(())
    }

    pub async fn acquire_oauth_lock(
        &self,
        account_id: &str,
        owner_token: &str,
        ttl_ms: u64,
    ) -> Result<bool, CanonicalError> {
        let mut conn = self.conn.clone();
        let script = Script::new(OAUTH_LOCK_ACQUIRE_LUA);
        let res: i64 = script
            .key(format!("refract:oauth_lock:{account_id}"))
            .arg(owner_token)
            .arg(ttl_ms)
            .invoke_async(&mut conn)
            .await
            .map_err(redis_err)?;
        Ok(res == 1)
    }

    pub async fn release_oauth_lock(
        &self,
        account_id: &str,
        owner_token: &str,
    ) -> Result<(), CanonicalError> {
        let mut conn = self.conn.clone();
        let script = Script::new(OAUTH_LOCK_RELEASE_LUA);
        let _: i64 = script
            .key(format!("refract:oauth_lock:{account_id}"))
            .arg(owner_token)
            .invoke_async(&mut conn)
            .await
            .map_err(redis_err)?;
        Ok(())
    }

    pub async fn publish_cache_invalidation(&self, topic: &str) -> Result<(), CanonicalError> {
        let mut conn = self.conn.clone();
        let _: i64 = conn
            .publish(CACHE_INVALIDATE_CHANNEL, topic)
            .await
            .map_err(redis_err)?;
        Ok(())
    }

    pub async fn ping(&self) -> Result<(), CanonicalError> {
        let mut conn = self.conn.clone();
        let _: String = redis::cmd("PING")
            .query_async(&mut conn)
            .await
            .map_err(redis_err)?;
        Ok(())
    }

    pub async fn incr_rate_window(
        &self,
        scope_key: &str,
        window_secs: u64,
    ) -> Result<u64, CanonicalError> {
        let mut conn = self.conn.clone();
        Script::new(RATE_WINDOW_INCREMENT_LUA)
            .key(format!("refract:rl:{scope_key}"))
            .arg(window_secs)
            .invoke_async(&mut conn)
            .await
            .map_err(redis_err)
    }

    pub async fn set_ephemeral(
        &self,
        key: &str,
        value: &str,
        ttl_secs: u64,
    ) -> Result<(), CanonicalError> {
        let mut conn = self.conn.clone();
        let _: () = conn
            .set_ex(format!("refract:kv:{key}"), value, ttl_secs)
            .await
            .map_err(redis_err)?;
        Ok(())
    }

    pub async fn get_ephemeral(&self, key: &str) -> Result<Option<String>, CanonicalError> {
        let mut conn = self.conn.clone();
        conn.get(format!("refract:kv:{key}"))
            .await
            .map_err(redis_err)
    }

    pub async fn del_key(&self, key: &str) -> Result<(), CanonicalError> {
        let mut conn = self.conn.clone();
        let _: i64 = conn.del(format!("refract:kv:{key}")).await.map_err(redis_err)?;
        Ok(())
    }
}

fn redis_err(e: redis::RedisError) -> CanonicalError {
    CanonicalError::new(ErrorKind::Internal, 502, format!("Redis error: {e}"))
}
