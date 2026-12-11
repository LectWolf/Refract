use std::time::Duration;

use chrono::{DateTime, Utc};
use refract_ir::{CanonicalError, ErrorKind, Protocol};
use reqwest::{Client, Url};
use serde_json::{Value, json};

use crate::probe::{
    BalanceProbeResult, BalanceQuotaWindow, account_email, billing_date, extract_json_number,
};

const API_ROOT: &str = "https://api.commandcode.ai";

pub fn command_code_model_protocols(model: &str) -> &'static [Protocol] {
    let model = model.trim().to_ascii_lowercase();
    let model = model.rsplit('/').next().unwrap_or(&model);
    let model = model.strip_suffix(":free").unwrap_or(model);
    if model.starts_with("claude-") {
        &[Protocol::AnthropicMessages]
    } else if model.starts_with("gpt-") || matches!(model, "muse-ember" | "muse-ember-1.1") {
        &[Protocol::OpenAiResponses, Protocol::OpenAiChat]
    } else {
        &[Protocol::OpenAiChat]
    }
}

pub fn is_command_code_endpoint(base_url: &str) -> bool {
    Url::parse(base_url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("api.commandcode.ai")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

pub(crate) async fn probe(
    client: &Client,
    base_url: &str,
    auth_headers: &[(String, String)],
) -> Result<BalanceProbeResult, CanonicalError> {
    if !is_command_code_endpoint(base_url) {
        return Err(CanonicalError::bad_request(
            "Command Code 余额查询仅支持官方 HTTPS 渠道",
        ));
    }
    let bearer = auth_headers
        .iter()
        .find(|(name, value)| {
            name.eq_ignore_ascii_case("authorization")
                && value
                    .strip_prefix("Bearer ")
                    .is_some_and(|key| !key.is_empty())
        })
        .map(|(_, value)| value.as_str())
        .ok_or_else(|| CanonicalError::bad_request("Command Code 余额查询需要 API Key"))?;
    fetch_usage(client, API_ROOT, bearer).await
}

async fn get_json(
    client: &Client,
    root: &str,
    bearer: &str,
    path: &str,
    query: &[(&str, &str)],
) -> Result<Value, CanonicalError> {
    let response = client
        .get(format!("{root}{path}"))
        .query(query)
        .header(reqwest::header::AUTHORIZATION, bearer)
        .header(reqwest::header::ACCEPT, "application/json")
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|_| {
            CanonicalError::new(
                ErrorKind::UpstreamUnavailable,
                502,
                format!("Command Code {path} 请求失败"),
            )
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(CanonicalError::new(
            ErrorKind::UpstreamUnavailable,
            status.as_u16(),
            format!("Command Code {path} 返回 HTTP {status}"),
        ));
    }
    response
        .json()
        .await
        .map_err(|_| CanonicalError::codec(format!("Command Code {path} 返回了无效 JSON")))
}

fn number(value: &Value, path: &str) -> Option<f64> {
    extract_json_number(value, path).filter(|n| n.is_finite() && *n >= 0.0)
}

fn rolling_windows(credits: &Value) -> Vec<BalanceQuotaWindow> {
    if credits["windowLimits"]["limited"].as_bool() != Some(true) {
        return Vec::new();
    }
    [
        ("5h", "fiveHour", chrono::Duration::hours(5)),
        ("7d", "weekly", chrono::Duration::days(7)),
    ]
    .into_iter()
    .filter_map(|(period, field, duration)| {
        let window = &credits["windowLimits"][field];
        let resets_at = number(window, "resetAt")
            .filter(|reset| *reset > 0.0)
            .and_then(|reset| DateTime::from_timestamp_millis(reset as i64));
        Some(BalanceQuotaWindow {
            period: period.to_string(),
            used: number(window, "used")?,
            limit: number(window, "cap").filter(|cap| *cap > 0.0)?,
            unit: None,
            starts_at: resets_at.and_then(|reset| reset.checked_sub_signed(duration)),
            resets_at,
        })
    })
    .collect()
}

async fn fetch_usage(
    client: &Client,
    root: &str,
    bearer: &str,
) -> Result<BalanceProbeResult, CanonicalError> {
    let identity = get_json(client, root, bearer, "/alpha/whoami", &[]).await?;
    let org = identity
        .get("org")
        .ok_or_else(|| CanonicalError::codec("Command Code 未返回账户归属"))?;
    let org_id = org["id"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    if !org.is_null() && org_id.is_none() {
        return Err(CanonicalError::codec("Command Code 未返回组织 ID"));
    }
    let query: Vec<_> = org_id.map(|id| ("orgId", id)).into_iter().collect();
    let credits = get_json(client, root, bearer, "/alpha/billing/credits", &query).await?;
    let wallet_credit = |path| extract_json_number(&credits, path).filter(|amount| amount.is_finite());
    let monthly_credits = wallet_credit("credits.monthlyCredits");
    let purchased = wallet_credit("credits.purchasedCredits");
    let free = wallet_credit("credits.freeCredits");
    let remaining: f64 = monthly_credits
        .into_iter()
        .chain(purchased)
        .chain(free)
        .sum();
    if (monthly_credits.is_none() && purchased.is_none() && free.is_none())
        || !remaining.is_finite()
    {
        return Err(CanonicalError::codec("Command Code 未返回可读取的积分余额"));
    }

    let mut windows = rolling_windows(&credits);
    let mut raw = json!({ "credits": credits["credits"], "windowLimits": credits["windowLimits"] });
    let mut subscription_period_end = None;
    let mut subscription_expires_at = None;
    let monthly_result = async {
        let subscription = get_json(client, root, bearer, "/alpha/billing/subscriptions", &query).await?;
        let plan = &subscription["data"];
        subscription_period_end = billing_date(&plan["currentPeriodEnd"]);
        subscription_expires_at = billing_date(&plan["endedAt"])
            .or_else(|| billing_date(&plan["cancelAt"]))
            .or_else(|| {
                (plan["cancelAtPeriodEnd"].as_bool() == Some(true)).then_some(subscription_period_end).flatten()
            });
        raw["subscription"] = json!({
            "planId": plan["planId"],
            "currentPeriodStart": plan["currentPeriodStart"],
            "currentPeriodEnd": plan["currentPeriodEnd"],
        });
        let period_start = plan["currentPeriodStart"].as_str().map(str::trim).filter(|start| !start.is_empty());
        let Some(period_start) = period_start else { return Ok(()) };
        let mut summary_query = query.clone();
        summary_query.push(("since", period_start));
        let summary = get_json(client, root, bearer, "/alpha/usage/summary", &summary_query).await?;
        let used = number(&summary, "totalMonthlyCredits")
            .or_else(|| number(&summary, "totalCost"))
            .ok_or_else(|| CanonicalError::codec("Command Code 未返回本周期月额度用量"))?;
        let limit = used + monthly_credits.ok_or_else(|| CanonicalError::codec("Command Code 未返回剩余月度积分"))?;
        if limit.is_finite() && limit > 0.0 {
            windows.push(BalanceQuotaWindow {
                period: "monthly".to_string(),
                used,
                limit,
                unit: None,
                starts_at: DateTime::parse_from_rfc3339(period_start).ok().map(|date| date.with_timezone(&Utc)),
                resets_at: subscription_period_end,
            });
        }
        raw["summary"] = json!({"totalMonthlyCredits": summary["totalMonthlyCredits"], "totalCost": summary["totalCost"]});
        Ok::<(), CanonicalError>(())
    }.await;
    let window_error = match monthly_result {
        Err(error) if matches!(error.http_status, 401 | 403) => return Err(error),
        Err(error) => Some(error.message),
        Ok(()) => None,
    };

    Ok(BalanceProbeResult {
        used: None,
        limit: None,
        remaining: Some(remaining),
        unlimited: false,
        windows,
        currency: Some("USD".to_string()),
        window_error,
        account_email: account_email(&identity["user"]["email"]),
        subscription_period_end,
        subscription_expires_at,
        raw,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    #[tokio::test]
    async fn reads_organization_credits_and_current_subscription_period() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let mock = tokio::spawn(async move {
            for (path, body) in [
                (
                    "/alpha/whoami",
                    r#"{"user":{"email":"dev@example.test"},"org":{"id":"team-1"}}"#,
                ),
                (
                    "/alpha/billing/credits?orgId=team-1",
                    r#"{"credits":{"monthlyCredits":"64.9","purchasedCredits":20,"freeCredits":5},"windowLimits":{"limited":true,"fiveHour":{"used":2,"cap":"10","resetAt":"1790000000000"},"weekly":{"used":10,"cap":50}}}"#,
                ),
                (
                    "/alpha/billing/subscriptions?orgId=team-1",
                    r#"{"data":{"currentPeriodStart":"2026-09-01T00:00:00Z","currentPeriodEnd":"2026-10-01T00:00:00Z","cancelAtPeriodEnd":true}}"#,
                ),
                (
                    "/alpha/usage/summary?orgId=team-1&since=2026-09-01T00%3A00%3A00Z",
                    r#"{"totalCost":40,"totalMonthlyCredits":"35.1"}"#,
                ),
            ] {
                let (socket, _) = listener.accept().await.unwrap();
                let mut request = BufReader::new(socket);
                let mut line = String::new();
                request.read_line(&mut line).await.unwrap();
                assert_eq!(line, format!("GET {path} HTTP/1.1\r\n"));
                let mut authorized = false;
                loop {
                    line.clear();
                    assert!(request.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    authorized |= line == "authorization: Bearer test-only\r\n";
                }
                assert!(authorized);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                request
                    .get_mut()
                    .write_all(response.as_bytes())
                    .await
                    .unwrap();
            }
        });
        let result = fetch_usage(&Client::new(), &root, "Bearer test-only")
            .await
            .unwrap();
        mock.await.unwrap();
        assert_eq!(result.currency.as_deref(), Some("USD"));
        assert!((result.remaining.unwrap() - 89.9).abs() < 1e-9);
        assert_eq!(result.windows.len(), 3);
        assert_eq!(result.windows[0].period, "5h");
        assert_eq!(
            result.windows[0].resets_at.unwrap().timestamp_millis(),
            1_790_000_000_000
        );
        assert_eq!(result.windows[1].period, "7d");
        assert_eq!(result.windows[2].period, "monthly");
        assert_eq!(result.windows[2].used, 35.1);
        assert_eq!(result.windows[2].limit, 100.0);
        assert_eq!(result.account_email.as_deref(), Some("dev@example.test"));
        assert_eq!(result.subscription_period_end, result.windows[2].resets_at);
        assert_eq!(
            result.subscription_expires_at,
            result.subscription_period_end
        );
        assert!(result.window_error.is_none());
    }

    #[tokio::test]
    async fn rejects_relay_keys_before_requesting_official_usage() {
        let error = probe(
            &Client::new(),
            "https://api.commandcode.ai.example.com/provider/v1",
            &[],
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("官方 HTTPS"));
    }
}
