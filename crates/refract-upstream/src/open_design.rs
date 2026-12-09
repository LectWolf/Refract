use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use refract_ir::{CanonicalError, ErrorKind};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::probe::{
    BalanceProbeResult, BalanceQuotaWindow, account_email, billing_date, extract_json_number,
};

const CONTROL: &str = "https://amr-api.open-design.ai";
const DEVICE_PATH: &str = "/api/v1/cli/device-authorizations";

pub fn is_official_endpoint(base_url: &str) -> bool {
    Url::parse(base_url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("amr-link.open-design.ai")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAuthorization {
    device_id: String,
    device_secret: String,
    pub user_code: String,
    pub activation_url: String,
    pub expires_at: DateTime<Utc>,
    #[serde(default)]
    pub poll_interval_seconds: u32,
}

pub enum DevicePoll {
    Pending,
    Approved {
        control_key: String,
        email: Option<String>,
    },
    Ended,
}

pub async fn start_device_authorization(
    client: &Client,
) -> Result<DeviceAuthorization, CanonicalError> {
    let response = client
        .post(format!("{CONTROL}{DEVICE_PATH}"))
        .json(&json!({"cliVersion":"0.1.4", "host":"Refract", "profile":"prod"}))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(device_transport_error)?;
    if !response.status().is_success() {
        return Err(device_http_error(response.status()));
    }
    let mut device: DeviceAuthorization = response.json().await.map_err(device_transport_error)?;
    let valid_url = Url::parse(&device.activation_url).is_ok_and(|url| {
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|host| host == "open-design.ai" || host.ends_with(".open-design.ai"))
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
    });
    if !valid_url
        || device.device_id.is_empty()
        || device.device_secret.is_empty()
        || device.user_code.is_empty()
        || device.expires_at <= Utc::now()
    {
        return Err(CanonicalError::codec("Open Design 返回了无效的设备授权"));
    }
    device.poll_interval_seconds = device.poll_interval_seconds.max(2);
    Ok(device)
}

pub async fn poll_device_authorization(
    client: &Client,
    device: &DeviceAuthorization,
) -> Result<DevicePoll, CanonicalError> {
    let mut url = Url::parse(&format!("{CONTROL}{DEVICE_PATH}")).expect("invalid control URL");
    url.path_segments_mut()
        .unwrap()
        .extend([device.device_id.as_str(), "token"]);
    let response = client
        .post(url)
        .json(&json!({"deviceSecret":device.device_secret}))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(device_transport_error)?;
    let status = response.status();
    if matches!(status.as_u16(), 401 | 403 | 404 | 410) {
        return Ok(DevicePoll::Ended);
    }
    let body: Value = response.json().await.map_err(device_transport_error)?;
    parse_device_poll(status, &body)
}

fn parse_device_poll(
    status: reqwest::StatusCode,
    body: &Value,
) -> Result<DevicePoll, CanonicalError> {
    if status.is_success() {
        let control_key = [body.get("controlKey"), body.pointer("/user/controlKey")]
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|key| {
                key.strip_prefix("vela_ctrl_")
                    .is_some_and(|suffix| !suffix.is_empty())
            });
        if let Some(key) = control_key {
            return Ok(DevicePoll::Approved {
                control_key: key.to_owned(),
                email: account_email(&body["user"]["email"]),
            });
        }
    }
    let state = body["status"]
        .as_str()
        .or_else(|| body["error"].as_str())
        .unwrap_or_default();
    match state.to_ascii_lowercase().as_str() {
        "expired" | "canceled" | "cancelled" | "denied" | "rejected" | "access_denied" => {
            Ok(DevicePoll::Ended)
        }
        "pending" | "authorization_pending" | "slow_down" => Ok(DevicePoll::Pending),
        _ if status.as_u16() == 202 || status.as_u16() == 429 => Ok(DevicePoll::Pending),
        _ => Err(device_http_error(status)),
    }
}

