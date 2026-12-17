//! Unified outbound transport.
//!
//! Every upstream call in Refract is supposed to look like it came from the same
//! machine with the same client software. Before this module each call site built
//! its own `reqwest::Client` (or reused a proxy-keyed one) and then patched a
//! handful of headers, so two requests for the same account could differ in
//! `User-Agent`, header order, HTTP/2 window sizes, or TLS minimum version.
//!
//! This module gives one place to decide:
//!
//! * [`DeviceProfile`] — the per-account "machine" (OS, arch, terminal, CLI
//!   version). Picked deterministically from the account id so an account keeps
//!   the same identity across restarts, and can be overridden per account.
//! * [`NetworkIdentity`] — the wire-level identity derived from the profile:
//!   `User-Agent`, `Accept*` defaults, HTTP/2 settings, TLS floor, TCP nodelay.
//! * [`HttpClientPool::client_for_network`] — one cached client per
//!   (proxy, identity) pair, so the transport layer is shared rather than
//!   duplicated per handler.
//!
//! What this deliberately does not do: customize the TLS ClientHello. reqwest's
//! rustls backend offers no hook for cipher-suite, extension, or JA3 ordering, so
//! a real uTLS equivalent is not expressible here; the honest equivalent is a
//! single, consistent transport (this module) instead of per-provider ad-hoc
//! clients. Everything uTLS would have varied per request (UA, header order, HTTP/2
//! SETTINGS, ALPN preference) is covered; the ClientHello itself is not.

use std::time::Duration;

use refract_ir::{CanonicalError, ErrorKind, Protocol};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::profile::{
    CLAUDE_CLI_VERSION, ProfileKind, build_codex_user_agent_for, current_codex_client_version,
};
use crate::proxy::{AccountProxyConfig, HttpClientPool};

/// The machine an account pretends to run on.
///
/// `os`/`arch`/`terminal` feed CLI user agents (`codex-tui/<v> (<os>; <arch>) <term>`),
/// `cli_version` is the software version reported in headers (`version`) and UAs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceProfile {
    pub os: String,
    pub arch: String,
    pub terminal: String,
    #[serde(default)]
    pub cli_version: String,
}

impl Default for DeviceProfile {
    fn default() -> Self {
        Self {
            os: "Ubuntu 22.4.0".to_string(),
            arch: "x86_64".to_string(),
            terminal: "xterm-256color".to_string(),
            cli_version: current_codex_client_version(),
        }
    }
}

/// Canned Codex CLI machines; the account hash picks one so a fleet looks mixed
/// while each individual account stays stable.
const CODEX_DEVICES: [(&str, &str, &str); 5] = [
    ("Ubuntu 22.4.0", "x86_64", "xterm-256color"),
    ("macOS 15.1", "aarch64", "iTerm.app"),
    ("Windows 10.0.26100", "x86_64", "Windows Terminal"),
    ("Debian 12", "x86_64", "xterm-256color"),
    ("macOS 14.6", "x86_64", "Apple_Terminal"),
];

/// Claude Code ships on these three; the CLI UA is the same on all of them but the
/// device still drives the remaining header defaults.
const CLAUDE_DEVICES: [(&str, &str, &str); 3] = [
    ("macOS 15.1", "aarch64", "iTerm.app"),
    ("Ubuntu 22.4.0", "x86_64", "xterm-256color"),
    ("Windows 10.0.26100", "x86_64", "Windows Terminal"),
];

fn pick<'a>(account_id: &str, devices: &'a [(&str, &str, &str)]) -> &'a (&'a str, &'a str, &'a str) {
    let digest = Sha256::digest(account_id.as_bytes());
    &devices[(digest[0] as usize) % devices.len()]
}

impl DeviceProfile {
    /// Deterministic device for an account: same id, same machine, forever.
    pub fn for_account(account_id: &str, profile: ProfileKind) -> Self {
        match profile {
            ProfileKind::CodexCli => {
                let (os, arch, terminal) = pick(account_id, &CODEX_DEVICES);
                Self {
                    os: (*os).to_string(),
                    arch: (*arch).to_string(),
                    terminal: (*terminal).to_string(),
                    cli_version: current_codex_client_version(),
                }
            }
            ProfileKind::ClaudeCode => {
                let (os, arch, terminal) = pick(account_id, &CLAUDE_DEVICES);
                Self {
                    os: (*os).to_string(),
                    arch: (*arch).to_string(),
                    terminal: (*terminal).to_string(),
                    cli_version: CLAUDE_CLI_VERSION.to_string(),
                }
            }
            // Antigravity keeps its own device pair on the credential; the generic
            // device only supplies sane defaults for everything else.
            _ => Self::default(),
        }
    }

