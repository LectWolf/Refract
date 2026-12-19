use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Duration,
};

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, TimeDelta, Utc};
use refract_store::NANO_PER_CNY;
use reqwest::{Client, Method};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    process::{Child, Command},
    sync::{Mutex, RwLock},
};
use uuid::Uuid;

use crate::{
    smtp,
    state::{AppState, PaymentOrderRecord},
};

pub(crate) const METHOD: &str = "wechat_listener";
const CENT: i64 = NANO_PER_CNY / 100;
const SERVICE: &str = "gh_f0a92aa7146c";
const VERSION: &str = "2.7.1";
const HOST: &str = "http://127.0.0.1:6174";
const MAX_BODY: usize = 2 * 1024 * 1024;
const RECEIPT_POLL_GRACE: TimeDelta = TimeDelta::minutes(15);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub enabled: bool,
    pub account_id: String,
    pub generic_qr: String,
    pub fixed_qrs: BTreeMap<i64, String>,
    pub timeout_minutes: u32,
    pub offline_alert_enabled: bool,
    #[serde(rename = "offline_alert_admin_ids", skip_serializing)]
    pub(crate) legacy_offline_alert_admin_ids: BTreeSet<Uuid>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            account_id: String::new(),
            generic_qr: String::new(),
            fixed_qrs: BTreeMap::new(),
            timeout_minutes: 15,
            offline_alert_enabled: false,
            legacy_offline_alert_admin_ids: BTreeSet::new(),
        }
    }
}

impl Settings {
    pub(crate) fn normalize(&mut self) -> Result<(), &'static str> {
        self.account_id = self.account_id.trim().to_owned();
        self.generic_qr = self.generic_qr.trim().to_owned();
        if !self.account_id.is_empty() && !valid_id(&self.account_id) {
            return Err("微信账号标识无效");
        }
        if !(1..=60).contains(&self.timeout_minutes) {
            return Err("支付超时须为 1 至 60 分钟");
        }
        if !self.generic_qr.is_empty() && !valid_payment_qr(&self.generic_qr) {
            return Err("通用二维码须为微信收款码");
        }
        if self.fixed_qrs.len() > 100
            || self.fixed_qrs.iter_mut().any(|(cents, url)| {
                *url = url.trim().to_owned();
                !(1..=100_000_000).contains(cents) || !valid_payment_qr(url)
            })
        {
            return Err("金额二维码须为有效的微信收款码，最多 100 个");
        }
        if self.enabled
            && (self.account_id.is_empty()
                || (self.generic_qr.is_empty() && self.fixed_qrs.is_empty()))
        {
            return Err("启用前请绑定微信账号并添加至少一个收款码");
        }
        Ok(())
    }
}

fn valid_payment_qr(raw: &str) -> bool {
    if raw.len() > 2048 || raw.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return false;
    }
    reqwest::Url::parse(raw).is_ok_and(|url| {
        url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && match url.scheme() {
                "wxp" => url.host_str().is_some_and(|host| host.starts_with("f2f")),
                "weixin" => url.host_str() == Some("wxpay"),
                "https" => matches!(url.host_str(), Some("pay.weixin.qq.com" | "wx.tenpay.com")),
                _ => false,
            }
    })
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Collection {
    pub account_id: String,
    pub requested_nano_cny: i64,
    pub fixed_qr: bool,
}

