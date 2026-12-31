use std::{
    collections::HashMap,
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use bytes::Bytes;
use futures_util::{Stream, StreamExt, stream};
use refract_codec::{
    DecodeContext,
    registry::{image_codec, inbound_codec, outbound_codec, passthrough_tap},
};
use refract_ir::{
    CanonicalError, CapabilityFlags, DegradeWarning, ErrorKind, ExecutionPath, FirstByteBarrier,
    IrStreamEvent, NormalizedUsage, Protocol, ProtocolEndpointConfig, RequestMetrics, StopReason,
    UsageUpdateMode,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use crate::{
    auth::CredentialManager,
    profile::{
        ProfileKind, apply_profile_headers, enforce_codex_outbound_headers, is_codex_backend_url,
    },
    proxy::{AccountProxyConfig, HttpClientPool},
    responses_ws::ResponsesWebSocketSession,
};

pub type ByteChunkStream = Pin<Box<dyn Stream<Item = Result<Bytes, CanonicalError>> + Send>>;

/// Account runtime parameters needed by Layer 4 to execute one upstream request.
#[derive(Debug, Clone)]
pub struct UpstreamAccountRuntime {
    pub account_id: String,
    pub public_only: bool,
    pub endpoint: ProtocolEndpointConfig,
    pub capabilities: CapabilityFlags,
    pub proxy: AccountProxyConfig,
    pub profile: ProfileKind,
    /// Per-account machine identity; every request for this account uses it.
    pub device: crate::transport::DeviceProfile,
}

impl UpstreamAccountRuntime {
    /// Wire-level identity derived from the account's profile and device.
    pub fn identity(&self) -> crate::transport::NetworkIdentity {
        crate::transport::NetworkIdentity::new(self.profile, &self.device)
    }

    pub async fn client(&self, clients: &HttpClientPool) -> Result<reqwest::Client, CanonicalError> {
        let identity = self.identity();
        if self.public_only {
            for url in std::iter::once(&self.endpoint.base_url).chain(self.endpoint.overrides.values()) {
                crate::proxy::validate_public_url(url)?;
            }
            clients.client_for_public_network(&self.proxy, &identity).await
        } else {
            clients.client_for_network(&self.proxy, &identity).await
        }
    }

    pub async fn oauth_client(&self, clients: &HttpClientPool) -> Result<reqwest::Client, CanonicalError> {
        if self.public_only && matches!(self.proxy, AccountProxyConfig::Direct) {
            clients.client_for_public().await
        } else {
            clients.client_for_oauth(&self.proxy).await
        }
    }
}

/// Passive 5h/7d rate-limit snapshot extracted from Anthropic / OpenAI Codex response headers.
#[derive(Debug, Clone, Default)]
pub struct UpstreamRateLimitSnapshot {
    pub window_5h_used_pct: Option<f64>,
    pub window_5h_reset_at_secs: Option<i64>,
    pub window_7d_used_pct: Option<f64>,
    pub window_7d_reset_at_secs: Option<i64>,
}

fn hdr_f64(headers: &reqwest::header::HeaderMap, name: &str) -> Option<f64> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<f64>().ok())
}

fn hdr_i64(headers: &reqwest::header::HeaderMap, name: &str) -> Option<i64> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<i64>().ok())
}

fn epoch_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn parse_rate_limit_headers(headers: &reqwest::header::HeaderMap) -> Option<UpstreamRateLimitSnapshot> {
    let mut snap = UpstreamRateLimitSnapshot::default();
    let mut any = false;

    // 1. Anthropic unified headers (`anthropic-ratelimit-unified-5h/7d-utilization`, `-reset`)
    if let Some(u5) = hdr_f64(headers, "anthropic-ratelimit-unified-5h-utilization") {
        snap.window_5h_used_pct = Some(if u5 <= 1.0 { u5 * 100.0 } else { u5 });
        any = true;
    }
    if let Some(r5) = hdr_i64(headers, "anthropic-ratelimit-unified-5h-reset") {
        snap.window_5h_reset_at_secs = Some(r5);
        any = true;
    }
    if let Some(u7) = hdr_f64(headers, "anthropic-ratelimit-unified-7d-utilization") {
        snap.window_7d_used_pct = Some(if u7 <= 1.0 { u7 * 100.0 } else { u7 });
        any = true;
    }
    if let Some(r7) = hdr_i64(headers, "anthropic-ratelimit-unified-7d-reset") {
        snap.window_7d_reset_at_secs = Some(r7);
        any = true;
    }

    // 2. OpenAI Codex headers (`x-codex-primary-*`, `x-codex-secondary-*`), normalized strictly by window-minutes
    // (`<= 360m` -> 5h, `>= 1440m` -> 7d; only fallback by position when window-minutes is absent).
    let now_secs = epoch_now_secs();
    for prefix in ["x-codex-primary", "x-codex-secondary"] {
        let Some(pct) = hdr_f64(headers, &format!("{prefix}-used-percent")) else {
            continue;
        };
        let reset_at = hdr_i64(headers, &format!("{prefix}-reset-after-seconds"))
            .map(|sec| now_secs + sec.max(0));
        let win_mins = hdr_i64(headers, &format!("{prefix}-window-minutes"));
        let is_7d = match win_mins {
            Some(m) if m >= 1440 => true,
            Some(m) if m <= 360 => false,
            _ => prefix == "x-codex-secondary",
        };
        if is_7d {
            snap.window_7d_used_pct = Some(pct);
            snap.window_7d_reset_at_secs = reset_at.or(snap.window_7d_reset_at_secs);
        } else {
            snap.window_5h_used_pct = Some(pct);
            snap.window_5h_reset_at_secs = reset_at.or(snap.window_5h_reset_at_secs);
        }
        any = true;
    }

    if any { Some(snap) } else { None }
}

