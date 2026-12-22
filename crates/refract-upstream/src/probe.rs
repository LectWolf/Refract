use std::time::Duration;

use refract_ir::{
    CanonicalError, ErrorKind, Protocol, ProtocolEndpointConfig, ProtocolProbeStatus,
};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use uuid::Uuid;

use crate::profile::{
    CODEX_ORIGINATOR, current_codex_client_version, current_codex_user_agent, is_codex_backend_url,
};

const A6_ACCOUNT_BALANCE_URL: &str = "https://a6api.vip/api/user/self";
pub const A6_SITE_STATUS_URL: &str = "https://a6api.vip/api/status";

pub fn is_a6_endpoint(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && matches!(
            url.host_str(),
            Some("a6api.vip" | "a6api.cc" | "a6api666.top" | "cf.a6api.net" | "media.a6api.net" | "api-a6api.asia")
        )
        && url.port_or_known_default() == Some(443)
}

/// Template-driven upstream balance/usage probe (e.g. `{{baseUrl}}/v1/usage`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BalanceProbeConfig {
    pub url_template: String,
    #[serde(default = "default_method")]
    pub method: String,
    #[serde(default)]
    pub extra_headers: Vec<(String, String)>,
    #[serde(default)]
    pub used_path: Option<String>,
    #[serde(default)]
    pub limit_path: Option<String>,
    #[serde(default)]
    pub remaining_path: Option<String>,
    #[serde(default = "default_divisor")]
    pub unit_divisor: f64,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub interval_secs: u64,
    #[serde(default)]
    pub low_balance_threshold: Option<f64>,
    #[serde(default = "default_follow_upstream_multiplier")]
    pub follow_upstream_multiplier: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorized_email: Option<String>,
}

fn default_follow_upstream_multiplier() -> bool {
    true
}

/// Built-in LinkSyncx-style upstream balance probe presets.
pub fn balance_probe_preset(template: &str) -> Option<BalanceProbeConfig> {
    match template.trim().to_ascii_lowercase().as_str() {
        "open_design" => Some(BalanceProbeConfig {
            url_template: "https://amr-api.open-design.ai/api/v1/workspaces/current".to_string(),
            method: "GET".to_string(),
            extra_headers: Vec::new(),
            used_path: None,
            limit_path: None,
            remaining_path: None,
            unit_divisor: 1.0,
            template: Some("open_design".to_string()),
            interval_secs: 300,
            low_balance_threshold: None,
            follow_upstream_multiplier: true,
            authorized_email: None,
        }),
        "command_code" => Some(BalanceProbeConfig {
            url_template: "https://api.commandcode.ai/alpha/billing/credits".to_string(),
            method: "GET".to_string(),
            extra_headers: Vec::new(),
            used_path: None,
            limit_path: None,
            remaining_path: None,
            unit_divisor: 1.0,
            template: Some("command_code".to_string()),
            interval_secs: 300,
            low_balance_threshold: None,
            follow_upstream_multiplier: true,
            authorized_email: None,
        }),
        "deepseek" => Some(BalanceProbeConfig {
            url_template: "{{baseUrl}}/user/balance".to_string(),
            method: "GET".to_string(),
            extra_headers: Vec::new(),
            used_path: None,
            limit_path: None,
            remaining_path: Some("balance_infos.0.total_balance".to_string()),
            unit_divisor: 1.0,
            template: Some("deepseek".to_string()),
            interval_secs: 300,
            low_balance_threshold: Some(1.0),
            follow_upstream_multiplier: true,
            authorized_email: None,
        }),
        "kimi" | "moonshot" => Some(BalanceProbeConfig {
            url_template: "{{baseUrl}}/v1/users/me/balance".to_string(),
            method: "GET".to_string(),
            extra_headers: Vec::new(),
            used_path: None,
            limit_path: None,
            remaining_path: Some("data.available_balance".to_string()),
            unit_divisor: 1.0,
            template: Some("kimi".to_string()),
            interval_secs: 300,
            low_balance_threshold: Some(1.0),
            follow_upstream_multiplier: true,
            authorized_email: None,
        }),
        "newapi" | "oneapi" => Some(BalanceProbeConfig {
            url_template: "{{baseUrl}}/v1/dashboard/billing/subscription".to_string(),
            method: "GET".to_string(),
            extra_headers: Vec::new(),
            used_path: None,
            limit_path: Some("hard_limit_usd".to_string()),
            remaining_path: Some("system_hard_limit_usd".to_string()),
            unit_divisor: 1.0,
            template: Some("newapi".to_string()),
            interval_secs: 300,
            low_balance_threshold: Some(1.0),
            follow_upstream_multiplier: true,
            authorized_email: None,
        }),
        "a6api" => Some(BalanceProbeConfig {
            url_template: A6_ACCOUNT_BALANCE_URL.to_string(),
            method: default_method(),
            extra_headers: Vec::new(),
            used_path: Some("data.used_quota".to_string()),
            limit_path: None,
            remaining_path: Some("data.quota".to_string()),
            unit_divisor: 1.0,
            template: Some("a6api".to_string()),
            interval_secs: 300,
            low_balance_threshold: None,
            follow_upstream_multiplier: false,
            authorized_email: None,
        }),
        "sub2api" | "linksyncx" => Some(BalanceProbeConfig {
            url_template: "{{baseUrl}}/v1/usage".to_string(),
            method: "GET".to_string(),
            extra_headers: Vec::new(),
            used_path: Some("quota.used".to_string()),
            limit_path: Some("quota.limit".to_string()),
            remaining_path: Some("remaining".to_string()),
            unit_divisor: 1.0,
            template: Some("sub2api".to_string()),
            interval_secs: 300,
            low_balance_threshold: Some(1.0),
            follow_upstream_multiplier: true,
            authorized_email: None,
        }),
        _ => None,
    }
}

