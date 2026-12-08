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
    entries: RwLock<HashMap<String, (String, Instant, Duration)>>,
}

impl StickyStore for InMemoryStickyStore {
    fn get(&self, key: &str, now: Instant) -> Option<String> {
        let mut guard = self.entries.write().ok()?;
        let entry = guard.get_mut(key)?;
        if now < entry.1 {
            // Sliding renewal preserves user prompt cache on active sessions.
            entry.1 = now + entry.2;
            Some(entry.0.clone())
        } else {
            guard.remove(key);
            None
        }
    }

    fn set(&self, key: String, account_id: String, ttl: Duration, now: Instant) {
        if let Ok(mut guard) = self.entries.write() {
            guard.insert(key, (account_id, now + ttl, ttl));
        }
    }

    fn remove(&self, key: &str) {
        if let Ok(mut guard) = self.entries.write() {
            guard.remove(key);
        }
    }
}