/// Computes exact rate-limit cooldown duration from headers + body, aligning with LinkSyncx.
pub fn compute_rate_limit_retry_after_ms(
    headers: &reqwest::header::HeaderMap,
    body: &str,
    rl: Option<&UpstreamRateLimitSnapshot>,
) -> Option<u64> {
    let now_secs = epoch_now_secs();
    if let Some(snap) = rl {
        let mut best_reset: Option<i64> = None;
        if snap.window_5h_used_pct.is_some_and(|p| p >= 100.0)
            && let Some(r5) = snap.window_5h_reset_at_secs
            && r5 > now_secs
        {
            best_reset = Some(best_reset.map_or(r5, |prev| prev.max(r5)));
        }
        if snap.window_7d_used_pct.is_some_and(|p| p >= 100.0)
            && let Some(r7) = snap.window_7d_reset_at_secs
            && r7 > now_secs
        {
            best_reset = Some(best_reset.map_or(r7, |prev| prev.max(r7)));
        }
        if let Some(ts) = best_reset {
            return Some(((ts - now_secs).clamp(1, 7 * 86_400) as u64) * 1000);
        }
    }

    if let Some(value) = headers.get("retry-after").and_then(|value| value.to_str().ok()) {
        let value = value.trim();
        let seconds = value.parse::<u64>().ok().or_else(|| {
            httpdate::parse_http_date(value).ok().map(|retry_at| {
                let delay = retry_at.duration_since(SystemTime::now()).unwrap_or_default();
                delay.as_secs() + u64::from(delay.subsec_nanos() != 0)
            })
        });
        if let Some(seconds) = seconds {
            return Some(seconds.min(7 * 86_400) * 1000);
        }
    }

    if let Ok(val) = serde_json::from_str::<Value>(body) {
        let err_obj = val.get("error").unwrap_or(&val);
        if let Some(secs) = err_obj.get("resets_in_seconds").and_then(Value::as_i64)
            && secs > 0
        {
            return Some((secs.min(7 * 86_400) as u64) * 1000);
        }
        if let Some(ts) = err_obj.get("resets_at").and_then(Value::as_i64)
            && ts > now_secs
        {
            return Some(((ts - now_secs).clamp(1, 7 * 86_400) as u64) * 1000);
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct NonStreamOutcome {
    pub aggregated_stream: bool,
    pub body: Bytes,
    pub usage: NormalizedUsage,
    pub metrics: RequestMetrics,
    pub warnings: Vec<DegradeWarning>,
    pub execution_path: ExecutionPath,
    pub upstream_protocol: Protocol,
    pub rate_limits: Option<UpstreamRateLimitSnapshot>,
    pub codex_turn_state: Option<String>,
}

#[derive(Debug, Clone)]
pub struct StreamAuditReport {
    pub usage: NormalizedUsage,
    pub metrics: RequestMetrics,
    pub stop_reason: Option<StopReason>,
    pub warnings: Vec<DegradeWarning>,
    pub terminal_error: Option<CanonicalError>,
    pub barrier: FirstByteBarrier,
    pub rate_limits: Option<UpstreamRateLimitSnapshot>,
}

pub struct UpstreamStreamOutcome {
    pub stream: ByteChunkStream,
    pub audit_rx: oneshot::Receiver<StreamAuditReport>,
    pub warnings: Vec<DegradeWarning>,
    pub execution_path: ExecutionPath,
    pub upstream_protocol: Protocol,
    pub codex_turn_state: Option<String>,
}

/// Parameters for one upstream chat/image call executed by `UpstreamDriver`.
#[derive(Debug, Clone)]
pub struct UpstreamCall {
    pub ingress: Protocol,
    pub upstream: Protocol,
    pub execution_path: ExecutionPath,
    pub model: String,
    pub raw_body: Bytes,
    pub extra_headers: Vec<(String, String)>,
    pub path_suffix: Option<String>,
    pub receipt_hook: Option<ReceiptHook>,
}

type ReceiptFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;
type ReceiptCallback = dyn Fn(String) -> ReceiptFuture + Send + Sync;

/// Called for every HTTP response, including a response the gateway will retry.
#[derive(Clone)]
pub struct ReceiptHook(pub Arc<ReceiptCallback>);

impl ReceiptHook {
    pub async fn observe(&self, response: &reqwest::Response) {
        if crate::probe::is_a6_endpoint(response.url())
            && let Some(id) = response.headers().get("x-oneapi-request-id").and_then(|value| value.to_str().ok())
            && !id.is_empty() && id.len() <= 64 && !id.contains(',')
        {
            (self.0)(id.to_owned()).await;
        }
    }
}

impl std::fmt::Debug for ReceiptHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReceiptHook")
    }
}

fn append_url_suffix(url: String, suffix: Option<&str>) -> String {
    let Some(suf) = suffix.map(str::trim).filter(|s| !s.is_empty()) else {
        return url;
    };
    if let Some((path_part, query_part)) = url.split_once('?') {
        let clean_path = path_part.trim_end_matches('/');
        let suf_norm = if suf.starts_with('/') {
            suf.to_string()
        } else {
            format!("/{suf}")
        };
        if clean_path.ends_with(&suf_norm) {
            url
        } else {
            format!("{clean_path}{suf_norm}?{query_part}")
        }
    } else {
        let clean = url.trim_end_matches('/');
        let suf_norm = if suf.starts_with('/') {
            suf.to_string()
        } else {
            format!("/{suf}")
        };
        if clean.ends_with(&suf_norm) {
            url
        } else {
            format!("{clean}{suf_norm}")
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeWebTool {
    Search,
    Fetch,
}

impl NativeWebTool {
    pub fn from_suffix(suffix: &str) -> Option<Self> {
        match suffix {
            "/tools/search" => Some(Self::Search),
            "/tools/fetch" => Some(Self::Fetch),
            _ => None,
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Search => "/tools/search",
            Self::Fetch => "/tools/fetch",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Search => "DeepSeek 原生搜索",
            Self::Fetch => "DeepSeek 网页读取",
        }
    }

    pub fn upstream_url(self, base: &str) -> Option<String> {
        let mut url = reqwest::Url::parse(base).ok()?;
        let supported_origin = matches!((self, url.host_str()),
            (_, Some("kedaya.ai")) | (Self::Search, Some("api.deepseek.com")));
        if url.scheme() != "https" || !supported_origin
            || url.port().is_some() || !url.username().is_empty() || url.password().is_some()
            || url.query().is_some() || url.fragment().is_some()
            || !matches!(url.path().trim_end_matches('/'), "" | "/v1")
        {
            return None;
        }
        url.set_path(&format!("/v1{}", self.suffix()));
        Some(url.into())
    }

    pub fn configured_upstream_url(self, base: &str) -> Option<String> {
        crate::proxy::validate_public_url(base).ok()?;
        let mut url = reqwest::Url::parse(base).ok()?;
        if url.scheme() != "https" || url.query().is_some() || url.fragment().is_some() {
            return None;
        }
        let root = url.path().trim_end_matches('/');
        let versioned = if root.ends_with("/v1") { root.to_owned() } else { format!("{root}/v1") };
        url.set_path(&format!("{versioned}{}", self.suffix()));
        Some(url.into())
    }

    fn billable_calls(self, value: &Value) -> Option<u32> {
        if value.get("error").is_some_and(|error| !error.is_null()) {
            return None;
        }
        match self {
            Self::Search => value.get("results")?.as_array().map(|results| u32::from(!results.is_empty())),
            Self::Fetch => value.get("content")?.as_str().map(|content| u32::from(!content.trim().is_empty())),
        }
    }
}

#[cfg(test)]
#[test]
fn configured_web_tools_accept_custom_https_origins() {
    let tool = NativeWebTool::Fetch;
    assert_eq!(tool.configured_upstream_url("https://example.com/compat/v1/").as_deref(),
        Some("https://example.com/compat/v1/tools/fetch"));
    assert_eq!(tool.configured_upstream_url("https://api.deepseek.com").as_deref(),
        Some("https://api.deepseek.com/v1/tools/fetch"));
    for url in [
        "http://example.com", "https://localhost", "https://127.0.0.1",
        "https://user@example.com", "https://example.com/v1?q=1",
    ] {
        assert!(tool.configured_upstream_url(url).is_none(), "{url}");
    }
    assert!(tool.upstream_url("https://example.com").is_none());
}

#[cfg(test)]
#[test]
fn native_web_tools_count_requests_with_results() {
    use serde_json::json;
    let search = NativeWebTool::Search;
    let fetch = NativeWebTool::Fetch;
    assert_eq!(search.billable_calls(&json!({"results": []})), Some(0));
    assert_eq!(search.billable_calls(&json!({"results": [{}, {}, {}]})), Some(1));
    assert_eq!(fetch.billable_calls(&json!({"content": "  "})), Some(0));
    assert_eq!(fetch.billable_calls(&json!({"content": "text".repeat(5000)})), Some(1));
    assert_eq!(search.billable_calls(&json!({"error": {"message": "bad"}, "results": []})), None);
    assert_eq!(fetch.billable_calls(&json!({"data": "invalid"})), None);
}

fn validate_converted_request(raw: &[u8], ingress: Protocol, upstream: Protocol) -> Result<(), CanonicalError> {
    let value: Value = serde_json::from_slice(raw)
        .map_err(|error| CanonicalError::bad_request(format!("invalid JSON body: {error}")))?;
    let gemini_config = value.get("generationConfig").or_else(|| value.get("generation_config"));
    let non_null = |key: &str| value.get(key).is_some_and(|value| !value.is_null());
    if ingress == Protocol::OpenAiResponses && value.get("tools").and_then(Value::as_array)
        .into_iter().flatten().any(|tool| {
            let kind = tool["type"].as_str().unwrap_or_default();
            kind != "function" && kind != "web_search" && !kind.starts_with("web_search_")
        })
    {
        return Err(CanonicalError::capability_unsupported("该原生工具需要 Responses 直连"));
    }
    if matches!(upstream, Protocol::GeminiGenAi | Protocol::AnthropicMessages) {
        for item in ["input", "messages"].iter().filter_map(|name| value.get(name).and_then(Value::as_array)).flatten() {
            if item["content"].as_array().into_iter().flatten()
                .any(|part| part.get("file_id").is_some() || part["file"].get("file_id").is_some())
            {
                return Err(CanonicalError::capability_unsupported("目标协议无法使用原平台的 file_id"));
            }
        }
    }
    let feature = match ingress {
        Protocol::GeminiGenAi if upstream != Protocol::GeminiGenAi => {
            if non_null("cachedContent") || non_null("cached_content") { Some("Gemini cachedContent") }
            else if non_null("safetySettings") || non_null("safety_settings") { Some("Gemini safetySettings") }
            else if gemini_config.is_some_and(|config| config.get("candidateCount")
                .or_else(|| config.get("candidate_count")).and_then(Value::as_u64).is_some_and(|count| count > 1)) {
                Some("Gemini candidateCount > 1")
            } else if gemini_config.is_some_and(|config| config.get("responseLogprobs")
                .or_else(|| config.get("response_logprobs")).and_then(Value::as_bool) == Some(true)) {
                Some("Gemini responseLogprobs")
            } else { None }
        }
        Protocol::OpenAiChat if upstream != Protocol::OpenAiChat => {
            if value.get("logprobs").and_then(Value::as_bool) == Some(true) { Some("Chat logprobs") }
            else if value.get("n").and_then(Value::as_u64).is_some_and(|n| n > 1) { Some("Chat n > 1") }
            else { None }
        }
        Protocol::OpenAiResponses if upstream != Protocol::OpenAiResponses && non_null("conversation") => Some("Responses conversation"),
        _ => None,
    };
    match feature {
        Some(feature) => Err(CanonicalError::capability_unsupported(format!("{feature} 需要同协议直连渠道"))),
        None => Ok(()),
    }
}

/// Streaming `v1internal` SSE → plain Gemini SSE byte stream.
fn unwrap_v1internal_stream(inner: ByteChunkStream) -> ByteChunkStream {
    let state = (inner, crate::antigravity::SseUnwrapper::new(), false);
    Box::pin(stream::unfold(state, |(mut inner, mut unwrapper, done)| async move {
        if done {
            return None;
        }
        loop {
            match inner.next().await {
                Some(Ok(chunk)) => {
                    let out = unwrapper.push(&chunk);
                    if out.is_empty() {
                        continue;
                    }
                    return Some((Ok(Bytes::from(out)), (inner, unwrapper, false)));
                }
                Some(Err(error)) => return Some((Err(error), (inner, unwrapper, true))),
                None => {
                    let tail = unwrapper.finish();
                    if tail.is_empty() {
                        return None;
                    }
                    return Some((Ok(Bytes::from(tail)), (inner, unwrapper, true)));
                }
            }
        }
    }))
}

/// Layer 4 driver combining CredentialManager + HttpClientPool + Profile + Codec FastPath/IrPath.
pub struct UpstreamDriver {
    clients: Arc<HttpClientPool>,
    creds: Arc<CredentialManager>,
    request_timeout: Duration,
    last_rate_limits: Mutex<HashMap<String, UpstreamRateLimitSnapshot>>,
    last_raw_error_bodies: Mutex<HashMap<String, String>>,
}

impl UpstreamDriver {
    async fn apply_codex_service_tier(
        &self, account: &UpstreamAccountRuntime, protocol: Protocol, body: Bytes,
    ) -> Bytes {
        let Some(tier) = account.endpoint.codex_service_tier else { return body; };
        if protocol != Protocol::OpenAiResponses
            || self.creds.oauth_provider(&account.account_id).await != Some(crate::OAuthProvider::ChatGptCodex)
        {
            return body;
        }
        let Ok(mut value) = serde_json::from_slice::<Value>(&body) else { return body; };
        let Some(object) = value.as_object_mut() else { return body; };
        object.insert("service_tier".into(), Value::String(tier.as_str().into()));
        serde_json::to_vec(&value).map(Bytes::from).unwrap_or(body)
    }

    pub fn new(clients: Arc<HttpClientPool>, creds: Arc<CredentialManager>) -> Self {
        Self {
            clients,
            creds,
            request_timeout: Duration::from_secs(300),
            last_rate_limits: Mutex::new(HashMap::new()),
            last_raw_error_bodies: Mutex::new(HashMap::new()),
        }
    }

    pub fn take_rate_limits(&self, account_id: &str) -> Option<UpstreamRateLimitSnapshot> {
        self.last_rate_limits
            .lock()
            .ok()
            .and_then(|mut m| m.remove(account_id))
    }

    pub fn take_raw_error_body(&self, account_id: &str) -> Option<String> {
        self.last_raw_error_bodies
            .lock()
            .ok()
            .and_then(|mut m| m.remove(account_id))
    }

    /// `{base}/v1internal:{action}[?alt=sse]` for an Antigravity account.
    fn antigravity_forward_url(base_url: &str, streaming: bool) -> String {
        let bases = crate::antigravity::forward_bases_for(base_url);
        let base = bases
            .first()
            .cloned()
            .unwrap_or_else(|| crate::antigravity::PROD_BASE_URL.to_string());
        let action = if streaming {
            "streamGenerateContent"
        } else {
            "generateContent"
        };
        crate::antigravity::action_url(&base, action, streaming)
    }

    /// Pinned project + device for an Antigravity account.
    ///
    /// Errors when an Antigravity account has no project yet: a `v1internal` call
    /// without `project` is rejected upstream, and silently failing over would hide
    /// a half-onboarded account.
    async fn antigravity_context_for(
        &self,
        account: &UpstreamAccountRuntime,
        protocol: Protocol,
    ) -> Result<Option<crate::antigravity::AntigravityContext>, CanonicalError> {
        if !matches!(protocol, Protocol::GeminiGenAi | Protocol::GeminiImage) {
            return Ok(None);
        }
        if let Some(context) = self.creds.antigravity_context(&account.account_id).await {
            return Ok(Some(context));
        }
        if self.creds.is_antigravity_account(&account.account_id).await {
            return Err(CanonicalError::new(
                ErrorKind::UpstreamAuthExpired,
                401,
                "Antigravity 账号缺少项目 ID，请重新登录授权或刷新账号",
            ));
        }
        Ok(None)
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    pub async fn send_chat_non_stream(
        &self,
        account: &UpstreamAccountRuntime,
        call: UpstreamCall,
        decode_ctx: &DecodeContext,
    ) -> Result<NonStreamOutcome, CanonicalError> {
        self.send_chat_sync(account, call, decode_ctx, false).await
    }

    pub async fn send_native_web_tool(
        &self,
        account: &UpstreamAccountRuntime,
        call: UpstreamCall,
        tool: NativeWebTool,
        configured: bool,
    ) -> Result<NonStreamOutcome, CanonicalError> {
        let started = Instant::now();
        let url = if configured {
            tool.configured_upstream_url(&account.endpoint.base_url)
        } else {
            tool.upstream_url(&account.endpoint.base_url)
        }
        .filter(|_| call.ingress == Protocol::OpenAiChat && call.upstream == Protocol::OpenAiChat
            && call.execution_path == ExecutionPath::FastPath)
        .ok_or_else(|| CanonicalError::capability_unsupported(format!("渠道未开放{}", tool.label())))?;
        let public_runtime;
        let account = if configured {
            public_runtime = UpstreamAccountRuntime {
                public_only: true,
                endpoint: ProtocolEndpointConfig::new(&account.endpoint.base_url),
                ..account.clone()
            };
            &public_runtime
        } else {
            account
        };
        let resp = self.send_with_auth_retry_timeout(
            account, (call.ingress, call.upstream), &url, call.raw_body, Vec::new(),
            (Some(Duration::from_secs(30)), call.receipt_hook.as_ref()),
        ).await?;
        let rate_limits = parse_rate_limit_headers(resp.headers());
        let body = resp.bytes().await.map_err(|_| CanonicalError::new(
            ErrorKind::StreamInterrupted, 502, format!("读取上游{}结果失败", tool.label()),
        ))?;
        let Some(calls) = serde_json::from_slice::<Value>(&body).ok()
            .and_then(|value| tool.billable_calls(&value)) else
        {
            return Err(CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, format!("上游未返回有效的{}结果", tool.label())));
        };
        let elapsed = started.elapsed().as_millis() as u64;
        Ok(NonStreamOutcome {
            aggregated_stream: false,
            body, usage: NormalizedUsage { web_search_calls: calls, ..Default::default() },
            metrics: RequestMetrics { ttft_ms: Some(elapsed), total_duration_ms: elapsed },
            warnings: Vec::new(), execution_path: call.execution_path,
            upstream_protocol: call.upstream, rate_limits, codex_turn_state: None,
        })
    }

    pub async fn send_chat_sync(
        &self,
        account: &UpstreamAccountRuntime,
        call: UpstreamCall,
        decode_ctx: &DecodeContext,
        prefer_stream: bool,
    ) -> Result<NonStreamOutcome, CanonicalError> {
        let started = Instant::now();
        if let Some(tool) = call.path_suffix.as_deref().and_then(NativeWebTool::from_suffix) {
            return self.send_native_web_tool(account, call, tool, false).await;
        }
        let session_hint = crate::antigravity::session_hint_from_body(&call.raw_body);
        let mut extra_headers = call.extra_headers;
        let (outbound_body, warnings) = match call.execution_path {
            ExecutionPath::FastPath => (call.raw_body, Vec::new()),
            ExecutionPath::IrPath => {
                let enc = encode_transcoded_request(
                    account, call.ingress, call.upstream, &call.raw_body, decode_ctx, false,
                )?;
                for (key, value) in enc.extra_headers {
                    if !extra_headers.iter().any(|(name, _)| name.eq_ignore_ascii_case(&key)) {
                        extra_headers.push((key, value));
                    }
                }
                (enc.body, enc.warnings)
            }
        };

        let is_edit_op = serde_json::from_slice::<Value>(&outbound_body)
            .ok()
            .and_then(|v| v.get("image").cloned())
            .is_some();
        let antigravity = self.antigravity_context_for(account, call.upstream).await?;
        let mut url = match &antigravity {
            Some(_) => Self::antigravity_forward_url(&account.endpoint.base_url, false),
            None => account
                .endpoint
                .resolve_url(call.upstream, Some(&call.model), false),
        };
        if call.upstream == Protocol::OpenAiResponses {
            url = append_url_suffix(url, call.path_suffix.as_deref());
        }
        if is_edit_op && call.upstream == Protocol::OpenAiImage && url.ends_with("/images/generations")
        {
            url = format!(
                "{}/images/edits",
                url.trim_end_matches("/images/generations")
            );
        }
        // ChatGPT Codex `/backend-api/codex/responses` rejects `"stream": false`; transparently
        // send `"stream": true` and aggregate the terminal `response.completed` SSE payload back
        // into a single JSON response when the caller requested non-streaming mode.
        let codex_force_stream = is_codex_backend_url(&url)
            && call.upstream == Protocol::OpenAiResponses
            && call.path_suffix.as_deref() != Some("/compact");
        let can_aggregate = call.path_suffix.is_none() && antigravity.is_none() && call.upstream.supports_streaming();
        let mut aggregate = codex_force_stream || (prefer_stream && can_aggregate);
        let mut retried_mode = false;
        // Antigravity expects a Gemini body wrapped into the `v1internal` envelope
        // (`project` / `requestId` / `model` / `request`).
        let outbound_body = match &antigravity {
            Some(context) => {
                let mut options = crate::antigravity::WrapOptions::new(
                    &context.project_id,
                    &call.model,
                    &account.account_id,
                );
                options.request_type = crate::antigravity::request_type_for(&outbound_body);
                options.session_hint = session_hint.as_deref();
                crate::antigravity::wrap_request(&outbound_body, &options)?
            }
            None => outbound_body,
        };

        let resp = loop {
            let (body, mut headers) = (outbound_body.clone(), extra_headers.clone());
            let body = if aggregate {
                headers.retain(|(name, _)| !name.eq_ignore_ascii_case("accept"));
                headers.push(("accept".into(), "text/event-stream".into()));
                if call.upstream == Protocol::GeminiGenAi {
                    url = account.endpoint.resolve_url(call.upstream, Some(&call.model), true);
                    body
                } else {
                    streaming_body(body, call.upstream)?
                }
            } else {
                body
            };
            let result = self.send_with_auth_retry_timeout(
                account, (call.ingress, call.upstream), &url, body, headers,
                (Some(Duration::from_secs(120)), call.receipt_hook.as_ref()),
            ).await;
            match result {
                Err(error) if can_aggregate && !retried_mode && !aggregate && requires_stream(&error) => {
                    retried_mode = true;
                    aggregate = true;
                }
                Err(error) if prefer_stream && aggregate && !codex_force_stream && !retried_mode
                    && stream_rejected(&error) =>
                {
                    retried_mode = true;
                    aggregate = false;
                    url = account.endpoint.resolve_url(call.upstream, Some(&call.model), false);
                }
                other => break other?,
            }
        };

        let rate_limits = parse_rate_limit_headers(resp.headers());
        let codex_turn_state = read_codex_turn_state(&url, resp.headers());
        let is_sse_ct = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.to_ascii_lowercase().contains("text/event-stream"));
        let raw_bytes = resp.bytes().await.map_err(|e| {
            CanonicalError::new(
                ErrorKind::StreamInterrupted,
                502,
                format!("failed reading upstream response body: {e}"),
            )
        })?;
        let aggregated_stream = (is_sse_ct || aggregate) && (can_aggregate || codex_force_stream)
            && !raw_bytes.trim_ascii_start().starts_with(b"{");
        let raw_resp = if antigravity.is_some() {
            crate::antigravity::unwrap_response(&raw_bytes)
        } else if aggregated_stream {
            crate::aggregate::aggregate(&raw_bytes, call.upstream)?
        } else {
            raw_bytes
        };
        let total_ms = started.elapsed().as_millis() as u64;

        let out_codec = outbound_codec(call.upstream)?;
        let ir_resp = out_codec.decode_response(&raw_resp)?;
        let usage = ir_resp.usage.clone();

        let final_body = match call.execution_path {
            ExecutionPath::FastPath => raw_resp,
            ExecutionPath::IrPath => inbound_codec(call.ingress)?.encode_response(&ir_resp)?,
        };

        Ok(NonStreamOutcome {
            aggregated_stream,
            body: final_body,
            usage,
            metrics: RequestMetrics {
                ttft_ms: Some(total_ms),
                total_duration_ms: total_ms,
            },
            warnings,
            execution_path: call.execution_path,
            upstream_protocol: call.upstream,
            rate_limits,
            codex_turn_state,
        })
    }

    pub async fn send_chat_stream(
        &self,
        account: &UpstreamAccountRuntime,
        call: UpstreamCall,
        decode_ctx: &DecodeContext,
    ) -> Result<UpstreamStreamOutcome, CanonicalError> {
        self.send_chat_stream_with_transport(account, call, decode_ctx, None).await
    }

    pub async fn send_chat_stream_with_transport(
        &self,
        account: &UpstreamAccountRuntime,
        call: UpstreamCall,
        decode_ctx: &DecodeContext,
        websocket: Option<&ResponsesWebSocketSession>,
    ) -> Result<UpstreamStreamOutcome, CanonicalError> {
        let started = Instant::now();
        let session_hint = crate::antigravity::session_hint_from_body(&call.raw_body);
        let (outbound_body, warnings, mut extra_headers) = match call.execution_path {
            ExecutionPath::FastPath => {
                let body = if call.upstream == Protocol::OpenAiChat {
                    request_chat_stream_usage(call.raw_body)
                } else {
                    call.raw_body
                };
                (body, Vec::new(), Vec::new())
            }
            ExecutionPath::IrPath => {
                let enc = encode_transcoded_request(
                    account, call.ingress, call.upstream, &call.raw_body, decode_ctx, true,
                )?;
                (enc.body, enc.warnings, enc.extra_headers)
            }
        };
        for (k, v) in call.extra_headers {
            if !extra_headers.iter().any(|(ek, _)| ek.eq_ignore_ascii_case(&k)) {
                extra_headers.push((k, v));
            }
        }

        let antigravity = self.antigravity_context_for(account, call.upstream).await?;
        let outbound_body = match &antigravity {
            Some(context) => {
                let mut options = crate::antigravity::WrapOptions::new(
                    &context.project_id,
                    &call.model,
                    &account.account_id,
                );
                options.request_type = crate::antigravity::request_type_for(&outbound_body);
                options.session_hint = session_hint.as_deref();
                crate::antigravity::wrap_request(&outbound_body, &options)?
            }
            None => outbound_body,
        };

        let mut url = match &antigravity {
            Some(_) => Self::antigravity_forward_url(&account.endpoint.base_url, true),
            None => account
                .endpoint
                .resolve_url(call.upstream, Some(&call.model), true),
        };
        if call.upstream == Protocol::OpenAiResponses {
            url = append_url_suffix(url, call.path_suffix.as_deref());
        }
        let (rate_limits, codex_turn_state, byte_stream, transport): (_, _, ByteChunkStream, _) = if let Some(session) =
            websocket.filter(|_| call.upstream == Protocol::OpenAiResponses && call.path_suffix.is_none())
        {
            let (headers, stream) = self.send_responses_ws(
                session, account, call.ingress, &url, outbound_body, &extra_headers,
            ).await?;
            (parse_rate_limit_headers(&headers), None, stream, "WebSocket".to_owned())
        } else {
            let resp = self
                .send_with_auth_retry_timeout(
                    account, (call.ingress, call.upstream), &url, outbound_body, extra_headers,
                    (None, call.receipt_hook.as_ref()),
                )
                .await?;
            let rate_limits = parse_rate_limit_headers(resp.headers());
            let codex_turn_state = read_codex_turn_state(&url, resp.headers());
            let http_version = resp.version();
            let stream = resp.bytes_stream().map(move |item| {
                item.map_err(|err| CanonicalError::new(
                    ErrorKind::StreamInterrupted, 502,
                    format!("upstream {http_version:?} stream read error: {}", err.without_url()),
                ))
            });
            (rate_limits, codex_turn_state, Box::pin(stream), format!("{http_version:?}"))
        };
        // Strip the `v1internal` SSE envelope before the codec layer sees events.
        let byte_stream: ByteChunkStream = if antigravity.is_some() {
            unwrap_v1internal_stream(byte_stream)
        } else {
            byte_stream
        };
        let (audit_tx, audit_rx) = oneshot::channel();
        let warnings_clone = warnings.clone();

        let mut out_stream: ByteChunkStream = match call.execution_path {
            ExecutionPath::FastPath => {
                let tap = passthrough_tap(call.upstream)?;
                Box::pin(async_stream_fast_path(
                    started,
                    byte_stream,
                    tap,
                    warnings_clone,
                    rate_limits,
                    call.upstream == Protocol::OpenAiResponses,
                    audit_tx,
                ))
            }
            ExecutionPath::IrPath => {
                let decoder = outbound_codec(call.upstream)?.new_stream_decoder();
                let encoder = inbound_codec(call.ingress)?.new_stream_encoder();
                Box::pin(async_stream_ir_path(
                    started,
                    byte_stream,
                    decoder,
                    encoder,
                    warnings_clone,
                    (rate_limits, call.upstream == Protocol::OpenAiResponses),
                    audit_tx,
                ))
            }
        };

        let first = match out_stream.next().await {
            Some(Ok(chunk)) => chunk,
            Some(Err(mut err)) => {
                if err.kind == ErrorKind::StreamInterrupted {
                    err.kind = ErrorKind::UpstreamUnavailable;
                }
                return Err(err);
            }
            None => return Err(CanonicalError::new(
                ErrorKind::UpstreamUnavailable,
                502,
                format!("upstream {transport} stream ended before producing output"),
            )),
        };

        Ok(UpstreamStreamOutcome {
            stream: Box::pin(futures_util::stream::once(async move { Ok(first) }).chain(out_stream)),
            audit_rx,
            warnings,
            execution_path: call.execution_path,
            upstream_protocol: call.upstream,
            codex_turn_state,
        })
    }

    async fn send_responses_ws(
        &self,
        session: &ResponsesWebSocketSession,
        account: &UpstreamAccountRuntime,
        ingress: Protocol,
        url: &str,
        body: Bytes,
        extra_headers: &[(String, String)],
    ) -> Result<(reqwest::header::HeaderMap, ByteChunkStream), CanonicalError> {
        if account.public_only {
            crate::proxy::validate_public_url(url)?;
        }
        let client = account.oauth_client(&self.clients).await?;
        let protocol = Protocol::OpenAiResponses;
        let body = self.apply_codex_service_tier(account, protocol, body).await;
        let (body, prompt_cache_key) = prepare_responses_body(url, ingress, protocol, body);
        for attempt in 0..2 {
            let mut headers = self.request_headers(
                account, protocol, url, extra_headers, prompt_cache_key.as_deref(),
            ).await?;
            headers.retain(|(name, _)| !["accept", "content-type", "openai-beta"]
                .iter().any(|key| name.eq_ignore_ascii_case(key)));
            headers.push(("openai-beta".into(), "responses_websockets=2026-02-06".into()));
            let result: Result<(_, ByteChunkStream), _> =
                match session.send(&client, &account.account_id, url, &headers, &body, self.request_timeout).await {
                    Ok((headers, mut stream)) => match stream.next().await {
                        Some(Err(error)) if error.http_status == 401 => Err(error),
                        first => Ok((headers, Box::pin(futures_util::stream::iter(first).chain(stream)))),
                    },
                    Err(error) => Err(error),
                };
            match result {
                Err(error) if attempt == 0 && error.http_status == 401 => {
                    let Some(rejected_token) = bearer_token(&headers) else { return Err(error); };
                    if !self.creds.refresh_after_unauthorized(&account.account_id, rejected_token).await? {
                        return Err(error);
                    }
                }
                result => return result,
            }
        }
        unreachable!("WebSocket authentication can only retry once");
    }

    pub async fn send_image(
        &self,
        account: &UpstreamAccountRuntime,
        call: UpstreamCall,
    ) -> Result<NonStreamOutcome, CanonicalError> {
        let started = Instant::now();
        let session_hint = crate::antigravity::session_hint_from_body(&call.raw_body);
        let (outbound_body, warnings) = match call.execution_path {
            ExecutionPath::FastPath => (call.raw_body, Vec::new()),
            ExecutionPath::IrPath => {
                let ir_req = image_codec(call.ingress)?.decode_image_request(&call.raw_body)?;
                let enc = image_codec(call.upstream)?.encode_image_request(&ir_req)?;
                (enc.body, enc.warnings)
            }
        };

        let is_edit_op = call.path_suffix.as_deref() == Some("/edits")
            || serde_json::from_slice::<Value>(&outbound_body)
                .is_ok_and(|value| value.get("image").is_some());
        let antigravity = self.antigravity_context_for(account, call.upstream).await?;
        let mut url = match &antigravity {
            Some(_) => Self::antigravity_forward_url(&account.endpoint.base_url, false),
            None => account
                .endpoint
                .resolve_url(call.upstream, Some(&call.model), false),
        };
        if call.upstream == Protocol::OpenAiResponses {
            url = append_url_suffix(url, call.path_suffix.as_deref());
        }
        if is_edit_op && call.upstream == Protocol::OpenAiImage && url.ends_with("/images/generations")
        {
            url = format!(
                "{}/images/edits",
                url.trim_end_matches("/images/generations")
            );
        }
        let outbound_body = match &antigravity {
            Some(context) => {
                let mut options = crate::antigravity::WrapOptions::new(
                    &context.project_id,
                    &call.model,
                    &account.account_id,
                );
                options.request_type = crate::antigravity::request_type_for(&outbound_body);
                options.session_hint = session_hint.as_deref();
                crate::antigravity::wrap_request(&outbound_body, &options)?
            }
            None => outbound_body,
        };
        let timeout = Duration::from_secs(600);
        let resp = self
            .send_with_auth_retry_timeout(
                account,
                (call.ingress, call.upstream),
                &url,
                outbound_body,
                call.extra_headers,
                (Some(timeout), call.receipt_hook.as_ref()),
            )
            .await?;
        let raw_resp = resp.bytes().await.map_err(|e| {
            if e.is_timeout() {
                return upstream_timeout(timeout);
            }
            CanonicalError::new(
                ErrorKind::StreamInterrupted,
                502,
                format!("failed reading image response: {e}"),
            )
        })?;
        let raw_resp = if antigravity.is_some() {
            crate::antigravity::unwrap_response(&raw_resp)
        } else {
            raw_resp
        };
        let total_ms = started.elapsed().as_millis() as u64;

        let ir_resp = image_codec(call.upstream)?.decode_image_response(&raw_resp)?;
        let usage = ir_resp.usage.clone();
        let final_body = match call.execution_path {
            ExecutionPath::FastPath => raw_resp,
            ExecutionPath::IrPath => image_codec(call.ingress)?.encode_image_response(&ir_resp)?,
        };

        Ok(NonStreamOutcome {
            aggregated_stream: false,
            body: final_body,
            usage,
            metrics: RequestMetrics {
                ttft_ms: Some(total_ms),
                total_duration_ms: total_ms,
            },
            warnings,
            execution_path: call.execution_path,
            upstream_protocol: call.upstream,
            rate_limits: None,
            codex_turn_state: None,
        })
    }

    async fn request_headers(
        &self,
        account: &UpstreamAccountRuntime,
        upstream_protocol: Protocol,
        url: &str,
        extra_headers: &[(String, String)],
        prompt_cache_key: Option<&str>,
    ) -> Result<Vec<(String, String)>, CanonicalError> {
        let is_codex = is_codex_backend_url(url);
        let is_compact = url.trim_end_matches('/').ends_with("/compact");
        let mut headers = self
            .creds
            .resolve_auth_headers(&account.account_id, upstream_protocol, false)
            .await?;
        for (k, v) in extra_headers {
            if !is_codex && k.eq_ignore_ascii_case("x-codex-turn-state") {
                continue;
            }
            if !headers.iter().any(|(ek, _)| ek.eq_ignore_ascii_case(k)) {
                headers.push((k.clone(), v.clone()));
            }
        }
        apply_profile_headers(account.profile, upstream_protocol, &account.device, &mut headers);
        account
            .identity()
            .apply_default_headers(&mut headers, upstream_protocol);
        if upstream_protocol == Protocol::AnthropicMessages
            && self.creds.oauth_provider(&account.account_id).await
                == Some(crate::auth::OAuthProvider::Claude)
        {
            crate::profile::apply_claude_oauth_identity(&mut headers);
        }
        if let Some(context) = self.creds.antigravity_context(&account.account_id).await {
            // The account's pinned device owns the UA / Client-Metadata pair.
            crate::antigravity::apply_fingerprint_headers(
                &mut headers,
                context.device,
                url.contains("streamGenerateContent"),
            );
        }
        if is_codex {
            if upstream_protocol == Protocol::OpenAiResponses {
                let isolate_id = |raw: &str| -> String {
                    let mut hasher = Sha256::new();
                    hasher.update(account.account_id.as_bytes());
                    hasher.update(b":");
                    hasher.update(raw.as_bytes());
                    let digest = hasher.finalize();
                    format!(
                        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
                        digest[0], digest[1], digest[2], digest[3],
                        digest[4], digest[5],
                        (digest[6] & 0x0f) | 0x40, digest[7],
                        (digest[8] & 0x3f) | 0x80, digest[9],
                        digest[10], digest[11], digest[12], digest[13], digest[14], digest[15]
                    )
                };
                let mut has_session = false;
                let mut has_conv = false;
                for (k, v) in &mut headers {
                    if k.eq_ignore_ascii_case("session_id") && !v.trim().is_empty() {
                        *v = isolate_id(v.trim());
                        has_session = true;
                    } else if k.eq_ignore_ascii_case("conversation_id") && !v.trim().is_empty() {
                        *v = isolate_id(v.trim());
                        has_conv = true;
                    }
                }
                if let Some(pck) = prompt_cache_key {
                    let isolated = isolate_id(pck);
                    if !has_session {
                        headers.push(("session_id".to_string(), isolated.clone()));
                    }
                    if !has_conv {
                        headers.push(("conversation_id".to_string(), isolated));
                    }
                }
            }
            enforce_codex_outbound_headers(
                &mut headers,
                is_compact,
                upstream_protocol == Protocol::OpenAiResponses,
            );
        }

        Ok(headers)
    }

    async fn send_with_auth_retry_timeout(
        &self,
        account: &UpstreamAccountRuntime,
        protocols: (Protocol, Protocol),
        url: &str,
        body: Bytes,
        extra_headers: Vec<(String, String)>,
        (timeout, receipt_hook): (Option<Duration>, Option<&ReceiptHook>),
    ) -> Result<reqwest::Response, CanonicalError> {
        let (ingress, upstream_protocol) = protocols;
        if account.public_only {
            crate::proxy::validate_public_url(url)?;
        }
        let client = account.client(&self.clients).await?;
        let body = self.apply_codex_service_tier(account, upstream_protocol, body).await;
        let (body, prompt_cache_key) = prepare_responses_body(url, ingress, upstream_protocol, body);
        let compress = account.endpoint.codex_request_compression
            && upstream_protocol == Protocol::OpenAiResponses
            && is_official_codex_responses_url(url)
            && !body.is_empty()
            && !extra_headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("content-encoding"))
            && self.creds.oauth_provider(&account.account_id).await == Some(crate::OAuthProvider::ChatGptCodex);
        let body = if compress {
            compress_codex_body(body).await?
        } else {
            body
        };
        for attempt in 0..2 {
            let headers = self.request_headers(account, upstream_protocol, url, &extra_headers,
                prompt_cache_key.as_deref()).await?;

            let mut req = client.post(url).body(body.clone());
            if let Some(timeout) = timeout {
                req = req.timeout(timeout);
            }
            if !headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("content-type")) {
                req = req.header("Content-Type", "application/json");
            }
            if compress {
                req = req.header("Content-Encoding", "zstd");
            }
            for (k, v) in &headers {
                if compress && k.eq_ignore_ascii_case("content-length") {
                    continue;
                }
                req = req.header(k.as_str(), v.as_str());
            }

            let resp = req.send().await.map_err(|e| {
                if e.is_timeout() {
                    timeout.map_or_else(
                        || CanonicalError::new(ErrorKind::UpstreamTimeout, 504, "上游连接或读取超时，请稍后重试"),
                        upstream_timeout,
                    )
                } else {
                    CanonicalError::new(
                        ErrorKind::UpstreamUnavailable,
                        502,
                        format!("上游网络传输失败: {}", e.without_url()),
                    )
                }
            })?;

            if let Some(hook) = receipt_hook {
                hook.observe(&resp).await;
            }
            if resp.status().is_success() {
                if resp.headers().get(reqwest::header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.split(';').next())
                    .is_some_and(|media| {
                        let media = media.trim();
                        media.eq_ignore_ascii_case("text/html") || media.eq_ignore_ascii_case("application/xhtml+xml")
                    })
                {
                    return Err(CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, "上游返回了异常响应，请稍后重试"));
                }
                if let Some(rl) = parse_rate_limit_headers(resp.headers())
                    && let Ok(mut guard) = self.last_rate_limits.lock()
                {
                    guard.insert(account.account_id.clone(), rl);
                }
                return Ok(resp);
            }

            let status = resp.status();
            let resp_headers = resp.headers().clone();
            let err_rl = parse_rate_limit_headers(&resp_headers);
            let err_body = resp.text().await.unwrap_or_default();
            let retry_after_ms = compute_rate_limit_retry_after_ms(
                &resp_headers,
                &err_body,
                err_rl.as_ref(),
            );
            if let Some(rl) = err_rl
                && let Ok(mut guard) = self.last_rate_limits.lock()
            {
                guard.insert(account.account_id.clone(), rl);
            }
            if !err_body.is_empty()
                && let Ok(mut guard) = self.last_raw_error_bodies.lock()
            {
                let truncated: String = err_body.chars().take(4096).collect();
                guard.insert(account.account_id.clone(), truncated);
            }

            // For OAuth credentials, try one forced token refresh on HTTP 401 before failing over.
            if status.as_u16() == 401
                && attempt == 0
                && let Some(rejected_token) = bearer_token(&headers)
                && self.creds.refresh_after_unauthorized(&account.account_id, rejected_token).await?
            {
                continue;
            }

            return Err(map_http_error(status.as_u16(), &err_body, retry_after_ms));
        }

        Err(CanonicalError::new(
            ErrorKind::UpstreamAuthExpired,
            401,
            "upstream auth failed after OAuth refresh retry",
        ))
    }
}