fn default_method() -> String {
    "GET".to_string()
}

fn default_divisor() -> f64 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BalanceProbeResult {
    pub used: Option<f64>,
    pub limit: Option<f64>,
    pub remaining: Option<f64>,
    #[serde(default)]
    pub unlimited: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<BalanceQuotaWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_period_end: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BalanceQuotaWindow {
    pub period: String,
    pub used: f64,
    pub limit: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_at: Option<chrono::DateTime<chrono::Utc>>,
    pub resets_at: Option<chrono::DateTime<chrono::Utc>>,
}

pub(crate) fn billing_date(value: &Value) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(value.as_str()?.trim())
        .ok()
        .map(|date| date.with_timezone(&chrono::Utc))
}

pub(crate) fn account_email(value: &Value) -> Option<String> {
    value.as_str().map(str::trim).filter(|email| !email.is_empty()).map(str::to_owned)
}

/// Renders `{{baseUrl}}` templates cleanly without producing double slashes.
pub fn render_probe_url(template: &str, base_url: &str) -> String {
    let trimmed = base_url.trim_end_matches('/');
    template.replace("{{baseUrl}}", trimmed)
}

/// Extracts a numeric value from JSON using dot-separated keys and numeric array indices
/// (supports optional leading `$.`, e.g. `$.data.total_usage` or `items.0.remaining`).
pub fn extract_json_number(root: &Value, dot_path: &str) -> Option<f64> {
    let normalized = dot_path.trim().strip_prefix("$.").unwrap_or(dot_path.trim());
    let mut current = root;
    for seg in normalized.split('.') {
        if seg.is_empty() {
            continue;
        }
        current = match current {
            Value::Object(map) => map.get(seg)?,
            Value::Array(arr) => {
                let idx = seg.parse::<usize>().ok()?;
                arr.get(idx)?
            }
            _ => return None,
        };
    }
    match current {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

pub async fn execute_balance_probe(
    client: &reqwest::Client,
    cfg: &BalanceProbeConfig,
    base_url: &str,
    auth_headers: &[(String, String)],
) -> Result<BalanceProbeResult, CanonicalError> {
    if cfg.template.as_deref() == Some("command_code") {
        return crate::command_code::probe(client, base_url, auth_headers).await;
    }
    if cfg.template.as_deref() == Some("open_design") {
        return crate::open_design::probe(client, base_url, &cfg.extra_headers).await;
    }
    if cfg.template.as_deref() == Some("a6api") {
        return probe_a6_account_balance(client, &cfg.extra_headers).await;
    }
    let base = base_url.trim_end_matches('/');
    let sub2api = matches!(cfg.template.as_deref(), Some("sub2api" | "linksyncx"));
    let mut url = render_probe_url(&cfg.url_template, base);
    if sub2api
        && url
            .strip_prefix(base)
            .is_some_and(|path| matches!(path, "/api/v1/user/balance" | "/v1/usage"))
    {
        url = format!("{}/v1/usage", base.trim_end_matches("/v1"));
    }
    let method = Method::from_bytes(cfg.method.trim().to_ascii_uppercase().as_bytes())
        .map_err(|e| CanonicalError::bad_request(format!("invalid probe HTTP method: {e}")))?;

    let mut req = client.request(method, &url).timeout(Duration::from_secs(15));
    for (k, v) in auth_headers {
        req = req.header(k.as_str(), v.as_str());
    }
    for (k, v) in &cfg.extra_headers {
        req = req.header(k.as_str(), v.as_str());
    }

    let resp = req.send().await.map_err(|e| {
        CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            502,
            format!("balance probe request failed: {e}"),
        )
    })?;

    let status = resp.status();
    let raw_text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            status.as_u16(),
            format!("balance probe returned HTTP {status}: {raw_text}"),
        ));
    }

    let raw: Value = serde_json::from_str(&raw_text).map_err(|e| {
        CanonicalError::codec(format!("balance probe returned non-JSON payload: {e}"))
    })?;
    let div = if cfg.unit_divisor == 0.0 {
        1.0
    } else {
        cfg.unit_divisor
    };

    let read_number = |path: Option<&str>, fallback: &[&str]| {
        path.and_then(|p| extract_json_number(&raw, p))
            .or_else(|| {
                sub2api
                    .then_some(fallback)
                    .and_then(|paths| paths.iter().find_map(|p| extract_json_number(&raw, p)))
            })
            .map(|value| value / div)
            .filter(|value| value.is_finite())
    };
    let used = read_number(
        cfg.used_path.as_deref(),
        &["quota.used", "data.used_balance", "data.used"],
    );
    let limit = read_number(
        cfg.limit_path.as_deref(),
        &["quota.limit", "data.total_balance", "data.total"],
    );
    let remaining = read_number(
        cfg.remaining_path.as_deref(),
        &[
            "remaining",
            "quota.remaining",
            "balance",
            "data.remaining_balance",
            "data.balance",
        ],
    )
    .or_else(|| limit.zip(used).map(|(limit, used)| limit - used).filter(|value| value.is_finite()));
    let unlimited = sub2api
        && raw["subscription"].is_object()
        && extract_json_number(&raw, "remaining") == Some(-1.0);
    let remaining = if unlimited { None } else { remaining };
    if !unlimited && used.is_none() && limit.is_none() && remaining.is_none() {
        return Err(CanonicalError::codec(if sub2api {
            "Sub2API 未返回可读取的钱包余额或 Key 总额度，当前 Key 可能只有周期限额"
        } else {
            "余额接口未返回匹配的数值，请检查字段路径"
        }));
    }

    Ok(BalanceProbeResult {
        used,
        limit,
        remaining,
        unlimited,
        windows: Vec::new(),
        currency: None,
        window_error: None,
        account_email: None,
        subscription_period_end: None,
        subscription_expires_at: None,
        raw,
    })
}

