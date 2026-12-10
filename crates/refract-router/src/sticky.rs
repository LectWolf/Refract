use std::{
    collections::HashMap,
    sync::RwLock,
    time::{Duration, Instant},
};

/// Abstraction for sticky session affinity (in-memory in Phase 2, Redis 8 backed in Phase 3).
pub trait StickyStore: Send + Sync {
    fn get(&self, key: &str, now: Instant) -> Option<String>;
    fn set(&self, key: String, account_id: String, ttl: Duration, now: Instant);
    fn set_if_current(&self, key: &str, expected: Option<&str>, account_id: &str, ttl: Duration, now: Instant) -> bool;
    fn remove(&self, key: &str);
}

#[derive(Debug, Default)]
pub struct InMemoryStickyStore {
    entries: RwLock<HashMap<String, (String, Instant)>>,
}

impl StickyStore for InMemoryStickyStore {
    fn get(&self, key: &str, now: Instant) -> Option<String> {
        let mut guard = self.entries.write().ok()?;
        let entry = guard.get(key)?;
        if now < entry.1 {
            Some(entry.0.clone())
        } else {
            guard.remove(key);
            None
        }
    }

    fn set(&self, key: String, account_id: String, ttl: Duration, now: Instant) {
        if let Ok(mut guard) = self.entries.write() {
            guard.insert(key, (account_id, now + ttl));
        }
    }

    fn set_if_current(&self, key: &str, expected: Option<&str>, account_id: &str, ttl: Duration, now: Instant) -> bool {
        let Ok(mut guard) = self.entries.write() else { return false };
        let current = guard.get(key).filter(|(_, expires)| now < *expires).map(|(id, _)| id.as_str());
        if current.is_some() && current != expected && current != Some(account_id) {
            return false;
        }
        guard.insert(key.to_owned(), (account_id.to_owned(), now + ttl));
        true
    }

    fn remove(&self, key: &str) {
        if let Ok(mut guard) = self.entries.write() {
            guard.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_session_is_reconsidered_when_original_affinity_expires() {
        let store = InMemoryStickyStore::default();
        let started = Instant::now();
        let hour = Duration::from_secs(3600);
        store.set("session".to_string(), "account".to_string(), hour, started);
        assert_eq!(store.get("session", started + Duration::from_secs(3599)).as_deref(), Some("account"));
        assert!(store.get("session", started + hour).is_none());
    }

    #[test]
    fn late_completion_cannot_replace_a_newer_binding() {
        let store = InMemoryStickyStore::default();
        let now = Instant::now();
        let ttl = Duration::from_secs(3600);
        assert!(store.set_if_current("session", None, "original", ttl, now));
        assert!(store.set_if_current("session", Some("original"), "fallback", ttl, now));
        assert!(!store.set_if_current("session", Some("original"), "original", ttl, now));
        assert_eq!(store.get("session", now).as_deref(), Some("fallback"));
    }
}