fn is_official_codex_responses_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("chatgpt.com")
            && url.port().is_none()
            && url.path().trim_end_matches('/') == "/backend-api/codex/responses"
    })
}

async fn compress_codex_body(body: Bytes) -> Result<Bytes, CanonicalError> {
    static COMPRESSORS: std::sync::LazyLock<tokio::sync::Semaphore> =
        std::sync::LazyLock::new(|| tokio::sync::Semaphore::new(4));
    let permit = COMPRESSORS.acquire().await
        .map_err(|_| CanonicalError::new(ErrorKind::Internal, 500, "Codex 请求压缩任务不可用"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        zstd::bulk::compress(&body, 3)
    })
    .await
    .map_err(|_| CanonicalError::new(ErrorKind::Internal, 500, "Codex 请求压缩任务失败"))?
    .map(Bytes::from)
    .map_err(|_| CanonicalError::new(ErrorKind::Internal, 500, "Codex 请求压缩失败"))
}

fn bearer_token(headers: &[(String, String)]) -> Option<&str> {
    headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .and_then(|(_, value)| value.strip_prefix("Bearer "))
}

fn read_codex_turn_state(url: &str, headers: &reqwest::header::HeaderMap) -> Option<String> {
    if !is_codex_backend_url(url) {
        return None;
    }
    headers.get("x-codex-turn-state").and_then(|value| value.to_str().ok())
        .filter(|value| !value.trim().is_empty() && value.len() <= 8192)
        .map(str::to_owned)
}

