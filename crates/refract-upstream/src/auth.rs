use std::{
    collections::HashMap,
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use refract_ir::{CanonicalError, ErrorKind, Protocol};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, RwLock};

use crate::{antigravity, singleflight::Singleflight};

/// Refresh this long before the token actually expires so a request never
/// starts inside the last five minutes of a token's life (LinkSyncx keeps the
/// same window when it stores `expires_at`).
const REFRESH_SKEW_SECS: i64 = 300;

/// Request-path refresh window per provider (LinkSyncx `*TokenRefreshSkew`:
/// OpenAI/Gemini/Antigravity 3 minutes, Claude 5 minutes).
pub fn provider_refresh_skew_secs(provider: OAuthProvider) -> i64 {
    match provider {
        OAuthProvider::ChatGptCodex => 180,
        OAuthProvider::Claude => 300,
        OAuthProvider::Gemini => 180,
        OAuthProvider::Antigravity => 180,
    }
}
pub const CODEX_OAUTH_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";

/// Anthropic Claude Code subscription OAuth (mirrors the official CLI login).
pub const CLAUDE_OAUTH_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
pub const CLAUDE_AUTHORIZE_URL: &str = "https://claude.com/cai/oauth/authorize";
pub const CLAUDE_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
pub const CLAUDE_REDIRECT_URI: &str = "https://platform.claude.com/oauth/code/callback";
/// Login scopes: `org:create_api_key` is only accepted on the browser authorize step.
pub const CLAUDE_LOGIN_SCOPES: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins";
/// Refresh scopes: the API rejects `org:create_api_key`; this is the CLI default set.
pub const CLAUDE_REFRESH_SCOPES: &str = "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins";
/// Optional scopes preserved from the granted set when refreshing.
pub const CLAUDE_PROJECT_SCOPES: [&str; 2] = ["user:projects:read", "user:projects:write"];

/// Authorization URL for the Claude Code subscription flow.
pub fn claude_authorization_url(state: &str, code_challenge: &str) -> String {
    format!(
        "{CLAUDE_AUTHORIZE_URL}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
        percent_encode_component(CLAUDE_OAUTH_CLIENT_ID),
        percent_encode_component(CLAUDE_REDIRECT_URI),
        percent_encode_component(CLAUDE_LOGIN_SCOPES),
        percent_encode_component(state),
        percent_encode_component(code_challenge),
    )
}

/// Refresh scope: the CLI default set plus any granted `user:projects:*` scope.
pub fn claude_refresh_scope(granted: &str) -> String {
    let mut scopes: Vec<String> = CLAUDE_REFRESH_SCOPES
        .split(' ')
        .map(str::to_string)
        .collect();
    for scope in granted.split_whitespace() {
        if CLAUDE_PROJECT_SCOPES.contains(&scope) && !scopes.iter().any(|s| s == scope) {
            scopes.push(scope.to_string());
        }
    }
    scopes.join(" ")
}

/// Splits the pasted callback value into `code` and `state`. The console shows
/// `code#state`; a full callback URL or bare query string is accepted too.
pub fn parse_claude_authorization_code(input: &str) -> (String, Option<String>) {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return (String::new(), None);
    }
    if trimmed.contains("code=") {
        let query = trimmed.split_once('?').map(|(_, q)| q).unwrap_or(trimmed);
        let query = query.split('#').next().unwrap_or(query);
        let mut code = None;
        let mut state = None;
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                let value = decode_percent_utf8(v);
                match k {
                    "code" => code = Some(value),
                    "state" => state = Some(value),
                    _ => {}
                }
            }
        }
        if let Some(code) = code.filter(|c| !c.is_empty()) {
            return (code, state.filter(|s| !s.is_empty()));
        }
    }
    match trimmed.split_once('#') {
        Some((code, state)) => (
            code.trim().to_string(),
            Some(state.trim().to_string()).filter(|s| !s.is_empty()),
        ),
        None => (trimmed.to_string(), None),
    }
}

/// Token response of the Claude OAuth endpoints.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ClaudeTokenBundle {
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_in: Option<i64>,
    #[serde(default)]
    pub scope: Option<String>,
}

/// Exchanges an authorization code. The upstream requires the exact JSON field
/// order below and rejects a missing `state` with "Invalid request format".
pub async fn claude_exchange_code(
    client: &reqwest::Client,
    code: &str,
    code_verifier: &str,
    state: &str,
) -> Result<ClaudeTokenBundle, CanonicalError> {
    claude_exchange_code_at(client, CLAUDE_TOKEN_URL, code, code_verifier, state).await
}

pub async fn claude_exchange_code_at(
    client: &reqwest::Client,
    token_url: &str,
    code: &str,
    code_verifier: &str,
    state: &str,
) -> Result<ClaudeTokenBundle, CanonicalError> {
    let body = serde_json::json!({
        "grant_type": "authorization_code",
        "code": code,
        "redirect_uri": CLAUDE_REDIRECT_URI,
        "client_id": CLAUDE_OAUTH_CLIENT_ID,
        "code_verifier": code_verifier,
        "state": state,
    });
    let resp = client
        .post(token_url)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .json(&body)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|error| {
            CanonicalError::new(
                ErrorKind::UpstreamUnavailable,
                502,
                format!("交换 Claude OAuth 令牌请求失败: {error}"),
            )
        })?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            status.as_u16(),
            format!("Claude OAuth 令牌交换返回 {status}: {text}"),
        ));
    }
    let bundle: ClaudeTokenBundle = serde_json::from_str(&text).map_err(|error| {
        CanonicalError::codec(format!("Claude OAuth 响应解析失败: {error}"))
    })?;
    if bundle.access_token.trim().is_empty() {
        return Err(CanonicalError::bad_request(
            "Claude OAuth 响应未包含有效的 access_token",
        ));
    }
    Ok(bundle)
}

/// Refresh request for a Claude subscription token, with the CLI's JSON shape.
pub fn claude_refresh_request(
    client: &reqwest::Client,
    token_url: &str,
    refresh_token: &str,
    client_id: Option<&str>,
    scope: &str,
) -> reqwest::RequestBuilder {
    let client_id = client_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(CLAUDE_OAUTH_CLIENT_ID);
    client
        .post(token_url)
        .header("Accept", "application/json")
        .json(&serde_json::json!({
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
            "client_id": client_id,
            "scope": scope,
        }))
}

