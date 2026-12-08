use std::{
    collections::HashMap,
    sync::RwLock,
    time::{Duration, Instant},
};

/// Abstraction for sticky session affinity (in-memory in Phase 2, Redis 8 backed in Phase 3).
pub trait StickyStore: Send + Sync {
    fn get(&self, key: &str, now: Instant) -> Option<String>;
    fn set(&self, key: String, account_id: String, ttl: Duration, now: Instant);
    fn remove(&self, key: &str);
}

#[derive(Debug, Default)]
pub struct InMemoryStickyStore {
    entries: RwLock<HashMap<String, (String, Instant)>>,
}

impl StickyStore for InMemoryStickyStore {
    fn get(&self, key: &str, now: Instant) -> Option<String> {
        let guard = self.entries.read().ok()?;
        let (account_id, expires_at) = guard.get(key)?;
        if now < *expires_at {
            Some(account_id.clone())
        } else {
            None
        }
    }

    fn set(&self, key: String, account_id: String, ttl: Duration, now: Instant) {
        if let Ok(mut guard) = self.entries.write() {
            guard.insert(key, (account_id, now + ttl));
        }
    }

    fn remove(&self, key: &str) {
        if let Ok(mut guard) = self.entries.write() {
            guard.remove(key);
        }
    }
}