pub fn stream_rejected(error: &CanonicalError) -> bool {
    let message = error.message.to_ascii_lowercase();
    matches!(error.http_status, 400 | 406 | 422)
        && ["streaming is not supported", "streaming not supported", "stream must be false",
            "does not support streaming", "不支持流式"].iter().any(|s| message.contains(s))
}

fn requires_stream(error: &CanonicalError) -> bool {
    if !matches!(error.http_status, 400 | 422)
        || error.upstream_param.as_deref().is_some_and(|p| p != "stream")
    {
        return false;
    }
    let message = error.message.trim().to_ascii_lowercase();
    if ["policy", "safety", "moderation", "审核", "安全策略"].iter().any(|s| message.contains(s)) {
        return false;
    }
    // Some relays respond to every synchronous request with this exact generic 400.
    (message == "请求被拒绝" && error.upstream_type.as_deref() == Some("invalid_request_error")
        && error.upstream_code.is_none() && error.upstream_param.is_none())
        || ["stream must be true", "stream must be set to true", "streaming is required",
            "only supports streaming", "only streaming", "non-streaming is not supported",
            "stream=true is required", "仅支持流式", "只支持流式"]
            .iter().any(|pattern| message.contains(pattern))
}

fn streaming_body(body: Bytes, protocol: Protocol) -> Result<Bytes, CanonicalError> {
    let mut payload: Value = serde_json::from_slice(&body)
        .map_err(|_| CanonicalError::bad_request("流式转换需要 JSON 请求"))?;
    let obj = payload.as_object_mut().ok_or_else(|| CanonicalError::bad_request("请求体应为对象"))?;
    obj.insert("stream".into(), Value::Bool(true));
    let bytes = Bytes::from(payload.to_string());
    Ok(if protocol == Protocol::OpenAiChat { request_chat_stream_usage(bytes) } else { bytes })
}

