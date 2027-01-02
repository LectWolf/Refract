use std::{
    collections::{HashMap, VecDeque},
    sync::LazyLock,
    time::{Duration, Instant},
};

use axum::{
    Json,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use chrono::Utc;
use refract_ir::{CanonicalError, ErrorKind, Protocol};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{
    pipeline::error_to_http_response,
    routes::{check_admin, resolve_console_snapshot},
    state::{AppState, LocalRuntimeRecords},
};

mod gateway;
pub use gateway::spawn;

const TOKEN_URL: &str = "https://bots.qq.com/app/getAppAccessToken";
const GROUP_API: &str = "https://api.sgroup.qq.com/v2/groups";
const CODE_TTL: i64 = 10 * 60;
const CLOCK_TOLERANCE: u64 = 5 * 60;
const BINDING_CONFIRMATION: &str = "你的 QQ 已与 MCII 网站账号绑定，签到状态会自动更新。";
static QQ_HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(4))
        .build()
        .expect("QQ HTTP client configuration")
});

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Settings {
    enabled: bool,
    app_id: String,
    app_secret: String,
    group_number: String,
    group_openid: String,
    join_url: String,
    welcome_message: String,
    use_gateway: bool,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QQRewardSettings")
            .field("enabled", &self.enabled)
            .field("app_id", &self.app_id)
            .field("group_number", &self.group_number)
            .finish_non_exhaustive()
    }
}

impl Settings {
    pub(crate) fn group_join_url(&self) -> &str {
        &self.join_url
    }