pub(crate) fn allocate<'a>(
    settings: &'a Settings,
    orders: &[PaymentOrderRecord],
    requested: i64,
    max_cents: i64,
    now: DateTime<Utc>,
) -> Option<(i64, &'a str, bool)> {
    if settings.generic_qr.is_empty() && !settings.fixed_qrs.contains_key(&requested) {
        return None;
    }
    let reserved: BTreeSet<_> = orders
        .iter()
        .filter_map(|order| {
            let collection = order.wechat_collection.as_ref()?;
            let reserved = collection.account_id == settings.account_id
                && order.status == "pending"
                && order.expires_at > now;
            reserved.then_some(order.amount_nano_cny / CENT)
        })
        .collect();
    let candidates = requested..=(requested + 99).min(max_cents);
    candidates
        .filter(|cents| !reserved.contains(cents))
        .find_map(|cents| {
            if let Some(qr) = settings.fixed_qrs.get(&cents) {
                Some((cents, qr.as_str(), true))
            } else if !settings.generic_qr.is_empty() {
                Some((cents, settings.generic_qr.as_str(), false))
            } else {
                None
            }
        })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Receipt {
    pub account_id: String,
    pub id: String,
    pub cents: i64,
    pub at: DateTime<Utc>,
}

impl Receipt {
    fn received_since(&self, listening_started_at: DateTime<Utc>) -> bool {
        self.at.timestamp() >= listening_started_at.timestamp()
    }

    pub(crate) fn matches(&self, order: &PaymentOrderRecord) -> bool {
        order
            .wechat_collection
            .as_ref()
            .is_some_and(|payment| payment.account_id == self.account_id)
            && matches!(order.status.as_str(), "pending" | "expired")
            && order.amount_nano_cny == self.cents * CENT
            && order.created_at.timestamp() <= self.at.timestamp()
            && self.at < order.expires_at
    }
}

fn parse_cents(text: &str) -> Option<i64> {
    let (whole, fraction) = text.split_once('.')?;
    if whole.is_empty()
        || whole.len() > 7
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || fraction.len() != 2
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let cents = whole.parse::<i64>().ok()? * 100 + fraction.parse::<i64>().ok()?;
    (1..=100_000_000).contains(&cents).then_some(cents)
}

fn parse_receipt(message: &Value, account_id: &str) -> Option<Receipt> {
    if message["accountId"] != account_id
        || message["direction"] != "incoming"
        || message["senderId"] != SERVICE
        || message["threadId"] != SERVICE
        || message["type"] != 49
        || message["appMessageType"] != 5
        || message["projection"] != "official-profile"
    {
        return None;
    }
    let title = message["link"]["title"].as_str()?;
    let cents = parse_cents(
        title
            .strip_prefix("[店员消息]收款到账")
            .or_else(|| title.strip_prefix("收款到账"))?
            .strip_suffix('元')?,
    )?;
    let body_cents = message["body"].as_str()?.lines().find_map(|line| {
        parse_cents(
            line.strip_prefix("收款金额￥")
                .or_else(|| line.strip_prefix("收款金额¥"))?,
        )
    })?;
    if body_cents != cents {
        return None;
    }
    let server_id = message["serverId"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_digit()))?;
    let at = DateTime::parse_from_rfc3339(message["createdAt"].as_str()?)
        .ok()?
        .with_timezone(&Utc);
    Some(Receipt {
        account_id: account_id.to_owned(),
        id: format!("wx:{account_id}:{server_id}"),
        cents,
        at,
    })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Journal {
    pub cursors: BTreeMap<String, String>,
    pub first_seen_at: BTreeMap<String, DateTime<Utc>>,
    pub unmatched: Vec<Receipt>,
    pub offline_notified: BTreeMap<String, BTreeSet<Uuid>>,
}

impl Journal {
    fn recent_unmatched(&self, account: &str) -> Vec<&Receipt> {
        let Some(&listening_started_at) = self.first_seen_at.get(account) else {
            return Vec::new();
        };
        let mut receipts: Vec<_> = self
            .unmatched
            .iter()
            .rev()
            .filter(|receipt| {
                receipt.account_id == account && receipt.received_since(listening_started_at)
            })
            .collect();
        receipts.sort_by_key(|receipt| std::cmp::Reverse(receipt.at));
        receipts.truncate(5);
        receipts
    }
}

pub(crate) struct Runtime {
    disabled: bool,
    root: PathBuf,
    external_token: Option<PathBuf>,
    client: Client,
    child: Mutex<Option<Child>>,
    install: Mutex<()>,
    logins: Mutex<BTreeMap<String, String>>,
    ready: RwLock<Option<(String, std::time::Instant)>>,
}

impl Runtime {
    pub(crate) fn new(site_path: Option<&Path>) -> Self {
        Self {
            disabled: std::env::var("REFRACT_WECHAT_DISABLED")
                .is_ok_and(|value| matches!(value.trim(), "1" | "true")),
            root: site_path
                .and_then(Path::parent)
                .unwrap_or_else(|| Path::new(".refract-local"))
                .join("wechat"),
            external_token: std::env::var_os("REFRACT_WECHAT_TOKEN_FILE").map(PathBuf::from),
            client: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(8))
                .build()
                .expect("local WeChat client"),
            child: Mutex::new(None),
            install: Mutex::new(()),
            logins: Mutex::new(BTreeMap::new()),
            ready: RwLock::new(None),
        }
    }

    fn executable(&self) -> PathBuf {
        self.root.join(if cfg!(windows) { "wx.exe" } else { "wx" })
    }

    fn token_path(&self) -> PathBuf {
        self.external_token
            .clone()
            .unwrap_or_else(|| self.root.join("api-token"))
    }

    pub(crate) async fn available(&self, account: &str) -> bool {
        !self.disabled && self.ready
            .read()
            .await
            .as_ref()
            .is_some_and(|(id, at)| id == account && at.elapsed() < Duration::from_secs(16))
    }

    async fn request(
        &self,
        path: &str,
        method: Method,
        body: Option<Value>,
    ) -> Result<Vec<u8>, Failure> {
        if self.disabled {
            return Err(Failure::new("此服务节点未启用微信收款"));
        }
        let token = tokio::fs::read_to_string(self.token_path())
            .await
            .map_err(|_| Failure::new("微信运行服务尚未安装或缺少连接令牌"))?;
        let mut req = self
            .client
            .request(method, format!("{HOST}{path}"))
            .bearer_auth(token.trim());
        if let Some(body) = body {
            req = req
                .header("Idempotency-Key", Uuid::now_v7().to_string())
                .json(&body);
        }
        let res = req
            .send()
            .await
            .map_err(|_| Failure::new("微信运行服务暂时无法连接"))?;
        let status = res.status();
        if !status.is_success() {
            return Err(Failure {
                status,
                message: "微信运行服务拒绝请求，请检查账号状态后重试",
            });
        }
        bounded(res, MAX_BODY).await.map_err(Failure::new)
    }

    async fn api(&self, path: &str, method: Method, body: Option<Value>) -> Result<Value, Failure> {
        serde_json::from_slice(&self.request(path, method, body).await?)
            .map_err(|_| Failure::new("微信运行服务返回格式不正确"))
    }

    async fn ensure(&self) -> Result<(), Failure> {
        if self.disabled {
            return Err(Failure::new("此服务节点未启用微信收款"));
        }
        if self.external_token.is_some() {
            return Ok(());
        }
        let mut child = self.child.lock().await;
        if child
            .as_mut()
            .is_some_and(|proc| matches!(proc.try_wait(), Ok(None)))
        {
            return Ok(());
        }
        let exe = self.executable();
        if !exe.is_file() {
            return Err(Failure::new("请先安装微信运行服务"));
        }
        let root = self
            .root
            .canonicalize()
            .map_err(|_| Failure::new("无法访问微信运行服务目录"))?;
        let config = root.join("server.toml");
        let token = self.token_path();
        if !token.exists() {
            let value = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
            write_private(&token, value.as_bytes())
                .map_err(|_| Failure::new("无法写入微信运行服务令牌"))?;
        }
        let profiles = root.join("profiles");
        let token = root.join("api-token");
        let config_contents = format!(
            "schemaVersion = 1\nlisten = \"127.0.0.1:6174\"\ndataDir = {}\ntokenFile = {}\n",
            json!(profiles.to_string_lossy()),
            json!(token.to_string_lossy())
        );
        write_private(&config, config_contents.as_bytes())
            .map_err(|_| Failure::new("无法写入微信运行服务配置"))?;
        let mut command = Command::new(exe);
        command
            .args(["serve", "--server-config"])
            .arg(config)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let mut started = command
            .spawn()
            .map_err(|_| Failure::new("无法启动微信运行服务，请检查系统兼容性"))?;
        for _ in 0..16 {
            if !matches!(started.try_wait(), Ok(None)) {
                break;
            }
            if self
                .api("/v1/status", Method::GET, None)
                .await
                .is_ok_and(|value| value["version"]["product"] == "agent-wechat")
            {
                *child = Some(started);
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Err(Failure::new(
            "微信运行服务未能启动，请检查端口 6174 和系统兼容性",
        ))
    }

    async fn install(&self) -> Result<(), Failure> {
        if self.disabled {
            return Err(Failure::new("此服务节点未启用微信收款"));
        }
        let _install = self
            .install
            .try_lock()
            .map_err(|_| Failure::new("正在安装微信运行服务"))?;
        if self.external_token.is_some() {
            self.api("/v1/status", Method::GET, None).await?;
            return Ok(());
        }
        if self.executable().is_file() {
            return self.ensure().await;
        }
        let (asset, digest, size) =
            asset().ok_or_else(|| Failure::new("当前平台没有可用的微信运行服务安装包"))?;
        let client = Client::builder()
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(|_| Failure::new("无法创建下载连接"))?;
        let res = client
            .get(format!(
                "https://github.com/thisnick/agent-wechat/releases/download/v{VERSION}/{asset}"
            ))
            .send()
            .await
            .map_err(|_| Failure::new("下载微信运行服务失败"))?;
        if !res.status().is_success() {
            return Err(Failure::new("下载微信运行服务失败"));
        }
        let bytes = bounded(res, size).await.map_err(Failure::new)?;
        if bytes.len() != size || format!("{:x}", Sha256::digest(&bytes)) != digest {
            return Err(Failure::new("微信运行服务安装包校验失败"));
        }
        std::fs::create_dir_all(&self.root)
            .map_err(|_| Failure::new("无法创建微信运行服务目录"))?;
        let temp = self.root.join("wx.download");
        write_private(&temp, &bytes).map_err(|_| Failure::new("无法写入微信运行服务安装包"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o700))
                .map_err(|_| Failure::new("无法设置微信运行服务权限"))?;
        }
        std::fs::rename(temp, self.executable())
            .map_err(|_| Failure::new("无法安装微信运行服务"))?;
        self.ensure().await
    }
}

pub(crate) async fn status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(err) = crate::routes::check_admin(&state, &headers).await {
        return err;
    }
    let installed = state.wechat.external_token.is_some() || state.wechat.executable().is_file();
    let (settings, unmatched) = {
        let guard = state.records.read().await;
        let settings = &guard.site_settings.payment.wechat_listener;
        (
            settings.clone(),
            json!(guard.wechat_payment.recent_unmatched(&settings.account_id)),
        )
    };
    let online = state.wechat.available(&settings.account_id).await;
    let accounts = if installed && state.wechat.ensure().await.is_ok() {
        state
            .wechat
            .api("/v1/accounts", Method::GET, None)
            .await
            .ok()
            .and_then(|value| {
                Some(value["items"].as_array()?.iter().map(|account| json!({
                "id": account["id"], "alias": account["alias"],
                "online": account["authenticated"] == true && account["connection"] == "online",
            })).collect::<Vec<_>>())
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    Json(json!({"settings": settings, "unmatched": unmatched, "installed": installed, "available": online,
        "accounts": accounts, "version": VERSION})).into_response()
}

pub(crate) async fn save(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(mut settings): Json<Settings>,
) -> Response {
    if let Err(err) = crate::routes::check_admin(&state, &headers).await {
        return err;
    }
    if let Err(message) = settings.normalize() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":{"message":message}})),
        )
            .into_response();
    }
    {
        let mut guard = state.records.write().await;
        let old = &guard.site_settings.payment.wechat_listener;
        if old.account_id != settings.account_id
            && guard.payment_orders.iter().any(|order| {
                order.status == "pending"
                    && order.expires_at > Utc::now()
                    && order.wechat_collection.is_some()
            })
        {
            return (
                StatusCode::CONFLICT,
                Json(
                    json!({"error":{"message":"仍有待付款的微信订单，请在订单结束后切换收款账号"}}),
                ),
            )
                .into_response();
        }
        settings.legacy_offline_alert_admin_ids.clear();
        guard.site_settings.payment.wechat_listener = settings.clone();
    }
    if state.persist_site_state_checked().await {
        Json(settings).into_response()
    } else {
        Failure::new("无法保存微信收款配置，请检查站点存储").into_response()
    }
}

pub(crate) async fn install(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(err) = crate::routes::check_admin(&state, &headers).await {
        return err;
    }
    match state.wechat.install().await {
        Ok(()) => Json(json!({"installed": true})).into_response(),
        Err(err) => err.into_response(),
    }
}

pub(crate) async fn create_account(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(err) = crate::routes::check_admin(&state, &headers).await {
        return err;
    }
    if let Err(err) = state.wechat.ensure().await {
        return err.into_response();
    }
    match state
        .wechat
        .api(
            "/v1/accounts",
            Method::POST,
            Some(json!({"alias":"Refract"})),
        )
        .await
    {
        Ok(account) => Json(json!({"id": account["id"]})).into_response(),
        Err(err) => err.into_response(),
    }
}

fn login_pending(state: &Value) -> bool {
    state.as_str().is_some_and(|state| {
        !matches!(
            state,
            "succeeded"
                | "failed"
                | "cancelled"
                | "expired"
                | "rejected"
                | "needs_login"
                | "needs_review"
        )
    })
}

pub(crate) async fn start_login(
    State(state): State<AppState>,
    AxumPath(account): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(err) = crate::routes::check_admin(&state, &headers).await {
        return err;
    }
    if !valid_id(&account) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if let Err(err) = state.wechat.ensure().await {
        return err.into_response();
    }
    let root = format!("/v1/accounts/{account}/login-attempts");
    let mut logins = state.wechat.logins.lock().await;
    if let Some(attempt) = logins.get(&account)
        && let Ok(value) = state
            .wechat
            .api(&format!("{root}/{attempt}"), Method::GET, None)
            .await
        && login_pending(&value["state"])
    {
        return Json(json!({"id":attempt})).into_response();
    }
    match state.wechat.api(&root, Method::POST, Some(json!({
        "strategy":"qr", "allowQr":true, "forceQr":true, "timeoutSeconds":300, "computerName":"Refract",
    }))).await {
        Ok(value) => {
            let Some(id) = value["id"].as_str().filter(|id| valid_id(id)) else { return StatusCode::BAD_GATEWAY.into_response(); };
            logins.insert(account, id.to_owned());
            Json(json!({"id":id})).into_response()
        }
        Err(err) => err.into_response(),
    }
}

pub(crate) async fn login_status(
    State(state): State<AppState>,
    AxumPath((account, attempt)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(err) = crate::routes::check_admin(&state, &headers).await {
        return err;
    }
    if !valid_id(&account) || !valid_id(&attempt) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let root = format!("/v1/accounts/{account}/login-attempts/{attempt}");
    let value = match state.wechat.api(&root, Method::GET, None).await {
        Ok(value) => value,
        Err(err) => return err.into_response(),
    };
    let image = if matches!(
        value["state"].as_str(),
        Some("awaiting_scan" | "awaiting_approval")
    ) {
        state
            .wechat
            .request(&format!("{root}/qr"), Method::GET, None)
            .await
            .ok()
            .filter(|bytes| bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
            .map(|bytes| format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
    } else {
        None
    };
    ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(json!({"state":value["state"], "image":image, "pending":login_pending(&value["state"])}))).into_response()
}

async fn poll_receipts(state: &AppState, account: &str) -> Result<bool, Failure> {
    state.wechat.ensure().await?;
    let root = format!("/v1/accounts/{account}");
    let profile = state.wechat.api(&root, Method::GET, None).await?;
    if profile["authenticated"] != true
        || profile["connection"] != "online"
        || profile["profileRecoveryPending"] == true
    {
        return Ok(false);
    }
    let (saved_cursor, listening_started_at) = {
        let mut guard = state.records.write().await;
        let journal = &mut guard.wechat_payment;
        let listening_started_at = *journal
            .first_seen_at
            .entry(account.to_owned())
            .or_insert_with(Utc::now);
        (journal.cursors.get(account).cloned(), listening_started_at)
    };
    let cursor = saved_cursor.as_deref().unwrap_or("0");
    let page = state
        .wechat
        .api(
            &format!("{root}/events?after={cursor}&limit=100"),
            Method::GET,
            None,
        )
        .await?;
    let events = page["items"]
        .as_array()
        .ok_or_else(|| Failure::new("微信收款事件格式不正确"))?;
    let mut checkpoint = cursor;
    for event in events {
        let Some(next) = event["cursor"]
            .as_str()
            .filter(|cursor| cursor.parse::<u64>().is_ok())
        else {
            break;
        };
        let data = &event["data"];
        if matches!(
            event["kind"].as_str(),
            Some("message.committed" | "message.updated")
        ) && (data["threadId"].is_null() || data["threadId"] == SERVICE)
            && data["direction"] != "outgoing"
            && event["createdAt"]
                .as_str()
                .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
                .is_none_or(|at| at.timestamp() >= listening_started_at.timestamp())
            && let Some(mid) = data["messageId"]
                .as_str()
                .filter(|mid| !mid.is_empty() && mid.len() <= 256)
        {
            let mut url = reqwest::Url::parse(HOST).expect("fixed local WeChat URL");
            url.path_segments_mut()
                .expect("hierarchical WeChat URL")
                .extend(["v1", "accounts", account, "messages", mid]);
            match state.wechat.api(url.path(), Method::GET, None).await {
                Ok(message) => {
                    if let Some(receipt) = parse_receipt(&message, account)
                        && receipt.received_since(listening_started_at)
                        && !crate::routes::settle_wechat_receipt(state, &receipt).await
                    {
                        break;
                    }
                }
                Err(err) if err.status == StatusCode::NOT_FOUND => {}
                Err(_) => break,
            }
        }
        checkpoint = next;
    }
    if saved_cursor.as_deref() != Some(checkpoint) {
        state
            .records
            .write()
            .await
            .wechat_payment
            .cursors
            .insert(account.to_owned(), checkpoint.to_owned());
        if !state.persist_site_state_checked().await {
            let mut guard = state.records.write().await;
            if let Some(cursor) = saved_cursor {
                guard
                    .wechat_payment
                    .cursors
                    .insert(account.to_owned(), cursor);
            } else {
                guard.wechat_payment.cursors.remove(account);
            }
            return Err(Failure::new("无法保存微信收款监听进度"));
        }
    }
    Ok(events.len() < 100
        && events
            .last()
            .is_none_or(|event| event["cursor"] == checkpoint))
}

pub(crate) async fn notify_offline(state: &AppState, settings: &Settings) {
    let (smtp, recipients, subject, html) = {
        let guard = state.records.read().await;
        let site = &guard.site_settings;
        if &site.payment.wechat_listener != settings
            || !site.payment.enabled
            || !settings.offline_alert_enabled
            || site.smtp.host.trim().is_empty()
        {
            return;
        }
        let sent = guard
            .wechat_payment
            .offline_notified
            .get(&settings.account_id);
        let mut recipients: Vec<_> = guard
            .admin_notification_recipients()
            .filter(|(id, _)| sent.is_none_or(|sent| !sent.contains(id)))
            .map(|(id, email)| (id, email.to_owned()))
            .collect();
        recipients.sort_by(|a, b| a.1.cmp(&b.1));
        if recipients.is_empty() {
            return;
        }
        let (subject, html) = smtp::render_configured_email(
            &site.smtp,
            smtp::WECHAT_OFFLINE_TEMPLATE,
            None,
            &[
                ("site_name", &site.site_name),
                ("contact_text", &site.contact_text),
            ],
        );
        (site.smtp.clone(), recipients, subject, html)
    };
    let mut emails: Vec<_> = recipients.iter().map(|(_, email)| email.as_str()).collect();
    emails.dedup();
    if smtp::send_smtp_html_email_to_recipients(&smtp, &emails, &subject, &html)
        .await
        .is_ok()
    {
        state
            .records
            .write()
            .await
            .wechat_payment
            .offline_notified
            .entry(settings.account_id.clone())
            .or_default()
            .extend(recipients.into_iter().map(|(id, _)| id));
        state.persist_site_state().await;
    }
}

pub fn spawn(state: AppState) {
    if state.wechat.disabled { return; }
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(3));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut offline_since = None;
        let mut last_notice = None;
        let mut last_account = String::new();
        loop {
            timer.tick().await;
            if state.node_control.paused() { continue; }
            let now = Utc::now();
            let (settings, needed, alert_enabled, expired) = {
                let guard = state.records.read().await;
                let pay = &guard.site_settings.payment;
                let config = &pay.wechat_listener;
                let enabled = pay.enabled && config.enabled;
                if config.account_id.is_empty() {
                    continue;
                }
                let pending = guard.payment_orders.iter().any(|order| {
                    matches!(order.status.as_str(), "pending" | "expired")
                        && order.expires_at + RECEIPT_POLL_GRACE > now
                        && order
                            .wechat_collection
                            .as_ref()
                            .is_some_and(|collection| collection.account_id == config.account_id)
                });
                (
                    config.clone(),
                    enabled || pending,
                    enabled && config.offline_alert_enabled,
                    guard
                        .payment_orders
                        .iter()
                        .any(|order| wechat_order_expired(order, now)),
                )
            };
            if expired {
                let mut guard = state.records.write().await;
                for order in guard
                    .payment_orders
                    .iter_mut()
                    .filter(|order| wechat_order_expired(order, now))
                {
                    order.status = "expired".into();
                    order.qr_code = None;
                }
                drop(guard);
                state.persist_site_state().await;
            }
            if !needed || !valid_id(&settings.account_id) {
                offline_since = None;
                *state.wechat.ready.write().await = None;
                continue;
            }
            if last_account != settings.account_id {
                last_account.clone_from(&settings.account_id);
                offline_since = None;
                last_notice = None;
            }
            if matches!(poll_receipts(&state, &settings.account_id).await, Ok(true)) {
                let recovered = state
                    .records
                    .write()
                    .await
                    .wechat_payment
                    .offline_notified
                    .remove(&settings.account_id)
                    .is_some();
                *state.wechat.ready.write().await =
                    Some((settings.account_id.clone(), std::time::Instant::now()));
                offline_since = None;
                last_notice = None;
                if recovered {
                    state.persist_site_state().await;
                }
            } else {
                *state.wechat.ready.write().await = None;
                let now = std::time::Instant::now();
                let since = offline_since.get_or_insert(now);
                if alert_enabled
                    && now.duration_since(*since) >= Duration::from_secs(30)
                    && last_notice
                        .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(60))
                {
                    last_notice = Some(now);
                    notify_offline(&state, &settings).await;
                }
            }
        }
    });
}