fn request_chat_stream_usage(body: Bytes) -> Bytes {
    let Ok(mut payload) = serde_json::from_slice::<Value>(&body) else { return body; };
    let Some(request) = payload.as_object_mut() else { return body; };
    let options = request.entry("stream_options").or_insert_with(|| Value::Object(Default::default()));
    if options.is_null() {
        *options = Value::Object(Default::default());
    }
    let Some(options) = options.as_object_mut() else { return body; };
    if options.get("include_usage").and_then(Value::as_bool) == Some(true) {
        return body;
    }
    options.insert("include_usage".into(), Value::Bool(true));
    serde_json::to_vec(&payload).map(Bytes::from).unwrap_or(body)
}

fn encode_transcoded_request(
    account: &UpstreamAccountRuntime,
    ingress: Protocol,
    upstream: Protocol,
    raw: &Bytes,
    decode_ctx: &DecodeContext,
    stream: bool,
) -> Result<refract_codec::EncodedRequest, CanonicalError> {
    validate_converted_request(raw, ingress, upstream)?;
    let mut request = inbound_codec(ingress)?.decode_request(raw, decode_ctx)?;
    request.stream = stream;
    let request = if upstream == Protocol::OpenAiResponses
        && ingress != Protocol::OpenAiResponses
        && !is_codex_backend_url(&account.endpoint.resolve_url(upstream, Some(&request.model), stream))
    {
        refract_codec::fold_instruction_turns(&request)
    } else {
        std::borrow::Cow::Borrowed(&request)
    };
    outbound_codec(upstream)?.encode_request(&request, &account.capabilities)
}