async fn probe_a6_account_balance(
    client: &reqwest::Client,
    headers: &[(String, String)],
) -> Result<BalanceProbeResult, CanonicalError> {
    let header = |name: &str| {
        headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim()).filter(|value| !value.is_empty())
    };
    let token = header("authorization")
        .ok_or_else(|| CanonicalError::bad_request("请填写 A6API 系统访问令牌"))?;
    let user_id = header("new-api-user")
        .filter(|id| id.bytes().all(|byte| byte.is_ascii_digit()) && id.parse::<u64>().is_ok_and(|id| id > 0))
        .ok_or_else(|| CanonicalError::bad_request("请填写 A6API 个人设置中的数字用户 ID"))?;
    let fetch = |request: reqwest::RequestBuilder| async move {
        let response = request.timeout(Duration::from_secs(15)).send().await
            .map_err(|_| CanonicalError::codec("无法连接 A6API 余额接口"))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            return Err(CanonicalError::new(ErrorKind::UpstreamUnavailable, status, format!("A6API 余额查询失败（HTTP {status}）")));
        }
        response.json::<Value>().await.map_err(|_| CanonicalError::codec("A6API 余额接口返回格式异常"))
    };
    let (account, site) = tokio::try_join!(
        fetch(client.get(A6_ACCOUNT_BALANCE_URL).header("Authorization", token).header("New-Api-User", user_id)),
        fetch(client.get(A6_SITE_STATUS_URL)),
    )?;
    parse_a6_account_balance(&account, &site)
}

