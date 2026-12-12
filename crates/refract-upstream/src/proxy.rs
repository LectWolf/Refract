use std::{collections::HashMap, net::IpAddr, sync::Arc, time::Duration};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RedirectPolicy {
    Follow,
    None,
    AntigravityOnly,
}

impl RedirectPolicy {
    fn cache_key(self) -> &'static str {
        match self {
            RedirectPolicy::Follow => "follow",
            RedirectPolicy::None => "none",
            RedirectPolicy::AntigravityOnly => "antigravity",
        }
    }
}

/// Connection-pooled `reqwest::Client` cache keyed by effective proxy URL.
#[derive(Debug)]
pub struct HttpClientPool {
    mihomo: Option<MihomoConfig>,
    clients: Arc<RwLock<HashMap<String, reqwest::Client>>>,
    clash_nodes: std::sync::RwLock<Option<HashMap<String, String>>>,
    public_client: tokio::sync::OnceCell<reqwest::Client>,
}

fn is_public_address(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !ip.is_private() && !ip.is_loopback() && !ip.is_link_local()
                && !ip.is_documentation() && a != 0 && a < 224
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 192 && b == 0 && c == 0)
                && !(a == 198 && (b == 18 || b == 19))
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (a & 0xe000) == 0x2000 && a != 0x2002
                && !(a == 0x2001 && (b <= 0x01ff || b == 0x0db8))
        }
    }
}

pub fn validate_public_url(raw: &str) -> Result<(), CanonicalError> {
    let valid = reqwest::Url::parse(raw).ok().is_some_and(|url| {
        matches!(url.scheme(), "http" | "https") && url.username().is_empty()
            && url.password().is_none()
            && url.host_str().is_some_and(|host| {
                let host = host.trim_matches(['[', ']']);
                host.parse::<IpAddr>().map_or_else(
                    |_| host.trim_end_matches('.').contains('.'),
                    is_public_address,
                )
            })
    });
    if valid { Ok(()) } else { Err(CanonicalError::bad_request("自建账号须使用公网 HTTP 或 HTTPS 地址")) }
}

pub(crate) struct PublicDns;

impl reqwest::dns::Resolve for PublicDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let addresses = tokio::net::lookup_host((name.as_str(), 0)).await?
                .filter(|addr| is_public_address(addr.ip()))
                .collect::<Vec<_>>();
            if addresses.is_empty() {
                return Err(std::io::Error::other("upstream host has no public addresses").into());
            }
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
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
            public_client: Default::default(),
        }
    }

    pub(crate) async fn cached_client(&self, key: &str) -> Option<reqwest::Client> {
        self.clients.read().await.get(key).cloned()
    }

    pub(crate) async fn store_client(&self, key: String, client: reqwest::Client) {
        self.clients.write().await.insert(key, client);
    }

    pub async fn client_for_public(&self) -> Result<reqwest::Client, CanonicalError> {
        self.public_client.get_or_try_init(|| async {
            reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .dns_resolver(Arc::new(PublicDns))
                .connect_timeout(Duration::from_secs(15))
                .read_timeout(Duration::from_secs(600))
                .pool_idle_timeout(Duration::from_secs(90))
                .tcp_keepalive(Duration::from_secs(30))
                .build()
                .map_err(|_| CanonicalError::new(ErrorKind::Internal, 500, "无法初始化自建账号 HTTP 客户端"))
        }).await.cloned()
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
        self.client_with_redirect_policy(cfg, true).await
    }

    pub async fn client_for_oauth(
        &self,
        cfg: &AccountProxyConfig,
    ) -> Result<reqwest::Client, CanonicalError> {
        self.client_with_redirect_policy(cfg, false).await
    }

    /// Client for Antigravity model-catalogue / quota calls: bearer-token
    /// requests may only follow redirects back onto Antigravity's own hosts.
    pub async fn client_for_antigravity(
        &self,
        cfg: &AccountProxyConfig,
    ) -> Result<reqwest::Client, CanonicalError> {
        self.client_with_policy(cfg, RedirectPolicy::AntigravityOnly).await
    }

    async fn client_with_redirect_policy(
        &self,
        cfg: &AccountProxyConfig,
        follow_redirects: bool,
    ) -> Result<reqwest::Client, CanonicalError> {
        let mode = if follow_redirects {
            RedirectPolicy::Follow
        } else {
            RedirectPolicy::None
        };
        self.client_with_policy(cfg, mode).await
    }

    async fn client_with_policy(
        &self,
        cfg: &AccountProxyConfig,
        mode: RedirectPolicy,
    ) -> Result<reqwest::Client, CanonicalError> {
        let proxy_url = self.resolve_proxy_url(cfg)?;
        let cache_key = format!(
            "{}:{}",
            mode.cache_key(),
            proxy_url.as_deref().unwrap_or("__direct__"),
        );

        if let Some(existing) = self.clients.read().await.get(&cache_key).cloned() {
            return Ok(existing);
        }

        let mut builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(600))
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_keepalive(Duration::from_secs(30));
        match mode {
            RedirectPolicy::Follow => {}
            RedirectPolicy::None => builder = builder.redirect(reqwest::redirect::Policy::none()),
            RedirectPolicy::AntigravityOnly => {
                builder = builder.redirect(reqwest::redirect::Policy::custom(|attempt| {
                    if attempt.previous().len() >= 10 {
                        return attempt.error("stopped after 10 redirects");
                    }
                    let target = attempt.url();
                    if target.scheme() == "https"
                        && target.port_or_known_default() == Some(443)
                        && target.host_str().is_some_and(crate::antigravity::is_allowed_google_api_host)
                    {
                        attempt.follow()
                    } else {
                        attempt.error("redirect to unsupported Antigravity endpoint")
                    }
                }))
            }
        }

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