fn prepare_responses_body(
    url: &str,
    ingress: Protocol,
    upstream_protocol: Protocol,
    body: Bytes,
) -> (Bytes, Option<String>) {
    let is_codex = is_codex_backend_url(url);
    let is_compact = url.trim_end_matches('/').ends_with("/compact");
    let parsed_body = serde_json::from_slice::<Value>(&body).ok();
    let prompt_cache_key = parsed_body
        .as_ref()
        .and_then(|v| v.get("prompt_cache_key"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let body = if upstream_protocol == Protocol::OpenAiResponses {
        if let Some(mut val) = parsed_body
            && let Some(obj) = val.as_object_mut()
        {
            let mut changed = if is_codex {
                crate::codex_instructions::prepare_codex_instructions(obj)
            } else {
                ingress != Protocol::OpenAiResponses
                    && crate::codex_instructions::move_responses_instructions(obj)
            };
            if is_codex && !is_compact {
                changed |= normalize_responses_tool_messages(obj);
                if !obj.contains_key("store") {
                    obj.insert("store".to_string(), Value::Bool(false));
                    changed = true;
                }
            }
            if changed {
                serde_json::to_vec(&val).map(Bytes::from).unwrap_or(body)
            } else {
                body
            }
        } else {
            body
        }
    } else {
        body
    };
    (body, prompt_cache_key)
}

fn normalize_responses_tool_messages(body: &mut serde_json::Map<String, Value>) -> bool {
    let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for item in input {
        if item["role"] != "tool" || item.get("type").is_some_and(|kind| kind != "message") {
            continue;
        }
        let Some(call_id) = ["call_id", "tool_call_id"].iter().find_map(|key| {
            item[*key].as_str().map(str::trim).filter(|id| !id.is_empty())
        }) else {
            continue;
        };
        let output = item.get("output").or_else(|| item.get("content"))
            .filter(|value| !value.is_null()).cloned().unwrap_or(Value::String(String::new()));
        let output = match output {
            Value::String(text) => text,
            structured => structured.to_string(),
        };
        *item = serde_json::json!({
            "type": "function_call_output", "call_id": call_id, "output": output,
        });
        changed = true;
    }
    changed
}

fn client_cancelled_stream() -> CanonicalError {
    CanonicalError::new(ErrorKind::StreamInterrupted, 499, "client cancelled the response stream")
}

fn missing_responses_terminal_event() -> CanonicalError {
    CanonicalError::new(ErrorKind::StreamInterrupted, 502, "upstream Responses stream ended without a terminal event")
}

// Keep reading final upstream usage after a downstream disconnect. The absolute
// deadline also bounds providers that keep sending keepalives indefinitely.
async fn next_audited_chunk(
    upstream: &mut (impl Stream<Item = Result<Bytes, CanonicalError>> + Unpin),
    tx: &tokio::sync::mpsc::Sender<Result<Bytes, CanonicalError>>,
    cancelled_at: &mut Option<tokio::time::Instant>,
) -> Option<Result<Bytes, CanonicalError>> {
    if cancelled_at.is_none() {
        tokio::select! {
            biased;
            _ = tx.closed() => *cancelled_at = Some(tokio::time::Instant::now()),
            item = upstream.next() => return item,
        }
    }
    tokio::time::timeout_at(
        cancelled_at.unwrap() + Duration::from_secs(180), upstream.next(),
    ).await.ok().flatten()
}

fn async_stream_fast_path(
    started: Instant,
    mut upstream: impl Stream<Item = Result<Bytes, CanonicalError>> + Unpin + Send + 'static,
    mut tap: Box<dyn refract_codec::PassthroughTap>,
    warnings: Vec<DegradeWarning>,
    rate_limits: Option<UpstreamRateLimitSnapshot>,
    require_terminal_event: bool,
    audit_tx: oneshot::Sender<StreamAuditReport>,
) -> impl Stream<Item = Result<Bytes, CanonicalError>> + Send + 'static {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, CanonicalError>>(32);
    tokio::spawn(async move {
        let mut barrier = FirstByteBarrier::PreFirstByte;
        let mut ttft_ms = None;
        let mut terminal_error = None;
        let mut cancelled_at = None;
        let mut completed_delivery = false;

        while let Some(item) = next_audited_chunk(&mut upstream, &tx, &mut cancelled_at).await {
            match item {
                Ok(chunk) if chunk.is_empty() => continue,
                Ok(chunk) => {
                    if ttft_ms.is_none() {
                        ttft_ms = Some(started.elapsed().as_millis() as u64);
                    }
                    barrier.commit();
                    tap.on_chunk(&chunk);
                    if cancelled_at.is_none() {
                        if tx.send(Ok(chunk)).await.is_err() {
                            cancelled_at = Some(tokio::time::Instant::now());
                        } else {
                            completed_delivery |= tap.has_stop_reason();
                        }
                    }
                }
                Err(err) => {
                    terminal_error = Some(err.clone());
                    let _ = tx.send(Err(err)).await;
                    break;
                }
            }
        }

        let summary = tap.finish();
        if require_terminal_event && barrier.is_committed() && cancelled_at.is_none()
            && terminal_error.is_none() && summary.error.is_none() && summary.stop_reason.is_none()
        {
            let error = missing_responses_terminal_event();
            terminal_error = Some(error.clone());
            let _ = tx.send(Err(error)).await;
        }
        let total_ms = started.elapsed().as_millis() as u64;
        let _ = audit_tx.send(StreamAuditReport {
            usage: summary.usage,
            metrics: RequestMetrics {
                ttft_ms,
                total_duration_ms: total_ms,
            },
            stop_reason: summary.stop_reason,
            warnings,
            terminal_error: (cancelled_at.is_some() && !completed_delivery).then(client_cancelled_stream)
                .or(terminal_error).or(summary.error),
            barrier,
            rate_limits,
        });
    });

    tokio_stream_from_mpsc(rx)
}

fn async_stream_ir_path(
    started: Instant,
    mut upstream: impl Stream<Item = Result<Bytes, CanonicalError>> + Unpin + Send + 'static,
    mut decoder: Box<dyn refract_codec::StreamDecoder>,
    mut encoder: Box<dyn refract_codec::StreamEncoder>,
    warnings: Vec<DegradeWarning>,
    (rate_limits, require_terminal_event): (Option<UpstreamRateLimitSnapshot>, bool),
    audit_tx: oneshot::Sender<StreamAuditReport>,
) -> impl Stream<Item = Result<Bytes, CanonicalError>> + Send + 'static {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, CanonicalError>>(32);
    tokio::spawn(async move {
        let mut barrier = FirstByteBarrier::PreFirstByte;
        let mut ttft_ms = None;
        let mut usage = NormalizedUsage::default();
        let mut stop_reason = None;
        let mut terminal_error = None;
        let mut received_body = false;
        let mut cancelled_at = None;
        let mut completed_delivery = false;

        while let Some(item) = next_audited_chunk(&mut upstream, &tx, &mut cancelled_at).await {
            match item {
                Ok(chunk) if chunk.is_empty() => continue,
                Ok(chunk) => match decoder.feed(&chunk) {
                    Ok(events) => {
                        received_body = true;
                        if !emit_ir_events(
                            &events,
                            &mut encoder,
                            &tx,
                            started,
                            &mut ttft_ms,
                            &mut barrier,
                            &mut usage,
                            &mut stop_reason,
                            &mut terminal_error,
                            &mut cancelled_at,
                            &mut completed_delivery,
                        )
                        .await
                        {
                            break;
                        }
                    }
                    Err(err) => {
                        terminal_error = Some(err.clone());
                        let _ = tx.send(Err(err)).await;
                        break;
                    }
                },
                Err(err) => {
                    terminal_error = Some(err.clone());
                    let _ = tx.send(Err(err)).await;
                    break;
                }
            }
        }

        if received_body && terminal_error.is_none()
            && let Ok(tail_events) = decoder.finish()
        {
            let _ = emit_ir_events(
                &tail_events,
                &mut encoder,
                &tx,
                started,
                &mut ttft_ms,
                &mut barrier,
                &mut usage,
                &mut stop_reason,
                &mut terminal_error,
                &mut cancelled_at,
                &mut completed_delivery,
            )
            .await;
            if require_terminal_event && barrier.is_committed() && cancelled_at.is_none()
                && terminal_error.is_none() && stop_reason.is_none()
            {
                let error = missing_responses_terminal_event();
                terminal_error = Some(error.clone());
                let _ = tx.send(Err(error)).await;
            } else if let Ok(done_bytes) = encoder.finish()
                && !done_bytes.is_empty()
            {
                let _ = tx.send(Ok(done_bytes)).await;
            }
        }

        let total_ms = started.elapsed().as_millis() as u64;
        let _ = audit_tx.send(StreamAuditReport {
            usage,
            metrics: RequestMetrics {
                ttft_ms,
                total_duration_ms: total_ms,
            },
            stop_reason,
            warnings,
            terminal_error: (cancelled_at.is_some() && !completed_delivery).then(client_cancelled_stream).or(terminal_error),
            barrier,
            rate_limits,
        });
    });

    tokio_stream_from_mpsc(rx)
}

#[allow(clippy::too_many_arguments)]
async fn emit_ir_events(
    events: &[IrStreamEvent],
    encoder: &mut Box<dyn refract_codec::StreamEncoder>,
    tx: &tokio::sync::mpsc::Sender<Result<Bytes, CanonicalError>>,
    started: Instant,
    ttft_ms: &mut Option<u64>,
    barrier: &mut FirstByteBarrier,
    usage: &mut NormalizedUsage,
    stop_reason: &mut Option<StopReason>,
    terminal_error: &mut Option<CanonicalError>,
    cancelled_at: &mut Option<tokio::time::Instant>,
    completed_delivery: &mut bool,
) -> bool {
    for ev in events {
        match ev {
            IrStreamEvent::MessageStart {
                initial_usage: Some(u),
                ..
            } => usage.merge(UsageUpdateMode::MergeDelta, u),
            IrStreamEvent::UsageUpdate { mode, usage: u } => usage.merge(*mode, u),
            IrStreamEvent::MessageStop { stop_reason: sr } => *stop_reason = Some(*sr),
            IrStreamEvent::Error(err) => *terminal_error = Some(err.clone()),
            _ => {}
        }

        if cancelled_at.is_some() {
            continue;
        }
        match encoder.encode_event(ev) {
            Ok(bytes) if !bytes.is_empty() => {
                let is_keepalive = matches!(ev, IrStreamEvent::KeepAlive);
                if !is_keepalive {
                    if ttft_ms.is_none() {
                        *ttft_ms = Some(started.elapsed().as_millis() as u64);
                    }
                    barrier.commit();
                }
                if tx.send(Ok(bytes)).await.is_err() {
                    *cancelled_at = Some(tokio::time::Instant::now());
                } else if matches!(ev, IrStreamEvent::MessageStop { .. }) {
                    *completed_delivery = true;
                }
            }
            Ok(_) => {}
            Err(err) => {
                *terminal_error = Some(err.clone());
                let _ = tx.send(Err(err)).await;
                return false;
            }
        }
    }
    true
}

