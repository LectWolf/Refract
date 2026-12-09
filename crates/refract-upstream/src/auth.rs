use std::{
    collections::HashMap,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use refract_ir::{CanonicalError, ErrorKind, Protocol};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::RwLock;

use crate::singleflight::Singleflight;

const REFRESH_SKEW_SECS: i64 = 120;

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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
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
}

/// Standard HTTP OAuth2 refresh_token exchange supporting ChatGPT/Codex, Claude, and Gemini.
#[derive(Debug, Clone)]
pub struct HttpOAuthRefresher {
    client: reqwest::Client,
}

impl Default for HttpOAuthRefresher {
    fn default() -> Self {
        Self {
            client: reqwest::Client::new(),
        }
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
                let mut body = serde_json::Map::new();
                body.insert("grant_type".into(), Value::String("refresh_token".into()));
                body.insert(
                    "refresh_token".into(),
                    Value::String(current.refresh_token.clone()),
                );
                body.insert(
                    "client_id".into(),
                    Value::String(
                        current
                            .client_id
                            .clone()
                            .unwrap_or_else(|| "9d1c250a-e61b-44d9-88ed-5944d1962f5e".into()),
                    ),
                );
                body.insert(
                    "scope".into(),
                    Value::String(
                        "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins".into(),
                    ),
                );
                self.client
                    .post(&current.token_url)
                    .header("Accept", "application/json")
                    .json(&Value::Object(body))
                    .send()
                    .await
            }
            OAuthProvider::ChatGptCodex | OAuthProvider::Gemini => {
                let mut form = vec![
                    ("grant_type", "refresh_token".to_string()),
                    ("refresh_token", current.refresh_token.clone()),
                ];
                if let Some(cid) = &current.client_id {
                    form.push(("client_id", cid.clone()));
                }
                let mut req = self
                    .client
                    .post(&current.token_url)
                    .header("Accept", "application/json");
                if provider == OAuthProvider::ChatGptCodex {
                    req = req
                        .header("User-Agent", crate::profile::current_codex_user_agent())
                        .header("Originator", crate::profile::CODEX_ORIGINATOR);
                }
                req.form(&form).send().await
            }
        }
        .map_err(|e| {
            CanonicalError::new(
                ErrorKind::UpstreamAuthExpired,
                401,
                format!("OAuth refresh request failed for {provider:?}: {e}"),
            )
        })?;

        let status = resp.status();
        let body_text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(CanonicalError::new(
                ErrorKind::UpstreamAuthExpired,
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

        Ok(OAuthTokenState {
            access_token,
            refresh_token,
            expires_at_epoch_secs: now + expires_in,
            account_id: next_account_id,
            token_url: current.token_url.clone(),
            client_id: current.client_id.clone(),
            email: next_email,
            plan_type: next_plan,
            subscription_expires_at: current.subscription_expires_at.clone(),
        })
    }
}

/// Manages per-account credentials and deduplicates concurrent OAuth refreshes via Singleflight.
pub struct CredentialManager {
    store: Arc<RwLock<HashMap<String, AccountCredential>>>,
    refresher: Arc<dyn OAuthRefresher>,
    sf: Singleflight<String, OAuthTokenState, CanonicalError>,
}

impl CredentialManager {
    pub fn new(refresher: Arc<dyn OAuthRefresher>) -> Self {
        Self {
            store: Arc::new(RwLock::new(HashMap::new())),
            refresher,
            sf: Singleflight::new(),
        }
    }

    pub async fn upsert(&self, account_id: impl Into<String>, cred: AccountCredential) {
        self.store.write().await.insert(account_id.into(), cred);
    }

    pub async fn get(&self, account_id: &str) -> Option<AccountCredential> {
        self.store.read().await.get(account_id).cloned()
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

    pub async fn force_refresh(&self, account_id: &str) -> Result<OAuthTokenState, CanonicalError> {
        let cred = self.get(account_id).await.ok_or_else(|| {
            CanonicalError::bad_request(format!("未找到账号 '{account_id}' 的认证凭据"))
        })?;
        let AccountCredential::OAuth { provider, state } = cred else {
            return Err(CanonicalError::bad_request("该账号不是 OAuth 认证类型"));
        };
        if state.refresh_token.trim().is_empty() {
            return Err(CanonicalError::bad_request("该账号未保存 Refresh Token，请重新执行 OAuth 授权"));
        }
        let store_c = self.store.clone();
        let refresher_c = self.refresher.clone();
        let acc_id = account_id.to_string();
        self.sf
            .work(format!("force:{acc_id}"), move || async move {
                let refreshed = refresher_c.refresh(provider, &state).await?;
                store_refreshed_oauth(&store_c, &acc_id, provider, &state, refreshed).await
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
                let active_state = if force_refresh || state.is_expiring(now) {
                    let store_c = self.store.clone();
                    let refresher_c = self.refresher.clone();
                    let acc_id = account_id.to_string();
                    self.sf
                        .work(acc_id.clone(), move || async move {
                            // Re-read inside leader in case an earlier refresh already updated it.
                            let Some(AccountCredential::OAuth { provider, state: latest }) = store_c.read().await.get(&acc_id).cloned() else {
                                return Err(CanonicalError::bad_request("OAuth 凭据已变更，请重试"));
                            };
                            if !force_refresh && !latest.is_expiring(now_epoch_secs()) {
                                return Ok(latest);
                            }
                            let refreshed = refresher_c.refresh(provider, &latest).await?;
                            store_refreshed_oauth(&store_c, &acc_id, provider, &latest, refreshed).await
                        })
                        .await?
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
                Ok(headers)
            }
        }
    }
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

    struct MockRefresher {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl OAuthRefresher for MockRefresher {
        async fn refresh(
            &self,
            _provider: OAuthProvider,
            current: &OAuthTokenState,
        ) -> Result<OAuthTokenState, CanonicalError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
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
            })
        }
    }

    #[tokio::test]
    async fn concurrent_expired_oauth_refreshes_once_and_injects_chatgpt_account_id() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mgr = Arc::new(CredentialManager::new(Arc::new(MockRefresher {
            calls: calls.clone(),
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
}