fn parse_a6_account_balance(account: &Value, site: &Value) -> Result<BalanceProbeResult, CanonicalError> {
    let number = |root: &Value, path: &str| {
        extract_json_number(root, path).filter(|value| value.is_finite())
    };
    let remaining_quota = number(account, "data.quota")
        .filter(|_| account["success"] == true)
        .ok_or_else(|| CanonicalError::codec("A6API 未返回账户余额，请核对系统访问令牌和用户 ID"))?;
    let used_quota = number(account, "data.used_quota");
    let (quota_per_unit, payment_fx_rate) = a6_quota_fx(site)?;
    let to_cny = |quota: f64| {
        let amount = quota / quota_per_unit * payment_fx_rate;
        amount.is_finite().then_some(amount)
    };
    let remaining = to_cny(remaining_quota)
        .ok_or_else(|| CanonicalError::codec("A6API 余额超出可换算范围"))?;
    Ok(BalanceProbeResult {
        used: used_quota.and_then(to_cny),
        limit: None,
        remaining: Some(remaining),
        unlimited: false,
        windows: Vec::new(),
        currency: Some("CNY".into()),
        window_error: None,
        account_email: None,
        subscription_period_end: None,
        subscription_expires_at: None,
        raw: serde_json::json!({
            "quota": remaining_quota,
            "used_quota": used_quota,
            "quota_per_unit": quota_per_unit,
            "payment_fx_rate_cny_per_usd": payment_fx_rate,
        }),
    })
}

pub fn a6_quota_fx(site: &Value) -> Result<(f64, f64), CanonicalError> {
    let positive = |path| extract_json_number(site, path)
        .filter(|value| site["success"] == true && value.is_finite() && *value > 0.0);
    let quota = positive("data.quota_per_unit")
        .ok_or_else(|| CanonicalError::codec("A6API 未返回有效的美元额度换算比例"))?;
    let fx = positive("data.payment_fx_rate_cny_per_usd")
        .ok_or_else(|| CanonicalError::codec("A6API 未返回有效的人民币支付汇率"))?;
    Ok((quota, fx))
}

#[cfg(test)]
#[test]
fn a6_balance_converts_quota_to_cny_without_personal_data() {
    let site = serde_json::json!({"success": true, "data": {
        "quota_per_unit": 500000,
        "payment_fx_rate_cny_per_usd": "6.6986",
        "usd_exchange_rate": 7.3
    }});
    let account = serde_json::json!({"success": true, "data": {"quota": -250000, "used_quota": 500000, "email": "fixture@example.test"}});
    let result = parse_a6_account_balance(&account, &site).unwrap();
    assert_eq!(result.remaining, Some(-3.3493));
    assert_eq!(result.used, Some(6.6986));
    assert_eq!(result.currency.as_deref(), Some("CNY"));
    assert!(result.raw.get("email").is_none());
    let legacy_rate_only = serde_json::json!({"success": true, "data": {
        "quota_per_unit": 500000,
        "usd_exchange_rate": 7.3
    }});
    assert!(parse_a6_account_balance(&account, &legacy_rate_only).is_err());
}

pub const CONNECTION_TEST_OUTPUT_TOKENS: u32 = 32;

/// Sends a short probe to verify whether an upstream account supports `protocol`.
///
/// Text protocols try streaming first because some relays require it, then retry rejected
/// request formats with a non-streaming request.
pub async fn probe_single_protocol(
    client: &reqwest::Client,
    endpoint: &ProtocolEndpointConfig,
    protocol: Protocol,
    model: &str,
    auth_headers: &[(String, String)],
) -> ProtocolProbeStatus {
    probe_protocol_mode(client, endpoint, protocol, model, auth_headers).await.0
}