fn tokio_stream_from_mpsc(
    rx: tokio::sync::mpsc::Receiver<Result<Bytes, CanonicalError>>,
) -> ByteChunkStream {
    Box::pin(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }))
}

fn upstream_timeout(timeout: Duration) -> CanonicalError {
    CanonicalError::new(
        ErrorKind::UpstreamTimeout,
        504,
        format!("上游请求超时（超过 {} 秒），请稍后重试", timeout.as_secs()),
    )
}

pub fn map_http_error(status: u16, body: &str, retry_after_ms: Option<u64>) -> CanonicalError {
    let value = serde_json::from_str::<Value>(body).ok();
    if status == 502 && value.as_ref().is_some_and(|value| {
        (value["cloudflare_error"] == true || value.get("ray_id").is_some())
            && value["error_name"] == "origin_bad_gateway"
    }) {
        return CanonicalError::new(ErrorKind::UpstreamUnavailable, status,
            "The origin web server returned an invalid or incomplete response.")
            .with_upstream_meta(Some("origin_bad_gateway".into()), Some("upstream_error".into()), retry_after_ms);
    }
    let fields = value.as_ref().and_then(refract_codec::upstream_error_fields);
    let (message, upstream_code, upstream_type, upstream_param) = fields
        .map(|fields| (fields.message, fields.code, fields.error_type, fields.param))
        .unwrap_or_default();
    let msg = message.unwrap_or_else(|| {
        if body.is_empty() { "upstream HTTP error".to_owned() } else { body.to_owned() }
    });
    let is_context_limit = refract_codec::is_context_limit_error(&msg, upstream_code.as_deref());

    let kind = match status {
        400 => ErrorKind::BadRequest,
        401 | 403 => ErrorKind::UpstreamAuthExpired,
        404 => ErrorKind::ModelNotFound,
        429 => ErrorKind::RateLimited,
        504 => ErrorKind::UpstreamTimeout,
        _ if is_context_limit => ErrorKind::BadRequest,
        500..=599 => ErrorKind::UpstreamUnavailable,
        _ => ErrorKind::UpstreamUnavailable,
    };

    CanonicalError::new(kind, status, msg).with_upstream_meta(
        upstream_code,
        upstream_type,
        retry_after_ms,
    ).with_upstream_param(upstream_param)
}