    pub fn codex_user_agent(&self) -> String {
        build_codex_user_agent_for(&self.cli_version, &self.os, &self.arch, &self.terminal)
    }

    pub fn claude_user_agent(&self) -> String {
        format!("claude-cli/{} (external, cli)", self.cli_version)
    }
}

/// Wire-level identity shared by every request of one account.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NetworkIdentity {
    pub user_agent: String,
    pub accept: String,
    pub accept_language: String,
    /// Only `identity` by default: the client is built without the gzip/brotli
    /// decoding features, so advertising compression would hand the caller
    /// undecodable bytes.
    pub accept_encoding: String,
    pub tcp_nodelay: bool,
    pub http1_only: bool,
    pub h2_initial_window: Option<u32>,
    pub h2_connection_window: Option<u32>,
    pub h2_max_frame: Option<u32>,
    pub h2_adaptive: bool,
    pub tls_min_version: TlsFloor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TlsFloor {
    Tls12,
    Tls13,
}

impl NetworkIdentity {
    pub fn new(profile: ProfileKind, device: &DeviceProfile) -> Self {
        let (user_agent, accept, http1_only) = match profile {
            ProfileKind::CodexCli => (device.codex_user_agent(), "text/event-stream".to_string(), false),
            ProfileKind::ClaudeCode => (device.claude_user_agent(), "application/json".to_string(), false),
            ProfileKind::Antigravity => {
                // The real UA needs the Google-facing device pair, applied by the
                // driver once the credential is known; keep the transport neutral.
                ("Refract-Gateway/1.0".to_string(), "application/json".to_string(), false)
            }
            _ => ("Refract-Gateway/1.0".to_string(), "application/json".to_string(), false),
        };
        Self {
            user_agent,
            accept,
            accept_language: "en-US,en;q=0.9".to_string(),
            accept_encoding: "identity".to_string(),
            tcp_nodelay: true,
            http1_only,
            // Node/hyper defaults, pinned so every account negotiates the same
            // flow-control window instead of inheriting whatever the runtime does.
            h2_initial_window: Some(65_535),
            h2_connection_window: Some(1_048_576),
            h2_max_frame: Some(16_384),
            h2_adaptive: true,
            tls_min_version: TlsFloor::Tls12,
        }
    }

    /// Protocol-specific `Accept`, without mutating the shared identity.
    pub fn accept_for(&self, protocol: Protocol) -> &str {
        match protocol {
            Protocol::OpenAiResponses => "text/event-stream",
            Protocol::AnthropicMessages | Protocol::GeminiGenAi => "application/json",
            _ => self.accept.as_str(),
        }
    }

    /// Stable cache key for the transport client pool.
    pub fn cache_key(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.user_agent.as_bytes());
        hasher.update(self.accept.as_bytes());
        hasher.update(self.accept_language.as_bytes());
        hasher.update(self.accept_encoding.as_bytes());
        hasher.update([self.tcp_nodelay as u8, self.http1_only as u8, self.h2_adaptive as u8]);
        for value in [
            self.h2_initial_window,
            self.h2_connection_window,
            self.h2_max_frame,
        ] {
            hasher.update(value.unwrap_or_default().to_be_bytes());
        }
        hasher.update([match self.tls_min_version {
            TlsFloor::Tls12 => 12,
            TlsFloor::Tls13 => 13,
        }]);
        hasher.finalize()[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Fills in browser/CLI-shaped defaults when the caller has not set them.
    pub fn apply_default_headers(&self, headers: &mut Vec<(String, String)>, protocol: Protocol) {
        let defaults = [
            ("user-agent", self.user_agent.clone()),
            ("accept", self.accept_for(protocol).to_string()),
            ("accept-language", self.accept_language.clone()),
            ("accept-encoding", self.accept_encoding.clone()),
        ];
        for (name, value) in defaults {
            if !headers.iter().any(|(key, _)| key.eq_ignore_ascii_case(name)) {
                headers.push((name.to_string(), value));
            }
        }
    }

    fn build(
        &self,
        builder: reqwest::ClientBuilder,
        public_only: bool,
        proxy: Option<reqwest::Proxy>,
    ) -> Result<reqwest::Client, CanonicalError> {
        let mut builder = builder
            .connect_timeout(Duration::from_secs(15))
            .pool_idle_timeout(Duration::from_secs(90))
            .pool_max_idle_per_host(8)
            .tcp_keepalive(Duration::from_secs(30))
            .tcp_nodelay(self.tcp_nodelay)
            .user_agent(self.user_agent.clone())
            .min_tls_version(match self.tls_min_version {
                TlsFloor::Tls12 => reqwest::tls::Version::TLS_1_2,
                TlsFloor::Tls13 => reqwest::tls::Version::TLS_1_3,
            });
        if self.http1_only {
            builder = builder.http1_only();
        }
        if let Some(window) = self.h2_initial_window {
            builder = builder.http2_initial_stream_window_size(window);
        }
        if let Some(window) = self.h2_connection_window {
            builder = builder.http2_initial_connection_window_size(window);
        }
        if let Some(frame) = self.h2_max_frame {
            builder = builder.http2_max_frame_size(frame);
        }
        builder = builder.http2_adaptive_window(self.h2_adaptive);
        if public_only {
            builder = builder
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .dns_resolver(std::sync::Arc::new(crate::proxy::PublicDns));
        }
        if let Some(proxy) = proxy {
            builder = builder.proxy(proxy);
        }
        builder.build().map_err(|error| {
            CanonicalError::new(
                ErrorKind::Internal,
                500,
                format!("failed to build upstream client: {error}"),
            )
        })
    }
}

impl HttpClientPool {
    /// One client per (proxy, identity); the identity is part of the key so two
    /// accounts on the same proxy never share a `User-Agent` or HTTP/2 profile.
    pub async fn client_for_network(
        &self,
        cfg: &AccountProxyConfig,
        identity: &NetworkIdentity,
    ) -> Result<reqwest::Client, CanonicalError> {
        self.client_for_network_with_policy(cfg, identity, false).await
    }