fn wechat_order_expired(order: &PaymentOrderRecord, now: DateTime<Utc>) -> bool {
    order.wechat_collection.is_some() && order.status == "pending" && order.expires_at <= now
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

fn asset() -> Option<(&'static str, &'static str, usize)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some((
            "wx-v2.7.1-linux-x64-gnu",
            "4bc4d57153536f35a6d98179a2439fe2435b15bbb5ba247254164b92a7f53601",
            48839440,
        )),
        ("linux", "aarch64") => Some((
            "wx-v2.7.1-linux-arm64-gnu",
            "163443907fa6a01b0d3c4536b039c3dfaa7bffaae5450e9f45934cdb525b49f6",
            45214424,
        )),
        ("macos", "aarch64") => Some((
            "wx-v2.7.1-darwin-arm64",
            "29a30b79d93cf55b075366df436be0026ff2528f01bfc2e25bfad0e71951c2fa",
            39442496,
        )),
        ("windows", "x86_64") => Some((
            "wx-v2.7.1-win32-x64.exe",
            "d63a9a7c1484d814c6e53b9a0f47353fcad0f7575107666ca3a9b072e28a59d5",
            44316672,
        )),
        ("windows", "aarch64") => Some((
            "wx-v2.7.1-win32-arm64.exe",
            "f1d301566d43594e84200dbd1233bc22f6eea8ccffe34b65a3ee20b0b69539de",
            36375040,
        )),
        _ => None,
    }
}