pub const GOOGLE_OAUTH_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthHeaderStyle {
    Bearer,
    AnthropicApiKey,
    GeminiApiKey,
    CustomHeader(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OAuthProvider {
    ChatGptCodex,
    Claude,
    Gemini,
    /// Google Antigravity (Cloud Code) subscription account.
    Antigravity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthTokenState {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at_epoch_secs: i64,
    #[serde(default)]
    pub account_id: Option<String>,
    pub token_url: String,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub plan_type: Option<String>,
    #[serde(default)]
    pub subscription_expires_at: Option<String>,
    /// Antigravity `cloudaicompanionProject`; required by every `v1internal` call.
    #[serde(default)]
    pub project_id: Option<String>,
    /// Pinned device OS for the Antigravity fingerprint (`darwin` / `linux` / `windows`).
    #[serde(default)]
    pub device_os: Option<String>,
    /// Pinned device arch for the Antigravity fingerprint (`arm64` / `amd64`).
    #[serde(default)]
    pub device_arch: Option<String>,
}

fn decode_base64url_bytes(input: &str) -> Option<Vec<u8>> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
        .map(|b| match b {
            b'+' => b'-',
            b'/' => b'_',
            other => other,
        })
        .collect();
    if clean.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity((clean.len() * 3) / 4);
    let mut acc: u32 = 0;
    let mut bits: u8 = 0;
    for b in clean {
        let idx = TABLE.iter().position(|&c| c == b)? as u32;
        acc = (acc << 6) | idx;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

/// Extracts `(chatgpt_account_id, email, chatgpt_plan_type)` from an OpenAI OAuth `id_token` or `access_token` JWT.
pub fn extract_openai_jwt_claims(jwt: &str) -> (Option<String>, Option<String>, Option<String>) {
    let mut parts = jwt.split('.');
    let _header = parts.next();
    let Some(payload_b64) = parts.next() else {
        return (None, None, None);
    };
    let Some(decoded) = decode_base64url_bytes(payload_b64) else {
        return (None, None, None);
    };
    let Ok(val) = serde_json::from_slice::<Value>(&decoded) else {
        return (None, None, None);
    };
    let auth_ns = val.get("https://api.openai.com/auth");
    let profile_ns = val.get("https://api.openai.com/profile");
    let account_id = auth_ns
        .and_then(|a| a.get("chatgpt_account_id"))
        .and_then(Value::as_str)
        .or_else(|| val.get("chatgpt_account_id").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let plan_type = auth_ns
        .and_then(|a| a.get("chatgpt_plan_type"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let email = val
        .get("email")
        .and_then(Value::as_str)
        .or_else(|| profile_ns.and_then(|p| p.get("email")).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (account_id, email, plan_type)
}

/// Extracts organization/personal org ID (`poid` / `org_id` / `organizations[0].id`) from an OpenAI OAuth JWT.
pub fn extract_openai_jwt_org_id(jwt: &str) -> Option<String> {
    let mut parts = jwt.split('.');
    let _header = parts.next();
    let payload_b64 = parts.next()?;
    let decoded = decode_base64url_bytes(payload_b64)?;
    let val = serde_json::from_slice::<Value>(&decoded).ok()?;
    let auth_ns = val.get("https://api.openai.com/auth");
    auth_ns
        .and_then(|a| a.get("poid"))
        .and_then(Value::as_str)
        .or_else(|| auth_ns.and_then(|a| a.get("org_id")).and_then(Value::as_str))
        .or_else(|| {
            auth_ns
                .and_then(|a| a.get("organizations"))
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|o| o.get("id"))
                .and_then(Value::as_str)
        })
        .or_else(|| val.get("org_id").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

impl OAuthTokenState {

    pub fn is_expiring(&self, now_epoch_secs: i64) -> bool {
        now_epoch_secs + REFRESH_SKEW_SECS >= self.expires_at_epoch_secs
    }

    /// Provider-aware variant used by the request path and the background
    /// refresher: OpenAI/Gemini/Antigravity keep a 3-minute window, Claude 5.
    pub fn is_expiring_for(&self, provider: OAuthProvider, now_epoch_secs: i64) -> bool {
        now_epoch_secs + provider_refresh_skew_secs(provider) >= self.expires_at_epoch_secs
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // Keep OAuth snapshots inline for existing credential consumers.
pub enum AccountCredential {
    ApiKey {
        key: String,
        #[serde(default)]
        header_style: Option<AuthHeaderStyle>,
    },
    #[serde(rename = "oauth")]
    OAuth {
        provider: OAuthProvider,
        state: OAuthTokenState,
    },
}

#[async_trait]
pub trait OAuthRefresher: Send + Sync {
    async fn refresh(
        &self,
        provider: OAuthProvider,
        current: &OAuthTokenState,
    ) -> Result<OAuthTokenState, CanonicalError>;

    async fn refresh_for_account(
        &self,
        _account_id: &str,
        provider: OAuthProvider,
        current: &OAuthTokenState,
    ) -> Result<OAuthTokenState, CanonicalError> {
        self.refresh(provider, current).await
    }
}

/// Standard HTTP OAuth2 refresh_token exchange supporting ChatGPT/Codex, Claude, and Gemini.
#[derive(Debug, Clone)]
pub struct HttpOAuthRefresher {
    client: reqwest::Client,
}

impl HttpOAuthRefresher {
    pub fn with_client(client: reqwest::Client) -> Self {
        Self { client }
    }
}

impl Default for HttpOAuthRefresher {
    fn default() -> Self {
        // Token endpoints are also provider traffic: use the same transport
        // identity defaults as every other upstream call.
        let identity = crate::transport::NetworkIdentity::new(
            crate::profile::ProfileKind::CodexCli,
            &crate::transport::DeviceProfile::default(),
        );
        Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(identity.user_agent)
                .connect_timeout(std::time::Duration::from_secs(15))
                .pool_idle_timeout(std::time::Duration::from_secs(90))
                .build()
                .expect("default OAuth HTTP client configuration"),
        }
    }
}

pub fn openai_refresh_request(
    client: &reqwest::Client,
    token_url: &str,
    refresh_token: &str,
    client_id: Option<&str>,
) -> reqwest::RequestBuilder {
    let client_id = client_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(CODEX_OAUTH_CLIENT_ID);
    let request = client.post(token_url).header("Accept", "application/json");
    if client_id == CODEX_OAUTH_CLIENT_ID {
        request.json(&serde_json::json!({
            "client_id": client_id,
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
        }))
    } else {
        request.form(&[
            ("client_id", client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", "openid profile email"),
        ])
    }
}

#[async_trait]
impl OAuthRefresher for HttpOAuthRefresher {
    async fn refresh(
        &self,
        provider: OAuthProvider,
        current: &OAuthTokenState,
    ) -> Result<OAuthTokenState, CanonicalError> {
        let resp = match provider {
            OAuthProvider::Claude => {
                let scope = claude_refresh_scope("");
                claude_refresh_request(
                    &self.client,
                    &current.token_url,
                    &current.refresh_token,
                    current.client_id.as_deref(),
                    &scope,
                )
                .timeout(std::time::Duration::from_secs(20))
                .send()
                .await
            }
            OAuthProvider::ChatGptCodex => {
                openai_refresh_request(
                    &self.client,
                    &current.token_url,
                    &current.refresh_token,
                    current.client_id.as_deref(),
                )
                .timeout(std::time::Duration::from_secs(20))
                .send()
                .await
            }
            OAuthProvider::Gemini => {
                let mut form = vec![
                    ("grant_type", "refresh_token".to_string()),
                    ("refresh_token", current.refresh_token.clone()),
                ];
                if let Some(cid) = &current.client_id {
                    form.push(("client_id", cid.clone()));
                }
                self.client
                    .post(&current.token_url)
                    .header("Accept", "application/json")
                    .form(&form)
                    .timeout(std::time::Duration::from_secs(20))
                    .send()
                    .await
            }
            OAuthProvider::Antigravity => {
                let (client_id, client_secret) = antigravity::oauth_client_credentials()?;
                let device = antigravity::resolve_device(
                    current.device_os.as_deref(),
                    current.device_arch.as_deref(),
                );
                self.client
                    .post(&current.token_url)
                    .header("Accept", "application/json")
                    .header("User-Agent", antigravity::user_agent(device))
                    .form(&[
                        ("grant_type", "refresh_token".to_string()),
                        ("client_id", client_id),
                        ("client_secret", client_secret),
                        ("refresh_token", current.refresh_token.clone()),
                    ])
                    .timeout(std::time::Duration::from_secs(20))
                    .send()
                    .await
            }
        }
        .map_err(|e| {
            CanonicalError::new(
                ErrorKind::UpstreamUnavailable,
                502,
                format!("OAuth refresh request failed for {provider:?}: {e}"),
            )
        })?;

        let status = resp.status();
        let body_text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            if provider == OAuthProvider::ChatGptCodex {
                return Err(classify_openai_refresh_error(status.as_u16(), &body_text));
            }
            let kind = if status.is_server_error() {
                ErrorKind::UpstreamUnavailable
            } else if status.as_u16() == 429 {
                ErrorKind::RateLimited
            } else {
                ErrorKind::UpstreamAuthExpired
            };
            return Err(CanonicalError::new(
                kind,
                status.as_u16(),
                format!("OAuth refresh rejected ({status}): {body_text}"),
            ));
        }

        let val: Value = serde_json::from_str(&body_text).map_err(|e| {
            CanonicalError::new(
                ErrorKind::UpstreamAuthExpired,
                502,
                format!("invalid OAuth token JSON: {e}"),
            )
        })?;

        let access_token = val
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|token| !token.trim().is_empty())
            .ok_or_else(|| {
                CanonicalError::new(
                    ErrorKind::UpstreamAuthExpired,
                    502,
                    "OAuth response missing access_token",
                )
            })?
            .to_string();

        let refresh_token = val
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|token| !token.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| current.refresh_token.clone());

        let expires_in = val.get("expires_in").and_then(Value::as_i64).unwrap_or(3600);
        let now = now_epoch_secs();
        let (jwt_acc, jwt_email, jwt_plan) = val
            .get("id_token")
            .and_then(Value::as_str)
            .map(extract_openai_jwt_claims)
            .unwrap_or((None, None, None));
        let (atk_acc, atk_email, atk_plan) = extract_openai_jwt_claims(&access_token);
        let next_account_id = val
            .get("account")
            .and_then(|a| a.get("uuid"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or(jwt_acc)
            .or(atk_acc)
            .or_else(|| current.account_id.clone());
        let next_email = val
            .get("account")
            .and_then(|a| a.get("email_address"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or(jwt_email)
            .or(atk_email)
            .or_else(|| current.email.clone());
        let next_plan = jwt_plan.or(atk_plan).or_else(|| current.plan_type.clone());

        let mut next = OAuthTokenState {
            access_token,
            refresh_token,
            expires_at_epoch_secs: now + expires_in,
            account_id: next_account_id,
            token_url: current.token_url.clone(),
            client_id: current.client_id.clone(),
            email: next_email,
            plan_type: next_plan,
            subscription_expires_at: current.subscription_expires_at.clone(),
            project_id: current.project_id.clone(),
            device_os: current.device_os.clone(),
            device_arch: current.device_arch.clone(),
        };
        if provider == OAuthProvider::Antigravity {
            let device = antigravity::resolve_device(
                next.device_os.as_deref(),
                next.device_arch.as_deref(),
            );
            if next.email.is_none() {
                next.email = antigravity::fetch_email(&self.client, &next.access_token).await;
            }
            if next.project_id.as_deref().unwrap_or("").trim().is_empty()
                && let Ok(discovery) =
                    antigravity::discover_project(&self.client, &next.access_token, device).await
            {
                next.project_id = Some(discovery.project_id);
                if next.plan_type.is_none() {
                    next.plan_type = discovery.plan_type;
                }
            }
            // LinkSyncx re-applies the privacy handshake after every refresh; a
            // sign-in elsewhere can turn telemetry back on.
            if let Some(project_id) = next
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            {
                let _ = antigravity::ensure_privacy(
                    &self.client,
                    &next.access_token,
                    project_id,
                    device,
                )
                .await;
            }
        }
        Ok(next)
    }
}

pub const OAUTH_REFRESH_REVOKED: &str = "oauth_refresh_revoked";

fn classify_openai_refresh_error(status: u16, body: &str) -> CanonicalError {
    let payload = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let known_code = |code: &str| matches!(
        code,
        "invalid_grant" | "refresh_token_reused" | "refresh_token_revoked"
            | "refresh_token_expired" | "token_revoked" | "token_invalidated"
    );
    let revoked = matches!(status, 400 | 401 | 403)
        && [payload["error"].as_str(), payload["error"]["code"].as_str(), payload["code"].as_str()]
            .into_iter().flatten().any(known_code);
    if revoked {
        return CanonicalError::new(
            ErrorKind::UpstreamAuthExpired,
            401,
            "OpenAI Refresh Token 已失效，请重新授权",
        ).with_upstream_meta(Some(OAUTH_REFRESH_REVOKED.into()), None, None);
    }
    let (kind, gateway_status) = if status == 429 {
        (ErrorKind::RateLimited, 429)
    } else {
        (ErrorKind::UpstreamUnavailable, 502)
    };
    CanonicalError::new(kind, gateway_status, format!("OpenAI OAuth 刷新失败（上游 HTTP {status}）"))
        .with_upstream_meta(Some("oauth_refresh_unavailable".into()), None, None)
}

pub struct OAuthRefreshUpdate {
    pub account_id: String,
    pub provider: OAuthProvider,
    pub revoked: bool,
    pub completed_at: chrono::DateTime<chrono::Utc>,
    revision: [u8; 32],
}

impl OAuthRefreshUpdate {
    pub fn matches(&self, credential: &AccountCredential) -> bool {
        matches!(credential, AccountCredential::OAuth { provider, state }
            if *provider == self.provider && oauth_revision(state) == self.revision)
    }
}

fn oauth_revision(state: &OAuthTokenState) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(state.access_token.len().to_le_bytes());
    hasher.update(&state.access_token);
    hasher.update(&state.refresh_token);
    hasher.finalize().into()
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct OAuthRefreshSnapshot {
    previous_revision: [u8; 32],
    state: OAuthTokenState,
}

/// Cross-replica OAuth refresh coordination. Every refresh attempt takes a
/// per-account lease, and the winning replica publishes the rotated token so
/// the others adopt it instead of rotating the same refresh token twice.
#[async_trait]
pub trait OAuthRefreshLock: Send + Sync {
    /// Takes the account's refresh lease; `Ok(None)` when another replica holds it.
    async fn try_acquire(&self, account_id: &str) -> Result<Option<String>, CanonicalError>;
    async fn release(&self, account_id: &str, owner: &str) -> Result<(), CanonicalError>;
    /// Token published by whichever replica refreshed last.
    async fn load_snapshot(
        &self,
        _account_id: &str,
    ) -> Result<Option<OAuthRefreshSnapshot>, CanonicalError> {
        Ok(None)
    }
    async fn store_snapshot(
        &self,
        _account_id: &str,
        _snapshot: &OAuthRefreshSnapshot,
    ) -> Result<(), CanonicalError> {
        Ok(())
    }
}

/// Durable storage for Codex token rotation, coordinated with site snapshots.
#[async_trait]
pub trait CodexRefreshStore: Send + Sync {
    fn snapshot_lock(&self) -> &tokio::sync::Mutex<()>;

    async fn load(&self, account_id: &str) -> Result<OAuthTokenState, CanonicalError>;

    /// Replaces only the credential revision used for this refresh.
    async fn save(
        &self,
        account_id: &str,
        previous: &OAuthTokenState,
        refreshed: &OAuthTokenState,
    ) -> Result<(), CanonicalError>;
}

pub struct CredentialManager {
    store: Arc<RwLock<HashMap<String, AccountCredential>>>,
    refresher: Arc<dyn OAuthRefresher>,
    sf: Singleflight<(String, OAuthProvider), OAuthTokenState, CanonicalError>,
    refresh_completed: Arc<Notify>,
    refresh_updates: Arc<Mutex<HashMap<String, OAuthRefreshUpdate>>>,
    refresh_lock: Arc<RwLock<Option<Arc<dyn OAuthRefreshLock>>>>,
    codex_refresh_store: Option<Arc<dyn CodexRefreshStore>>,
    pending_codex_refreshes: Arc<Mutex<HashMap<String, OAuthRefreshSnapshot>>>,
    refresh_gate: Arc<RwLock<()>>,
    stopping: Arc<AtomicBool>,
}

impl CredentialManager {
    pub fn new(refresher: Arc<dyn OAuthRefresher>) -> Self {
        Self {
            store: Arc::new(RwLock::new(HashMap::new())),
            refresher,
            sf: Singleflight::new(),
            refresh_completed: Arc::new(Notify::new()),
            refresh_updates: Arc::new(Mutex::new(HashMap::new())),
            refresh_lock: Arc::new(RwLock::new(None)),
            codex_refresh_store: None,
            pending_codex_refreshes: Default::default(),
            refresh_gate: Default::default(),
            stopping: Default::default(),
        }
    }

    pub fn with_codex_refresh_store(mut self, store: Arc<dyn CodexRefreshStore>) -> Self {
        self.codex_refresh_store = Some(store);
        self
    }

    pub async fn shutdown_refreshes(&self) {
        self.stopping.store(true, Ordering::Release);
        let _finished = self.refresh_gate.write().await;
    }

    /// Installs the cross-replica refresh lock (Redis lease + token snapshot).
    /// Without it refreshes are only coordinated inside this process.
    pub async fn set_refresh_lock(&self, lock: Arc<dyn OAuthRefreshLock>) {
        *self.refresh_lock.write().await = Some(lock);
    }

    pub async fn upsert(&self, account_id: impl Into<String>, cred: AccountCredential) {
        let account_id = account_id.into();
        let mut store = self.store.write().await;
        self.pending_codex_refreshes.lock().unwrap().remove(&account_id);
        store.insert(account_id, cred);
    }

    pub async fn get(&self, account_id: &str) -> Option<AccountCredential> {
        self.store.read().await.get(account_id).cloned()
    }

    /// In-memory OAuth accounts, used by the background token refresher:
    /// `(account_id, provider, expires_at_epoch_secs, has_refresh_token)`.
    pub async fn oauth_accounts(&self) -> Vec<(String, OAuthProvider, i64, bool)> {
        let store = self.store.read().await;
        let pending = self.pending_codex_refreshes.lock().unwrap();
        store
            .iter()
            .filter_map(|(account_id, credential)| match credential {
                AccountCredential::OAuth { provider, state } => Some((
                    account_id.clone(),
                    *provider,
                    if pending.contains_key(account_id) { 0 } else { state.expires_at_epoch_secs },
                    !state.refresh_token.trim().is_empty(),
                )),
                _ => None,
            })
            .collect()
    }

    /// Refreshes `account_id` once it comes within `window_secs` of expiry.
    /// Returns `true` when the access token actually changed.
    pub async fn refresh_if_due(
        &self,
        account_id: &str,
        window_secs: i64,
    ) -> Result<bool, CanonicalError> {
        let Some(AccountCredential::OAuth { provider, state }) = self.get(account_id).await else {
            return Ok(false);
        };
        if state.refresh_token.trim().is_empty()
            || (now_epoch_secs() + window_secs < state.expires_at_epoch_secs
                && !self.pending_codex_refreshes.lock().unwrap().contains_key(account_id))
        {
            return Ok(false);
        }
        let observed = state.access_token;
        let refreshed = self
            .refresh_oauth(account_id, provider, observed.clone(), true)
            .await?;
        Ok(refreshed.access_token != observed)
    }

    pub async fn update_oauth_metadata(
        &self,
        account_id: &str,
        provider: OAuthProvider,
        updated: &OAuthTokenState,
    ) {
        let mut store = self.store.write().await;
        if let Some(AccountCredential::OAuth { provider: current_provider, state }) = store.get_mut(account_id)
            && *current_provider == provider && state.access_token == updated.access_token
            && state.refresh_token == updated.refresh_token
        {
            *state = updated.clone();
        }
    }

    pub async fn snapshot_all(&self) -> HashMap<String, AccountCredential> {
        self.store.read().await.clone()
    }

    /// Resolves the pinned Antigravity project + device for one account.
    /// Returns `None` for non-Antigravity accounts or accounts without a project.
    pub async fn antigravity_context(
        &self,
        account_id: &str,
    ) -> Option<antigravity::AntigravityContext> {
        let store = self.store.read().await;
        let Some(AccountCredential::OAuth {
            provider: OAuthProvider::Antigravity,
            state,
        }) = store.get(account_id)
        else {
            return None;
        };
        antigravity::AntigravityContext::from_parts(
            state.project_id.as_deref(),
            state.device_os.as_deref(),
            state.device_arch.as_deref(),
        )
    }

    /// `true` when the account holds an Antigravity OAuth credential.
    pub async fn is_antigravity_account(&self, account_id: &str) -> bool {
        let store = self.store.read().await;
        matches!(
            store.get(account_id),
            Some(AccountCredential::OAuth {
                provider: OAuthProvider::Antigravity,
                ..
            })
        )
    }

    /// Stores the freshly discovered project id (and optional tier) on an account.
    /// The OAuth provider backing an account, if its credential is an OAuth one.
    pub async fn oauth_provider(&self, account_id: &str) -> Option<OAuthProvider> {
        match self.store.read().await.get(account_id) {
            Some(AccountCredential::OAuth { provider, .. }) => Some(*provider),
            _ => None,
        }
    }

    pub async fn set_antigravity_project(
        &self,
        account_id: &str,
        project_id: &str,
        plan_type: Option<&str>,
    ) {
        let mut store = self.store.write().await;
        let Some(AccountCredential::OAuth {
            provider: OAuthProvider::Antigravity,
            state,
        }) = store.get_mut(account_id)
        else {
            return;
        };
        let trimmed = project_id.trim();
        if !trimmed.is_empty() {
            state.project_id = Some(trimmed.to_string());
        }
        if let Some(plan_type) = plan_type.map(str::trim).filter(|value| !value.is_empty()) {
            state.plan_type = Some(plan_type.to_string());
        }
    }

    /// Pins the device used by the Antigravity fingerprint for one account.
    pub async fn set_antigravity_device(
        &self,
        account_id: &str,
        os: Option<&str>,
        arch: Option<&str>,
    ) {
        let device = antigravity::resolve_device(os, arch);
        let mut store = self.store.write().await;
        let Some(AccountCredential::OAuth {
            provider: OAuthProvider::Antigravity,
            state,
        }) = store.get_mut(account_id)
        else {
            return;
        };
        state.device_os = Some(device.os.to_string());
        state.device_arch = Some(device.arch.to_string());
    }

    pub async fn wait_for_refresh(&self) {
        self.refresh_completed.notified().await;
    }

    pub fn take_refresh_updates(&self) -> Vec<OAuthRefreshUpdate> {
        self.refresh_updates.lock().unwrap().drain().map(|(_, update)| update).collect()
    }

    pub async fn force_refresh(&self, account_id: &str) -> Result<OAuthTokenState, CanonicalError> {
        let cred = self.get(account_id).await.ok_or_else(|| {
            CanonicalError::bad_request(format!("未找到账号 '{account_id}' 的认证凭据"))
        })?;
        let AccountCredential::OAuth { provider, state } = cred else {
            return Err(CanonicalError::bad_request("该账号不是 OAuth 认证类型"));
        };
        self.refresh_oauth(account_id, provider, state.access_token, true).await
    }

    pub async fn refresh_after_unauthorized(
        &self,
        account_id: &str,
        rejected_access_token: &str,
    ) -> Result<bool, CanonicalError> {
        let Some(AccountCredential::OAuth { provider, .. }) = self.get(account_id).await else {
            return Ok(false);
        };
        self.refresh_oauth(account_id, provider, rejected_access_token.to_string(), true).await?;
        Ok(true)
    }

    async fn refresh_oauth(
        &self,
        account_id: &str,
        provider: OAuthProvider,
        observed_access_token: String,
        force: bool,
    ) -> Result<OAuthTokenState, CanonicalError> {
        let store = Arc::clone(&self.store);
        let refresher = Arc::clone(&self.refresher);
        let refresh_completed = Arc::clone(&self.refresh_completed);
        let refresh_updates = Arc::clone(&self.refresh_updates);
        let refresh_lock = self.refresh_lock.read().await.clone();
        let codex_store = self.codex_refresh_store.clone()
            .filter(|_| provider == OAuthProvider::ChatGptCodex);
        let pending_codex_refreshes = self.pending_codex_refreshes.clone();
        let refresh_gate = self.refresh_gate.clone();
        let stopping = self.stopping.clone();
        let account_id = account_id.to_string();
        self.sf
            .work((account_id.clone(), provider), move || async move {
                let _refreshing = refresh_gate.read().await;
                if stopping.load(Ordering::Acquire) {
                    return Err(CanonicalError::new(ErrorKind::UpstreamUnavailable, 503, "OAuth 刷新服务正在关闭"));
                }
                let Some(AccountCredential::OAuth { provider: current_provider, state }) =
                    store.read().await.get(&account_id).cloned()
                else {
                    return Err(CanonicalError::bad_request("OAuth 凭据已变更，请重试"));
                };
                if current_provider != provider {
                    return Err(CanonicalError::bad_request("OAuth 平台已变更，请重试"));
                }
                if state.access_token != observed_access_token
                    || (!force && !state.is_expiring_for(provider, now_epoch_secs()))
                {
                    return Ok(state);
                }
                if state.refresh_token.trim().is_empty() {
                    let mut error = CanonicalError::new(
                        ErrorKind::UpstreamAuthExpired,
                        401,
                        "该账号未保存 Refresh Token，请重新执行 OAuth 授权",
                    );
                    if provider == OAuthProvider::ChatGptCodex {
                        error.upstream_code = Some(OAUTH_REFRESH_REVOKED.into());
                        publish_refresh_update(&refresh_updates, &refresh_completed, &account_id, provider, &state, true);
                    }
                    return Err(error);
                }
                let owner = match refresh_lock.as_ref() {
                    Some(lock) => match take_refresh_lease(lock.as_ref(), &account_id, &state).await?
                    {
                        LeaseOutcome::Acquired(owner) => Some(owner),
                        LeaseOutcome::Adopted(snapshot) => {
                            if let Some(durable) = codex_store.as_deref()
                                && oauth_revision(&durable.load(&account_id).await?) != oauth_revision(&snapshot)
                            {
                                return Err(codex_refresh_storage_error());
                            }
                            let active = store_refreshed_oauth(
                                &store,
                                &account_id,
                                provider,
                                &state,
                                *snapshot,
                            )
                            .await?;
                            publish_refresh_update(&refresh_updates, &refresh_completed, &account_id, provider, &active, false);
                            return Ok(active);
                        }
                        LeaseOutcome::Busy => {
                            return Err(CanonicalError::new(
                                ErrorKind::UpstreamUnavailable,
                                503,
                                "OAuth token 正在其他实例刷新，请稍后重试",
                            ));
                        }
                    },
                    None => None,
                };
                let result = if let Some(durable) = codex_store.as_deref() {
                    refresh_codex_durably(
                        &store, refresher.as_ref(), refresh_lock.as_deref(), durable,
                        &pending_codex_refreshes, &account_id, &state,
                    ).await
                } else {
                    refresh_under_lease(&store, &refresher, refresh_lock.as_ref(), &account_id, provider, &state).await
                };
                match &result {
                    Ok(active) => publish_refresh_update(
                        &refresh_updates, &refresh_completed, &account_id, provider, active, false,
                    ),
                    Err(error) if error.upstream_code.as_deref() == Some(OAUTH_REFRESH_REVOKED) => {
                        publish_refresh_update(
                            &refresh_updates, &refresh_completed, &account_id, provider, &state, true,
                        );
                    }
                    Err(_) => {}
                }
                if let (Some(lock), Some(owner)) = (refresh_lock.as_ref(), owner.as_deref())
                    && let Err(error) = lock.release(&account_id, owner).await
                {
                    tracing::warn!(
                        account = %account_id,
                        "释放 OAuth 刷新锁失败: {}",
                        error.message
                    );
                }
                result
            })
            .await
    }

    pub async fn resolve_auth_headers(
        &self,
        account_id: &str,
        protocol: Protocol,
        force_refresh: bool,
    ) -> Result<Vec<(String, String)>, CanonicalError> {
        let cred = self
            .store
            .read()
            .await
            .get(account_id)
            .cloned()
            .ok_or_else(|| {
                CanonicalError::new(
                    ErrorKind::UpstreamAuthExpired,
                    401,
                    format!("credential not found for account '{account_id}'"),
                )
            })?;

        match cred {
            AccountCredential::ApiKey { key, header_style } => {
                let style = header_style.unwrap_or(match protocol {
                    Protocol::AnthropicMessages => AuthHeaderStyle::AnthropicApiKey,
                    Protocol::GeminiGenAi | Protocol::GeminiImage => AuthHeaderStyle::GeminiApiKey,
                    _ => AuthHeaderStyle::Bearer,
                });
                let pair = match style {
                    AuthHeaderStyle::Bearer => {
                        ("Authorization".to_string(), format!("Bearer {key}"))
                    }
                    AuthHeaderStyle::AnthropicApiKey => ("x-api-key".to_string(), key),
                    AuthHeaderStyle::GeminiApiKey => ("x-goog-api-key".to_string(), key),
                    AuthHeaderStyle::CustomHeader(h) => (h, key),
                };
                Ok(vec![pair])
            }
            AccountCredential::OAuth { provider, state } => {
                let now = now_epoch_secs();
                let access_only_and_valid = provider == OAuthProvider::ChatGptCodex
                    && state.refresh_token.trim().is_empty()
                    && !state.access_token.trim().is_empty()
                    && state.expires_at_epoch_secs > now;
                let active_state = if force_refresh || (!access_only_and_valid && state.is_expiring_for(provider, now)) {
                    let result = self.refresh_oauth(account_id, provider, state.access_token.clone(), force_refresh).await;
                    match result {
                        Ok(active) => active,
                        Err(error)
                            if !force_refresh && provider == OAuthProvider::ChatGptCodex
                                && state.expires_at_epoch_secs > now_epoch_secs()
                                && matches!(error.kind, ErrorKind::UpstreamUnavailable | ErrorKind::UpstreamTimeout | ErrorKind::RateLimited) =>
                        {
                            state
                        }
                        Err(error) => return Err(error),
                    }
                } else {
                    state
                };

                let mut headers = vec![(
                    "Authorization".to_string(),
                    format!("Bearer {}", active_state.access_token),
                )];
                if provider == OAuthProvider::ChatGptCodex
                    && let Some(acct) = active_state.account_id
                {
                    headers.push(("ChatGPT-Account-Id".to_string(), acct));
                }
                if provider == OAuthProvider::Claude {
                    // Subscription tokens are only accepted with the OAuth beta.
                    headers.push(("anthropic-beta".to_string(), "oauth-2025-04-20".to_string()));
                }
                Ok(headers)
            }
        }
    }
}

enum LeaseOutcome {
    Acquired(String),
    Adopted(Box<OAuthTokenState>),
    Busy,
}

/// Takes the refresh lease. When another replica holds it we first adopt the
/// token it published, then wait for the lease itself before giving up.
async fn take_refresh_lease(
    lock: &dyn OAuthRefreshLock,
    account_id: &str,
    state: &OAuthTokenState,
) -> Result<LeaseOutcome, CanonicalError> {
    if let Some(owner) = lock.try_acquire(account_id).await? {
        return Ok(LeaseOutcome::Acquired(owner));
    }
    if let Some(snapshot) = adoptable_snapshot(lock, account_id, state).await? {
        return Ok(LeaseOutcome::Adopted(Box::new(snapshot)));
    }
    for _ in 0..4 {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        if let Some(owner) = lock.try_acquire(account_id).await? {
            return Ok(LeaseOutcome::Acquired(owner));
        }
        if let Some(snapshot) = adoptable_snapshot(lock, account_id, state).await? {
            return Ok(LeaseOutcome::Adopted(Box::new(snapshot)));
        }
    }
    Ok(LeaseOutcome::Busy)
}

async fn adoptable_snapshot(
    lock: &dyn OAuthRefreshLock,
    account_id: &str,
    state: &OAuthTokenState,
) -> Result<Option<OAuthTokenState>, CanonicalError> {
    Ok(replacement_snapshot(lock, account_id, state).await?
        .filter(|candidate| candidate.expires_at_epoch_secs > now_epoch_secs()))
}

async fn replacement_snapshot(
    lock: &dyn OAuthRefreshLock,
    account_id: &str,
    state: &OAuthTokenState,
) -> Result<Option<OAuthTokenState>, CanonicalError> {
    let Some(snapshot) = lock.load_snapshot(account_id).await? else {
        return Ok(None);
    };
    let matches = snapshot.previous_revision == oauth_revision(state)
        && oauth_revision(&snapshot.state) != oauth_revision(state);
    Ok(matches.then_some(snapshot.state))
}

fn codex_refresh_storage_error() -> CanonicalError {
    CanonicalError::new(
        ErrorKind::UpstreamUnavailable, 503, "Codex OAuth 凭据保存状态暂不可用，请稍后重试",
    )
}

async fn refresh_codex_durably(
    store: &RwLock<HashMap<String, AccountCredential>>,
    refresher: &dyn OAuthRefresher,
    lock: Option<&dyn OAuthRefreshLock>,
    durable: &dyn CodexRefreshStore,
    pending: &Mutex<HashMap<String, OAuthRefreshSnapshot>>,
    account_id: &str,
    previous: &OAuthTokenState,
) -> Result<OAuthTokenState, CanonicalError> {
    let provider = OAuthProvider::ChatGptCodex;
    let revision = oauth_revision(previous);
    let database = durable.load(account_id).await?;
    let pending_state = pending.lock().unwrap().get(account_id)
        .filter(|snapshot| snapshot.previous_revision == revision)
        .map(|snapshot| snapshot.state.clone());
    let recovered = match (pending_state, lock) {
        (Some(state), _) => Some(state),
        (None, Some(lock)) => replacement_snapshot(lock, account_id, previous).await?,
        (None, None) => None,
    };
    let refreshed = if let Some(state) = recovered {
        state
    } else {
        if oauth_revision(&database) != revision {
            // A concurrent reauthorization may have changed local state before saving it.
            // Do not replay an old token or overwrite a credential that is still being saved.
            return Err(codex_refresh_storage_error());
        }
        match refresher.refresh_for_account(account_id, provider, previous).await {
            Ok(state) => state,
            Err(error) if error.upstream_code.as_deref() == Some(OAUTH_REFRESH_REVOKED) => {
                let _snapshot = durable.snapshot_lock().lock().await;
                let latest = durable.load(account_id).await?;
                if oauth_revision(&latest) == revision {
                    return Err(error);
                }
                return store_refreshed_oauth(store, account_id, provider, previous, latest).await;
            }
            Err(error) => return Err(error),
        }
    };
    let snapshot = OAuthRefreshSnapshot { previous_revision: revision, state: refreshed.clone() };

    let saved = {
        let _snapshot = durable.snapshot_lock().lock().await;
        let mut credentials = store.write().await;
        let Some(AccountCredential::OAuth { provider: OAuthProvider::ChatGptCodex, state }) =
            credentials.get_mut(account_id)
        else {
            return Err(CanonicalError::bad_request("OAuth 凭据已变更，请重试"));
        };
        if oauth_revision(state) != revision {
            return Ok(state.clone());
        }
        let result = if oauth_revision(&database) != oauth_revision(&refreshed) {
            if oauth_revision(&database) != revision {
                return Err(codex_refresh_storage_error());
            }
            // Keep the provider's result for retry if PostgreSQL is briefly unavailable.
            // A save failure must never cause another exchange with the consumed token.
            pending.lock().unwrap().insert(account_id.into(), snapshot.clone());
            durable.save(account_id, previous, &refreshed).await
        } else {
            Ok(())
        };
        if result.is_ok() {
            *state = refreshed.clone();
            pending.lock().unwrap().remove(account_id);
        }
        result
    };

    // Backup for a restart after a failed DB save. A lock waiter may only use
    // this snapshot after verifying the matching revision is already durable.
    if let Some(lock) = lock
        && let Err(error) = lock.store_snapshot(account_id, &snapshot).await
    {
        tracing::warn!(account = %account_id, "发布 OAuth token 快照失败: {}", error.message);
    }
    saved?;
    Ok(refreshed)
}

/// Performs the refresh while holding the lease, then publishes the result.
async fn refresh_under_lease(
    store: &Arc<RwLock<HashMap<String, AccountCredential>>>,
    refresher: &Arc<dyn OAuthRefresher>,
    lock: Option<&Arc<dyn OAuthRefreshLock>>,
    account_id: &str,
    provider: OAuthProvider,
    state: &OAuthTokenState,
) -> Result<OAuthTokenState, CanonicalError> {
    if let Some(lock) = lock
        && let Some(snapshot) = adoptable_snapshot(lock.as_ref(), account_id, state).await?
    {
        return store_refreshed_oauth(store, account_id, provider, state, snapshot).await;
    }
    let refreshed = match refresher.refresh_for_account(account_id, provider, state).await {
        Ok(refreshed) => refreshed,
        Err(error) => {
            // The refresh token may already have been rotated by another replica
            // between our lease and the provider call.
            if (error.upstream_code.as_deref() == Some(OAUTH_REFRESH_REVOKED)
                || error.message.contains("invalid_grant"))
                && let Some(lock) = lock
                && let Some(snapshot) = adoptable_snapshot(lock.as_ref(), account_id, state).await?
            {
                return store_refreshed_oauth(store, account_id, provider, state, snapshot).await;
            }
            return Err(error);
        }
    };
    let active = store_refreshed_oauth(store, account_id, provider, state, refreshed).await?;
    if let Some(lock) = lock {
        let snapshot = OAuthRefreshSnapshot {
            previous_revision: oauth_revision(state),
            state: active.clone(),
        };
        if let Err(error) = lock.store_snapshot(account_id, &snapshot).await {
            tracing::warn!(account = %account_id, "发布 OAuth token 快照失败: {}", error.message);
        }
    }
    Ok(active)
}

fn publish_refresh_update(
    updates: &Mutex<HashMap<String, OAuthRefreshUpdate>>,
    notify: &Notify,
    account_id: &str,
    provider: OAuthProvider,
    state: &OAuthTokenState,
    revoked: bool,
) {
    updates.lock().unwrap().insert(account_id.into(), OAuthRefreshUpdate {
        account_id: account_id.into(),
        provider,
        revoked,
        completed_at: chrono::Utc::now(),
        revision: oauth_revision(state),
    });
    notify.notify_one();
}

async fn store_refreshed_oauth(
    store: &RwLock<HashMap<String, AccountCredential>>,
    account_id: &str,
    provider: OAuthProvider,
    previous: &OAuthTokenState,
    refreshed: OAuthTokenState,
) -> Result<OAuthTokenState, CanonicalError> {
    let mut store = store.write().await;
    let Some(AccountCredential::OAuth { provider: current_provider, state }) = store.get_mut(account_id) else {
        return Err(CanonicalError::bad_request("OAuth 凭据已变更，请重试"));
    };
    if *current_provider != provider {
        return Err(CanonicalError::bad_request("OAuth 平台已变更，请重试"));
    }
    if state.access_token == previous.access_token && state.refresh_token == previous.refresh_token {
        *state = refreshed;
    }
    Ok(state.clone())
}

fn percent_encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn hex_val(byte: u8) -> Result<u8, ()> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(()),
    }
}

fn decode_percent_utf8(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Ok(high), Ok(low)) = (hex_val(bytes[index + 1]), hex_val(bytes[index + 2]))
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        if bytes[index] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[index]);
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn oauth_state(expires_in: i64) -> OAuthTokenState {
        OAuthTokenState {
            access_token: "tok".into(),
            refresh_token: "ref".into(),
            expires_at_epoch_secs: now_epoch_secs() + expires_in,
            account_id: None,
            token_url: "https://auth.openai.com/oauth/token".into(),
            client_id: None,
            email: None,
            plan_type: None,
            subscription_expires_at: None,
            project_id: None,
            device_os: None,
            device_arch: None,
        }
    }

    #[test]
    fn provider_skews_match_linksyncx() {
        assert_eq!(provider_refresh_skew_secs(OAuthProvider::ChatGptCodex), 180);
        assert_eq!(provider_refresh_skew_secs(OAuthProvider::Claude), 300);
        assert_eq!(provider_refresh_skew_secs(OAuthProvider::Gemini), 180);
        assert_eq!(provider_refresh_skew_secs(OAuthProvider::Antigravity), 180);

        let state = oauth_state(0);
        let expires_at = state.expires_at_epoch_secs;
        assert!(state.is_expiring_for(OAuthProvider::ChatGptCodex, expires_at - 180));
        assert!(!state.is_expiring_for(OAuthProvider::ChatGptCodex, expires_at - 181));
        assert!(state.is_expiring_for(OAuthProvider::Claude, expires_at - 300));
    }

    struct MockRefreshLock {
        held: std::sync::atomic::AtomicBool,
        snapshot: std::sync::Mutex<Option<OAuthRefreshSnapshot>>,
    }

    impl MockRefreshLock {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                held: std::sync::atomic::AtomicBool::new(false),
                snapshot: std::sync::Mutex::new(None),
            })
        }
    }

    #[async_trait]
    impl OAuthRefreshLock for MockRefreshLock {
        async fn try_acquire(&self, _account_id: &str) -> Result<Option<String>, CanonicalError> {
            if self.held.swap(true, Ordering::SeqCst) {
                return Ok(None);
            }
            Ok(Some("owner".into()))
        }

        async fn release(&self, _account_id: &str, _owner: &str) -> Result<(), CanonicalError> {
            self.held.store(false, Ordering::SeqCst);
            Ok(())
        }

        async fn load_snapshot(
            &self,
            _account_id: &str,
        ) -> Result<Option<OAuthRefreshSnapshot>, CanonicalError> {
            Ok(self.snapshot.lock().unwrap().clone())
        }

        async fn store_snapshot(
            &self,
            _account_id: &str,
            snapshot: &OAuthRefreshSnapshot,
        ) -> Result<(), CanonicalError> {
            *self.snapshot.lock().unwrap() = Some(snapshot.clone());
            Ok(())
        }
    }

    struct MockCodexStore {
        snapshot_lock: tokio::sync::Mutex<()>,
        credential: Mutex<OAuthTokenState>,
        reject_save: AtomicBool,
        refresh_lock: Arc<MockRefreshLock>,
    }

    #[async_trait]
    impl CodexRefreshStore for MockCodexStore {
        fn snapshot_lock(&self) -> &tokio::sync::Mutex<()> {
            &self.snapshot_lock
        }

        async fn load(&self, _: &str) -> Result<OAuthTokenState, CanonicalError> {
            Ok(self.credential.lock().unwrap().clone())
        }

        async fn save(&self, _: &str, previous: &OAuthTokenState, refreshed: &OAuthTokenState)
            -> Result<(), CanonicalError>
        {
            assert!(self.refresh_lock.held.load(Ordering::SeqCst));
            let mut current = self.credential.lock().unwrap();
            assert_eq!(oauth_revision(&current), oauth_revision(previous));
            if self.reject_save.load(Ordering::SeqCst) {
                return Err(codex_refresh_storage_error());
            }
            *current = refreshed.clone();
            Ok(())
        }
    }

    #[tokio::test]
    async fn idle_codex_refresh_recovers_unsaved_rotation_after_restart() {
        let previous = oauth_state(60);
        let lease = MockRefreshLock::new();
        let durable = Arc::new(MockCodexStore {
            snapshot_lock: Default::default(),
            credential: Mutex::new(previous.clone()),
            reject_save: AtomicBool::new(true),
            refresh_lock: lease.clone(),
        });
        let calls = Arc::new(AtomicUsize::new(0));
        let new_manager = || CredentialManager::new(Arc::new(MockRefresher { calls: calls.clone(), gate: None }))
            .with_codex_refresh_store(durable.clone());

        let credential = AccountCredential::OAuth {
            provider: OAuthProvider::ChatGptCodex,
            state: previous.clone(),
        };
        let manager = new_manager();
        manager.set_refresh_lock(lease.clone()).await;
        manager.upsert("codex", credential.clone()).await;
        assert!(manager.refresh_if_due("codex", 300).await.is_err());
        assert_eq!(oauth_revision(&durable.load("codex").await.unwrap()), oauth_revision(&previous));
        assert!(manager.take_refresh_updates().is_empty());
        assert!(!lease.held.load(Ordering::SeqCst));
        drop(manager);

        durable.reject_save.store(false, Ordering::SeqCst);
        let restarted = new_manager();
        restarted.set_refresh_lock(lease).await;
        restarted.upsert("codex", credential).await;
        assert!(restarted.refresh_if_due("codex", 300).await.unwrap());
        let active = restarted.get("codex").await.unwrap();
        let AccountCredential::OAuth { state, .. } = &active else { panic!("missing OAuth credential") };
        assert_eq!(oauth_revision(&durable.load("codex").await.unwrap()), oauth_revision(state));
        assert!(restarted.take_refresh_updates()[0].matches(&active));
        assert!(!restarted.refresh_if_due("codex", 300).await.unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn refresh_publishes_the_rotated_token_snapshot() {
        let calls = Arc::new(AtomicUsize::new(0));
        let lock = MockRefreshLock::new();
        let mgr = Arc::new(CredentialManager::new(Arc::new(MockRefresher {
            calls: calls.clone(),
            gate: None,
        })));
        mgr.set_refresh_lock(lock.clone()).await;
        mgr.upsert(
            "codex_lock",
            AccountCredential::OAuth {
                provider: OAuthProvider::ChatGptCodex,
                state: oauth_state(60),
            },
        )
        .await;

        assert!(mgr.refresh_if_due("codex_lock", 300).await.unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let snapshot = lock.snapshot.lock().unwrap().clone().expect("snapshot");
        assert_eq!(snapshot.state.access_token, "new_chatgpt_access_token");
        assert!(!lock.held.load(Ordering::SeqCst), "lease released");
    }

    #[tokio::test]
    async fn refresh_adopts_a_peer_snapshot_instead_of_rotating() {
        let calls = Arc::new(AtomicUsize::new(0));
        let lock = MockRefreshLock::new();
        lock.held.store(true, Ordering::SeqCst);
        let mut peer = oauth_state(3000);
        peer.access_token = "peer_token".into();
        let current = oauth_state(60);
        *lock.snapshot.lock().unwrap() = Some(OAuthRefreshSnapshot {
            previous_revision: oauth_revision(&current),
            state: peer,
        });

        let mut reauthorized = current.clone();
        reauthorized.refresh_token = "reauthorized_refresh_token".into();
        assert!(
            adoptable_snapshot(lock.as_ref(), "codex_peer", &reauthorized)
                .await
                .unwrap()
                .is_none()
        );

        let mgr = Arc::new(CredentialManager::new(Arc::new(MockRefresher {
            calls: calls.clone(),
            gate: None,
        })));
        mgr.set_refresh_lock(lock.clone()).await;
        mgr.upsert(
            "codex_peer",
            AccountCredential::OAuth {
                provider: OAuthProvider::ChatGptCodex,
                state: current,
            },
        )
        .await;

        assert!(mgr.refresh_if_due("codex_peer", 300).await.unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 0, "must not rotate a peer's token");
        let Some(AccountCredential::OAuth { state, .. }) = mgr.get("codex_peer").await else {
            panic!("credential missing");
        };
        assert_eq!(state.access_token, "peer_token");
    }

    #[tokio::test]
    async fn refresh_reports_busy_when_a_peer_holds_the_lease() {
        let calls = Arc::new(AtomicUsize::new(0));
        let lock = MockRefreshLock::new();
        lock.held.store(true, Ordering::SeqCst);
        let mgr = Arc::new(CredentialManager::new(Arc::new(MockRefresher {
            calls: calls.clone(),
            gate: None,
        })));
        mgr.set_refresh_lock(lock.clone()).await;
        mgr.upsert(
            "codex_busy",
            AccountCredential::OAuth {
                provider: OAuthProvider::ChatGptCodex,
                state: oauth_state(60),
            },
        )
        .await;

        let error = mgr.refresh_if_due("codex_busy", 300).await.unwrap_err();
        assert_eq!(error.http_status, 503);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn background_refresh_waits_for_the_five_minute_window() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mgr = Arc::new(CredentialManager::new(Arc::new(MockRefresher {
            calls: calls.clone(),
            gate: None,
        })));
        mgr.upsert(
            "codex_fresh",
            AccountCredential::OAuth {
                provider: OAuthProvider::ChatGptCodex,
                state: oauth_state(600),
            },
        )
        .await;
        assert!(!mgr.refresh_if_due("codex_fresh", 300).await.unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        mgr.upsert(
            "codex_due",
            AccountCredential::OAuth {
                provider: OAuthProvider::ChatGptCodex,
                state: oauth_state(200),
            },
        )
        .await;
        assert!(mgr.refresh_if_due("codex_due", 300).await.unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let accounts = mgr.oauth_accounts().await;
        assert!(accounts.iter().any(|(id, _, _, has_refresh)| id == "codex_due" && *has_refresh));
    }

    #[tokio::test]
    async fn background_refresh_skips_accounts_without_refresh_token() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mgr = Arc::new(CredentialManager::new(Arc::new(MockRefresher {
            calls: calls.clone(),
            gate: None,
        })));
        let mut state = oauth_state(10);
        state.refresh_token = String::new();
        mgr.upsert(
            "codex_empty",
            AccountCredential::OAuth { provider: OAuthProvider::ChatGptCodex, state },
        )
        .await;
        assert!(!mgr.refresh_if_due("codex_empty", 300).await.unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    struct MockRefresher {
        calls: Arc<AtomicUsize>,
        gate: Option<Arc<tokio::sync::Notify>>,
    }

    #[tokio::test]
    async fn revoked_refresh_is_reported_for_the_current_credential_only() {
        struct FailedRefresh { status: u16, response: &'static str }

        #[async_trait]
        impl OAuthRefresher for FailedRefresh {
            async fn refresh(&self, _: OAuthProvider, _: &OAuthTokenState) -> Result<OAuthTokenState, CanonicalError> {
                Err(classify_openai_refresh_error(self.status, self.response))
            }
        }

        for (status, response, revoked) in [
            (400, r#"{"error":"invalid_grant"}"#, true),
            (401, r#"{"error":{"code":"refresh_token_reused"}}"#, true),
            (429, r#"{"error":"rate_limit_exceeded"}"#, false),
            (503, r#"{"error":"invalid_grant"}"#, false),
        ] {
            let manager = CredentialManager::new(Arc::new(FailedRefresh { status, response }));
            let old = AccountCredential::OAuth {
                provider: OAuthProvider::ChatGptCodex,
                state: oauth_state(60),
            };
            manager.upsert("codex", old.clone()).await;
            let auth = manager.resolve_auth_headers("codex", Protocol::OpenAiResponses, false).await;
            let updates = manager.take_refresh_updates();
            if revoked {
                assert_eq!(auth.unwrap_err().upstream_code.as_deref(), Some(OAUTH_REFRESH_REVOKED));
                assert_eq!(updates.len(), 1);
                assert!(updates[0].revoked && updates[0].matches(&old));
                let AccountCredential::OAuth { provider, mut state } = old else { unreachable!() };
                state.refresh_token = "replacement".to_owned();
                assert!(!updates[0].matches(&AccountCredential::OAuth { provider, state }));
            } else {
                assert!(auth.is_ok(), "a still-valid access token can survive a transient failure");
                assert!(updates.is_empty());
            }
        }
    }

    #[async_trait]
    impl OAuthRefresher for MockRefresher {
        async fn refresh(
            &self,
            _provider: OAuthProvider,
            current: &OAuthTokenState,
        ) -> Result<OAuthTokenState, CanonicalError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(gate) = &self.gate {
                gate.notified().await;
            } else {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            Ok(OAuthTokenState {
                access_token: "new_chatgpt_access_token".into(),
                refresh_token: "new_refresh_token".into(),
                expires_at_epoch_secs: now_epoch_secs() + 3600,
                account_id: current.account_id.clone(),
                token_url: current.token_url.clone(),
                client_id: current.client_id.clone(),
                email: current.email.clone(),
                plan_type: current.plan_type.clone(),
                subscription_expires_at: current.subscription_expires_at.clone(),
                project_id: current.project_id.clone(),
                device_os: current.device_os.clone(),
                device_arch: current.device_arch.clone(),
            })
        }
    }

    #[test]
    fn claude_authorization_url_carries_the_cli_parameters() {
        let url = claude_authorization_url("st-1", "ch-1");
        assert!(url.starts_with(CLAUDE_AUTHORIZE_URL));
        for needle in [
            "response_type=code",
            "client_id=9d1c250a-e61b-44d9-88ed-5944d1962f5e",
            "redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback",
            "state=st-1",
            "code_challenge=ch-1",
            "code_challenge_method=S256",
        ] {
            assert!(url.contains(needle), "missing {needle} in {url}");
        }
        assert!(url.contains("org%3Acreate_api_key"));
        assert!(!url.contains("org:create_api_key "));
    }

    #[test]
    fn claude_refresh_scope_keeps_granted_project_scopes_only() {
        assert_eq!(claude_refresh_scope(""), CLAUDE_REFRESH_SCOPES);
        let with_projects = claude_refresh_scope("user:profile user:projects:read user:projects:write");
        assert!(with_projects.contains("user:projects:read"));
        assert!(with_projects.contains("user:projects:write"));
        assert!(!with_projects.contains("user:profile user:profile"));
        assert!(!claude_refresh_scope("user:inference").contains("user:projects"));
    }

    #[test]
    fn claude_callback_paste_accepts_hash_url_and_bare_query() {
        assert_eq!(
            parse_claude_authorization_code("abc#st-9"),
            ("abc".to_string(), Some("st-9".to_string()))
        );
        assert_eq!(
            parse_claude_authorization_code(
                "https://platform.claude.com/oauth/code/callback?code=abc&state=st-9"
            ),
            ("abc".to_string(), Some("st-9".to_string()))
        );
        assert_eq!(
            parse_claude_authorization_code("  plain-code  "),
            ("plain-code".to_string(), None)
        );
        assert_eq!(parse_claude_authorization_code(""), (String::new(), None));
    }

    #[tokio::test]
    async fn claude_exchange_sends_the_cli_json_body_including_state() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = vec![0u8; 4096];
            let read = socket.read(&mut buffer).await.unwrap();
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let body = request.split("\r\n\r\n").nth(1).unwrap_or_default().to_string();
            let value: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(value["grant_type"], "authorization_code");
            assert_eq!(value["redirect_uri"], CLAUDE_REDIRECT_URI);
            assert_eq!(value["client_id"], CLAUDE_OAUTH_CLIENT_ID);
            assert_eq!(value["code_verifier"], "verifier-1");
            // The upstream answers 400 when `state` is missing.
            assert_eq!(value["state"], "state-1");
            let payload = r#"{"access_token":"at-1","refresh_token":"rt-1","expires_in":3600,"scope":"user:inference"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        });

        let client = reqwest::Client::new();
        let bundle = claude_exchange_code_at(
            &client,
            &format!("http://{addr}/v1/oauth/token"),
            "code-1",
            "verifier-1",
            "state-1",
        )
        .await
        .unwrap();
        assert_eq!(bundle.access_token, "at-1");
        assert_eq!(bundle.refresh_token.as_deref(), Some("rt-1"));
        assert_eq!(bundle.expires_in, Some(3600));
        server.await.unwrap();
    }

    #[test]
    fn openai_refresh_uses_json_for_codex_and_form_for_custom_client() {
        let client = reqwest::Client::new();
        let url = "https://example.com/oauth/token";
        let codex = openai_refresh_request(&client, url, "example-token", None)
            .build()
            .unwrap();
        assert_eq!(codex.headers()["content-type"], "application/json");
        let payload: Value = serde_json::from_slice(codex.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(payload, serde_json::json!({
            "client_id": CODEX_OAUTH_CLIENT_ID,
            "grant_type": "refresh_token",
            "refresh_token": "example-token",
        }));

        let custom = openai_refresh_request(&client, url, "example-token", Some("custom"))
            .build()
            .unwrap();
        assert_eq!(custom.headers()["content-type"], "application/x-www-form-urlencoded");
        let payload = std::str::from_utf8(custom.body().unwrap().as_bytes().unwrap()).unwrap();
        assert!(payload.split('&').any(|field| field == "client_id=custom"));
        assert!(payload.split('&').any(|field| field == "scope=openid+profile+email"));
    }

    #[tokio::test]
    async fn concurrent_expired_oauth_refreshes_once_and_injects_chatgpt_account_id() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mgr = Arc::new(CredentialManager::new(Arc::new(MockRefresher {
            calls: calls.clone(),
            gate: None,
        })));

        mgr.upsert(
            "codex_1",
            AccountCredential::OAuth {
                provider: OAuthProvider::ChatGptCodex,
                state: OAuthTokenState {
                    access_token: "expired_tok".into(),
                    refresh_token: "ref_tok".into(),
                    expires_at_epoch_secs: now_epoch_secs() - 10,
                    account_id: Some("org_codex_99".into()),
                    token_url: "https://auth.openai.com/oauth/token".into(),
                    client_id: None,
                    email: None,
                    plan_type: None,
                    subscription_expires_at: None,
                    project_id: None,
                    device_os: None,
                    device_arch: None,
                },
            },
        )
        .await;

        let mut tasks = Vec::new();
        for _ in 0..20 {
            let m = mgr.clone();
            tasks.push(tokio::spawn(async move {
                m.resolve_auth_headers("codex_1", Protocol::OpenAiResponses, false)
                    .await
                    .unwrap()
            }));
        }

        for t in tasks {
            let hdrs = t.await.unwrap();
            assert!(hdrs.contains(&(
                "Authorization".to_string(),
                "Bearer new_chatgpt_access_token".to_string()
            )));
            assert!(hdrs.contains(&(
                "ChatGPT-Account-Id".to_string(),
                "org_codex_99".to_string()
            )));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn interrupted_manual_refresh_still_updates_credential_for_http_retry() {
        let calls = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());
        let mgr = Arc::new(CredentialManager::new(Arc::new(MockRefresher {
            calls: calls.clone(),
            gate: Some(gate.clone()),
        })));
        mgr.upsert(
            "codex",
            AccountCredential::OAuth {
                provider: OAuthProvider::ChatGptCodex,
                state: OAuthTokenState {
                    access_token: "old".into(),
                    refresh_token: "old-refresh".into(),
                    expires_at_epoch_secs: now_epoch_secs() + 600,
                    account_id: None,
                    token_url: "https://example.com/oauth/token".into(),
                    client_id: None,
                    email: None,
                    plan_type: None,
                    subscription_expires_at: None,
                    project_id: None,
                    device_os: None,
                    device_arch: None,
                },
            },
        )
        .await;

        let manual = tokio::spawn({
            let mgr = Arc::clone(&mgr);
            async move { mgr.force_refresh("codex").await }
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while calls.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        manual.abort();
        assert!(manual.await.unwrap_err().is_cancelled());
        gate.notify_one();

        assert!(tokio::time::timeout(
            std::time::Duration::from_secs(2),
            mgr.refresh_after_unauthorized("codex", "old"),
        ).await.unwrap().unwrap());
        assert!(mgr.refresh_after_unauthorized("codex", "old").await.unwrap());
        let Some(AccountCredential::OAuth { state, .. }) = mgr.get("codex").await else {
            panic!("OAuth credential is missing");
        };
        assert_eq!(state.refresh_token, "new_refresh_token");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