    fn admin_view(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "app_id": self.app_id,
            "secret_configured": !self.app_secret.is_empty(),
            "group_number": self.group_number,
            "group_openid": self.group_openid,
            "join_url": self.join_url,
            "welcome_message": self.welcome_message,
            "use_gateway": self.use_gateway,
            "callback_path": "/api/qq/rewards/callback",
        })
    }

    fn validate(&self) -> Result<(), CanonicalError> {
        let digits = |value: &str| {
            (5..=20).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
        };
        if self.enabled
            && (!digits(&self.app_id)
                || !digits(&self.group_number)
                || !identifier(&self.group_openid)
                || self.app_secret.is_empty())
        {
            return Err(CanonicalError::bad_request(
                "请填写有效的 AppID、机器人密钥、QQ群号和群 OpenID",
            ));
        }
        if !self.app_secret.is_empty()
            && (self.app_secret.len() > 128
                || !self.app_secret.bytes().all(|b| b.is_ascii_graphic()))
        {
            return Err(CanonicalError::bad_request("机器人密钥格式不正确"));
        }
        if !self.join_url.is_empty()
            && !(self.join_url.len() <= 512
                && reqwest::Url::parse(&self.join_url).is_ok_and(|url| {
                    url.scheme() == "https"
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.port().is_none()
                        && matches!(url.host_str(), Some("qm.qq.com" | "qun.qq.com"))
                        && url.path() != "/"
                }))
        {
            return Err(CanonicalError::bad_request(
                "加群链接须使用 QQ 官方 HTTPS 分享地址",
            ));
        }
        if self.welcome_message.chars().count() > 500 {
            return Err(CanonicalError::bad_request("入群欢迎语最多 500 字"));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
pub(crate) struct UpdateSettings {
    enabled: bool,
    app_id: String,
    #[serde(default)]
    app_secret: String,
    group_number: String,
    group_openid: String,
    #[serde(default)]
    join_url: String,
    #[serde(default)]
    welcome_message: Option<String>,
    #[serde(default)]
    use_gateway: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Binding {
    app_id: String,
    group_openid: String,
    member_openid: String,
    active: bool,
    observed_at: i64,
}

impl Binding {
    fn matches(&self, settings: &Settings) -> bool {
        self.app_id == settings.app_id && self.group_openid == settings.group_openid
    }
}

struct Code {
    tenant: Uuid,
    issued_at: i64,
    expires_at: i64,
    /// After the first attempt only this identity may retry an approval.
    member: Option<String>,
    approval_sent: bool,
}

struct AccessToken {
    app_id: String,
    app_secret: String,
    token: String,
    expires_at: i64,
}

#[derive(Default)]
pub(crate) struct Runtime {
    codes: Mutex<HashMap<String, Code>>,
    token: Mutex<Option<AccessToken>>,
    events: Mutex<()>,
    observed_group: Mutex<Option<(String, String)>>,
    gateway_online: Mutex<Option<Settings>>,
    welcomes: Mutex<VecDeque<(String, Instant)>>,
    #[cfg(test)]
    mock_api: Option<String>,
}

fn identifier(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn six_digits(value: &str) -> bool {
    value.len() == 6 && value.bytes().all(|b| b.is_ascii_digit())
}

fn current_binding(records: &LocalRuntimeRecords, tenant: Uuid) -> Option<&Binding> {
    records
        .reward_wallets
        .get(&tenant)?
        .qq_binding
        .as_ref()
        .filter(|binding| binding.matches(&records.site_settings.qq_rewards))
}

pub(crate) fn membership_status(records: &LocalRuntimeRecords, tenant: Uuid) -> &'static str {
    match current_binding(records, tenant) {
        Some(binding) if binding.active => "joined",
        Some(_) => "left",
        None => "unbound",
    }
}

pub(crate) fn user_view(records: &LocalRuntimeRecords, tenant: Uuid) -> Value {
    let settings = &records.site_settings.qq_rewards;
    if !settings.enabled {
        return Value::Null;
    }
    let status = membership_status(records, tenant);
    json!({ "status": status, "group_number": settings.group_number, "join_url": settings.join_url })
}

fn membership_required(needs_rejoin: bool) -> CanonicalError {
    CanonicalError::new(
        ErrorKind::Forbidden,
        403,
        if needs_rejoin {
            "请重新加入指定 QQ 群"
        } else {
            "请先完成 QQ 入群验证"
        },
    )
}

pub(crate) fn may_claim(records: &LocalRuntimeRecords, tenant: Uuid) -> bool {
    !records.site_settings.qq_rewards.enabled
        || current_binding(records, tenant).is_some_and(|binding| binding.active)
}

pub(crate) fn require_membership(
    records: &LocalRuntimeRecords,
    tenant: Uuid,
) -> Result<(), CanonicalError> {
    if may_claim(records, tenant) {
        Ok(())
    } else {
        Err(membership_required(
            current_binding(records, tenant).is_some(),
        ))
    }
}

fn unavailable() -> CanonicalError {
    CanonicalError::new(
        ErrorKind::UpstreamUnavailable,
        503,
        "暂时无法核验 QQ 群成员身份，请稍后重试",
    )
}

fn http_error(error: CanonicalError) -> Response {
    error_to_http_response(&error, Protocol::OpenAiChat)
}

pub(crate) async fn get_settings(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    let settings = state.records.read().await.site_settings.qq_rewards.clone();
    Json(admin_view(&state, &settings).await).into_response()
}

async fn admin_view(state: &AppState, settings: &Settings) -> Value {
    let mut view = settings.admin_view();
    let observed = state.qq_rewards.observed_group.lock().await;
    view["observed_group_openid"] = json!(
        observed
            .as_ref()
            .filter(|(app, _)| app == &settings.app_id)
            .map(|(_, group)| group)
    );
    view["gateway_connected"] = json!(
        state
            .qq_rewards
            .gateway_online
            .lock()
            .await
            .as_ref()
            .is_some_and(|online| gateway::same_connection(online, settings))
    );
    view
}

pub(crate) async fn set_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(update): Json<UpdateSettings>,
) -> Response {
    if let Err(response) = check_admin(&state, &headers).await {
        return response;
    }
    let _events = state.qq_rewards.events.lock().await;
    let previous = state.records.read().await.site_settings.qq_rewards.clone();
    let next = Settings {
        enabled: update.enabled,
        app_id: update.app_id.trim().to_owned(),
        app_secret: if update.app_secret.trim().is_empty() {
            previous.app_secret.clone()
        } else {
            update.app_secret.trim().to_owned()
        },
        group_number: update.group_number.trim().to_owned(),
        group_openid: update.group_openid.trim().to_owned(),
        join_url: update.join_url.trim().to_owned(),
        welcome_message: update.welcome_message.map_or_else(
            || previous.welcome_message.clone(),
            |message| message.trim().to_owned(),
        ),
        use_gateway: update.use_gateway.unwrap_or(previous.use_gateway),
    };
    if let Err(error) = next.validate() {
        return http_error(error);
    }
    state.records.write().await.site_settings.qq_rewards = next.clone();
    if !state.persist_site_state_checked().await {
        state.records.write().await.site_settings.qq_rewards = previous;
        return http_error(unavailable());
    }
    if next.enabled != previous.enabled
        || next.app_id != previous.app_id
        || next.app_secret != previous.app_secret
        || next.group_openid != previous.group_openid
    {
        state.qq_rewards.codes.lock().await.clear();
    }
    Json(admin_view(&state, &next).await).into_response()
}

pub(crate) async fn issue_code(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let key = match resolve_console_snapshot(&state, &headers).await {
        Ok(key) => key,
        Err(response) => return response,
    };
    let _events = state.qq_rewards.events.lock().await;
    let records = state.records.read().await;
    if !records.site_settings.qq_rewards.enabled {
        return http_error(CanonicalError::bad_request("当前签到活动无需入群验证"));
    }
    if current_binding(&records, key.tenant_id).is_some_and(|binding| binding.active) {
        return http_error(CanonicalError::bad_request("当前账号已绑定指定 QQ 群"));
    }
    drop(records);
    if state
        .check_panel_rate_limit(&format!("qq-reward-code:{}", key.tenant_id), 6)
        .await
        .is_err()
    {
        return http_error(CanonicalError::new(
            ErrorKind::RateLimited,
            429,
            "生成验证码过于频繁，请稍后再试",
        ));
    }
    match state
        .qq_rewards
        .new_code(key.tenant_id, Utc::now().timestamp())
        .await
    {
        Ok((code, expires_at)) => {
            Json(json!({ "code": code, "expires_at": expires_at })).into_response()
        }
        Err(error) => http_error(error),
    }
}

impl Runtime {
    async fn new_code(&self, tenant: Uuid, now: i64) -> Result<(String, i64), CanonicalError> {
        let mut codes = self.codes.lock().await;
        codes.retain(|_, pending| pending.expires_at > now);
        if let Some((code, pending)) = codes.iter().find(|(_, pending)| pending.tenant == tenant) {
            return Ok((code.clone(), pending.expires_at));
        }
        for _ in 0..24 {
            let mut bytes = [0; 4];
            getrandom::getrandom(&mut bytes).map_err(|_| unavailable())?;
            let number = u32::from_le_bytes(bytes);
            if number >= (u32::MAX / 1_000_000) * 1_000_000 {
                continue;
            }
            let code = format!("{:06}", number % 1_000_000);
            if let std::collections::hash_map::Entry::Vacant(entry) = codes.entry(code.clone()) {
                let expires_at = now + CODE_TTL;
                entry.insert(Code {
                    tenant,
                    issued_at: now,
                    expires_at,
                    member: None,
                    approval_sent: false,
                });
                return Ok((code, expires_at));
            }
        }
        Err(unavailable())
    }

    async fn access_token(&self, settings: &Settings) -> Result<String, CanonicalError> {
        let mut cache = self.token.lock().await;
        let now = Utc::now().timestamp();
        if let Some(token) = cache.as_ref().filter(|token| {
            token.app_id == settings.app_id
                && token.app_secret == settings.app_secret
                && token.expires_at > now + 30
        }) {
            return Ok(token.token.clone());
        }
        let url = TOKEN_URL.to_owned();
        #[cfg(test)]
        let url = self
            .mock_api
            .as_ref()
            .map_or(url, |base| format!("{base}/token"));
        let value: Value = QQ_HTTP
            .post(url)
            .json(&json!({
                "appId": settings.app_id, "clientSecret": settings.app_secret,
            }))
            .send()
            .await
            .map_err(|_| unavailable())?
            .error_for_status()
            .map_err(|_| unavailable())?
            .json()
            .await
            .map_err(|_| unavailable())?;
        let token = value["access_token"]
            .as_str()
            .filter(|token| !token.is_empty())
            .ok_or_else(unavailable)?
            .to_owned();
        let ttl = value["expires_in"]
            .as_i64()
            .or_else(|| value["expires_in"].as_str()?.parse().ok())
            .filter(|ttl| *ttl > 0)
            .ok_or_else(unavailable)?;
        *cache = Some(AccessToken {
            app_id: settings.app_id.clone(),
            app_secret: settings.app_secret.clone(),
            token: token.clone(),
            expires_at: now.saturating_add(ttl),
        });
        Ok(token)
    }

    async fn group_request(
        &self,
        settings: &Settings,
        path: &str,
        payload: Option<Value>,
    ) -> Result<reqwest::Response, CanonicalError> {
        let url = format!("{GROUP_API}/{}/{}", settings.group_openid, path);
        #[cfg(test)]
        let url = self.mock_api.as_ref().map_or(url, |base| {
            format!("{base}/groups/{}/{path}", settings.group_openid)
        });
        for attempt in 0..2 {
            let token = self.access_token(settings).await?;
            let request = match &payload {
                Some(body) => QQ_HTTP.post(&url).json(body),
                None => QQ_HTTP.get(&url),
            };
            let response = request
                .header("Authorization", format!("QQBot {token}"))
                .send()
                .await
                .map_err(|_| unavailable())?;
            if attempt == 0 && response.status() == StatusCode::UNAUTHORIZED {
                let mut cache = self.token.lock().await;
                if cache.as_ref().is_some_and(|entry| entry.token == token) {
                    *cache = None;
                }
                continue;
            }
            return Ok(response);
        }
        Err(unavailable())
    }

    async fn approve(
        &self,
        settings: &Settings,
        member: &str,
        request: &str,
    ) -> Result<(), CanonicalError> {
        let response = self
            .group_request(
                settings,
                &format!("approval_join_request/{member}"),
                Some(json!({ "op": "approve", "join_request_id": request })),
            )
            .await?;
        if response.status().is_success() {
            Ok(())
        } else {
            tracing::warn!(status = %response.status(), "QQ rejected the group join approval");
            Err(unavailable())
        }
    }

    async fn send_group_text(
        &self,
        settings: &Settings,
        content: &str,
        reply_to: Option<&str>,
    ) -> Result<(), CanonicalError> {
        let mut body = json!({ "msg_type": 0, "content": content });
        if let Some(message_id) = reply_to {
            body["msg_id"] = json!(message_id);
            body["msg_seq"] = json!(1);
        }
        let response = self.group_request(settings, "messages", Some(body)).await?;
        if response.status().is_success() {
            return Ok(());
        }
        let status = response.status();
        let code = response
            .json::<Value>()
            .await
            .ok()
            .and_then(|body| body["code"].as_i64());
        tracing::warn!(%status, qq_code = ?code, reply = reply_to.is_some(), "QQ rejected the group message");
        Err(unavailable())
    }
}

pub(crate) async fn verify(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let key = match resolve_console_snapshot(&state, &headers).await {
        Ok(key) => key,
        Err(response) => return response,
    };
    Json(user_view(&*state.records.read().await, key.tenant_id)).into_response()
}

#[derive(Deserialize)]
struct Event {
    op: u8,
    #[serde(default, rename = "t")]
    kind: String,
    #[serde(default, rename = "d")]
    data: Value,
}

fn signature_key(secret: &str) -> Option<Ed25519KeyPair> {
    if secret.is_empty() {
        return None;
    }
    let mut seed = [0; 32];
    for (byte, source) in seed.iter_mut().zip(secret.bytes().cycle()) {
        *byte = source;
    }
    Ed25519KeyPair::from_seed_unchecked(&seed).ok()
}

fn recent_timestamp(timestamp: &str, now: i64) -> Option<i64> {
    timestamp
        .parse::<i64>()
        .ok()
        .filter(|time| time.abs_diff(now) <= CLOCK_TOLERANCE)
}

fn valid_signature(
    key: &Ed25519KeyPair,
    headers: &HeaderMap,
    body: &[u8],
    now: i64,
) -> Option<i64> {
    let timestamp = headers.get("x-signature-timestamp")?.to_str().ok()?;
    let received = recent_timestamp(timestamp, now)?;
    let signature = headers.get("x-signature-ed25519")?.to_str().ok()?;
    if signature.len() != 128 {
        return None;
    }
    let signature = hex::decode(signature).ok()?;
    let payload = [timestamp.as_bytes(), body].concat();
    UnparsedPublicKey::new(&ED25519, key.public_key())
        .verify(&payload, &signature)
        .ok()?;
    Some(received)
}

pub(crate) async fn callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let settings = state.records.read().await.site_settings.qq_rewards.clone();
    if settings.app_id.is_empty() || settings.app_secret.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if headers
        .get("x-bot-appid")
        .and_then(|value| value.to_str().ok())
        != Some(settings.app_id.as_str())
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(key) = signature_key(&settings.app_secret) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Ok(event) = serde_json::from_slice::<Event>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let now = Utc::now().timestamp();
    if event.op == 13 {
        // QQ challenges contain a timestamp and an opaque URL-safe token. Keeping
        // JSON and whitespace out of the token separates this from event signing.
        let timestamp = event.data["event_ts"].as_str().unwrap_or_default();
        let token = event.data["plain_token"].as_str().unwrap_or_default();
        if recent_timestamp(timestamp, now).is_none() || !identifier(token) {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let signature = key.sign([timestamp.as_bytes(), token.as_bytes()].concat().as_slice());
        return Json(json!({ "plain_token": token, "signature": hex::encode(signature.as_ref()) }))
            .into_response();
    }
    let Some(signed_at) = valid_signature(&key, &headers, &body, now) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if event.op != 0 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if !settings.use_gateway
        && ingest_event(&state, &settings, event, signed_at)
            .await
            .is_err()
    {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    Json(json!({ "op": 12, "d": 0 })).into_response()
}

async fn ingest_event(
    state: &AppState,
    source: &Settings,
    event: Event,
    received_at: i64,
) -> Result<(), CanonicalError> {
    let _events = state.qq_rewards.events.lock().await;
    let settings = state.records.read().await.site_settings.qq_rewards.clone();
    if !gateway::same_connection(source, &settings) {
        return Ok(());
    }
    let group = event.data["group_openid"]
        .as_str()
        .filter(|group| identifier(group));
    if let Some(group) = group {
        *state.qq_rewards.observed_group.lock().await =
            Some((settings.app_id.clone(), group.to_owned()));
    }
    if group == Some(settings.group_openid.as_str()) {
        process_event(state, &settings, event, received_at).await?;
    }
    Ok(())
}

fn application_codes(data: &Value) -> impl Iterator<Item = &str> {
    let info = &data["verify_info"];
    info["verify_message"]
        .as_str()
        .into_iter()
        .chain(
            info["review_qa_list"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| item["answer"].as_str()),
        )
        .map(str::trim)
        .filter(|code| six_digits(code))
}

fn bind_command(content: &str) -> Option<Option<&str>> {
    let content = content.trim();
    let content = content
        .strip_prefix("<@")
        .and_then(|mention| mention.split_once('>'))
        .filter(|(id, _)| identifier(id.trim_start_matches('!')))
        .map_or(content, |(_, rest)| rest);
    let mut words = content.split_whitespace();
    if words.next() != Some("/绑定") {
        return None;
    }
    let code = words.next().filter(|code| six_digits(code));
    Some(code.filter(|_| words.next().is_none()))
}

async fn process_event(
    state: &AppState,
    settings: &Settings,
    event: Event,
    signed_at: i64,
) -> Result<(), CanonicalError> {
    let data = &event.data;
    if matches!(
        event.kind.as_str(),
        "GROUP_MEMBER_ADD" | "GROUP_MEMBER_REMOVE" | "GROUP_DEL_ROBOT"
    ) {
        let member = data["member_openid"]
            .as_str()
            .filter(|value| identifier(value));
        let all = event.kind == "GROUP_DEL_ROBOT";
        if member.is_none() && !all {
            return Ok(());
        }
        let timestamp = &data["timestamp"];
        let observed_at = timestamp
            .as_i64()
            .or_else(|| timestamp.as_str()?.parse().ok())
            .filter(|ts| *ts > 0 && *ts <= signed_at + 60)
            .unwrap_or(signed_at);
        let joined = event.kind == "GROUP_MEMBER_ADD";
        update_membership(state, settings, member, observed_at, joined).await?;
        if joined && let Some(member) = member {
            queue_welcome(state, settings, member, observed_at).await;
        }
        return Ok(());
    }

    if !settings.enabled {
        return Ok(());
    }
    let (member, codes, request) = match event.kind.as_str() {
        "GROUP_JOIN_REQUEST" if data["bot"] != true && data["auto_approved"] != true => {
            let Some(request) = data["join_request_id"]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 512)
            else {
                return Ok(());
            };
            (
                data["member_openid"].as_str(),
                application_codes(data).collect::<Vec<_>>(),
                Some(request),
            )
        }
        "GROUP_AT_MESSAGE_CREATE" if data["author"]["bot"] != true => {
            let Some(code) = data["content"].as_str().and_then(bind_command) else {
                return Ok(());
            };
            (
                data["author"]["member_openid"].as_str(),
                code.into_iter().collect(),
                None,
            )
        }
        _ => return Ok(()),
    };
    let Some(member) = member.filter(|value| identifier(value)) else {
        return Ok(());
    };
    if codes.is_empty() && request.is_some() {
        return Ok(());
    }
    if state
        .check_panel_rate_limit(
            &format!("qq-reward-callback:{}:{member}", settings.app_id),
            6,
        )
        .await
        .is_err()
        || state
            .check_panel_rate_limit(
                &format!("qq-reward-callback-group:{}", settings.group_openid),
                30,
            )
            .await
            .is_err()
    {
        return Ok(());
    }
    if request.is_some() {
        bind_event(state, settings, member, &codes, request, signed_at).await?;
        return Ok(());
    }
    let message = if codes.is_empty() {
        "请发送 @机器人 /绑定 六位验证码。验证码可在网站签到页获取。"
    } else {
        match bind_event(state, settings, member, &codes, None, signed_at).await {
            Ok(BindOutcome::Bound) => BINDING_CONFIRMATION,
            Ok(BindOutcome::AlreadyBound) => "这个 QQ 已完成绑定，可回到网站签到页查看状态。",
            Ok(BindOutcome::InvalidCode) => "验证码无效或已过期，请到网站签到页重新获取。",
            Ok(BindOutcome::Conflict) => "绑定未完成。请确认 QQ 和网站账号未与其他账号绑定。",
            Ok(BindOutcome::Pending) | Err(_) => "暂时无法完成绑定，请稍后重试。",
        }
    };
    if let Some(reply_to) = data["id"].as_str().filter(|id| !id.is_empty()) {
        let runtime = state.qq_rewards.clone();
        let settings = settings.clone();
        let reply_to = reply_to.to_owned();
        tokio::spawn(async move {
            if runtime
                .send_group_text(&settings, message, Some(&reply_to))
                .await
                .is_err()
            {
                tracing::warn!("QQ bind command reply was not sent");
            }
        });
    }
    Ok(())
}

async fn queue_welcome(state: &AppState, settings: &Settings, member: &str, observed_at: i64) {
    if settings.welcome_message.is_empty() || observed_at < Utc::now().timestamp() - 120 {
        return;
    }
    let key = format!(
        "{}:{}:{member}:{observed_at}",
        settings.app_id, settings.group_openid
    );
    let now = Instant::now();
    let mut sent = state.qq_rewards.welcomes.lock().await;
    sent.retain(|(_, time)| now.duration_since(*time) < Duration::from_secs(86_400));
    if sent.len() >= 1_000
        || sent
            .iter()
            .rev()
            .take(20)
            .filter(|(_, time)| now.duration_since(*time) < Duration::from_secs(60))
            .count()
            == 20
        || sent.iter().any(|(previous, _)| previous == &key)
    {
        return;
    }
    sent.push_back((key, now));
    drop(sent);
    let bound = settings.enabled
        && state.records.read().await.reward_wallets.values().any(|wallet| {
            wallet.qq_binding.as_ref().is_some_and(|binding| {
                binding.matches(settings) && binding.member_openid == member && binding.active
            })
        });
    let mut message = settings.welcome_message.clone();
    if bound {
        message.push('\n');
        message.push_str(BINDING_CONFIRMATION);
    }
    let runtime = state.qq_rewards.clone();
    let settings = settings.clone();
    tokio::spawn(async move {
        if runtime
            .send_group_text(&settings, &message, None)
            .await
            .is_err()
        {
            tracing::warn!("QQ group welcome message was not sent");
        }
    });
}

async fn update_membership(
    state: &AppState,
    settings: &Settings,
    member: Option<&str>,
    observed_at: i64,
    active: bool,
) -> Result<(), CanonicalError> {
    let pending = if active
        && settings.enabled
        && let Some(member) = member
    {
        state
            .qq_rewards
            .codes
            .lock()
            .await
            .iter()
            .find(|(_, pending)| {
                pending.member.as_deref() == Some(member)
                    && (pending.issued_at..pending.expires_at).contains(&observed_at)
            })
            .map(|(code, pending)| (code.clone(), pending.tenant, member))
    } else {
        None
    };
    let mut records = state.records.write().await;
    let mut matched = false;
    if let Some((_, tenant, member_openid)) = &pending
        && can_bind(&records, settings, *tenant, member_openid)
        && current_binding(&records, *tenant).is_none()
    {
        records
            .reward_wallets
            .entry(*tenant)
            .or_default()
            .qq_binding = Some(Binding {
            app_id: settings.app_id.clone(),
            group_openid: settings.group_openid.clone(),
            member_openid: (*member_openid).to_owned(),
            active: true,
            observed_at,
        });
        matched = true;
    }
    for binding in records
        .reward_wallets
        .values_mut()
        .filter_map(|wallet| wallet.qq_binding.as_mut())
    {
        if binding.matches(settings)
            && member.is_none_or(|id| id == binding.member_openid)
            && (observed_at > binding.observed_at
                || observed_at == binding.observed_at && (!active || binding.active))
        {
            binding.active = active;
            binding.observed_at = observed_at;
            matched = true;
        }
    }
    drop(records);
    if matched && !state.persist_site_state_checked().await {
        return Err(unavailable());
    }
    if let Some((code, _, _)) = pending {
        state.qq_rewards.codes.lock().await.remove(&code);
    }
    Ok(())
}

fn can_bind(
    records: &LocalRuntimeRecords,
    settings: &Settings,
    tenant: Uuid,
    member: &str,
) -> bool {
    records
        .tenants
        .get(&tenant)
        .is_some_and(|tenant| tenant.active)
        && !records.reward_wallets.iter().any(|(other, wallet)| {
            *other != tenant
                && wallet.qq_binding.as_ref().is_some_and(|binding| {
                    binding.matches(settings) && binding.member_openid == member
                })
        })
        && current_binding(records, tenant).is_none_or(|binding| binding.member_openid == member)
}

enum BindOutcome {
    Bound,
    AlreadyBound,
    InvalidCode,
    Conflict,
    Pending,
}

async fn bind_event(
    state: &AppState,
    settings: &Settings,
    member: &str,
    candidates: &[&str],
    request: Option<&str>,
    signed_at: i64,
) -> Result<BindOutcome, CanonicalError> {
    if request.is_none()
        && state
            .records
            .read()
            .await
            .reward_wallets
            .values()
            .any(|wallet| {
                wallet.qq_binding.as_ref().is_some_and(|binding| {
                    binding.matches(settings) && binding.member_openid == member && binding.active
                })
            })
    {
        return Ok(BindOutcome::AlreadyBound);
    }
    let now = Utc::now().timestamp();
    let (code, tenant, approval_sent) = {
        let codes = state.qq_rewards.codes.lock().await;
        let mut available = candidates
            .iter()
            .filter_map(|code| codes.get(*code).map(|pending| (*code, pending)))
            .filter(|(_, pending)| {
                pending.expires_at > now
                    && signed_at >= pending.issued_at
                    && pending.member.as_deref().is_none_or(|id| id == member)
            });
        let Some((code, pending)) = available.next() else {
            return Ok(BindOutcome::InvalidCode);
        };
        if available.any(|(other, _)| other != code)
            || codes.iter().any(|(other, pending)| {
                other != code
                    && pending.expires_at > now
                    && pending.member.as_deref() == Some(member)
            })
        {
            return Ok(BindOutcome::InvalidCode);
        }
        (code, pending.tenant, pending.approval_sent)
    };
    {
        let records = state.records.read().await;
        if !can_bind(&records, settings, tenant, member) {
            return Ok(BindOutcome::Conflict);
        }
    }
    if let Some(request) = request {
        if approval_sent {
            return Ok(BindOutcome::Pending);
        }
        if let Some(pending) = state.qq_rewards.codes.lock().await.get_mut(code) {
            pending.member = Some(member.to_owned());
        }
        if state
            .qq_rewards
            .approve(settings, member, request)
            .await
            .is_ok()
            && let Some(pending) = state.qq_rewards.codes.lock().await.get_mut(code)
        {
            pending.approval_sent = true;
        }
        return Ok(BindOutcome::Pending);
    }
    let mut records = state.records.write().await;
    let binding = &mut records.reward_wallets.entry(tenant).or_default().qq_binding;
    if binding
        .as_ref()
        .is_some_and(|old| old.matches(settings) && signed_at <= old.observed_at)
    {
        return Ok(BindOutcome::Pending);
    }
    let previous = binding.replace(Binding {
        app_id: settings.app_id.clone(),
        group_openid: settings.group_openid.clone(),
        member_openid: member.to_owned(),
        active: true,
        observed_at: signed_at,
    });
    drop(records);
    if !state.persist_site_state_checked().await {
        if let Some(wallet) = state.records.write().await.reward_wallets.get_mut(&tenant) {
            wallet.qq_binding = previous;
        }
        return Err(unavailable());
    }
    state.qq_rewards.codes.lock().await.remove(code);
    Ok(BindOutcome::Bound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::post};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    fn settings() -> Settings {
        Settings {
            enabled: true,
            app_id: "123456789".into(),
            app_secret: "synthetic-secret".into(),
            group_number: "123456789".into(),
            group_openid: "group-fixture".into(),
            join_url: String::new(),
            ..Settings::default()
        }
    }

    async fn dispatch(
        state: &AppState,
        settings: &Settings,
        event: Value,
        timestamp: i64,
        sign: bool,
    ) -> StatusCode {
        let raw = event.to_string();
        let timestamp = timestamp.to_string();
        let key = signature_key(&settings.app_secret).unwrap();
        let signature = key.sign(format!("{timestamp}{raw}").as_bytes());
        let mut headers = HeaderMap::new();
        headers.insert("x-bot-appid", settings.app_id.parse().unwrap());
        headers.insert("x-signature-timestamp", timestamp.parse().unwrap());
        if sign {
            headers.insert(
                "x-signature-ed25519",
                hex::encode(signature.as_ref()).parse().unwrap(),
            );
        }
        callback(State(state.clone()), headers, Bytes::from(raw))
            .await
            .status()
    }

    #[tokio::test]
    async fn signed_events_bind_and_approve_once_then_revoke_reward_eligibility() {
        let approved = Arc::new(AtomicUsize::new(0));
        let requests = approved.clone();
        let (welcomes, mut received_welcomes) = tokio::sync::mpsc::unbounded_channel();
        let (replies, mut received_replies) = tokio::sync::mpsc::unbounded_channel();
        let mock = Router::new()
            .route(
                "/token",
                post(|| async { Json(json!({"access_token":"fixture", "expires_in":"3600"})) }),
            )
            .route(
                "/groups/group-fixture/approval_join_request/new-member",
                post(move |headers: HeaderMap, Json(body): Json<Value>| {
                    let requests = requests.clone();
                    async move {
                        assert_eq!(headers["authorization"], "QQBot fixture");
                        assert_eq!(body["op"], "approve");
                        assert_eq!(body["join_request_id"], "x".repeat(170));
                        requests.fetch_add(1, Ordering::Relaxed);
                        Json(json!({}))
                    }
                }),
            )
            .route(
                "/groups/group-fixture/messages",
                post(move |Json(body): Json<Value>| {
                    let welcomes = welcomes.clone();
                    let replies = replies.clone();
                    async move {
                        if body["msg_id"].is_string() {
                            replies.send(body).unwrap();
                            return (StatusCode::OK, Json(json!({})));
                        }
                        welcomes.send(body["content"].as_str().unwrap().to_owned()).unwrap();
                        (StatusCode::FORBIDDEN, Json(json!({"code":40034105})))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, mock).await.unwrap();
        });
        let mut state = AppState::new_local("test-admin");
        state.qq_rewards = Arc::new(Runtime {
            mock_api: Some(format!("http://{address}")),
            ..Default::default()
        });
        let settings = Settings {
            welcome_message: "欢迎加入交流群！".into(),
            ..settings()
        };
        let now = Utc::now();
        let tenant = {
            let mut records = state.records.write().await;
            records.site_settings.qq_rewards = settings.clone();
            records.site_settings.rewards.enabled = true;
            records.site_settings.rewards.qualifying_requests = 1;
            records.site_settings.rewards.group_id = records
                .groups
                .first()
                .and_then(|group| group.id.parse().ok());
            records.site_settings.rewards.models = vec!["fixture".into()];
            let existing = records.tenants.values().next().unwrap().clone();
            let mut other = existing.clone();
            other.id = Uuid::now_v7();
            records.tenants.insert(other.id, other);
            existing.id
        };
        let second_tenant = state
            .records
            .read()
            .await
            .tenants
            .keys()
            .copied()
            .find(|id| *id != tenant)
            .unwrap();
        let (code, _) = state
            .qq_rewards
            .new_code(tenant, now.timestamp())
            .await
            .unwrap();
        let (second_code, _) = state
            .qq_rewards
            .new_code(second_tenant, now.timestamp())
            .await
            .unwrap();
        assert_ne!(code, second_code);
        let apply = json!({"op":0,"t":"GROUP_JOIN_REQUEST","d":{
            "group_openid":"group-fixture","member_openid":"new-member","join_request_id":"x".repeat(170),
            "verify_info":{"review_qa_list":[{"answer":code}]}
        }});
        assert_eq!(
            dispatch(&state, &settings, apply.clone(), now.timestamp(), false).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(approved.load(Ordering::Relaxed), 0);
        for _ in 0..2 {
            assert_eq!(
                dispatch(&state, &settings, apply.clone(), now.timestamp(), true).await,
                StatusCode::OK
            );
        }
        assert_eq!(approved.load(Ordering::Relaxed), 1);
        assert!(!may_claim(&*state.records.read().await, tenant));
        let join = json!({"op":0,"t":"GROUP_MEMBER_ADD","d":{
            "group_openid":"group-fixture","member_openid":"new-member","timestamp":now.timestamp().to_string()
        }});
        for _ in 0..2 {
            assert_eq!(
                dispatch(&state, &settings, join.clone(), now.timestamp(), true).await,
                StatusCode::OK
            );
        }
        assert!(may_claim(&*state.records.read().await, tenant));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), received_welcomes.recv())
                .await
                .unwrap()
                .unwrap(),
            "欢迎加入交流群！\n你的 QQ 已与 MCII 网站账号绑定，签到状态会自动更新。"
        );
        let mut unbound_join = join.clone();
        unbound_join["d"]["member_openid"] = json!("unbound-member");
        assert_eq!(
            dispatch(&state, &settings, unbound_join, now.timestamp(), true).await,
            StatusCode::OK
        );
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), received_welcomes.recv())
                .await
                .unwrap()
                .unwrap(),
            "欢迎加入交流群！"
        );
        let command = |id: &str, member: &str, code: &str| {
            json!({"op":0,"t":"GROUP_AT_MESSAGE_CREATE","d":{
                "id":id,"group_openid":"group-fixture","author":{"member_openid":member},"content":format!("<@!12345> /绑定 {code}")
            }})
        };
        assert_eq!(
            dispatch(
                &state,
                &settings,
                command("already-bound", "new-member", &second_code),
                now.timestamp(),
                true
            )
            .await,
            StatusCode::OK
        );
        assert!(!may_claim(&*state.records.read().await, second_tenant));
        assert_eq!(
            require_membership(&*state.records.read().await, second_tenant)
                .unwrap_err()
                .message,
            "请先完成 QQ 入群验证"
        );
        let plain_command = json!({"op":0,"t":"GROUP_MESSAGE_CREATE","d":{
            "id":"success","group_openid":"group-fixture","author":{"member_openid":"existing-member"},"content":format!("/绑定 {second_code}")
        }});
        assert_eq!(
            dispatch(
                &state,
                &settings,
                plain_command,
                now.timestamp(),
                true
            )
            .await,
            StatusCode::OK
        );
        assert!(!may_claim(&*state.records.read().await, second_tenant));
        assert_eq!(
            dispatch(
                &state,
                &settings,
                command("success", "existing-member", &second_code),
                now.timestamp(),
                true,
            )
            .await,
            StatusCode::OK
        );
        assert!(may_claim(&*state.records.read().await, second_tenant));
        let expired_code = ["000000", "000001", "000002"]
            .into_iter()
            .find(|value| *value != code && *value != second_code)
            .unwrap();
        state.qq_rewards.codes.lock().await.insert(
            expired_code.into(),
            Code {
                tenant: second_tenant,
                issued_at: now.timestamp() - CODE_TTL,
                expires_at: now.timestamp(),
                member: None,
                approval_sent: false,
            },
        );
        for (id, code) in [("expired", expired_code), ("bad-format", "12345")] {
            assert_eq!(
                dispatch(
                    &state,
                    &settings,
                    command(id, "unbound-member", code),
                    now.timestamp(),
                    true
                )
                .await,
                StatusCode::OK
            );
        }
        let expected = HashMap::from([
            ("already-bound", "这个 QQ 已完成绑定"),
            ("success", BINDING_CONFIRMATION),
            ("expired", "验证码无效或已过期"),
            ("bad-format", "请发送 @机器人 /绑定 六位验证码"),
        ]);
        let mut results = HashMap::new();
        for _ in 0..expected.len() {
            let body = tokio::time::timeout(Duration::from_secs(2), received_replies.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(body["msg_type"], 0);
            assert_eq!(body["msg_seq"], 1);
            let previous = results.insert(
                body["msg_id"].as_str().unwrap().to_owned(),
                body["content"].as_str().unwrap().to_owned(),
            );
            assert!(previous.is_none());
        }
        for (id, content) in expected {
            assert!(results[id].starts_with(content));
            assert!(!results[id].contains(&second_code));
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), received_replies.recv())
                .await
                .is_err()
        );
        let leave = json!({"op":0,"t":"GROUP_MEMBER_REMOVE","d":{
            "group_openid":"group-fixture","member_openid":"new-member","timestamp":now.timestamp()
        }});
        assert_eq!(
            dispatch(&state, &settings, leave, now.timestamp(), true).await,
            StatusCode::OK
        );
        {
            let mut records = state.records.write().await;
            assert_eq!(user_view(&records, tenant)["status"], "left");
            assert_eq!(
                crate::rewards::claim(&mut records, tenant, 1, now)
                    .unwrap_err()
                    .message,
                "请重新加入指定 QQ 群"
            );
            assert!(crate::rewards::reminder(&records, tenant, 1, now).is_none());
        }
        assert_eq!(
            dispatch(&state, &settings, join.clone(), now.timestamp(), true).await,
            StatusCode::OK
        );
        assert!(!may_claim(&*state.records.read().await, tenant));
        let mut rejoin = join;
        rejoin["d"]["timestamp"] = json!(now.timestamp() + 1);
        assert_eq!(
            dispatch(&state, &settings, rejoin, now.timestamp() + 1, true).await,
            StatusCode::OK
        );
        assert!(may_claim(&*state.records.read().await, tenant));
        server.abort();
    }
}