async fn bounded(mut res: reqwest::Response, limit: usize) -> Result<Vec<u8>, &'static str> {
    let mut data = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| "读取微信运行服务响应失败")? {
        if data.len() + chunk.len() > limit {
            return Err("微信运行服务响应超过大小限制");
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

struct Failure {
    status: StatusCode,
    message: &'static str,
}

impl Failure {
    fn new(message: &'static str) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message,
        }
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(json!({"error": {"message": self.message}})),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    fn receipt_message(account: &str, server_id: &str, amount: &str, at: DateTime<Utc>) -> Value {
        json!({
            "accountId": account, "direction": "incoming", "senderId": SERVICE, "threadId": SERVICE,
            "type":49, "appMessageType":5, "serverId":server_id, "projection":"official-profile", "createdAt":at.to_rfc3339(),
            "link":{"title":format!("[店员消息]收款到账{amount}元")},
            "body":format!("[Link] [店员消息]收款到账{amount}元\n收款金额￥{amount}\n汇总今日第1笔收款，共计￥{amount}"),
        })
    }

    #[test]
    fn only_trusted_incoming_receipts_with_matching_amounts_are_accepted() {
        let mut message = receipt_message("account", "123", "1.00", Utc::now());
        assert_eq!(parse_receipt(&message, "account").unwrap().cents, 100);
        assert!(parse_receipt(&message, "other").is_none());
        message["link"]["title"] = json!("已支付¥1.00");
        assert!(parse_receipt(&message, "account").is_none());
        message["link"]["title"] = json!("[店员消息]收款到账1.01元");
        assert!(parse_receipt(&message, "account").is_none());
        message = receipt_message("account", "123", "1.00", Utc::now());
        message["direction"] = json!("outgoing");
        assert!(parse_receipt(&message, "account").is_none());
        message["direction"] = json!("incoming");
        message["senderId"] = json!("another-sender");
        assert!(parse_receipt(&message, "account").is_none());
    }

    #[test]
    fn recent_unmatched_excludes_history_and_other_accounts() {
        let started_at = Utc::now();
        let make_receipt = |account, id, offset| {
            parse_receipt(
                &receipt_message(account, id, "1.00", started_at + TimeDelta::seconds(offset)),
                account,
            )
            .unwrap()
        };
        let mut journal = Journal {
            first_seen_at: BTreeMap::from([("account".into(), started_at)]),
            unmatched: vec![make_receipt("account", "100", -1)],
            ..Journal::default()
        };
        assert!(journal.recent_unmatched("account").is_empty());
        journal.unmatched.extend([
            make_receipt("account", "101", 1),
            make_receipt("account", "105", 5),
            make_receipt("account", "103", 3),
            make_receipt("account", "102", 2),
            make_receipt("other", "200", 7),
            make_receipt("account", "106", 6),
            make_receipt("account", "104", 4),
        ]);
        let recent = journal.recent_unmatched("account");
        let ids: Vec<_> = recent.iter().map(|receipt| receipt.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "wx:account:106",
                "wx:account:105",
                "wx:account:104",
                "wx:account:103",
                "wx:account:102",
            ]
        );
    }

    #[tokio::test]
    async fn concurrent_orders_reserve_cents_and_only_valid_receipts_credit_once() {
        let state = AppState::new_local("adm");
        let (token, user, _) = state
            .login_with_password("admin", "refract123456", false)
            .await
            .unwrap();
        let initial_balance = {
            let mut guard = state.records.write().await;
            let pay = &mut guard.site_settings.payment;
            pay.enabled = true;
            pay.max_pending_orders = 3;
            pay.wechat_listener = Settings {
                enabled: true,
                account_id: "account".into(),
                generic_qr: "wxp://f2f1/general-fixture".into(),
                fixed_qrs: BTreeMap::from([(100, "wxp://f2f1/fixed-fixture".into())]),
                ..Settings::default()
            };
            guard.tenants[&user.id].balance_nano_cny
        };
        let app = crate::build_app(state.clone());
        let create = || {
            Request::post("/api/payments/orders")
                .header("Authorization", format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .body(Body::from(
                    json!({ "amount_cny":1.0, "provider_type":METHOD }).to_string(),
                ))
                .unwrap()
        };
        let offline = app.clone().oneshot(create()).await.unwrap();
        assert_eq!(offline.status(), StatusCode::SERVICE_UNAVAILABLE);
        *state.wechat.ready.write().await = Some(("account".into(), std::time::Instant::now()));
        let (one, two) = tokio::join!(app.clone().oneshot(create()), app.clone().oneshot(create()));
        for response in [one.unwrap(), two.unwrap()] {
            let status = response.status();
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            assert_eq!(
                status,
                StatusCode::OK,
                "{}",
                String::from_utf8_lossy(&bytes)
            );
        }
        let (current, next) = {
            let guard = state.records.read().await;
            let settings = &guard.site_settings.payment.wechat_listener;
            assert_eq!(
                allocate(settings, &guard.payment_orders, 100, 1000, Utc::now())
                    .unwrap()
                    .0,
                102
            );
            assert_eq!(
                allocate(
                    settings,
                    &guard.payment_orders,
                    100,
                    1000,
                    Utc::now() + TimeDelta::minutes(i64::from(settings.timeout_minutes)),
                )
                .unwrap()
                .0,
                100
            );
            let find = |cents| {
                guard
                    .payment_orders
                    .iter()
                    .find(|order| order.amount_nano_cny == cents * CENT)
                    .unwrap()
                    .clone()
            };
            (find(100), find(101))
        };
        assert!(current.wechat_collection.as_ref().unwrap().fixed_qr);
        assert!(!next.wechat_collection.as_ref().unwrap().fixed_qr);
        let cancel = Request::post(format!("/api/payments/orders/{}/cancel", next.out_trade_no))
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(cancel).await.unwrap().status(),
            StatusCode::OK
        );
        let live = parse_receipt(
            &receipt_message("account", "123", "1.00", Utc::now()),
            "account",
        )
        .unwrap();
        let late = parse_receipt(
            &receipt_message("account", "124", "1.01", Utc::now()),
            "account",
        )
        .unwrap();
        for receipt in [&live, &live, &late] {
            assert!(crate::routes::settle_wechat_receipt(&state, receipt).await);
        }
        let guard = state.records.read().await;
        assert_eq!(
            guard.tenants[&user.id].balance_nano_cny,
            initial_balance + NANO_PER_CNY
        );
        assert_eq!(guard.balance_ledger.len(), 1);
        assert_eq!(guard.wechat_payment.unmatched.len(), 1);
        let settings = &guard.site_settings.payment.wechat_listener;
        let reuse_time = Utc::now();
        assert_eq!(
            allocate(settings, &guard.payment_orders, 100, 1000, reuse_time)
                .unwrap()
                .0,
            100
        );
        assert_eq!(
            allocate(settings, &guard.payment_orders, 101, 1000, reuse_time)
                .unwrap()
                .0,
            101
        );
    }
}
