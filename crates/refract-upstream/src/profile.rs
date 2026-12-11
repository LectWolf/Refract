use std::{
    cmp::Ordering,
    sync::{OnceLock, RwLock},
};

use refract_ir::Protocol;
use serde::{Deserialize, Serialize};

pub const DEFAULT_CODEX_CLIENT_VERSION: &str = "0.175.0";
pub const CODEX_UPSTREAM_MIN_VERSION: &str = "0.144.0";
pub const CODEX_ORIGINATOR: &str = "codex-tui";
pub const CODEX_USER_AGENT_SUFFIX: &str = " (Ubuntu 22.4.0; x86_64) xterm-256color";
pub const CODEX_CLIENT_VERSION: &str = DEFAULT_CODEX_CLIENT_VERSION;
pub const CODEX_USER_AGENT: &str = "codex-tui/0.175.0 (Ubuntu 22.4.0; x86_64) xterm-256color";

const CODEX_CLIENT_VERSION_MAX_LEN: usize = 64;

static RUNTIME_CODEX_VERSION: OnceLock<RwLock<String>> = OnceLock::new();

fn codex_version_cell() -> &'static RwLock<String> {
    RUNTIME_CODEX_VERSION.get_or_init(|| RwLock::new(DEFAULT_CODEX_CLIENT_VERSION.to_string()))
}

pub fn is_codex_backend_url(url: &str) -> bool {
    url.to_ascii_lowercase().contains("/backend-api/codex")
}

/// Validates and normalizes a Codex CLI client version string (`<num>(.<num>){1,3}(-[0-9A-Za-z.]+)?`).
/// Rejects arbitrary characters, whitespace, or overly long strings to keep outbound headers safe.
pub fn normalize_codex_client_version(version: &str) -> Option<String> {
    let trimmed = version.trim();
    if trimmed.is_empty() || trimmed.len() > CODEX_CLIENT_VERSION_MAX_LEN {
        return None;
    }
    let (core, pre) = match trimmed.split_once('-') {
        Some((c, p)) => {
            if p.is_empty()
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            {
                return None;
            }
            (c, Some(p))
        }
        None => (trimmed, None),
    };

    let parts: Vec<&str> = core.split('.').collect();
    if !(2..=4).contains(&parts.len()) {
        return None;
    }
    if parts
        .iter()
        .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(match pre {
        Some(p) => format!("{core}-{p}"),
        None => core.to_string(),
    })
}

/// Compares two semver-like Codex version strings (`0.175.0` vs `0.175.0-alpha.1`).
/// Missing numeric segments compare as `0`; stable release (`None`) beats prerelease (`Some`).
pub fn compare_codex_versions(a: &str, b: &str) -> Ordering {
    let (a_core, a_pre) = a.trim().split_once('-').map_or((a.trim(), None), |(c, p)| (c, Some(p)));
    let (b_core, b_pre) = b.trim().split_once('-').map_or((b.trim(), None), |(c, p)| (c, Some(p)));

    let a_nums: Vec<u64> = a_core.split('.').filter_map(|s| s.parse::<u64>().ok()).collect();
    let b_nums: Vec<u64> = b_core.split('.').filter_map(|s| s.parse::<u64>().ok()).collect();
    let max_len = a_nums.len().max(b_nums.len());
    for i in 0..max_len {
        let av = a_nums.get(i).copied().unwrap_or(0);
        let bv = b_nums.get(i).copied().unwrap_or(0);
        match av.cmp(&bv) {
            Ordering::Equal => continue,
            non_eq => return non_eq,
        }
    }

    match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(ap), Some(bp)) => ap.cmp(bp),
    }
}

/// Formats the canonical Codex TUI `User-Agent` from a version string.
pub fn build_codex_user_agent(version: &str) -> String {
    build_codex_user_agent_for(
        version,
        "Ubuntu 22.4.0",
        "x86_64",
        "xterm-256color",
    )
}

/// Same as [`build_codex_user_agent`] but for an explicit device pair, which is
/// what the per-account [`crate::transport::DeviceProfile`] carries.
pub fn build_codex_user_agent_for(version: &str, os: &str, arch: &str, terminal: &str) -> String {
    let ver = normalize_codex_client_version(version)
        .filter(|v| compare_codex_versions(v, CODEX_UPSTREAM_MIN_VERSION) != Ordering::Less)
        .unwrap_or_else(|| DEFAULT_CODEX_CLIENT_VERSION.to_string());
    format!("{CODEX_ORIGINATOR}/{ver} ({os}; {arch}) {terminal}")
}