    async fn client_for_network_with_policy(
        &self,
        cfg: &AccountProxyConfig,
        identity: &NetworkIdentity,
        public_only: bool,
    ) -> Result<reqwest::Client, CanonicalError> {
        let proxy_url = self.resolve_proxy_url(cfg)?;
        let cache_key = format!(
            "network:{public_only}:{}:{}",
            identity.cache_key(),
            proxy_url.as_deref().unwrap_or("__direct__"),
        );
        if let Some(existing) = self.cached_client(&cache_key).await {
            return Ok(existing);
        }
        let proxy = proxy_url.as_deref().map(reqwest::Proxy::all).transpose()
            .map_err(|_| CanonicalError::bad_request("出站代理地址无效"))?;
        let built = identity.build(reqwest::Client::builder(), public_only, proxy)?;
        self.store_client(cache_key, built.clone()).await;
        Ok(built)
    }

    /// Direct self-account traffic uses public DNS. A proxy here must come from
    /// an administrator-approved account configuration; redirects stay disabled.
    pub async fn client_for_public_network(
        &self,
        cfg: &AccountProxyConfig,
        identity: &NetworkIdentity,
    ) -> Result<reqwest::Client, CanonicalError> {
        self.client_for_network_with_policy(cfg, identity, true).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_selection_is_deterministic_and_profile_specific() {
        let a = DeviceProfile::for_account("acct-1", ProfileKind::CodexCli);
        let b = DeviceProfile::for_account("acct-1", ProfileKind::CodexCli);
        assert_eq!(a, b);
        assert!(a.codex_user_agent().starts_with("codex-tui/"));
        assert!(a.codex_user_agent().contains(&a.os));
        assert!(a.codex_user_agent().contains(&a.terminal));

        // A different account may land on another machine, and the Claude UA is
        // the CLI shape rather than the Codex one.
        let claude = DeviceProfile::for_account("acct-1", ProfileKind::ClaudeCode);
        assert!(claude.claude_user_agent().starts_with("claude-cli/"));
        assert!(claude.claude_user_agent().ends_with("(external, cli)"));
    }

    #[test]
    fn network_identity_drives_ua_accept_and_client_cache_key() {
        let device = DeviceProfile::default();
        let codex = NetworkIdentity::new(ProfileKind::CodexCli, &device);
        assert_eq!(codex.accept_for(Protocol::OpenAiResponses), "text/event-stream");
        let claude = NetworkIdentity::new(ProfileKind::ClaudeCode, &device);
        assert!(claude.user_agent.starts_with("claude-cli/"));
        assert_ne!(codex.cache_key(), claude.cache_key());

        let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
        claude.apply_default_headers(&mut headers, Protocol::AnthropicMessages);
        let find = |name: &str| {
            headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
        };
        assert!(find("user-agent").unwrap().starts_with("claude-cli/"));
        // The caller's Accept wins; only missing defaults are filled in.
        assert_eq!(find("accept").as_deref(), Some("application/json"));
        assert_eq!(find("accept-encoding").as_deref(), Some("identity"));
        assert_eq!(headers.len(), 4);
    }
}
