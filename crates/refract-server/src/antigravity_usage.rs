use std::{
    collections::HashMap, env, fs::File, io::Read, path::Path, process::Stdio, sync::OnceLock,
    time::Duration,
};

use chrono::{DateTime, Utc};
use refract_ir::{CanonicalError, ErrorKind};
use refract_upstream::{AccountCredential, AntigravityContext, OAuthProvider, antigravity};
use serde::{Deserialize, Serialize};
use tokio::{io::AsyncReadExt, process::Command, sync::Semaphore};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
static USAGE_QUERY: Semaphore = Semaphore::const_new(1);
/// The quota API is rate-limited on the Google side, so a fresh answer is reused
/// briefly instead of being requested once per account-list render.
const API_CACHE_TTL_SECS: i64 = 120;
/// Failures back off too, so a broken account cannot hammer the quota API on
/// every render.
const API_FAILURE_TTL_SECS: i64 = 60;

#[derive(Debug, Deserialize)]
struct UsageEnvelope {
    status: String,
    command: UsageCommand,
}

#[derive(Debug, Deserialize)]
struct UsageCommand {
    name: String,
    data: UsageData,
}

#[derive(Debug, Deserialize)]
struct UsageData {
    groups: Vec<UsageGroup>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct UsageGroup {
    name: String,
    buckets: Vec<UsageBucket>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct UsageBucket {
    id: String,
    name: String,
    window: String,
    remaining_fraction: Option<f64>,
    reset_time: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing)]
    disabled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct UsageSnapshot {
    checked_at: DateTime<Utc>,
    groups: Vec<UsageGroup>,
}

#[derive(Clone)]
struct CachedSnapshot {
    at: DateTime<Utc>,
    ttl_secs: i64,
    snapshot: Option<UsageSnapshot>,
}

fn api_cache() -> &'static tokio::sync::Mutex<HashMap<String, CachedSnapshot>> {
    static CACHE: OnceLock<tokio::sync::Mutex<HashMap<String, CachedSnapshot>>> = OnceLock::new();
    CACHE.get_or_init(|| tokio::sync::Mutex::new(HashMap::new()))
}

/// Reads the best available Antigravity quota for each account: the official
/// `retrieveUserQuotaSummary` API for OAuth accounts, then the `agy` CLI snapshot
/// written by `scripts/export-antigravity-quota.py`.
pub(crate) async fn read_account_snapshots(
    state: &crate::state::AppState,
    account_ids: Vec<String>,
) -> HashMap<String, UsageSnapshot> {
    let mut snapshots = read_file_snapshots(account_ids.clone()).await;
    for account_id in account_ids {
        if snapshots.contains_key(&account_id) {
            continue;
        }
        if !state.creds.is_antigravity_account(&account_id).await {
            continue;
        }
        if let Some(snapshot) = cached_api_snapshot(state, &account_id).await {
            snapshots.insert(account_id, snapshot);
        }
    }
    snapshots
}