fn device_http_error(status: reqwest::StatusCode) -> CanonicalError {
    CanonicalError::new(
        ErrorKind::UpstreamUnavailable,
        502,
        format!("Open Design 设备授权接口返回 HTTP {status}"),
    )
}

fn device_transport_error(_: reqwest::Error) -> CanonicalError {
    CanonicalError::new(
        ErrorKind::UpstreamUnavailable,
        502,
        "Open Design 设备授权接口暂时不可用",
    )
}

pub(crate) async fn probe(
    client: &Client,
    base_url: &str,
    headers: &[(String, String)],
) -> Result<BalanceProbeResult, CanonicalError> {
    if !is_official_endpoint(base_url) {
        return Err(CanonicalError::bad_request(
            "Open Design 额度查询仅支持官方 HTTPS 渠道",
        ));
    }
    let key = control_key(headers).ok_or_else(|| {
        CanonicalError::bad_request("Open Design 额度查询需要 vela_ctrl_ 开头的控制密钥")
    })?;

    let root = Url::parse(CONTROL).expect("invalid Open Design control URL");
    let workspace = get_json(
        client,
        root.join("/api/v1/workspaces/current").unwrap(),
        key,
    )
    .await?;
    let id = ["activeWorkspaceId", "workspaceId"]
        .into_iter()
        .find_map(|field| {
            workspace[field]
                .as_str()
                .map(str::trim)
                .filter(|id| !id.is_empty())
        })
        .ok_or_else(|| CanonicalError::codec("Open Design 未返回工作区 ID"))?;
    let summary_url = root.join("/api/v1/billing/summary").unwrap();
    let mut url = root;
    url.path_segments_mut()
        .expect("control URL has a host")
        .extend(["api", "v1", "workspaces", id, "billing", "preflight"]);
    let (preflight, summary) = tokio::join!(
        get_json(client, url, key),
        get_json(client, summary_url, key)
    );
    let mut result = parse_preflight(&preflight?)?;
    if let Ok(summary) = summary {
        result.subscription_period_end = billing_date(&summary["subscriptionCurrentPeriodEnd"]);
        if summary["subscriptionCancelAtPeriodEnd"].as_bool() == Some(true) {
            result.subscription_expires_at = result.subscription_period_end;
        }
    }
    Ok(result)
}

pub fn control_key(headers: &[(String, String)]) -> Option<&str> {
    headers.iter().find_map(|(name, value)| {
        if !name.eq_ignore_ascii_case("authorization") {
            return None;
        }
        value.strip_prefix("Bearer ").map(str::trim).filter(|key| {
            key.strip_prefix("vela_ctrl_")
                .is_some_and(|suffix| !suffix.is_empty() && !suffix.contains(char::is_whitespace))
        })
    })
}

async fn get_json(client: &Client, url: Url, key: &str) -> Result<Value, CanonicalError> {
    let response = client
        .get(url)
        .bearer_auth(key)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|_| {
            CanonicalError::new(
                ErrorKind::UpstreamUnavailable,
                502,
                "Open Design 控制接口请求失败",
            )
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            status.as_u16(),
            format!("Open Design 控制接口返回 HTTP {status}"),
        ));
    }
    response
        .json()
        .await
        .map_err(|_| CanonicalError::codec("Open Design 控制接口返回了无效 JSON"))
}

pub fn wallet_balance(value: &Value) -> Option<f64> {
    extract_json_number(value, "balanceUsd").filter(|amount| amount.is_finite())
}

