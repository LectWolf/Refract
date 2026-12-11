use std::{collections::HashMap, future::Future, hash::Hash, sync::Arc};

use tokio::sync::{Mutex, broadcast};

type FlightMap<K, V, E> = HashMap<K, broadcast::Sender<Result<V, E>>>;

/// Deduplicates concurrent async operations (such as OAuth token refresh) per key.
#[derive(Debug)]
pub struct Singleflight<K, V, E> {
    flights: Arc<Mutex<FlightMap<K, V, E>>>,
}

impl<K, V, E> Default for Singleflight<K, V, E>
where
    K: Eq + Hash + Clone,
    V: Clone,
    E: Clone,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V, E> Singleflight<K, V, E>
where
    K: Eq + Hash + Clone,
    V: Clone,
    E: Clone,
{
    pub fn new() -> Self {
        Self {
            flights: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn work<F, Fut>(&self, key: K, op: F) -> Result<V, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<V, E>>,
        K: Send + 'static,
        V: Send + 'static,
        E: Send + 'static,
        Fut: Send + 'static,
    {
        let mut receiver = {
            let mut guard = self.flights.lock().await;
            if let Some(existing_tx) = guard.get(&key) {
                existing_tx.subscribe()
            } else {
                let (tx, receiver) = broadcast::channel(1);
                guard.insert(key.clone(), tx.clone());
                let flights = Arc::clone(&self.flights);
                let operation = op();
                // A disconnected caller must not cancel a refresh that may already
                // have consumed a rotating refresh token at the provider.
                tokio::spawn(async move {
                    let result = operation.await;
                    let mut guard = flights.lock().await;
                    guard.remove(&key);
                    let _ = tx.send(result);
                });
                receiver
            }
        };
        receiver
            .recv()
            .await
            .expect("singleflight operation ended without sending")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[tokio::test]
    async fn fifty_concurrent_calls_execute_leader_only_once() {
        let sf: Arc<Singleflight<String, String, String>> = Arc::new(Singleflight::new());
        let counter = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::new();
        for _ in 0..50 {
            let sf_c = sf.clone();
            let cnt_c = counter.clone();
            handles.push(tokio::spawn(async move {
                sf_c.work("acc_1".to_string(), || async move {
                    cnt_c.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    Ok("fresh_token_v2".to_string())
                })
                .await
            }));
        }

        for h in handles {
            assert_eq!(h.await.unwrap().unwrap(), "fresh_token_v2");
        }
        assert_eq!(counter.load(Ordering::SeqCst), 1);
    }
}
