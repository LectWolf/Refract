use std::{collections::HashMap, sync::Arc, time::Duration};

use refract_ir::{CanonicalError, ErrorKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::RwLock;

/// Per-account outbound proxy configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AccountProxyConfig {
    #[default]
    Direct,
    /// Independent HTTP/HTTPS/SOCKS5 proxy URL (e.g. `socks5h://user:pass@1.2.3.4:1080`).
    StaticProxy { url: String },
    /// Routes through the in-container mihomo mixed listener using a specific node.
    ClashNode { proxy_name: String },
    /// Routes through the in-container mihomo mixed listener using a selector/group.
    ClashGroup { group_name: String },
}

/// Configuration for the embedded single-container mihomo (Clash Meta) core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MihomoConfig {
    pub controller_url: String,
    #[serde(default)]
    pub controller_secret: Option<String>,
    pub mixed_proxy_url: String,
    pub binary_path: String,
    pub work_dir: String,
}

impl Default for MihomoConfig {
    fn default() -> Self {
        Self {
            controller_url: "http://127.0.0.1:9090".to_string(),
            controller_secret: None,
            mixed_proxy_url: "http://127.0.0.1:7890".to_string(),
            binary_path: "/usr/local/bin/mihomo".to_string(),
            work_dir: "/var/lib/refract/mihomo".to_string(),
        }
    }
}

/// REST client for managing the embedded mihomo External Controller API.
#[derive(Debug, Clone)]
pub struct MihomoController {
    cfg: MihomoConfig,
    client: reqwest::Client,
}

impl MihomoController {
    pub fn new(cfg: MihomoConfig) -> Self {
        Self {
            cfg,
            client: reqwest::Client::new(),
        }
    }

    fn auth_req(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(secret) = &self.cfg.controller_secret {
            builder.bearer_auth(secret)
        } else {
            builder
        }
    }

    pub async fn list_proxies(&self) -> Result<Value, CanonicalError> {
        let url = format!("{}/proxies", self.cfg.controller_url.trim_end_matches('/'));
        let resp = self
            .auth_req(self.client.get(url).timeout(Duration::from_secs(3)))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| {
                CanonicalError::new(ErrorKind::Internal, 502, format!("mihomo error: {e}"))
            })?;
        resp.json::<Value>().await.map_err(|e| {
            CanonicalError::new(ErrorKind::Internal, 502, format!("mihomo JSON error: {e}"))
        })
    }

    pub async fn select_group_proxy(&self, group: &str, node: &str) -> Result<(), CanonicalError> {
        let url = format!(
            "{}/proxies/{group}",
            self.cfg.controller_url.trim_end_matches('/')
        );
        let resp = self
            .auth_req(self.client.put(url).timeout(Duration::from_secs(10)))
            .json(&json!({ "name": node }))
            .send()
            .await
            .map_err(|e| {
                CanonicalError::new(ErrorKind::Internal, 502, format!("mihomo error: {e}"))
            })?;
        if !resp.status().is_success() {
            return Err(CanonicalError::new(
                ErrorKind::Internal,
                502,
                format!("mihomo select proxy failed with {}", resp.status()),
            ));
        }
        Ok(())
    }

    pub async fn test_proxy_delay(
        &self,
        proxy_name: &str,
        test_url: &str,
        timeout_ms: u64,
    ) -> Result<u64, CanonicalError> {
        let mut url = reqwest::Url::parse(&format!(
            "{}/proxies/",
            self.cfg.controller_url.trim_end_matches('/')
        ))
        .map_err(|_| CanonicalError::bad_request("invalid Mihomo controller URL"))?;
        url.path_segments_mut()
            .map_err(|_| CanonicalError::bad_request("invalid Mihomo controller path"))?
            .pop_if_empty()
            .push(proxy_name)
            .push("delay");
        url.query_pairs_mut()
            .append_pair("timeout", &timeout_ms.to_string())
            .append_pair("url", test_url);
        let resp = self
            .auth_req(
                self.client
                    .get(url)
                    .timeout(Duration::from_millis(timeout_ms.saturating_add(2000))),
            )
            .send()
            .await
            .map_err(|e| {
                CanonicalError::new(
                    ErrorKind::Internal,
                    502,
                    format!("mihomo delay test error: {e}"),
                )
            })?;
        let val = resp.json::<Value>().await.map_err(|e| {
            CanonicalError::new(ErrorKind::Internal, 502, format!("mihomo JSON error: {e}"))
        })?;
        val.get("delay").and_then(Value::as_u64).ok_or_else(|| {
            CanonicalError::new(ErrorKind::UpstreamTimeout, 504, "proxy delay unavailable")
        })
    }

    pub async fn reload_config(&self, config_path: &str) -> Result<(), CanonicalError> {
        let url = format!(
            "{}/configs?force=true",
            self.cfg.controller_url.trim_end_matches('/')
        );
        let resp = self
            .auth_req(self.client.put(url).timeout(Duration::from_secs(20)))
            .json(&json!({ "path": config_path }))
            .send()
            .await
            .map_err(|e| {
                CanonicalError::new(
                    ErrorKind::Internal,
                    502,
                    format!("mihomo reload error: {e}"),
                )
            })?;
        if !resp.status().is_success() {
            return Err(CanonicalError::new(
                ErrorKind::Internal,
                502,
                format!("mihomo reload failed with {}", resp.status()),
            ));
        }
        Ok(())
    }
}