/// Return the successful wire mode without making a second paid probe on success.
pub async fn probe_protocol_mode(
    client: &reqwest::Client,
    endpoint: &ProtocolEndpointConfig,
    protocol: Protocol,
    model: &str,
    auth_headers: &[(String, String)],
) -> (ProtocolProbeStatus, Option<bool>) {
    let is_codex = is_codex_backend_url(&endpoint.base_url);
    if is_codex
        && matches!(
            protocol,
            Protocol::OpenAiChat | Protocol::AnthropicMessages | Protocol::GeminiGenAi
        )
        && !endpoint.overrides.contains_key(&protocol)
    {
        return (ProtocolProbeStatus::Unsupported {
            reason: "ChatGPT Codex OAuth 仅原生支持 Responses 与 Images 协议".to_string(),
        }, None);
    }

    if protocol == Protocol::OpenAiResponses {
        let codex_url = endpoint.resolve_url(protocol, Some(model), true);
        let codex_body = json!({
            "model": model,
            "stream": true,
            "store": false,
            "instructions": "You are a helpful coding assistant.",
            "input": [{ "role": "user", "content": [{ "type": "input_text", "text": "hi" }] }]
        });
        let primary = send_protocol_probe_request(
            client,
            &codex_url,
            protocol,
            &codex_body,
            auth_headers,
            true,
            true,
        )
        .await;
        if let ProbeAttempt::Supported = primary {
            return (ProtocolProbeStatus::Supported, Some(true));
        }
        if !is_codex
            && matches!(primary, ProbeAttempt::HttpError { status: 400 | 405, .. })
        {
            let plain_url = endpoint.resolve_url(protocol, Some(model), false);
            let plain_body = json!({
                "model": model,
                "stream": false,
                "max_output_tokens": CONNECTION_TEST_OUTPUT_TOKENS,
                "input": "ping"
            });
            if let ProbeAttempt::Supported = send_protocol_probe_request(
                client,
                &plain_url,
                protocol,
                &plain_body,
                auth_headers,
                false,
                false,
            )
            .await
            {
                return (ProtocolProbeStatus::Supported, Some(false));
            }
        }
        return (primary.into_status(), None);
    }

    let stream = matches!(
        protocol,
        Protocol::OpenAiChat | Protocol::AnthropicMessages | Protocol::GeminiGenAi
    );
    let url = endpoint.resolve_url(protocol, Some(model), stream);
    let mut body = match protocol {
        Protocol::OpenAiChat => json!({
            "model": model,
            "stream": stream,
            "max_tokens": CONNECTION_TEST_OUTPUT_TOKENS,
            "messages": [{ "role": "user", "content": "ping" }]
        }),
        Protocol::OpenAiResponses => unreachable!("handled above"),
        Protocol::AnthropicMessages => json!({
            "model": model,
            "stream": stream,
            "max_tokens": CONNECTION_TEST_OUTPUT_TOKENS,
            "messages": [{ "role": "user", "content": "ping" }]
        }),
        Protocol::GeminiGenAi | Protocol::GeminiImage => json!({
            "contents": [{ "role": "user", "parts": [{ "text": "ping" }] }],
            "generationConfig": { "maxOutputTokens": CONNECTION_TEST_OUTPUT_TOKENS }
        }),
        Protocol::OpenAiImage => json!({
            "model": model,
            "prompt": "",
            "n": 1
        }),
    };

    let primary =
        send_protocol_probe_request(client, &url, protocol, &body, auth_headers, is_codex, stream)
            .await;
    if stream && matches!(primary, ProbeAttempt::HttpError { status: 400 | 405 | 406 | 415 | 422, .. }) {
        if let Some(stream_flag) = body.get_mut("stream") {
            *stream_flag = json!(false);
        }
        let url = endpoint.resolve_url(protocol, Some(model), false);
        if let ProbeAttempt::Supported = send_protocol_probe_request(
            client, &url, protocol, &body, auth_headers, is_codex, false,
        )
        .await
        {
            return (ProtocolProbeStatus::Supported, Some(false));
        }
    }
    let mode = (protocol.supports_streaming() && matches!(primary, ProbeAttempt::Supported)).then_some(stream);
    (primary.into_status(), mode)
}

enum ProbeAttempt {
    Supported,
    HttpError { status: u16, reason: String },
    Failed { reason: String },
}