async fn read_file_snapshots(account_ids: Vec<String>) -> HashMap<String, UsageSnapshot> {
    let Some(directory) =
        env::var_os("REFRACT_ANTIGRAVITY_QUOTA_DIR").filter(|path| Path::new(path).is_absolute())
    else {
        return HashMap::new();
    };
    tokio::task::spawn_blocking(move || {
        account_ids
            .into_iter()
            .filter_map(|id| {
                read_account_snapshot(Path::new(&directory), &id).map(|snapshot| (id, snapshot))
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

async fn cached_api_snapshot(
    state: &crate::state::AppState,
    account_id: &str,
) -> Option<UsageSnapshot> {
    {
        let cache = api_cache().lock().await;
        if let Some(entry) = cache.get(account_id)
            && (Utc::now() - entry.at).num_seconds() < entry.ttl_secs
        {
            return entry.snapshot.clone();
        }
    }
    let snapshot = fetch_api_snapshot(state, account_id).await;
    api_cache().lock().await.insert(
        account_id.to_string(),
        CachedSnapshot {
            at: Utc::now(),
            ttl_secs: if snapshot.is_some() {
                API_CACHE_TTL_SECS
            } else {
                API_FAILURE_TTL_SECS
            },
            snapshot: snapshot.clone(),
        },
    );
    snapshot
}

/// Queries `retrieveUserQuotaSummary` for one Antigravity OAuth account.
async fn fetch_api_snapshot(
    app: &crate::state::AppState,
    account_id: &str,
) -> Option<UsageSnapshot> {
    let Some(AccountCredential::OAuth {
        provider: OAuthProvider::Antigravity,
        state: mut token,
    }) = app.creds.get(account_id).await
    else {
        return None;
    };
    if token.is_expiring(Utc::now().timestamp())
        && !token.refresh_token.trim().is_empty()
        && let Ok(refreshed) = app.creds.force_refresh(account_id).await
    {
        token = refreshed;
    }
    let context = AntigravityContext::from_parts(
        token.project_id.as_deref(),
        token.device_os.as_deref(),
        token.device_arch.as_deref(),
    )?;
    let proxy = {
        let guard = app.records.read().await;
        guard
            .accounts
            .get(account_id)
            .map(|account| account.runtime.proxy.clone())
            .unwrap_or_default()
    };
    let client = app.clients.client_for_antigravity(&proxy).await.ok()?;
    let summary = antigravity::retrieve_quota_summary(
        &client,
        &token.access_token,
        &context.project_id,
        context.device,
    )
    .await
    .ok()?;
    Some(snapshot_from_quota_summary(&summary))
}

/// Converts `retrieveUserQuotaSummary` buckets into the panel's 5h/weekly groups.
fn snapshot_from_quota_summary(summary: &serde_json::Value) -> UsageSnapshot {
    let mut buckets: Vec<UsageBucket> = Vec::new();
    let mut push = |value: &serde_json::Value, group_name: Option<&str>| {
        let Some(window) = quota_window(value) else {
            return;
        };
        buckets.push(UsageBucket {
            id: value
                .get("bucketId")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
            name: value
                .get("displayName")
                .and_then(serde_json::Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .or(group_name)
                .unwrap_or(window)
                .to_string(),
            window: window.to_string(),
            remaining_fraction: value
                .get("remainingFraction")
                .and_then(serde_json::Value::as_f64),
            reset_time: value
                .get("resetTime")
                .and_then(serde_json::Value::as_str)
                .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
                .map(|at| at.with_timezone(&Utc)),
            disabled: value
                .get("disabled")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        });
    };
    if let Some(list) = summary.get("buckets").and_then(serde_json::Value::as_array) {
        for value in list {
            push(value, None);
        }
    }
    if let Some(groups) = summary.get("groups").and_then(serde_json::Value::as_array) {
        for group in groups {
            let group_name = group
                .get("displayName")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty());
            if let Some(list) = group.get("buckets").and_then(serde_json::Value::as_array) {
                for value in list {
                    push(value, group_name);
                }
            }
        }
    }
    UsageSnapshot {
        checked_at: Utc::now(),
        groups: if buckets.is_empty() {
            Vec::new()
        } else {
            vec![UsageGroup {
                name: "Gemini".to_string(),
                buckets,
            }]
        },
    }
}

fn quota_window(value: &serde_json::Value) -> Option<&str> {
    match value
        .get("window")
        .and_then(serde_json::Value::as_str)?
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "5h" | "5_hour" | "5-hour" | "5hour" | "five_hour" => Some("5h"),
        "weekly" | "7d" | "7-day" | "7day" | "week" => Some("weekly"),
        _ => None,
    }
}

fn read_account_snapshot(directory: &Path, account_id: &str) -> Option<UsageSnapshot> {
    let id = uuid::Uuid::parse_str(account_id).ok()?;
    let path = directory.join(format!("{id}.json"));
    if !std::fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    let checked_at = DateTime::<Utc>::from(metadata.modified().ok()?);
    let mut bytes = Vec::new();
    file.take((MAX_OUTPUT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_OUTPUT_BYTES {
        return None;
    }
    parse_output(&bytes).ok().map(|usage| UsageSnapshot {
        checked_at,
        groups: usage.groups,
    })
}

pub(crate) async fn read_usage() -> Result<Option<UsageSnapshot>, CanonicalError> {
    let Some(configured) = env::var_os("REFRACT_ANTIGRAVITY_CLI").filter(|path| !path.is_empty())
    else {
        return Ok(None);
    };
    let executable = Path::new(&configured);
    let Some(directory) = executable.parent().filter(|_| executable.is_absolute()) else {
        return Err(usage_error(
            "REFRACT_ANTIGRAVITY_CLI 需要填写官方 agy 可执行文件的绝对路径",
        ));
    };
    let _permit = USAGE_QUERY.try_acquire().map_err(|_| {
        CanonicalError::new(
            ErrorKind::RateLimited,
            429,
            "反重力额度正在刷新，请稍后重试",
        )
    })?;
    let output = tokio::time::timeout(COMMAND_TIMEOUT, run_usage(executable, directory))
        .await
        .map_err(|_| {
            CanonicalError::new(ErrorKind::UpstreamTimeout, 504, "查询反重力额度超时")
        })??;
    let usage = parse_output(&output)?;
    Ok(Some(UsageSnapshot {
        checked_at: Utc::now(),
        groups: usage.groups,
    }))
}

async fn run_usage(executable: &Path, directory: &Path) -> Result<Vec<u8>, CanonicalError> {
    let mut command = Command::new(executable);
    // Keep the CLI's login/profile environment while excluding Refract's database
    // URL, admin token, and other application secrets from the child process.
    let cli_env = [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PATH",
        "SystemRoot",
        "TEMP",
        "TMP",
        "TMPDIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ];
    command
        .env_clear()
        .envs(
            cli_env
                .into_iter()
                .filter_map(|key| env::var_os(key).map(|value| (key, value))),
        )
        .current_dir(directory)
        .args(["usage", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|_| usage_error("无法启动反重力 CLI，请检查安装路径和运行权限"))?;
    let mut output = Vec::new();
    child
        .stdout
        .take()
        .expect("stdout is piped")
        .take((MAX_OUTPUT_BYTES + 1) as u64)
        .read_to_end(&mut output)
        .await
        .map_err(|_| usage_error("读取反重力 CLI 输出失败"))?;
    if output.len() > MAX_OUTPUT_BYTES {
        return Err(usage_error("反重力 CLI 返回的额度数据过大"));
    }
    if !child.wait().await.is_ok_and(|status| status.success()) {
        return Err(usage_error(
            "反重力 CLI 查询失败，请确认 agy 为 1.5.22 或更新版本，并已用 Google 账号登录",
        ));
    }
    Ok(output)
}

fn parse_output(output: &[u8]) -> Result<UsageData, CanonicalError> {
    let parse = |bytes: &[u8]| {
        serde_json::from_slice::<UsageEnvelope>(bytes)
            .ok()
            .filter(|reply| reply.status == "SUCCESS" && reply.command.name == "usage")
            .map(|reply| reply.command.data)
    };
    let mut usage = parse(output)
        .or_else(|| output.split(|byte| *byte == b'\n').find_map(parse))
        .ok_or_else(|| usage_error("反重力 CLI 未返回额度，请确认已用 Google 账号登录"))?;
    for group in &mut usage.groups {
        let group_name = group.name.to_ascii_lowercase();
        group.buckets.retain(|bucket| {
            let id = bucket.id.to_ascii_lowercase();
            let is_gemini = group_name == "gemini"
                || group_name.starts_with("gemini ")
                || id.starts_with("gemini-");
            !bucket.disabled && is_gemini && matches!(bucket.window.as_str(), "5h" | "weekly")
        });
        for bucket in &mut group.buckets {
            bucket.remaining_fraction = bucket
                .remaining_fraction
                .filter(|fraction| (0.0..=1.0).contains(fraction));
            bucket.reset_time = bucket.reset_time.filter(|reset| reset.timestamp() > 0);
        }
    }
    usage.groups.retain(|group| !group.buckets.is_empty());
    Ok(usage)
}

fn usage_error(message: &'static str) -> CanonicalError {
    CanonicalError::new(ErrorKind::UpstreamUnavailable, 502, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_usage_envelopes_and_rejects_model_replies() {
        let stdout = br#"starting CLI
{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.76,"reset_time":"1970-01-01T00:00:00Z"},{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.21,"reset_time":"2026-12-18T12:00:00Z"},{"id":"gemini-monthly","name":"Monthly","window":"monthly","remaining_fraction":0.64}]},{"name":"Claude / GPT","buckets":[{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.35}]}]}}}
"#;
        let usage = parse_output(stdout).unwrap();
        assert_eq!(usage.groups.len(), 1);
        assert_eq!(usage.groups[0].buckets.len(), 2);
        assert_eq!(usage.groups[0].buckets[0].remaining_fraction, Some(0.76));
        assert_eq!(usage.groups[0].buckets[0].reset_time, None);
        assert_eq!(usage.groups[0].buckets[1].window, "weekly");
        assert_eq!(
            usage.groups[0].buckets[1].reset_time.unwrap().to_rfc3339(),
            "2026-12-18T12:00:00+00:00"
        );
        assert!(parse_output(br#"{"status":"SUCCESS","response":"hello"}"#).is_err());
    }
}