fn parse_preflight(value: &Value) -> Result<BalanceProbeResult, CanonicalError> {
    let number = |data: &Value, path: &str| {
        extract_json_number(data, path).filter(|n| n.is_finite() && *n >= 0.0)
    };
    let balance = wallet_balance(value);
    let mut windows: Vec<_> = value["codingPlan"]["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|window| {
            let seconds = number(window, "durationSeconds")? as i64;
            let period = match seconds {
                18_000 => "5h",
                604_800 => "7d",
                2_592_000 => "monthly",
                _ => return None,
            };
            let resets_at = number(window, "resetsAt")
                .filter(|reset| *reset > 0.0)
                .and_then(|reset| {
                    if reset < 1e11 {
                        DateTime::from_timestamp(reset as i64, 0)
                    } else {
                        DateTime::from_timestamp_millis(reset as i64)
                    }
                })
                .or_else(|| {
                    window["resetsAt"]
                        .as_str()
                        .and_then(|reset| DateTime::parse_from_rfc3339(reset).ok())
                        .map(|reset| reset.with_timezone(&Utc))
                });
            Some((
                seconds,
                BalanceQuotaWindow {
                    period: period.to_string(),
                    used: number(window, "usedCredits")?,
                    limit: number(window, "limitCredits").filter(|limit| *limit > 0.0)?,
                    unit: Some("credits".to_string()),
                    starts_at: resets_at
                        .and_then(|reset| reset.checked_sub_signed(TimeDelta::seconds(seconds))),
                    resets_at,
                },
            ))
        })
        .collect();
    windows.sort_by_key(|(seconds, _)| *seconds);
    if balance.is_none() && windows.is_empty() {
        return Err(CanonicalError::codec(
            "Open Design 未返回可读取的余额或周期额度",
        ));
    }
    Ok(BalanceProbeResult {
        used: None,
        limit: None,
        remaining: balance,
        unlimited: false,
        windows: windows.into_iter().map(|(_, window)| window).collect(),
        currency: Some("USD".to_string()),
        window_error: None,
        account_email: None,
        subscription_period_end: None,
        subscription_expires_at: None,
        raw: json!({"balanceUsd": value["balanceUsd"], "windows": value["codingPlan"]["windows"]}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_poll_distinguishes_pending_denied_and_approved() {
        use reqwest::StatusCode;

        assert!(matches!(
            parse_device_poll(StatusCode::OK, &json!({"status":"pending"})).unwrap(),
            DevicePoll::Pending
        ));
        assert!(matches!(
            parse_device_poll(StatusCode::BAD_REQUEST, &json!({"status":"denied"})).unwrap(),
            DevicePoll::Ended
        ));
        assert!(
            matches!(parse_device_poll(StatusCode::OK, &json!({"user":{"controlKey":"vela_ctrl_test","runtimeKey":"test"}})).unwrap(),
            DevicePoll::Approved { control_key, .. } if control_key == "vela_ctrl_test")
        );
        assert!(
            parse_device_poll(
                StatusCode::BAD_GATEWAY,
                &json!({"controlKey":"vela_ctrl_test"})
            )
            .is_err()
        );
    }

    #[test]
    fn reads_design_plan_credits_and_wallet_separately() {
        let result = parse_preflight(&json!({"balanceUsd":"5.25","codingPlan":{"windows":[
            {"durationSeconds":604800,"usedCredits":5,"limitCredits":100,"resetsAt":"2026-12-16T10:00:00Z"},
            {"durationSeconds":18000,"usedCredits":2,"limitCredits":10,"resetsAt":1796821200000_i64}
        ]}})).unwrap();
        assert_eq!(result.remaining, Some(5.25));
        assert_eq!(result.windows[0].period, "5h");
        assert_eq!(result.windows[0].unit.as_deref(), Some("credits"));
        assert_eq!(result.windows[1].period, "7d");
        assert_eq!(result.windows[1].used, 5.0);
        assert_eq!(
            result.windows[1].starts_at.unwrap().to_rfc3339(),
            "2026-12-09T10:00:00+00:00"
        );
    }

    #[test]
    fn open_design_wallet_keeps_zero_and_debt() {
        for (raw, expected) in [(json!(0), 0.0), (json!("-1.25"), -1.25)] {
            let result = parse_preflight(&json!({"balanceUsd": raw})).unwrap();
            assert_eq!(result.remaining, Some(expected));
            assert_eq!(wallet_balance(&result.raw), Some(expected));
        }
        assert_eq!(wallet_balance(&json!({"balanceUsd": null})), None);
        assert_eq!(wallet_balance(&json!({"balanceUsd": "NaN"})), None);
    }
}