impl ProbeAttempt {
    fn into_status(self) -> ProtocolProbeStatus {
        match self {
            Self::Supported => ProtocolProbeStatus::Supported,
            Self::HttpError { status, reason } => failed_protocol_probe(status, reason),
            Self::Failed { reason } => ProtocolProbeStatus::Inconclusive { reason },
        }
    }
}

fn transient_probe_status(status: u16) -> bool {
    matches!(status, 408 | 500 | 502..=504)
}

pub fn failed_protocol_probe(status: u16, reason: String) -> ProtocolProbeStatus {
    if transient_probe_status(status) {
        ProtocolProbeStatus::Inconclusive { reason }
    } else {
        ProtocolProbeStatus::Unsupported { reason }
    }
}

/// Older saved probes used Unsupported for transport failures too. Only recognize
/// errors produced by the probe itself, never arbitrary upstream message text.
pub fn inconclusive_probe(status: &ProtocolProbeStatus) -> bool {
    match status {
        ProtocolProbeStatus::Inconclusive { .. } => true,
        ProtocolProbeStatus::Unsupported { reason } => {
            reason.starts_with("request failed: ")
                || matches!(reason.as_str(), "读取上游响应失败" | "上游未返回有效协议数据" | "验证超时")
                || reason.strip_prefix("HTTP ")
                    .and_then(|head| head.split([' ', ':']).next())
                    .and_then(|code| code.parse().ok())
                    .is_some_and(transient_probe_status)
        }
        _ => false,
    }
}

fn valid_probe_response(protocol: Protocol, bytes: &[u8]) -> bool {
    let valid = |value: &Value| {
        if value.get("error").is_some_and(|v| !v.is_null()) { return false; }
        match protocol {
            Protocol::OpenAiChat => value.pointer("/choices/0/message").is_some()
                || value.pointer("/choices/0/delta").is_some(),
            Protocol::OpenAiResponses => value["output"].is_array()
                || matches!(value["type"].as_str(), Some("response.completed" | "response.done" | "response.output_text.delta")),
            Protocol::AnthropicMessages => value["content"].is_array()
                || matches!(value["type"].as_str(), Some("content_block_delta" | "message_stop")),
            Protocol::GeminiGenAi => value.pointer("/candidates/0/content").is_some(),
            _ => false,
        }
    };
    if let Ok(value) = serde_json::from_slice::<Value>(bytes) {
        return valid(&value);
    }
    let mut parser = refract_codec::sse::SseParser::new();
    let mut supported = false;
    for event in parser.feed(bytes).into_iter().chain(parser.finish()) {
        let refract_codec::sse::SseEvent::Frame(frame) = event else { continue };
        let Ok(value) = serde_json::from_str::<Value>(&frame.data) else { continue };
        if value.get("error").is_some_and(|v| !v.is_null())
            || matches!(value["type"].as_str(), Some("error" | "response.failed"))
        {
            return false;
        }
        supported |= valid(&value);
    }
    supported
}