/// Returns the active effective Codex client version (`>= 0.144.0`, defaulting to `0.175.0`).
pub fn current_codex_client_version() -> String {
    let guard = codex_version_cell()
        .read()
        .unwrap_or_else(|e| e.into_inner());
    normalize_codex_client_version(&guard)
        .filter(|v| compare_codex_versions(v, CODEX_UPSTREAM_MIN_VERSION) != Ordering::Less)
        .unwrap_or_else(|| DEFAULT_CODEX_CLIENT_VERSION.to_string())
}

/// Updates the process-wide effective Codex client version (resets to default when `None` or below min).
pub fn set_codex_client_version(version: Option<&str>) {
    let resolved = version
        .and_then(normalize_codex_client_version)
        .filter(|v| compare_codex_versions(v, CODEX_UPSTREAM_MIN_VERSION) != Ordering::Less)
        .unwrap_or_else(|| DEFAULT_CODEX_CLIENT_VERSION.to_string());
    let mut guard = codex_version_cell()
        .write()
        .unwrap_or_else(|e| e.into_inner());
    *guard = resolved;
}

/// Returns the active canonical Codex `User-Agent` paired with `current_codex_client_version()`.
pub fn current_codex_user_agent() -> String {
    build_codex_user_agent(&current_codex_client_version())
}

fn upsert_header_ci(headers: &mut Vec<(String, String)>, name: &str, value: String) {
    headers.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
    headers.push((name.to_string(), value));
}

/// Enforces unified Codex outbound headers on `/backend-api/codex` calls, matching LinkSyncx's
/// `enforceCodexIdentityHeadersWithUA` + compact/responses `Accept` rules.
pub fn enforce_codex_outbound_headers(
    headers: &mut Vec<(String, String)>,
    is_compact: bool,
    is_responses: bool,
) {
    let version = current_codex_client_version();
    let user_agent = build_codex_user_agent(&version);
    upsert_header_ci(headers, "user-agent", user_agent);
    upsert_header_ci(headers, "originator", CODEX_ORIGINATOR.to_string());
    upsert_header_ci(headers, "version", version);
    if is_responses {
        if !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("openai-beta"))
        {
            headers.push((
                "openai-beta".to_string(),
                "responses=experimental".to_string(),
            ));
        }
        upsert_header_ci(
            headers,
            "accept",
            if is_compact {
                "application/json".to_string()
            } else {
                "text/event-stream".to_string()
            },
        );
    }
}

/// Client/upstream compatibility profile isolated from core translation pipeline.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileKind {
    #[default]
    Generic,
    ClaudeCode,
    CodexCli,
    Cursor,
    /// Google Antigravity desktop client (`antigravity/<ver> <goos>/<goarch>`).
    Antigravity,
}

/// Claude Code CLI version reported in headers and user agents.
pub const CLAUDE_CLI_VERSION: &str = "2.1.287";

/// User-Agent the official Claude Code CLI reports; subscription OAuth tokens
/// are only accepted alongside a CLI-shaped identity.
pub const CLAUDE_CLI_USER_AGENT: &str = "claude-cli/2.1.287 (external, cli)";