/// Connection-pooled `reqwest::Client` cache keyed by effective proxy URL.
#[derive(Debug)]
pub struct HttpClientPool {
    mihomo: Option<MihomoConfig>,
    clients: Arc<RwLock<HashMap<String, reqwest::Client>>>,
    clash_nodes: std::sync::RwLock<Option<HashMap<String, String>>>,
}

impl Default for HttpClientPool {
    fn default() -> Self {
        Self::new(None)
    }
}

impl HttpClientPool {
    pub fn new(mihomo: Option<MihomoConfig>) -> Self {
        Self {
            mihomo,
            clients: Arc::new(RwLock::new(HashMap::new())),
            clash_nodes: Default::default(),
        }
    }

    pub async fn set_managed_clash_nodes(&self, nodes: HashMap<String, String>) {
        if let Ok(mut guard) = self.clash_nodes.write() {
            *guard = Some(nodes);
        }
        self.clients.write().await.clear();
    }

    pub fn resolve_proxy_url(
        &self,
        cfg: &AccountProxyConfig,
    ) -> Result<Option<String>, CanonicalError> {
        match cfg {
            AccountProxyConfig::Direct => Ok(None),
            AccountProxyConfig::StaticProxy { url } => {
                if url.trim().is_empty() {
                    return Err(CanonicalError::bad_request(
                        "static proxy URL cannot be empty",
                    ));
                }
                Ok(Some(url.trim().to_string()))
            }
            AccountProxyConfig::ClashNode { .. } | AccountProxyConfig::ClashGroup { .. } => {
                if let AccountProxyConfig::ClashNode { proxy_name } = cfg
                    && let Ok(guard) = self.clash_nodes.read()
                    && let Some(nodes) = &*guard
                {
                    return nodes.get(proxy_name).cloned().map(Some).ok_or_else(|| {
                        CanonicalError::new(
                            ErrorKind::UpstreamUnavailable,
                            503,
                            "Clash 节点尚未加载到 Mihomo",
                        )
                    });
                }
                let m = self.mihomo.as_ref().ok_or_else(|| {
                    CanonicalError::new(
                        ErrorKind::Internal,
                        500,
                        "mihomo controller is not configured for Clash proxy mode",
                    )
                })?;
                Ok(Some(m.mixed_proxy_url.clone()))
            }
        }
    }

    pub async fn client_for(
        &self,
        cfg: &AccountProxyConfig,
    ) -> Result<reqwest::Client, CanonicalError> {
        let proxy_url = self.resolve_proxy_url(cfg)?;
        let cache_key = proxy_url
            .clone()
            .unwrap_or_else(|| "__direct__".to_string());

        if let Some(existing) = self.clients.read().await.get(&cache_key).cloned() {
            return Ok(existing);
        }

        let mut builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_keepalive(Duration::from_secs(30));

        if let Some(url) = proxy_url {
            let proxy = reqwest::Proxy::all(&url).map_err(|e| {
                CanonicalError::bad_request(format!("invalid proxy URL '{url}': {e}"))
            })?;
            builder = builder.proxy(proxy);
        }

        let built = builder.build().map_err(|e| {
            CanonicalError::new(
                ErrorKind::Internal,
                500,
                format!("failed to build HTTP client: {e}"),
            )
        })?;

        self.clients.write().await.insert(cache_key, built.clone());
        Ok(built)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn resolves_direct_static_and_mihomo_proxies_and_reuses_clients() {
        let pool = HttpClientPool::new(Some(MihomoConfig::default()));
        assert_eq!(
            pool.resolve_proxy_url(&AccountProxyConfig::Direct).unwrap(),
            None
        );
        assert_eq!(
            pool.resolve_proxy_url(&AccountProxyConfig::StaticProxy {
                url: "socks5h://127.0.0.1:1080".into()
            })
            .unwrap()
            .as_deref(),
            Some("socks5h://127.0.0.1:1080")
        );
        assert_eq!(
            pool.resolve_proxy_url(&AccountProxyConfig::ClashNode {
                proxy_name: "JP-01".into()
            })
            .unwrap()
            .as_deref(),
            Some("http://127.0.0.1:7890")
        );

        let _ = pool.client_for(&AccountProxyConfig::Direct).await.unwrap();
        let _ = pool
            .client_for(&AccountProxyConfig::StaticProxy {
                url: "http://127.0.0.1:8888".into(),
            })
            .await
            .unwrap();
    }
}