async fn send_protocol_probe_request(
    client: &reqwest::Client,
    url: &str,
    protocol: Protocol,
    body: &Value,
    auth_headers: &[(String, String)],
    codex_headers: bool,
    stream: bool,
) -> ProbeAttempt {
    let mut req = client
        .post(url)
        .timeout(Duration::from_secs(15))
        .header("Accept", if stream { "text/event-stream" } else { "application/json" })
        .json(body);
    for (k, v) in auth_headers {
        req = req.header(k.as_str(), v.as_str());
    }
    if protocol == Protocol::AnthropicMessages {
        req = req
            .header("anthropic-version", "2023-06-01")
            .header("User-Agent", "claude-cli/2.1.0 (external, cli)");
    } else if codex_headers {
        let ver = current_codex_client_version();
        let ua = current_codex_user_agent();
        req = req
            .header("Originator", CODEX_ORIGINATOR)
            .header("User-Agent", ua)
            .header("Version", ver);
        if protocol == Protocol::OpenAiResponses {
            req = req
                .header("OpenAI-Beta", "responses=experimental")
                .header("X-Codex-Window-ID", Uuid::now_v7().to_string());
        }
    } else {
        req = req.header("User-Agent", "Refract-Gateway/1.0");
    }

    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            if protocol.is_image() {
                return ProbeAttempt::Supported;
            }
            let Ok(bytes) = resp.bytes().await else {
                return ProbeAttempt::Failed { reason: "读取上游响应失败".into() };
            };
            if valid_probe_response(protocol, &bytes) {
                ProbeAttempt::Supported
            } else {
                ProbeAttempt::Failed { reason: "上游未返回有效协议数据".into() }
            }
        }
        Ok(resp) => {
            let status = resp.status();
            let snippet = resp.text().await.unwrap_or_default();
            let lower = snippet.to_ascii_lowercase();
            // Zero-cost image endpoint validation: an empty prompt that triggers parameter 400
            // (without model_not_found / auth / unsupported errors) proves endpoint + model support.
            if protocol == Protocol::OpenAiImage
                && status == reqwest::StatusCode::BAD_REQUEST
                && !lower.contains("model_not_found")
                && !lower.contains("does not exist")
                && !lower.contains("not found")
                && !lower.contains("not supported")
                && !lower.contains("unsupported")
                && !lower.contains("invalid_api_key")
                && !lower.contains("unauthorized")
                && !lower.contains("forbidden")
                && !lower.contains("insufficient")
            {
                return ProbeAttempt::Supported;
            }
            let short: String = snippet.chars().take(180).collect();
            ProbeAttempt::HttpError {
                status: status.as_u16(),
                reason: format!("HTTP {status}: {short}"),
            }
        }
        Err(e) => ProbeAttempt::Failed {
            reason: if e.is_timeout() { "验证超时".into() } else { format!("request failed: {}", e.without_url()) },
        },
    }
}