/// Extracts the final OpenAI Responses JSON object from a terminal Codex/Responses SSE stream
/// (`response.completed` / `response.done` / `response.incomplete` / `response.failed`).
pub fn extract_completed_response_from_sse(raw: &[u8]) -> Option<Bytes> {
    use refract_codec::sse::{SseEvent, SseParser};
    let mut parser = SseParser::new();
    let mut best: Option<Value> = None;
    let mut items = std::collections::BTreeMap::new();
    let mut text = String::new();
    for event in parser.feed(raw).into_iter().chain(parser.finish()) {
        let SseEvent::Frame(frame) = event else { continue };
        let Ok(val) = serde_json::from_str::<Value>(&frame.data) else { continue };
        let ev_type = val.get("type").and_then(Value::as_str).or(frame.event.as_deref()).unwrap_or("");
        match ev_type {
            "response.output_text.delta" => {
                if let Some(delta) = val["delta"].as_str() { text.push_str(delta); }
            }
            "response.output_item.done" if val["item"].is_object() => {
                let index = val["output_index"].as_u64().unwrap_or(items.len() as u64);
                items.insert(index, val["item"].clone());
            }
            "response.completed" | "response.done" | "response.incomplete" => {
                let mut response = val.get("response").cloned().unwrap_or(val);
                if response.is_object() && response["output"].as_array().is_none_or(Vec::is_empty) {
                    if !items.is_empty() {
                        response["output"] = Value::Array(std::mem::take(&mut items).into_values().collect());
                    } else if !text.is_empty() {
                        response["output"] = serde_json::json!([{
                            "type":"message","role":"assistant","content":[{"type":"output_text","text":text}]
                        }]);
                    }
                }
                best = Some(response);
            }
            "response.failed" if best.is_none() => {
                best = Some(val.get("response").cloned().unwrap_or(val));
            }
            "error" if best.is_none() => {
                best = Some(val);
            }
            _ => {}
        }
    }
    best.and_then(|v| serde_json::to_vec(&v).ok().map(Bytes::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn closing_after_terminal_response_is_not_a_cancellation() {
        for converted in [false, true] {
            let (chunk_tx, chunk_rx) = tokio::sync::mpsc::channel(2);
            let (audit_tx, audit_rx) = oneshot::channel();
            let upstream = tokio_stream_from_mpsc(chunk_rx);
            let mut response: ByteChunkStream = if converted {
                Box::pin(async_stream_ir_path(
                    Instant::now(), upstream,
                    outbound_codec(Protocol::OpenAiResponses).unwrap().new_stream_decoder(),
                    inbound_codec(Protocol::OpenAiChat).unwrap().new_stream_encoder(),
                    Vec::new(), (None, true), audit_tx,
                ))
            } else {
                Box::pin(async_stream_fast_path(
                    Instant::now(), upstream, passthrough_tap(Protocol::OpenAiResponses).unwrap(),
                    Vec::new(), None, true, audit_tx,
                ))
            };
            chunk_tx.send(Ok(Bytes::from_static(b"data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_test\",\"status\":\"completed\",\"model\":\"gpt-test\",\"output\":[],\"usage\":{\"input_tokens\":100,\"output_tokens\":20}}}\n\n"))).await.unwrap();
            loop {
                let chunk = response.next().await.unwrap().unwrap();
                let text = String::from_utf8_lossy(&chunk);
                if text.contains(if converted { "finish_reason\":\"stop" } else { "response.completed" }) {
                    break;
                }
            }
            drop(response);
            tokio::time::sleep(Duration::from_millis(10)).await;
            drop(chunk_tx);
            let report = tokio::time::timeout(Duration::from_secs(2), audit_rx).await.unwrap().unwrap();
            assert!(report.terminal_error.is_none(), "{:?}", report.terminal_error);
            assert_eq!(report.usage.total_input_tokens(), 100);
        }
    }

    #[tokio::test]
    async fn disconnected_streams_drain_final_usage_for_passthrough_and_conversion() {
        for converted in [false, true] {
            let (send_chunk, receive_chunk) = oneshot::channel();
            let (audit_tx, audit_rx) = oneshot::channel();
            let upstream = Box::pin(futures_util::stream::once(async move {
                Ok(receive_chunk.await.unwrap())
            }));
            let response: ByteChunkStream = if converted {
                Box::pin(async_stream_ir_path(
                    Instant::now(), upstream,
                    outbound_codec(Protocol::OpenAiResponses).unwrap().new_stream_decoder(),
                    inbound_codec(Protocol::OpenAiChat).unwrap().new_stream_encoder(),
                    Vec::new(), (None, true), audit_tx,
                ))
            } else {
                Box::pin(async_stream_fast_path(
                    Instant::now(), upstream, passthrough_tap(Protocol::OpenAiResponses).unwrap(),
                    Vec::new(), None, true, audit_tx,
                ))
            };
            drop(response);
            send_chunk.send(Bytes::from_static(b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"hello\"}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_test\",\"status\":\"completed\",\"model\":\"gpt-test\",\"output\":[],\"usage\":{\"input_tokens\":100,\"output_tokens\":20}}}\n\n")).unwrap();
            let report = tokio::time::timeout(Duration::from_secs(2), audit_rx).await.unwrap().unwrap();
            assert_eq!(report.usage.total_input_tokens(), 100);
            assert_eq!(report.usage.billable_output_tokens(), 20);
            assert!(report.stop_reason.is_some());
            assert_eq!(report.terminal_error.unwrap().http_status, 499);
        }
    }

    #[tokio::test]
    async fn oauth_tier_override_is_applied_at_shared_http_and_websocket_boundary() {
        let creds = Arc::new(CredentialManager::new(Arc::new(crate::auth::HttpOAuthRefresher::default())));
        let driver = UpstreamDriver::new(Arc::new(HttpClientPool::new(None)), creds.clone());
        let mut account = UpstreamAccountRuntime {
            account_id: "oauth-tier-test".into(), public_only: false,
            endpoint: ProtocolEndpointConfig::new("https://chatgpt.com/backend-api/codex"),
            capabilities: CapabilityFlags::default(), proxy: AccountProxyConfig::Direct,
            profile: ProfileKind::CodexCli, device: crate::transport::DeviceProfile::default(),
        };
        let state = serde_json::from_value(serde_json::json!({
            "access_token": "fixture", "refresh_token": "fixture", "expires_at_epoch_secs": 4_000_000_000i64,
            "token_url": "https://auth.openai.com/oauth/token"
        })).unwrap();
        creds.upsert(&account.account_id, crate::AccountCredential::OAuth {
            provider: crate::OAuthProvider::ChatGptCodex, state,
        }).await;
        let body = Bytes::from_static(br#"{"model":"gpt-test","service_tier":"default","input":"hello"}"#);
        for tier in [refract_ir::OpenAiServiceTier::Priority, refract_ir::OpenAiServiceTier::Ultrafast] {
            account.endpoint.codex_service_tier = Some(tier);
            let updated = driver.apply_codex_service_tier(&account, Protocol::OpenAiResponses, body.clone()).await;
            let value: Value = serde_json::from_slice(&updated).unwrap();
            assert_eq!(value["service_tier"], tier.as_str());
            assert_eq!(value["input"], "hello");
            assert_eq!(driver.apply_codex_service_tier(&account, Protocol::AnthropicMessages, body.clone()).await, body);
        }
        creds.upsert(&account.account_id, crate::AccountCredential::ApiKey {
            key: "fixture".into(), header_style: None,
        }).await;
        assert_eq!(driver.apply_codex_service_tier(&account, Protocol::OpenAiResponses, body.clone()).await, body);
    }

    #[tokio::test]
    async fn disconnected_responses_stream_is_not_logged_as_zero_usage_success() {
        let (send_chunk, receive_chunk) = oneshot::channel();
        let (audit_tx, audit_rx) = oneshot::channel();
        let upstream = Box::pin(futures_util::stream::once(async move {
            Ok(receive_chunk.await.unwrap())
        }));
        let response = async_stream_fast_path(
            Instant::now(), upstream, passthrough_tap(Protocol::OpenAiResponses).unwrap(),
            Vec::new(), None, true, audit_tx,
        );
        drop(response);
        send_chunk.send(Bytes::from_static(b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"text\"}\n\n")).unwrap();
        let report = audit_rx.await.unwrap();
        assert_eq!(report.terminal_error.unwrap().http_status, 499);
    }

    #[tokio::test]
    async fn responses_eof_without_terminal_event_reports_a_stream_error() {
        let upstream = futures_util::stream::iter([Ok(Bytes::from_static(
            b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n",
        ))]);
        let (audit_tx, audit_rx) = oneshot::channel();
        let mut response = Box::pin(async_stream_fast_path(
            Instant::now(), upstream, passthrough_tap(Protocol::OpenAiResponses).unwrap(),
            Vec::new(), None, true, audit_tx,
        ));
        assert!(response.next().await.unwrap().is_ok());
        assert_eq!(response.next().await.unwrap().unwrap_err().kind, ErrorKind::StreamInterrupted);
        assert_eq!(audit_rx.await.unwrap().terminal_error.unwrap().http_status, 502);
    }

    #[tokio::test]
    async fn codex_http_compression_uses_the_final_body_and_matches_only_the_official_endpoint() {
        assert!(is_official_codex_responses_url("https://chatgpt.com/backend-api/codex/responses"));
        assert!(!is_official_codex_responses_url("https://chatgpt.com/backend-api/codex/responses/compact"));
        assert!(!is_official_codex_responses_url("https://relay.example/backend-api/codex/responses"));
        let (body, _) = prepare_responses_body(
            "https://chatgpt.com/backend-api/codex/responses",
            Protocol::OpenAiResponses,
            Protocol::OpenAiResponses,
            Bytes::from_static(br#"{"model":"gpt-6.2-sol","input":"sample"}"#),
        );
        let compressed = compress_codex_body(body.clone()).await.unwrap();
        assert_eq!(zstd::bulk::decompress(&compressed, body.len()).unwrap(), body);
    }

    #[test]
    fn codex_chat_conversion_only_sends_caller_instructions() {
        let codec = inbound_codec(Protocol::OpenAiChat).unwrap();
        let responses = outbound_codec(Protocol::OpenAiResponses).unwrap();
        for with_system in [false, true] {
            let mut chat = serde_json::json!({
                "model": "gpt-6.2-sol", "stream": true,
                "messages": [{"role": "user", "content": "sample"}],
            });
            if with_system {
                chat["messages"].as_array_mut().unwrap().insert(
                    0,
                    serde_json::json!({"role": "system", "content": "Use JSON."}),
                );
                chat["instructions"] = serde_json::json!("Keep it short.");
                chat["response_format"] = serde_json::json!({"type": "json_object"});
            }
            let request = codec
                .decode_request(&serde_json::to_vec(&chat).unwrap(), &DecodeContext::default())
                .unwrap();
            let encoded = responses
                .encode_request(&request, &CapabilityFlags::default())
                .unwrap();
            let (body, _) = prepare_responses_body(
                "https://chatgpt.com/backend-api/codex/responses",
                Protocol::OpenAiChat,
                Protocol::OpenAiResponses,
                encoded.body,
            );
            let body: Value = serde_json::from_slice(&body).unwrap();
            if with_system {
                assert!(body.get("instructions").is_none());
                assert_eq!(body["input"].as_array().unwrap().len(), 2);
                assert_eq!(body["input"][0]["role"], "developer");
                assert_eq!(body["input"][0]["content"][0]["text"], "Use JSON.\n\nKeep it short.");
                assert_eq!(body["input"][1]["role"], "user");
            } else {
                assert_eq!(body["instructions"], "");
                assert_eq!(body["input"].as_array().unwrap().len(), 1);
                assert_eq!(body["input"][0]["role"], "user");
            }
        }
    }

    #[test]
    fn codex_responses_and_compact_do_not_add_prompt_text() {
        let base_url = "https://chatgpt.com/backend-api/codex/responses";
        for (model, url) in [
            ("gpt-6.3-astra", base_url),
            ("gpt-5.5", base_url),
            ("gpt-5.3-codex-spark", base_url),
            ("gpt-6.2-sol", "https://chatgpt.com/backend-api/codex/responses/compact"),
        ] {
            let (body, cache_key) = prepare_responses_body(
                url, Protocol::OpenAiResponses, Protocol::OpenAiResponses,
                Bytes::from(serde_json::json!({"model":model,"input":"sample","prompt_cache_key":"fixture"}).to_string()),
            );
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(cache_key.as_deref(), Some("fixture"));
            assert_eq!(body["instructions"], "");
            assert_eq!(body["input"], serde_json::json!([
                {"type":"message","role":"user","content":[{"type":"input_text","text":"sample"}]}
            ]));
            assert!(body.get("tools").is_none());
        }
    }

    #[test]
    fn ordinary_responses_moves_instructions_only_when_rebuilding_the_request() {
        let raw = Bytes::from(serde_json::json!({
            "model":"gpt-6.3-astra","instructions":"Caller guidance",
            "input":[{"role":"user","content":"example"}],
        }).to_string());
        let url = "https://api.example.test/v1/responses";
        let (native, _) = prepare_responses_body(
            url, Protocol::OpenAiResponses, Protocol::OpenAiResponses, raw.clone(),
        );
        assert_eq!(native, raw);
        let (translated, _) = prepare_responses_body(
            url, Protocol::OpenAiChat, Protocol::OpenAiResponses, raw,
        );
        let translated: Value = serde_json::from_slice(&translated).unwrap();
        assert!(translated.get("instructions").is_none());
        assert_eq!(translated["input"][0], refract_codec::openai_responses::developer_message("Caller guidance"));
        assert_eq!(translated["input"][1]["role"], "user");
    }

    #[test]
    fn codex_prepares_legacy_tool_messages_without_rewriting_responses_ids() {
        let original = serde_json::json!({"input": [
            {"role": "tool", "tool_call_id": "call_123", "content": "tool result"},
            {"type": "function_call_output", "call_id": "call_456", "output": "unchanged"}
        ]});
        let (body, _) = prepare_responses_body(
            "https://chatgpt.com/backend-api/codex/responses",
            Protocol::OpenAiResponses, Protocol::OpenAiResponses,
            Bytes::from(original.to_string()),
        );
        let result: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(result["input"][0], serde_json::json!({
            "type": "function_call_output", "call_id": "call_123", "output": "tool result"
        }));
        assert_eq!(result["input"][1], original["input"][1]);
    }
    use reqwest::header::{HeaderMap, HeaderValue};

    #[test]
    fn extract_completed_response_from_sse_unwraps_codex_terminal_payload() {
        let sse = concat!(
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\"}}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"OK\"}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"model\":\"gpt-6.2-sol\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"OK\"}]}],\"usage\":{\"input_tokens\":10,\"output_tokens\":2,\"total_tokens\":12}}}\n\n",
            "data: [DONE]\n\n"
        );
        let bytes = extract_completed_response_from_sse(sse.as_bytes()).unwrap();
        let val: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(val["id"], "resp_1");
        assert_eq!(val["model"], "gpt-6.2-sol");
        assert_eq!(val["output"][0]["content"][0]["text"], "OK");
    }

    #[test]
    fn only_mode_errors_trigger_a_stream_retry() {
        assert!(requires_stream(&map_http_error(400, "streaming is required", None)));
        for reason in ["invalid max_tokens", "Input is too long", "invalid prompt: content safety review", "unsupported model"] {
            assert!(!requires_stream(&map_http_error(400, reason, None)));
        }
        assert!(!requires_stream(&map_http_error(400, r#"{"error":{"param":"input","message":"stream must be true"}}"#, None)));
        assert!(!requires_stream(&map_http_error(429, "stream must be true", None)));
    }

    #[test]
    fn responses_aggregation_keeps_deltas_when_terminal_omits_output() {
        let raw = concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"OK\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"usage\":{\"output_tokens\":1}}}\n\n"
        );
        let bytes = extract_completed_response_from_sse(raw.as_bytes()).unwrap();
        let response: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(response["output"][0]["content"][0]["text"], "OK");
        assert_eq!(response["usage"]["output_tokens"], 1);
    }

    #[test]
    fn responses_terminal_event_accepts_multiline_data() {
        let raw = b"event: response.completed\r\ndata: {\r\ndata: \"response\": {\"id\": \"resp_multi\"}}\r\n\r\n";
        let response = extract_completed_response_from_sse(raw).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&response).unwrap()["id"], "resp_multi");
    }

    #[test]
    fn http_error_reuses_numeric_code_and_context_classification() {
        let error = map_http_error(502, r#"{"error":{"msg":"maximum prompt length exceeded","code":42}}"#, None);
        assert_eq!(error.kind, ErrorKind::BadRequest);
        assert_eq!(error.upstream_code.as_deref(), Some("42"));
    }

    #[test]
    fn retry_after_supports_both_delay_seconds_and_http_date() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", HeaderValue::from_static("1"));
        assert_eq!(compute_rate_limit_retry_after_ms(&headers, "", None), Some(1_000));
        headers.insert("retry-after", HeaderValue::from_static("Wed, 21 Oct 2015 07:28:00 GMT"));
        assert_eq!(compute_rate_limit_retry_after_ms(&headers, "", None), Some(0));
    }

    #[test]
    fn codex_swapped_window_minutes_maps_7d_and_5h_strictly_and_computes_429_reset() {
        let mut headers = HeaderMap::new();
        headers.insert("x-codex-primary-used-percent", HeaderValue::from_static("100"));
        headers.insert("x-codex-primary-reset-after-seconds", HeaderValue::from_static("384607"));
        headers.insert("x-codex-primary-window-minutes", HeaderValue::from_static("10080"));
        headers.insert("x-codex-secondary-used-percent", HeaderValue::from_static("3"));
        headers.insert("x-codex-secondary-reset-after-seconds", HeaderValue::from_static("17369"));
        headers.insert("x-codex-secondary-window-minutes", HeaderValue::from_static("300"));

        let snap = parse_rate_limit_headers(&headers).unwrap();
        assert_eq!(snap.window_7d_used_pct, Some(100.0));
        assert_eq!(snap.window_5h_used_pct, Some(3.0));

        let ms = compute_rate_limit_retry_after_ms(&headers, "", Some(&snap)).unwrap();
        let secs = ms / 1000;
        assert!((384_500..=384_700).contains(&secs));
    }
}