/// Applies the Claude Code identity required by subscription OAuth tokens:
/// the `claude-cli` UA, the OAuth beta flag and `x-app: cli`.
pub fn apply_claude_oauth_identity(headers: &mut Vec<(String, String)>) {
    let beta = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("anthropic-beta"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let mut flags: Vec<&str> = beta
        .split(',')
        .map(str::trim)
        .filter(|flag| !flag.is_empty())
        .collect();
    if !flags.contains(&"oauth-2025-04-20") {
        flags.insert(0, "oauth-2025-04-20");
    }
    let beta = flags.join(",");
    upsert_header(headers, "user-agent", CLAUDE_CLI_USER_AGENT);
    upsert_header(headers, "x-app", "cli");
    upsert_header(headers, "anthropic-beta", &beta);
}

fn upsert_header(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    match headers
        .iter_mut()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
    {
        Some(slot) => slot.1 = value.to_string(),
        None => headers.push((name.to_string(), value.to_string())),
    }
}

pub fn apply_profile_headers(
    profile: ProfileKind,
    protocol: Protocol,
    device: &crate::transport::DeviceProfile,
    headers: &mut Vec<(String, String)>,
) {
    if protocol == Protocol::AnthropicMessages
        && !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("anthropic-version"))
    {
        headers.push(("anthropic-version".to_string(), "2023-06-01".to_string()));
    }

    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("user-agent")) {
        let ua = match (profile, protocol) {
            (ProfileKind::Antigravity, _) => {
                crate::antigravity::user_agent(crate::antigravity::default_device())
            }
            (ProfileKind::ClaudeCode, _) => device.claude_user_agent(),
            (_, Protocol::OpenAiResponses) | (ProfileKind::CodexCli, _) => device.codex_user_agent(),
            _ => "Refract-Gateway/1.0".to_string(),
        };
        headers.push(("user-agent".to_string(), ua));
    }

    match profile {
        ProfileKind::Generic => {}
        ProfileKind::ClaudeCode => {
            if protocol == Protocol::AnthropicMessages
                && !headers
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case("anthropic-beta"))
            {
                headers.push((
                    "anthropic-beta".to_string(),
                    "claude-code-20250219,interleaved-thinking-2025-05-14".to_string(),
                ));
            }
        }
        ProfileKind::CodexCli => {
            if protocol == Protocol::OpenAiResponses {
                if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("originator")) {
                    headers.push(("originator".to_string(), CODEX_ORIGINATOR.to_string()));
                }
                if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("version")) {
                    headers.push(("version".to_string(), device.cli_version.clone()));
                }
            }
        }
        ProfileKind::Cursor => {}
        ProfileKind::Antigravity => {
            // Device-specific UA/metadata is re-applied by the driver once the
            // account's pinned device is known; this is the safe default.
            crate::antigravity::apply_fingerprint_headers(
                headers,
                crate::antigravity::default_device(),
                false,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_version_normalization_and_comparison_work() {
        assert_eq!(normalize_codex_client_version(" 0.175.0 ").as_deref(), Some("0.175.0"));
        assert_eq!(
            normalize_codex_client_version("0.176.0-alpha.2").as_deref(),
            Some("0.176.0-alpha.2")
        );
        assert_eq!(normalize_codex_client_version("v0.175.0"), None);
        assert_eq!(normalize_codex_client_version("0.175.0 (Ubuntu)"), None);
        assert_eq!(normalize_codex_client_version("0.175.0\nX: 1"), None);
        assert_eq!(normalize_codex_client_version(""), None);

        assert_eq!(compare_codex_versions("0.175.0", "0.146.0"), Ordering::Greater);
        assert_eq!(compare_codex_versions("0.175.0", "0.175"), Ordering::Equal);
        assert_eq!(
            compare_codex_versions("0.175.0", "0.175.0-alpha.1"),
            Ordering::Greater
        );
        assert_eq!(
            compare_codex_versions("0.175.0-alpha.1", "0.176.0-alpha.1"),
            Ordering::Less
        );
    }

    #[test]
    fn runtime_version_getter_setter_and_outbound_header_enforcement() {
        set_codex_client_version(Some("0.181.2"));
        assert_eq!(current_codex_client_version(), "0.181.2");
        assert!(current_codex_user_agent().starts_with("codex-tui/0.181.2 "));

        // Reject below-min version by falling back to default
        set_codex_client_version(Some("0.120.0"));
        assert_eq!(current_codex_client_version(), DEFAULT_CODEX_CLIENT_VERSION);

        set_codex_client_version(Some("0.175.0"));

        let mut headers = vec![
            ("User-Agent".to_string(), "python-httpx/0.27".to_string()),
            ("Originator".to_string(), "thirdparty".to_string()),
            ("Version".to_string(), "0.100.0".to_string()),
            ("Accept".to_string(), "*/*".to_string()),
        ];
        enforce_codex_outbound_headers(&mut headers, false, true);
        let find = |k: &str| {
            headers
                .iter()
                .find(|(hk, _)| hk.eq_ignore_ascii_case(k))
                .map(|(_, v)| v.clone())
        };
        assert_eq!(find("originator").as_deref(), Some("codex-tui"));
        assert_eq!(find("version").as_deref(), Some("0.175.0"));
        assert!(find("user-agent").unwrap().starts_with("codex-tui/0.175.0 "));
        assert_eq!(find("openai-beta").as_deref(), Some("responses=experimental"));
        assert_eq!(find("accept").as_deref(), Some("text/event-stream"));

        enforce_codex_outbound_headers(&mut headers, true, true);
        let find2 = |k: &str| {
            headers
                .iter()
                .find(|(hk, _)| hk.eq_ignore_ascii_case(k))
                .map(|(_, v)| v.clone())
        };
        assert_eq!(find2("accept").as_deref(), Some("application/json"));
    }
}