/// Active failback health check used for failed Primary accounts (e.g. 5m -> 10m -> 10m).
pub async fn execute_health_probe(
    client: &reqwest::Client,
    url: &str,
    auth_headers: &[(String, String)],
    timeout: Duration,
) -> bool {
    let mut req = client.get(url).timeout(timeout);
    for (k, v) in auth_headers {
        req = req.header(k.as_str(), v.as_str());
    }
    matches!(req.send().await, Ok(resp) if resp.status().is_success())
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;

    #[test]
    fn recognizes_a6_https_endpoints_on_official_hosts() {
        for url in [
            "https://a6api.vip/v1",
            "https://a6api.cc/v1",
            "https://a6api666.top/v1",
            "https://cf.a6api.net:443/v1",
            "https://media.a6api.net/v1",
            "https://api-a6api.asia/v1",
        ] {
            assert!(is_a6_endpoint(&url.parse().unwrap()), "{url}");
        }
        for url in [
            "http://a6api666.top/v1",
            "https://a6api666.top:8443/v1",
            "https://a6api666.top.example.test/v1",
            "https://a6api.vip@example.test/v1",
            "https://api-a6api.asia.example.test/v1",
        ] {
            assert!(!is_a6_endpoint(&url.parse().unwrap()), "{url}");
        }
    }

    #[test]
    fn renders_base_url_template_and_extracts_nested_json_numbers() {
        assert_eq!(
            render_probe_url("{{baseUrl}}/v1/usage", "https://api.example.com/"),
            "https://api.example.com/v1/usage"
        );
        let sample = json!({
            "total_usage": 1250,
            "data": {
                "grants": [{ "hard_limit_usd": 50.0 }]
            }
        });
        assert_eq!(extract_json_number(&sample, "$.total_usage"), Some(1250.0));
        assert_eq!(
            extract_json_number(&sample, "data.grants.0.hard_limit_usd"),
            Some(50.0)
        );
    }

    #[tokio::test]
    async fn balance_probe_and_health_probe_work_against_local_http_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let req_str = String::from_utf8_lossy(&buf);
                let body = if req_str.starts_with("GET /v1/usage") {
                    r#"{"total_usage":2500,"hard_limit":10000}"#
                } else {
                    r#"{"data":[{"id":"gpt-6-luna"}]}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let client = reqwest::Client::new();
        let base_url = format!("http://{addr}");
        let cfg = BalanceProbeConfig {
            url_template: "{{baseUrl}}/v1/usage".into(),
            method: "GET".into(),
            extra_headers: vec![],
            used_path: Some("total_usage".into()),
            limit_path: Some("hard_limit".into()),
            remaining_path: None,
            unit_divisor: 100.0,
            template: None,
            interval_secs: 0,
            low_balance_threshold: None,
            follow_upstream_multiplier: true,
            authorized_email: None,
        };

        let result = execute_balance_probe(
            &client,
            &cfg,
            &base_url,
            &[("Authorization".into(), "Bearer sk-test".into())],
        )
        .await
        .unwrap();
        assert_eq!(result.used, Some(25.0));
        assert_eq!(result.limit, Some(100.0));
        assert_eq!(result.remaining, Some(75.0));

        assert!(
            execute_health_probe(
                &client,
                &format!("{base_url}/v1/models"),
                &[],
                Duration::from_secs(3),
            )
            .await
        );
    }

    #[tokio::test]
    async fn sub2api_reads_wallet_balance_with_legacy_template_and_v1_base_url() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 2048];
            let n = sock.read(&mut request).await.unwrap();
            assert!(request[..n].starts_with(b"GET /v1/usage HTTP/1.1\r\n"));
            let body = r#"{"mode":"unrestricted","remaining":12.5,"unit":"USD"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len(),
            );
            sock.write_all(response.as_bytes()).await.unwrap();
        });
        let mut cfg = balance_probe_preset("sub2api").unwrap();
        cfg.url_template = "{{baseUrl}}/api/v1/user/balance".to_string();
        cfg.remaining_path = Some("data.balance".to_string());
        let balance = execute_balance_probe(
            &reqwest::Client::new(),
            &cfg,
            &format!("http://{addr}/v1"),
            &[],
        )
        .await
        .unwrap();
        server.await.unwrap();
        assert_eq!(balance.remaining, Some(12.5));
        assert_eq!(balance.used, None);
        assert_eq!(balance.limit, None);
    }

    #[tokio::test]
    async fn chat_and_messages_probe_streaming_with_non_streaming_fallback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for (path, streaming, response) in [
                ("/v1/chat/completions", true, "200 OK"),
                ("/v1/messages", true, "400 Bad Request"),
                ("/v1/messages", false, "200 OK"),
            ] {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let flag = format!("\"stream\":{streaming}");
                loop {
                    let mut buf = [0u8; 1024];
                    let n = sock.read(&mut buf).await.unwrap();
                    assert!(n > 0);
                    request.extend_from_slice(&buf[..n]);
                    if String::from_utf8_lossy(&request).contains(&flag) {
                        break;
                    }
                }
                let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
                let accept = if streaming { "text/event-stream" } else { "application/json" };
                assert!(request.starts_with(&format!("post {path} http/1.1\r\n")));
                assert!(request.contains(&format!("accept: {accept}\r\n")));
                assert!(request.contains("\"max_tokens\":32"));
                let body = if streaming {
                    "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n"
                } else {
                    "{\"content\":[{\"type\":\"text\",\"text\":\"ok\"}]}"
                };
                let response = format!("HTTP/1.1 {response}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                sock.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let client = reqwest::Client::new();
        let endpoint = ProtocolEndpointConfig::new(format!("http://{addr}"));
        for protocol in [Protocol::OpenAiChat, Protocol::AnthropicMessages] {
            assert_eq!(
                probe_single_protocol(&client, &endpoint, protocol, "gpt-6.2-sol", &[]).await,
                ProtocolProbeStatus::Supported,
            );
        }
        server.await.unwrap();
    }

    #[tokio::test]
    async fn probe_single_protocol_sends_codex_headers_for_responses_relays() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = "event: response.completed\ndata: {\"type\":\"response.completed\"}\n\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            req
        });

        let client = reqwest::Client::new();
        let endpoint = ProtocolEndpointConfig::new(format!("http://{addr}"));
        let status = probe_single_protocol(
            &client,
            &endpoint,
            Protocol::OpenAiResponses,
            "gpt-5.4",
            &[("Authorization".into(), "Bearer sk-relay".into())],
        )
        .await;
        assert_eq!(status, ProtocolProbeStatus::Supported);

        let captured = server.await.unwrap().to_ascii_lowercase();
        assert!(captured.contains("user-agent: codex-tui/"));
        assert!(captured.contains("originator: codex-tui"));
        assert!(captured.contains("\"store\":false"));
        assert!(captured.contains("\"stream\":true"));
        assert!(captured.contains("\"instructions\":"));
    }
}
